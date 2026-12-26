//! Reading and writing the settings files of the CLIs, which belong to the user:
//! whatever is not ours in them stays as it is.

use std::io::Write as _;
use std::path::Path;

use anyhow::{Context as _, Result, bail};
use serde_json::{Map, Value};
use toml_edit::DocumentMut;

pub fn ensure_object_field<'a>(
    map: &'a mut Map<String, Value>,
    key: &str,
    path: &Path,
) -> Result<&'a mut Map<String, Value>> {
    let entry = map
        .entry(key.to_owned())
        .or_insert_with(|| Value::Object(Map::new()));
    entry
        .as_object_mut()
        .with_context(|| format!("expected object at {key} in {}", path.display()))
}

pub fn ensure_array_field<'a>(
    map: &'a mut Map<String, Value>,
    key: &str,
    path: &Path,
) -> Result<&'a mut Vec<Value>> {
    let entry = map
        .entry(key.to_owned())
        .or_insert_with(|| Value::Array(Vec::new()));
    entry
        .as_array_mut()
        .with_context(|| format!("expected array at {key} in {}", path.display()))
}

pub fn read_toml(path: &Path) -> Result<DocumentMut> {
    read_optional_file(path)?
        .unwrap_or_default()
        .parse()
        .with_context(|| format!("failed to parse TOML in {}", path.display()))
}

/// Writes `document` if it is not what is in the file already.
pub fn write_toml(path: &Path, document: &DocumentMut) -> Result<bool> {
    let updated = document.to_string();
    if updated == read_optional_file(path)?.unwrap_or_default() {
        return Ok(false);
    }
    atomic_write(path, &updated)?;
    Ok(true)
}

pub fn parse_json_object(text: &str, path: &Path) -> Result<Map<String, Value>> {
    let value: Value = serde_json::from_str(text)
        .with_context(|| format!("failed to parse JSON in {}", path.display()))?;
    match value {
        Value::Object(map) => Ok(map),
        _ => bail!("expected top-level JSON object in {}", path.display()),
    }
}

pub fn parse_jsonc_object(text: &str, path: &Path) -> Result<Map<String, Value>> {
    let value: Value = serde_json_lenient::from_str(text)
        .with_context(|| format!("failed to parse JSONC in {}", path.display()))?;
    match value {
        Value::Object(map) => Ok(map),
        _ => bail!("expected top-level JSON object in {}", path.display()),
    }
}

/// Without anything in it if there is no file.
pub fn read_json(path: &Path) -> Result<Map<String, Value>> {
    match read_optional_file(path)? {
        Some(text) => parse_json_object(&text, path),
        None => Ok(Map::new()),
    }
}

pub fn read_jsonc(path: &Path) -> Result<Map<String, Value>> {
    match read_optional_file(path)? {
        Some(text) => parse_jsonc_object(&text, path),
        None => Ok(Map::new()),
    }
}

/// `None` for a file that is missing or blank: Antigravity leaves an empty one.
pub fn read_optional_file(path: &Path) -> Result<Option<String>> {
    match std::fs::read_to_string(path) {
        Ok(text) => Ok(Some(text).filter(|text| !text.trim().is_empty())),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(err).with_context(|| format!("failed to read {}", path.display())),
    }
}

pub fn atomic_write(path: &Path, contents: &str) -> Result<()> {
    // A settings file may be a link into a folder of dotfiles, which stays one.
    let path = &std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let parent = path.parent().context("a settings file needs a folder")?;
    std::fs::create_dir_all(parent)
        .with_context(|| format!("failed to create directory {}", parent.display()))?;
    // Only its owner can read it, since settings may hold keys.
    let mut file = tempfile::NamedTempFile::new_in(parent)
        .with_context(|| format!("failed to create a file in {}", parent.display()))?;
    file.write_all(contents.as_bytes())?;
    file.as_file().sync_all()?;
    if let Ok(metadata) = std::fs::metadata(path) {
        file.as_file().set_permissions(metadata.permissions())?;
    }
    file.persist(path)
        .with_context(|| format!("failed to write {}", path.display()))?;
    Ok(())
}

/// Writes `root` with what `edit` changed, if it did. A file that is missing is made
/// for that.
pub fn edit_json(
    path: &Path,
    edit: impl FnOnce(&mut Map<String, Value>) -> Result<()>,
) -> Result<bool> {
    let before = read_json(path)?;
    let mut root = before.clone();
    edit(&mut root)?;
    if root == before {
        return Ok(false);
    }
    write_json(path, root)?;
    Ok(true)
}

pub fn write_json(path: &Path, root: Map<String, Value>) -> Result<()> {
    let text = serde_json::to_string_pretty(&Value::Object(root))
        .with_context(|| format!("writing {} as JSON", path.display()))?;
    atomic_write(path, &format!("{text}\n"))
}
