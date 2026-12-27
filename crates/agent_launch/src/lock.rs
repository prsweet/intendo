//! Keeps an agent from writing where its role may not, whatever its CLI lets it do. The
//! system holds the whole program to it, with everything that it starts.
//!
//! There can't be one inside another, so a CLI that has a sandbox of its own keeps that.

use std::path::Path;

use anyhow::{Result, bail};

use crate::shell::command_line;
use crate::start::{git_directories, path_text, real};
use crate::{Assignment, Start};

const PROGRAM: &str = "/usr/bin/sandbox-exec";
const RULES_FILE: &str = "lock.sb";
/// Where programs keep what is theirs in the home folder of the user, besides the hidden
/// ones. Without these no build would work.
const FOR_PROGRAMS: [&str; 2] = ["Library", "go"];

/// Only macOS has one that needs nothing installed.
pub(crate) fn is_available() -> bool {
    cfg!(target_os = "macos")
}

pub(crate) fn put_on(start: &mut Start, assignment: &Assignment) -> Result<()> {
    let path = assignment.session.join(RULES_FILE);
    let lock = command_line([PROGRAM, "-f", &path_text(&path)?]);
    start.line = format!("{lock} {}", start.line);
    start.files.push((path, rules(assignment)?));
    Ok(())
}

/// The last rule that fits a file counts.
fn rules(assignment: &Assignment) -> Result<String> {
    let home = real(assignment.home);
    let mut rules = vec![
        "(version 1)".to_owned(),
        "(allow default)".to_owned(),
        format!("(deny file-write* {})", inside(&home)?),
        format!("(allow file-write* {}", hidden_in(&home)?),
    ];
    for folder in FOR_PROGRAMS {
        rules.push(format!("  {}", inside(&home.join(folder))?));
    }
    rules.push(")".to_owned());

    let mut kept = vec![real(assignment.project)];
    kept.extend(assignment.kept.iter().map(|folder| real(folder)));
    // The one that all worktrees share can be anywhere.
    kept.extend(git_directories(assignment.folder));
    for folder in kept {
        rules.push(format!("(deny file-write* {})", inside(&folder)?));
    }
    let may_write = assignment.role.is_none_or(|role| role.may_change_files());
    if may_write {
        let folder = real(assignment.folder);
        rules.push(format!("(allow file-write* {})", inside(&folder)?));
        // It says where git keeps what belongs to this folder.
        let git = folder.join(".git");
        if git.is_file() {
            rules.push(format!("(deny file-write* (literal {}))", text(&git)?));
        }
    }
    Ok(rules.join("\n"))
}

fn inside(folder: &Path) -> Result<String> {
    Ok(format!("(subpath {})", text(folder)?))
}

/// Everything in `folder` whose name begins with a dot, and what is in there.
fn hidden_in(folder: &Path) -> Result<String> {
    let folder = path_text(folder)?;
    let mut pattern = String::new();
    for character in folder.chars() {
        match character {
            // A pattern has no way to write it.
            '"' => bail!("the home folder has a quote in its name"),
            '/' | '_' | '-' | ' ' => pattern.push(character),
            _ if character.is_alphanumeric() => pattern.push(character),
            _ => pattern.extend(['\\', character]),
        }
    }
    Ok(format!("(regex #\"^{pattern}/\\.\")"))
}

fn text(path: &Path) -> Result<String> {
    let path = path_text(path)?;
    Ok(format!(
        "\"{}\"",
        path.replace('\\', "\\\\").replace('"', "\\\"")
    ))
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use std::collections::BTreeMap;
    use std::path::PathBuf;

    use agent_hub_client::Role;
    use util::command::new_command;

    use super::*;
    use crate::{ToolServer, known_agents};

    /// A home folder with a project, its git directory and the folders of two agents.
    struct World {
        root: tempfile::TempDir,
    }

    impl World {
        fn new() -> Self {
            let root = tempfile::tempdir().expect("a folder");
            let world = Self { root };
            for folder in [
                "me.b/code/shop/.git/worktrees/one",
                "me.b/code/notes",
                "me.b/.intendo/trees/one",
                "me.b/.intendo/trees/two",
                "me.b/.cache",
                "me.b/Library",
                "mexb",
                "elsewhere",
                "session",
            ] {
                std::fs::create_dir_all(world.at(folder)).expect(folder);
            }
            let own = world.at("me.b/code/shop/.git/worktrees/one");
            let entry = format!("gitdir: {}\n", own.display());
            std::fs::write(world.at("me.b/.intendo/trees/one/.git"), entry).expect("its .git");
            std::fs::write(own.join("commondir"), "../..\n").expect("its commondir");
            world
        }

        fn at(&self, path: &str) -> PathBuf {
            self.root.path().join(path)
        }

        /// Which of these an agent in `folder` can write a file into.
        fn can_write<'a>(&self, role: Role, folder: &str, into: &[&'a str]) -> Vec<&'a str> {
            let tools = ToolServer {
                program: PathBuf::from("/app/intendo-agents"),
                environment: BTreeMap::new(),
            };
            let session = self.at("session");
            let mut start = Start {
                line: String::new(),
                files: Vec::new(),
                has_message: false,
            };
            put_on(
                &mut start,
                &Assignment {
                    cli: &known_agents()[0],
                    model: None,
                    effort: None,
                    role: Some(role),
                    instructions: "",
                    message: None,
                    folder: &self.at(folder),
                    project: &self.at("me.b/code/shop"),
                    worktrees: None,
                    session: &session,
                    conversation: "",
                    goes_on_with: None,
                    home: &self.at("me.b"),
                    kept: &[self.at("me.b/.intendo")],
                    tools: &tools,
                },
            )
            .expect("a lock");
            for (path, content) in &start.files {
                std::fs::write(path, content).expect("its rules");
            }
            into.iter()
                .copied()
                .filter(|place| {
                    let file = self.at(place).join("new");
                    // As something that the agent starts.
                    let line = format!(
                        "{} /bin/sh -c 'echo x > \"$0\"' {}",
                        start.line,
                        file.display()
                    );
                    let mut shell = new_command("/bin/sh");
                    shell.args(["-c", &line]);
                    let output = smol::block_on(shell.output()).expect("a shell");
                    let said = String::from_utf8_lossy(&output.stderr);
                    assert!(!said.contains("sandbox-exec"), "{said}");
                    std::fs::remove_file(&file).is_ok()
                })
                .collect()
        }
    }

    const EVERYWHERE: [&str; 10] = [
        "me.b/code/shop",
        "me.b/code/shop/.git",
        "me.b/code/shop/.git/worktrees/one",
        "me.b/code/notes",
        "me.b/.intendo",
        "me.b/.intendo/trees/one",
        "me.b/.intendo/trees/two",
        "me.b/.cache",
        "me.b/Library",
        "elsewhere",
    ];

    #[test]
    fn a_writer_writes_only_in_its_own_folder() {
        let world = World::new();
        let folder = "me.b/.intendo/trees/one";
        assert_eq!(
            world.can_write(Role::Writer, folder, &EVERYWHERE),
            [folder, "me.b/.cache", "me.b/Library", "elsewhere"]
        );
    }

    #[test]
    fn whoever_only_reads_writes_nowhere_in_a_project() {
        let world = World::new();
        for (role, folder) in [
            (Role::ProjectManager, "me.b/code/shop"),
            (Role::BranchManager, "me.b/.intendo/trees/one"),
            (Role::Reader, "me.b/.intendo/trees/one"),
        ] {
            assert_eq!(
                world.can_write(role, folder, &EVERYWHERE),
                ["me.b/.cache", "me.b/Library", "elsewhere"],
                "{role:?}"
            );
        }
    }
}
