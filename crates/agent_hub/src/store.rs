//! Remembers plans and requests, so that a hub that was replaced or that crashed goes on
//! where the last one was.

use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use agent_hub_client::{MessageId, RequestId};
use anyhow::{Context as _, Result};
use sqlez::connection::Connection;

use crate::core::{Effect, SavedHub, SavedMessage, SavedPlan, SavedRequest};

mod screens;

const MIGRATIONS: &[&str] = &[
    "CREATE TABLE requests (id INTEGER PRIMARY KEY, record TEXT NOT NULL) STRICT;",
    "CREATE TABLE plans (id INTEGER PRIMARY KEY, record TEXT NOT NULL) STRICT;",
    // Plans became trees, and the flat ones of before mean nothing any more.
    "DELETE FROM plans;",
    "CREATE TABLE hub (id INTEGER PRIMARY KEY, record TEXT NOT NULL) STRICT;",
    "CREATE TABLE messages (id INTEGER PRIMARY KEY, record TEXT NOT NULL) STRICT;",
];

pub struct Store {
    connection: Connection,
    pub screens: screens::Screens,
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
        Ok(Self {
            connection,
            screens: screens::Screens::beside(path),
        })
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

    pub fn remove_lost_screens(&mut self, plans: &[SavedPlan]) -> Result<()> {
        // An unreadable row or an unavailable database is not a deleted plan.
        if self.connection.persistent() {
            let count = self
                .connection
                .select::<i64>("SELECT COUNT(*) FROM plans")?()?;
            if count == [i64::try_from(plans.len())?] {
                self.screens.recover(plans);
            }
        }
        Ok(())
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

    pub fn persist(&mut self, effects: &[Effect]) -> Result<()> {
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
                    Effect::SaveMessage(saved) => self.save_message(saved)?,
                    Effect::ForgetMessage(id) => self.forget_message(*id)?,
                    _ => {}
                }
            }
            Ok(())
        })?;
        for effect in effects {
            if let Effect::SavePlan(saved) = effect {
                self.screens.keep(saved);
            }
        }
        Ok(())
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

    pub fn messages(&self) -> Result<Vec<SavedMessage>> {
        let records = self
            .connection
            .select::<String>("SELECT record FROM messages ORDER BY id")?()?;
        Ok(records
            .iter()
            .filter_map(|record| {
                serde_json::from_str(record)
                    .inspect_err(|error| log::error!("skipping an unreadable message: {error}"))
                    .ok()
            })
            .collect())
    }

    fn save_message(&self, saved: &SavedMessage) -> Result<()> {
        let id = i64::try_from(saved.message.id.0)?;
        let record = serde_json::to_string(saved)?;
        self.connection
            .exec_bound::<(i64, String)>("INSERT OR REPLACE INTO messages VALUES (?, ?)")?((
            id, record,
        ))
        .with_context(|| format!("saving message {id}"))
    }

    fn forget_message(&self, id: MessageId) -> Result<()> {
        self.connection
            .exec_bound::<i64>("DELETE FROM messages WHERE id = ?")?(i64::try_from(id.0)?)
        .context("forgetting an old message")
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
    use agent_hub_client::{
        Branch, BranchScreen, Outcome, Party, Plan, PlanId, PlanState, Request, StepId,
        TerminalScreen,
    };
    use serde_json::json;

    use super::*;

    #[test]
    fn a_closed_plan_keeps_its_screen_until_the_plan_is_removed() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("hub.db");
        let mut store = Store::open(&path).unwrap();
        let screen = TerminalScreen {
            command: "unique command".into(),
            columns: 80,
            rows: 20,
            ansi: "the screen".into(),
            changes: Default::default(),
        };
        let id = PlanId(12);
        let file = store.screens.save(id, &screen).unwrap();
        let discarded = store.screens.save(id, &screen).unwrap();
        let draft = serde_json::from_value(json!({
            "id":"a","title":"a","goal":"a","steps":[{
                "id":"code","title":"title","task":"task","does":"test",
                "who":{"kind":"saved","name":"tester"}
            }]
        }))
        .unwrap();
        let mut branch = Branch::new(draft);
        branch.screens.push(BranchScreen {
            who: None,
            file: file.clone(),
            step: StepId("code".into()),
            commit: Some("abc".into()),
            done_ms: 42,
            changes: Default::default(),
            joined: false,
        });
        let mut plan = Plan::new(
            id,
            "p".into(),
            "a".into(),
            Party {
                name: "user".into(),
                address: None,
            },
            0,
            vec![branch],
        );
        plan.state = PlanState::Done;
        let saved: SavedPlan = serde_json::from_value(json!({
            "plan":plan,"root":directory.path(),"branches":{},"letters":[],"leftovers":[]
        }))
        .unwrap();
        let record = serde_json::to_string(&saved).unwrap();
        assert!(!record.contains(&screen.command) && !record.contains(&screen.ansi));
        store.persist(&[Effect::SavePlan(saved.clone())]).unwrap();
        assert!(!discarded.exists());
        let orphan = store.screens.save(id, &screen).unwrap();
        drop(store);

        let mut store = Store::open(&path).unwrap();
        let plans = store.plans().unwrap();
        assert_eq!(plans, [saved]);
        assert!(orphan.exists());
        store.remove_lost_screens(&plans).unwrap();
        assert!(file.exists() && !orphan.exists());
        let mut without_step = plans[0].clone();
        let branch = &mut without_step.plan.branches[0];
        branch.screens = branch.screens_for(&[]);
        branch.steps.clear();
        store.persist(&[Effect::SavePlan(without_step)]).unwrap();
        assert!(!file.exists());

        let file = store.screens.save(id, &screen).unwrap();
        let mut restored = plans[0].clone();
        restored.plan.branches[0].screens[0].file = file.clone();
        store.persist(&[Effect::SavePlan(restored)]).unwrap();
        store.connection.exec("DELETE FROM plans").unwrap()().unwrap();
        drop(store);
        let mut store = Store::open(&path).unwrap();
        let plans = store.plans().unwrap();
        assert!(plans.is_empty() && file.exists());
        store.remove_lost_screens(&plans).unwrap();
        assert!(!file.exists());
    }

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
            chat: None,
        };
        let connection = Connection::open_file(&path.to_string_lossy());
        connection
            .migrate("agent_hub", &MIGRATIONS[..1], &mut |_, _, _| false)
            .unwrap();
        let store = Store {
            connection,
            screens: screens::Screens::beside(&path),
        };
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
