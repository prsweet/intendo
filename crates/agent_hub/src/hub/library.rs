//! What the hub knows from the user's files and from the CLIs.

use std::ffi::OsStr;

use agent_hub_client::Project;

use super::*;
use crate::facts;

impl Hub {
    /// Reads what is saved for a project right away the first time, as the call
    /// that needs it is waiting.
    pub(super) fn follow_files(&mut self, directory: &Path) {
        // Starts and restored plans can name a folder directly, without a caller's project.
        if agent_worktrees::is_being_removed(directory) {
            return;
        }
        let project = Project::of(directory);
        if !self.followed.insert(project.id().to_owned()) {
            return;
        }
        self.read_files(project.root());
        self.look_over_facts(&project);
        let watch = files::Work::Watch(project.id().to_owned(), project.root().to_owned());
        if self.files.send(watch).is_err() {
            log::error!("nobody follows the saved files any more");
        }
    }

    pub(super) fn taken_out(&self, project: &str) -> &TakenOut {
        static NOTHING: TakenOut = TakenOut::none();
        self.taken_out.get(project).unwrap_or(&NOTHING)
    }

    /// Looks whether the code still has what the facts of a project quote: when it is
    /// opened, when somebody is told the facts, and after every merge. Whoever is told next
    /// hears of it, as nobody waits for this.
    pub(super) fn look_over_facts(&mut self, project: &Project) {
        let id = project.id().to_owned();
        if !self.looks_over_facts.insert(id.clone()) {
            return;
        }
        let root = project.root().to_owned();
        let before = self.taken_out(&id).clone();
        let inputs = self.inputs.clone();
        smol::spawn(async move {
            let taken_out = facts::look_over(&root, &before).await;
            let taken_out = taken_out.unwrap_or_else(|error| {
                log::info!("what the facts of {} quote: {error:#}", root.display());
                None
            });
            if inputs.send(Input::LookedOverFacts(id, taken_out)).is_err() {
                log::debug!("the hub ended while looking over the facts");
            }
        })
        .detach();
    }

    pub(super) fn read_files(&mut self, directory: &Path) {
        let project = Project::of(directory);
        match files::read(project.root()) {
            Ok(files) => self.core.set_files(project.id().to_owned(), files),
            Err(error) => log::warn!(
                "reading what is saved for {}: {error:#}",
                project.root().display()
            ),
        }
    }

    pub(super) fn save_agents(&mut self, root: &Path, agents: Vec<AgentFile>) -> Result<()> {
        if agents.is_empty() {
            return Ok(());
        }
        let files = files::project(root)?;
        for agent in &agents {
            files
                .save_agent(agent, false)
                .with_context(|| format!("saving the new agent {}", agent.name))?;
        }
        self.read_files(root);
        Ok(())
    }

    /// Saves the agent of a call that starts one that does not exist yet.
    pub(super) fn save_new(&mut self, directory: &Path, choice: &AgentChoice) -> Result<()> {
        let AgentChoice::New(new) = choice else {
            return Ok(());
        };
        let root = Project::of(directory).root().to_owned();
        if files::project(&root)?.agent(&new.name)?.is_some() {
            return Ok(());
        }
        let agent = AgentFile {
            name: new.name.clone(),
            description: String::new(),
            program: agent_files::Program::Cli {
                id: new.cli.clone(),
                model: new.model.clone(),
                effort: new.effort.clone(),
            },
            instructions: new.instructions.clone(),
            for_all_projects: false,
        };
        self.save_agents(&root, vec![agent])
    }

    pub(super) fn look_for_clis(&mut self, id: ClientId, message: Message) {
        self.looking_for_clis.push((id, message));
        if self.looking_for_clis.len() != 1 {
            return;
        }
        let scan = self.clis.scan();
        let inputs = self.inputs.clone();
        smol::spawn(async move {
            let found = scan.await;
            if inputs.send(Input::FoundClis(found)).is_err() {
                log::debug!("the hub ended while looking for installed agents");
            }
        })
        .detach();
    }

    pub(super) fn found_clis(&mut self, found: Scan, now_ms: u64) {
        if self.clis.installed.programs != found.programs {
            let changed = self.clis.replace(found);
            self.core.set_clis(self.clis.list());
            // A new watch replaces the old one. Tell its listeners about the change first.
            self.publish();
            for program in changed {
                self.ask_cli(program);
            }
        } else {
            self.clis.installed.path = found.path;
        }
        for (client, message) in std::mem::take(&mut self.looking_for_clis) {
            if self.status != Status::Running {
                break;
            }
            if self.clients.contains_key(&client) {
                let call = message.id;
                let answer = self.call(client, message, now_ms);
                self.finish_call(client, call, answer);
            }
        }
    }

    /// Usage and paused plans need fresh limits even when no program changed.
    pub(super) fn ask_clis(&mut self, now_ms: u64) {
        if now_ms < self.clis_asked_ms.saturating_add(ASK_CLIS_AGAIN_MS) {
            return;
        }
        self.clis_asked_ms = now_ms;
        for program in &self.clis.installed.programs {
            self.ask_cli(program.clone());
        }
    }

    fn ask_cli(&self, program: Arc<clis::Program>) {
        let inputs = self.inputs.clone();
        let path = self.clis.installed.path.clone();
        smol::spawn(async move { ask(program, &path, &inputs).await }).detach();
    }
}

pub(super) async fn ask(program: Arc<clis::Program>, path: &OsStr, inputs: &mpsc::Sender<Input>) {
    let cli = program.cli;
    match agent_launch::offer(&cli, path).await {
        Ok(offer) => {
            if inputs.send(Input::Offer(program, offer)).is_err() {
                log::debug!("the hub ended before {} answered", cli.name);
            }
        }
        Err(error) => log::info!("{error:#}"),
    }
}
