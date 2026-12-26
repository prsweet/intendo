//! How much the rules of a project weigh that agents are given from the start.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use agent_hub_client::Rules;

/// Where CLIs look for them. Each reads one of these.
const FILES: [&str; 3] = ["AGENTS.md", "CLAUDE.md", "GEMINI.md"];
/// Rules are full of names and paths. Models see fewer characters in a token of those
/// than in one of plain text.
const BYTES_IN_A_TOKEN: usize = 3;
/// More than any rules have. Whoever includes this does not mean it.
const MAX_BYTES: u64 = 1_000_000;

/// The heaviest, as nobody knows yet which CLIs a plan will have.
pub fn heaviest(root: &Path) -> Option<Rules> {
    let weighed = FILES.iter().map(|file| {
        let bytes = with_included(root, file).values().sum::<usize>();
        Rules {
            file: file.into(),
            tokens: (bytes / BYTES_IN_A_TOKEN) as u64,
        }
    });
    weighed
        .filter(|rules| rules.tokens > 0)
        .max_by_key(|rules| rules.tokens)
}

/// All files that count, to notice when one changes.
pub fn files(root: &Path) -> Vec<PathBuf> {
    let files = FILES.iter().flat_map(|file| with_included(root, file));
    files.map(|(path, _)| path).collect()
}

/// How long the file is, and each that it includes with a word such as `@docs/style.md`.
fn with_included(root: &Path, file: &str) -> BTreeMap<PathBuf, usize> {
    let mut found = BTreeMap::new();
    let mut open = vec![root.join(file)];
    while let Some(path) = open.pop() {
        // Two files may include each other, and each names the other in its own way.
        let Ok(path) = path.canonicalize() else {
            continue;
        };
        if found.contains_key(&path) || !is_readable(&path) {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(&path) else {
            continue;
        };
        let folder = path.parent().unwrap_or(root);
        let words = text.split_whitespace();
        let included = words.filter_map(|word| word.strip_prefix('@'));
        open.extend(included.map(|file| {
            let file = file.trim_end_matches(['.', ',', ';', ':', ')']);
            folder.join(file)
        }));
        found.insert(path, text.len());
    }
    found
}

fn is_readable(path: &Path) -> bool {
    path.metadata()
        .is_ok_and(|file| file.is_file() && file.len() <= MAX_BYTES)
}
