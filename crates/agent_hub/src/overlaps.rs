//! Notices when agents change the same file, before their work collides.
//!
//! Git tells which files changed, but not who changed them. In one folder, a
//! file belongs to an agent if it changed while only that agent was working
//! there. If several were, it belongs to those whose terminals name it, as every
//! CLI shows what it edits and runs. Between worktrees of a repository, what
//! counts is that both changed the file since they parted.

use std::collections::hash_map::Entry;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::{Duration, Instant, SystemTime};

use agent_hub_client::{Overlap, Party};
use anyhow::{Context as _, Result, bail};
use futures::StreamExt as _;
use hc_client::HcClient;
use util::command::{Stdio, new_command};

use crate::core::Worker;
use crate::herdr;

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

async fn look_at(folder: &Path, workers: &[&Worker], now: Instant) -> Result<Seen> {
    let commit = git(folder, &["rev-parse", "HEAD"]).await?;
    Ok(Seen {
        at: now,
        workers: workers.iter().copied().cloned().collect(),
        commit: commit.trim().to_owned(),
        uncommitted: uncommitted_files(folder).await?,
    })
}

/// What lies between two commits. It never changes, so git is asked only once.
#[derive(Default)]
struct History {
    /// The commit at which two others parted.
    parted: Remembered<String>,
    /// The files that differ between two commits.
    changed: Remembered<BTreeSet<PathBuf>>,
}

impl History {
    fn changed_in_both(&mut self, left: &Checkout, right: &Checkout) -> Result<Vec<PathBuf>> {
        let commits = (left.seen.commit.clone(), right.seen.commit.clone());
        let parted = self.parted.get(commits, |(left_commit, right_commit)| {
            let arguments = ["merge-base", left_commit, right_commit];
            let parted = smol::block_on(git(left.folder, &arguments))?;
            Ok(parted.trim().to_owned())
        })?;
        let mut changed_since = |checkout: &Checkout| -> Result<BTreeSet<PathBuf>> {
            let commits = (parted.clone(), checkout.seen.commit.clone());
            let committed = self.changed.get(commits, |(from, to)| {
                let arguments = ["diff", "--name-only", "--no-renames", "-z", from, to];
                let changed = smol::block_on(git(checkout.folder, &arguments))?;
                let paths = changed.split('\0').filter(|path| !path.is_empty());
                Ok(paths.map(PathBuf::from).collect())
            })?;
            let uncommitted = checkout.seen.uncommitted.keys();
            Ok(uncommitted.chain(committed).cloned().collect())
        };
        let (left_files, right_files) = (changed_since(left)?, changed_since(right)?);
        Ok(left_files
            .intersection(&right_files)
            // The same content on both sides does not collide.
            .filter(|path| {
                let content = |checkout: &Checkout| std::fs::read(checkout.folder.join(path)).ok();
                content(left) != content(right)
            })
            .cloned()
            .collect())
    }

    fn forget_unused(&mut self) {
        self.parted.forget_unused();
        self.changed.forget_unused();
    }
}

/// What git said about two commits.
struct Remembered<T> {
    answers: HashMap<(String, String), T>,
    /// Those that were needed since the unused ones were forgotten.
    used: HashSet<(String, String)>,
}

impl<T> Default for Remembered<T> {
    fn default() -> Self {
        Self {
            answers: HashMap::new(),
            used: HashSet::new(),
        }
    }
}

impl<T> Remembered<T> {
    fn get(
        &mut self,
        commits: (String, String),
        ask: impl FnOnce(&(String, String)) -> Result<T>,
    ) -> Result<&T> {
        self.used.insert(commits.clone());
        Ok(match self.answers.entry(commits) {
            Entry::Occupied(known) => known.into_mut(),
            Entry::Vacant(unknown) => {
                let answer = ask(unknown.key())?;
                unknown.insert(answer)
            }
        })
    }

    fn forget_unused(&mut self) {
        let used = std::mem::take(&mut self.used);
        self.answers.retain(|commits, _| used.contains(commits));
    }
}

/// Tells one version of a file from another. `None` for a file that is gone.
type Stamp = Option<(u64, SystemTime)>;

/// An uncommitted file, and the addresses of who changed it.
struct ChangedFile {
    stamp: Stamp,
    authors: BTreeSet<String>,
    /// Who was working, though not alone, when it changed. An agent may show what
    /// it did a little later, so it stays here until it stops.
    suspects: BTreeSet<String>,
}

/// Who changed which uncommitted file of a checkout.
#[derive(Default)]
struct Authors {
    files: BTreeMap<PathBuf, ChangedFile>,
    /// The addresses of who was working when this was last looked at.
    working: BTreeSet<String>,
    has_looked: bool,
}

impl Authors {
    fn observe(
        &mut self,
        files: &BTreeMap<PathBuf, Stamp>,
        workers: &[&Worker],
        read_terminal: &dyn Fn(&str) -> String,
    ) {
        let working = workers
            .iter()
            .filter(|worker| worker.is_working)
            .filter_map(|worker| worker.party.address.clone())
            .collect();
        let worked = std::mem::replace(&mut self.working, working);
        let mut before = std::mem::take(&mut self.files);
        let mut terminals = HashMap::<String, String>::new();
        for (path, stamp) in files {
            let known = before.remove(path);
            let is_changed = known.as_ref().is_none_or(|known| known.stamp != *stamp);
            let mut file = known.unwrap_or_else(|| ChangedFile {
                stamp: *stamp,
                authors: BTreeSet::new(),
                suspects: BTreeSet::new(),
            });
            file.stamp = *stamp;
            if is_changed && self.has_looked {
                match worked.len() {
                    1 => file.authors.extend(worked.iter().cloned()),
                    _ => file.suspects.extend(worked.iter().cloned()),
                }
            }
            for suspect in std::mem::take(&mut file.suspects) {
                let terminal = terminals
                    .entry(suspect.clone())
                    .or_insert_with(|| read_terminal(&suspect));
                if names_file(terminal, path) {
                    file.authors.insert(suspect);
                } else if self.working.contains(&suspect) {
                    file.suspects.insert(suspect);
                }
            }
            self.files.insert(path.clone(), file);
        }
        self.has_looked = true;
    }

    fn shared(&self, workers: &[&Worker]) -> Vec<(PathBuf, Vec<Party>)> {
        self.files
            .iter()
            .map(|(path, file)| {
                let parties = workers
                    .iter()
                    .map(|worker| &worker.party)
                    .filter(|party| {
                        party
                            .address
                            .as_ref()
                            .is_some_and(|it| file.authors.contains(it))
                    })
                    .cloned()
                    .collect::<Vec<_>>();
                (path.clone(), parties)
            })
            .filter(|(_, parties)| parties.len() > 1)
            .collect()
    }
}

/// Whether `text` has the path of a file, from the root or from a folder inside
/// or above the checkout. `path` is relative to the checkout.
fn names_file(text: &str, path: &Path) -> bool {
    text.split(|character: char| !(character.is_alphanumeric() || "._-+@/".contains(character)))
        // The end of a sentence is not part of a name.
        .map(|word| word.trim_start_matches("./").trim_end_matches('.'))
        .filter(|word| !word.is_empty())
        .any(|word| path.ends_with(word) || Path::new(word).ends_with(path))
}

fn checkout_of(directory: &Path) -> Result<PathBuf> {
    let root = smol::block_on(git(directory, &["rev-parse", "--show-toplevel"]))?;
    Ok(PathBuf::from(root.trim_end()))
}

async fn uncommitted_files(checkout: &Path) -> Result<BTreeMap<PathBuf, Stamp>> {
    let arguments = ["status", "--porcelain", "-z", "--no-renames", "-uall"];
    let status = git(checkout, &arguments).await?;
    Ok(status
        .split('\0')
        .filter_map(|entry| entry.get(3..))
        .map(|path| {
            let stamp = std::fs::metadata(checkout.join(path))
                .and_then(|metadata| Ok((metadata.len(), metadata.modified()?)))
                .ok();
            (PathBuf::from(path), stamp)
        })
        .collect())
}

async fn git(directory: &Path, arguments: &[&str]) -> Result<String> {
    let mut command = new_command("git");
    command
        .current_dir(directory)
        // Looking must neither wait for the user's git nor hold it up.
        .env("GIT_OPTIONAL_LOCKS", "0")
        .args(["-c", "core.fsmonitor=false", "-c", "core.quotepath=false"])
        .args(arguments.iter().map(OsStr::new))
        .stdin(Stdio::null());
    let output = command
        .output()
        .await
        .with_context(|| format!("running git in {}", directory.display()))?;
    if !output.status.success() {
        bail!(
            "git {} failed in {}: {}",
            arguments.join(" "),
            directory.display(),
            String::from_utf8_lossy(&output.stderr).trim()
        );
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn worker(address: &str, directory: &Path, is_working: bool) -> Worker {
        Worker {
            party: Party {
                address: Some(address.into()),
                name: address.into(),
            },
            project: "app".into(),
            directory: directory.into(),
            is_working,
        }
    }

    struct Watch {
        tracker: Tracker,
        now: Instant,
    }

    impl Watch {
        fn new() -> Self {
            Self {
                tracker: Tracker::default(),
                now: Instant::now(),
            }
        }

        /// Long enough after the last time that everything is looked at again.
        fn look(
            &mut self,
            workers: &[Worker],
            read_terminal: &dyn Fn(&str) -> String,
        ) -> Vec<(String, Vec<Overlap>)> {
            self.now += RECHECK_INTERVAL;
            self.tracker.look(workers, read_terminal, self.now)
        }
    }

    fn repository(directory: &Path) {
        std::fs::create_dir_all(directory).unwrap();
        run(directory, &["init", "-q", "-b", "main"]);
        std::fs::write(directory.join("a.txt"), "a").unwrap();
        std::fs::write(directory.join("b.txt"), "b").unwrap();
        commit(directory);
    }

    fn commit(directory: &Path) {
        run(directory, &["add", "-A"]);
        run(directory, &["commit", "-q", "-m", "x"]);
    }

    fn run(directory: &Path, arguments: &[&str]) {
        let identity = ["-c", "user.name=t", "-c", "user.email=t@example.com"];
        smol::block_on(git(directory, &[&identity[..], arguments].concat())).unwrap();
    }

    fn found(changes: &[(String, Vec<Overlap>)]) -> Vec<(String, Vec<&str>)> {
        let overlaps = changes.iter().flat_map(|(_, overlaps)| overlaps);
        overlaps
            .map(|overlap| {
                let agents = overlap.agents.iter().map(|agent| agent.name.as_str());
                (overlap.path.display().to_string(), agents.collect())
            })
            .collect()
    }

    #[test]
    fn two_agents_that_change_a_file_one_after_the_other_overlap() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("app");
        repository(&root);
        // The user's own change is nobody's.
        std::fs::write(root.join("b.txt"), "user").unwrap();
        let mut watch = Watch::new();
        let mut look = |first: bool, second: bool| {
            watch.look(
                &[worker("t1", &root, first), worker("t2", &root, second)],
                &|_| String::new(),
            )
        };
        assert!(look(true, false).is_empty());
        std::fs::write(root.join("a.txt"), "first").unwrap();
        assert!(look(false, false).is_empty());
        std::fs::write(root.join("b.txt"), "user again").unwrap();
        assert!(look(false, true).is_empty());
        std::fs::write(root.join("a.txt"), "second!").unwrap();
        let changes = look(false, false);
        assert_eq!(found(&changes), [("a.txt".to_owned(), vec!["t1", "t2"])]);
        assert!(look(false, false).is_empty(), "it is only told once");

        commit(&root);
        assert_eq!(look(false, false), [("app".to_owned(), vec![])]);
    }

    #[test]
    fn agents_that_work_at_the_same_time_overlap_in_the_files_they_name() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("app");
        repository(&root);
        let mut watch = Watch::new();
        let mut look = |are_working: [bool; 2], terminals: [&str; 2]| {
            let [first, second] = are_working;
            let workers = [worker("t1", &root, first), worker("t2", &root, second)];
            let changes = watch.look(&workers, &|address| {
                let [first, second] = terminals;
                if address == "t1" { first } else { second }.to_owned()
            });
            (changes, watch.tracker.has_to_look_again())
        };
        let nothing = (vec![], true);
        assert_eq!(look([true, true], ["", ""]), nothing);

        // Each has a file of its own, however long both work.
        std::fs::write(root.join("a.txt"), "first").unwrap();
        std::fs::write(root.join("b.txt"), "second").unwrap();
        let apart = ["Update(a.txt)", "Update(b.txt)"];
        assert_eq!(look([true, true], apart), nothing);

        // One shows only later what it did.
        std::fs::write(root.join("a.txt"), "both").unwrap();
        assert_eq!(look([true, true], apart), nothing);
        let (changes, _) = look([true, false], [apart[0], "echo >> a.txt"]);
        assert_eq!(found(&changes), [("a.txt".to_owned(), vec!["t1", "t2"])]);

        // What it reads after it stopped says nothing about the past.
        look([false, false], apart);
        let (changes, _) = look([false, false], ["Read(b.txt)", apart[1]]);
        assert!(changes.is_empty());

        commit(&root);
        let resolved = (vec![("app".to_owned(), vec![])], false);
        assert_eq!(look([false, false], apart), resolved);
    }

    #[test]
    fn a_file_is_named_by_its_path_or_the_end_of_it() {
        let path = Path::new("web/src/index.ts");
        for text in [
            "Update(web/src/index.ts)",
            "I changed ./src/index.ts.",
            "sed -i s/a/b/ index.ts && ls",
            "/home/me/app/web/src/index.ts:12",
        ] {
            assert!(names_file(text, path), "{text}");
        }
        for text in ["", ".", "Update(api/src/index.ts)", "reindex.ts", "src/"] {
            assert!(!names_file(text, path), "{text}");
        }
    }

    #[test]
    fn a_file_changed_in_two_worktrees_overlaps() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("app");
        let other = temp.path().join("other");
        repository(&root);
        run(
            &root,
            &[
                "worktree",
                "add",
                "-q",
                "-b",
                "other",
                other.to_str().unwrap(),
            ],
        );
        let workers = [worker("t1", &root, false), worker("t2", &other, false)];
        let mut watch = Watch::new();
        std::fs::write(root.join("a.txt"), "here").unwrap();
        std::fs::write(root.join("b.txt"), "same").unwrap();
        std::fs::write(other.join("b.txt"), "same").unwrap();
        assert!(watch.look(&workers, &|_| String::new()).is_empty());

        // Committed work counts as well.
        std::fs::write(other.join("a.txt"), "there").unwrap();
        commit(&other);
        let changes = watch.look(&workers, &|_| String::new());
        assert_eq!(found(&changes), [("a.txt".to_owned(), vec!["t1", "t2"])]);
    }

    #[test]
    fn a_folder_that_git_cannot_compare_hides_no_overlap() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("app");
        let other = temp.path().join("other");
        repository(&root);
        let add = ["worktree", "add", "-q", "-b", "other"];
        run(&root, &[&add[..], &[other.to_str().unwrap()]].concat());
        let foreign = temp.path().join("foreign");
        repository(&foreign);
        run(&foreign, &["commit", "-q", "--amend", "-m", "Another one"]);
        let empty = temp.path().join("empty");
        std::fs::create_dir(&empty).unwrap();
        run(&empty, &["init", "-q"]);
        for folder in [&root, &other, &foreign, &empty] {
            std::fs::write(folder.join("a.txt"), folder.to_str().unwrap()).unwrap();
        }

        let workers = [
            worker("t1", &root, false),
            worker("t2", &other, false),
            worker("t3", &foreign, false),
            worker("t4", &empty, false),
        ];
        let mut watch = Watch::new();
        let changes = watch.look(&workers, &|_| String::new());
        assert_eq!(found(&changes), [("a.txt".to_owned(), vec!["t1", "t2"])]);
    }

    #[test]
    fn what_lies_between_commits_is_asked_once_and_forgotten_when_it_is_not_needed() {
        let commits = |other: &str| ("one".to_owned(), other.to_owned());
        let mut remembered = Remembered::default();
        assert_eq!(*remembered.get(commits("two"), |_| Ok(1)).unwrap(), 1);
        assert_eq!(*remembered.get(commits("two"), |_| Ok(2)).unwrap(), 1);
        assert!(remembered.get(commits("three"), |_| bail!("no")).is_err());
        assert_eq!(*remembered.get(commits("three"), |_| Ok(3)).unwrap(), 3);

        remembered.forget_unused();
        assert_eq!(*remembered.get(commits("two"), |_| Ok(4)).unwrap(), 1);
        remembered.forget_unused();
        assert_eq!(*remembered.get(commits("three"), |_| Ok(5)).unwrap(), 5);
    }

    #[test]
    fn a_folder_counts_as_it_was_until_somebody_stops_there_or_time_goes_by() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("app");
        let other = temp.path().join("other");
        repository(&root);
        let add = ["worktree", "add", "-q", "-b", "other"];
        run(&root, &[&add[..], &[other.to_str().unwrap()]].concat());
        let workers = |first| [worker("t1", &root, first), worker("t2", &other, true)];
        let mut watch = Watch::new();
        assert!(watch.look(&workers(false), &|_| String::new()).is_empty());
        assert!(!watch.tracker.has_to_look_again());

        std::fs::write(root.join("a.txt"), "here").unwrap();
        std::fs::write(other.join("a.txt"), "there").unwrap();
        let mut soon = |workers: &[Worker]| {
            let now = watch.now + RECHECK_INTERVAL / 2;
            let changes = watch.tracker.look(workers, &|_| String::new(), now);
            (changes, watch.tracker.has_to_look_again())
        };
        assert_eq!(soon(&workers(true)), (vec![], true));
        let changes = watch.look(&workers(true), &|_| String::new());
        assert_eq!(found(&changes), [("a.txt".to_owned(), vec!["t1", "t2"])]);
    }
}
