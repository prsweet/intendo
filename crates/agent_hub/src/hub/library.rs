//! What the hub knows from the user's files and from the CLIs.

use agent_launch::AgentCli;

use super::*;

impl Hub {
    /// Reads what is saved for a project right away the first time, as the call
    /// that needs it is waiting.
    pub(super) fn follow_files(&mut self, directory: &Path) {
        let project = agent_hub_client::Project::of(directory);
        if !self.followed.insert(project.id().to_owned()) {
            return;
        }
        self.read_files(project.root());
        let watch = files::Work::Watch(project.id().to_owned(), project.root().to_owned());
        if self.files.send(watch).is_err() {
            log::error!("nobody follows the saved files any more");
        }
    }

    pub(super) fn read_files(&mut self, directory: &Path) {
        let project = agent_hub_client::Project::of(directory);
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
        let root = agent_hub_client::Project::of(directory).root().to_owned();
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
