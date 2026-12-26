use agent_hub_client::{
    AgentChoice, InstalledCli, Model, NewAgent, ProjectState, Role, SavedAgent, now_ms,
};
use gpui::SharedString;

use crate::Question;

/// Who and what there is to choose from.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct AgentOptions {
    pub saved: Vec<SavedAgent>,
    pub clis: Vec<InstalledCli>,
}

/// One line of the menu.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Entry {
    pub(crate) label: SharedString,
    pub(crate) detail: Option<SharedString>,
    pub(crate) is_chosen: bool,
    /// Why it can't be chosen.
    pub(crate) blocked: Option<SharedString>,
    pub(crate) does: Does,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Does {
    Choose(AgentChoice),
    /// Lets the user type the name of a model.
    AskForModel,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Aspect {
    Agent,
    Model,
    Effort,
}

impl Aspect {
    pub(crate) const ALL: [Self; 3] = [Self::Agent, Self::Model, Self::Effort];
}

/// What an agent is started with, wherever that is written down.
#[derive(Clone, Copy, Default)]
struct RunsOn<'a> {
    cli: Option<&'a str>,
    model: Option<&'a str>,
    effort: Option<&'a str>,
}

impl AgentOptions {
    pub fn of(project: &ProjectState) -> Self {
        Self {
            saved: project.saved.clone(),
            clis: project.clis.clone(),
        }
    }

    fn saved(&self, name: &str) -> Option<&SavedAgent> {
        self.saved.iter().find(|agent| agent.name == name)
    }

    fn resolve<'a>(&'a self, choice: &'a AgentChoice) -> RunsOn<'a> {
        match choice {
            AgentChoice::New(agent) => RunsOn {
                cli: Some(&agent.cli),
                model: agent.model.as_deref(),
                effort: agent.effort.as_deref(),
            },
            AgentChoice::Saved {
                name,
                model,
                effort,
                ..
            } => {
                let saved = self.saved(name);
                let own_model = saved.and_then(|agent| agent.model.as_deref());
                let own_effort = saved.and_then(|agent| agent.effort.as_deref());
                RunsOn {
                    cli: saved.and_then(|agent| agent.cli.as_deref()),
                    model: model.as_deref().or(own_model),
                    effort: effort.as_deref().or(own_effort),
                }
            }
        }
    }

    fn cli_name<'a>(&'a self, id: &'a str) -> &'a str {
        let cli = self.clis.iter().find(|cli| cli.id == id);
        cli.map_or(id, |cli| &cli.name)
    }

    /// The program that `choice` runs in, if it is installed.
    pub fn cli_of(&self, choice: &AgentChoice) -> Option<&InstalledCli> {
        let cli = self.resolve(choice).cli?;
        self.clis.iter().find(|known| known.id == cli)
    }

    /// The CLI of `choice` and when it can be used again, if nothing is left of it.
    pub fn used_up_until(&self, choice: &AgentChoice, now_ms: u64) -> Option<(&str, u64)> {
        let cli = self.cli_of(choice)?;
        let model = self.resolve(choice).model;
        let until_ms = cli.account.as_ref()?.used_up_until(model, now_ms)?;
        Some((&cli.name, until_ms))
    }

    fn models(&self, choice: &AgentChoice) -> &[Model] {
        self.cli_of(choice)
            .and_then(|cli| cli.models.as_deref())
            .unwrap_or_default()
    }

    /// A name that a CLI gives none for is shown as it is given to the CLI.
    fn model_name<'a>(&'a self, choice: &'a AgentChoice) -> Option<&'a str> {
        let id = self.resolve(choice).model?;
        let known = self.models(choice).iter().find(|model| model.id == id);
        Some(known.map_or(id, |model| &model.name))
    }

    /// A model that is not listed may take whatever the others do.
    fn efforts(&self, choice: &AgentChoice) -> &[String] {
        let model = self.resolve(choice).model;
        let models = self.models(choice);
        models
            .iter()
            .find(|known| Some(known.id.as_str()) == model)
            .or_else(|| models.iter().max_by_key(|model| model.efforts.len()))
            .map_or(&[], |model| &model.efforts)
    }

    /// Such as "Claude Code Opus · high".
    pub fn runs_on(&self, choice: &AgentChoice) -> SharedString {
        let RunsOn { cli, effort, .. } = self.resolve(choice);
        let program = cli.map(|id| self.cli_name(id));
        let program = program.into_iter().chain(self.model_name(choice));
        in_parts(&program.collect::<Vec<_>>().join(" "), effort)
    }

    /// For where there is little room, such as "Opus · high". Whoever knows the model
    /// knows whose it is.
    pub fn runs_on_in_short(&self, choice: &AgentChoice) -> SharedString {
        let RunsOn { cli, effort, .. } = self.resolve(choice);
        let program = cli.map(|id| self.cli_name(id));
        let program = self.model_name(choice).or(program);
        in_parts(program.unwrap_or_default(), effort)
    }

    /// Whether this use of a saved agent differs from how it is saved.
    pub(crate) fn is_changed(&self, choice: &AgentChoice) -> bool {
        matches!(
            choice,
            AgentChoice::Saved { model, effort, .. } if model.is_some() || effort.is_some()
        )
    }

    fn blocked(&self, cli: Option<&str>, role: Role) -> Option<SharedString> {
        let Some(id) = cli else {
            return Some("Runs a command of its own, so it can't be set up for this".into());
        };
        let name = self.cli_name(id);
        match self.clis.iter().find(|cli| cli.id == id) {
            None => Some(format!("{name} is not installed").into()),
            Some(cli) if cli.roles.contains(&role) => None,
            Some(_) if role.may_change_files() => {
                Some(format!("{name} can't be set up for this").into())
            }
            Some(_) => Some(format!("{name} can't be kept from changing files").into()),
        }
    }

    fn with_model(&self, choice: &AgentChoice, model: Option<&str>) -> AgentChoice {
        let mut choice = choice.clone();
        match &mut choice {
            AgentChoice::New(agent) => agent.model = model.map(str::to_owned),
            AgentChoice::Saved {
                name,
                model: changed,
                why,
                ..
            } => {
                // The manager said it of another one.
                *why = None;
                let own = self.saved(name).and_then(|agent| agent.model.as_deref());
                *changed = model.filter(|model| Some(*model) != own).map(str::to_owned);
            }
        }
        // The new model may not know the effort of the old one.
        let efforts = self.efforts(&choice);
        let effort = self.resolve(&choice).effort;
        match effort {
            Some(effort) if !efforts.is_empty() && !efforts.iter().any(|it| it == effort) => {
                self.with_effort(&choice, efforts.last().map(String::as_str))
            }
            _ => choice,
        }
    }

    fn with_effort(&self, choice: &AgentChoice, effort: Option<&str>) -> AgentChoice {
        let mut choice = choice.clone();
        match &mut choice {
            AgentChoice::New(agent) => agent.effort = effort.map(str::to_owned),
            AgentChoice::Saved {
                name,
                effort: changed,
                why,
                ..
            } => {
                *why = None;
                let own = self.saved(name).and_then(|agent| agent.effort.as_deref());
                *changed = effort
                    .filter(|effort| Some(*effort) != own)
                    .map(str::to_owned);
            }
        }
        choice
    }

    /// A name that says what it is, and that nobody has yet.
    fn free_name(&self, cli: &str, role: Role) -> String {
        let name = format!("{cli}-{}", role.id());
        if self.saved(&name).is_none() {
            return name;
        }
        (2..)
            .map(|number| format!("{name}-{number}"))
            .find(|name| self.saved(name).is_none())
            .unwrap_or(name)
    }
}

fn in_parts(program: &str, effort: Option<&str>) -> SharedString {
    let parts = [Some(program), effort].into_iter().flatten();
    let parts = parts.filter(|part| !part.is_empty()).collect::<Vec<_>>();
    parts.join(" · ").into()
}

/// The limit of a CLI that is used up the most.
fn tightest_limit(cli: &InstalledCli) -> Option<String> {
    let limits = &cli.account.as_ref()?.limits;
    let tightest = limits.iter().max_by_key(|limit| limit.used_percent)?;
    Some(tightest.in_words(now_ms()))
}

impl Question {
    /// What there is to choose from, without what does not match `query`.
    pub(crate) fn entries(&self, aspect: Aspect, query: &str) -> Vec<Entry> {
        let mut entries = match aspect {
            Aspect::Agent => self.agents(),
            Aspect::Model => self.models(),
            Aspect::Effort => self.efforts(),
        };
        let query = query.trim();
        if !query.is_empty() {
            let wanted = query.to_lowercase();
            entries.retain(|entry| {
                let detail = entry.detail.as_deref().unwrap_or_default();
                entry.label.to_lowercase().contains(&wanted)
                    || detail.to_lowercase().contains(&wanted)
            });
        }
        if aspect == Aspect::Model && !self.chosen_is_unknown() {
            entries.push(self.other_model(query));
        }
        entries
    }

    fn chosen_is_unknown(&self) -> bool {
        self.options.resolve(&self.chosen).cli.is_none()
    }

    fn agents(&self) -> Vec<Entry> {
        let saved = self
            .options
            .saved
            .iter()
            .filter(|_| self.offers_saved)
            .map(|agent| {
                let is_chosen = matches!(
                    &self.chosen,
                    AgentChoice::Saved { name, .. } if *name == agent.name
                );
                let choice = AgentChoice::saved(agent.name.clone());
                let purpose = agent.purpose.clone().map(SharedString::from);
                Entry {
                    label: agent.name.clone().into(),
                    detail: Some(purpose.unwrap_or_else(|| self.options.runs_on(&choice))),
                    is_chosen,
                    blocked: self.options.blocked(agent.cli.as_deref(), self.role),
                    does: Does::Choose(choice),
                }
            });
        let unsaved = self.unsaved.iter().map(|agent| Entry {
            label: agent.name.clone().into(),
            detail: Some("New, not saved yet".into()),
            is_chosen: matches!(
                &self.chosen,
                AgentChoice::New(chosen) if chosen.name == agent.name
            ),
            blocked: self.options.blocked(Some(&agent.cli), self.role),
            does: Does::Choose(AgentChoice::New(agent.clone())),
        });
        let is_listed = |agent: &NewAgent| {
            let mut unsaved = self.unsaved.iter();
            unsaved.any(|known| known.name == agent.name)
        };
        let clis = self.options.clis.iter().map(|cli| {
            let agent = self.new_agent(cli);
            Entry {
                label: cli.name.clone().into(),
                detail: self.detail_of(cli),
                is_chosen: matches!(
                    &self.chosen,
                    AgentChoice::New(chosen) if chosen.cli == cli.id && !is_listed(chosen)
                ),
                blocked: self.options.blocked(Some(&cli.id), self.role),
                does: Does::Choose(AgentChoice::New(agent)),
            }
        });
        let (suited, blocked) = saved
            .chain(unsaved)
            .chain(clis)
            .partition::<Vec<_>, _>(|entry| entry.blocked.is_none());
        suited.into_iter().chain(blocked).collect()
    }

    fn detail_of(&self, cli: &InstalledCli) -> Option<SharedString> {
        let kind = self.offers_saved.then(|| "New agent".to_owned());
        let parts = kind.into_iter().chain(tightest_limit(cli));
        let parts = parts.collect::<Vec<_>>();
        (!parts.is_empty()).then(|| parts.join(" · ").into())
    }

    fn new_agent(&self, cli: &InstalledCli) -> NewAgent {
        match &self.chosen {
            // It is still the same agent, on something else.
            AgentChoice::New(agent) if !self.offers_saved && agent.cli == cli.id => agent.clone(),
            AgentChoice::New(agent) if !self.offers_saved => NewAgent {
                cli: cli.id.clone(),
                model: None,
                effort: None,
                ..agent.clone()
            },
            _ => NewAgent {
                name: self.options.free_name(&cli.id, self.role),
                cli: cli.id.clone(),
                model: None,
                effort: None,
                instructions: String::new(),
                why: String::new(),
            },
        }
    }

    fn models(&self) -> Vec<Entry> {
        let options = &self.options;
        let chosen = options.resolve(&self.chosen).model;
        let known = options.models(&self.chosen);
        let entry = |id: Option<&str>, name: &str, about: Option<&String>| Entry {
            label: name.to_owned().into(),
            detail: about.cloned().map(SharedString::from),
            is_chosen: chosen == id,
            blocked: None,
            does: Does::Choose(options.with_model(&self.chosen, id)),
        };
        let typed = chosen.filter(|id| !known.iter().any(|model| model.id == *id));
        self.can_leave_open(|agent| agent.model.is_some())
            .then(|| entry(None, "Default", None))
            .into_iter()
            .chain(typed.map(|id| entry(Some(id), id, None)))
            .chain(known.iter().map(|model| {
                let about = model.about.as_ref();
                entry(Some(&model.id), &model.name, about)
            }))
            .collect()
    }

    fn efforts(&self) -> Vec<Entry> {
        let options = &self.options;
        let chosen = options.resolve(&self.chosen).effort;
        let known = options.efforts(&self.chosen);
        if known.is_empty() {
            return Vec::new();
        }
        let entry = |effort: Option<&str>, label: &str| Entry {
            label: label.to_owned().into(),
            detail: None,
            is_chosen: chosen == effort,
            blocked: None,
            does: Does::Choose(options.with_effort(&self.chosen, effort)),
        };
        self.can_leave_open(|agent| agent.effort.is_some())
            .then(|| entry(None, "Default"))
            .into_iter()
            .chain(known.iter().map(|effort| entry(Some(effort), effort)))
            .collect()
    }

    /// Whether the CLI can be left to choose. Not if the saved agent says
    /// something else, as leaving it open then means what is saved.
    fn can_leave_open(&self, is_saved_with_it: impl Fn(&SavedAgent) -> bool) -> bool {
        let saved = match &self.chosen {
            AgentChoice::Saved { name, .. } => self.options.saved(name),
            AgentChoice::New(_) => None,
        };
        !saved.is_some_and(is_saved_with_it)
    }

    fn other_model(&self, query: &str) -> Entry {
        let (label, does) = if query.is_empty() {
            ("Other…".into(), Does::AskForModel)
        } else {
            let choice = self.options.with_model(&self.chosen, Some(query));
            (format!("Use “{query}”"), Does::Choose(choice))
        };
        Entry {
            label: label.into(),
            detail: None,
            is_chosen: false,
            blocked: None,
            does,
        }
    }
}
