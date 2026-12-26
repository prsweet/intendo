//! A terminal for the user in the folder of a branch, to try what the branch does. It is
//! on the page of the branch, beside those who work there.

use agent_hub_store::{
    branch_of_terminal, branch_terminal_labels, branch_terminals, end_terminals,
};

use super::{
    start::{SHELL, with_shell_after},
    *,
};

impl AgentPanel {
    /// The branch that this terminal of the user's was opened in, if in any.
    pub(super) fn branch_of_user_terminal(
        &self,
        terminal_id: TerminalId,
        cx: &App,
    ) -> Option<(PlanId, BranchId)> {
        let terminals = HcTerminals::try_global(cx)?.read(cx);
        branch_of_terminal(terminals.record(&terminal_id.to_key_string())?)
    }

    /// Starts `command` or only a shell in the folder of the branch. There is one with a
    /// command at a time, as two would want the same port. The page shows it once Herdr
    /// has it.
    pub(super) fn open_terminal_in_branch(
        &mut self,
        plan: PlanId,
        branch: &BranchId,
        command: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Task<Result<()>> {
        let folder = self
            .branch(plan, branch, cx)
            .and_then(|branch| Some(branch.place.as_ref()?.folder.clone()));
        let Some(folder) = folder else {
            return Task::ready(Err(anyhow!("This branch has no folder")));
        };
        self.show_branch(plan, branch, window, cx);

        let before = branch_terminals(plan, branch, cx).into_iter();
        let before = before.filter(|terminal| command.is_some() && terminal.runs.is_some());
        let before = before.collect::<Vec<_>>();
        let shown_before = before
            .iter()
            .filter_map(|terminal| self.terminal_at(&terminal.address, cx))
            .collect::<Vec<_>>();
        let ended = end_terminals(before, cx);

        let terminal_id = TerminalId::new();
        let page = Page::Branch(plan, branch.clone());
        let tiles = self.herdr.swarm.tiles_mut(page);
        tiles.maximized = None;
        tiles.focus(terminal_id);
        let labels = branch_terminal_labels(plan, branch, command.clone());
        let environment = self.program_environment(Some(&folder), cx);
        cx.spawn_in(window, async move |this, cx| {
            ended.await?;
            this.update_in(cx, |this, window, cx| {
                for terminal_id in shown_before {
                    this.close_terminal(terminal_id, window, cx);
                }
            })?;
            let command = hc_terminal::CommandLine {
                line: command.map_or(SHELL.to_owned(), |command| with_shell_after(&command)),
                working_directory: Some(folder),
                environment: environment.await,
                labels,
            };
            cx.update(|_, cx| hc_terminal::run(terminal_id.to_key_string(), command, cx))?
                .await
        })
    }
}

#[cfg(test)]
mod tests {
    use agent_hub_client::{Agent, BranchState, PlanState, Seat, StepId};
    use gpui::{TestAppContext, VisualTestContext};
    use hc_terminal::TerminalRecord;

    use super::{super::test_project::*, *};

    /// Has one run as if it had been opened from the page of the branch.
    fn run_in_branch(address: &str, plan: PlanId, branch: &BranchId, cx: &mut VisualTestContext) {
        let mut labels = branch_terminal_labels(plan, branch, Some("npm run dev".into()));
        let key = TerminalId::new().to_key_string();
        labels.insert(hc_terminal::KEY_LABEL.to_owned(), key);
        let record = TerminalRecord {
            address: address.into(),
            state: "live".into(),
            labels: labels.into_iter().collect(),
            ..TerminalRecord::default()
        };
        let terminals = cx.update(|_, cx| HcTerminals::try_global(cx).unwrap());
        terminals.update(cx, |terminals, cx| terminals.add_test_record(record, cx));
        cx.run_until_parked();
    }

    #[gpui::test]
    async fn the_users_terminal_is_on_the_page_of_its_branch(cx: &mut TestAppContext) {
        let (test, mut cx) = TestPanel::open(cx).await;
        let mut state = project_with_branches(&["api"]);
        state.plans[0].state = PlanState::Running;
        let plan = state.plans[0].id;
        let api = BranchId("api".into());
        let writer = Agent {
            seat: Some(Seat::Employee {
                plan,
                branch: api.clone(),
                step: StepId("code".into()),
            }),
            ..test.run_agent("t1", &mut cx)
        };
        state.agents = vec![writer];
        test.set(state.clone(), &mut cx);
        let page = Page::Branch(plan, api.clone());
        test.show(page.clone(), &mut cx);

        run_in_branch("t2", plan, &api, &mut cx);
        let [writer, terminal] = ["t1", "t2"].map(|address| test.terminal(address, &cx));
        assert_eq!(test.tiles(&page, &cx), [writer, terminal]);
        test.panel.read_with(&cx, |panel, cx| {
            let title = panel.terminals[&terminal].title(cx);
            assert_eq!(title, "npm run dev");
            assert!(!panel.herdr.tracked.contains_key(&terminal));
        });

        // It stays when everything is done, as the user is trying it.
        state.agents.clear();
        state.plans[0].branches[0].state = BranchState::Ready {
            summary: "Added".into(),
        };
        test.set(state.clone(), &mut cx);
        assert_eq!(test.tiles(&page, &cx), [terminal]);
        assert!(cx.debug_bounds("finished-branch").is_none());
        test.show(Page::Own, &mut cx);
        assert!(test.tiles(&Page::Own, &cx).is_empty());

        test.panel.update_in(&mut cx, |panel, window, cx| {
            panel.show_agent("t2", window, cx);
            assert_eq!(panel.active_terminal_id(), Some(terminal));
        });
        assert_eq!(test.place(&cx), Place::Page(page));

        // Once the page is gone, it is still one of the user's.
        state.plans[0].state = PlanState::Done;
        test.set(state, &mut cx);
        test.panel.read_with(&cx, |panel, cx| {
            let own = Place::Page(Page::Own);
            assert_eq!(panel.place_of_terminal(terminal, cx), own);
        });
    }
}
