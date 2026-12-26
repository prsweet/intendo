//! Does what the core decides, after what it decided is saved.

use anyhow::Result;
use hc_client::HcClient;

use super::{Hub, Input, SCREEN_LINES};
use crate::core::{
    Answer as CoreAnswer, Effect, Launch, Launched, NotLaunched, SeatStart, Sent, Ticket,
};
use crate::herdr;
use crate::launch;

impl Hub {
    pub(super) fn do_effects(&mut self) {
        if let Err(error) = self.flush_effects() {
            log::error!("saving the hub's state: {error:#}");
            self.is_over = true;
        }
    }

    pub(super) fn flush_effects(&mut self) -> Result<()> {
        let effects = self.core.take_effects();
        self.store.persist(&effects)?;
        for effect in effects {
            match effect {
                Effect::Save(_) | Effect::Forget(_) | Effect::SavePlan(_) | Effect::SaveHub(_) => {}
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
                    address,
                    text,
                    only_if_idle,
                    cli,
                } => self.in_herdr(async move |herdr| {
                    let sent = match &herdr {
                        Some(herdr) => herdr::send(herdr, &address, &text, only_if_idle, cli).await,
                        None => Sent::NotNow,
                    };
                    Some(Input::Sent(address, sent))
                }),
                Effect::Launch(ticket, launch) => self.launch(ticket, launch),
                Effect::ReadUse { start, since_ms } => self.read_use(start, since_ms),
                Effect::ReadScreen(address) => self.in_herdr(async move |herdr| {
                    let screen = match &herdr {
                        Some(herdr) => herdr::read_screen(herdr, &address, SCREEN_LINES).await,
                        None => String::new(),
                    };
                    Some(Input::ScreenRead(address, screen))
                }),
                Effect::End(address) => self.in_herdr(async move |herdr| {
                    if let Some(herdr) = &herdr {
                        herdr::end(herdr, &address).await;
                    }
                    None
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

    fn read_use(&self, start: SeatStart, since_ms: u64) {
        // At once, as the folder goes with its agent.
        let session = launch::session(self.location.directory(), start.start);
        let conversations = agent_launch::conversations(&session);
        if conversations.is_empty() {
            return;
        }
        let inputs = self.inputs.clone();
        smol::spawn(async move {
            let cli = start.cli;
            let read = move || agent_launch::spent(cli, &conversations, since_ms);
            match smol::unblock(read).await {
                Ok(Some(spent)) => {
                    if inputs.send(Input::Used(start, spent)).is_err() {
                        log::debug!("the hub ended before it knew what was used");
                    }
                }
                Ok(None) => {}
                Err(error) => log::warn!("{error:#}"),
            }
        })
        .detach();
    }

    fn launch(&self, ticket: Ticket, mut launch: Launch) {
        let location = self.location.clone();
        if launch.machine.is_none()
            && let Some((name, folder)) = location.environment()
        {
            let folder = folder.to_string_lossy().into_owned();
            launch.environment.insert(name.to_owned(), folder);
        }
        self.in_herdr(async move |herdr| {
            let Some(herdr) = herdr else {
                let error = NotLaunched::Unreachable("Herdr is not running".into());
                return Some(Input::Launched(ticket, Err(error)));
            };
            let (prepared, launch) =
                smol::unblock(move || (launch::prepare(&location, ticket, &launch), launch)).await;
            let launched = match prepared {
                Ok(prepared) => {
                    herdr::launch(&herdr, &launch, &prepared.line)
                        .await
                        .map(|record| Launched {
                            record,
                            has_message: prepared.has_message,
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
