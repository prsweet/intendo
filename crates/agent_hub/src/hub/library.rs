//! What the hub knows from the user's files and from the CLIs.

use agent_hub_client::Project;
use agent_launch::AgentCli;

use super::*;
use crate::facts;

impl Hub {
    /// Reads what is saved for a project right away the first time, as the call
    /// that needs it is waiting.
    pub(super) fn follow_files(&mut self, directory: &Path) {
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

    /// Asks what every CLI offers, unless that was done a moment ago. The answers come
    /// one by one.
    pub(super) fn ask_clis(&mut self, now_ms: u64) {
        if now_ms < self.clis_asked_ms.saturating_add(ASK_CLIS_AGAIN_MS) {
            return;
        }
        self.clis_asked_ms = now_ms;
        for cli in self.clis.installed() {
            let cli = *cli;
            let inputs = self.inputs.clone();
            smol::spawn(async move { ask(&cli, &inputs).await }).detach();
        }
    }
}

pub(super) async fn ask(cli: &AgentCli, inputs: &mpsc::Sender<Input>) {
    match agent_launch::offer(cli).await {
        Ok(offer) => {
            if inputs.send(Input::Offer(cli.id.to_owned(), offer)).is_err() {
                log::debug!("the hub ended before {} answered", cli.name);
            }
        }
        Err(error) => log::info!("{error:#}"),
    }
}
