//! Made-up agents, for tests and pictures that have no Herdr.

use super::*;

impl AgentPanel {
    pub fn set_test_manager_below(&mut self, below: bool, cx: &mut Context<Self>) {
        self.herdr.swarm.manager_below = below;
        cx.notify();
    }

    /// Has the agent at `address` show `output` in a terminal, as if it ran. Call
    /// it after the hub said who there is.
    pub fn show_test_agent(
        &mut self,
        address: &str,
        output: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<TerminalId> {
        let terminals = HcTerminals::try_global(cx).context("there are no terminals")?;
        let terminal_id = TerminalId::new();
        let record = hc_terminal::TerminalRecord {
            address: address.to_owned(),
            state: "live".to_owned(),
            labels: [(
                hc_terminal::KEY_LABEL.to_owned(),
                terminal_id.to_key_string(),
            )]
            .into_iter()
            .collect(),
            ..hc_terminal::TerminalRecord::default()
        };
        let agent = self
            .herdr
            .project_agents(cx)
            .and_then(|project| project.agent(address));
        let directory = agent
            .map(|agent| agent.directory.clone())
            .filter(|directory| !directory.as_os_str().is_empty());
        let name = agent.map(|agent| SharedString::from(agent.name.clone()));
        // Its record must not be opened before the terminal is there.
        self.herdr
            .openings
            .insert(address.to_owned(), opening::Opening::Stopped);
        self.insert_display_only_terminal(
            terminal_id,
            directory,
            name,
            None,
            None,
            false,
            false,
            false,
            AgentThreadSource::AgentPanel,
            window,
            cx,
        )?;
        terminals.update(cx, |terminals, cx| terminals.add_test_record(record, cx));
        let terminal = self.terminals[&terminal_id]
            .view
            .read(cx)
            .terminal()
            .clone();
        let output = output.replace('\n', "\r\n");
        terminal.update(cx, |terminal, cx| {
            terminal.write_output(output.as_bytes(), cx)
        });
        self.herdr.openings.remove(address);
        self.show_what_runs(window, cx);
        cx.notify();
        Ok(terminal_id)
    }
}
