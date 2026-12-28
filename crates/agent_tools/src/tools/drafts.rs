//! What an AI planned, turned into what the hub takes. Names are looked up here,
//! so whatever does not exist is said together with what does. Whether the plan
//! as a whole can run is for the hub to say.

use agent_hub_client::{
    self as planned, AgentChoice, Base, BranchDraft, BranchId, InstalledCli, NewAgent, Plan,
    ProjectState, Role, SavedAgent, SavedTeam, StepDraft, StepId, StepKind, default_limit,
};
use agent_launch::{agent_name, is_same_name};

use super::input::{Advice, Agent, Branch, Does, Step};
use super::schema::{Problems, choose};
use super::words::{does, efforts_of, some_of};

/// Beside the folders of the steps, which are called as those are.
const BRANCH_FOLDER: &str = "branch";

pub struct Drafts<'a> {
    project: &'a ProjectState,
    /// Each is described once in the input and can be named again anywhere.
    new_agents: Vec<NewAgent>,
    problems: &'a mut Problems,
}

/// All branches of a plan, once `branches` are in it. `plan`: the one that is changed,
/// with what is dropped from it. Whatever is not named stays as it is.
pub fn branches(
    branches: Vec<Branch>,
    plan: Option<(&Plan, &[String])>,
    project: &ProjectState,
    problems: &mut Problems,
) -> Vec<BranchDraft> {
    let mut drafts = Drafts::new(project, problems);
    for (index, branch) in branches.iter().enumerate() {
        let at = format!("branches[{index}]");
        if let Some(manager) = &branch.manager {
            drafts.describe(&format!("{at}.manager"), manager);
        }
        drafts.describe_all(&format!("{at}.steps"), &branch.steps);
    }

    let mut planned = Vec::new();
    if let Some((plan, drop)) = plan {
        planned.extend(plan.branches.iter().map(planned::Branch::draft));
        drafts.drop_branches(&mut planned, drop);
    }
    let ids = drafts.ids("branches", branches.iter().map(|branch| branch.id.as_str()));
    let known = planned.iter().map(|branch| branch.id.0.clone());
    let all = known
        .chain(ids.iter().flatten().cloned())
        .collect::<Vec<_>>();
    for (index, (id, branch)) in ids.into_iter().zip(branches).enumerate() {
        let at = format!("branches[{index}]");
        let position = planned.iter().position(|it| Some(&it.id.0) == id.as_ref());
        let before = position.and_then(|position| planned.get(position)).cloned();
        if let Some(draft) = drafts.branch(&at, id, branch, before, &all) {
            put(&mut planned, draft, position);
        }
    }
    planned
}

/// All steps of `branch`, once `steps` are in it and `drop` is not. Whatever is not
/// named stays as it is.
pub fn steps(
    steps: Vec<Step>,
    drop: &[String],
    branch: &planned::Branch,
    project: &ProjectState,
    problems: &mut Problems,
) -> Vec<StepDraft> {
    let mut drafts = Drafts::new(project, problems);
    drafts.describe_all("steps", &steps);
    let mut planned = branch.draft().steps;
    let known = planned.iter().map(|step| step.id.0.clone());
    let dropped = drafts.dropped(drop, &known.collect::<Vec<_>>());
    drop_steps(&mut planned, &dropped);
    drafts.steps("steps", steps, planned)
}

/// Whoever does something that is no part of a plan.
pub fn agent(
    agent: Agent,
    role: Role,
    project: &ProjectState,
    problems: &mut Problems,
) -> Option<AgentChoice> {
    let mut drafts = Drafts::new(project, problems);
    drafts.describe("agent", &agent);
    drafts.agent("agent", agent, role)
}

/// The one of `all` that `id` means.
fn found_in(id: &str, all: &[String]) -> Option<String> {
    let parts = id.split('/').map(agent_name).collect::<Option<Vec<_>>>()?;
    Some(parts.join("/")).filter(|id| all.contains(id))
}

fn unknown(id: &str, all: &[String]) -> String {
    format!("there is no \"{id}\". There is: {}", all.join(", "))
}

fn put<T>(items: &mut Vec<T>, item: T, position: Option<usize>) {
    match position.and_then(|position| items.get_mut(position)) {
        Some(place) => *place = item,
        None => items.push(item),
    }
}

fn drop_steps(steps: &mut Vec<StepDraft>, dropped: &[String]) {
    steps.retain(|step| !dropped.contains(&step.id.0));
    for step in steps {
        step.after.retain(|id| !dropped.contains(&id.0));
    }
}

impl<'a> Drafts<'a> {
    fn new(project: &'a ProjectState, problems: &'a mut Problems) -> Self {
        Self {
            project,
            new_agents: Vec::new(),
            problems,
        }
    }

    fn describe_all(&mut self, at: &str, steps: &[Step]) {
        for (index, step) in steps.iter().enumerate() {
            self.describe(&format!("{at}[{index}].agent"), &step.agent);
        }
    }

    /// Remembers an agent that is new.
    fn describe(&mut self, at: &str, agent: &Agent) {
        let Some(new) = &agent.new else {
            return;
        };
        let Some(name) = agent_name(&agent.name) else {
            return;
        };
        if self.saved(&name).is_some() {
            let problem = format!(
                "there is a saved agent {name} already. Leave `new` out to take it, or choose \
                 another name"
            );
            return self.problems.add(at, problem);
        }
        let agent = NewAgent {
            name,
            cli: new.cli.clone(),
            model: agent.model.clone(),
            effort: agent.effort.clone(),
            instructions: new.instructions.clone(),
            why: new.why.clone(),
        };
        match self.new_agents.iter().find(|it| it.name == agent.name) {
            None => self.new_agents.push(agent),
            Some(known) if known.is_same(&agent) => {}
            Some(_) => {
                let problem = format!(
                    "{} is described twice, and not in the same way. Describe it once and only \
                     name it after that",
                    agent.name
                );
                self.problems.add(at, problem);
            }
        }
    }

    fn saved(&self, name: &str) -> Option<&'a SavedAgent> {
        let mut saved = self.project.saved.iter();
        saved.find(|saved| is_same_name(&saved.name, name))
    }

    /// The ids as they are used in folders and git branches. `None` for one that
    /// can't be used.
    fn ids<'b>(&mut self, at: &str, ids: impl Iterator<Item = &'b str>) -> Vec<Option<String>> {
        let mut found = Vec::<Option<String>>::new();
        for (index, id) in ids.enumerate() {
            let at = format!("{at}[{index}].id");
            // That it is missing was said when it was read.
            let id = match agent_name(id) {
                None if id.is_empty() => None,
                None => {
                    self.problems.add(&at, "needs letters or digits");
                    None
                }
                Some(id) if found.iter().flatten().any(|other| *other == id) => {
                    self.problems.add(&at, format!("{id} is used twice"));
                    None
                }
                Some(id) => Some(id),
            };
            found.push(id);
        }
        found
    }

    /// `pr-1` is a branch and `pr-1/tests` a step of it.
    fn drop_branches(&mut self, branches: &mut Vec<BranchDraft>, drop: &[String]) {
        let known = branches.iter().flat_map(|branch| {
            let steps = branch.steps.iter();
            let steps = steps.map(|step| format!("{}/{}", branch.id, step.id));
            std::iter::once(branch.id.0.clone()).chain(steps)
        });
        let dropped = self.dropped(drop, &known.collect::<Vec<_>>());
        branches.retain(|branch| !dropped.contains(&branch.id.0));
        for branch in branches {
            branch.after.retain(|id| !dropped.contains(&id.0));
            let steps = dropped.iter().filter_map(|id| id.split_once('/'));
            let steps = steps.filter(|(id, _)| *id == branch.id.0);
            let steps = steps.map(|(_, step)| step.to_owned()).collect::<Vec<_>>();
            drop_steps(&mut branch.steps, &steps);
        }
    }

    fn dropped(&mut self, drop: &[String], known: &[String]) -> Vec<String> {
        self.references("drop", drop, known)
    }

    fn reference(&mut self, at: &str, id: &str, all: &[String]) -> Option<String> {
        let found = found_in(id, all);
        if found.is_none() {
            self.problems.add(at, unknown(id, all));
        }
        found
    }

    fn reviewed(&mut self, at: &str, id: &str, all: &[String]) -> Option<String> {
        let found = found_in(id, all);
        if found.is_none() {
            // A weak model puts the review into a branch of its own, and the list of
            // what there is alone does not tell it why the step is not on it.
            let problem = format!(
                "{}. `reviews` names a step of the same branch: put the review into the branch \
                 of the work it reads",
                unknown(id, all)
            );
            self.problems.add(at, problem);
        }
        found
    }

    fn references(&mut self, at: &str, ids: &[String], all: &[String]) -> Vec<String> {
        let ids = ids.iter().enumerate();
        ids.filter_map(|(index, id)| self.reference(&format!("{at}[{index}]"), id, all))
            .collect()
    }

    fn branch(
        &mut self,
        at: &str,
        id: Option<String>,
        branch: Branch,
        before: Option<BranchDraft>,
        all: &[String],
    ) -> Option<BranchDraft> {
        let has_people = branch.manager.is_some() || !branch.steps.is_empty();
        // Whatever is left out stays as it was.
        let before = before.unwrap_or_else(|| BranchDraft {
            id: BranchId(String::new()),
            title: String::new(),
            goal: String::new(),
            staffing: None,
            manager: None,
            steps: Vec::new(),
            after: Vec::new(),
            from: Base::Project,
            limit: default_limit(),
        });
        let after = match branch.after.as_slice() {
            [] => before.after,
            after => {
                let after = self.references(&format!("{at}.after"), after, all);
                after.into_iter().map(BranchId).collect()
            }
        };
        let from = match &branch.starts_from {
            Some(starts_from) => self.base(&format!("{at}.starts_from"), starts_from),
            None => before.from,
        };
        let names_manager = branch.manager.is_some();
        let manager = branch
            .manager
            .and_then(|manager| self.agent(&format!("{at}.manager"), manager, Role::BranchManager))
            .or(before.manager);
        let staffing = branch.staffing.or(before.staffing);
        let steps = self.steps(&format!("{at}.steps"), branch.steps, before.steps);
        let (manager, steps, limit) = match branch.team {
            Some(_) if has_people => {
                let problem = "stands for a manager and steps, so give either the team or those";
                self.problems.add(&format!("{at}.team"), problem);
                (manager, steps, before.limit)
            }
            Some(name) => {
                let team = self.team(&format!("{at}.team"), &name)?;
                (team.manager.clone(), team.steps.clone(), team.limit)
            }
            None => {
                if !has_people && manager.is_none() && steps.is_empty() {
                    let problem = "nobody works on it. Give it a `manager` or `steps`";
                    self.problems.add(at, problem);
                }
                (manager, steps, before.limit)
            }
        };
        if staffing.is_some() && manager.is_none() && !names_manager {
            let problem = "is told to the manager, and this branch has none. Choose the `agent` of \
                           each step by it, or give the branch a `manager`";
            self.problems.add(&format!("{at}.staffing"), problem);
        }
        Some(BranchDraft {
            id: BranchId(id?),
            title: branch.title,
            goal: branch.goal,
            staffing,
            manager,
            steps,
            after,
            from,
            limit: branch.employees_at_once.unwrap_or(limit),
        })
    }

    fn team(&mut self, at: &str, name: &str) -> Option<&'a SavedTeam> {
        let mut teams = self.project.teams.iter();
        let team = teams.find(|team| is_same_name(&team.name, name));
        if team.is_none() {
            let problem = format!("there is no team \"{name}\"");
            self.problems.add(at, problem);
        }
        team
    }

    fn base(&mut self, at: &str, starts_from: &str) -> Base {
        let starts_from = starts_from.trim();
        let Some(number) = starts_from.strip_prefix('#') else {
            return Base::Commit(starts_from.to_owned());
        };
        match number.parse() {
            Ok(number) => Base::PullRequest(number),
            Err(_) => {
                let problem = "has to be a git branch, or `#` with the number of a pull request";
                self.problems.add(at, problem);
                Base::Project
            }
        }
    }

    fn steps(&mut self, at: &str, steps: Vec<Step>, mut planned: Vec<StepDraft>) -> Vec<StepDraft> {
        let ids = self.ids(at, steps.iter().map(|step| step.id.as_str()));
        let reserved = ids
            .iter()
            .position(|id| id.as_deref() == Some(BRANCH_FOLDER));
        if let Some(index) = reserved {
            let problem = format!(
                "a step can't be called {BRANCH_FOLDER}, because the folder of the branch is"
            );
            self.problems.add(&format!("{at}[{index}].id"), problem);
        }
        let known = planned.iter().map(|step| step.id.0.clone());
        let all = known
            .chain(ids.iter().flatten().cloned())
            .collect::<Vec<_>>();
        for (index, (id, step)) in ids.into_iter().zip(steps).enumerate() {
            let position = planned.iter().position(|it| Some(&it.id.0) == id.as_ref());
            if let Some(draft) = self.step(&format!("{at}[{index}]"), id, step, &all) {
                put(&mut planned, draft, position);
            }
        }
        planned
    }

    fn step(
        &mut self,
        at: &str,
        id: Option<String>,
        step: Step,
        all: &[String],
    ) -> Option<StepDraft> {
        let mut after = self.references(&format!("{at}.after"), &step.after, all);
        let kind = self.kind(at, &step, all);
        // It reads the work before that step counts as done, so waiting for that
        // would never end. Naming it in both places is what most models do.
        if let Some(StepKind::Review { reviews }) = &kind {
            after.retain(|id| *id != reviews.0);
        }
        let role = match step.does {
            Some(Does::Review) => Role::Reviewer,
            Some(Does::Test) => Role::Tester,
            Some(Does::Read) => Role::Reader,
            Some(Does::Write) | None => Role::Writer,
        };
        let who = self.agent(&format!("{at}.agent"), step.agent, role);
        Some(StepDraft {
            id: StepId(id?),
            title: step.title,
            task: step.task,
            advice: step
                .advice
                .and_then(|advice| self.advice(&format!("{at}.advice"), advice)),
            who: who?,
            kind: kind?,
            after: after.into_iter().map(StepId).collect(),
        })
    }

    fn advice(&mut self, at: &str, advice: Advice) -> Option<planned::Advice> {
        let question = match advice {
            Advice::Answer(number) => {
                return Some(planned::Advice::Answer(planned::RequestId(number)));
            }
            Advice::Ask(question) => question,
        };
        let ask = question.ask.trim();
        let agents = &self.project.agents;
        let chat = if let Some(chat) = agents
            .iter()
            .find(|chat| chat.address.eq_ignore_ascii_case(ask))
        {
            chat
        } else {
            let matches = agents
                .iter()
                .filter(|chat| is_same_name(&chat.name, ask))
                .collect::<Vec<_>>();
            match matches.as_slice() {
                [chat] => *chat,
                [] => {
                    self.problems.add(
                        at,
                        format!("No chat called {ask} runs in this project. Check `list_agents`."),
                    );
                    return None;
                }
                _ => {
                    let addresses = some_of(matches.iter().map(|chat| chat.address.as_str()));
                    self.problems.add(
                        at,
                        format!(
                            "Several chats are called {ask}. Give an address from {addresses}."
                        ),
                    );
                    return None;
                }
            }
        };
        if chat.seat.is_some() {
            self.problems.add(
                at,
                format!(
                    "{} has a role in a plan. Choose a chat outside the plan.",
                    chat.name
                ),
            );
            return None;
        }
        if !chat.has_tools {
            self.problems.add(
                at,
                format!("{} does not have Intendo's tools to answer.", chat.name),
            );
            return None;
        }
        Some(planned::Advice::Ask {
            chat: planned::TerminalId {
                address: chat.address.clone(),
                created_ms: chat.created_ms,
            },
            name: chat.name.clone(),
            question: question.question,
        })
    }

    fn kind(&mut self, at: &str, step: &Step, all: &[String]) -> Option<StepKind> {
        let does = step.does?;
        if does != Does::Write && step.check.is_some() {
            let problem = "only a step that writes has a check";
            self.problems.add(&format!("{at}.check"), problem);
        }
        let reviews_at = format!("{at}.reviews");
        match (does, &step.reviews) {
            (Does::Review, Some(id)) => {
                let reviews = StepId(self.reviewed(&reviews_at, id, all)?);
                Some(StepKind::Review { reviews })
            }
            (Does::Review, None) => {
                let problem = "is missing: the id of the step whose work it judges";
                self.problems.add(&reviews_at, problem);
                None
            }
            (Does::Write | Does::Test | Does::Read, Some(_)) => {
                let problem = "only a step that does `review` has this";
                self.problems.add(&reviews_at, problem);
                None
            }
            (Does::Write, None) => {
                // If it is only forgotten, nobody notices before the project is broken.
                if step.check.is_none() && !step.no_check {
                    let problem = "is missing: the shell command that shows that the work is \
                                   right. Set `no_check` if nothing can be run for it";
                    self.problems.add(&format!("{at}.check"), problem);
                    return None;
                }
                Some(StepKind::Write {
                    check: step.check.clone(),
                })
            }
            (Does::Test, None) => Some(StepKind::Test),
            (Does::Read, None) => Some(StepKind::Read),
        }
    }

    fn agent(&mut self, at: &str, agent: Agent, role: Role) -> Option<AgentChoice> {
        if agent.name.is_empty() {
            return None;
        }
        let new = agent_name(&agent.name)
            .and_then(|name| self.new_agents.iter().find(|new| new.name == name))
            .cloned();
        if let Some(new) = new {
            return self.new_agent(at, agent, new, role).map(AgentChoice::New);
        }
        let Some(saved) = self.saved(&agent.name) else {
            let names = self.project.saved.iter().map(|agent| agent.name.as_str());
            let saved = match some_of(names) {
                names if names.is_empty() => "None are saved yet".to_owned(),
                names => format!("These are saved: {names}"),
            };
            let problem = format!(
                "there is no agent \"{}\". {saved}. Describe a new one in `new`",
                agent.name
            );
            self.problems.add(at, problem);
            return None;
        };
        let Some(cli) = &saved.cli else {
            let problem = format!(
                "{} runs a command of the user's own, so it can't be part of a plan",
                saved.name
            );
            self.problems.add(at, problem);
            return None;
        };
        let cli = self.suited(at, cli, role)?;
        self.is_chosen(
            at,
            cli,
            agent.model.as_deref().or(saved.model.as_deref()),
            agent.effort.as_deref().or(saved.effort.as_deref()),
        );
        let model = self.model(at, cli, agent.model);
        let effort = self.effort(
            at,
            cli,
            model.as_deref().or(saved.model.as_deref()),
            agent.effort,
        );
        let model = model.filter(|model| saved.model.as_ref() != Some(model));
        let effort = effort.filter(|effort| saved.effort.as_ref() != Some(effort));
        let why = agent.why_not_its_own.filter(|why| !why.trim().is_empty());
        let is_not_its_own = (model.is_some() && saved.model.is_some())
            || (effort.is_some() && saved.effort.is_some());
        if is_not_its_own && why.is_none() {
            let own = [&saved.model, &saved.effort].into_iter().flatten();
            let own = own.map(String::as_str).collect::<Vec<_>>();
            let problem = format!(
                "is missing. The user has {} on {}, so leave out `model` and `effort`, or say what \
                 about this work needs another one",
                saved.name,
                own.join(", ")
            );
            self.problems.add(&format!("{at}.why_not_its_own"), problem);
        }
        Some(AgentChoice::Saved {
            name: saved.name.clone(),
            model,
            effort,
            why: why.filter(|_| is_not_its_own),
        })
    }

    fn new_agent(&mut self, at: &str, agent: Agent, new: NewAgent, role: Role) -> Option<NewAgent> {
        // That it is missing was said when it was read.
        if new.cli.is_empty() {
            return None;
        }
        let cli = self.suited(at, &new.cli, role)?;
        let model = agent.model.or(new.model);
        let effort = agent.effort.or(new.effort);
        self.is_chosen(at, cli, model.as_deref(), effort.as_deref());
        let model = self.model(at, cli, model);
        let effort = self.effort(at, cli, model.as_deref(), effort);
        Some(NewAgent {
            model,
            effort,
            ..new
        })
    }

    /// What a CLI takes by itself is often its most expensive model, so somebody has to
    /// decide about that.
    fn is_chosen(
        &mut self,
        at: &str,
        cli: &InstalledCli,
        model: Option<&str>,
        effort: Option<&str>,
    ) {
        let models = cli.models.as_deref().unwrap_or_default();
        if models.is_empty() {
            return;
        }
        let Some(model) = model else {
            let problem = format!(
                "is missing, as the agent has none of its own. Choose the one that the work \
                 needs. {} has: {}",
                cli.id,
                some_of(models.iter().map(|model| model.id.as_str()))
            );
            return self.problems.add(&format!("{at}.model"), problem);
        };
        // One that does not exist is said elsewhere, and so is one that has no efforts.
        let known = models.iter().find(|known| known.id == model);
        let efforts = known.map_or(&[][..], |known| known.efforts.as_slice());
        if effort.is_none() && !efforts.is_empty() {
            let problem = format!(
                "is missing, as the agent has none of its own. Choose the one that the work \
                 needs. {model} has: {}",
                efforts.join(", ")
            );
            self.problems.add(&format!("{at}.effort"), problem);
        }
    }

    fn suited(&mut self, at: &str, id: &str, role: Role) -> Option<&'a InstalledCli> {
        let clis = &self.project.clis;
        let cli = clis.iter().find(|cli| cli.id == id);
        if let Some(cli) = cli
            && cli.roles.contains(&role)
        {
            return Some(cli);
        }
        let job = does(role);
        let problem = match cli {
            Some(_) => format!("it runs on {id}, which can't be set up to {job}"),
            None => format!("it runs on {id}, which is not installed here"),
        };
        let suited = clis.iter().filter(|cli| cli.roles.contains(&role));
        let suited = match some_of(suited.map(|cli| cli.id.as_str())) {
            suited if suited.is_empty() => format!("Nothing that is installed can {job}"),
            suited => format!("What can {job}: {suited}"),
        };
        self.problems.add(at, format!("{problem}. {suited}"));
        None
    }

    fn model(&mut self, at: &str, cli: &InstalledCli, model: Option<String>) -> Option<String> {
        let model = model?;
        // Any name can be typed for a CLI that can't say which it has.
        let Some(models) = &cli.models else {
            return Some(model);
        };
        let ids = models.iter().map(|model| model.id.as_str());
        let ids = ids.collect::<Vec<_>>();
        let by_name = || {
            let names = models.iter().map(|model| model.name.as_str());
            let name = choose(&names.collect::<Vec<_>>(), &model)?;
            let mut models = models.iter();
            models
                .find(|model| model.name == name)
                .map(|model| model.id.as_str())
        };
        if let Some(id) = choose(&ids, &model).or_else(by_name) {
            return Some(id.to_owned());
        }
        let ids = some_of(ids.into_iter());
        let problem = format!("{} has no model \"{model}\". It has: {ids}", cli.id);
        self.problems.add(&format!("{at}.model"), problem);
        None
    }

    fn effort(
        &mut self,
        at: &str,
        cli: &InstalledCli,
        model: Option<&str>,
        effort: Option<String>,
    ) -> Option<String> {
        let effort = effort?;
        let Some(models) = &cli.models else {
            return Some(effort);
        };
        // Without a model it is the CLI's own choice, and which that is, is not known.
        let model = model.filter(|model| models.iter().any(|known| known.id == *model));
        let efforts = efforts_of(models, model);
        if let Some(effort) = choose(&efforts, &effort) {
            return Some(effort.to_owned());
        }
        let who = model.unwrap_or(&cli.id);
        let problem = match efforts.as_slice() {
            [] => format!("can't be chosen for {who}"),
            efforts => format!("{who} has no \"{effort}\". It has: {}", efforts.join(", ")),
        };
        self.problems.add(&format!("{at}.effort"), problem);
        None
    }
}
