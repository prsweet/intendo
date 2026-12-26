//! A panel on a project whose agents and plans are whatever a test says.

use agent_hub_client::{
    Agent, Base, Branch, BranchDraft, InstalledCli, Party, Plan, Role, SavedAgent, default_limit,
};
use gpui::{TestAppContext, VisualTestContext};
use hc_terminal::TerminalRecord;
use workspace::ModalView;

use super::*;

pub(super) struct TestPanel {
    pub(super) panel: Entity<AgentPanel>,
}

impl TestPanel {
    pub(super) async fn open(cx: &mut TestAppContext) -> (Self, VisualTestContext) {
        cx.update(|cx| {
            hc_terminal::init_with_socket(None, cx);
            AgentHubStore::init_test(cx);
        });
        let (panel, mut cx) = crate::agent_panel::tests::setup_visible_panel(cx).await;
        panel.update_in(&mut cx, |panel, window, cx| {
            assert!(panel.offers_agents(cx));
            panel.follow_project(window, cx);
            panel.set_active(true, window, cx);
        });
        cx.run_until_parked();
        (Self { panel }, cx)
    }

    /// What the hub says about the project from now on.
    pub(super) fn set(&self, state: ProjectState, cx: &mut VisualTestContext) {
        let agents = self.panel.read_with(cx, |panel, _| {
            let project = panel.herdr.project.as_ref().unwrap();
            project.agents.clone()
        });
        agents.update(cx, |agents, cx| agents.set_state(Some(state), cx));
        cx.run_until_parked();
    }

    /// Has a program run in Herdr that the editor knows from before.
    pub(super) fn run_agent(&self, address: &str, cx: &mut VisualTestContext) -> Agent {
        let key = TerminalId::new().to_key_string();
        let record = TerminalRecord {
            address: address.into(),
            name: Some(address.into()),
            state: "live".into(),
            labels: [(hc_terminal::KEY_LABEL.to_owned(), key)]
                .into_iter()
                .collect(),
            ..TerminalRecord::default()
        };
        let terminals = cx.update(|_, cx| HcTerminals::try_global(cx).unwrap());
        terminals.update(cx, |terminals, cx| terminals.add_test_record(record, cx));
        Agent {
            address: address.into(),
            name: address.into(),
            ..Agent::default()
        }
    }

    pub(super) fn end_agent(&self, address: &str, cx: &mut VisualTestContext) {
        let ended = TerminalRecord {
            address: address.into(),
            state: "exited".into(),
            ..TerminalRecord::default()
        };
        let terminals = cx.update(|_, cx| HcTerminals::try_global(cx).unwrap());
        terminals.update(cx, |terminals, cx| terminals.add_test_record(ended, cx));
        cx.run_until_parked();
    }

    pub(super) fn show(&self, page: Page, cx: &mut VisualTestContext) {
        self.panel
            .update_in(cx, |panel, window, cx| panel.show_page(page, window, cx));
        cx.run_until_parked();
    }

    pub(super) fn place(&self, cx: &VisualTestContext) -> Place {
        self.panel.read_with(cx, |panel, cx| panel.place(cx))
    }

    pub(super) fn terminal(&self, address: &str, cx: &VisualTestContext) -> TerminalId {
        let terminal_id = self
            .panel
            .read_with(cx, |panel, cx| panel.terminal_at(address, cx));
        terminal_id.unwrap()
    }

    /// The agents on a page, each of which has its terminal.
    pub(super) fn tiles(&self, page: &Page, cx: &VisualTestContext) -> Vec<TerminalId> {
        self.panel.read_with(cx, |panel, _| {
            let tiles = panel.herdr.swarm.tiles(page);
            let ids = tiles.map(|tiles| tiles.terminal_ids()).unwrap_or_default();
            for terminal_id in &ids {
                assert!(panel.terminals.contains_key(terminal_id));
            }
            ids
        })
    }

    pub(super) fn modal<M: ModalView>(&self, cx: &mut VisualTestContext) -> Entity<M> {
        let workspace = self
            .panel
            .read_with(cx, |panel, _| panel.workspace.upgrade().unwrap());
        workspace.read_with(cx, |workspace, cx| workspace.active_modal::<M>(cx).unwrap())
    }
}

/// One proposed plan with these branches, or no plan if there are none.
pub(super) fn project_with_branches(branches: &[&str]) -> ProjectState {
    let draft = |id: &&str| BranchDraft {
        id: BranchId((*id).into()),
        title: (*id).into(),
        goal: String::new(),
        staffing: None,
        manager: None,
        steps: Vec::new(),
        after: Vec::new(),
        from: Base::Project,
        limit: default_limit(),
    };
    let plan = Plan::new(
        PlanId(3),
        "project".into(),
        "Shop".into(),
        Party {
            address: None,
            name: "manager".into(),
        },
        0,
        branches.iter().map(draft).map(Branch::new).collect(),
    );
    ProjectState {
        project: "project".into(),
        connected: true,
        plans: (!branches.is_empty()).then_some(plan).into_iter().collect(),
        ..ProjectState::default()
    }
}

pub(super) fn installed(id: &str, roles: &[Role]) -> InstalledCli {
    InstalledCli {
        id: id.into(),
        name: id.into(),
        roles: roles.to_vec(),
        models: None,
        account: None,
    }
}

pub(super) fn saved(name: &str, cli: Option<&str>) -> SavedAgent {
    SavedAgent {
        name: name.into(),
        cli: cli.map(Into::into),
        ..SavedAgent::default()
    }
}
