//! What is shown of a branch, and its buttons.

use agent_hub_client::{
    Branch, BranchDecision, BranchPlace, BranchState, Merging, PlanState, Standing,
};
use ui::{Tooltip, WithScrollbar, prelude::*};

use super::{Asks, BranchActions, Decides, ToolbarOf};
use crate::buttons::{decides, failure, findable, primary};
use crate::text::{TextLinks, rendered};
use crate::tree::TreeBranch;
use crate::words::branch_line;
use crate::{PlanViewEvent, StandingIcon};

impl Render for BranchActions {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Once a plan is done, its branches can still say how they ended.
        let has_run = self
            .plan(cx)
            .is_some_and(|plan| matches!(plan.state, PlanState::Running | PlanState::Done));
        let tree = self.tree(cx);
        let Some((tree, branch)) = tree
            .as_ref()
            .filter(|_| has_run)
            .and_then(|tree| Some((tree, tree.branch(&self.branch)?)))
        else {
            return v_flex();
        };
        let standing = branch.standing;
        let place = branch.branch.place.as_ref();
        let link = place
            .and_then(|place| place.pushed.as_ref())
            .and_then(|pushed| pushed.link.clone());
        let line = SharedString::from(branch_line(branch, tree));
        let folder = place.map_or_else(
            || self.project.read(cx).directory().to_owned(),
            |place| place.folder.clone(),
        );
        let ask = match &self.asks {
            Some(Asks::Note { note, .. }) if self.page_content.is_some() => v_flex()
                .gap_1p5()
                .child(Label::new("What should the agents change?").size(LabelSize::Small))
                .child(note.clone())
                .into_any_element(),
            Some(Asks::Note { note, .. }) => note.clone().into_any_element(),
            Some(Asks::Command { note, .. }) => v_flex()
                .gap_1p5()
                .child(Label::new("What starts this project?").size(LabelSize::Small))
                .child(note.clone())
                .into_any_element(),
            Some(Asks::WhetherTo {
                revision,
                button,
                decision,
                question,
            }) => self
                .render_question(*revision, *button, decision.clone(), question.clone(), cx)
                .into_any_element(),
            None if branch.branch.state.is_over() => match &branch.branch.state {
                BranchState::Merged {
                    commit: Some(commit),
                    ..
                } if self.toolbar.is_none() => self.render_merged(commit, cx).into_any_element(),
                _ => gpui::Empty.into_any_element(),
            },
            // It is over in a moment.
            None if matches!(branch.branch.merging(), Some(Merging::Joining { .. })) => {
                gpui::Empty.into_any_element()
            }
            None => match self.toolbar {
                Some(of) => self.render_toolbar(branch, of, cx).into_any_element(),
                None => self.render_buttons(branch, cx).into_any_element(),
            },
        };
        let is_refused = is_refused(&branch.branch);
        let links = || TextLinks::new(folder.clone(), cx.entity().downgrade());
        let (report_links, printed_links) = (links(), links());
        let refusal =
            is_refused.then(|| self.render_refusal(line.clone(), printed_links, window, cx));
        let failure = self.sending.error().map(|(_, error)| failure(error));
        if self.toolbar.is_some() {
            let has_line = branch.branch.state.is_over() || branch.branch.is_merging();
            return v_flex()
                .key_context("BranchActions")
                .gap_1p5()
                .when(has_line, |this| {
                    this.child(Label::new(line).size(LabelSize::Small))
                })
                .children(refusal)
                .children(failure)
                .child(ask);
        }
        let pull_request = link.map(|link| {
            h_flex().child(
                Button::new("pushed-link", "Open pull request")
                    .tab_index(0_isize)
                    .end_icon(Icon::new(IconName::ArrowUpRight).size(IconSize::XSmall))
                    .tooltip(Tooltip::text(link.clone()))
                    .on_click(move |_, _, cx| cx.open_url(&link)),
            )
        });
        let has_outcome = !self.outcome.read(cx).source().is_empty();
        if let Some(content) = &self.page_content {
            let status = if is_refused {
                "Merge blocked".into()
            } else {
                line
            };
            let header = self.result_header(branch, &tree.plan, status, cx);
            let column = || v_flex().w_full().max_w(rems(46.)).px_4().flex_none();
            let body = v_flex()
                .id("branch-report-body")
                .track_scroll(&self.report_scroll)
                .debug_selector(|| "branch-report-body".into())
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .items_center()
                .child(
                    column()
                        .pt_4()
                        .gap_3()
                        .children(refusal)
                        .when(has_outcome, |this| {
                            this.child(rendered(&self.outcome, report_links, window, cx))
                        })
                        .children(pull_request)
                        .child(content.clone())
                        .children(self.steps_heading(branch)),
                )
                .children(branch.steps.iter().enumerate().map(|(index, step)| {
                    column().child(self.result_step(index, step, branch, &tree.plan, window, cx))
                }))
                .child(div().h_4().flex_none())
                .vertical_scrollbar_for(&self.report_scroll, window, cx);
            let has_footer = !branch.branch.state.is_over()
                || matches!(
                    branch.branch.state,
                    BranchState::Merged {
                        commit: Some(_),
                        ..
                    }
                )
                || failure.is_some()
                || self.asks.is_some();
            let colors = cx.theme().colors();
            return v_flex()
                .size_full()
                .key_context("BranchActions")
                .child(header)
                .child(body)
                .when(has_footer, |this| {
                    this.child(
                        v_flex()
                            .id("branch-review-actions")
                            .debug_selector(|| "branch-review-actions".into())
                            .flex_none()
                            .max_h_1_2()
                            .overflow_y_scroll()
                            .border_t_1()
                            .border_color(colors.border)
                            .bg(colors.panel_background)
                            .px_3()
                            .py_2()
                            .gap_1p5()
                            .children(failure)
                            .child(ask),
                    )
                });
        }
        let is_above_manager = branch.branch.manager.is_some();
        v_flex()
            .key_context("BranchActions")
            .w_full()
            .when(!is_above_manager, |this| this.max_h_full())
            .gap_2()
            .when(!is_refused, |this| {
                this.child(
                    h_flex()
                        .gap_1p5()
                        .child(StandingIcon::new(standing))
                        .child(Label::new(line).size(LabelSize::Small).truncate()),
                )
            })
            .when(has_outcome && !is_refused, |this| {
                this.child(
                    div()
                        .id("branch-outcome")
                        .min_h_0()
                        .overflow_y_scroll()
                        .when(is_above_manager, |this| this.max_h_64())
                        .child(rendered(&self.outcome, report_links, window, cx)),
                )
            })
            .children(pull_request)
            .children(refusal)
            .children(failure)
            .child(ask)
    }
}

impl BranchActions {
    fn render_toolbar(
        &self,
        branch: &TreeBranch,
        of: ToolbarOf,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let place = branch.branch.place.as_ref();
        let review = place.filter(|_| of == ToolbarOf::Files);
        let review = review.map(|place| review_button(changes_in(place), cx));
        let buttons = h_flex()
            .flex_wrap()
            .gap_1()
            .children(place.map(|_| self.render_run(cx)))
            .children(review)
            .children(self.render_ways_to_end(branch, cx));
        let elsewhere = self.render_goes_elsewhere(branch);
        v_flex().gap_1().child(buttons).children(elsewhere)
    }

    fn render_goes_elsewhere(&self, branch: &TreeBranch) -> Option<impl IntoElement + use<>> {
        let can_merge = is_ready(&branch.branch) && !branch.branch.only_looks();
        let place = branch.branch.place.as_ref().filter(|_| can_merge)?;
        let text = Label::new(self.goes_elsewhere(place)?);
        let text = text.size(LabelSize::Small).color(Color::Warning);
        // It may take several lines.
        let text = div().min_w_0().child(text);
        Some(text.debug_selector(|| "goes-elsewhere".into()))
    }

    /// Merging and what can come between, or closing a branch that changed nothing.
    fn render_ways_to_end(&self, branch: &TreeBranch, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let revision = branch.branch.revision;
        let this = cx.entity();
        let place = branch.branch.place.as_ref();
        let is_checking = branch.branch.is_merging();
        let is_refused = is_refused(&branch.branch);
        let is_ready = is_ready(&branch.branch);
        let is_to_read = is_ready && branch.branch.only_looks();
        let close = is_to_read.then(|| {
            let this = this.clone();
            primary(
                "close-branch",
                "Close branch".to_owned(),
                Decides::Close,
                &self.sending,
                move |_, cx| {
                    this.update(cx, |this, cx| {
                        this.ask_or_decide(revision, Decides::Close, cx)
                    })
                },
                cx,
            )
            .into_any_element()
        });
        let merge = place.filter(|_| is_ready && !is_to_read && !is_refused);
        let merge = merge.map(|place| {
            let label = format!("Merge into {}", place.into);
            let merge = move |_: &mut Window, cx: &mut App| {
                this.update(cx, |this, cx| {
                    this.ask_or_decide(revision, Decides::Merge, cx)
                })
            };
            // The button to finish that is the strong one then.
            if self.unfinished(cx).is_nothing() {
                let (button, sending) = (Decides::Merge, &self.sending);
                primary("merge-branch", label, button, sending, merge, cx).into_any_element()
            } else {
                decides("merge-branch", label, Decides::Merge, &self.sending, merge)
                    .style(ButtonStyle::Outlined)
                    .into_any_element()
            }
        });
        let checking = is_checking.then(|| {
            let this = cx.entity();
            let button = Decides::StopMerge;
            let stop = decides("stop-merge", "Stop", button, &self.sending, move |_, cx| {
                let decision = BranchDecision::StopMerge;
                this.update(cx, |this, cx| this.decide(revision, button, decision, cx))
            });
            let stop = stop
                .style(ButtonStyle::Outlined)
                .tooltip(Tooltip::text("Ends the checks and merges nothing"));
            h_flex()
                .gap_1()
                .flex_wrap()
                .child(findable("stop-merge", stop))
                .child(self.render_merge_unchecked(revision, "Merge without waiting", cx))
                .into_any_element()
        });
        let sort_out = is_refused.then(|| self.render_ways_out(revision, cx).into_any_element());
        let close = close.map(|button| findable("close-branch", button).into_any_element());
        let merge = merge.map(|button| findable("merge-branch", button).into_any_element());
        let ways = [close, merge, checking, sort_out];
        ways.into_iter().flatten().collect()
    }

    fn render_buttons(&self, branch: &TreeBranch, cx: &mut Context<Self>) -> impl IntoElement {
        let revision = branch.branch.revision;
        let this = cx.entity();
        let place = branch.branch.place.as_ref();
        let is_refused = is_refused(&branch.branch);
        let is_ready = is_ready(&branch.branch);
        // Then the user has only read it, and no work can be lost.
        let is_to_read = is_ready && branch.branch.only_looks();
        let can_merge = is_ready && !is_to_read;
        let can_send_back = is_ready || branch.standing == Standing::Failed;
        let has_begun = branch.branch.state != BranchState::Waiting;
        let button =
            |id, label: SharedString, button, does: fn(&mut Self, u64, &mut Context<Self>)| {
                let this = this.clone();
                decides(id, label, button, &self.sending, move |_, cx| {
                    this.update(cx, |this, cx| does(this, revision, cx))
                })
            };
        let work = place.filter(|_| has_begun && !is_to_read);
        let review = work.map(|place| review_button(changes_in(place), cx));
        let files = work.map(|place| {
            let event = PlanViewEvent::OpenFiles {
                folder: place.folder.clone(),
                since: place.started_from.clone(),
            };
            Button::new("open-files", "Open in editor")
                .tab_index(0_isize)
                .tooltip(Tooltip::text("Read, comment on and edit its files"))
                .on_click(cx.listener(move |_, _, _, cx| cx.emit(event.clone())))
        });
        let tries = place.filter(|_| has_begun).map(|_| self.render_tries(cx));
        let push = place.filter(|_| can_merge).map(|place| {
            let push = button(
                "push-branch",
                "Push".into(),
                Decides::Push,
                |this, revision, cx| this.decide(revision, Decides::Push, BranchDecision::Push, cx),
            );
            push.tooltip(Tooltip::text(match (&place.pushed, &branch.branch.from) {
                (Some(_), _) => "Pushes what is new since the last time",
                (None, agent_hub_client::Base::PullRequest(_)) => {
                    "Pushes to the pull request that it started from"
                }
                (None, _) => "Pushes to origin as a new git branch",
            }))
        });
        let send_back = (can_send_back && !is_refused).then(|| {
            let is_sending = self.sending.is_busy();
            Button::new("send-branch-back", "Send back")
                .tab_index(0_isize)
                .disabled(is_sending)
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.ask_for_note(revision, "", window, cx)
                }))
        });
        let discard = (!is_to_read).then(|| {
            let discard = button(
                "discard-branch",
                "Discard branch".into(),
                Decides::Discard,
                |this, revision, cx| this.ask_or_decide(revision, Decides::Discard, cx),
            );
            // Apart from the others, as it throws work away.
            findable("discard-branch", discard.color(Color::Muted)).ml_auto()
        });
        if self.page_content.is_some() {
            let more = (work.is_some() || tries.is_some() || discard.is_some()).then(|| {
                let button = IconButton::new("more-actions", IconName::Ellipsis)
                    .tab_index(0_isize)
                    .toggle_state(self.more_actions)
                    .aria_label("More branch actions")
                    .tooltip(Tooltip::text("More branch actions"))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.more_actions = !this.more_actions;
                        cx.notify();
                    }));
                findable("more-actions", button)
            });
            return v_flex()
                .gap_1p5()
                .children(self.render_goes_elsewhere(branch))
                .when(self.more_actions, |this| {
                    this.child(
                        h_flex()
                            .gap_1()
                            .flex_wrap()
                            .pb_1p5()
                            .border_b_1()
                            .border_color(cx.theme().colors().border_variant)
                            .children(files.map(|button| findable("open-files", button)))
                            .children(tries)
                            .children(push.map(|button| findable("push-branch", button)))
                            .children(discard),
                    )
                })
                .child(
                    h_flex()
                        .gap_1()
                        .flex_wrap()
                        .children(more)
                        .children(send_back.map(|button| findable("send-branch-back", button)))
                        .child(div().flex_1())
                        .children(review)
                        .children(self.render_ways_to_end(branch, cx)),
                );
        }
        let has_tries = tries.is_some();
        let fits_one_row = !has_tries || is_to_read || (push.is_none() && send_back.is_none());
        let row = || h_flex().flex_wrap().gap_1();
        let look_and_merge = row()
            .children(self.render_ways_to_end(branch, cx))
            .children(review)
            .children(files.map(|button| findable("open-files", button)))
            .children(tries);
        let hand_on = |row: gpui::Div| {
            row.children(push.map(|button| findable("push-branch", button)))
                .children(send_back.map(|button| findable("send-branch-back", button)))
                .children(discard)
        };
        let buttons = match fits_one_row {
            true => hand_on(look_and_merge),
            false => v_flex().gap_1().child(look_and_merge).child(hand_on(row())),
        };
        let is_unfinished = !matches!(branch.branch.state, BranchState::Ready { .. });
        v_flex()
            .gap_1p5()
            .child(buttons)
            .when(has_tries && is_unfinished, |this| {
                let text = "Agents are still at work here, so it runs what is done so far.";
                this.child(Label::new(text).size(LabelSize::Small).color(Color::Muted))
            })
            .children(self.render_goes_elsewhere(branch))
    }

    /// What the user tries the branch with.
    fn render_tries(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let change = self.run_command(cx).saved.map(|_| {
            IconButton::new("change-command", IconName::Pencil)
                .icon_size(IconSize::Small)
                .tab_index(0_isize)
                .aria_label("Change what Run starts")
                .tooltip(Tooltip::text("Change what Run starts"))
                .on_click(cx.listener(|this, _, window, cx| this.run(true, window, cx)))
        });
        let terminal = Button::new("open-terminal", "Open terminal")
            .tab_index(0_isize)
            .tooltip(Tooltip::text("An empty terminal in the branch's folder"))
            .on_click(cx.listener(|this, _, _, cx| this.open_terminal(None, cx)));
        h_flex()
            .gap_1()
            .when(self.page_content.is_none(), |this| {
                this.child(self.render_run(cx))
            })
            .children(change.map(|button| findable("change-command", button)))
            .child(findable("open-terminal", terminal))
    }

    pub(super) fn render_run(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let saved = self.run_command(cx).saved;
        let is_running = self.terminals.iter().any(|it| it.runs.is_some());
        let tip: SharedString = match (&saved, is_running) {
            (Some(command), true) => format!("Ends {command} and starts it again").into(),
            (Some(command), false) => format!("Starts {command} in the branch's folder").into(),
            (None, _) => "Starts the project in the branch's folder".into(),
        };
        let run = Button::new("run-branch", if is_running { "Run again" } else { "Run" })
            .tab_index(0_isize)
            .disabled(
                self.page_content.is_some() && (self.asks.is_some() || self.sending.is_busy()),
            )
            .start_icon(Icon::new(IconName::PlayOutlined).size(IconSize::Small))
            .tooltip(Tooltip::text(tip))
            .on_click(cx.listener(|this, _, window, cx| this.run(false, window, cx)));
        findable("run-branch", run)
    }

    /// Its folder is gone, but all of it is one commit of the project.
    fn render_merged(&self, commit: &str, cx: &mut Context<Self>) -> impl IntoElement {
        let commit = commit.to_owned();
        h_flex().child(review_button(PlanViewEvent::ShowCommit { commit }, cx))
    }

    fn render_question(
        &self,
        revision: u64,
        button: Decides,
        decision: BranchDecision,
        question: SharedString,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let label = match button {
            Decides::Discard => "Discard branch",
            Decides::Close => "Close branch",
            _ => "Merge anyway",
        };
        let this = cx.entity();
        let confirm = decides("confirm", label, button, &self.sending, move |_, cx| {
            this.update(cx, |this, cx| {
                this.decide(revision, button, decision.clone(), cx)
            })
        });
        v_flex()
            .gap_1p5()
            .child(Label::new(question).size(LabelSize::Small))
            .child(
                h_flex()
                    .gap_1()
                    .child(findable(
                        "confirm",
                        confirm.style(ButtonStyle::Outlined).when(
                            self.page_content.is_some() && button == Decides::Discard,
                            |this| this.color(Color::Error),
                        ),
                    ))
                    .child(
                        Button::new("keep", "Back")
                            .tab_index(0_isize)
                            .disabled(self.sending.is_busy())
                            .on_click(cx.listener(|this, _, _, cx| this.stop_asking(cx))),
                    ),
            )
    }

    /// Why nothing was merged.
    fn render_refusal(
        &self,
        line: SharedString,
        links: TextLinks<Self>,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let has_printed = !self.printed.read(cx).source().is_empty();
        v_flex()
            .gap_1p5()
            .child(failure(line))
            .when(has_printed, |this| {
                this.child(
                    div()
                        .id("printed")
                        .max_h_48()
                        .overflow_y_scroll()
                        .child(rendered(&self.printed, links, window, cx)),
                )
            })
    }

    /// What can be done when nothing was merged. Agents get to know why by themselves.
    fn render_ways_out(&self, revision: u64, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let (send_back, again) = (cx.entity(), cx.entity());
        let send_back = primary(
            "send-refusal-back",
            "Send back to sort it out",
            Decides::SendBack,
            &self.sending,
            move |window, cx| {
                let note = "Sort out what kept it from being merged.";
                send_back.update(cx, |this, cx| this.ask_for_note(revision, note, window, cx))
            },
            cx,
        );
        let button = Decides::Merge;
        let again = decides(
            "merge-branch",
            "Try again",
            button,
            &self.sending,
            move |_, cx| again.update(cx, |this, cx| this.ask_or_decide(revision, button, cx)),
        );
        // Nothing but a check can be left out.
        let has_printed = !self.printed.read(cx).source().is_empty();
        h_flex()
            .gap_1()
            .flex_wrap()
            .child(findable("send-refusal-back", send_back))
            .child(findable("merge-branch", again))
            .when(has_printed, |this| {
                this.child(self.render_merge_unchecked(revision, "Merge anyway", cx))
            })
    }

    fn render_merge_unchecked(
        &self,
        revision: u64,
        label: &'static str,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let this = cx.entity();
        let button = Decides::MergeUnchecked;
        let merge = decides(
            "merge-unchecked",
            label,
            button,
            &self.sending,
            move |_, cx| this.update(cx, |this, cx| this.ask_or_decide(revision, button, cx)),
        );
        findable("merge-unchecked", merge)
    }
}

fn is_ready(branch: &Branch) -> bool {
    matches!(branch.state, BranchState::Ready { .. }) && !branch.is_merging()
}

fn changes_in(place: &BranchPlace) -> PlanViewEvent {
    PlanViewEvent::ReviewChanges {
        folder: place.folder.clone(),
        since: place.started_from.clone(),
    }
}

fn is_refused(branch: &Branch) -> bool {
    matches!(branch.merging(), Some(Merging::Refused(_)))
}

fn review_button(
    event: PlanViewEvent,
    cx: &mut Context<BranchActions>,
) -> impl IntoElement + use<> {
    let button = Button::new("review-branch", "Review changes")
        .tab_index(0_isize)
        .on_click(cx.listener(move |_, _, _, cx| cx.emit(event.clone())));
    findable("review-branch", button)
}
