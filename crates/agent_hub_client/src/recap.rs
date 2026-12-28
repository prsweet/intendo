use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::{BranchId, PlanId};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProjectRecap {
    pub directory: PathBuf,
    /// Only events strictly after this Unix time in milliseconds.
    pub since_ms: u64,
}

/// The newest twenty in each list, with the number left out of each.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Recap {
    pub outcomes: Vec<RecapEvent>,
    pub more_outcomes: usize,
    pub memory: Vec<RecapMemory>,
    pub more_memory: usize,
    pub answers: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecapEvent {
    pub plan: PlanId,
    pub title: String,
    pub at_ms: u64,
    pub outcome: RecapOutcome,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RecapOutcome {
    PlanFinished,
    PlanDropped,
    BranchFinished(BranchId),
    BranchMerged(BranchId),
    BranchDropped(BranchId),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum RecapMemory {
    Fact {
        text: String,
    },
    Decision {
        text: String,
        day: String,
        words: String,
    },
}
