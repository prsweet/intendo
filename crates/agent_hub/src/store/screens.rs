use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use agent_hub_client::{PlanId, TerminalScreen};
use anyhow::Result;
use uuid::Uuid;

use crate::core::SavedPlan;

pub struct Screens {
    directory: PathBuf,
    files: BTreeMap<PlanId, BTreeSet<PathBuf>>,
}

impl Screens {
    pub fn beside(database: &Path) -> Self {
        Self {
            directory: database.with_file_name("screens"),
            files: BTreeMap::new(),
        }
    }

    pub fn save(&mut self, plan: PlanId, screen: &TerminalScreen) -> Option<PathBuf> {
        if !screen.fits() {
            return None;
        }
        let file = self
            .directory
            .join(format!("{}-{}.json", plan.0, Uuid::new_v4()));
        if let Err(error) = self.write(&file, screen) {
            // An optional preview must not prevent a writer from handing in its work.
            log::warn!("saving the screen of plan {}: {error:#}", plan.0);
            return None;
        }
        self.files.entry(plan).or_default().insert(file.clone());
        Some(file)
    }

    fn write(&self, path: &Path, screen: &TerminalScreen) -> Result<()> {
        use std::os::unix::fs::OpenOptionsExt as _;
        fs::create_dir_all(&self.directory)?;
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(path)?;
        let mut write = || -> Result<()> {
            file.write_all(&serde_json::to_vec(screen)?)?;
            file.sync_all()?;
            Ok(())
        };
        if let Err(error) = write() {
            remove(path);
            return Err(error);
        }
        Ok(())
    }

    pub fn discard(&mut self, plan: PlanId, file: &Path) {
        if self
            .files
            .get_mut(&plan)
            .is_some_and(|files| files.remove(file))
        {
            remove(file);
        }
    }

    /// Only after the new plan is durable can we forget a hand-in that was taken back.
    pub fn keep(&mut self, saved: &SavedPlan) {
        let Some(files) = self.files.get_mut(&saved.plan.id) else {
            return;
        };
        let keep = saved.screens().collect::<BTreeSet<_>>();
        files.retain(|path| {
            if keep.contains(path.as_path()) {
                return true;
            }
            remove(path);
            false
        });
    }

    /// A crash can leave a new file without its plan, or an old file after a deletion.
    pub fn recover(&mut self, plans: &[SavedPlan]) {
        let entries = match fs::read_dir(&self.directory) {
            Ok(entries) => entries,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return,
            Err(error) => {
                log::warn!("reading the saved screens: {error}");
                return;
            }
        };
        let plans = plans
            .iter()
            .map(|saved| (saved.plan.id, saved))
            .collect::<BTreeMap<_, _>>();
        for entry in entries {
            let path = match entry {
                Ok(entry) => entry.path(),
                Err(error) => {
                    log::warn!("reading a saved screen name: {error}");
                    continue;
                }
            };
            let Some((id, name)) = path
                .file_name()
                .and_then(|name| name.to_str())
                .and_then(|name| name.strip_suffix(".json")?.split_once('-'))
            else {
                continue;
            };
            let Ok(id) = id.parse::<u64>() else { continue };
            if Uuid::try_parse(name).is_err() {
                continue;
            }
            let plan = PlanId(id);
            if plans
                .get(&plan)
                .is_some_and(|saved| saved.screens().any(|file| file == path))
            {
                self.files.entry(plan).or_default().insert(path);
            } else {
                remove(&path);
            }
        }
    }
}

fn remove(path: &Path) {
    if let Err(error) = fs::remove_file(path)
        && error.kind() != io::ErrorKind::NotFound
    {
        log::warn!("removing a saved screen: {error}");
    }
}
