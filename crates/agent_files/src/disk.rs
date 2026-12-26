//! Names and writing, the same for every file here.

use std::io::{ErrorKind, Write as _};
use std::path::Path;

use anyhow::{Context as _, Result};
use tempfile::NamedTempFile;

const LONGEST_NAME: usize = 64;

/// `text` as the name of a file or folder: small letters, digits and dashes, so
/// that it stays in its folder and is the same name on every disk. `None` if
/// nothing of it is left.
pub fn file_name(text: &str) -> Option<String> {
    let mut name = text
        .split(|character: char| !character.is_ascii_alphanumeric())
        .filter(|word| !word.is_empty())
        .collect::<Vec<_>>()
        .join("-")
        .to_ascii_lowercase();
    name.truncate(LONGEST_NAME);
    let name = name.trim_end_matches('-');
    (!name.is_empty()).then(|| name.to_owned())
}

/// The first name like `name` that is free.
pub fn free_name(name: &str, is_taken: impl Fn(&str) -> bool) -> String {
    if !is_taken(name) {
        return name.to_owned();
    }
    let mut number = 2;
    loop {
        let numbered = format!("{name}-{number}");
        if !is_taken(&numbered) {
            return numbered;
        }
        number += 1;
    }
}

pub fn read_if_there(path: &Path) -> Result<Option<String>> {
    match std::fs::read_to_string(path) {
        Ok(contents) => Ok(Some(contents)),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error).with_context(|| format!("reading {}", path.display())),
    }
}

/// The names in `folder`, without hidden ones. None if there is no such folder.
pub fn names_in(folder: &Path) -> Result<Vec<String>> {
    let reading = || format!("reading {}", folder.display());
    let entries = match std::fs::read_dir(folder) {
        Ok(entries) => entries,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error).with_context(reading),
    };
    let mut names = Vec::new();
    for entry in entries {
        let name = entry.with_context(reading)?.file_name();
        let name = name.to_string_lossy();
        if !name.starts_with('.') {
            names.push(name.into_owned());
        }
    }
    Ok(names)
}

/// Writes a file that is not there yet, and fails if it is.
pub fn write_new(path: &Path, contents: &str) -> Result<()> {
    write_beside(path, contents)?
        .persist_noclobber(path)
        .with_context(|| format!("writing {}", path.display()))?;
    Ok(())
}

/// Writes a file, over the one that is there if there is one.
pub fn write(path: &Path, contents: &str) -> Result<()> {
    // The user may keep the file somewhere else and only link to it.
    let path = &path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    let file = write_beside(path, contents)?;
    if let Ok(metadata) = path.metadata() {
        file.as_file().set_permissions(metadata.permissions())?;
    }
    file.persist(path)
        .with_context(|| format!("writing {}", path.display()))?;
    Ok(())
}

fn write_beside(path: &Path, contents: &str) -> Result<NamedTempFile> {
    let writing = || format!("writing {}", path.display());
    let folder = path.parent().with_context(writing)?;
    std::fs::create_dir_all(folder).with_context(writing)?;
    let mut file = NamedTempFile::new_in(folder).with_context(writing)?;
    file.write_all(contents.as_bytes()).with_context(writing)?;
    file.as_file().sync_all().with_context(writing)?;
    Ok(file)
}

/// Removes a file, and says whether there was one.
pub fn remove(path: &Path) -> Result<bool> {
    match std::fs::remove_file(path) {
        Ok(()) => Ok(true),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error).with_context(|| format!("removing {}", path.display())),
    }
}
