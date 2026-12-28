//! What the file of a team says. A step has the fields that it has in a plan.

use agent_hub_client::{AgentChoice, SavedTeam, StepDraft, StepId, StepKind, default_limit};
use anyhow::{Result, bail};
use serde::{Deserialize, Serialize};

use crate::document::{self, Fields};

#[derive(PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct TeamFields {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    name: Option<String>,
    #[serde(default)]
    description: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    manager: Option<Who>,
    #[serde(default = "default_limit")]
    limit: u32,
    #[serde(default)]
    steps: Vec<StepFields>,
}

#[derive(PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Who {
    name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    effort: Option<String>,
}

#[derive(PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct StepFields {
    id: StepId,
    title: String,
    task: String,
    who: Who,
    does: Does,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    check: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    reviews: Option<StepId>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    after: Vec<StepId>,
}

#[derive(Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Does {
    Write,
    Review,
    Test,
    Read,
}

impl Fields for TeamFields {
    fn name(&mut self) -> &mut Option<String> {
        &mut self.name
    }
}

pub fn read(name: &str, for_all_projects: bool, contents: &str) -> Result<SavedTeam> {
    let (fields, _) = document::read::<TeamFields>(name, contents)?;
    if fields.limit == 0 {
        bail!("`limit` is how many may work at the same time: it has to be 1 at least");
    }
    Ok(SavedTeam {
        name: name.to_owned(),
        purpose: fields.description,
        manager: fields.manager.map(AgentChoice::from),
        steps: fields
            .steps
            .into_iter()
            .map(StepDraft::try_from)
            .collect::<Result<_>>()?,
        limit: fields.limit,
        for_all_projects,
    })
}

/// The file for `team` under `name`, as a change of the one that is there.
pub fn write(name: &str, team: &SavedTeam, before: Option<&str>) -> Result<String> {
    let fields = TeamFields {
        name: None,
        description: team.purpose.clone(),
        manager: team.manager.as_ref().map(Who::from),
        limit: team.limit,
        steps: team.steps.iter().map(StepFields::from).collect(),
    };
    let contents = match before {
        Some(before) => document::change(name, before, fields, None)?,
        None => document::new(name, fields, "")?,
    };
    read(name, team.for_all_projects, &contents)?;
    Ok(contents)
}

impl From<Who> for AgentChoice {
    fn from(who: Who) -> Self {
        Self::Saved {
            name: who.name,
            model: who.model,
            effort: who.effort,
            why: None,
        }
    }
}

impl From<&AgentChoice> for Who {
    fn from(choice: &AgentChoice) -> Self {
        let (model, effort) = match choice {
            AgentChoice::Saved { model, effort, .. } => (model.clone(), effort.clone()),
            // Its own file says them.
            AgentChoice::New(_) => (None, None),
        };
        Self {
            name: choice.name().to_owned(),
            model,
            effort,
        }
    }
}

impl TryFrom<StepFields> for StepDraft {
    type Error = anyhow::Error;

    fn try_from(step: StepFields) -> Result<Self> {
        let id = &step.id;
        let kind = match (step.does, step.check, step.reviews) {
            (Does::Write, check, None) => StepKind::Write { check },
            (Does::Review, None, Some(reviews)) => StepKind::Review { reviews },
            (Does::Test, None, None) => StepKind::Test,
            (Does::Read, None, None) => StepKind::Read,
            (Does::Review, _, None) => {
                bail!("the step `{id}` is a review: name the step that it `reviews`")
            }
            (_, _, Some(_)) => {
                bail!("the step `{id}` has `reviews`, which only goes with `does: review`")
            }
            (_, Some(_), _) => {
                bail!("the step `{id}` has a `check`, which only goes with `does: write`")
            }
        };
        Ok(Self {
            id: step.id,
            title: step.title,
            task: step.task,
            advice: None,
            who: step.who.into(),
            kind,
            after: step.after,
        })
    }
}

impl From<&StepDraft> for StepFields {
    fn from(step: &StepDraft) -> Self {
        let (does, check, reviews) = match &step.kind {
            StepKind::Write { check } => (Does::Write, check.clone(), None),
            StepKind::Review { reviews } => (Does::Review, None, Some(reviews.clone())),
            StepKind::Test => (Does::Test, None, None),
            StepKind::Read => (Does::Read, None, None),
        };
        Self {
            id: step.id.clone(),
            title: step.title.clone(),
            task: step.task.clone(),
            who: Who::from(&step.who),
            does,
            check,
            reviews,
            after: step.after.clone(),
        }
    }
}
