//! Which command line agents are installed, what each can be started for, its models
//! and how much of the user's limits is left. Asking a CLI takes a while, so the models
//! are remembered. What was left some time ago says nothing, so that is not.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::os::unix::fs::MetadataExt as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;
#[cfg(target_os = "macos")]
use std::time::{Duration, Instant};

use agent_hub_client::{Account, InstalledCli, Model, Role};
use agent_launch::{AgentCli, Offer};
use anyhow::{Context as _, Result};

const MODELS_FILE: &str = "models.json";

#[derive(Debug, PartialEq, Eq)]
pub struct Program {
    pub cli: AgentCli,
    file: PathBuf,
    device: u64,
    inode: u64,
    changed: (i64, i64),
    size: u64,
}

pub struct Scan {
    pub path: OsString,
    pub programs: Vec<Arc<Program>>,
}

impl Scan {
    fn on(path: OsString) -> Self {
        let programs = agent_launch::installed_programs(&path)
            .into_iter()
            .filter_map(|(cli, file)| {
                let metadata = file.metadata().ok()?;
                Some(Arc::new(Program {
                    cli,
                    file,
                    device: metadata.dev(),
                    inode: metadata.ino(),
                    changed: (metadata.mtime(), metadata.mtime_nsec()),
                    size: metadata.len(),
                }))
            })
            .collect();
        Self { path, programs }
    }
}

// The Dock launch reads the login environment just once. An installer can put
// its folder in the shell's startup files after both Intendo and Herdr started.
#[cfg(target_os = "macos")]
async fn login_path() -> Result<OsString> {
    let mut shell = util::command::new_std_command(util::get_system_shell());
    shell
        .current_dir(std::env::home_dir().context("finding the home folder")?)
        .args([
            "-l",
            "-i",
            "-c",
            "/usr/bin/printf '\\n'; exec /usr/bin/printenv PATH",
        ]);
    // The hub can still have a controlling terminal if its own setsid failed.
    util::set_pre_exec_to_start_new_session(&mut shell);
    let mut shell = smol::process::Command::from(shell);
    shell.stdin(std::process::Stdio::null()).kill_on_drop(true);
    let too_long = async {
        #[expect(clippy::disallowed_methods, reason = "the hub has no GPUI executor")]
        smol::Timer::after(Duration::from_secs(3)).await;
        Err(std::io::ErrorKind::TimedOut.into())
    };
    let output = smol::future::race(shell.output(), too_long).await?;
    anyhow::ensure!(output.status.success(), "the login shell failed");
    let text = std::str::from_utf8(&output.stdout)?;
    let path = text
        .lines()
        .next_back()
        .filter(|line| !line.is_empty())
        .context("the login shell gave no PATH")?;
    Ok(path.into())
}

pub struct Clis {
    pub installed: Scan,
    #[cfg(target_os = "macos")]
    last_login_attempt: Option<Instant>,
    models: BTreeMap<String, Vec<Model>>,
    accounts: BTreeMap<String, Account>,
}

impl Clis {
    pub fn find(directory: &Path) -> Self {
        let search_path = std::env::var_os("PATH").unwrap_or_default();
        let models = std::fs::read_to_string(directory.join(MODELS_FILE))
            .ok()
            .and_then(|text| {
                serde_json::from_str(&text)
                    .inspect_err(|error| log::warn!("reading the remembered models: {error}"))
                    .ok()
            });
        Self {
            installed: Scan::on(search_path),
            #[cfg(target_os = "macos")]
            last_login_attempt: None,
            models: models.unwrap_or_default(),
            accounts: BTreeMap::new(),
        }
    }

    pub fn scan(&mut self) -> impl Future<Output = Scan> + use<> {
        let path = self.installed.path.clone();
        #[cfg(target_os = "macos")]
        let login = self
            .last_login_attempt
            .is_none_or(|last| last.elapsed() >= Duration::from_secs(60))
            .then(|| {
                self.last_login_attempt = Some(Instant::now());
                login_path()
            });
        async move {
            #[cfg(target_os = "macos")]
            let path = match login {
                Some(login) => login.await.unwrap_or_else(|error| {
                    log::warn!("keeping the last search path for agents: {error:#}");
                    path
                }),
                None => path,
            };
            smol::unblock(move || Scan::on(path)).await
        }
    }

    /// Keep the same handle for pending answers only while the program stays installed.
    pub fn replace(&mut self, mut found: Scan) -> Vec<Arc<Program>> {
        let mut changed = Vec::new();
        for program in &mut found.programs {
            if let Some(previous) = self
                .installed
                .programs
                .iter()
                .find(|old| old.as_ref() == program.as_ref())
            {
                *program = previous.clone();
            } else {
                self.models.remove(program.cli.id);
                changed.push(program.clone());
            }
        }
        for previous in &self.installed.programs {
            if !found.programs.contains(previous) {
                self.accounts.remove(previous.cli.id);
            }
        }
        self.installed = found;
        changed
    }

    pub fn list(&self) -> Vec<InstalledCli> {
        self.installed
            .programs
            .iter()
            .map(|program| &program.cli)
            .map(|cli| InstalledCli {
                id: cli.id.to_owned(),
                name: cli.name.to_owned(),
                roles: Role::ALL
                    .iter()
                    .copied()
                    .filter(|role| agent_launch::is_suited(cli, *role))
                    .collect(),
                models: self.models.get(cli.id).cloned(),
                account: self.accounts.get(cli.id).cloned(),
            })
            .collect()
    }

    pub fn learned(
        &mut self,
        directory: &Path,
        program: &Arc<Program>,
        offer: Offer,
    ) -> Result<()> {
        if !self
            .installed
            .programs
            .iter()
            .any(|current| Arc::ptr_eq(current, program))
        {
            return Ok(());
        }
        let id = program.cli.id;
        match offer.account {
            Some(account) => self.accounts.insert(id.to_owned(), account),
            None => self.accounts.remove(id),
        };
        // It may have failed to say only this.
        if offer.models.is_empty() || self.models.get(id) == Some(&offer.models) {
            return Ok(());
        }
        self.models.insert(id.to_owned(), offer.models);
        let text = serde_json::to_string(&self.models)?;
        std::fs::write(directory.join(MODELS_FILE), text).context("remembering the models")
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::os::unix::fs::PermissionsExt as _;

    use super::*;

    #[test]
    fn only_new_programs_are_asked_and_a_late_answer_cannot_replace_their_models() {
        let folder = tempfile::tempdir().unwrap();
        let scan = || Scan::on(folder.path().as_os_str().to_owned());
        let mut clis = Clis {
            installed: scan(),
            #[cfg(target_os = "macos")]
            last_login_attempt: None,
            models: BTreeMap::new(),
            accounts: BTreeMap::new(),
        };
        let file = folder.path().join("codex");
        fs::write(&file, "first").unwrap();
        fs::set_permissions(&file, fs::Permissions::from_mode(0o755)).unwrap();
        let first = clis.replace(scan()).pop().unwrap();
        assert!(clis.replace(scan()).is_empty());
        fs::write(&file, "replacement").unwrap();
        let second = clis.replace(scan()).pop().unwrap();
        let offer = |name: &str| Offer {
            models: vec![Model::new(name, name)],
            account: None,
        };
        clis.learned(folder.path(), &second, offer("new")).unwrap();
        clis.learned(folder.path(), &first, offer("old")).unwrap();
        assert_eq!(clis.list()[0].models, Some(offer("new").models));
        fs::remove_file(file).unwrap();
        assert!(clis.replace(scan()).is_empty());
        assert!(clis.list().is_empty());
    }
}
