//! Choosing, starting, checking and switching the Herdr that runs.

mod bundled;
#[cfg(all(test, unix))]
mod tests;

use std::path::{Path, PathBuf};

use anyhow::{Context as _, Result, bail};
use hc_client::HcClient;

pub use bundled::{BundledHerdr, BundledKind};

const REQUIRED_FEATURES: &[&str] = &["framed", "attach", "events", "status"];
const REQUIRED_METHODS: &[&str] = &[
    "terminal.run",
    "terminal.list",
    "terminal.attach",
    "events.subscribe",
    "terminal.send",
    "terminal.read",
    "terminal.kill",
    "terminal.label",
    "terminal.interrupt",
    "terminal.keep",
    "terminal.put",
];
const RESTART_METHOD: &str = "server.restart";
const BINARY_NAMES: &[&str] = if cfg!(windows) {
    &["herdr-core.exe", "hc.exe"]
} else {
    &["herdr-core", "hc"]
};

/// Describes a running server that lacks capabilities Intendo relies on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OutdatedServer {
    pub installed_version: Option<String>,
    pub bundled_version: Option<String>,
    pub missing: Vec<&'static str>,
    /// Whether Intendo can switch to its built-in copy without stopping running agents.
    pub can_upgrade: bool,
}

#[derive(Clone, Debug)]
pub struct ServerSources {
    pub data_dir: PathBuf,
    pub bundled: Option<BundledHerdr>,
    pub search_dirs: Vec<PathBuf>,
    pub explicit_socket: bool,
}

impl ServerSources {
    pub fn system(explicit_socket: bool) -> Self {
        Self {
            data_dir: paths::data_dir().clone(),
            bundled: BundledHerdr::discover(),
            search_dirs: default_search_dirs(),
            explicit_socket,
        }
    }
}

pub enum ChosenServer {
    Installed(PathBuf),
    Bundled(PathBuf),
}

impl ChosenServer {
    fn path(&self) -> &Path {
        match self {
            ChosenServer::Installed(path) | ChosenServer::Bundled(path) => path,
        }
    }
}

fn default_search_dirs() -> Vec<PathBuf> {
    std::env::var_os("PATH")
        .into_iter()
        .flat_map(|path| std::env::split_paths(&path).collect::<Vec<_>>())
        .chain(std::env::home_dir().map(|home| home.join(".local/bin")))
        .collect()
}

fn is_executable_file(path: &Path) -> bool {
    let Ok(metadata) = std::fs::metadata(path) else {
        return false;
    };
    if !metadata.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        metadata.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        true
    }
}

pub fn find_installed_program(search_dirs: &[PathBuf]) -> Option<PathBuf> {
    // Prefer herdr-core across all directories so an unrelated `hc` on PATH does not shadow it.
    for binary_name in BINARY_NAMES {
        if let Some(found) = search_dirs
            .iter()
            .map(|directory| directory.join(binary_name))
            .find(|candidate| is_executable_file(candidate))
        {
            return Some(found);
        }
    }
    None
}

pub async fn choose_server(sources: &ServerSources) -> Result<ChosenServer> {
    if let Some(installed) = find_installed_program(&sources.search_dirs) {
        return Ok(ChosenServer::Installed(installed));
    }
    if let Some(bundled) = &sources.bundled {
        let staged = bundled::stage(bundled, &sources.data_dir)
            .await
            .context("preparing the built-in agent engine")?;
        return Ok(ChosenServer::Bundled(staged));
    }
    bail!("The agent engine is not installed. Install Herdr or run a packaged build of Intendo.")
}

pub async fn start_program(
    program: &Path,
    socket: Option<&Path>,
    explicit_socket: bool,
) -> Result<()> {
    let mut command = util::command::new_command(program);
    command.args(["server", "start"]);
    if explicit_socket && let Some(socket) = socket {
        command.env("HC_SOCKET", socket);
    }
    let output = command
        .output()
        .await
        .with_context(|| format!("running {} server start", program.display()))?;
    anyhow::ensure!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr).trim()
    );
    Ok(())
}

pub async fn start_server(sources: ServerSources, socket: Option<PathBuf>) -> Result<()> {
    let chosen = choose_server(&sources).await?;
    start_program(chosen.path(), socket.as_deref(), sources.explicit_socket).await
}

pub fn check_compatibility(
    client: &HcClient,
    bundled: Option<&BundledHerdr>,
) -> Option<OutdatedServer> {
    let missing = REQUIRED_FEATURES
        .iter()
        .copied()
        .filter(|feature| !client.has_feature(feature))
        .chain(
            REQUIRED_METHODS
                .iter()
                .copied()
                .filter(|method| !client.has_method(method)),
        )
        .collect::<Vec<_>>();
    if missing.is_empty() {
        return None;
    }
    Some(OutdatedServer {
        installed_version: client.server_version().map(str::to_owned),
        bundled_version: bundled.map(|bundled| bundled.version.clone()),
        missing,
        can_upgrade: bundled.is_some() && client.has_method(RESTART_METHOD),
    })
}

pub async fn switch_to_bundled_server(sources: ServerSources, socket: PathBuf) -> Result<()> {
    let bundled = sources
        .bundled
        .as_ref()
        .context("This build does not include a built-in agent engine.")?;
    // Stage before restarting so a copy failure never interrupts the running server.
    let staged_exe = bundled::stage(bundled, &sources.data_dir)
        .await
        .context("Could not prepare the built-in agent engine. Running agents were kept.")?;
    HcClient::restart_server(&socket).context(
        "Could not switch the running agent engine automatically. Running agents were kept.",
    )?;
    start_program(&staged_exe, Some(&socket), sources.explicit_socket)
        .await
        .context(
            "Could not start the built-in agent engine. Running agents were kept; try again or reopen Intendo.",
        )
}
