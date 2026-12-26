//! A file of the user's that starts with fields in YAML between two lines `---`
//! and goes on with free text.

use anyhow::{Context as _, Result, bail};
use serde::{Serialize, de::DeserializeOwned};
use serde_yaml_ng::{Mapping, Value};

/// The fields that a kind of file has.
pub trait Fields: Serialize + DeserializeOwned + PartialEq {
    /// What the file says it is called. It need not say so.
    fn name(&mut self) -> &mut Option<String>;
}

struct Parts<'a> {
    fields: &'a str,
    text: &'a str,
}

/// The fields of the file called `name`, and its text.
pub fn read<'a, T: Fields>(name: &str, contents: &'a str) -> Result<(T, &'a str)> {
    let parts = split(contents)?;
    let mut fields = parse::<T>(parts.fields)?;
    if let Some(other) = fields.name()
        && other != name
    {
        bail!(
            "the `name` in it is `{other}`, but it is kept as `{name}`: both have to be the same"
        );
    }
    Ok((fields, parts.text))
}

pub fn new<T: Fields>(name: &str, mut fields: T, text: &str) -> Result<String> {
    *fields.name() = Some(name.to_owned());
    let fields = serde_yaml_ng::to_string(&fields).context("writing the fields")?;
    Ok(join(&fields, &with_line_end(text)))
}

/// `contents` with other fields, and other text if there is some. What stays the
/// same is left as the user wrote it, with their comments.
pub fn change<T: Fields>(
    name: &str,
    contents: &str,
    mut fields: T,
    text: Option<&str>,
) -> Result<String> {
    let (mut before, old_text) = read::<T>(name, contents)?;
    let old_fields = split(contents)?.fields;
    *fields.name() = before.name().clone();
    let text = match text {
        Some(text) if text.trim() != old_text.trim() => with_line_end(text),
        _ => old_text.to_owned(),
    };
    if fields == before {
        return Ok(if text == old_text {
            contents.to_owned()
        } else {
            join(old_fields, &text)
        });
    }
    let changed = change_fields(old_fields, &before, &fields)?;
    // YAML can be written in ways that can't be changed line by line.
    let is_right = parse::<T>(&changed).is_ok_and(|changed| changed == fields);
    let changed = if is_right {
        changed
    } else {
        serde_yaml_ng::to_string(&fields).context("writing the fields")?
    };
    Ok(join(&changed, &text))
}

fn split(contents: &str) -> Result<Parts<'_>> {
    let contents = contents.strip_prefix('\u{feff}').unwrap_or(contents);
    let mut lines = contents.split_inclusive('\n');
    let first = lines.next().unwrap_or_default();
    if first.trim_end() != "---" {
        bail!("it has to start with a line `---`, then its fields, then another line `---`");
    }
    let mut end = first.len();
    for line in lines {
        if line.trim_end() == "---" {
            return Ok(Parts {
                fields: &contents[first.len()..end],
                text: &contents[end + line.len()..],
            });
        }
        end += line.len();
    }
    bail!("its fields never end: put a line `---` after them")
}

fn join(fields: &str, text: &str) -> String {
    format!("---\n{fields}---\n{text}")
}

fn with_line_end(text: &str) -> String {
    match text.trim() {
        "" => String::new(),
        text => format!("{text}\n"),
    }
}

fn parse<T: DeserializeOwned>(fields: &str) -> Result<T> {
    if fields.trim().is_empty() {
        return Ok(serde_yaml_ng::from_str("{}")?);
    }
    // The empty line stands for the `---`, so that a problem names the line of the
    // file.
    Ok(serde_yaml_ng::from_str(&format!("\n{fields}"))?)
}

fn change_fields<T: Serialize>(lines: &str, before: &T, after: &T) -> Result<String> {
    let before = mapping(before)?;
    let mut after = mapping(after)?;
    let mut changed = String::new();
    let mut is_kept = true;
    for line in lines.split_inclusive('\n') {
        if line.starts_with('#') {
            changed.push_str(line);
            continue;
        }
        let begins_field = !line.starts_with([' ', '\t', '-', '\r', '\n']);
        if begins_field && let Some((key, _)) = line.split_once(':') {
            let key = key.trim().trim_matches(['"', '\'']);
            let value = after.shift_remove(key);
            is_kept = value.as_ref() == before.get(key);
            if !is_kept && let Some(value) = value {
                changed.push_str(&field(key.into(), value)?);
            }
        }
        if is_kept {
            changed.push_str(line);
        }
    }
    for (key, value) in after {
        changed.push_str(&field(key, value)?);
    }
    Ok(changed)
}

fn field(key: Value, value: Value) -> Result<String> {
    Ok(serde_yaml_ng::to_string(&Mapping::from_iter([(
        key, value,
    )]))?)
}

fn mapping(fields: &impl Serialize) -> Result<Mapping> {
    serde_yaml_ng::from_value(serde_yaml_ng::to_value(fields)?).context("reading the fields")
}
