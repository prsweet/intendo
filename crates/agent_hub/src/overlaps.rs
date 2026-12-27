//! Notices when agents change the same file, before their work collides.
//!
//! Git tells which files changed, but not who changed them. In one folder, a
//! file belongs to an agent if it changed while only that agent was working
//! there. If several were, it belongs to those whose terminals name it, as every
//! CLI shows what it edits and runs. Between worktrees of a repository, what
//! counts is that both changed the file since they parted.

mod authors;
mod changes;
#[cfg(test)]
mod tests;

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use agent_hub_client::{Overlap, Party};
use anyhow::Result;
use futures::StreamExt as _;
use hc_client::HcClient;

use crate::core::Worker;
use crate::herdr;

use authors::Authors;
use changes::{History, Stamp, checkout_of, git, uncommitted_files};

/// How soon it is noticed that agents who work at the same time change the same
/// file, or that an overlap was resolved, by a commit for example. Until then
/// a folder in which nobody began or stopped counts as it was.
const RECHECK_INTERVAL: Duration = Duration::from_secs(20);

/// How many folders are looked at at once. Git itself uses several threads for each.
const FOLDERS_AT_ONCE: usize = 6;

/// Enough for what an agent does between two looks.
const TERMINAL_LINES: usize = 200;

/// Who works where, and the Herdr that their terminals are in.
#[derive(Default)]
pub struct Work {
    pub workers: Vec<Worker>,
    pub herdr: Option<HcClient>,
}

impl Work {
    fn read_terminal(&self, address: &str) -> String {
        match &self.herdr {
            Some(client) => smol::block_on(herdr::read_screen(client, address, TERMINAL_LINES)),
            None => String::new(),
        }
    }
}

/// Looks for overlaps whenever it is sent who works where, and calls `report`
/// with those of a project when they change.
pub fn follow(
    report: impl Fn(String, Vec<Overlap>) + Send + 'static,
) -> Result<mpsc::Sender<Work>> {
    let (sender, received) = mpsc::channel::<Work>();
    std::thread::Builder::new()
        .name("overlaps".into())
        .spawn(move || {
            let mut tracker = Tracker::default();
            let mut work = Work::default();
            loop {
                let next = match tracker.has_to_look_again() {
                    true => received.recv_timeout(RECHECK_INTERVAL),
                    false => received
                        .recv()
                        .map_err(|_| mpsc::RecvTimeoutError::Disconnected),
                };
                match next {
                    // Every step counts: it ends the time in which someone worked alone.
                    Ok(next) => work = next,
                    Err(mpsc::RecvTimeoutError::Timeout) => {}
                    Err(mpsc::RecvTimeoutError::Disconnected) => return,
                }
                let read_terminal = |address: &str| work.read_terminal(address);
                for (project, overlaps) in
                    tracker.look(&work.workers, &read_terminal, Instant::now())
                {
                    report(project, overlaps);
                }
            }
        })?;
    Ok(sender)
}

#[derive(Default)]
struct Tracker {
    /// The checkout that each folder is in.
    checkouts: HashMap<PathBuf, Option<PathBuf>>,
    seen: HashMap<PathBuf, Seen>,
    /// Whether the last look relied on an earlier one for some folder.
    is_behind: bool,
    authors: HashMap<PathBuf, Authors>,
    history: History,
    reported: HashMap<String, Vec<Overlap>>,
}

impl Tracker {
    fn has_to_look_again(&self) -> bool {
        self.is_behind
            || !self.reported.is_empty()
            || self
                .authors
                .values()
                .any(|authors| authors.working.len() > 1)
    }

    /// `read_terminal` returns what the terminal at an address shows.
    fn look(
        &mut self,
        workers: &[Worker],
        read_terminal: &dyn Fn(&str) -> String,
        now: Instant,
    ) -> Vec<(String, Vec<Overlap>)> {
        let mut projects = BTreeMap::<&str, BTreeMap<PathBuf, Vec<&Worker>>>::new();
        for worker in workers {
            // This list may be older than the removal of a folder that it names.
            if !worker.directory.is_dir() {
                if let Some(Some(checkout)) = self.checkouts.remove(&worker.directory) {
                    self.authors.remove(&checkout);
                }
                continue;
            }
            let checkout = self
                .checkouts
                .entry(worker.directory.clone())
                .or_insert_with(|| checkout_of(&worker.directory).ok());
            if let Some(checkout) = checkout {
                projects
                    .entry(&worker.project)
                    .or_default()
                    .entry(checkout.clone())
                    .or_default()
                    .push(worker);
            }
        }

        let gone = self
            .reported
            .keys()
            .filter(|project| !projects.contains_key(project.as_str()))
            .cloned()
            .collect::<Vec<_>>();
        let mut changes = gone
            .into_iter()
            .map(|project| (project, Vec::new()))
            .collect::<Vec<_>>();
        self.look_at_all(projects.values().flatten(), now);
        for (project, checkouts) in projects {
            let overlaps = self.overlaps_in(&checkouts, read_terminal);
            let reported = self.reported.get(project);
            if reported.map_or(&[][..], Vec::as_slice) != overlaps {
                changes.push((project.to_owned(), overlaps));
            }
        }
        self.history.forget_unused();
        for (project, overlaps) in &changes {
            if overlaps.is_empty() {
                self.reported.remove(project);
            } else {
                self.reported.insert(project.clone(), overlaps.clone());
            }
        }
        changes
    }

    /// Leaves out a folder that git can't read, as it may just be removed.
    fn look_at_all<'a>(
        &mut self,
        checkouts: impl Iterator<Item = (&'a PathBuf, &'a Vec<&'a Worker>)>,
        now: Instant,
    ) {
        let mut seen = std::mem::take(&mut self.seen);
        let mut looks = Vec::new();
        for (folder, workers) in checkouts {
            match seen.remove(folder) {
                Some(recent) if recent.is_recent(workers, now) => {
                    self.seen.insert(folder.clone(), recent);
                }
                _ => looks.push(async move { (folder, look_at(folder, workers, now).await) }),
            }
        }
        self.is_behind = !self.seen.is_empty();
        let looks = futures::stream::iter(looks).buffer_unordered(FOLDERS_AT_ONCE);
        for (folder, seen) in smol::block_on(looks.collect::<Vec<_>>()) {
            match seen {
                Ok(seen) => {
                    self.seen.insert(folder.clone(), seen);
                }
                Err(error) => log::warn!("looking for overlaps: {error:#}"),
            }
        }
    }

    fn overlaps_in(
        &mut self,
        checkouts: &BTreeMap<PathBuf, Vec<&Worker>>,
        read_terminal: &dyn Fn(&str) -> String,
    ) -> Vec<Overlap> {
        let mut overlaps = BTreeMap::<PathBuf, Vec<Party>>::new();
        let checkouts = checkouts
            .iter()
            .filter_map(|(folder, workers)| {
                let seen = self.seen.get(folder)?;
                Some(Checkout {
                    folder,
                    workers,
                    seen,
                })
            })
            .collect::<Vec<_>>();
        for checkout in &checkouts {
            let authors = self.authors.entry(checkout.folder.into()).or_default();
            authors.observe(&checkout.seen.uncommitted, checkout.workers, read_terminal);
            for (path, parties) in authors.shared(checkout.workers) {
                overlaps.entry(path).or_default().extend(parties);
            }
        }

        for (index, left) in checkouts.iter().enumerate() {
            for right in checkouts.iter().skip(index + 1) {
                let changed = self.history.changed_in_both(left, right);
                // Such as folders of two repositories, which have no commit in common.
                let changed = changed
                    .inspect_err(|error| log::debug!("no overlaps in two folders: {error:#}"))
                    .unwrap_or_default();
                for path in changed {
                    let parties = overlaps.entry(path).or_default();
                    let workers = left.workers.iter().chain(right.workers);
                    parties.extend(workers.map(|worker| worker.party.clone()));
                }
            }
        }
        overlaps
            .into_iter()
            .map(|(path, mut agents)| {
                agents.sort_by(|left, right| left.address.cmp(&right.address));
                agents.dedup();
                Overlap { path, agents }
            })
            .collect()
    }
}

/// Everybody who is in a checkout, and what it was like when it was last looked at.
struct Checkout<'a> {
    folder: &'a Path,
    workers: &'a [&'a Worker],
    seen: &'a Seen,
}

struct Seen {
    at: Instant,
    /// Who was there, and whether they were working.
    workers: Vec<Worker>,
    commit: String,
    uncommitted: BTreeMap<PathBuf, Stamp>,
}

impl Seen {
    /// Whether it can stand for how it is now. Whoever begins or stops ends the time in
    /// which the others worked alone, so then it can't.
    fn is_recent(&self, workers: &[&Worker], now: Instant) -> bool {
        now.duration_since(self.at) < RECHECK_INTERVAL
            && self.workers.iter().eq(workers.iter().copied())
    }
}

pub(crate) async fn head(folder: &Path) -> Result<String> {
    Ok(git(folder, &["rev-parse", "HEAD"]).await?.trim().to_owned())
}

async fn look_at(folder: &Path, workers: &[&Worker], now: Instant) -> Result<Seen> {
    Ok(Seen {
        at: now,
        workers: workers.iter().copied().cloned().collect(),
        commit: head(folder).await?,
        uncommitted: uncommitted_files(folder).await?,
    })
}
