//! What the user is told about without having asked: in the window with a toast,
//! and with a notification of the system when they are somewhere else.

use agent_hub_client::{Branch, Overlap, SavedAgent};

use super::*;

/// What a click on a notification shows.
enum Subject {
    Plan(PlanId),
    Branch(PlanId, BranchId),
    Agent(String),
}

impl AgentPanel {
    pub(super) fn handle_news(
        &mut self,
        news: &ProjectAgentsEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match news {
            ProjectAgentsEvent::AgentsAdded(added) => self.show_added(added, cx),
            ProjectAgentsEvent::FilesOverlap(overlaps) => self.show_overlaps(overlaps, cx),
            ProjectAgentsEvent::PlanProposed(plan) => {
                self.reveal_plan(*plan, cx);
                let Some(title) = self.plan(*plan, cx).map(|plan| plan.title.clone()) else {
                    return;
                };
                let message = format!("{title}: the plan waits for you");
                self.notify_user(Subject::Plan(*plan), message, window, cx);
            }
            ProjectAgentsEvent::AgentNeedsUser(address) => {
                let agent = self
                    .herdr
                    .project_agents(cx)
                    .and_then(|project| project.agent(address));
                let Some((agent, need)) =
                    agent.and_then(|agent| Some((agent, agent_hub_store::need_in_words(agent)?)))
                else {
                    return;
                };
                let message = format!("{} {need}", agent.name);
                self.notify_user(Subject::Agent(address.clone()), message, window, cx);
            }
            ProjectAgentsEvent::BranchReady(plan, branch) => {
                self.notify_about_branch(*plan, branch, "is ready", window, cx)
            }
            ProjectAgentsEvent::MergeRefused(plan, branch) => {
                self.notify_about_branch(*plan, branch, "was not merged", window, cx)
            }
            ProjectAgentsEvent::BranchFailed(plan, branch) => {
                self.notify_about_branch(*plan, branch, "failed", window, cx)
            }
        }
    }

    fn notify_about_branch(
        &self,
        plan: PlanId,
        branch: &BranchId,
        what: &str,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(Branch { title, .. }) = self.branch(plan, branch, cx) {
            let message = format!("{title} {what}");
            self.notify_user(Subject::Branch(plan, branch.clone()), message, window, cx);
        }
    }

    /// Reaches the user outside of the window. Inside they see it anyway.
    fn notify_user(
        &self,
        subject: Subject,
        message: String,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let settings = AgentSettings::get_global(cx);
        if window.is_window_active()
            || settings.notify_when_agent_waiting == NotifyWhenAgentWaiting::Never
        {
            return;
        }
        window.request_attention();
        let tag = match &subject {
            Subject::Plan(plan) => format!("plan-{plan}"),
            Subject::Branch(plan, branch) => format!("branch-{plan}-{branch}"),
            Subject::Agent(address) => format!("agent-{address}"),
        };
        let project = self
            .project_folder(cx)
            .and_then(|folder| Some(folder.file_name()?.to_string_lossy().into_owned()))
            .unwrap_or_default();
        let workspace = self.workspace.clone();
        let window = window.window_handle().downcast::<MultiWorkspace>();
        crate::system_notifications::show(
            cx,
            NotificationTag::new(format!("{project}-{tag}")),
            message.into(),
            project.into(),
            move |cx| {
                let Some(window) = window else { return };
                cx.activate(true);
                window
                    .update(cx, |multi_workspace, window, cx| {
                        window.activate_window();
                        let Some(workspace) = workspace.upgrade() else {
                            return;
                        };
                        multi_workspace.activate(workspace.clone(), None, window, cx);
                        workspace.update(cx, |workspace, cx| {
                            workspace.focus_panel::<AgentPanel>(window, cx);
                            if let Some(panel) = workspace.panel::<AgentPanel>(cx) {
                                panel.update(cx, |panel, cx| panel.show(&subject, window, cx));
                            }
                        });
                    })
                    .log_err();
            },
        );
    }

    fn show(&mut self, subject: &Subject, window: &mut Window, cx: &mut Context<Self>) {
        match subject {
            Subject::Plan(plan) => {
                self.reveal_plan(*plan, cx);
                self.show_manager(window, cx);
            }
            Subject::Branch(plan, branch) => self.show_branch(*plan, branch, window, cx),
            Subject::Agent(address) => self.show_agent(address, window, cx),
        }
    }

    /// Whether the hub tells the user about this agent, so that its terminal need not.
    pub(in crate::agent_panel) fn is_spoken_for(&self, terminal_id: TerminalId, cx: &App) -> bool {
        let agent = self
            .agent_address(terminal_id, cx)
            .zip(self.herdr.project_agents(cx))
            .and_then(|(address, project)| project.agent(&address));
        agent.is_some_and(|agent| {
            let asks = terminal_agent_status(terminal_id, cx)
                == ui::AgentThreadStatus::WaitingForConfirmation;
            // Of those in a plan only what their branch comes to is of interest.
            agent.seat.is_some() || asks
        })
    }

    fn show_added(&self, added: &[SavedAgent], cx: &mut Context<Self>) {
        let Some(first) = added.first() else {
            return;
        };
        let name = first.name.clone();
        let panel = cx.weak_entity();
        self.show_toast(added_message(added), "Open", cx, move |window, cx| {
            let kept = saved::Kept::Agent(name.clone());
            panel
                .update(cx, |panel, cx| panel.open_kept(kept, window, cx))
                .log_err();
        });
    }

    fn show_overlaps(&self, overlaps: &[Overlap], cx: &mut Context<Self>) {
        let Some(first) = overlaps.first() else {
            return;
        };
        let mut agents = first.agents.iter();
        let Some(address) = agents.find_map(|agent| agent.address.clone()) else {
            return;
        };
        let panel = cx.weak_entity();
        let message = overlap_message(first, overlaps.len() - 1);
        self.show_toast(message, "Show agent", cx, move |window, cx| {
            panel
                .update(cx, |panel, cx| panel.show_agent(&address, window, cx))
                .log_err();
        });
    }

    fn show_toast(
        &self,
        message: String,
        action: &'static str,
        cx: &mut Context<Self>,
        run: impl Fn(&mut Window, &mut App) + 'static,
    ) {
        let toast = StatusToast::new(message, cx, |toast, _| {
            toast.dismiss_button(true).action(action, run)
        });
        self.workspace
            .update(cx, |workspace, cx| workspace.toggle_status_toast(toast, cx))
            .log_err();
    }
}

fn added_message(added: &[SavedAgent]) -> String {
    let subject = match added {
        [agent] => format!("{} was", agent.name),
        _ => format!("{} agents were", added.len()),
    };
    let shared = added.iter().filter(|agent| agent.for_all_projects).count();
    match shared {
        0 => format!("{subject} added to this project"),
        _ if shared == added.len() => format!("{subject} added for all projects"),
        _ => format!("{subject} added"),
    }
}

fn overlap_message(overlap: &Overlap, more: usize) -> String {
    let file = overlap.path.file_name().unwrap_or(overlap.path.as_os_str());
    let agents = names(overlap.agents.iter().map(|agent| agent.name.as_str()));
    let files = match more {
        0 => file.to_string_lossy().into_owned(),
        1 => format!("{} and 1 more file", file.to_string_lossy()),
        _ => format!("{} and {more} more files", file.to_string_lossy()),
    };
    format!("{agents} are changing {files}")
}

/// "a", "a and b", "a, b and c".
pub(super) fn names<'a>(names: impl Iterator<Item = &'a str>) -> String {
    let names = names.collect::<Vec<_>>();
    match names.split_last() {
        Some((last, [])) => (*last).to_owned(),
        Some((last, others)) => format!("{} and {last}", others.join(", ")),
        None => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use agent_hub_client::{Agent, AgentStatus, BranchState, Need, Party, PlanState};
    use gpui::{SystemNotificationResponse, TestAppContext};

    use super::{super::test_project::*, *};

    #[test]
    fn notices_say_what_happened() {
        let agent = |name: &str, for_all_projects| SavedAgent {
            name: name.into(),
            for_all_projects,
            ..SavedAgent::default()
        };
        for (added, message) in [
            (
                vec![agent("worker", false)],
                "worker was added to this project",
            ),
            (
                vec![agent("shared", true)],
                "shared was added for all projects",
            ),
            (
                vec![agent("a", false), agent("b", false)],
                "2 agents were added to this project",
            ),
            (
                vec![agent("a", true), agent("b", false)],
                "2 agents were added",
            ),
        ] {
            assert_eq!(added_message(&added), message);
        }

        let overlap = Overlap {
            path: "src/cart.rs".into(),
            agents: ["Reviewer", "Fixer"]
                .map(|name| Party {
                    address: None,
                    name: name.into(),
                })
                .to_vec(),
        };
        assert_eq!(
            overlap_message(&overlap, 0),
            "Reviewer and Fixer are changing cart.rs"
        );
        assert_eq!(
            overlap_message(&overlap, 2),
            "Reviewer and Fixer are changing cart.rs and 2 more files"
        );
    }

    #[gpui::test]
    async fn whoever_is_elsewhere_gets_a_notification_that_leads_there(cx: &mut TestAppContext) {
        let (test, mut cx) = TestPanel::open(cx).await;
        cx.update(|_, cx| cx.set_app_identity("dev.intendo.Test", "Test"));
        let mut state = project_with_branches(&["api", "docs"]);
        state.plans[0].state = PlanState::Running;
        let own = test.run_agent("t1", &mut cx);
        state.agents = vec![Agent {
            name: "helper".into(),
            ..own
        }];
        test.set(state.clone(), &mut cx);

        let docs = |state: &mut ProjectState| {
            state.plans[0].branches[1].state = BranchState::ready("Written")
        };
        let mut seen = state.clone();
        docs(&mut seen);
        test.set(seen, &mut cx);
        assert!(
            cx.delivered_system_notifications().is_empty(),
            "the window is in front"
        );

        test.set(state.clone(), &mut cx);
        cx.deactivate_window();
        docs(&mut state);
        state.agents[0].status = AgentStatus::NeedsUser(Need::Screen);
        test.set(state.clone(), &mut cx);
        let shown = cx.delivered_system_notifications();
        let mut titles = shown.iter().map(|it| it.title.as_ref()).collect::<Vec<_>>();
        titles.sort();
        assert_eq!(titles, ["docs is ready", "helper asks something"]);

        let ready = shown
            .iter()
            .find(|notification| notification.title == "docs is ready")
            .unwrap();
        cx.simulate_system_notification_response(SystemNotificationResponse {
            tag: ready.tag.clone(),
            action_id: None,
        });
        cx.run_until_parked();
        let docs = Page::Branch(state.plans[0].id, BranchId("docs".into()));
        assert_eq!(test.place(&cx), Place::Page(docs));
    }
}
