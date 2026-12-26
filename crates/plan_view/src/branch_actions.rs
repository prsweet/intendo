use agent_hub_client::{
    AgentStatus, Branch, BranchDecision, BranchId, BranchState, DecideBranch, Merging, Plan,
    PlanId, PlanState, RunCommand, SaveRunCommand, Standing,
};
use agent_hub_store::{BranchTerminal, ProjectAgents, branch_terminals, end_terminals};
use gpui::{AnyView, DismissEvent, Entity, EventEmitter, Subscription, Task};
use hc_terminal::HcTerminals;
use markdown::Markdown;
use ui::{Tooltip, prelude::*};

use crate::buttons::{decides, failure, findable, primary};
use crate::note::{Note, SendNote};
use crate::sending::{Sending, send, send_after};
use crate::text::{TextLinks, rendered, set_text};
use crate::tree::{Tree, TreeBranch};
use crate::words::{agents, branch_line, steps};
use crate::{PlanViewEvent, StandingIcon};

/// What can be done with one branch, for the chart and for the page of the branch.
pub struct BranchActions {
    project: Entity<ProjectAgents>,
    plan: PlanId,
    branch: BranchId,
    outcome: Entity<Markdown>,
    /// What the check printed that kept it from being merged.
    printed: Entity<Markdown>,
    asks: Option<Asks>,
    sending: Sending<Decides>,
    page_content: Option<AnyView>,
    is_toolbar: bool,
    /// Those that the user opened in its folder.
    terminals: Vec<BranchTerminal>,
    _subscriptions: Vec<Subscription>,
}

/// What it wants to know from the user before it goes on.
enum Asks {
    WhetherTo {
        button: Decides,
        decision: BranchDecision,
        question: SharedString,
    },
    Note {
        note: Entity<Note>,
        _subscriptions: [Subscription; 2],
    },
    /// What starts the project.
    Command {
        note: Entity<Note>,
        _subscriptions: [Subscription; 2],
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Decides {
    Merge,
    MergeUnchecked,
    StopMerge,
    Push,
    SendBack,
    Close,
    Discard,
    Run,
}

impl EventEmitter<PlanViewEvent> for BranchActions {}

impl BranchActions {
    pub fn new(
        project: Entity<ProjectAgents>,
        plan: PlanId,
        branch: BranchId,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut subscriptions =
            vec![cx.observe(&project, |this: &mut Self, _, cx| this.project_changed(cx))];
        if let Some(terminals) = HcTerminals::try_global(cx) {
            subscriptions.push(cx.observe(&terminals, |this, _, cx| this.terminals_changed(cx)));
        }
        let text = |cx: &mut Context<Self>| {
            cx.new(|cx| Markdown::new(SharedString::default(), None, None, cx))
        };
        let mut this = Self {
            project,
            plan,
            branch,
            outcome: text(cx),
            printed: text(cx),
            asks: None,
            sending: Sending::Idle,
            page_content: None,
            is_toolbar: false,
            terminals: Vec::new(),
            _subscriptions: subscriptions,
        };
        this.project_changed(cx);
        this.terminals_changed(cx);
        this
    }

    /// For where this fills a page: the manager's answer is shown whole, in a column
    /// that is good to read, with `content` between it and what can be done.
    pub fn set_page_content(&mut self, content: Option<AnyView>, cx: &mut Context<Self>) {
        self.page_content = content;
        cx.notify();
    }

    /// Only one row of what can be done, for above the changes of the branch: no
    /// state, no report, and no button that leads to where this already is.
    pub fn show_as_toolbar(&mut self, cx: &mut Context<Self>) {
        self.is_toolbar = true;
        cx.notify();
    }

    fn project_changed(&mut self, cx: &mut Context<Self>) {
        let branch = self.plan(cx).and_then(|plan| plan.branch(&self.branch));
        let outcome = match branch.map(|branch| &branch.state) {
            Some(
                BranchState::Ready { summary, .. }
                | BranchState::Merged { summary, .. }
                | BranchState::Finished { summary },
            ) => summary.clone(),
            Some(BranchState::Failed { reason }) => reason.clone(),
            _ => String::new(),
        };
        let printed = match branch.and_then(Branch::merging) {
            Some(Merging::Refused(refusal)) => refusal.printed.as_ref(),
            _ => None,
        };
        let printed = printed.map(|printed| format!("~~~~~~\n{}\n~~~~~~", printed.trim_end()));
        set_text(&self.outcome, &outcome, cx);
        set_text(&self.printed, &printed.unwrap_or_default(), cx);
        cx.notify();
    }

    fn terminals_changed(&mut self, cx: &mut Context<Self>) {
        let terminals = branch_terminals(self.plan, &self.branch, cx);
        if self.terminals != terminals {
            self.terminals = terminals;
            cx.notify();
        }
    }

    fn plan<'a>(&self, cx: &'a App) -> Option<&'a Plan> {
        self.project.read(cx).plan(self.plan)
    }

    /// As it really is, also while a change to the plan waits.
    fn tree(&self, cx: &App) -> Option<Tree> {
        let project = self.project.read(cx);
        let mut plan = project.plan(self.plan)?.clone();
        plan.change = None;
        Some(Tree::of(&plan, project.agents()))
    }

    fn decide(&mut self, button: Decides, decision: BranchDecision, cx: &mut Context<Self>) {
        // They would be left in a folder that is gone.
        let folder_is_free = match decision {
            BranchDecision::Merge
            | BranchDecision::MergeUnchecked
            | BranchDecision::Close
            | BranchDecision::Drop => end_terminals(self.terminals.clone(), cx),
            _ => Task::ready(Ok(())),
        };
        let call = DecideBranch {
            plan: self.plan,
            branch: self.branch.clone(),
            decision,
        };
        send_after(
            folder_is_free,
            self,
            |this| &mut this.sending,
            button,
            call,
            Self::answered,
            cx,
        );
        self.show_in_note(cx);
    }

    fn answered(&mut self, cx: &mut Context<Self>) {
        if self.sending.error().is_none() {
            self.asks = None;
        }
        self.show_in_note(cx);
    }

    fn show_in_note(&self, cx: &mut Context<Self>) {
        if let Some(Asks::Note { note, .. } | Asks::Command { note, .. }) = &self.asks {
            let is_sending = self.sending.is_busy();
            note.update(cx, |note, cx| note.set_sending(is_sending, cx));
        }
    }

    /// Asks once more if something would be lost or stopped by it.
    pub(crate) fn ask_or_decide(&mut self, button: Decides, cx: &mut Context<Self>) {
        let Some(tree) = self.tree(cx) else {
            return;
        };
        let Some(branch) = tree.branch(&self.branch) else {
            return;
        };
        let project = self.project.read(cx);
        let at_work = project
            .agents()
            .iter()
            .filter(|agent| {
                let seat = agent.seat.as_ref();
                seat.is_some_and(|seat| seat.is_in(self.plan, &self.branch))
                    && (agent.status == AgentStatus::Working || agent.status.needs_user())
            })
            .count();
        let stops = stopped(at_work, self.terminals.len());
        // Discarding always asks, as nothing brings the branch back.
        let (decision, loses) = match button {
            Decides::Discard => (
                BranchDecision::Drop,
                Some(lost_by_discarding(branch, stops)),
            ),
            Decides::MergeUnchecked => (
                BranchDecision::MergeUnchecked,
                (!stops.is_empty()).then(|| stops.join(" ")),
            ),
            Decides::Close => (
                BranchDecision::Close,
                (!stops.is_empty()).then(|| stops.join(" ")),
            ),
            _ => (
                BranchDecision::Merge,
                (!stops.is_empty()).then(|| stops.join(" ")),
            ),
        };
        self.sending = Sending::Idle;
        match loses {
            Some(loses) => {
                self.asks = Some(Asks::WhetherTo {
                    button,
                    decision,
                    question: loses.into(),
                });
                cx.notify();
            }
            None => self.decide(button, decision, cx),
        }
    }

    fn ask_for_note(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        let note = cx.new(|cx| Note::new(text, "Send back", window, cx));
        let subscriptions = [
            cx.subscribe(&note, |this, _, SendNote(note), cx| {
                let decision = BranchDecision::SendBack { note: note.clone() };
                this.decide(Decides::SendBack, decision, cx)
            }),
            cx.subscribe(&note, |this, _, _: &DismissEvent, cx| this.stop_asking(cx)),
        ];
        self.sending = Sending::Idle;
        self.asks = Some(Asks::Note {
            note,
            _subscriptions: subscriptions,
        });
        cx.notify();
    }

    /// Starts the project in the folder of the branch. The first time the user says
    /// with what, or if they want something else.
    fn run(&mut self, asks: bool, window: &mut Window, cx: &mut Context<Self>) {
        let RunCommand { saved, guess } = self.run_command(cx);
        if let Some(command) = saved.clone().filter(|_| !asks) {
            self.open_terminal(Some(command), cx);
            return;
        }
        let suggested = saved.or(guess).unwrap_or_default();
        let note = cx.new(|cx| Note::for_command(&suggested, "Save and run", window, cx));
        let subscriptions = [
            cx.subscribe(&note, |this, _, SendNote(command), cx| {
                this.save_and_run(command.clone(), cx)
            }),
            cx.subscribe(&note, |this, _, _: &DismissEvent, cx| this.stop_asking(cx)),
        ];
        self.sending = Sending::Idle;
        self.asks = Some(Asks::Command {
            note,
            _subscriptions: subscriptions,
        });
        cx.notify();
    }

    fn save_and_run(&mut self, command: String, cx: &mut Context<Self>) {
        let call = SaveRunCommand {
            directory: self.project.read(cx).directory().to_owned(),
            command: command.clone(),
        };
        send(
            self,
            |this| &mut this.sending,
            Decides::Run,
            call,
            move |this, cx| {
                if this.sending.error().is_none() {
                    this.open_terminal(Some(command), cx);
                }
                this.answered(cx);
            },
            cx,
        );
        self.show_in_note(cx);
    }

    fn open_terminal(&self, command: Option<String>, cx: &mut Context<Self>) {
        cx.emit(PlanViewEvent::OpenTerminal {
            plan: self.plan,
            branch: self.branch.clone(),
            command,
        });
    }

    fn run_command(&self, cx: &App) -> RunCommand {
        let state = self.project.read(cx).state();
        state.map(|state| state.run.clone()).unwrap_or_default()
    }

    fn stop_asking(&mut self, cx: &mut Context<Self>) {
        self.asks = None;
        self.sending = Sending::Idle;
        cx.notify();
    }

    fn render_buttons(&self, branch: &TreeBranch, cx: &mut Context<Self>) -> impl IntoElement {
        let this = cx.entity();
        let place = branch.branch.place.as_ref();
        let is_checking = branch.branch.is_merging();
        let is_refused = is_refused(&branch.branch);
        let is_ready = matches!(branch.branch.state, BranchState::Ready { .. }) && !is_checking;
        // Then the user has only read it, and no work can be lost.
        let is_to_read = is_ready && branch.branch.only_looks();
        let can_send_back = is_ready || branch.standing == Standing::Failed;
        let has_begun = branch.branch.state != BranchState::Waiting;
        let button = |id, label: SharedString, button, does: fn(&mut Self, &mut Context<Self>)| {
            let this = this.clone();
            decides(id, label, button, &self.sending, move |_, cx| {
                this.update(cx, does)
            })
        };
        let close = is_to_read.then(|| {
            let this = this.clone();
            primary(
                "close-branch",
                "Close branch".to_owned(),
                Decides::Close,
                &self.sending,
                move |_, cx| this.update(cx, |this, cx| this.ask_or_decide(Decides::Close, cx)),
                cx,
            )
            .into_any_element()
        });
        let can_merge = is_ready && !is_to_read;
        let merge = place.filter(|_| can_merge && !is_refused).map(|place| {
            let this = this.clone();
            primary(
                "merge-branch",
                format!("Merge into {}", place.into),
                Decides::Merge,
                &self.sending,
                move |_, cx| this.update(cx, |this, cx| this.ask_or_decide(Decides::Merge, cx)),
                cx,
            )
            .into_any_element()
        });
        let checking = is_checking.then(|| {
            let stop = button(
                "stop-merge",
                "Stop".into(),
                Decides::StopMerge,
                |this, cx| this.decide(Decides::StopMerge, BranchDecision::StopMerge, cx),
            );
            let stop = stop
                .style(ButtonStyle::Outlined)
                .tooltip(Tooltip::text("Ends the checks and merges nothing"));
            h_flex()
                .gap_1()
                .child(findable("stop-merge", stop))
                .child(self.render_merge_unchecked("Merge without waiting", cx))
        });
        let sort_out = is_refused.then(|| self.render_ways_out(cx));
        let review = place
            .filter(|_| has_begun && !is_to_read && !self.is_toolbar)
            .map(|place| {
                let event = PlanViewEvent::ReviewChanges {
                    folder: place.folder.clone(),
                    since: place.started_from.clone(),
                };
                review_button(event, cx)
            });
        let tries = place
            .filter(|_| has_begun && !self.is_toolbar)
            .map(|_| self.render_tries(cx));
        let push = place.filter(|_| can_merge).map(|place| {
            let push = button("push-branch", "Push".into(), Decides::Push, |this, cx| {
                this.decide(Decides::Push, BranchDecision::Push, cx)
            });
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
                .on_click(cx.listener(|this, _, window, cx| this.ask_for_note("", window, cx)))
        });
        let discard = (!is_to_read).then(|| {
            let discard = button(
                "discard-branch",
                "Discard branch".into(),
                Decides::Discard,
                |this, cx| this.ask_or_decide(Decides::Discard, cx),
            );
            // Apart from the others, as it throws work away.
            findable("discard-branch", discard.color(Color::Muted)).ml_auto()
        });
        let has_tries = tries.is_some();
        let fits_one_row = !has_tries || is_to_read || (push.is_none() && send_back.is_none());
        let row = || h_flex().flex_wrap().gap_1();
        let look_and_merge = row()
            .children(close.map(|button| findable("close-branch", button)))
            .children(merge.map(|button| findable("merge-branch", button)))
            .children(checking)
            .children(sort_out)
            .children(review)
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
    }

    /// What the user tries the branch with.
    fn render_tries(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let saved = self.run_command(cx).saved;
        let is_running = self.terminals.iter().any(|it| it.runs.is_some());
        let run_tip: SharedString = match (&saved, is_running) {
            (Some(command), true) => format!("Ends {command} and starts it again").into(),
            (Some(command), false) => format!("Starts {command} in the branch's folder").into(),
            (None, _) => "Starts the project in the branch's folder".into(),
        };
        let run = Button::new("run-branch", if is_running { "Run again" } else { "Run" })
            .tab_index(0_isize)
            .start_icon(Icon::new(IconName::PlayOutlined).size(IconSize::Small))
            .tooltip(Tooltip::text(run_tip))
            .on_click(cx.listener(|this, _, window, cx| this.run(false, window, cx)));
        let change = saved.is_some().then(|| {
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
            .child(findable("run-branch", run))
            .children(change.map(|button| findable("change-command", button)))
            .child(findable("open-terminal", terminal))
    }

    /// Its folder is gone, but all of it is one commit of the project.
    fn render_merged(&self, commit: &str, cx: &mut Context<Self>) -> impl IntoElement {
        let commit = commit.to_owned();
        h_flex().child(review_button(PlanViewEvent::ShowCommit { commit }, cx))
    }

    fn render_question(
        &self,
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
            this.update(cx, |this, cx| this.decide(button, decision.clone(), cx))
        });
        v_flex()
            .gap_1p5()
            .child(Label::new(question).size(LabelSize::Small))
            .child(
                h_flex()
                    .gap_1()
                    .child(findable("confirm", confirm.style(ButtonStyle::Outlined)))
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
    fn render_ways_out(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let (send_back, again) = (cx.entity(), cx.entity());
        let send_back = primary(
            "send-refusal-back",
            "Send back to sort it out",
            Decides::SendBack,
            &self.sending,
            move |window, cx| {
                let note = "Sort out what kept it from being merged.";
                send_back.update(cx, |this, cx| this.ask_for_note(note, window, cx))
            },
            cx,
        );
        let button = Decides::Merge;
        let again = decides(
            "merge-branch",
            "Try again",
            button,
            &self.sending,
            move |_, cx| again.update(cx, |this, cx| this.ask_or_decide(button, cx)),
        );
        // Nothing but a check can be left out.
        let has_printed = !self.printed.read(cx).source().is_empty();
        h_flex()
            .gap_1()
            .child(findable("send-refusal-back", send_back))
            .child(findable("merge-branch", again))
            .when(has_printed, |this| {
                this.child(self.render_merge_unchecked("Merge anyway", cx))
            })
    }

    fn render_merge_unchecked(
        &self,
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
            move |_, cx| this.update(cx, |this, cx| this.ask_or_decide(button, cx)),
        );
        findable("merge-unchecked", merge)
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

/// What ends when the folder of the branch is removed.
fn stopped(at_work: usize, terminals: usize) -> Vec<String> {
    let agents = match u32::try_from(at_work) {
        Ok(0) | Err(_) => None,
        Ok(1) => Some("1 agent is still at work on this branch and will be stopped.".into()),
        Ok(count) => Some(format!(
            "{} are still at work on this branch and will be stopped.",
            agents(count)
        )),
    };
    let terminals = match terminals {
        0 => None,
        1 => Some("Your terminal in its folder will be closed.".into()),
        count => Some(format!(
            "Your {count} terminals in its folder will be closed."
        )),
    };
    agents.into_iter().chain(terminals).collect()
}

fn lost_by_discarding(branch: &TreeBranch, mut lost: Vec<String>) -> String {
    let done = branch.done_steps();
    let open = branch.planned_steps() - done;
    if open > 0 {
        lost.push(format!("{} won't be done.", steps(open)));
    }
    if done > 0 {
        lost.push(format!("{} will not be merged.", finished(done)));
    }
    lost.push(match &branch.branch.place {
        Some(place) => format!(
            "Its own folder is removed. What was committed stays in the git branch {}.",
            place.git_branch
        ),
        None => "Nothing of it has started yet.".into(),
    });
    lost.join(" ")
}

fn finished(count: usize) -> String {
    match count {
        1 => "1 finished step".into(),
        count => format!("{count} finished steps"),
    }
}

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
            Some(Asks::Note { note, .. }) => note.clone().into_any_element(),
            Some(Asks::Command { note, .. }) => v_flex()
                .gap_1p5()
                .child(Label::new("What starts this project?").size(LabelSize::Small))
                .child(note.clone())
                .into_any_element(),
            Some(Asks::WhetherTo {
                button,
                decision,
                question,
            }) => self
                .render_question(*button, decision.clone(), question.clone(), cx)
                .into_any_element(),
            None if branch.branch.state.is_over() => match &branch.branch.state {
                BranchState::Merged {
                    commit: Some(commit),
                    ..
                } if !self.is_toolbar => self.render_merged(commit, cx).into_any_element(),
                _ => gpui::Empty.into_any_element(),
            },
            // It is over in a moment.
            None if matches!(branch.branch.merging(), Some(Merging::Joining { .. })) => {
                gpui::Empty.into_any_element()
            }
            None => self.render_buttons(branch, cx).into_any_element(),
        };
        let is_refused = is_refused(&branch.branch);
        let links = || TextLinks::new(folder.clone(), cx.entity().downgrade());
        let (report_links, printed_links) = (links(), links());
        let refusal =
            is_refused.then(|| self.render_refusal(line.clone(), printed_links, window, cx));
        let failure = self.sending.error().map(|(_, error)| failure(error));
        if self.is_toolbar {
            let has_line = branch.branch.state.is_over() || branch.branch.is_merging();
            return v_flex()
                .key_context("BranchActions")
                .w_full()
                .gap_1p5()
                .when(has_line, |this| {
                    this.child(Label::new(line).size(LabelSize::Small))
                })
                .children(refusal)
                .children(failure)
                .child(ask);
        }
        let is_page = self.page_content.is_some();
        // Where there is little room, it is for what is to be decided now.
        let has_outcome = !self.outcome.read(cx).source().is_empty() && (is_page || !is_refused);
        // Below it, its manager keeps room to be talked to.
        let is_above_manager = !is_page && branch.branch.manager.is_some();
        v_flex()
            .key_context("BranchActions")
            .w_full()
            // The buttons stay in view, however long the report is.
            .when(!is_page && !is_above_manager, |this| this.max_h_full())
            // About seventy characters.
            .when(is_page, |this| this.max_w(rems(35.)))
            .gap_2()
            .when(!is_refused, |this| {
                this.child(
                    h_flex()
                        .gap_1p5()
                        .child(StandingIcon::new(standing))
                        .child(Label::new(line).size(LabelSize::Small).truncate()),
                )
            })
            .when(has_outcome, |this| {
                this.child(
                    div()
                        .id("branch-outcome")
                        .when(!is_page, |this| this.min_h_0().overflow_y_scroll())
                        .when(is_above_manager, |this| this.max_h_64())
                        .child(rendered(&self.outcome, report_links, window, cx)),
                )
            })
            .when_some(link, |this, link| {
                this.child(
                    h_flex().child(
                        Button::new("pushed-link", "Open pull request")
                            .tab_index(0_isize)
                            .end_icon(Icon::new(IconName::ArrowUpRight).size(IconSize::XSmall))
                            .tooltip(Tooltip::text(link.clone()))
                            .on_click(move |_, _, cx| cx.open_url(&link)),
                    ),
                )
            })
            .children(self.page_content.clone())
            .children(refusal)
            .children(failure)
            .child(ask)
    }
}
