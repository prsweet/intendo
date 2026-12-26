//! Remembers plans and requests, so that a hub that was replaced or that crashed goes on
//! where the last one was.

use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use agent_hub_client::RequestId;
use anyhow::{Context as _, Result};
use sqlez::connection::Connection;

use crate::core::{Effect, SavedHub, SavedPlan, SavedRequest};

const MIGRATIONS: &[&str] = &[
    "CREATE TABLE requests (id INTEGER PRIMARY KEY, record TEXT NOT NULL) STRICT;",
    "CREATE TABLE plans (id INTEGER PRIMARY KEY, record TEXT NOT NULL) STRICT;",
    // Plans became trees, and the flat ones of before mean nothing any more.
    "DELETE FROM plans;",
    "CREATE TABLE hub (id INTEGER PRIMARY KEY, record TEXT NOT NULL) STRICT;",
];

pub struct Store {
    connection: Connection,
}

impl Store {
    pub fn open(path: &Path) -> Result<Self> {
        let connection = Connection::open_file(&path.to_string_lossy());
        if !connection.persistent() {
            log::error!(
                "{} can't be opened, so plans and requests are lost when the hub ends",
                path.display()
            );
        }
        connection.exec("PRAGMA journal_mode = WAL")?()?;
        connection
            .migrate("agent_hub", MIGRATIONS, &mut |_, _, _| false)
            .context("preparing the hub's database")?;
        Ok(Self { connection })
    }

    pub fn plans(&self) -> Result<Vec<SavedPlan>> {
        let records = self
            .connection
            .select::<String>("SELECT record FROM plans ORDER BY id")?()?;
        Ok(records
            .iter()
            .filter_map(|record| {
                serde_json::from_str(record)
                    .inspect_err(|error| log::error!("skipping an unreadable plan: {error}"))
                    .ok()
            })
            .collect())
    }

    /// What this hub remembers about itself. A new one gets an id that no other has.
    pub fn hub(&self) -> Result<SavedHub> {
        let records = self
            .connection
            .select::<String>("SELECT record FROM hub WHERE id = 1")?()?;
        if let Some(record) = records.first() {
            return serde_json::from_str(record).context("reading what the hub remembers");
        }
        let time = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .context("the clock is before 1970")?;
        let saved = SavedHub::new(format!("{:x}-{:x}", time.as_nanos(), std::process::id()));
        self.save_hub(&saved)?;
        Ok(saved)
    }

    fn save_hub(&self, saved: &SavedHub) -> Result<()> {
        let record = serde_json::to_string(saved)?;
        self.connection
            .exec_bound::<String>("INSERT OR REPLACE INTO hub VALUES (1, ?)")?(record)
        .context("saving what the hub remembers")
    }

    pub fn persist(&self, effects: &[Effect]) -> Result<()> {
        if effects.is_empty() {
            return Ok(());
        }
        self.connection.with_savepoint("advance", || {
            for effect in effects {
                match effect {
                    Effect::SavePlan(saved) => {
                        let id = i64::try_from(saved.plan.id.0)?;
                        let record = serde_json::to_string(saved)?;
                        self.connection.exec_bound::<(i64, String)>(
                            "INSERT OR REPLACE INTO plans VALUES (?, ?)",
                        )?((id, record))
                        .with_context(|| format!("saving plan {id}"))?;
                    }
                    Effect::Save(saved) => self.save(saved)?,
                    Effect::SaveHub(saved) => self.save_hub(saved)?,
                    Effect::Forget(id) => self.forget(*id)?,
                    _ => {}
                }
            }
            Ok(())
        })
    }

    pub fn requests(&self) -> Result<Vec<SavedRequest>> {
        let records = self
            .connection
            .select::<String>("SELECT record FROM requests ORDER BY id")?()?;
        Ok(records
            .iter()
            .filter_map(|record| {
                serde_json::from_str(record)
                    .inspect_err(|error| log::warn!("skipping an unreadable request: {error}"))
                    .ok()
            })
            .collect())
    }

    pub fn save(&self, saved: &SavedRequest) -> Result<()> {
        let id = i64::try_from(saved.request.id.0)?;
        let record = serde_json::to_string(saved)?;
        self.connection
            .exec_bound::<(i64, String)>("INSERT OR REPLACE INTO requests VALUES (?, ?)")?((
            id, record,
        ))
        .with_context(|| format!("saving request {}", saved.request.id))
    }

    pub fn forget(&self, id: RequestId) -> Result<()> {
        self.connection
            .exec_bound::<i64>("DELETE FROM requests WHERE id = ?")?(i64::try_from(id.0)?)
        .with_context(|| format!("forgetting request {id}"))
    }
}

#[cfg(test)]
mod tests {
    use agent_hub_client::{Outcome, Party, Request};

    use super::*;

    #[test]
    fn adding_plans_preserves_existing_requests() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("hub.db");
        let party = |name: &str| Party {
            address: Some("t1".into()),
            name: name.into(),
        };
        let mut saved = SavedRequest {
            request: Request {
                id: RequestId(7),
                project: "app".into(),
                from: party("orc"),
                to: party("worker"),
                task: "Build \"it\"\nwell".into(),
                asked_ms: 1,
                finished_ms: None,
                outcome: Outcome::Waiting,
            },
            turn: 3,
            sent_ms: 2,
            reminded: false,
            answer_later: true,
        };
        let connection = Connection::open_file(&path.to_string_lossy());
        connection
            .migrate("agent_hub", &MIGRATIONS[..1], &mut |_, _, _| false)
            .unwrap();
        let store = Store { connection };
        store.save(&saved).unwrap();
        saved.request.outcome = Outcome::Working;
        store.save(&saved).unwrap();
        drop(store);

        let store = Store::open(&path).unwrap();
        assert_eq!(store.requests().unwrap(), [saved]);
        assert!(store.plans().unwrap().is_empty());
        store.forget(RequestId(7)).unwrap();
        assert_eq!(store.requests().unwrap(), []);
    }
}
