//! What an AI fills in to call a tool. The schemas that it gets are made from
//! these types, so what stands behind `///` here is written for it.
//!
//! A value that can't be used is reported and left out, and the rest is looked at
//! all the same, so that an AI hears of all its mistakes at once. This is why
//! everything has a default when it is read, while the schema says what is
//! required: whatever is neither an `Option` nor has a default of its own.
//!
//! `choices` marks what depends on the project. [`Choices`](super::schema::Choices)
//! puts the possible values there.

use agent_hub_client::Verdict;
use schemars::JsonSchema;
use serde::Deserialize;

/// A tool that takes nothing.
#[derive(Debug, Default, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
#[schemars(!default)]
pub struct Nothing {}

#[derive(Debug, Default, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
#[schemars(!default)]
pub struct ProposePlan {
    /// A few words for the whole plan.
    pub title: String,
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
    /// What is different and why, in a sentence for the user.
    pub why: String,
    /// Only what is new or different. All other branches stay as they are, and so does
    /// what you leave out of a branch that is there already.
    #[serde(default)]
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
    /// The ids of the branches that it builds on. It starts when they are ready.
    #[serde(default)]
    pub after: Vec<String>,
    /// A git branch, or a pull request such as `#12`. Leave it out to start from what
    /// the project is on now.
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

/// One job for one agent.
#[derive(Debug, Default, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
#[schemars(!default)]
pub struct Step {
    /// A short name that no other step of the branch has, such as `tests`.
    pub id: String,
    /// A few words for the chart.
    pub title: String,
    /// Everything that the agent has to know. It sees nothing else but the goal of the
    /// branch and the answers of the steps in `after`. It has a folder of its own, so name
    /// files from the top of the project, such as `src/main.rs`.
    pub task: String,
    pub agent: Agent,
    /// `write` changes files. `review` reads what another step wrote and says whether
    /// it is good. `read` finds something out and changes nothing.
    #[schemars(required)]
    pub does: Option<Does>,
    /// Only if it writes: a shell command, run as it is, that fails without the work and
    /// succeeds with it, such as `python3 -m unittest`. Not a description. Read the
    /// project before you name it. It runs on the committed work, so it can't look at
    /// what is uncommitted.
    pub check: Option<String>,
    /// Only for a review, and always for one: the id of the step whose work it reads.
    pub reviews: Option<String>,
    /// The ids of the steps that have to be done before. Leave it out for a review: it
    /// begins when there is something to read.
    #[serde(default)]
    pub after: Vec<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Does {
    Write,
    Review,
    Read,
}

/// Who does it.
#[derive(Debug, Default, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
#[schemars(!default)]
pub struct Agent {
    /// The name of a saved agent, or of a new one that you describe in `new`.
    pub name: String,
    /// What it runs on for this. Leave it out only if the agent has a model of its own
    /// that suits the work.
    pub model: Option<String>,
    /// How hard it thinks. Leave it out only if the agent has an effort of its own that
    /// suits the work.
    pub effort: Option<String>,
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

#[derive(Debug, Default, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
#[schemars(!default)]
pub struct FinishReview {
    /// `good` if the work can be used as it is.
    #[schemars(with = "VerdictChoice")]
    pub verdict: Option<Verdict>,
    /// Every problem with its file, its line, what goes wrong and when. If there is
    /// none, what you looked at.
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
    /// One fact in one sentence that makes sense without this conversation.
    pub fact: String,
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
    /// The number of the request.
    pub id: u64,
    /// The complete answer. The other agent sees nothing else.
    pub text: String,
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
