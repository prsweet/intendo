//! What an AI fills in to call a tool. The schemas that it gets are made from
//! these types, so what stands behind `///` here is written for it.
//!
//! A value that can't be used is reported and left out, and the rest is looked at
//! all the same, so that an AI hears of all its mistakes at once. This is why
//! everything has a default when it is read, while the schema says what is
//! required: whatever is neither an `Option` nor has a default of its own.
//!
//! `choices` marks what depends on the project. [`Choices`](super::schema::Choices)
//! puts the possible values there. `brief` leaves out what is described inside of a
//! field: each request of an agent carries all of it, and whoever has such a tool has
//! `propose_plan` too, which explains what a branch and an agent are.

use std::num::NonZeroUsize;

use agent_hub_client::{About, RequestNumber, Verdict};
use schemars::JsonSchema;
use serde::Deserialize;

#[derive(Debug, Default, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
#[schemars(!default)]
pub struct MyWork {}

#[derive(Debug, Default, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
#[schemars(!default)]
pub struct ListAgents {}

#[derive(Debug, Default, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
#[schemars(!default)]
pub struct History {
    /// Project file. Add a line for Git.
    pub file: Option<String>,
    /// Line in HEAD, from 1.
    pub line: Option<NonZeroUsize>,
    /// Topic or literal text.
    pub query: Option<String>,
    /// Job id or answer-14 for details.
    pub id: Option<String>,
}

#[derive(Debug, Default, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
#[schemars(!default)]
pub struct LeadProject {
    /// Only if asked, the address showing this conversation.
    pub terminal: Option<String>,
    /// Only if the user means another project than that of the folder you run in: the full
    /// path of its folder.
    pub folder: Option<String>,
}

#[derive(Debug, Default, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
#[schemars(!default)]
pub struct ProposePlan {
    /// A few words for the whole plan.
    pub title: String,
    /// What the user wrote that led to this plan, copied from the conversation and not
    /// rephrased. Only what matters for why it is done and how. Whoever asks later why
    /// something is as it is gets this as the words of the user.
    pub user_asked: String,
    pub branches: Vec<Branch>,
    /// Why these agents, models and efforts, in two or three short sentences for the
    /// user: which work needs a strong model and which does not, what is left out to save
    /// tokens, and which limit is nearly used up.
    pub why_this_team: String,
}

#[derive(Debug, Default, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
#[schemars(!default)]
pub struct ChangePlan {
    /// The number of the plan.
    pub plan: u64,
    /// What the user wrote that led to this change, as for `propose_plan`. Left out if
    /// it was not the user who wanted it.
    #[serde(default)]
    pub user_asked: Option<String>,
    /// What is different and why, in a sentence for the user.
    pub why: String,
    /// Only what is new or different. All other branches stay as they are, and so does
    /// what you leave out of a branch that is there already.
    #[serde(default)]
    #[schemars(extend("brief" = true))]
    pub branches: Vec<Branch>,
    /// What is not wanted any more: the ids of branches such as `pr-1`, or of steps such
    /// as `pr-1/tests`.
    #[serde(default)]
    pub drop: Vec<String>,
}

/// One piece of work that the user can look at and merge on its own.
#[derive(Debug, Default, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
#[schemars(!default)]
pub struct Branch {
    /// A short name that no other branch has, such as `pr-1`.
    pub id: String,
    /// A few words for the chart.
    pub title: String,
    /// What has to be true when it is done. Everybody who works on it is told this, so
    /// say nothing here about who does the work.
    pub goal: String,
    /// What the user said about who should do the work, such as which CLI, model or
    /// effort for what. Only the manager of the branch is told this.
    pub staffing: Option<String>,
    /// Who plans the steps and leads the work. Leave it out for a small job and
    /// give the steps yourself.
    pub manager: Option<Agent>,
    /// Leave them out if there is a manager, who then plans them.
    #[serde(default)]
    pub steps: Vec<Step>,
    /// The name of a saved team. It stands for its manager and its steps, so leave
    /// those out.
    #[schemars(extend("choices" = "teams"))]
    pub team: Option<String>,
    /// The ids of the branches that it builds on. It starts when they are ready, with their
    /// work in it. Of one that changes nothing it gets what was found, but no files: to
    /// repair a pull request that was reviewed before, give `starts_from` here as well.
    #[serde(default)]
    pub after: Vec<String>,
    /// A local git branch starts the work there AND merges it back there. To bring
    /// saved work into the project's checked-out branch, use its commit ID instead.
    /// A tag or pull request such as `#12` also merges into the checked-out branch.
    /// Omit for the project itself. Work inherited from an open branch in `after`
    /// takes precedence. Check the destination with check_plan once started.
    pub starts_from: Option<String>,
    /// How many employees may work at the same time. 3 if left out.
    #[schemars(range(min = 1))]
    pub employees_at_once: Option<u32>,
}

#[derive(Debug, Default, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
#[schemars(!default)]
pub struct PlanBranch {
    /// Only what is new or different. All other steps stay as they are. A step that is
    /// there already starts again with what you give it now.
    #[serde(default)]
    pub steps: Vec<Step>,
    /// The ids of the steps that are not wanted any more.
    #[serde(default)]
    pub drop: Vec<String>,
    /// Only if the branch has steps already, and then always: what is new or different
    /// and why, in a sentence for the user.
    pub why: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(untagged)]
pub enum Advice {
    Answer(u64),
    Ask(Question),
}

#[derive(Debug, Default, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
#[schemars(!default)]
pub struct Question {
    /// Name or address of a running chat marked for advice in `list_agents`.
    pub ask: String,
    /// What to ask before the employee starts.
    pub question: String,
}

/// One job for one agent.
#[derive(Debug, Default, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
#[schemars(!default)]
pub struct Step {
    /// A short name that no other step of the branch has, such as `tests`.
    pub id: String,
    /// A few words for the chart.
    pub title: String,
    /// Everything that the agent has to know and is not told anyway. It is told the goal of
    /// the branch, the answers of the steps in `after` and its `check`. A reviewer is also
    /// told the task, the answer and the changes of the step that it reviews, and a tester
    /// all changes of the branch. So say none of that again. It has a folder of its own, so
    /// name files from the top of the project, such as `src/main.rs`.
    pub task: String,
    /// Give a request number to reuse its answer in this project.
    /// Give {ask, question} to ask a running chat when the step is ready.
    /// The chat only answers and the employee does the work.
    /// For a new question in `plan_branch`, use `ask_manager` instead.
    #[schemars(with = "Option<Question>", extend("type" = ["integer", "object"]))]
    pub advice: Option<Advice>,
    pub agent: Agent,
    /// `write` changes files. `review` says whether what one step wrote is good, before it
    /// goes into the branch. `test` uses what is in the branch as its user would, and says
    /// whether it works. `read` finds something out and changes nothing.
    #[schemars(required)]
    pub does: Option<Does>,
    /// Only if it writes, and always then: a shell command, run as it is, that fails without
    /// the work and succeeds with it, such as `python3 -m unittest`. Not a description. Read
    /// the project before you name it, and take one that runs its other tests too: it runs
    /// again before the merge, together with what others did. It runs on the committed work,
    /// so it can't look at what is uncommitted.
    pub check: Option<String>,
    /// True instead of a `check`, only if nothing can be run for it, as for a text.
    #[serde(default)]
    pub no_check: bool,
    /// Only for a review, and always for one: the id of the step whose work it judges.
    pub reviews: Option<String>,
    /// The ids of the steps that have to be done before, for a test all those whose result it
    /// tries. Leave it out for a review: it begins when there is something to read.
    #[serde(default)]
    pub after: Vec<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Does {
    Write,
    Review,
    Test,
    Read,
}

/// Who does it.
#[derive(Debug, Default, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
#[schemars(!default)]
pub struct Agent {
    /// The name of a saved agent, or of a new one that you describe in `new`.
    pub name: String,
    /// What it runs on. Leave it out for a saved agent that has a model of its own: the
    /// user chose that one.
    pub model: Option<String>,
    /// How hard it thinks. Leave it out like `model`.
    pub effort: Option<String>,
    /// Only if a saved agent has to run on another model or effort than its own, and then
    /// always: what about this work needs that, or that the user wants it. The user reads it.
    pub why_not_its_own: Option<String>,
    /// Only for an agent that is not saved yet, and only the first time you name it.
    pub new: Option<NewAgent>,
}

#[derive(Clone, Debug, Default, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
#[schemars(!default)]
pub struct NewAgent {
    /// The command line agent that it runs on.
    #[schemars(extend("choices" = "suited"))]
    pub cli: String,
    /// Who it is and how it works, for every task that it will ever get.
    pub instructions: String,
    /// Why none of the saved agents fits, for the user.
    pub why: String,
}

#[derive(Debug, Default, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
#[schemars(!default)]
pub struct CheckPlan {
    /// The number of the plan. All open ones if left out.
    pub plan: Option<u64>,
}

#[derive(Debug, Default, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
#[schemars(!default)]
pub struct TryOut {
    /// One sentence that is true or not: one thing that happens, without a reason, such as
    /// "`shop add 2.50 3` adds an item". If the user and you disagree, what the user says.
    pub claim: String,
    /// What the project does not say, such as what the user did and saw. Whoever tries it
    /// sees nothing of this conversation.
    pub how: Option<String>,
    /// Who tries it, as for a step. A cheap and fast model is enough, unless it is hard to
    /// get there.
    #[schemars(extend("brief" = true))]
    pub agent: Agent,
}

/// [`Finish`] for whoever tried something out.
#[derive(Debug, Default, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
#[schemars(!default)]
pub struct FinishTryOut {
    /// Whether what the sentence says is what happens.
    pub is_so: IsSo,
    /// What you ran and what came, in a few lines, word for word where it counts.
    pub answer: String,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum IsSo {
    Yes,
    No,
    #[default]
    Unclear,
}

impl IsSo {
    pub fn verdict(self) -> Option<Verdict> {
        match self {
            Self::Yes => Some(Verdict::Good),
            Self::No => Some(Verdict::NeedsChanges),
            Self::Unclear => None,
        }
    }
}

#[derive(Debug, Default, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
#[schemars(!default)]
pub struct CheckBranch {
    /// The id of a step, to read all of its answer. If left out, how far every step is.
    pub step: Option<String>,
}

#[derive(Debug, Default, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
#[schemars(!default)]
pub struct SendBack {
    /// The id of what is not right yet.
    pub what: String,
    /// What is wrong or missing, and what it should be.
    pub note: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(transparent)]
pub struct SendStepBack(pub SendBack);

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(transparent)]
pub struct SendBranchBack(pub SendBack);

#[derive(Debug, Default, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
#[schemars(!default)]
pub struct Tell {
    /// The id of what the agent works on.
    pub to: String,
    pub message: String,
}

#[derive(Debug, Default, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
#[schemars(!default)]
pub struct TellUser {
    /// Markdown.
    pub message: String,
}

#[derive(Debug, Default, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
#[schemars(!default)]
pub struct AskManager {
    /// With everything that is needed to answer it, and what you would do yourself.
    pub question: String,
}

#[derive(Debug, Default, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
#[schemars(!default)]
pub struct Finish {
    /// The complete answer. Others see nothing else of what you wrote.
    pub answer: String,
}

/// [`Finish`] for whoever leads a branch.
#[derive(Debug, Default, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
#[schemars(!default)]
pub struct FinishBranch {
    /// Two or three sentences for the user: what the branch has now, and what is open or
    /// different from the goal. They see the steps, the files and the checks beside it.
    pub answer: String,
}

#[derive(Debug, Default, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
#[schemars(!default)]
pub struct FinishVerdict {
    /// `good` if the work can be used as it is.
    #[schemars(with = "VerdictChoice")]
    pub verdict: Option<Verdict>,
    /// Every problem: where it is or what you did, what goes wrong and when. If there is
    /// none, what you looked at and tried.
    pub answer: String,
}

/// [`Verdict`] in a schema. The contract has none of its own.
#[derive(JsonSchema)]
#[serde(rename_all = "snake_case")]
#[expect(dead_code, reason = "only its schema is used")]
enum VerdictChoice {
    Good,
    NeedsChanges,
}

#[derive(Debug, Default, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
#[schemars(!default)]
pub struct Remember {
    /// One fact in one sentence that makes sense without this conversation. Empty if you
    /// only take another one back.
    #[serde(default)]
    pub fact: String,
    /// The fact that is not true any more, as you were told it. Never a decision of the
    /// user, unless they have decided otherwise.
    pub instead_of: Option<String>,
    /// Who has to know it: `project` for everybody who works in this project from now on,
    /// such as a trap in it; `yourself` for you alone, such as how you work here.
    #[schemars(with = "WhoKnows")]
    pub about: Option<About>,
    /// What the user said when they decided this, word for word. `none` if they did not, and
    /// you found it out or concluded it.
    pub users_words: String,
}

/// [`Remember`] for a chat of the user's own, which has nothing of itself that is kept.
#[derive(Debug, Default, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
#[schemars(!default)]
pub struct RememberForAll {
    /// One fact in one sentence that makes sense without this conversation. Empty if you
    /// only take another one back.
    #[serde(default)]
    pub fact: String,
    /// The fact that is not true any more, as you were told it. Never a decision of the
    /// user, unless they have decided otherwise.
    pub instead_of: Option<String>,
    /// What the user said when they decided this, word for word. `none` if they did not, and
    /// you found it out or concluded it.
    pub users_words: String,
}

/// [`Remember`] for whoever is on a branch.
#[derive(Debug, Default, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
#[schemars(!default)]
pub struct RememberOnBranch {
    /// One fact in one sentence that makes sense without this conversation. Empty if you
    /// only take another one back.
    #[serde(default)]
    pub fact: String,
    /// The fact that is not true any more, as you were told it. Never a decision of the
    /// user, unless they have decided otherwise. What holds on the branch, only its
    /// manager takes back.
    pub instead_of: Option<String>,
    /// Who has to know it: `branch` for everybody on this branch until it is merged, such
    /// as a decision of the user, or what was tried and does not work; `project` for
    /// everybody who works in this project from now on, such as a trap in it; `yourself`
    /// for you alone, such as how you work here.
    #[schemars(with = "WhoKnowsOnBranch")]
    pub about: Option<About>,
    /// What the user said when they decided this, word for word. `none` if they did not, and
    /// you found it out or concluded it.
    pub users_words: String,
}

/// [`About`] in a schema, without what the caller can't choose.
#[derive(JsonSchema)]
#[serde(rename_all = "snake_case")]
#[expect(dead_code, reason = "only its schema is used")]
enum WhoKnows {
    Project,
    Yourself,
}

#[derive(JsonSchema)]
#[serde(rename_all = "snake_case")]
#[expect(dead_code, reason = "only its schema is used")]
enum WhoKnowsOnBranch {
    Branch,
    Project,
    Yourself,
}

#[derive(Debug, Default, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
#[schemars(!default)]
pub struct AskAgent {
    /// Its name, or its address such as `t7`.
    pub agent: String,
    /// Everything that it has to know.
    pub task: String,
    /// `false` to go on without waiting for the answer.
    pub wait: Option<bool>,
}

#[derive(Debug, Default, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
#[schemars(!default)]
pub struct CheckRequest {
    /// The number of the request.
    pub id: u64,
}

#[derive(Debug, Default, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
#[schemars(!default)]
pub struct Reply {
    /// The number of the request as it stands in the message, such as `7` or `7-k3f9`.
    #[schemars(with = "String")]
    pub id: RequestNumber,
    /// The complete answer.
    pub text: String,
    /// Project files, e.g. src/main.rs:12.
    pub places: Option<Vec<String>>,
    /// How certain.
    #[serde(default)]
    #[schemars(with = "SureChoice")]
    pub sure: Option<agent_hub_client::Sure>,
}

#[derive(JsonSchema)]
#[serde(rename_all = "snake_case")]
#[expect(dead_code, reason = "only its schema is used")]
enum SureChoice {
    Proven,
    Likely,
    Guess,
}

#[derive(Debug, Default, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
#[schemars(!default)]
pub struct StartAgent {
    /// The name of a saved agent, or a name for a new one.
    pub agent: String,
    /// What a new one runs on. Leave it out for a saved agent.
    #[schemars(extend("choices" = "installed"))]
    pub cli: Option<String>,
    /// Only if the user named one.
    pub model: Option<String>,
    /// Only if the user said how hard it should think.
    pub effort: Option<String>,
    /// What it begins with.
    pub task: Option<String>,
}

#[derive(Debug, Default, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
#[schemars(!default)]
pub struct StopAgent {
    /// Its name or address.
    pub agent: String,
}

#[derive(Debug, Default, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
#[schemars(!default)]
pub struct NameAgent {
    /// Its name or address, such as t5. A chat of another project joins this one, once the
    /// user has said yes to that in Intendo. Only its address finds it.
    pub agent: String,
    /// What it is called from now on, such as "bug fixer".
    pub name: String,
    /// What it does, in the user's words. Without it, that stays as it is.
    pub part: Option<String>,
    /// Whether it leaves this project for that of its own folder, without its name and part.
    #[serde(default)]
    pub leaves: bool,
}
