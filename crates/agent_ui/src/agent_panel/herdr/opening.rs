//! Gives an agent that runs a terminal here, and keeps track of those that have
//! none though they should.

use agent_hub_store::runs;
use hc_terminal::{HcTerminals, TerminalRecord};

use super::{running::running_agent_title, *};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Opening {
    OnItsWay,
    /// It failed, or the user closed it. It stays so until they ask for it.
    Stopped,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum AgentTile {
    /// An agent of the user's own.
    Shows,
    /// Whoever has a place in a plan. It is shown, but it never becomes one of the
    /// user's terminals, which would list it as their agent long after it ended.
    ShowsPlanAgent,
    /// Its program ended before it could be shown.
    Ended,
}

/// Whether Herdr has said which programs run. Before that, one that is missing
/// must not be taken for one that ended.
pub(super) fn is_known_what_runs(cx: &App) -> bool {
    HcTerminals::try_global(cx).is_some_and(|terminals| {
        let terminals = terminals.read(cx);
        terminals.is_connected() || terminals.records().next().is_some()
    })
}

fn record_at(address: &str, cx: &App) -> Option<TerminalRecord> {
    let terminals = HcTerminals::try_global(cx)?.read(cx);
    let mut records = terminals.records();
    records.find(|record| record.address == address).cloned()
}

fn terminal_of(record: &TerminalRecord) -> Option<TerminalId> {
    TerminalId::from_key_string(HcTerminals::key_of(record)?).ok()
}

impl AgentPanel {
    /// The terminal that an agent has in the editor, if it was opened there before.
    pub(super) fn terminal_at(&self, address: &str, cx: &App) -> Option<TerminalId> {
        terminal_of(&record_at(address, cx)?)
    }

    pub(super) fn agent_address(&self, terminal_id: TerminalId, cx: &App) -> Option<String> {
        let terminals = HcTerminals::try_global(cx)?.read(cx);
        let record = terminals.record(&terminal_id.to_key_string())?;
        Some(record.address.clone())
    }

    /// Gives the agent at this address a terminal here, whoever started it. Returns
    /// `None` if it does not run, or could not be opened the last time.
    pub(super) fn open_agent(
        &mut self,
        address: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<TerminalId> {
        let record = record_at(address, cx)?;
        let known = terminal_of(&record);
        if known.is_some_and(|terminal_id| self.terminals.contains_key(&terminal_id)) {
            self.herdr.openings.remove(address);
            return known;
        }
        if self.herdr.openings.contains_key(address) {
            return known;
        }
        let openings = &mut self.herdr.openings;
        openings.insert(address.to_owned(), Opening::OnItsWay);
        let Some(terminal_id) = known else {
            let terminal_id = TerminalId::new();
            let key = terminal_id.to_key_string();
            let adopted = hc_terminal::adopt(record.address.clone(), key, cx);
            cx.spawn_in(window, async move |this, cx| {
                let adopted = adopted.await;
                this.update_in(cx, |this, window, cx| match adopted {
                    Ok(()) => this.attach(terminal_id, &record, window, cx),
                    Err(error) => {
                        let openings = &mut this.herdr.openings;
                        openings.insert(record.address.clone(), Opening::Stopped);
                        this.show_agent_error(error, cx);
                    }
                })
            })
            .detach_and_log_err(cx);
            return Some(terminal_id);
        };
        self.attach(terminal_id, &record, window, cx);
        Some(terminal_id)
    }

    fn attach(
        &mut self,
        terminal_id: TerminalId,
        record: &TerminalRecord,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let saved = TerminalThreadMetadataStore::try_global(cx)
            .and_then(|store| store.read(cx).entry(terminal_id).cloned());
        let name = record.name.clone().filter(|name| !name.is_empty());
        let name = name.or_else(|| runs(record));
        let custom_title = saved
            .as_ref()
            .and_then(|saved| saved.custom_title.clone())
            .or(name.map(SharedString::from));
        let title = running_agent_title(record, cx);
        let is_elsewhere = record.address.contains('/') || record.cwd.is_empty();
        let working_directory = (!is_elsewhere).then(|| PathBuf::from(&record.cwd));
        let project = self.herdr.project_state(cx);
        let agent = project.and_then(|project| {
            let mut agents = project.agents.iter();
            agents.find(|agent| agent.address == record.address)
        });
        let tile = match agent.and_then(|agent| agent.seat.as_ref()) {
            Some(_) => AgentTile::ShowsPlanAgent,
            None => AgentTile::Shows,
        };
        self.herdr.agent_tiles.insert(terminal_id, tile);
        self.spawn_agent_terminal(
            terminal_id,
            working_directory,
            custom_title,
            Some(title),
            saved.map(|saved| saved.created_at),
            window,
            cx,
        );
    }

    #[cfg(not(test))]
    fn spawn_agent_terminal(
        &mut self,
        terminal_id: TerminalId,
        working_directory: Option<PathBuf>,
        custom_title: Option<SharedString>,
        title: Option<SharedString>,
        created_at: Option<DateTime<Utc>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.spawn_terminal(
            terminal_id,
            working_directory,
            custom_title,
            title,
            created_at,
            false,
            false,
            false,
            AgentThreadSource::AgentPanel,
            window,
            cx,
        );
    }

    /// There is no Herdr in these tests. A program that runs there is stood in
    /// for, and one that does not takes the same way as in the app.
    #[cfg(test)]
    fn spawn_agent_terminal(
        &mut self,
        terminal_id: TerminalId,
        working_directory: Option<PathBuf>,
        custom_title: Option<SharedString>,
        title: Option<SharedString>,
        created_at: Option<DateTime<Utc>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let key = terminal_id.to_key_string();
        let runs = HcTerminals::try_global(cx)
            .is_some_and(|terminals| terminals.read(cx).record(&key).is_some());
        if !runs {
            self.spawn_terminal(
                terminal_id,
                working_directory,
                custom_title,
                title,
                created_at,
                false,
                false,
                false,
                AgentThreadSource::AgentPanel,
                window,
                cx,
            );
            return;
        }
        self.insert_display_only_terminal(
            terminal_id,
            working_directory,
            custom_title,
            title,
            created_at,
            false,
            false,
            false,
            AgentThreadSource::AgentPanel,
            window,
            cx,
        )
        .log_err();
    }

    pub(in crate::agent_panel) fn is_agent_tile(&self, terminal_id: TerminalId) -> bool {
        self.herdr.agent_tiles.contains_key(&terminal_id)
    }

    pub(in crate::agent_panel) fn shows_plan_agent(&self, terminal_id: TerminalId) -> bool {
        self.herdr.agent_tiles.get(&terminal_id) == Some(&AgentTile::ShowsPlanAgent)
    }

    /// Whether `terminal_id` shows somebody of a plan whose program has ended.
    pub(super) fn is_ended_plan_agent(&self, terminal_id: TerminalId, cx: &App) -> bool {
        self.shows_plan_agent(terminal_id) && self.agent_address(terminal_id, cx).is_none()
    }

    /// Nobody can open them again, and a plan has many. Without this they would take up
    /// memory for as long as the window is open.
    pub(super) fn forget_ended_plan_agents(&mut self, cx: &App) {
        let shown = self.terminals.keys().copied();
        let ended = shown
            .filter(|terminal_id| self.is_ended_plan_agent(*terminal_id, cx))
            .collect::<Vec<_>>();
        for terminal_id in ended {
            self.terminals.remove(&terminal_id);
            self.herdr.agent_tiles.remove(&terminal_id);
        }
    }

    /// Whether `terminal_id` was to show an agent, which then turned out to have
    /// ended.
    pub(in crate::agent_panel) fn agent_ended(
        &mut self,
        terminal_id: TerminalId,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(tile) = self.herdr.agent_tiles.get_mut(&terminal_id) else {
            return false;
        };
        *tile = AgentTile::Ended;
        if self.pending_terminal_spawn == Some(terminal_id) {
            self.pending_terminal_spawn = None;
        }
        if let Some(address) = self.agent_address(terminal_id, cx) {
            self.herdr.openings.insert(address, Opening::Stopped);
        }
        cx.notify();
        true
    }

    /// Its terminal is there now, so it can be typed to.
    pub(in crate::agent_panel) fn terminal_opened(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.settle_focus(window, cx);
        self.track_changes(cx);
    }

    pub(in crate::agent_panel) fn terminal_not_opened(
        &mut self,
        terminal_id: TerminalId,
        cx: &mut Context<Self>,
    ) {
        match self.agent_address(terminal_id, cx) {
            Some(address) => {
                self.herdr.openings.insert(address, Opening::Stopped);
            }
            None => {
                self.herdr.swarm.remove(terminal_id);
            }
        }
        cx.notify();
    }

    /// The user ended the agent or let go of it. Until Herdr says so too, it must
    /// not come back by itself.
    pub(in crate::agent_panel) fn terminal_closed(
        &mut self,
        terminal_id: TerminalId,
        cx: &App,
    ) -> Option<TerminalId> {
        if let Some(address) = self.agent_address(terminal_id, cx) {
            self.herdr.openings.insert(address, Opening::Stopped);
        }
        self.herdr.swarm.remove(terminal_id)
    }

    /// In place of a terminal that is not here.
    pub(super) fn render_missing_terminal(
        &self,
        terminal_id: TerminalId,
        cx: &mut Context<Self>,
    ) -> Div {
        let content = v_flex().size_full().items_center().justify_center().gap_2();
        if self.herdr.agent_tiles.get(&terminal_id) == Some(&AgentTile::Ended) {
            return content.child(Label::new("This agent has ended").color(Color::Muted));
        }
        let openings = &self.herdr.openings;
        let stopped = self
            .agent_address(terminal_id, cx)
            .filter(|address| openings.get(address) == Some(&Opening::Stopped));
        match stopped {
            None => content.child(Label::new("Opening…").color(Color::Muted)),
            Some(address) => content
                .child(Label::new("This agent is not open here").color(Color::Muted))
                .child(
                    Button::new("open-again", "Open")
                        .tab_index(0_isize)
                        .style(ButtonStyle::Outlined)
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.show_agent(&address, window, cx)
                        })),
                ),
        }
    }
}

#[cfg(test)]
mod tests {
    use gpui::TestAppContext;

    use super::{super::test_project::*, *};

    #[gpui::test]
    async fn an_agent_that_ended_gets_no_shell_in_its_place(cx: &mut TestAppContext) {
        let (test, mut cx) = TestPanel::open(cx).await;
        let terminal_id = TerminalId::new();
        let ended = TerminalRecord {
            address: "t9".into(),
            ..TerminalRecord::default()
        };
        test.panel.update_in(&mut cx, |panel, window, cx| {
            panel.attach(terminal_id, &ended, window, cx);
        });
        cx.run_until_parked();
        test.panel.read_with(&cx, |panel, _| {
            assert!(!panel.terminals.contains_key(&terminal_id));
            assert_eq!(
                panel.herdr.agent_tiles.get(&terminal_id),
                Some(&AgentTile::Ended)
            );
        });
    }
}
