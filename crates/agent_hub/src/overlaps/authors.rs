//! Who changed a file, when several agents work in one folder.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};

use agent_hub_client::Party;

use super::changes::Stamp;
use crate::core::Worker;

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
pub(super) struct Authors {
    files: BTreeMap<PathBuf, ChangedFile>,
    /// The addresses of who was working when this was last looked at.
    pub(super) working: BTreeSet<String>,
    has_looked: bool,
}

impl Authors {
    pub(super) fn observe(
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

    pub(super) fn shared(&self, workers: &[&Worker]) -> Vec<(PathBuf, Vec<Party>)> {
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
pub(super) fn names_file(text: &str, path: &Path) -> bool {
    text.split(|character: char| !(character.is_alphanumeric() || "._-+@/".contains(character)))
        // The end of a sentence is not part of a name.
        .map(|word| word.trim_start_matches("./").trim_end_matches('.'))
        .filter(|word| !word.is_empty())
        .any(|word| path.ends_with(word) || Path::new(word).ends_with(path))
}
