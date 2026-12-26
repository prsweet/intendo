//! Which folder below `projects` belongs to which project. A git repository knows
//! the name of its folder itself, so that it can be moved. For others the folder
//! knows where the project is.

use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

use anyhow::{Context as _, Result, bail};
use serde::Deserialize;
use smol::block_on;
use toml_edit::DocumentMut;
use util::command::new_command;

use crate::disk::{self, file_name, free_name};

const GIT_KEY: &str = "intendo.project";

/// `project.toml`.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Settings {
    folder: PathBuf,
    pub setup: Option<String>,
    pub run: Option<String>,
}

pub fn read_settings(files: &Path) -> Result<Option<Settings>> {
    let path = settings_path(files);
    disk::read_if_there(&path)?
        .map(|contents| {
            toml::from_str(&contents)
                .with_context(|| format!("{} can't be read as it is", path.display()))
        })
        .transpose()
}

/// Where the files of the project at `root` are, or will be once there are some.
pub fn find(projects: &Path, root: &Path) -> Result<PathBuf> {
    if let Some(id) = git_id(root)? {
        let files = projects.join(&id);
        let Some(settings) = read_settings(&files)? else {
            return Ok(files);
        };
        if settings.folder == root {
            return Ok(files);
        }
        let is_copy = git_id(&settings.folder)?.as_ref() == Some(&id);
        if !is_copy {
            follow_move(&files, root)?;
            return Ok(files);
        }
    }
    for name in disk::names_in(projects)? {
        let files = projects.join(name);
        if read_settings(&files)?.is_some_and(|settings| settings.folder == root) {
            return Ok(files);
        }
    }
    let name = root.file_name().unwrap_or_default().to_string_lossy();
    let name = file_name(&name).unwrap_or_else(|| "project".into());
    let is_taken = |name: &str| settings_path(&projects.join(name)).exists();
    Ok(projects.join(free_name(&name, is_taken)))
}

/// Makes `files` the project's own, before something is kept there.
pub fn claim(files: &Path, root: &Path) -> Result<()> {
    // Branches that start at once all want this, and git lets only one write.
    static CLAIMING: Mutex<()> = Mutex::new(());
    let _turn = CLAIMING.lock().unwrap_or_else(PoisonError::into_inner);

    if read_settings(files)?.is_none() {
        let folder = toml_edit::value(as_text(root)?);
        let written = disk::write_new(
            &settings_path(files),
            &format!(
                "# Where the project is. Intendo keeps this up to date.\n\
                 folder = {folder}\n\n\
                 # A command that every new folder of a branch needs, such as:\n\
                 # setup = \"npm ci\"\n\n\
                 # What the button Run starts in the folder of a branch, such as:\n\
                 # run = \"npm run dev\"\n"
            ),
        );
        // Another program may have written it just now.
        if let Err(error) = written
            && read_settings(files)?.is_none()
        {
            return Err(error);
        }
    }
    if let Some(settings) = read_settings(files)?
        && settings.folder != root
    {
        bail!(
            "{} belongs to the project in {} by now",
            files.display(),
            settings.folder.display()
        );
    }
    let id = files.file_name().and_then(|name| name.to_str());
    let id = id.context("the folder of the project has no name")?;
    if is_git(root) && git_id(root)?.as_deref() != Some(id) {
        let output = git_config(root, &[GIT_KEY, id])?;
        if !output.status.success() {
            bail!(
                "git can't remember the project in {}: {}",
                root.display(),
                String::from_utf8_lossy(&output.stderr).trim()
            );
        }
    }
    Ok(())
}

fn follow_move(files: &Path, root: &Path) -> Result<()> {
    set(files, "folder", as_text(root)?)
}

/// Leaves everything else in the file as the user wrote it.
pub fn set(files: &Path, name: &str, value: &str) -> Result<()> {
    let path = settings_path(files);
    let contents = std::fs::read_to_string(&path)?;
    let mut settings = contents.parse::<DocumentMut>()?;
    settings.insert(name, toml_edit::value(value));
    disk::write(&path, &settings.to_string())
}

fn settings_path(files: &Path) -> PathBuf {
    files.join("project.toml")
}

fn as_text(root: &Path) -> Result<&str> {
    root.to_str()
        .with_context(|| format!("{} can't be written down as text", root.display()))
}

fn is_git(root: &Path) -> bool {
    root.join(".git").exists()
}

fn git_id(root: &Path) -> Result<Option<String>> {
    if !is_git(root) {
        return Ok(None);
    }
    let output = git_config(root, &["--get", GIT_KEY])?;
    match output.status.code() {
        Some(0) => {
            let id = String::from_utf8_lossy(&output.stdout).trim().to_owned();
            // It could have been written by anybody, and becomes a path.
            Ok((file_name(&id).as_ref() == Some(&id)).then_some(id))
        }
        Some(1) => Ok(None),
        _ => bail!(
            "git can't read the settings of {}: {}",
            root.display(),
            String::from_utf8_lossy(&output.stderr).trim()
        ),
    }
}

fn git_config(root: &Path, arguments: &[&str]) -> Result<std::process::Output> {
    let mut command = new_command("git");
    command
        .current_dir(root)
        .args(["config", "--local"])
        .args(arguments)
        // Set by a git hook, if one of those started us, about another repository.
        .env_remove("GIT_DIR");
    block_on(command.output()).context("running git")
}
