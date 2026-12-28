use std::fs::File;
use std::hash::{DefaultHasher, Hash as _, Hasher as _};
use std::io::{Read as _, Seek as _, Write as _};
use std::os::unix::fs::{MetadataExt as _, OpenOptionsExt as _};
use std::path::Path;

use anyhow::{Context as _, Result};
use rustix::fs::OFlags;
use rustix::process::{geteuid, getppid, test_kill_process};
use serde::{Deserialize, Serialize};
use sysinfo::{Pid, ProcessRefreshKind, ProcessStatus, ProcessesToUpdate, System, UpdateKind};

#[derive(Serialize, Deserialize, PartialEq, Eq)]
struct Owner {
    pid: u32,
    started: u64,
}

struct Process {
    started: u64,
    is_zombie: bool,
    shell_parent: Option<u32>,
}

impl Owner {
    fn is_alive(&self) -> Result<bool> {
        if let Some(previous) = process(self.pid) {
            return Ok(!previous.is_zombie && previous.started == self.started);
        }
        // A failed lookup alone does not mean the chat has gone.
        let pid = rustix::process::Pid::from_raw(i32::try_from(self.pid)?)
            .context("invalid terminal owner")?;
        match test_kill_process(pid) {
            Err(rustix::io::Errno::SRCH) => Ok(false),
            Ok(()) => anyhow::bail!("could not read the start time of process {}", self.pid),
            Err(error) => Err(error).context("checking whether the terminal owner exited"),
        }
    }
}

pub(crate) fn owns_terminal(terminal: &str) -> bool {
    check_owner(terminal).unwrap_or_else(|error| {
        log::warn!("checking the owner of terminal {terminal}: {error:#}");
        true
    })
}

fn check_owner(terminal: &str) -> Result<bool> {
    let socket = hc_client::default_socket_path().context("Herdr has no socket path")?;
    let mut key = DefaultHasher::new();
    (socket, terminal).hash(&mut key);
    // A nested shell can have a different TMPDIR, and locked agents cannot write
    // in the hub's directory.
    let path = Path::new("/tmp").join(format!("intendo-tools-{:016x}.lock", key.finish()));
    claim(&path, geteuid().as_raw())
}

fn launcher() -> Result<Owner> {
    let parent = getppid().context("finding who started the tools")?;
    let mut pid = parent.as_raw_pid() as u32;
    loop {
        let process = process(pid).context("finding when the chat started")?;
        if let Some(launcher) = process.shell_parent {
            pid = launcher;
        } else {
            return Ok(Owner {
                pid,
                started: process.started,
            });
        }
    }
}

// A CLI can start several servers at once, or none for a while during a restart.
// Only the decision about which process owns the terminal has to be exclusive.
fn claim(path: &Path, user: u32) -> Result<bool> {
    let mut file = File::options()
        .mode(0o600)
        .custom_flags((OFlags::NOFOLLOW | OFlags::NONBLOCK).bits() as i32)
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(path)
        .with_context(|| format!("opening {}", path.display()))?;
    let metadata = file.metadata()?;
    if metadata.uid() != user || !metadata.is_file() || metadata.nlink() != 1 {
        log::warn!("{} is not our lock file", path.display());
        return Ok(true);
    }
    let current = launcher()?;
    file.lock().context("locking the terminal owner")?;
    let mut saved = Vec::new();
    file.read_to_end(&mut saved)?;
    if !saved.is_empty() {
        match serde_json::from_slice::<Owner>(&saved) {
            Ok(owner) if owner == current => return Ok(true),
            Ok(owner) if owner.is_alive()? => return Ok(false),
            Ok(_) => {}
            Err(error) => log::warn!("reading the owner in {}: {error}", path.display()),
        }
    }
    file.rewind()?;
    file.set_len(0)?;
    file.write_all(&serde_json::to_vec(&current)?)?;
    Ok(true)
}

// A shell that stays to run a command after the tools is different on each
// launch. A shell running a script can itself be the long-lived caller.
fn is_shell_command(name: &str, option: Option<&str>) -> bool {
    matches!(name, "sh" | "bash" | "dash" | "zsh" | "ksh" | "fish")
        && option
            .and_then(|it| it.strip_prefix('-'))
            .is_some_and(|flags| !flags.starts_with('-') && flags.contains('c'))
}

fn process(pid: u32) -> Option<Process> {
    let pid = Pid::from_u32(pid);
    let mut system = System::new();
    system.refresh_processes_specifics(
        ProcessesToUpdate::Some(&[pid]),
        true,
        ProcessRefreshKind::nothing().with_cmd(UpdateKind::Always),
    );
    let process = system.process(pid)?;
    if process.start_time() == 0 {
        return None;
    }
    let option = process.cmd().get(1).and_then(|it| it.to_str());
    let wrapper = is_shell_command(&process.name().to_string_lossy(), option);
    Some(Process {
        started: process.start_time(),
        is_zombie: process.status() == ProcessStatus::Zombie,
        shell_parent: if wrapper {
            Some(process.parent()?.as_u32())
        } else {
            None
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_broken_owner_record_is_replaced_by_the_chat_starting_its_tools() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("owner");
        for broken in [b"{\"pid\":".as_slice(), b"\xff", b""] {
            std::fs::write(&path, broken).unwrap();
            assert!(claim(&path, geteuid().as_raw()).unwrap());
            let saved: Owner = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
            assert!(saved == launcher().unwrap());
        }
    }

    #[test]
    fn a_reused_pid_does_not_keep_the_previous_chats_terminal() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("owner");
        let previous = Owner {
            pid: std::process::id(),
            started: 0,
        };
        std::fs::write(&path, serde_json::to_vec(&previous).unwrap()).unwrap();
        assert!(claim(&path, geteuid().as_raw()).unwrap());
        let saved: Owner = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
        assert!(saved == launcher().unwrap());
    }

    #[test]
    fn another_users_file_is_ignored_and_untouched() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("owner");
        std::fs::write(&path, "not ours").unwrap();
        let other_user = geteuid().as_raw().wrapping_add(1);
        assert!(claim(&path, other_user).unwrap());
        assert_eq!(std::fs::read_to_string(path).unwrap(), "not ours");
    }
}
