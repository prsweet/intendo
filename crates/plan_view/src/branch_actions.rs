mod render;
mod results;

use agent_hub_client::{
    AgentStatus, Branch, BranchDecision, BranchId, BranchPlace, BranchState, DecideBranch, Merging,
    Plan, PlanId, PlanState, RunCommand, SaveRunCommand,
};
use agent_hub_store::{
    BranchTerminal, ProjectAgents, Unfinished, UnfinishedWork, branch_terminals, end_terminals,
};
use gpui::{AnyView, DismissEvent, Entity, EventEmitter, Subscription, Task};
use hc_terminal::HcTerminals;
use markdown::Markdown;
use ui::prelude::*;
use util::ResultExt as _;

use crate::PlanViewEvent;
use crate::detail::Detail;
use crate::note::{Note, SendNote};
use crate::sending::{Sending, send, send_after};
use crate::text::set_text;
use crate::tree::{Tree, TreeBranch};
use crate::words::{agents, steps};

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
    expanded_step: Option<Detail>,
    report_scroll: gpui::ScrollHandle,
    more_actions: bool,
    toolbar: Option<ToolbarOf>,
    unfinished: Entity<UnfinishedWork>,
    /// What the project has checked out, once it can be merged.
    project_is_on: Option<SharedString>,
    look_what_project_is_on: Task<()>,
    /// Those that the user opened in its folder.
    terminals: Vec<BranchTerminal>,
    _subscriptions: Vec<Subscription>,
}

/// Above what a row of buttons stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToolbarOf {
    Files,
    /// What the branch has changed in them.
    Changes,
}

/// What it wants to know from the user before it goes on.
enum Asks {
    WhetherTo {
        revision: u64,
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
        let unfinished = UnfinishedWork::global(cx);
        let mut subscriptions = vec![
            cx.observe(&project, |this: &mut Self, _, cx| this.project_changed(cx)),
            cx.observe(&unfinished, |_, _, cx| cx.notify()),
        ];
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
            expanded_step: None,
            report_scroll: gpui::ScrollHandle::new(),
            more_actions: false,
            toolbar: None,
            unfinished,
            project_is_on: None,
            look_what_project_is_on: Task::ready(()),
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
        if content.is_none() {
            self.expanded_step = None;
            self.report_scroll = gpui::ScrollHandle::new();
            self.more_actions = false;
        }
        self.page_content = content;
        cx.notify();
    }

    /// Only one row, with what is needed where the work itself is in view. The page of
    /// the branch has the rest.
    pub fn show_as_toolbar(&mut self, of: ToolbarOf, cx: &mut Context<Self>) {
        self.toolbar = Some(of);
        cx.notify();
    }

    /// The user is asked before they merge without it.
    fn unfinished(&self, cx: &App) -> Unfinished {
        self.unfinished.read(cx).of(self.plan, &self.branch)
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
        let can_be_merged = branch.is_some_and(|branch| {
            matches!(branch.state, BranchState::Ready { .. }) && !branch.only_looks()
        });
        if let Some(detail) = &self.expanded_step {
            let step = detail
                .place
                .step
                .as_ref()
                .and_then(|id| branch?.step(id))
                .cloned();
            match step {
                Some(step) => detail.set_step(&step, &self.project, cx),
                None => self.expanded_step = None,
            }
        }
        if can_be_merged {
            self.look_what_project_is_on(cx);
        }
        set_text(&self.outcome, &outcome, cx);
        set_text(&self.printed, &printed.unwrap_or_default(), cx);
        cx.notify();
    }

    fn look_what_project_is_on(&mut self, cx: &mut Context<Self>) {
        // Not the folder that the window shows, as that can be the one of the branch.
        let Some(state) = self.project.read(cx).state() else {
            return;
        };
        let folder = state.root.clone();
        let found = cx.background_spawn(async move { agent_changes::checked_out(&folder).await });
        self.look_what_project_is_on = cx.spawn(async move |this, cx| {
            let found = found.await.log_err().flatten();
            this.update(cx, |this, cx| {
                if this.project_is_on != found {
                    this.project_is_on = found;
                    cx.notify();
                }
            })
            .log_err();
        });
    }

    #[cfg(test)]
    pub(crate) fn project_is_on(&self) -> Option<&SharedString> {
        self.project_is_on.as_ref()
    }

    /// Said if a merge doesn't reach what the user has before them. A branch that began
    /// from another git branch goes back into that one.
    fn goes_elsewhere(&self, place: &BranchPlace) -> Option<String> {
        let on = self.project_is_on.as_ref()?;
        let into = &place.into;
        (on != into).then(|| {
            format!("Merging changes only {into}. Your project is on {on} and stays as it is.")
        })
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

    /// Whether there is anything to say or decide. Once a plan is done, its branches
    /// can still say how they ended.
    pub fn has_run(&self, cx: &App) -> bool {
        self.plan(cx)
            .is_some_and(|plan| matches!(plan.state, PlanState::Running | PlanState::Done))
    }

    /// As it really is, also while a change to the plan waits.
    fn tree(&self, cx: &App) -> Option<Tree> {
        let project = self.project.read(cx);
        let mut plan = project.plan(self.plan)?.clone();
        plan.change = None;
        Some(Tree::of(&plan, project.agents()))
    }

    fn decide(
        &mut self,
        revision: u64,
        button: Decides,
        decision: BranchDecision,
        cx: &mut Context<Self>,
    ) {
        if self
            .plan(cx)
            .and_then(|plan| plan.branch(&self.branch))
            .is_none_or(|branch| branch.revision != revision)
        {
            self.sending = Sending::Failed(button, agent_hub_client::STALE.into());
            cx.notify();
            return;
        }
        // They would be left in a folder that is gone.
        let folder_is_free = match decision {
            BranchDecision::Merge
            | BranchDecision::MergeUnchecked
            | BranchDecision::Close
            | BranchDecision::Drop => end_terminals(self.terminals.clone(), cx),
            _ => Task::ready(Ok(())),
        };
        let call = DecideBranch {
            revision,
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
    pub(crate) fn ask_or_decide(&mut self, revision: u64, button: Decides, cx: &mut Context<Self>) {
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
        let unfinished = self.unfinished(cx).in_words().into_iter();
        let stops = stopped(at_work, self.terminals.len());
        let stops = unfinished.chain(stops).collect::<Vec<_>>();
        let decision = match button {
            Decides::Discard => BranchDecision::Drop,
            Decides::MergeUnchecked => BranchDecision::MergeUnchecked,
            Decides::Close => BranchDecision::Close,
            _ => BranchDecision::Merge,
        };
        // Discarding always asks, as nothing brings the branch back.
        let loses = match button {
            Decides::Discard => Some(lost_by_discarding(branch, stops)),
            _ => (!stops.is_empty()).then(|| stops.join(" ")),
        };
        self.sending = Sending::Idle;
        match loses {
            Some(loses) => {
                self.asks = Some(Asks::WhetherTo {
                    revision,
                    button,
                    decision,
                    question: loses.into(),
                });
                cx.notify();
            }
            None => self.decide(revision, button, decision, cx),
        }
    }

    fn ask_for_note(
        &mut self,
        revision: u64,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let note = cx.new(|cx| Note::new(text, "Send back", window, cx));
        let subscriptions = [
            cx.subscribe(&note, move |this, _, SendNote(note), cx| {
                let decision = BranchDecision::SendBack { note: note.clone() };
                this.decide(revision, Decides::SendBack, decision, cx)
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
