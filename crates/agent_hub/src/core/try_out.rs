//! Somebody tries out for the project manager whether something is so in the project as it
//! is now.
//!
//! Inside the hub that is a plan with one test and nothing else, so all that holds for the
//! tests of a plan holds here too: the copy, the limits, what it used, and that it goes on
//! after a restart. But nobody approves it, nothing of it can be merged, and it is over
//! with the answer.

use std::path::PathBuf;

use agent_files::AgentFile;
use agent_hub_client::{
    Base, Branch, BranchDraft, BranchId, BranchState, OpenTryOut, Plan, PlanState, Project, Role,
    Step, StepDraft, StepId, StepKind, StepState, TryOut, Verdict,
};
use anyhow::{Result, bail};

use super::records::{Folder, SavedPlan};
use super::{Caller, Core, Job};

/// What its only branch is called, and so its folder and its git worktree.
const BRANCH: &str = "try-out";
const STEP: &str = "runner";

const TELL_THE_USER: &str = "Tell the user first whether it is so, and then what was done and what \
                             happened. If something should be different, that is work for a plan.";

impl Core {
    /// The folder of the project, and the agent for it if that is a new one, which has to
    /// be saved before [`Core::try_out`].
    pub fn agents_to_try(
        &mut self,
        caller: &Caller,
        try_out: &TryOut,
    ) -> Result<(PathBuf, Vec<AgentFile>)> {
        let (_, project) = self.place_of(caller, None)?;
        self.check_choice(project.id(), &try_out.who, Role::Runner)?;
        let new = self.new_among(project.id(), std::iter::once(&try_out.who))?;
        Ok((project.root().to_owned(), new))
    }

    pub fn try_out(&mut self, caller: &Caller, try_out: TryOut, now_ms: u64) -> Result<()> {
        self.require_herdr()?;
        let by = self.party_of(caller)?;
        let (_, project) = self.place_of(caller, None)?;
        let claim = try_out.claim.trim().to_owned();
        if claim.is_empty() {
            bail!("say what should be so");
        }
        let who = self.settled(project.id(), try_out.who);
        self.check_choice(project.id(), &who, Role::Runner)?;
        self.stop_try_outs(&project);
        let mut branch = Branch::new(BranchDraft {
            id: BranchId(BRANCH.into()),
            title: claim.clone(),
            goal: claim.clone(),
            staffing: None,
            manager: None,
            steps: vec![StepDraft {
                id: StepId(STEP.into()),
                title: claim.clone(),
                task: try_out.how.trim().to_owned(),
                advice: None,
                who,
                kind: StepKind::Test,
                after: Vec::new(),
            }],
            after: Vec::new(),
            from: Base::Project,
            limit: 1,
        });
        branch.state = BranchState::Working;
        let id = self.next_plan();
        let plan = Plan {
            state: PlanState::Running,
            ..Plan::new(id, project.id().into(), claim, by, now_ms, vec![branch])
        };
        let mut saved = SavedPlan::new(plan, project.root().to_owned());
        saved.is_try_out = true;
        self.add_plan(saved);
        self.advance(now_ms);
        Ok(())
    }

    fn stop_try_outs(&mut self, project: &Project) {
        let open = self.plans.iter().filter(|(_, saved)| {
            saved.open_try_out().is_some() && saved.plan.project == project.id()
        });
        for id in open.map(|(id, _)| *id).collect::<Vec<_>>() {
            self.change_plan_of(id, |core, saved| core.end_try_out(saved));
        }
    }

    pub(super) fn advance_try_out(&mut self, saved: &mut SavedPlan, now_ms: u64) {
        let (branch, step) = (BranchId(BRANCH.into()), StepId(STEP.into()));
        self.start_step(saved, &branch, &step, now_ms);
        self.copy_project(saved, &branch, &step);
        self.appoint_employee(saved, &branch, &step, now_ms);
        if let Some(result) = result(saved) {
            saved.letters.push(result);
            self.end_try_out(saved);
        }
    }

    fn end_try_out(&mut self, saved: &mut SavedPlan) {
        self.drop_branch(saved, &BranchId(BRANCH.into()));
        saved.plan.state = PlanState::Done;
    }

    /// Asked every time, as for every folder.
    fn copy_project(&mut self, saved: &mut SavedPlan, id: &BranchId, step_id: &StepId) {
        let is_wanted = saved
            .step(id, step_id)
            .is_some_and(|(step, record)| step.state == StepState::Working && !record.has_copy());
        if !is_wanted || self.has_job(saved.plan.id, id, Some(step_id)) {
            return;
        }
        let folder_name = saved.try_out_folder();
        if let Some((_, record)) = saved.branch_mut(id) {
            record.folder = Some(Folder::Named(folder_name.clone()));
        }
        let job = Job::CopyProject {
            folder_name,
            id: step_id.0.clone(),
        };
        self.start_job(saved, id, Some(step_id), job);
    }
}

impl SavedPlan {
    pub(super) fn try_out_folder(&self) -> String {
        format!(".try-out-{}", self.plan.id)
    }

    pub(super) fn role_of(&self, step: &Step) -> Role {
        match self.is_try_out {
            true => Role::Runner,
            false => step.draft.kind.role(),
        }
    }

    pub(super) fn open_try_out(&self) -> Option<OpenTryOut> {
        (self.is_try_out && self.plan.state == PlanState::Running).then(|| OpenTryOut {
            id: self.plan.id,
            claim: self.plan.title.clone(),
        })
    }
}

/// What whoever tries it begins with.
pub(super) fn begins(step: &Step) -> String {
    let claim = format!("Is this so?\n{}", step.draft.title);
    match step.draft.task.as_str() {
        "" => claim,
        how => format!("{claim}\n\n{how}"),
    }
}

/// For whoever asked, once it is over.
fn result(saved: &SavedPlan) -> Option<String> {
    let claim = &saved.plan.title;
    let step = saved.plan.branches.first()?.steps.first()?;
    match &step.state {
        StepState::Done { answer, verdict } => {
            let is_so = match verdict {
                Some(Verdict::Good) => "It is so.",
                Some(Verdict::NeedsChanges) => "It is not so.",
                None => "That did not become clear.",
            };
            Some(format!(
                "It was tried out whether this is so:\n{claim}\n\n{is_so}\n\n{answer}\n\n\
                 {TELL_THE_USER}"
            ))
        }
        StepState::Failed { reason } => Some(format!(
            "It could not be tried out whether this is so:\n{claim}\n\n{reason}"
        )),
        StepState::Waiting
        | StepState::Working
        | StepState::Checking
        | StepState::InReview { .. } => None,
    }
}
