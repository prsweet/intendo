//! What clients ask for.

use agent_files::Memory;
use agent_hub_client::{
    About, BranchScreen, ChooseAgent, HearUser, History, LeadProject, MyWork, Project, Role,
    SaveRunCommand, SendComments, SetBudget, StepDraft, StepKind, Work, WriteToManager,
};

use super::*;
use crate::core::Memories;
use crate::facts::Facts;
use crate::{checks, launch};

/// The user may have opened an old conversation in this agent, which began with other
/// rules or none.
const RULES_HOLD: &str = "These are your rules. They hold from now on, also where you worked \
                          differently in this conversation before. Tools that you used before may be \
                          missing. That is on purpose, so don't look for a way around it.";

impl Hub {
    pub(super) fn call(&mut self, id: ClientId, message: Message, now_ms: u64) -> Result<Answer> {
        let Message {
            chat,
            id: call,
            method,
            params,
        } = message;
        if method == Hello::METHOD {
            return self.hello(id, read::<Hello>(params)?, now_ms);
        }
        let caller = self
            .clients
            .get(&id)
            .and_then(|client| client.caller.clone())
            .context("the first message has to say who is calling")?;
        if method == agent_hub_client::ChatTerminals::METHOD {
            let query = read::<agent_hub_client::ChatTerminals>(params)?;
            let terminals = self.core.chat_terminals(&caller, &query.program);
            let current = terminals
                .iter()
                .map(|it| it.terminal.clone())
                .collect::<BTreeSet<_>>();
            let client = self.clients.get_mut(&id).context("the client is gone")?;
            client.service = Some(query.program);
            for address in current.difference(&client.linked) {
                self.core.tools_connected(address, now_ms);
            }
            for address in client.linked.difference(&current) {
                self.core.tools_disconnected(address, now_ms);
            }
            client.linked = current;
            return now::<agent_hub_client::ChatTerminals>(terminals);
        }
        if method == Reply::METHOD
            && let Some(chat) = &chat
        {
            // From this call on it is known by its name.
            let number = read::<Reply>(params.clone())?.id;
            self.core.recognise(&caller, chat, &number);
        }
        let caller = self.core.caller_of_chat(caller, chat);
        let callers = agent_hub_client::callers_of(&method);
        let callers = callers.with_context(|| format!("the hub does not know {method}"))?;
        self.core.may_call(&caller, callers)?;
        if let Ok((_, project)) = self.core.place_of(&caller, None) {
            self.follow_files(project.root());
        }
        match method.as_str() {
            History::METHOD => self.lookup_history(id, call, &caller, read(params)?),
            WatchProject::METHOD => {
                let watch = read::<WatchProject>(params)?;
                self.ask_clis(now_ms);
                let (directory, _) = self.core.place_of(&caller, watch.directory.as_deref())?;
                self.follow_files(&directory);
                let state = self.core.state_for(&caller, &directory);
                // A service watches for all its chats. One of them only looks.
                if let Some(client) = self.clients.get_mut(&id)
                    && client.caller.as_ref() == Some(&caller)
                {
                    client
                        .watched
                        .retain(|watched| watched.state.project != state.project);
                    client.watched.push(Watched {
                        directory,
                        is_own: watch.directory.is_none(),
                        state: state.clone(),
                    });
                }
                now::<WatchProject>(state)
            }
            StartAgent::METHOD => {
                let start = read::<StartAgent>(params)?;
                if let Some(directory) = &start.directory {
                    self.follow_files(directory);
                }
                if let AgentProgram::Agent(choice) = &start.program
                    && start.machine.is_none()
                {
                    let (directory, _) = self.core.place_of(&caller, start.directory.as_deref())?;
                    self.save_new(&directory, choice)?;
                }
                let ticket = self.core.start(&caller, start, now_ms)?;
                self.later(ticket, id, call)
            }
            StartManager::METHOD => {
                let start = read::<StartManager>(params)?;
                self.follow_files(&start.directory);
                self.save_new(&start.directory, &start.who)?;
                let ticket = self.core.start_manager(start, now_ms)?;
                self.later(ticket, id, call)
            }
            ListRunning::METHOD => now::<ListRunning>(self.core.running()),
            NameAgent::METHOD => {
                now::<NameAgent>(self.core.name_agent(&caller, &read(params)?, now_ms)?)
            }
            StopAgent::METHOD => {
                let stop = read::<StopAgent>(params)?;
                now::<StopAgent>(self.core.stop(&caller, &stop.agent)?)
            }
            HearUser::METHOD => {
                read::<HearUser>(params)?;
                now::<HearUser>(self.core.hear_user(&caller)?)
            }
            Ask::METHOD => now::<Ask>(self.core.ask(&caller, read(params)?, now_ms)?),
            Reply::METHOD => {
                let Reply { id, text } = read(params)?;
                now::<Reply>(self.core.reply(&caller, id, &text, now_ms)?)
            }
            ProposePlan::METHOD => {
                let proposal = read::<ProposePlan>(params)?;
                let steps = proposal.branches.iter().flat_map(|branch| &branch.steps);
                self.check_commands(&caller, steps)?;
                now::<ProposePlan>(self.core.propose(&caller, proposal, now_ms)?)
            }
            DecidePlan::METHOD => {
                let decide = read::<DecidePlan>(params)?;
                let agents = self.core.agents_to_save(&decide)?;
                if !agents.is_empty() {
                    let root = self.core.root_of(decide.id)?;
                    self.save_agents(&root, agents)?;
                }
                now::<DecidePlan>(self.core.decide_plan(decide, now_ms)?)
            }
            SetBudget::METHOD => now::<SetBudget>(self.core.set_budget(read(params)?, now_ms)?),
            ChooseAgent::METHOD => {
                let choose = read::<ChooseAgent>(params)?;
                let agents = self.core.agent_of_choice(&choose)?;
                let root = self.core.root_of(choose.plan)?;
                self.save_agents(&root, agents)?;
                now::<ChooseAgent>(self.core.choose_agent(choose, now_ms)?)
            }
            SaveRunCommand::METHOD => {
                let SaveRunCommand { directory, command } = read(params)?;
                files::project(&directory)?.save_run(&command)?;
                self.read_files(&directory);
                now::<SaveRunCommand>(())
            }
            DecideBranch::METHOD => {
                let ticket = self.core.decide_branch(&caller, read(params)?, now_ms)?;
                self.later(ticket, id, call)
            }
            ChangeBranch::METHOD => {
                let change = read::<ChangeBranch>(params)?;
                self.check_commands(&caller, change.steps.iter())?;
                let (root, agents) = self.core.agents_of_change(&caller, &change)?;
                self.save_agents(&root, agents)?;
                now::<ChangeBranch>(self.core.change_branch(&caller, change, now_ms)?)
            }
            ChangePlan::METHOD => {
                let change = read::<ChangePlan>(params)?;
                let steps = change.branches.iter().flat_map(|branch| &branch.steps);
                self.check_commands(&caller, steps)?;
                now::<ChangePlan>(self.core.change_plan(&caller, change, now_ms)?)
            }
            DecideStep::METHOD => {
                now::<DecideStep>(self.core.decide_step(&caller, read(params)?, now_ms)?)
            }
            SendComments::METHOD => {
                now::<SendComments>(self.core.send_comments(read(params)?, now_ms)?)
            }
            TryOut::METHOD => {
                let try_out = read::<TryOut>(params)?;
                let (root, agents) = self.core.agents_to_try(&caller, &try_out)?;
                self.save_agents(&root, agents)?;
                now::<TryOut>(self.core.try_out(&caller, try_out, now_ms)?)
            }
            Finish::METHOD => {
                let mut finish = read::<Finish>(params)?;
                let saved = finish.screen.take().and_then(|mut screen| {
                    let (plan, step, who) = self.core.screen_for(&caller)?;
                    if !screen.fits() {
                        return None;
                    }
                    let changes = std::mem::take(&mut screen.changes);
                    let file = self.store.screens.save(plan, &screen)?;
                    let kept = BranchScreen {
                        step,
                        who: Some(who),
                        commit: None,
                        done_ms: now_ms,
                        file,
                        changes,
                        joined: false,
                    };
                    Some((plan, kept))
                });
                let screen = saved.as_ref().map(|(_, screen)| screen.clone());
                if let Err(error) = self.core.finish(&caller, finish, screen, now_ms) {
                    if let Some((plan, screen)) = saved {
                        self.store.screens.discard(plan, &screen.file);
                    }
                    return Err(error);
                }
                now::<Finish>(())
            }
            AskManager::METHOD => {
                now::<AskManager>(self.core.ask_manager(&caller, read(params)?, now_ms)?)
            }
            Tell::METHOD => now::<Tell>(self.core.tell(&caller, read(params)?, now_ms)?),
            Remember::METHOD => {
                let remember = read::<Remember>(params)?;
                let fact = self.core.remember(&caller, &remember, now_ms)?;
                let memories = self.core.memories(&caller)?;
                let root = match &memories {
                    Some(saved) => saved.root.clone(),
                    None => self.core.place_of(&caller, None)?.1.root().to_owned(),
                };
                let memory = match remember.about {
                    About::Branch => None,
                    About::Project => Some(Memory::Project),
                    About::Yourself => {
                        let saved = memories
                            .as_ref()
                            .context("This chat has no private memory. Keep only project facts.")?;
                        Some(Memory::Agent(&saved.name))
                    }
                };
                if let Some(memory) = memory {
                    let files = files::project(&root)?;
                    if let Some(quoted) = &remember.instead_of {
                        files.take_back(memory, quoted)?;
                    }
                    if let Some(fact) = fact {
                        files.remember(memory, &fact)?;
                    }
                }
                now::<Remember>(())
            }
            LeadProject::METHOD => {
                let lead = read::<LeadProject>(params)?;
                let work = match self.core.lead_project(&caller, &lead, now_ms)? {
                    Some(text) => Work { text },
                    None => self.my_work(&caller)?,
                };
                now::<LeadProject>(work)
            }
            MyWork::METHOD => {
                read::<MyWork>(params)?;
                now::<MyWork>(self.my_work(&caller)?)
            }
            WriteToManager::METHOD => {
                let write = read::<WriteToManager>(params)?;
                now::<WriteToManager>(self.core.write_to_manager(write, now_ms)?)
            }
            TellUser::METHOD => {
                now::<TellUser>(self.core.tell_user(&caller, read(params)?, now_ms)?)
            }
            AskPermission::METHOD => {
                let ticket = self.core.ask_permission(&caller, read(params)?, now_ms)?;
                self.later(ticket, id, call)
            }
            AnswerPermission::METHOD => {
                now::<AnswerPermission>(self.core.answer_permission(read(params)?, now_ms)?)
            }
            WaitForRequest::METHOD => {
                let wait = read::<WaitForRequest>(params)?;
                let shown = self.core.request_to_show(&caller, wait.id, now_ms)?;
                self.waits.push(Wait {
                    client: id,
                    shown,
                    call,
                    request: wait.id,
                    until_ms: now_ms.saturating_add(wait.seconds.saturating_mul(1_000)),
                });
                Ok(Answer::Later)
            }
            AnswerLater::METHOD => {
                let AnswerLater { id: request } = read(params)?;
                // Who has stopped waiting would otherwise count as told.
                self.waits
                    .retain(|wait| wait.client != id || wait.request != request);
                now::<AnswerLater>(self.core.answer_later(&caller, request)?)
            }
            ExitHub::METHOD => {
                if !self.is_all_saved() {
                    bail!("the hub is in the middle of something");
                }
                log::info!("making room for a newer program");
                self.is_over = true;
                now::<ExitHub>(())
            }
            _ => bail!("the hub does not know {method}"),
        }
    }

    fn later(&mut self, ticket: Ticket, client: ClientId, call: u64) -> Result<Answer> {
        self.awaited.insert(ticket, (client, call));
        Ok(Answer::Later)
    }

    /// What everybody who comes to a project should know, whoever started them.
    fn known_of(&mut self, project: &Project) -> Result<Vec<String>> {
        self.look_over_facts(project);
        let facts = files::project(project.root())?.memory(Memory::Project)?;
        let facts = Facts::new(&facts, self.taken_out(project.id())).to_string();
        let recent = self.core.recent_work(project.id());
        let facts = match facts.trim().is_empty() {
            // Often the first chat that comes here is an old one, which knows a lot.
            true => "Nobody has told Intendo yet what the user decided about this project. If you \
                     know such decisions from this conversation, call `remember` for each that \
                     still holds, with the user's own words."
                .to_owned(),
            false => format!(
                "What is known about this project. What the user decided holds until they decide \
                 otherwise:\n{facts}"
            ),
        };
        Ok(std::iter::once(facts).chain(recent).collect())
    }

    fn my_work(&mut self, caller: &Caller) -> Result<Work> {
        let mut parts = self.core.recall(caller, now_ms())?;
        if self.core.adopted_manager(caller) {
            let (_, project) = self.core.place_of(caller, None)?;
            let files = files::project(project.root())?;
            let rules = Role::ProjectManager.instructions();
            parts.insert(0, format!("{RULES_HOLD}\n\n{rules}"));
            parts.push(files.manager_notes()?);
            parts.extend(self.known_of(&project)?);
            parts.push("The user brought this chat along to lead. What they said about who does what counts more than these rules, also where they want you to do some of the work yourself. The rest of the rules holds.".into());
            parts.push("Use `remember` only for project facts. If you do not have tools such as `try_out` now, tell the user to start this CLI again in the same terminal and to resume this conversation. You lead the project all the same.".into());
            parts.retain(|part| !part.trim().is_empty());
        } else if let Some(Memories {
            root,
            name,
            role,
            start,
        }) = self.core.memories(caller)?
        {
            let directory = self.location.directory();
            let session = start.map(|start| launch::session(directory, start));
            let files = files::project(&root)?;
            let project = Project::of(&root);
            self.look_over_facts(&project);
            let taken_out = self.taken_out(project.id());
            let session = session.as_deref();
            let rules = launch::recalled_rules(&files, &name, role, session, taken_out)?;
            if !rules.trim().is_empty() {
                parts.insert(0, format!("{RULES_HOLD}\n\n{rules}"));
            }
            if role == Role::ProjectManager {
                parts.extend(self.core.recent_work(project.id()));
            }
        } else {
            let (_, project) = self.core.place_of(caller, None)?;
            parts.extend(self.known_of(&project)?);
        }
        if parts.is_empty() {
            parts.push("Intendo keeps nothing for you. Ask the user.".to_owned());
        }
        Ok(Work {
            text: parts.join("\n\n"),
        })
    }

    fn hello(&mut self, id: ClientId, hello: Hello, now_ms: u64) -> Result<Answer> {
        let is_replaced = self.program.is_replaced() && self.is_all_saved();
        let welcome = Welcome {
            protocol: PROTOCOL,
            restarting: is_replaced,
        };
        if is_replaced {
            log::info!("making room for a newer hub");
            self.is_over = true;
            return now::<Hello>(welcome);
        }
        let caller = match hello.client {
            ClientKind::AgentTools { terminal } => Caller::Agent(terminal),
            ClientKind::Assistant { name, directory } => Caller::Assistant {
                name,
                directory,
                chat: None,
            },
            ClientKind::Editor => Caller::Editor,
        };
        let client = self.clients.get_mut(&id).context("the client is gone")?;
        if client.caller.is_some() {
            bail!("the hub knows who is calling already");
        }
        client.caller = Some(caller.clone());
        if let Caller::Agent(address) = &caller {
            self.core.speaks_for_itself(address);
            self.core.tools_connected(address, now_ms);
        }
        now::<Hello>(welcome)
    }
}

impl Hub {
    /// Refuses a check that could never run, such as a sentence about what to test.
    fn check_commands<'a>(
        &mut self,
        caller: &Caller,
        steps: impl Iterator<Item = &'a StepDraft>,
    ) -> Result<()> {
        // The editor proposes nothing, and has no folder of its own.
        if *caller == Caller::Editor {
            return Ok(());
        }
        let (_, project) = self.core.place_of(caller, None)?;
        // Checks run with the environment of the hub.
        let path = std::env::var_os("PATH").unwrap_or_default();
        for step in steps {
            if let StepKind::Write {
                check: Some(command),
            } = &step.kind
                && let Some(word) = checks::missing_program(project.root(), command, &path)
            {
                bail!(
                    "the check of step `{}` starts with `{word}`, which is no program. A check \
                     is a shell command, run as it is, such as `python3 -m unittest`",
                    step.id
                );
            }
        }
        Ok(())
    }
}

fn read<C: serde::de::DeserializeOwned>(params: Value) -> Result<C> {
    serde_json::from_value(params).context("the message is not what the hub expects")
}

fn now<C: Call>(reply: C::Reply) -> Result<Answer> {
    Ok(Answer::Now(serde_json::to_value(reply)?))
}
