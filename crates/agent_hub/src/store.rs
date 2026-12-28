//! Remembers plans and requests, so that a hub that was replaced or that crashed goes on
//! where the last one was.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use agent_hub_client::{History, MessageId, PointId, Request, RequestId};
use anyhow::{Context as _, Result};
use sqlez::connection::Connection;

use crate::core::{
    Effect, Saved, SavedHub, SavedMessage, SavedPlan, SavedPoint, SavedRequest, history,
};

mod screens;

const MIGRATIONS: &[&str] = &[
    "CREATE TABLE requests (id INTEGER PRIMARY KEY, record TEXT NOT NULL) STRICT;",
    "CREATE TABLE plans (id INTEGER PRIMARY KEY, record TEXT NOT NULL) STRICT;",
    // Plans became trees, and the flat ones of before mean nothing any more.
    "DELETE FROM plans;",
    "CREATE TABLE hub (id INTEGER PRIMARY KEY, record TEXT NOT NULL) STRICT;",
    "CREATE TABLE messages (id INTEGER PRIMARY KEY, record TEXT NOT NULL) STRICT;",
    // Both indexes are derived from the one saved request, including for older hubs.
    "ALTER TABLE requests ADD COLUMN pending INTEGER AS (
        CASE WHEN json_valid(record) THEN
            json_extract(record, '$.request.outcome.state') IN ('waiting', 'working')
            OR coalesce(json_extract(record, '$.answer_later'), 0)
        END
     );
     ALTER TABLE requests ADD COLUMN finished_ms INTEGER AS (
        coalesce(CASE WHEN json_valid(record) THEN
            CASE WHEN json_type(record, '$.request.finished_ms') = 'integer'
            THEN json_extract(record, '$.request.finished_ms') END
        END, -1)
     );
     CREATE INDEX requests_pending ON requests(pending, finished_ms, id);
     ALTER TABLE requests ADD COLUMN answer_in TEXT AS (
        CASE WHEN json_valid(record) THEN
            CASE WHEN json_extract(record, '$.request.outcome.state') = 'answered'
            THEN json_extract(record, '$.request.project') END
        END
     );
     CREATE INDEX project_answers ON requests(answer_in, finished_ms, id) WHERE answer_in IS NOT NULL;",
    "CREATE TABLE points (id INTEGER PRIMARY KEY, record TEXT NOT NULL) STRICT;",
];

pub struct Store {
    path: PathBuf,
    connection: Connection,
    pub screens: screens::Screens,
}

fn open_database(path: &Path) -> Result<Connection> {
    let connection = Connection::open_file(&path.to_string_lossy());
    if !connection.persistent() {
        return Err(agent_hub_client::CannotSave(path.to_owned()).into());
    }
    Ok(connection)
}

impl Store {
    pub fn open(path: &Path) -> Result<Self> {
        let connection = open_database(path)?;
        connection.exec("PRAGMA journal_mode = WAL")?()?;
        connection
            .migrate("agent_hub", MIGRATIONS, &mut |_, _, _| false)
            .context("preparing the hub's database")?;
        // Version 6 trims the archive but refuses to open a database with a trigger in its migrations.
        connection.exec(
            "CREATE TRIGGER IF NOT EXISTS keep_requests BEFORE DELETE ON requests
             BEGIN SELECT RAISE(IGNORE); END;",
        )?()
        .context("protecting past answers")?;
        Ok(Self {
            path: path.to_owned(),
            connection,
            screens: screens::Screens::beside(path),
        })
    }

    pub fn load(&self) -> Result<Saved> {
        // The newest row may be unreadable or outside the requests we keep in memory.
        let (last_plan, last_request, last_message, last_point) =
            self.connection.select_row::<(u64, u64, u64, u64)>(
                "SELECT coalesce((SELECT max(id) FROM plans), 0),
                    coalesce((SELECT max(id) FROM requests), 0),
                    coalesce((SELECT max(id) FROM messages), 0),
                    coalesce((SELECT max(id) FROM points), 0)",
            )?()?
            .context("reading the last numbers")?;
        let plans = "SELECT id, record FROM plans ORDER BY id";
        let plans = self.connection.select::<(u64, String)>(plans)?()?;
        let messages = "SELECT id, record FROM messages ORDER BY id";
        let messages = self.connection.select::<(u64, String)>(messages)?()?;
        let points = "SELECT id, record FROM points ORDER BY id";
        let points = self.connection.select::<(u64, String)>(points)?()?;
        let mut requests = self.connection.select_bound::<usize, (u64, String)>(
            "SELECT id, record FROM requests WHERE pending = 1 OR pending IS NULL
             UNION ALL
             SELECT id, record FROM (SELECT id, record FROM requests WHERE pending = 0
                                     ORDER BY finished_ms DESC, id DESC LIMIT ?)",
        )?(SavedRequest::RECENT)?;
        let mut skipped = Vec::new();
        let plans = decoded(plans, "plan", &mut skipped, |saved: &SavedPlan| {
            saved.plan.id.0
        });
        let mut loaded = requests.iter().map(|(id, _)| *id).collect::<BTreeSet<_>>();
        for saved in &plans {
            for id in saved.advice() {
                if !loaded.contains(&id.0)
                    && let Ok(number) = i64::try_from(id.0)
                    && let Some(record) =
                        answer_record(&self.connection, &saved.plan.project, number)?
                {
                    loaded.insert(id.0);
                    requests.push((id.0, record));
                }
            }
        }
        let saved = Saved {
            plans,
            requests: decoded(requests, "request", &mut skipped, |saved: &SavedRequest| {
                saved.request.id.0
            }),
            chat: decoded(messages, "message", &mut skipped, |saved: &SavedMessage| {
                saved.message.id.0
            }),
            points: decoded(points, "point", &mut skipped, |saved: &SavedPoint| {
                saved.point.id.0
            }),
            hub: self.hub()?,
            // An answer from an old window can arrive at a new process, even in the same millisecond.
            ticket_base: uuid::Uuid::new_v4().as_u64_pair().1,
            last_plan,
            last_request,
            last_message,
            last_point,
        };
        if !skipped.is_empty() {
            log::error!("skipping unreadable records: {}", skipped.join(", "));
        }
        Ok(saved)
    }

    pub(crate) fn archived_answer(
        &self,
        project: &str,
        id: RequestId,
    ) -> Result<Option<SavedRequest>> {
        let Ok(id) = i64::try_from(id.0) else {
            return Ok(None);
        };
        answer_record(&self.connection, project, id)?
            .map(|record| answer(id, &record))
            .transpose()
    }

    pub fn remove_lost_screens(&mut self, plans: &[SavedPlan]) -> Result<()> {
        // An unreadable row is not a deleted plan.
        let count = self
            .connection
            .select::<i64>("SELECT COUNT(*) FROM plans")?()?;
        if count == [i64::try_from(plans.len())?] {
            self.screens.recover(plans);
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
                    Effect::SaveMessage(saved) => self.save_message(saved)?,
                    Effect::ForgetMessage(id) => self.forget_message(*id)?,
                    Effect::SavePoint(saved) => self.save_point(saved)?,
                    Effect::ForgetPoint(id) => self.forget_point(*id)?,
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

    fn save_point(&self, saved: &SavedPoint) -> Result<()> {
        let id = i64::try_from(saved.point.id.0)?;
        let record = serde_json::to_string(saved)?;
        let sql = "INSERT OR REPLACE INTO points VALUES (?, ?)";
        self.connection.exec_bound::<(i64, String)>(sql)?((id, record))
            .with_context(|| format!("saving point {id}"))
    }

    fn forget_point(&self, id: PointId) -> Result<()> {
        let sql = "DELETE FROM points WHERE id = ?";
        self.connection.exec_bound::<i64>(sql)?(i64::try_from(id.0)?)
            .context("forgetting an old point")
    }

    pub fn save(&self, saved: &SavedRequest) -> Result<()> {
        let id = i64::try_from(saved.request.id.0)?;
        let record = serde_json::to_string(saved)?;
        self.connection.exec_bound::<(i64, String)>(
            "INSERT OR REPLACE INTO requests (id, record) VALUES (?, ?)",
        )?((id, record))
        .with_context(|| format!("saving request {}", saved.request.id))
    }

    // A search for words can reach the first answer ever given. Read on a worker,
    // using a separate connection to the same database so the hub can keep writing.
    pub(crate) fn read_answers(
        &self,
        project: String,
        question: History,
    ) -> impl FnOnce() -> Result<Vec<Request>> + use<> {
        let path = self.path.clone();
        move || {
            let connection = open_database(&path)?;
            answers(&connection, &project, &question)
        }
    }

    pub(crate) fn count_answers_since(
        &self,
        project: String,
        since_ms: u64,
    ) -> impl FnOnce() -> Result<u64> + use<> {
        let path = self.path.clone();
        move || {
            let Ok(since_ms) = i64::try_from(since_ms) else {
                return Ok(0);
            };
            let connection = open_database(&path)?;
            connection.select_row_bound::<(&str, i64), u64>(
                "SELECT count(*) FROM requests WHERE answer_in = ? AND finished_ms > ?",
            )?((&project, since_ms))?
            .context("counting project answers")
        }
    }
}

fn decoded<T: serde::de::DeserializeOwned>(
    rows: Vec<(u64, String)>,
    kind: &str,
    skipped: &mut Vec<String>,
    number: impl Fn(&T) -> u64,
) -> Vec<T> {
    rows.into_iter()
        .filter_map(|(id, record)| match serde_json::from_str(&record) {
            Ok(saved) if number(&saved) == id => Some(saved),
            _ => {
                skipped.push(format!("{kind} {id}"));
                None
            }
        })
        .collect()
}

#[derive(Debug)]
pub(crate) struct UnreadableAnswer(i64);

impl std::error::Error for UnreadableAnswer {}

impl std::fmt::Display for UnreadableAnswer {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "Could not read answer-{}.", self.0)
    }
}

fn answer_record(connection: &Connection, project: &str, id: i64) -> Result<Option<String>> {
    connection.select_row_bound::<(&str, i64), String>(
        "SELECT record FROM requests WHERE answer_in = ? AND id = ?",
    )?((project, id))
}

fn answer(id: i64, record: &str) -> Result<SavedRequest> {
    let saved: SavedRequest = serde_json::from_str(record).context(UnreadableAnswer(id))?;
    anyhow::ensure!(
        u64::try_from(id).ok() == Some(saved.request.id.0),
        UnreadableAnswer(id)
    );
    Ok(saved)
}

fn answers(connection: &Connection, project: &str, question: &History) -> Result<Vec<Request>> {
    if let History::Detail { id } = question {
        let Some(id) = id
            .strip_prefix("answer-")
            .and_then(|s| s.parse::<i64>().ok())
        else {
            return Ok(Vec::new());
        };
        let Some(record) = answer_record(connection, project, id)? else {
            return Ok(Vec::new());
        };
        return Ok(vec![answer(id, &record)?.request]);
    }
    // A missing finish time sorts below zero so even undated answers can be paged through.
    let mut page = connection.select_bound::<(&str, i64, i64), (i64, i64, String)>(
        "SELECT finished_ms, id, record FROM requests
         WHERE answer_in = ? AND (finished_ms, id) < (?, ?)
         ORDER BY finished_ms DESC, id DESC LIMIT 32",
    )?;
    let (mut before_ms, mut before_id) = (i64::MAX, i64::MAX);
    let mut found = Vec::new();
    loop {
        let rows = page((project, before_ms, before_id))?;
        if rows.is_empty() {
            return Ok(found);
        }
        for (finished_ms, id, record) in rows {
            (before_ms, before_id) = (finished_ms, id);
            let request = match answer(id, &record) {
                Ok(saved) => saved.request,
                Err(error) => {
                    log::warn!("{error:#}");
                    continue;
                }
            };
            if history::matches_answer(&request, question) {
                found.push(request);
                if found.len() == 5 {
                    return Ok(found);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use agent_hub_client::{
        Branch, BranchScreen, Outcome, Party, Plan, PlanId, PlanState, StepId, TerminalScreen,
    };
    use serde_json::json;

    use super::*;

    #[test]
    fn an_unreadable_point_still_reserves_its_number() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(&directory.path().join("hub.db")).unwrap();
        let insert = "INSERT INTO points VALUES (81, 'broken')";
        store.connection.exec(insert).unwrap()().unwrap();
        let saved = store.load().unwrap();
        assert!(saved.points.is_empty());
        assert_eq!(saved.last_point, 81);
    }

    #[test]
    fn a_missing_parent_cannot_turn_into_a_temporary_database() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("missing/plans.db");
        let error = Store::open(&path).err().unwrap();
        assert!(error.is::<agent_hub_client::CannotSave>());
        assert_eq!(
            error.to_string(),
            format!("opening the plans and requests in {}", path.display())
        );
    }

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
        let plans = store.load().unwrap().plans;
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
        let plans = store.load().unwrap().plans;
        assert!(plans.is_empty() && file.exists());
        store.remove_lost_screens(&plans).unwrap();
        assert!(!file.exists());
    }

    fn answered() -> SavedRequest {
        serde_json::from_value(json!({
            "request": {
                "id":1, "project":"one", "from":{"name":"asker"}, "to":{"name":"worker"},
                "task":"Which file?", "asked_ms":1, "finished_ms":2,
                "outcome":{"state":"answered", "text":"The old map", "places":["src/main.rs:12"]}
            },
            "turn":0, "sent_ms":1, "reminded":false, "answer_later":false
        }))
        .unwrap()
    }

    #[test]
    fn version_six_can_replace_and_add_requests_without_trimming_the_archive() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("hub.db");
        let store = Store::open(&path)?;
        let mut saved = answered();
        for id in 1..=200 {
            saved.request.id = RequestId(id);
            store.save(&saved)?;
        }
        saved.request.id = RequestId(201);
        saved.request.outcome = Outcome::Working;
        saved.request.finished_ms = None;
        store.save(&saved)?;
        drop(store);

        let older = open_database(&path)?;
        older.migrate("agent_hub", &MIGRATIONS[..5], &mut |_, _, _| false)?;
        assert_eq!(
            older.select_row::<i64>("PRAGMA recursive_triggers")?()?,
            Some(0)
        );
        let read = "SELECT record FROM requests ORDER BY id";
        assert_eq!(older.select::<String>(read)?()?.len(), 201);
        let mut reply = answered();
        reply.request.id = RequestId(201);
        older.with_savepoint("advance", || {
            let mut save = older
                .exec_bound::<(i64, String)>("INSERT OR REPLACE INTO requests VALUES (?, ?)")?;
            save((201, serde_json::to_string(&reply)?))?;
            older.exec_bound::<i64>("DELETE FROM requests WHERE id = ?")?(1)?;
            saved.request.id = RequestId(202);
            save((202, serde_json::to_string(&saved)?))?;
            Ok(())
        })?;
        assert_eq!(older.select::<String>(read)?()?.len(), 202);
        drop(older);

        let store = Store::open(&path)?;
        let loaded = store.load()?;
        assert!(loaded.requests.contains(&reply));
        assert!(loaded.requests.contains(&saved));
        let first = History::Detail {
            id: "answer-1".into(),
        };
        assert_eq!(
            store.read_answers("one".into(), first)()?,
            [answered().request]
        );
        Ok(())
    }

    #[test]
    fn a_search_passes_a_broken_answer_and_pages_through_ties_and_undated_answers() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let store = Store::open(&directory.path().join("hub.db"))?;
        let mut saved = answered();
        for id in 1..=66 {
            saved.request.id = RequestId(id);
            saved.request.finished_ms = (id <= 33).then_some(0);
            saved.request.task = if matches!(id, 1 | 33 | 34 | 66) {
                "Find the marker".into()
            } else {
                "Which file?".into()
            };
            store.save(&saved)?;
        }
        // Break the last row of the first page while leaving it in the project's index.
        store.connection.exec(
            "UPDATE requests SET record = json_remove(record, '$.request.task') WHERE id = 2",
        )?()?;
        let search = History::Search {
            query: "marker".into(),
        };
        let found = store.read_answers("one".into(), search)()?;
        assert_eq!(
            found.iter().map(|request| request.id.0).collect::<Vec<_>>(),
            [33, 1, 66, 34]
        );
        let detail = History::Detail {
            id: "answer-2".into(),
        };
        let error = store.read_answers("one".into(), detail.clone())().unwrap_err();
        assert!(error.is::<UnreadableAnswer>());
        assert_eq!(error.to_string(), "Could not read answer-2.");
        assert!(store.read_answers("two".into(), detail)()?.is_empty());
        Ok(())
    }

    #[test]
    fn a_restart_reads_only_pending_and_recent_requests_but_history_reaches_the_first() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("hub.db");
        let store = Store::open(&path).unwrap();
        let mut saved = answered();
        store.save(&saved).unwrap();
        let first = saved.request.clone();
        saved.request.id = RequestId(2);
        saved.request.project = "two".into();
        store.save(&saved).unwrap();
        saved.request.project = "one".into();
        saved.request.id = RequestId(3);
        saved.request.outcome = Outcome::Working;
        saved.request.finished_ms = None;
        store.save(&saved).unwrap();
        saved.request.outcome = Outcome::Answered {
            text: "Something else".into(),
            places: vec![],
            sure: None,
        };
        for id in 4..=SavedRequest::RECENT as u64 + 5 {
            saved.request.id = RequestId(id);
            saved.request.finished_ms = Some(if id == 5 { 7 } else { 4 });
            saved.delivery = if id == 4 {
                crate::core::Delivery::Later
            } else {
                crate::core::Delivery::None
            };
            store.save(&saved).unwrap();
        }
        drop(store);
        let store = Store::open(&path).unwrap();
        let loaded = store.load().unwrap().requests;
        assert_eq!(loaded.len(), SavedRequest::RECENT + 2);
        let has = |id| loaded.iter().any(|saved| saved.request.id == RequestId(id));
        assert!(has(3) && has(4) && has(5) && !has(6) && !has(1));
        let count = |project: &str, since_ms| {
            store.count_answers_since(project.into(), since_ms)().unwrap()
        };
        assert_eq!(count("one", 0), SavedRequest::RECENT as u64 + 3);
        assert_eq!(count("one", 2), SavedRequest::RECENT as u64 + 2);
        assert_eq!(count("one", 4), 1);
        assert_eq!(count("two", 0), 1);
        for question in [
            History::File {
                file: "src/main.rs".into(),
            },
            History::Search {
                query: "src/main.rs".into(),
            },
            History::Line {
                file: "src/main.rs".into(),
                line: 7,
            },
            History::Search {
                query: "MAP old".into(),
            },
            History::Detail {
                id: "answer-1".into(),
            },
        ] {
            let found = store.read_answers("one".into(), question)().unwrap();
            assert_eq!(found, std::slice::from_ref(&first));
        }
        let detail = History::Detail {
            id: "answer-1".into(),
        };
        assert!(
            store.read_answers("two".into(), detail)()
                .unwrap()
                .is_empty()
        );
        let recent = store.read_answers("one".into(), History::Recent {})().unwrap();
        assert_eq!(recent.len(), 5);
        assert_eq!(recent[0].id, RequestId(5));
        assert_eq!(recent[1], saved.request);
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
            from_plan: None,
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
            from_created_ms: None,
            to_created_ms: None,
            turn: 3,
            sent_ms: 2,
            reminded: false,
            delivery: crate::core::Delivery::Later,
            chat: None,
        };
        let connection = Connection::open_file(&path.to_string_lossy());
        connection
            .migrate("agent_hub", &MIGRATIONS[..1], &mut |_, _, _| false)
            .unwrap();
        let store = Store {
            path: path.clone(),
            connection,
            screens: screens::Screens::beside(&path),
        };
        store.save(&saved).unwrap();
        drop(store);
        let store = Store::open(&path).unwrap();
        assert_eq!(store.load().unwrap().requests, [saved.clone()]);
        saved.from_created_ms = Some(11);
        saved.to_created_ms = Some(22);
        saved.request.outcome = Outcome::Working;
        store.save(&saved).unwrap();
        drop(store);

        let store = Store::open(&path).unwrap();
        assert_eq!(store.load().unwrap().requests, [saved]);
        assert!(store.load().unwrap().plans.is_empty());
    }
}
