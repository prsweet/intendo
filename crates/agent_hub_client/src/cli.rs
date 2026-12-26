//! What the command line agents on this computer offer, and what is left of it.

use serde::{Deserialize, Serialize};

use crate::Role;

/// A command line agent that is installed here, and what can be chosen for it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct InstalledCli {
    /// Such as `claude`.
    pub id: String,
    pub name: String,
    /// What it can be started for, because it can be kept from doing more.
    pub roles: Vec<Role>,
    /// `None` while it is being asked, and if it can't say. Any name can be typed
    /// then.
    pub models: Option<Vec<Model>>,
    /// `None` while it is being asked, and if it can't say.
    #[serde(default)]
    pub account: Option<Account>,
}

/// What the user's subscription to a CLI allows.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct Account {
    /// What the subscription is called, such as `Claude Pro`.
    pub plan: Option<String>,
    pub limits: Vec<Limit>,
}

/// Milliseconds since 1970, as all times here.
pub fn now_ms() -> u64 {
    let since = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
    since.map_or(0, |since| since.as_millis() as u64)
}

/// How much of a limit is used.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Limit {
    /// What it is for, such as `5 hours`.
    pub name: String,
    pub used_percent: u8,
    pub resets_ms: Option<u64>,
    /// Words in the ids of the models that it counts for, such as `opus`. Empty if it
    /// counts for all.
    #[serde(default)]
    pub only_models: Vec<String>,
}

impl Limit {
    /// Such as `5 hours, 23% used, new in 2 h`.
    pub fn in_words(&self, now_ms: u64) -> String {
        let used = format!("{}, {}% used", self.name, self.used_percent);
        match self.resets_ms.filter(|resets_ms| *resets_ms > now_ms) {
            Some(resets_ms) => format!("{used}, new in {}", time_in_words(resets_ms - now_ms)),
            None => used,
        }
    }
}

/// Such as `5 h`.
pub fn time_in_words(ms: u64) -> String {
    match ms.div_ceil(60_000) {
        minutes @ 0..60 => format!("{minutes} min"),
        minutes @ 60..2_880 => format!("{} h", minutes / 60),
        minutes => format!("{} days", minutes / 1_440),
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Model {
    /// What the CLI is given, such as `opus`.
    pub id: String,
    /// What the user reads, such as `Opus`.
    pub name: String,
    /// How hard it can be told to think, the least first. Empty if that can't be
    /// chosen.
    pub efforts: Vec<String>,
    /// What the CLI says that it is good for.
    #[serde(default)]
    pub about: Option<String>,
}

impl Model {
    pub fn new(id: impl Into<String>, name: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            name: name.into(),
            efforts: Vec::new(),
            about: None,
        }
    }
}
