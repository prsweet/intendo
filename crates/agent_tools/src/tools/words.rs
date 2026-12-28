//! How what the hub knows is said to an AI.

use agent_hub_client::{
    Agent, AgentStatus, InstalledCli, Model, Need, Outcome, Party, ProjectState, Request, Role,
    SavedAgent, SavedTeam, Seat, Typical, tokens_in_words,
};

use super::schema::PLAN_ROLES;

const MAX_LISTED: usize = 20;
const MAX_LAST_REQUESTS: usize = 3;
const MAX_PURPOSE: usize = 80;

/// The first of many, as some command line agents have hundreds of models.
pub fn some_of<'a>(items: impl Iterator<Item = &'a str>) -> String {
    let items = items.collect::<Vec<_>>();
    let shown = items.iter().take(MAX_LISTED).copied().collect::<Vec<_>>();
    match items.len().saturating_sub(MAX_LISTED) {
        0 => shown.join(", "),
        more => format!("{} and {more} more", shown.join(", ")),
    }
}

/// What a role is for, as the steps of a plan say it.
pub fn does(role: Role) -> &'static str {
    match role {
        Role::ProjectManager => "manage a project",
        Role::BranchManager => "manage a branch",
        Role::Writer => "write",
        Role::Reviewer => "review",
        Role::Tester => "test",
        Role::Runner => "try something out",
        Role::Reader => "read",
        Role::Solo => "work alone",
    }
}

/// Every effort that `model` has, or any of them without one.
pub fn efforts_of<'a>(models: &'a [Model], model: Option<&str>) -> Vec<&'a str> {
    let mut efforts = Vec::new();
    for offered in models {
        if model.is_none_or(|model| model == offered.id) {
            for effort in &offered.efforts {
                if !efforts.contains(&effort.as_str()) {
                    efforts.push(effort.as_str());
                }
            }
        }
    }
    efforts
}

/// Everything that helps to choose. Too much for the description of a tool, and what is
/// left of a limit changes all the time.
fn cli(cli: &InstalledCli, now_ms: u64) -> String {
    let roles = PLAN_ROLES.iter().filter(|role| cli.roles.contains(role));
    let can = match roles.clone().count() {
        0 => " (not for plans)".to_owned(),
        count if count == PLAN_ROLES.len() => String::new(),
        _ => format!(" (can only {})", some_of(roles.map(|role| does(*role)))),
    };
    let mut lines = vec![format!("{}{can}", cli.id)];
    if let Some(account) = &cli.account {
        if let Some(plan) = &account.plan {
            lines.push(format!("subscription: {plan}"));
        }
        let limits = account.limits.iter();
        lines.extend(limits.map(|limit| format!("limit: {}", limit.in_words(now_ms))));
    }
    let models = cli.models.as_deref().unwrap_or(&[]);
    lines.extend(models_in_full(models));
    let hidden = models.iter().skip(MAX_LISTED);
    let hidden = some_of(hidden.map(|model| model.id.as_str()));
    if !hidden.is_empty() {
        lines.push(format!("more models: {hidden}"));
    }
    lines.join("\n  - ")
}

/// Those that are good for the same thing are named together, as some command line
/// agents have a dozen of them that differ in no more than their age.
fn models_in_full(models: &[Model]) -> Vec<String> {
    let mut groups: Vec<(&Model, Vec<&str>)> = Vec::new();
    for model in models.iter().take(MAX_LISTED) {
        let mut same = groups.iter_mut();
        let same = same.find(|(it, _)| it.about == model.about && it.efforts == model.efforts);
        match same {
            Some((_, ids)) => ids.push(&model.id),
            None => groups.push((model, vec![&model.id])),
        }
    }
    let lines = groups.into_iter().map(|(model, ids)| {
        let mut line = format!("model {}", ids.join(" or "));
        if !model.efforts.is_empty() {
            line.push_str(&format!(" (efforts: {})", model.efforts.join(", ")));
        }
        if let Some(about) = &model.about {
            line.push_str(&format!(": {}", about.trim()));
        }
        line
    });
    lines.collect()
}

/// Such as `write on claude, opus: 64k tokens`.
fn typical(typical: &Typical) -> String {
    let model = typical
        .model
        .as_deref()
        .unwrap_or("its own choice of model");
    format!(
        "{} on {}, {model}: {} tokens",
        does(typical.role),
        typical.cli,
        tokens_in_words(typical.tokens)
    )
}

/// Such as `reviewer (claude, opus, high): Reviews code`.
fn saved_agent(agent: &SavedAgent) -> String {
    let runs = [&agent.cli, &agent.model, &agent.effort];
    let runs = runs.into_iter().flatten().map(String::as_str);
    let runs = match agent.cli {
        Some(_) => runs.collect::<Vec<_>>().join(", "),
        None => "not for plans".to_owned(),
    };
    format!(
        "{} ({runs}){}",
        agent.name,
        purpose(agent.purpose.as_deref())
    )
}

/// Such as `pull-request (lead; code, review): For a normal change`.
fn team(team: &SavedTeam) -> String {
    let steps = some_of(team.steps.iter().map(|step| step.id.0.as_str()));
    let people = match (&team.manager, steps.is_empty()) {
        (Some(manager), true) => manager.name().to_owned(),
        (Some(manager), false) => format!("{}; {steps}", manager.name()),
        (None, _) => steps,
    };
    format!("{} ({people}){}", team.name, purpose(Some(&team.purpose)))
}

fn purpose(purpose: Option<&str>) -> String {
    let purpose = purpose.unwrap_or("").trim();
    match purpose.is_empty() {
        true => String::new(),
        false => format!(": {}", util::truncate_and_trailoff(purpose, MAX_PURPOSE)),
    }
}

/// The saved agents by name, for the tool that asks them.
pub fn who_can_be_asked(project: &ProjectState) -> String {
    match some_of(project.saved.iter().map(|agent| agent.name.as_str())) {
        names if names.is_empty() => String::new(),
        names => format!(" Saved agents, started when asked: {names}."),
    }
}

/// Everybody and everything in the project that somebody in this role can use. `caller`:
/// who asks.
pub fn everybody(
    project: &ProjectState,
    caller: Option<&Agent>,
    role: Option<Role>,
    now_ms: u64,
) -> String {
    // It only chooses who does the steps of its branch.
    let leads_branch = role == Some(Role::BranchManager);
    let only_plans = leads_branch || role == Some(Role::ProjectManager);
    let mut lines = Vec::new();
    let mut part = |what: &str, items: Vec<String>| {
        if !items.is_empty() {
            lines.push(format!("{what}\n- {}", items.join("\n- ")));
        }
    };
    let running = project.agents.iter().map(|agent| {
        let is_caller = caller.is_some_and(|caller| caller.address == agent.address);
        running(agent, is_caller)
    });
    let running = running.collect::<Vec<_>>();
    match running.is_empty() {
        _ if leads_branch => {}
        true => part("Running in this project:", vec!["nobody".to_owned()]),
        false => part("Running in this project:", running),
    }
    part(
        "Saved agents:",
        project.saved.iter().map(saved_agent).collect(),
    );
    part("Saved teams:", project.teams.iter().map(team).collect());
    let clis = project.clis.iter();
    let clis = clis.filter(|cli| !only_plans || PLAN_ROLES.iter().any(|it| cli.roles.contains(it)));
    part(
        "Installed command line agents:",
        clis.map(|cli| self::cli(cli, now_ms)).collect(),
    );
    part(
        "What one agent used for its part of a plan so far, half of them less:",
        project.typical.iter().map(self::typical).collect(),
    );
    let rules = project.rules.iter().filter(|rules| rules.are_heavy());
    let rules = rules.map(|rules| {
        format!(
            "{} If the user wants plans to use less, plan to keep there only what every agent \
             needs, and to move the rest to pages that it says when to read.",
            rules.in_words()
        )
    });
    part("Rules of the project:", rules.collect());
    if leads_branch {
        return lines.join("\n");
    }
    let (open, over): (Vec<_>, Vec<_>) = project
        .requests
        .iter()
        .partition(|request| request.outcome.is_open());
    part("Open requests:", open.into_iter().map(request).collect());
    let last = over.into_iter().rev().take(MAX_LAST_REQUESTS);
    part(
        "Last requests that are over, whose answers `check_request` shows:",
        last.map(request).collect(),
    );
    let overlaps = project.overlaps.iter().take(MAX_LISTED).map(|overlap| {
        let agents = some_of(overlap.agents.iter().map(|agent| agent.name.as_str()));
        format!("{} ({agents})", overlap.path.display())
    });
    part(
        "Worked on by more than one agent and not committed or merged yet:",
        overlaps.collect(),
    );
    lines.join("\n")
}

fn request(request: &Request) -> String {
    let Request { id, from, to, .. } = request;
    let state = match &request.outcome {
        Outcome::Waiting => ", has not begun",
        Outcome::Working => ", is at it",
        Outcome::Answered { .. } => "",
        Outcome::NoReply { .. } => ", no real answer",
        Outcome::Failed { .. } => ", failed",
    };
    let (from, to) = (&from.name, &to.name);
    format!("{id}: {from} asked {to}{state}: {}", request.in_short())
}

pub fn running(agent: &Agent, is_caller: bool) -> String {
    let mut facts = vec![
        agent.address.clone(),
        agent.cli.as_deref().unwrap_or("other program").to_owned(),
        status(&agent.status),
    ];
    match &agent.seat {
        None => {}
        Some(Seat::ProjectManager) => facts.push("the project manager".to_owned()),
        Some(Seat::BranchManager { plan, branch }) => {
            facts.push(format!("manages {branch} of plan {plan}"));
        }
        Some(Seat::Employee { plan, branch, step }) => {
            facts.push(format!("does {step} in {branch} of plan {plan}"));
        }
    }
    if agent.is_elsewhere {
        facts.push(format!("runs in {}", agent.directory.display()));
    }
    if is_caller {
        facts.push("you".to_owned());
    } else if agent.has_tools && agent.seat.is_none() {
        facts.push("can give advice".to_owned());
    }
    let purpose = purpose(agent.purpose.as_deref());
    format!("{} ({}){purpose}", agent.name, facts.join(", "))
}

pub fn status(status: &AgentStatus) -> String {
    match status {
        AgentStatus::Working => "working".to_owned(),
        AgentStatus::NeedsUser(need) => format!("needs the user, {}", needs(need)),
        AgentStatus::Idle => "idle".to_owned(),
        AgentStatus::AtLimit => {
            "stopped, as the user's subscription is used up, and goes on by itself when it is new"
                .to_owned()
        }
        AgentStatus::Error => "stopped by an error".to_owned(),
        AgentStatus::Unknown => "running".to_owned(),
    }
}

fn needs(need: &Need) -> String {
    match need {
        Need::Screen => "who has to answer in its terminal".to_owned(),
        Need::ModelLimit => {
            "because the model's usage limit was reached. Switch models or try again later"
                .to_owned()
        }
        Need::Permission(permission) => format!("who has to allow {} or not", permission.tool),
        Need::Answer { question } => format!("whom it asked: {question}"),
        Need::Unfinished => "since it stopped without handing in its work".to_owned(),
        Need::Start => {
            "since it has not started: it may ask something first in its terminal, such as \
             whether to trust the folder"
                .to_owned()
        }
    }
}

pub fn name_of(party: Option<&Party>) -> &str {
    party.map_or("the user", |party| party.name.as_str())
}
