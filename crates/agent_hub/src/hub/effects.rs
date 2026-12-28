//! Does what the core decides, after what it decided is saved.

use std::sync::Arc;

use agent_hub_client::{Project, now_ms};
use anyhow::Result;
use hc_client::{HcClient, HcEvent};

use super::library::ask;
use super::{Hub, Input, SCREEN_LINES, Status};
use crate::clis;
use crate::core::{
    Answer as CoreAnswer, Effect, Launch, Launched, NotLaunched, SeatStart, Sent, Ticket,
};
use crate::facts::TakenOut;
use crate::herdr::{self, HerdrEvent};
use crate::launch;

impl Hub {
    pub(super) fn do_effects(&mut self) {
        if let Err(error) = self.flush_effects() {
            log::error!("saving the hub's state: {error:#}");
            self.status = Status::Failed;
        }
    }

    pub(super) fn flush_effects(&mut self) -> Result<()> {
        let effects = self.core.take_effects(now_ms());
        self.store.persist(&effects)?;
        for effect in effects {
            match effect {
                Effect::Save(_)
                | Effect::SavePlan(_)
                | Effect::SaveHub(_)
                | Effect::SaveMessage(_)
                | Effect::SavePoint(_)
                | Effect::ForgetPoint(_)
                | Effect::ForgetMessage(_) => {}
                Effect::Do { ticket, root, job } => {
                    let inputs = self.inputs.clone();
                    let (stop, stopped) = smol::channel::bounded(1);
                    self.stops.insert(ticket, stop);
                    let repositories = self.repositories.clone();
                    smol::spawn(async move {
                        let result = repositories
                            .run(&root, job, stopped)
                            .await
                            .map_err(|error| format!("{error:#}"));
                        if inputs.send(Input::Done(ticket, result)).is_err() {
                            log::debug!("the hub ended before a job was done");
                        }
                    })
                    .detach();
                }
                Effect::Answer(ticket, answer) => {
                    if let Some((client, call)) = self.awaited.remove(&ticket) {
                        let reply = answer.map_err(anyhow::Error::msg).and_then(|answer| {
                            Ok(match answer {
                                CoreAnswer::Started(started) => serde_json::to_value(started)?,
                                CoreAnswer::Plan(plan) => serde_json::to_value(plan)?,
                                CoreAnswer::Permitted(permitted) => {
                                    serde_json::to_value(permitted)?
                                }
                            })
                        });
                        self.reply(client, call, reply);
                    }
                }
                Effect::Send {
                    terminal,
                    text,
                    only_if_idle,
                    cli,
                } => self.in_herdr(async move |herdr| {
                    let sent = match &herdr {
                        Some(herdr) => {
                            herdr::send(herdr, &terminal.address, &text, only_if_idle, cli).await
                        }
                        None => Sent::NotNow,
                    };
                    Some(Input::Sent(terminal, sent))
                }),
                Effect::Launch(ticket, launch) => self.launch(ticket, launch),
                Effect::ReadUse { start, since_ms } => {
                    self.read_use(start, since_ms);
                    // It used some of the limits as well.
                    self.ask_clis(now_ms());
                }
                Effect::ReadScreen(address) => self.read_screen(address, None),
                Effect::LookWhyStopped { address, cli } => {
                    let mut installed = self.clis.installed.programs.iter();
                    let program = installed.find(|it| Some(it.cli.id) == cli.as_deref());
                    self.read_screen(address, program.cloned());
                }
                Effect::End(address) => self.in_herdr(async move |herdr| {
                    if let Some(herdr) = &herdr {
                        herdr::end(herdr, &address).await;
                    }
                    None
                }),
                Effect::Label { address, labels } => self.in_herdr(async move |herdr| {
                    let record = herdr::label(&herdr?, &address, &labels).await?;
                    let changed = HerdrEvent::Changed(HcEvent::Upsert(record));
                    Some(Input::Herdr(changed))
                }),
                Effect::Stop(ticket) => {
                    self.stops.remove(&ticket);
                }
                Effect::ClearSessions { in_use } => {
                    launch::clear_sessions(self.location.directory(), &in_use);
                }
            }
        }
        Ok(())
    }

    /// `asked`: the CLI that says first what is left of the user's limits.
    fn read_screen(&self, address: String, asked: Option<Arc<clis::Program>>) {
        let inputs = self.inputs.clone();
        let path = self.clis.installed.path.clone();
        self.in_herdr(async move |herdr| {
            if let Some(cli) = asked {
                ask(cli, &path, &inputs).await;
            }
            let screen = match &herdr {
                Some(herdr) => herdr::read_screen(herdr, &address, SCREEN_LINES).await,
                None => String::new(),
            };
            Some(Input::ScreenRead(address, screen))
        })
    }

    fn read_use(&mut self, start: SeatStart, since_ms: u64) {
        // At once, as the folder goes with its agent.
        let session = launch::session(self.location.directory(), start.start);
        let conversations = agent_launch::conversations(&session);
        if conversations.is_empty() {
            return;
        }
        let inputs = self.inputs.clone();
        self.reads_of_use += 1;
        smol::spawn(async move {
            let cli = start.cli;
            let folder = start.folder.clone();
            let read = move || {
                let mut usage = agent_launch::usage(cli, &conversations, since_ms)?;
                if let Some(usage) = &mut usage
                    && let Some(folder) = folder
                {
                    usage.conversation = usage
                        .conversation
                        .take()
                        .filter(|id| agent_launch::can_go_on(cli, id, &folder));
                }
                anyhow::Ok(usage)
            };
            let usage = smol::unblock(read).await.unwrap_or_else(|error| {
                log::warn!("{error:#}");
                None
            });
            if inputs.send(Input::Used(start, usage)).is_err() {
                log::debug!("the hub ended before it knew what was used");
            }
        })
        .detach();
    }

    fn launch(&mut self, ticket: Ticket, mut launch: Launch) {
        let location = self.location.clone();
        if launch.machine.is_none()
            && !matches!(launch.program, crate::core::Program::Command(_))
            && let Some(path) = self.clis.installed.path.to_str()
        {
            launch
                .environment
                .entry("PATH".into())
                .or_insert_with(|| path.to_owned());
        }
        if launch.machine.is_none()
            && let Some((name, folder)) = location.environment()
        {
            let folder = folder.to_string_lossy().into_owned();
            launch.environment.insert(name.to_owned(), folder);
        }
        let project = launch.directory.as_deref().map(Project::of);
        let mut recent = None;
        let mut taken_out = TakenOut::none();
        if let Some(project) = &project {
            self.look_over_facts(project);
            recent = self.core.recent_work(project.id());
            taken_out = self.taken_out(project.id()).clone();
        }
        self.in_herdr(async move |herdr| {
            let Some(herdr) = herdr else {
                let error = NotLaunched::Unreachable("Herdr is not running".into());
                return Some(Input::Launched(ticket, Err(error)));
            };
            let (prepared, launch) = smol::unblock(move || {
                let prepared = launch::prepare(&location, ticket, &launch, recent, &taken_out);
                (prepared, launch)
            })
            .await;
            let launched = match prepared {
                Ok(prepared) => {
                    herdr::launch(&herdr, &launch, &prepared.line)
                        .await
                        .map(|record| Launched {
                            record,
                            has_message: prepared.has_message,
                            resumed: prepared.resumed,
                        })
                }
                Err(error) => Err(NotLaunched::Refused(format!("{error:#}"))),
            };
            Some(Input::Launched(ticket, launched))
        })
    }

    /// Herdr takes its time, for example until the user has stopped typing.
    fn in_herdr<F>(&self, work: impl FnOnce(Option<HcClient>) -> F)
    where
        F: Future<Output = Option<Input>> + Send + 'static,
    {
        let work = work(self.herdr.clone());
        let inputs = self.inputs.clone();
        smol::spawn(async move {
            if let Some(input) = work.await
                && inputs.send(input).is_err()
            {
                log::debug!("the hub ended before Herdr was done");
            }
        })
        .detach();
    }
}
