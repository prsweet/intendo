use agent_hub_client::{
    Advice, AdviceStatus, AgentChoice, Branch, BranchId, Outcome, Plan, PlanId, Seat, Step, StepId,
    StepKind, StepState, tokens_in_words,
};
use agent_hub_store::ProjectAgents;
use agent_picker::AgentOptions;
use gpui::{AnyView, Entity, EventEmitter, Subscription};
use markdown::Markdown;
use ui::{Tooltip, prelude::*};

use crate::buttons::{findable, step_button};
use crate::layout::Spot;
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

impl Detail {
    fn new(
        place: Place,
        actions: AnyView,
        subscription: Option<Subscription>,
        cx: &mut App,
    ) -> Self {
        Self {
            place,
            task: cx.new(|cx| Markdown::new(SharedString::default(), None, None, cx)),
            outcome: cx.new(|cx| Markdown::new(SharedString::default(), None, None, cx)),
            actions,
            _subscription: subscription,
        }
    }

    pub(crate) fn for_step(
        project: Entity<ProjectAgents>,
        plan: PlanId,
        branch: BranchId,
        step: StepId,
        cx: &mut App,
    ) -> Self {
        let place = Place {
            branch: branch.clone(),
            step: Some(step.clone()),
        };
        let actions = cx.new(|cx| StepActions::new(project, plan, branch, step, cx));
        Self::new(place, actions.into(), None, cx)
    }

    pub(crate) fn set_step(&self, step: &Step, project: &Entity<ProjectAgents>, cx: &mut App) {
        let outcome = match &step.state {
            StepState::Failed { reason } => reason.as_str(),
            state => state.answer().unwrap_or_default(),
        };
        let mut task = String::new();
        if let Some(Advice::Ask {
            name,
            question,
            chat,
        }) = &step.draft.advice
        {
            // A link or comment in the question must be visible before approval.
            let name = Markdown::escape(name);
            let question = Markdown::escape(question);
            task.push_str(&format!(
                "Question for {name} ({})\n\n{question}\n\n",
                chat.address
            ));
        }
        let asked = match &step.advice_status {
            Some(AdviceStatus::Answered(id)) => Some(*id),
            _ => None,
        };
        if let Some(id) = step
            .draft
            .advice
            .as_ref()
            .and_then(|advice| advice.request(asked))
            && let Some(state) = project.read(cx).state()
            && let Some(request) = state.requests.iter().find(|request| request.id == id)
            && let Outcome::Answered { text, .. } = &request.outcome
        {
            task.push_str(&format!("Advice\n\n{text}\n\n"));
        }
        task.push_str(&step.draft.task);
        set_text(&self.task, &task, cx);
        set_text(&self.outcome, outcome, cx);
    }

    pub(crate) fn render_step<V: EventEmitter<PlanViewEvent>>(
        &self,
        step: &TreeStep,
        branch: &TreeBranch,
        plan: &Plan,
        choice: &AgentChoice,
        project: &Entity<ProjectAgents>,
        window: &Window,
        cx: &mut Context<V>,
    ) -> Div {
        let folder = step
            .step
            .folder
            .clone()
            .or_else(|| {
                branch
                    .branch
                    .place
                    .as_ref()
                    .map(|place| place.folder.clone())
            })
            .unwrap_or_else(|| project.read(cx).directory().to_owned());
        let links = || TextLinks::new(folder.clone(), cx.weak_entity());
        let has_outcome = !self.outcome.read(cx).source().is_empty();
        let title = match &step.step.state {
            StepState::Failed { .. } => "Why it failed",
            state if state.found().is_some() => "Changes requested",
            _ => "Answer",
        };
        let seat = Seat::Employee {
            plan: plan.id,
            branch: branch.branch.id.clone(),
            step: step.step.draft.id.clone(),
        };
        let tokens = plan
            .used_by(|used| used.seat == seat)
            .map(|spent| format!("{} tokens", tokens_in_words(spent.tokens())));
        let model = project
            .read(cx)
            .state()
            .map(|state| AgentOptions::of(state).runs_on_in_short(choice))
            .filter(|name| !name.is_empty());
        let mut facts = vec![choice.name().to_owned()];
        facts.extend(model.map(|model| model.to_string()));
        facts.extend(tokens);
        let changes = changes_of(step, branch).map(|event| {
            let label = match &event {
                PlanViewEvent::ShowCommit { commit } => format!(
                    "Show changes · {}",
                    commit.chars().take(8).collect::<String>()
                ),
                _ => "Show changes".to_owned(),
            };
            let button = Button::new("step-changes", label)
                .tab_index(0_isize)
                .tooltip(Tooltip::text("Changes from this step"))
                .on_click(cx.listener(move |_, _, _, cx| cx.emit(event.clone())));
            findable("step-changes", button)
        });
        let feedback = &step.step.sent_comments;
        let border = cx.theme().colors().border;
        let earlier = step
            .step
            .attempts
            .iter()
            .rev()
            .filter_map(|attempt| attempt.commit.as_ref())
            .skip(1);
        v_flex()
            .w_full()
            .gap_1p5()
            .child(
                h_flex()
                    .flex_wrap()
                    .gap_1()
                    .child(
                        Label::new(facts.join(" · "))
                            .size(LabelSize::Small)
                            .color(Color::Muted),
                    )
                    .child(div().flex_1())
                    .children(changes)
                    .children(earlier.enumerate().map(|(index, commit)| {
                        let event = PlanViewEvent::ShowCommit {
                            commit: commit.clone(),
                        };
                        Button::new(
                            ("previous-commit", index),
                            commit.chars().take(8).collect::<String>(),
                        )
                        .tab_index(0_isize)
                        .tooltip(Tooltip::text(format!("Earlier commit · {commit}")))
                        .on_click(cx.listener(move |_, _, _, cx| cx.emit(event.clone())))
                    })),
            )
            .when(has_outcome, |this| {
                this.child(section(title))
                    .child(rendered(&self.outcome, links(), window, cx))
            })
            .child(self.actions.clone())
            .when(!feedback.is_empty(), |this| {
                this.child(section("Your feedback")).child(
                    v_flex()
                        .debug_selector(|| "step-feedback".into())
                        .gap_1p5()
                        .border_l_2()
                        .border_color(border)
                        .pl_2()
                        .children(
                            feedback
                                .iter()
                                .map(|comment| Label::new(comment.clone()).size(LabelSize::Small)),
                        ),
                )
            })
            .when(has_outcome || !feedback.is_empty(), |this| {
                this.child(section("Original task"))
            })
            .child(rendered(&self.task, links(), window, cx))
            .child(
                Label::new(step_facts(step, branch).join(" · "))
                    .size(LabelSize::Small)
                    .color(Color::Muted),
            )
            .when_some(step.step.why_later.clone(), |this, why| {
                this.child(section("Added by the branch manager later"))
                    .children(paragraph(why))
            })
            .children(agent_context(choice))
    }
}

fn agent_context(choice: &AgentChoice) -> Option<Div> {
    let context = v_flex().gap_1();
    match choice {
        AgentChoice::New(agent) => Some(
            context
                .child(section(format!("New agent: {}", agent.name)))
                .children(paragraph(agent.why.clone()))
                .children(paragraph(agent.instructions.clone())),
        ),
        AgentChoice::Saved { why: Some(why), .. } => Some(
            context
                .child(section(NOT_ITS_OWN))
                .children(paragraph(why.clone())),
        ),
        _ => None,
    }
}

impl PlanView {
    pub(crate) fn open_detail(&mut self, place: Place, cx: &mut Context<Self>) {
        if self.detail.as_ref().is_some_and(|it| it.place == place) {
            return;
        }
        let Some(plan) = self.tree.as_ref().map(|tree| tree.plan.id) else {
            return;
        };
        let project = self.project.clone();
        let branch = place.branch.clone();
        self.detail = Some(match place.step.clone() {
            Some(step) => Detail::for_step(project, plan, branch, step, cx),
            None => {
                let actions = cx.new(|cx| BranchActions::new(project, plan, branch, cx));
                let subscription = cx.subscribe(&actions, |_, _, event: &PlanViewEvent, cx| {
                    cx.emit(event.clone())
                });
                Detail::new(place, actions.into(), Some(subscription), cx)
            }
        });
        self.update_detail(cx);
        cx.notify();
    }

    pub(crate) fn update_detail(&mut self, cx: &mut Context<Self>) {
        let Some(detail) = self.detail.as_ref() else {
            return;
        };
        let Some(branch) = self
            .tree
            .as_ref()
            .and_then(|tree| tree.branch(&detail.place.branch))
        else {
            self.detail = None;
            return;
        };
        match &detail.place.step {
            None => set_text(&detail.task, &about(&branch.branch), cx),
            Some(id) => match branch.step(id) {
                Some(step) => detail.set_step(&step.step, &self.project, cx),
                None => self.detail = None,
            },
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
        let name = match step {
            Some(step) => format!(
                "{} · {}",
                branch_name(branch),
                step_name(step, self.project.read(cx).state())
            ),
            None => branch_name(branch),
        };
        let navigation = step.and_then(|step| {
            let index = branch
                .steps
                .iter()
                .position(|item| item.step.draft.id == step.step.draft.id)?;
            let go = |id: &'static str, icon, label, neighbor: Option<&TreeStep>| {
                let place = neighbor.map(|next| branch.place_of(next));
                step_button(
                    id,
                    id.into(),
                    icon,
                    label,
                    place.is_some(),
                    cx.listener(move |this, _, window, cx| {
                        if let Some(place) = &place {
                            this.select(Spot::At(place.clone()), window, cx);
                            this.open_detail(place.clone(), cx);
                        }
                    }),
                )
            };
            let previous = index
                .checked_sub(1)
                .and_then(|index| branch.steps.get(index));
            let next = branch.steps.get(index + 1);
            (branch.steps.len() > 1).then(|| {
                h_flex()
                    .child(go(
                        "previous-step",
                        IconName::ChevronLeft,
                        "Previous step",
                        previous,
                    ))
                    .child(go("next-step", IconName::ChevronRight, "Next step", next))
            })
        });
        let party = match step {
            Some(step) => step.step.agent.as_ref(),
            None => {
                let manager = branch.branch.manager.as_ref();
                manager.and_then(|manager| manager.agent.as_ref())
            }
        };
        let address = party.and_then(|party| party.address.clone());
        let place = branch.branch.place.as_ref();
        let result = matches!(
            branch.branch.state,
            agent_hub_client::BranchState::Ready { .. }
                | agent_hub_client::BranchState::Failed { .. }
        ) || branch.branch.state.is_over();
        let body = if let Some(step) = step {
            let choice = self.edits().agent(&detail.place, &step.step.draft.who);
            detail.render_step(step, branch, &tree.plan, choice, &self.project, window, cx)
        } else {
            let folder = place
                .map(|place| place.folder.clone())
                .unwrap_or_else(|| self.project.read(cx).directory().to_owned());
            let links = TextLinks::new(folder, cx.weak_entity());
            let facts = branch_facts(branch, &tree.plan);
            let context = branch.branch.manager.as_ref().and_then(|manager| {
                agent_context(self.edits().agent(&detail.place, &manager.choice))
            });
            v_flex()
                .gap_2()
                .when(result, |this| {
                    this.child(detail.actions.clone())
                        .child(section("Original goal"))
                })
                .child(rendered(&detail.task, links, window, cx))
                .when(!facts.is_empty(), |this| {
                    this.child(
                        Label::new(facts.join(" · "))
                            .size(LabelSize::Small)
                            .color(Color::Muted),
                    )
                })
                .child(self.render_limit(branch, cx))
                .children(context)
                .when(!result, |this| this.child(detail.actions.clone()))
        };
        let open_branch = (tree.plan.state.is_open()
            && ((step.is_none() && place.is_some()) || result))
            .then(|| {
                let event = PlanViewEvent::OpenBranch(tree.plan.id, branch.branch.id.clone());
                Button::new(
                    "open-branch",
                    if result {
                        "Branch result"
                    } else {
                        "Go to branch"
                    },
                )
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
                        .py_2()
                        .border_b_1()
                        .border_color(colors.border_variant)
                        .gap_1p5()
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
                            div().flex_1().min_w_0().child(
                                Label::new(title.clone())
                                    .weight(gpui::FontWeight::SEMIBOLD)
                                    .truncate(),
                            ),
                        )
                        .children(navigation)
                        .children(open_branch)
                        .children(open_agent.map(|button| findable("open-agent", button)))
                        .child(
                            IconButton::new("close-detail", IconName::Close)
                                .icon_size(IconSize::Small)
                                .tab_index(0_isize)
                                .aria_label("Close details")
                                .tooltip(Tooltip::text("Close details"))
                                .on_click(cx.listener(|this, _, _, cx| this.close_detail(cx))),
                        ),
                )
                .child(
                    v_flex()
                        .id(("plan-detail-text", detail.task.entity_id()))
                        .min_h_0()
                        .overflow_y_scroll()
                        .px_3()
                        .py_2()
                        .child(body),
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
        .weight(gpui::FontWeight::SEMIBOLD)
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
