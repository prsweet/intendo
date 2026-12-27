//! Which command line agents are installed, what each can be started for, its models
//! and how much of the user's limits is left. Asking a CLI takes a while, so the models
//! are remembered. What was left some time ago says nothing, so that is not.

use std::collections::BTreeMap;
use std::path::Path;

use agent_hub_client::{Account, InstalledCli, Model, Role};
use agent_launch::{AgentCli, Offer};
use anyhow::{Context as _, Result};

const MODELS_FILE: &str = "models.json";

pub struct Clis {
    installed: Vec<AgentCli>,
    models: BTreeMap<String, Vec<Model>>,
    accounts: BTreeMap<String, Account>,
}

impl Clis {
    pub fn find(directory: &Path) -> Self {
        let search_path = std::env::var_os("PATH").unwrap_or_default();
        let models = std::fs::read_to_string(directory.join(MODELS_FILE))
            .ok()
            .and_then(|text| {
                serde_json::from_str(&text)
                    .inspect_err(|error| log::warn!("reading the remembered models: {error}"))
                    .ok()
            });
        Self {
            installed: agent_launch::installed(&search_path),
            models: models.unwrap_or_default(),
            accounts: BTreeMap::new(),
        }
    }

    pub fn installed(&self) -> &[AgentCli] {
        &self.installed
    }

    pub fn list(&self) -> Vec<InstalledCli> {
        self.installed
            .iter()
            .map(|cli| InstalledCli {
                id: cli.id.to_owned(),
                name: cli.name.to_owned(),
                roles: Role::ALL
                    .iter()
                    .copied()
                    .filter(|role| agent_launch::is_suited(cli, *role))
                    .collect(),
                models: self.models.get(cli.id).cloned(),
                account: self.accounts.get(cli.id).cloned(),
            })
            .collect()
    }

    pub fn learned(&mut self, directory: &Path, id: &str, offer: Offer) -> Result<()> {
        match offer.account {
            Some(account) => self.accounts.insert(id.to_owned(), account),
            None => self.accounts.remove(id),
        };
        // It may have failed to say only this.
        if offer.models.is_empty() || self.models.get(id) == Some(&offer.models) {
            return Ok(());
        }
        self.models.insert(id.to_owned(), offer.models);
        let text = serde_json::to_string(&self.models)?;
        std::fs::write(directory.join(MODELS_FILE), text).context("remembering the models")
    }
}
