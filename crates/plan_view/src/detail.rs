use std::borrow::Cow;

use agent_hub_client::{AgentChoice, Branch, Plan, StepKind, StepState, tokens_in_words};
use gpui::{AnyView, Entity, Subscription};
use markdown::Markdown;
use ui::{Tooltip, prelude::*};

use crate::buttons::{findable, step_button};
use crate::step_actions::StepActions;
use crate::text::{TextLinks, rendered, set_text};
use crate::tree::{Place, TreeBranch, TreeStep};
use crate::words::{
    NOT_ITS_OWN, agents, branch_name, how_often, starts_from, step_line, step_name, what_it_does,
};
use crate::{BranchActions, PlanView, PlanViewEvent, StandingIcon};

/// More than this at once is never useful in one branch.
const MAX_LIMIT: u32 = 20;

/// Everything about the branch or step that the user opened.
pub(crate) struct Detail {
    pub(crate) place: Place,
    /// The task of a step or the goal of a branch.
    task: Entity<Markdown>,
    /// The answer of a step or why it failed. For a branch its actions say so.
    outcome: Entity<Markdown>,
    pub(crate) actions: AnyView,
    _subscription: Option<Subscription>,
}

/// What the branch is for, and what else is told to those who work on it.
fn about(branch: &Branch) -> String {
    let mut about = branch.goal.clone();
    if let Some(staffing) = &branch.staffing {
        about.push_str(&format!("\n\nWho does the work: {staffing}"));
    }
    if !branch.notes.is_empty() {
        let notes = branch.notes.iter().map(|note| format!("- {note}"));
        let notes = notes.collect::<Vec<_>>();
        about.push_str(&format!("\n\nNotes:\n\n{}", notes.join("\n")));
    }
    about
}

impl PlanView {
    pub(crate) fn open_detail(&mut self, place: Place, cx: &mut Context<Self>) {
        let is_open = self.detail.as_ref().is_some_and(|it| it.place == place);
        let Some(plan) = self.tree.as_ref().map(|tree| tree.plan.id) else {
            return;
        };
        if is_open {
            return;
        }
        let project = self.project.clone();
        let branch = place.branch.clone();
        let (actions, subscription) = match place.step.clone() {
            Some(step) => {
                let actions = cx.new(|cx| StepActions::new(project, plan, branch, step, cx));
                (actions.into(), None)
            }
            None => {
                let actions = cx.new(|cx| BranchActions::new(project, plan, branch, cx));
                let subscription = cx.subscribe(&actions, |_, _, event: &PlanViewEvent, cx| {
                    cx.emit(event.clone())
                });
                (actions.into(), Some(subscription))
            }
        };
        self.detail = Some(Detail {
            place,
            task: cx.new(|cx| Markdown::new(SharedString::default(), None, None, cx)),
            outcome: cx.new(|cx| Markdown::new(SharedString::default(), None, None, cx)),
            actions,
            _subscription: subscription,
        });
        self.update_detail(cx);
        cx.notify();
    }

    /// Closes it if what it is about does not exist any more.
    pub(crate) fn update_detail(&mut self, cx: &mut Context<Self>) {
        let texts = self.detail.as_ref().zip(self.tree.as_ref());
        let texts = texts.and_then(|(detail, tree)| {
            let place = &detail.place;
            let branch = tree.branch(&place.branch)?;
            let Some(step) = &place.step else {
                return Some((detail, Cow::Owned(about(&branch.branch)), ""));
            };
            let step = &branch.step(step)?.step;
            let outcome = match &step.state {
                StepState::Failed { reason } => reason,
                state => state.answer().unwrap_or_default(),
            };
            Some((detail, Cow::Borrowed(step.draft.task.as_str()), outcome))
        });
        match texts {
            Some((detail, task, outcome)) => {
                set_text(&detail.task, &task, cx);
                set_text(&detail.outcome, outcome, cx);
            }
            None => self.detail = None,
        }
    }

    pub(crate) fn close_detail(&mut self, cx: &mut Context<Self>) {
        self.detail = None;
        cx.notify();
    }

    pub(crate) fn render_detail(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement> {
        let detail = self.detail.as_ref()?;
        let tree = self.tree.as_ref()?;
        let branch = tree.branch(&detail.place.branch)?;
        let step = match &detail.place.step {
            Some(step) => Some(branch.step(step)?),
            None => None,
        };
        let title = step.map_or(&branch.branch.title, |step| &step.step.draft.title);
        let standing = step.map_or(branch.standing, |step| step.standing);
        let facts = match step {
            Some(step) => step_facts(step, branch),
            None => branch_facts(branch, &tree.plan),
        };
        let name = match step {
            Some(step) => format!("{} · {}", branch_name(branch), step_name(step)),
            None => branch_name(branch),
        };
        let why_later = step.and_then(|step| step.step.why_later.clone());
        let limit = step.is_none().then(|| self.render_limit(branch, cx));
        let changes = step.and_then(|step| changes_of(step, branch)).map(|event| {
            Button::new("step-changes", "Show changes")
                .tab_index(0_isize)
                .tooltip(Tooltip::text("Only what this step changed"))
                .on_click(cx.listener(move |_, _, _, cx| cx.emit(event.clone())))
        });
        let choice = match step {
            Some(step) => Some(&step.step.draft.who),
            None => branch.branch.manager.as_ref().map(|it| &it.choice),
        };
        let choice = choice.map(|proposed| self.edits().agent(&detail.place, proposed).clone());
        let (new_agent, changed_because) = match choice {
            Some(AgentChoice::New(agent)) => (Some(agent), None),
            Some(AgentChoice::Saved { why, .. }) => (None, why),
            None => (None, None),
        };
        let party = match step {
            Some(step) => step.step.agent.as_ref(),
            None => {
                let manager = branch.branch.manager.as_ref();
                manager.and_then(|manager| manager.agent.as_ref())
            }
        };
        let address = party.and_then(|party| party.address.clone());
        let place = branch.branch.place.as_ref();
        let folder = step
            .and_then(|step| step.step.folder.clone())
            .or_else(|| place.map(|place| place.folder.clone()))
            .unwrap_or_else(|| self.project.read(cx).directory().to_owned());
        let outcome_title = match step.map(|step| &step.step.state) {
            Some(StepState::Failed { .. }) => "Why it failed",
            _ => "Answer",
        };
        let has_outcome = !detail.outcome.read(cx).source().is_empty();
        let view = cx.entity().downgrade();
        let links = || TextLinks::new(folder.clone(), view.clone());
        let open_branch = (step.is_none() && place.is_some()).then(|| {
            let event = PlanViewEvent::OpenBranch(tree.plan.id, branch.branch.id.clone());
            Button::new("open-branch", "Go to branch")
                .tab_index(0_isize)
                .on_click(cx.listener(move |_, _, _, cx| cx.emit(event.clone())))
        });
        let open_agent = address.map(|address| {
            let event = PlanViewEvent::OpenAgent { address };
            Button::new("open-agent", "Go to agent")
                .tab_index(0_isize)
                .on_click(cx.listener(move |_, _, _, cx| cx.emit(event.clone())))
        });
        let colors = cx.theme().colors();
        Some(
            v_flex()
                .debug_selector(|| "plan-detail".into())
                .flex_shrink_0()
                .max_h(relative(0.5))
                .border_t_1()
                .border_color(colors.border)
                .bg(colors.panel_background)
                .child(
                    h_flex()
                        .flex_shrink_0()
                        .px_3()
                        .pt_2()
                        .gap_2()
                        .when(tree.proposal.is_none() && step.is_some(), |this| {
                            this.child(StandingIcon::new(standing))
                        })
                        .child(
                            Label::new(name)
                                .size(LabelSize::Small)
                                .color(Color::Muted)
                                .flex_shrink_0(),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .child(Label::new(title.clone()).truncate()),
                        )
                        .children(changes.map(|button| findable("step-changes", button)))
                        .children(open_branch)
                        .children(open_agent.map(|button| findable("open-agent", button)))
                        .child(
                            IconButton::new("close-detail", IconName::Close)
                                .icon_size(IconSize::Small)
                                .tab_index(0_isize)
                                .aria_label("Close")
                                .on_click(cx.listener(|this, _, _, cx| this.close_detail(cx))),
                        ),
                )
                .child(
                    v_flex()
                        .id("plan-detail-text")
                        .min_h_0()
                        .overflow_y_scroll()
                        .px_3()
                        .pt_1()
                        .pb_3()
                        .gap_2()
                        .when(!facts.is_empty(), |this| {
                            this.child(
                                Label::new(facts.join(" · "))
                                    .size(LabelSize::Small)
                                    .color(Color::Muted),
                            )
                        })
                        .children(limit)
                        .child(rendered(&detail.task, links(), window, cx))
                        .when_some(why_later, |this, why| {
                            this.child(section("Added by the branch manager later"))
                                .children(paragraph(why))
                        })
                        .when(has_outcome, |this| {
                            this.child(section(outcome_title)).child(rendered(
                                &detail.outcome,
                                links(),
                                window,
                                cx,
                            ))
                        })
                        .when_some(changed_because, |this, why| {
                            this.child(section(NOT_ITS_OWN)).children(paragraph(why))
                        })
                        .when_some(new_agent, |this, agent| {
                            this.child(section(format!("New agent: {}", agent.name)))
                                .children(paragraph(agent.why))
                                .children(paragraph(agent.instructions))
                        })
                        .child(detail.actions.clone()),
                ),
        )
    }

    /// How many may work in a branch at the same time, which the user can change with
    /// the plan.
    fn render_limit(
        &self,
        branch: &TreeBranch,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let limit = self.edits().limit(&branch.branch.id, branch.branch.limit);
        let row = h_flex().gap_1p5();
        let text = |text: String| Label::new(text).size(LabelSize::Small).color(Color::Muted);
        if self.proposal().is_none() || !branch.can_choose() {
            return row.child(text(format!("Up to {} at once", agents(limit))));
        }
        let button = |id: &'static str, icon, label, chosen: u32| {
            let id_of_branch = branch.branch.id.clone();
            let selector = format!("{id} of {id_of_branch}");
            let is_possible = (1..=MAX_LIMIT).contains(&chosen);
            let choose = cx.listener(move |this, _, _, cx| {
                this.choose_limit(&id_of_branch, chosen, cx);
            });
            step_button(id, selector, icon, label, is_possible, choose)
        };
        let fewer = limit.saturating_sub(1);
        row.child(text("Up to".into()))
            .child(button("fewer", IconName::Dash, "Fewer at once", fewer))
            .child(Label::new(limit.to_string()).size(LabelSize::Small))
            .child(button("more", IconName::Plus, "More at once", limit + 1))
            .child(text("agents at once".into()))
    }
}

/// Shows only what this step changed: its commit once that is in the branch, and until
/// then the folder that it works in.
fn changes_of(step: &TreeStep, branch: &TreeBranch) -> Option<PlanViewEvent> {
    if let Some(commit) = step.step.commit() {
        return Some(PlanViewEvent::ShowCommit {
            commit: commit.to_owned(),
        });
    }
    let place = branch.branch.place.as_ref()?;
    let folder = step.step.folder.as_ref()?;
    matches!(step.step.draft.kind, StepKind::Write { .. }).then(|| PlanViewEvent::ReviewChanges {
        folder: folder.clone(),
        // It began with what was in the branch then.
        since: place.git_branch.clone(),
    })
}

fn branch_facts(branch: &TreeBranch, plan: &Plan) -> Vec<String> {
    let leader = match branch.branch.manager {
        Some(_) => None,
        None => Some("Nobody leads it: its steps start by themselves".to_owned()),
    };
    let used = plan.used_by(|used| used.seat.is_in(plan.id, &branch.branch.id));
    let used = used.map(|spent| {
        let tokens = tokens_in_words(spent.tokens());
        format!("{tokens} tokens used by everybody in it")
    });
    [leader, starts_from(&branch.branch.from), used]
        .into_iter()
        .flatten()
        .collect()
}

fn section(title: impl Into<SharedString>) -> impl IntoElement {
    Label::new(title)
        .size(LabelSize::Small)
        .color(Color::Muted)
        .mt_1()
}

fn paragraph(text: String) -> Option<Label> {
    (!text.is_empty()).then(|| Label::new(text).size(LabelSize::Small))
}

fn step_facts(step: &TreeStep, branch: &TreeBranch) -> Vec<String> {
    let does = what_it_does(&step.step.draft.kind, branch);
    let line = step_line(step, branch);
    let after = step.step.draft.after.iter().map(|id| {
        let before = branch.step(id).and_then(|before| before.number);
        before.map_or(id.to_string(), |number| format!("step {number}"))
    });
    let after = after.collect::<Vec<_>>();
    let goes = matches!(
        step.step.state,
        StepState::Working | StepState::Checking | StepState::InReview { .. }
    );
    let after = (!after.is_empty()).then(|| format!("After {}", after.join(" and ")));
    // The line of the other states that go on says it itself.
    let says_returns = matches!(
        step.step.state,
        StepState::Working | StepState::InReview { .. }
    );
    let returns = (step.step.returned > 0 && !says_returns)
        .then(|| format!("Sent back {}", how_often(step.step.returned)));
    [goes.then_some(line), returns, Some(does), after]
        .into_iter()
        .flatten()
        .collect()
}
