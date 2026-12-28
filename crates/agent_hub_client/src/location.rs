use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use anyhow::{Context as _, Result, bail};
use util::command::{Child, Stdio, new_command};

use crate::client::{HubClient, HubEvents, Rejected};
use crate::project::fnv1a_64;
use crate::protocol::ClientKind;

const START_TIMEOUT: Duration = Duration::from_secs(10);
const RETRY_INTERVAL: Duration = Duration::from_millis(25);
/// Moves everything, for tests and for running a second set of agents.
const DIRECTORY_VARIABLE: &str = "INTENDO_AGENTS_DIR";

#[derive(Debug)]
pub struct CannotSave(pub PathBuf);

impl CannotSave {
    pub const EXIT_CODE: i32 = 73;
}

impl std::fmt::Display for CannotSave {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            formatter,
            "opening the plans and requests in {}",
            self.0.display()
        )
    }
}

impl std::error::Error for CannotSave {}

/// Where a hub keeps its files. There is one hub for each running Herdr.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HubLocation {
    directory: PathBuf,
    herdr_socket: PathBuf,
}

impl HubLocation {
    /// The hub of the Herdr behind `herdr_socket`.
    pub fn for_herdr(herdr_socket: PathBuf) -> Result<Self> {
        let base = base_directory(
            std::env::var_os(DIRECTORY_VARIABLE).as_deref(),
            std::env::var_os("XDG_DATA_HOME").as_deref(),
            std::env::home_dir().as_deref(),
        )
        .context("there is no home folder to keep the hub's files in")?;
        Ok(Self::new(&base, herdr_socket))
    }

    pub fn new(base: &Path, herdr_socket: PathBuf) -> Self {
        let key = fnv1a_64(herdr_socket.as_os_str().as_encoded_bytes());
        Self {
            directory: base.join(format!("hub-{key:016x}")),
            herdr_socket,
        }
    }

    /// The hub with its files in `directory`, as it was told when it was started.
    pub fn at(directory: PathBuf, herdr_socket: PathBuf) -> Self {
        Self {
            directory,
            herdr_socket,
        }
    }

    pub fn directory(&self) -> &Path {
        &self.directory
    }

    pub fn herdr_socket(&self) -> &Path {
        &self.herdr_socket
    }

    /// What has to be set for the tools of an agent to find this hub. Herdr gives
    /// programs its own environment, which may name another folder or none.
    pub fn environment(&self) -> Option<(&'static str, &Path)> {
        Some((DIRECTORY_VARIABLE, self.directory.parent()?))
    }

    pub fn socket(&self) -> PathBuf {
        self.directory.join("hub.sock")
    }

    /// Held by the hub that is running, so there is never a second one.
    pub fn lock(&self) -> PathBuf {
        self.directory.join("hub.lock")
    }

    pub fn database(&self) -> PathBuf {
        self.directory.join("hub.db")
    }

    pub fn log(&self) -> PathBuf {
        self.directory.join("hub.log")
    }

    /// Connects to the hub, starting `program` as one if none is running. Blocks
    /// for as long as that takes.
    pub fn connect_or_start(
        &self,
        program: &Path,
        client: &ClientKind,
    ) -> Result<(HubClient, HubEvents)> {
        let deadline = Instant::now() + START_TIMEOUT;
        let mut started: Option<Child> = None;
        loop {
            let error = match HubClient::connect(&self.socket(), client) {
                Ok(connected) => return Ok(connected),
                Err(error) => error,
            };
            match error.downcast_ref::<Rejected>() {
                Some(Rejected::HubIsNewer) => return Err(error),
                // It exits by itself, and the next attempt starts the new one.
                Some(Rejected::HubIsReplaced) => started = None,
                None => match &mut started {
                    None => started = Some(self.start(program)?),
                    Some(child) => {
                        if let Some(status) = child.try_status()?
                            && status.code() == Some(CannotSave::EXIT_CODE)
                        {
                            bail!(
                                "Nothing started because Intendo couldn't save plans and requests in {}.",
                                self.database().display()
                            );
                        }
                    }
                },
            }
            if Instant::now() >= deadline {
                return Err(error.context("the agents' hub did not start"));
            }
            std::thread::sleep(RETRY_INTERVAL);
        }
    }

    fn start(&self, program: &Path) -> Result<Child> {
        if !program.is_file() {
            bail!("{} is missing", program.display());
        }
        let mut command = new_command(program);
        command
            .arg("hub")
            .arg("--herdr-socket")
            .arg(&self.herdr_socket)
            .arg("--directory")
            .arg(&self.directory)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        // Herdr ends whatever carries the marks of a terminal along with it, and
        // the hub outlives the agent whose tools happened to start it.
        for (name, _) in std::env::vars_os() {
            if name.as_encoded_bytes().starts_with(b"HC_") {
                command.env_remove(name);
            }
        }
        command
            .spawn()
            .with_context(|| format!("starting {}", program.display()))
    }
}

fn base_directory(
    chosen: Option<&OsStr>,
    data_home: Option<&OsStr>,
    home: Option<&Path>,
) -> Option<PathBuf> {
    let set = |value: Option<&OsStr>| value.filter(|value| !value.is_empty()).map(PathBuf::from);
    set(chosen)
        .or_else(|| set(data_home).map(|data| data.join("intendo-agents")))
        .or_else(|| {
            set(home.map(Path::as_os_str)).map(|home| home.join(".local/share/intendo-agents"))
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn a_storage_failure_reaches_whoever_started_the_agents() {
        use std::os::unix::fs::PermissionsExt as _;
        let directory = tempfile::tempdir().unwrap();
        let location = HubLocation::new(directory.path(), directory.path().join("terminal.sock"));
        let program = directory.path().join("agents");
        std::fs::write(
            &program,
            format!("#!/bin/sh\nexit {}\n", CannotSave::EXIT_CODE),
        )
        .unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o700)).unwrap();
        let error = location
            .connect_or_start(&program, &ClientKind::Editor)
            .err()
            .unwrap();
        assert!(
            error
                .to_string()
                .contains("Nothing started because Intendo couldn't save plans and requests")
        );
    }

    #[test]
    fn the_base_folder_can_be_moved() {
        let [chosen, data, home] = ["/chosen", "/data", "/home"];
        let base = |chosen: &str, data: &str| {
            base_directory(
                Some(OsStr::new(chosen)),
                Some(OsStr::new(data)),
                Some(Path::new(home)),
            )
        };
        assert_eq!(base(chosen, data), Some(PathBuf::from("/chosen")));
        assert_eq!(base("", data), Some(PathBuf::from("/data/intendo-agents")));
        assert_eq!(
            base("", ""),
            Some(PathBuf::from("/home/.local/share/intendo-agents"))
        );
        assert_eq!(base_directory(None, None, None), None);
    }

    #[test]
    fn every_herdr_has_its_own_hub() {
        let base = Path::new("/data");
        let first = HubLocation::new(base, "/run/default.sock".into());
        assert_eq!(first, HubLocation::new(base, "/run/default.sock".into()));
        assert_ne!(
            first.socket(),
            HubLocation::new(base, "/run/other.sock".into()).socket()
        );
    }
}
