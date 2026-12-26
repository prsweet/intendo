//! What the user saved for each project that the hub has to do with, read at once
//! the first time and followed from then on.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::Duration;

use agent_files::{Home, ProjectFiles};
use anyhow::{Context as _, Result};
use notify::{RecursiveMode, Watcher as _};

use crate::core::Files;

/// Editors write a file in several steps.
const SETTLE_TIME: Duration = Duration::from_millis(100);

pub enum Work {
    Watch(String, PathBuf),
    Changed,
}

pub fn project(root: &Path) -> Result<ProjectFiles> {
    Home::find()?.project(root)
}

pub fn bring_over() -> Result<()> {
    match agent_files::herdr_templates() {
        Some(templates) => Home::find()?.bring_over(&templates),
        None => Ok(()),
    }
}

pub fn read(root: &Path) -> Result<Files> {
    let files = project(root)?;
    let agents = files.agents()?;
    let teams = files.teams()?;
    let mut problems = agents.problems;
    problems.extend(teams.problems);
    Ok(Files {
        agents: agents.items,
        teams: teams.items,
        problems,
        run: files.run()?,
        rules: files.rules(),
    })
}

/// Calls `send` with what is saved for a watched project, after every change, until
/// it returns false.
pub fn follow(send: impl Fn(String, Files) -> bool + Send + 'static) -> Result<mpsc::Sender<Work>> {
    let (sender, work) = mpsc::channel();
    let changes = sender.clone();
    std::thread::Builder::new()
        .name("saved-files".into())
        .spawn(move || {
            if let Err(error) = follow_until_closed(work, changes, send) {
                log::error!("changes to saved files are not noticed: {error:#}");
            }
        })?;
    Ok(sender)
}

fn follow_until_closed(
    work: mpsc::Receiver<Work>,
    changes: mpsc::Sender<Work>,
    send: impl Fn(String, Files) -> bool,
) -> Result<()> {
    let mut projects = BTreeMap::<String, PathBuf>::new();
    let mut known = BTreeMap::<String, Files>::new();
    loop {
        // Folders come and go, so what to watch is found out again every time.
        let changes = changes.clone();
        let mut watcher =
            notify::recommended_watcher(move |event: notify::Result<notify::Event>| {
                if let Err(error) = event {
                    log::warn!("watching saved files: {error}");
                }
                if changes.send(Work::Changed).is_err() {
                    log::debug!("saved files are not followed any more");
                }
            })
            .context("watching saved files")?;
        for path in watched(&projects) {
            if let Err(error) = watcher.watch(&path, RecursiveMode::NonRecursive) {
                log::warn!("watching {}: {error}", path.display());
            }
        }
        for (id, root) in &projects {
            let saved = read(root).unwrap_or_else(|error| {
                log::warn!("reading what is saved for {}: {error:#}", root.display());
                Files::default()
            });
            if known.get(id) != Some(&saved) {
                known.insert(id.clone(), saved.clone());
                if !send(id.clone(), saved) {
                    return Ok(());
                }
            }
        }
        let mut next = work.recv().context("nobody asks for saved files")?;
        loop {
            if let Work::Watch(id, root) = next {
                projects.insert(id, root);
            }
            match work.recv_timeout(SETTLE_TIME) {
                Ok(more) => next = more,
                Err(_) => break,
            }
        }
    }
}

/// The folders that hold what is saved, or the nearest one that is there of those that
/// will, and the rules in the project itself. Not the whole project: a build in it would
/// never let this rest.
fn watched(projects: &BTreeMap<String, PathBuf>) -> Vec<PathBuf> {
    let mut bases = Vec::new();
    let mut watched = Vec::new();
    for root in projects.values() {
        match project(root) {
            Ok(files) => {
                bases.extend([files.home().folder().to_owned(), files.folder().to_owned()]);
                watched.extend(files.rule_files());
            }
            Err(error) => log::warn!("finding the files of {}: {error:#}", root.display()),
        }
    }
    for base in bases {
        for kind in ["agents", "teams"] {
            let folder = base.join(kind);
            if let Ok(entries) = std::fs::read_dir(&folder) {
                watched.extend(
                    entries
                        .filter_map(|entry| Some(entry.ok()?.path()))
                        .filter(|path| path.is_dir()),
                );
            }
            watched.extend(
                folder
                    .ancestors()
                    .find(|it| it.is_dir())
                    .map(Path::to_path_buf),
            );
        }
    }
    watched.sort();
    watched.dedup();
    watched
}
