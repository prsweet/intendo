use agent_hub_client::{
    Base, BranchState, DecidePlan, Decision, PlanId, PlanState, Proposed, now_ms, tokens_in_words,
};
use gpui::{DismissEvent, Entity, Subscription};
use ui::prelude::*;

use crate::PlanView;
use crate::buttons::{decides, failure, findable, primary};
use crate::edits::Edits;
use crate::note::{Note, SendNote};
use crate::sending::{Sending, send};
use crate::tree::{Mark, Tree};
use crate::usage::{LimitsLeft, used_so_far};
use crate::words::{in_one_line, steps};

/// What the user is about to decide about one plan.
#[derive(Default)]
pub(crate) struct Draft {
    pub(crate) edits: Edits,
    note: Option<(Entity<Note>, [Subscription; 2])>,
    sending: Sending<Decides>,
    asks_whether_to_stop: bool,
    shows_usage: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Decides {
    Approve,
    AskForChanges,
    Cancel,
    /// Somebody else for what has not begun in a plan that runs.
    ChooseAgent,
    Budget,
}

impl Draft {
    /// Whether there is something in it that the user would miss.
    pub(crate) fn is_in_use(&self) -> bool {
        self.edits != Edits::default()
            || self.note.is_some()
            || self.asks_whether_to_stop
            || self.sending.is_busy()
    }
}

impl PlanView {
    /// The plan may not be the one that is shown any more when the answer comes.
    fn draft_of(&mut self, plan: PlanId) -> &mut Draft {
        match &self.tree {
            Some(tree) if tree.plan.id == plan => &mut self.draft,
            _ => self.other_drafts.entry(plan).or_default(),
        }
    }

    pub(crate) fn sending_of(&mut self, plan: PlanId) -> &mut Sending<Decides> {
        &mut self.draft_of(plan).sending
    }

    fn decide(&mut self, button: Decides, call: DecidePlan, cx: &mut Context<Self>) {
        let plan = call.id;
        send(
            self,
            move |this| this.sending_of(plan),
            button,
            call,
            move |this, cx| {
                let draft = this.draft_of(plan);
                if draft.sending.error().is_none() {
                    draft.note = None;
                    draft.asks_whether_to_stop = false;
                    if button == Decides::Approve {
                        draft.edits = Edits::default();
                    }
                }
                this.show_in_note(plan, cx);
            },
            cx,
        );
        self.show_in_note(plan, cx);
    }

    fn show_in_note(&mut self, plan: PlanId, cx: &mut Context<Self>) {
        let draft = self.draft_of(plan);
        let is_sending = draft.sending.is_busy();
        if let Some((note, _)) = &draft.note {
            note.update(cx, |note, cx| note.set_sending(is_sending, cx));
        }
    }

    fn ask_for_note(
        &mut self,
        id: PlanId,
        about: Proposed,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let note = cx.new(|cx| Note::new("", "Ask for changes", window, cx));
        let subscriptions = [
            cx.subscribe(&note, move |this, _, SendNote(note), cx| {
                let decision = Decision::AskForChanges { note: note.clone() };
                this.decide(
                    Decides::AskForChanges,
                    DecidePlan {
                        id,
                        about,
                        decision,
                    },
                    cx,
                )
            }),
            cx.subscribe_in(&note, window, |this, _, _: &DismissEvent, window, cx| {
                this.draft.note = None;
                this.draft.sending = Sending::Idle;
                window.focus(&this.focus_handle, cx);
                cx.notify();
            }),
        ];
        self.draft.sending = Sending::Idle;
        self.draft.note = Some((note, subscriptions));
        cx.notify();
    }

    /// Where the user decides about the plan, below it.
    pub(crate) fn render_decision(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let tree = self.tree.as_ref()?;
        let content = match &tree.plan.state {
            PlanState::Proposed => self.render_proposal(tree, cx).into_any_element(),
            PlanState::Running if tree.plan.change.is_some() => {
                self.render_proposal(tree, cx).into_any_element()
            }
            PlanState::Running => self.render_running(tree, cx).into_any_element(),
            PlanState::ChangesWanted { note } => {
                muted(format!("You asked for: {}", in_one_line(note))).into_any_element()
            }
            PlanState::Done | PlanState::Cancelled => return None,
        };
        let colors = cx.theme().colors();
        Some(
            v_flex()
                .debug_selector(|| "plan-decision".into())
                .flex_shrink_0()
                .w_full()
                .px_3()
                .py_2()
                .gap_2()
                .border_t_1()
                .border_color(colors.border)
                .bg(colors.panel_background)
                .child(content)
                .children(self.draft.sending.error().map(|(_, error)| failure(error))),
        )
    }

    fn render_proposal(&self, tree: &Tree, cx: &mut Context<Self>) -> impl IntoElement {
        let proposal = tree.proposal.as_deref().unwrap_or_default();
        let change = tree.plan.change.as_ref();
        let edits = match self.draft.edits.count(proposal) {
            0 => None,
            1 => Some("You changed 1 thing".to_owned()),
            count => Some(format!("You changed {count} things")),
        };
        // Of a change, whoever proposed it says why.
        let why = change.map_or(&tree.plan.why_team, |change| &change.why);
        let expanded = self.draft.shows_usage;
        let estimate = tokens_in_words(self.tokens_expected_of(proposal));
        let limits = self.limits_left(proposal, now_ms());
        let usage = Button::new("usage-details", format!("~{estimate} tokens"))
            .label_size(LabelSize::Small)
            .tab_index(0_isize)
            .end_icon(
                Icon::new(if expanded {
                    IconName::ChevronUp
                } else {
                    IconName::ChevronDown
                })
                .size(IconSize::XSmall),
            )
            .on_click(cx.listener(|this, _, _, cx| {
                this.draft.shows_usage = !this.draft.shows_usage;
                cx.notify();
            }));
        v_flex()
            .gap_1p5()
            .when(!why.is_empty() && (expanded || change.is_some()), |this| {
                this.child(
                    div()
                        .id("why")
                        .debug_selector(|| "why".into())
                        .max_h_24()
                        .overflow_y_scroll()
                        .child(Label::new(why.clone()).size(LabelSize::Small)),
                )
            })
            .when(expanded, |this| {
                let mut expected = self.expected_of(proposal);
                if let Some(used) = used_so_far(tree) {
                    expected.push_str(&format!(" Used so far: {}.", tokens_in_words(used)));
                }
                this.child(
                    v_flex()
                        .debug_selector(|| "expected".into())
                        .child(muted(expected))
                        .children(self.heavy_rules().map(muted)),
                )
            })
            .children(render_limits(
                limits
                    .into_iter()
                    .filter(|limit| expanded || limit.is_tight)
                    .collect(),
            ))
            .child(
                h_flex()
                    .w_full()
                    .flex_wrap()
                    .gap_1p5()
                    .justify_between()
                    .child(self.render_budget(tree, cx))
                    .child(findable("usage-details", usage)),
            )
            .when(self.leaves_changes_out(tree), |this| {
                this.child(
                    h_flex()
                        .debug_selector(|| "uncommitted-changes".into())
                        .gap_1p5()
                        .child(
                            Icon::new(IconName::Warning)
                                .size(IconSize::Small)
                                .color(Color::Warning),
                        )
                        .child(
                            Label::new(
                                "The project has uncommitted changes. New branches start \
                                 without them.",
                            )
                            .size(LabelSize::Small),
                        ),
                )
            })
            .child(match &self.draft.note {
                Some((note, _)) => note.clone().into_any_element(),
                None => h_flex()
                    .flex_wrap()
                    .gap_x_3()
                    .gap_y_1()
                    .children(edits.map(muted))
                    .child(self.render_buttons(tree, cx))
                    .into_any_element(),
            })
    }

    fn render_buttons(&self, tree: &Tree, cx: &mut Context<Self>) -> impl IntoElement {
        let sending = &self.draft.sending;
        let id = tree.plan.id;
        let about = tree.plan.proposed();
        let decision = self
            .draft
            .edits
            .approval(tree.proposal.as_deref().unwrap_or_default());
        let (approve, cancel) = match tree.plan.change.is_some() {
            true => ("Approve change", "Keep the plan as it is"),
            false => ("Approve plan", "Cancel plan"),
        };
        let view = cx.entity();
        let approve = primary(
            "approve",
            approve,
            Decides::Approve,
            sending,
            move |_, cx| {
                view.update(cx, |this, cx| {
                    this.decide(
                        Decides::Approve,
                        DecidePlan {
                            id,
                            about,
                            decision: decision.clone(),
                        },
                        cx,
                    )
                })
            },
            cx,
        );
        let cancel = decides("cancel", cancel, Decides::Cancel, sending, {
            let view = cx.entity();
            move |_, cx| {
                view.update(cx, |this, cx| {
                    this.decide(
                        Decides::Cancel,
                        DecidePlan {
                            id,
                            about,
                            decision: Decision::Cancel,
                        },
                        cx,
                    )
                })
            }
        });
        let ask = Button::new("ask-for-changes", "Ask for changes")
            .tab_index(0_isize)
            .disabled(sending.is_busy())
            .on_click(
                cx.listener(move |this, _, window, cx| this.ask_for_note(id, about, window, cx)),
            );
        h_flex()
            .w_full()
            .flex_wrap()
            .gap_2()
            .child(findable("cancel", cancel))
            .child(div().flex_1())
            .child(findable(
                "ask-for-changes",
                ask.style(ButtonStyle::Outlined),
            ))
            .child(findable("approve", approve))
    }

    fn render_running(&self, tree: &Tree, cx: &mut Context<Self>) -> impl IntoElement {
        let branches = || tree.branches.iter();
        let done = branches().map(|branch| branch.done_steps()).sum::<usize>();
        let planned = branches().map(|branch| branch.planned_steps()).sum();
        let row = h_flex().w_full().gap_2().justify_between();
        if !self.draft.asks_whether_to_stop {
            let stop = Button::new("stop-plan", "Stop plan")
                .tab_index(0_isize)
                .on_click(cx.listener(|this, _, _, cx| {
                    this.draft.asks_whether_to_stop = true;
                    this.draft.sending = Sending::Idle;
                    cx.notify();
                }));
            let used = self.used_and_expected(tree);
            let facts = format!("{done} of {} done · {used}", steps(planned));
            let branches = tree.plan.branches.iter().filter(|it| !it.state.is_over());
            let branches = branches.map(|branch| branch.draft()).collect::<Vec<_>>();
            let mut limits = self.limits_left(&branches, now_ms());
            // The others are no reason to do anything.
            limits.retain(|limits| limits.is_tight);
            return row
                .child(
                    v_flex()
                        .min_w_0()
                        .child(muted(facts))
                        .child(self.render_budget(tree, cx))
                        .children(render_limits(limits)),
                )
                .child(findable("stop-plan", stop));
        }
        let view = cx.entity();
        let id = tree.plan.id;
        let stop = decides(
            "confirm-stop",
            "Stop plan",
            Decides::Cancel,
            &self.draft.sending,
            move |_, cx| {
                view.update(cx, |this, cx| {
                    this.decide(
                        Decides::Cancel,
                        DecidePlan {
                            id,
                            about: Proposed::Plan,
                            decision: Decision::Stop,
                        },
                        cx,
                    )
                })
            },
        );
        row.child(
            div().min_w_0().child(
                Label::new(
                    "This stops everybody who works on the plan. What they made stays in \
                     the branches.",
                )
                .size(LabelSize::Small),
            ),
        )
        .child(
            h_flex()
                .flex_shrink_0()
                .gap_1()
                .child(
                    Button::new("keep-plan", "Back")
                        .tab_index(0_isize)
                        .disabled(self.draft.sending.is_busy())
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.draft.asks_whether_to_stop = false;
                            this.draft.sending = Sending::Idle;
                            cx.notify();
                        })),
                )
                .child(findable("confirm-stop", stop.style(ButtonStyle::Outlined))),
        )
    }

    /// Whether a branch that would start now does not have what the user changed.
    fn leaves_changes_out(&self, tree: &Tree) -> bool {
        let mut branches = tree.branches.iter();
        self.has_uncommitted_changes
            && branches.any(|branch| {
                branch.mark != Mark::Gone
                    && branch.branch.from == Base::Project
                    && branch.branch.place.is_none()
                    && branch.branch.state == BranchState::Waiting
            })
    }
}

fn render_limits(limits: Vec<LimitsLeft>) -> impl Iterator<Item = Label> {
    limits
        .into_iter()
        .map(|limits| muted(limits.text).when(limits.is_tight, |this| this.color(Color::Warning)))
}

fn muted(text: impl Into<SharedString>) -> Label {
    Label::new(text).size(LabelSize::Small).color(Color::Muted)
}
