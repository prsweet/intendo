//! The agents that were saved as templates of Herdr, before there was a folder of
//! our own.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};

use agent_launch::known_agents;
use anyhow::Result;
use util::shell::ShellKind;

use crate::disk::{self, file_name, free_name};
use crate::{AgentFile, Program};

/// Where Herdr keeps them. `None` if it is not known where the user's folder is.
pub fn herdr_templates() -> Option<PathBuf> {
    templates_dir_from_env(
        std::env::var_os("XDG_CONFIG_HOME").as_deref(),
        std::env::home_dir().as_deref(),
        std::env::var_os("APPDATA").as_deref(),
        std::env::var_os("USERPROFILE").as_deref(),
        cfg!(windows),
    )
}

fn templates_dir_from_env(
    xdg_config_home: Option<&OsStr>,
    home: Option<&Path>,
    appdata: Option<&OsStr>,
    userprofile: Option<&OsStr>,
    is_windows: bool,
) -> Option<PathBuf> {
    let config_home = xdg_config_home
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            if is_windows {
                appdata
                    .filter(|value| !value.is_empty())
                    .map(PathBuf::from)
                    .or_else(|| {
                        userprofile
                            .filter(|value| !value.is_empty())
                            .map(|profile| PathBuf::from(profile).join("AppData").join("Roaming"))
                    })
            } else {
                home.filter(|path| !path.as_os_str().is_empty())
                    .map(|path| path.join(".config"))
            }
        })?;
    Some(config_home.join("herdr-core").join("templates"))
}

pub struct Template {
    pub agent: AgentFile,
    /// The only project that it is for.
    pub project: Option<PathBuf>,
}

/// Those that can be read, each with a name of its own.
pub fn read_all(folder: &Path) -> Result<Vec<Template>> {
    let mut templates = Vec::<Template>::new();
    let mut names = disk::names_in(folder)?;
    names.sort();
    for file in names {
        let Some(name) = file.strip_suffix(".md") else {
            continue;
        };
        let contents = disk::read_if_there(&folder.join(&file))?.unwrap_or_default();
        let name = file_name(name).map(|name| {
            free_name(&name, |name| {
                templates.iter().any(|other| other.agent.name == name)
            })
        });
        match name.and_then(|name| read(name, &contents)) {
            Some(template) => templates.push(template),
            None => log::warn!("{file} in {} is not a template", folder.display()),
        }
    }
    Ok(templates)
}

/// Its fields look like YAML, but each is one line that is taken as it is.
fn read(name: String, contents: &str) -> Option<Template> {
    let contents = contents.replace("\r\n", "\n");
    let (fields, text) = contents.strip_prefix("---\n")?.split_once("\n---")?;
    let field = |wanted: &str| {
        fields.lines().find_map(|line| {
            let (key, value) = line.split_once(':')?;
            let value = value.trim_start();
            (key.trim() == wanted && !value.is_empty()).then_some(value)
        })
    };
    let project = field("intendo-project").map(PathBuf::from);
    Some(Template {
        agent: AgentFile {
            name,
            description: field("description").unwrap_or_default().trim().to_owned(),
            program: program(field("command")?.trim()),
            instructions: text.trim().to_owned(),
            for_all_projects: project.is_none(),
        },
        project,
    })
}

/// A command with anything else in it stays a command, so that nothing of it is
/// lost.
fn program(command: &str) -> Program {
    let words = ShellKind::Posix.split(command).unwrap_or_default();
    let words = words.iter().map(String::as_str).collect::<Vec<_>>();
    let known = match words[..] {
        [program] => Some((program, None)),
        [program, "--model", model] => Some((program, Some(model))),
        [program, argument] => argument
            .strip_prefix("--model=")
            .map(|model| (program, Some(model))),
        _ => None,
    };
    known
        .and_then(|(program, model)| {
            let cli = known_agents().iter().find(|cli| cli.program == program)?;
            Some(Program::Cli {
                id: cli.id.to_owned(),
                model: model.map(str::to_owned),
                effort: None,
            })
        })
        .unwrap_or_else(|| Program::Command(command.to_owned()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn templates_are_where_herdr_looks_for_them() {
        assert_eq!(
            templates_dir_from_env(
                Some(OsStr::new("/xdg")),
                Some(Path::new("/home/u")),
                Some(OsStr::new(r"C:\AppData")),
                Some(OsStr::new(r"C:\Users\u")),
                false,
            ),
            Some(PathBuf::from("/xdg/herdr-core/templates"))
        );
        assert_eq!(
            templates_dir_from_env(
                Some(OsStr::new("")),
                Some(Path::new("/home/u")),
                None,
                None,
                false,
            ),
            Some(PathBuf::from("/home/u/.config/herdr-core/templates"))
        );
        assert_eq!(
            templates_dir_from_env(
                Some(OsStr::new("C:/xdg")),
                None,
                Some(OsStr::new(r"C:\AppData")),
                Some(OsStr::new(r"C:\Users\u")),
                true,
            ),
            Some(PathBuf::from("C:/xdg").join("herdr-core").join("templates"))
        );
        assert_eq!(
            templates_dir_from_env(
                None,
                None,
                Some(OsStr::new(r"C:\AppData\Roaming")),
                Some(OsStr::new(r"C:\Users\u")),
                true,
            ),
            Some(
                PathBuf::from(r"C:\AppData\Roaming")
                    .join("herdr-core")
                    .join("templates")
            )
        );
        assert_eq!(
            templates_dir_from_env(
                None,
                None,
                Some(OsStr::new("")),
                Some(OsStr::new(r"C:\Users\u")),
                true,
            ),
            Some(
                PathBuf::from(r"C:\Users\u")
                    .join("AppData")
                    .join("Roaming")
                    .join("herdr-core")
                    .join("templates")
            )
        );
        assert_eq!(templates_dir_from_env(None, None, None, None, false), None);
        assert_eq!(templates_dir_from_env(None, None, None, None, true), None);
    }
}
