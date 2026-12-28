use std::{
    env, fs,
    io::ErrorKind,
    net::{Ipv4Addr, TcpStream},
    path::{Path, PathBuf},
    time::Duration,
};

use anyhow::{Context as _, Result, bail, ensure};

pub(crate) fn requested() -> bool {
    env::var("VISUAL_TEST_ONLY").as_deref() == Ok("agents_by_hand")
}

fn directory(name: &str) -> Result<PathBuf> {
    env::var_os(name)
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .with_context(|| format!("script/try-agents must supply an absolute {name}"))
}

fn check_sandbox(real_home: &Path) -> Result<()> {
    // A missing file or an unreachable network doesn't prove that access was denied.
    let settings = real_home.join(".config/intendo/settings.json");
    match fs::File::open(&settings) {
        Err(error) if error.kind() == ErrorKind::PermissionDenied => {}
        Err(error) => return Err(error).context("could not verify the settings sandbox"),
        Ok(_) => bail!("the sandbox allowed access to the real settings"),
    }
    let address = (Ipv4Addr::new(1, 1, 1, 1), 443).into();
    match TcpStream::connect_timeout(&address, Duration::from_secs(2)) {
        Err(error) if error.kind() == ErrorKind::PermissionDenied => Ok(()),
        Err(error) => Err(error).context("could not verify the network sandbox"),
        Ok(_) => bail!("the sandbox allowed an internet connection"),
    }
}

/// Must run at the start of main, before GPUI or any worker can cache a path.
pub(crate) fn prepare() -> Result<()> {
    let real_home = directory("INTENDO_TRY_REAL_HOME")?;
    let with_agents = env::args_os()
        .nth(1)
        .is_some_and(|argument| argument == "--with-agents");
    if !with_agents {
        check_sandbox(&real_home)?;
    }
    let home = directory("HOME")?.canonicalize()?;
    let trial = home.parent().context("missing trial directory")?;
    ensure!(
        home != real_home
            && home
                .file_name()
                .is_some_and(|name| name.as_encoded_bytes().starts_with(b"home.")),
        "expected a private trial home"
    );
    let check_directory = |name: &str, child: &str| -> Result<()> {
        ensure!(
            directory(name)?.canonicalize()? == trial.join(child),
            "{name} must stay inside the trial"
        );
        Ok(())
    };
    check_directory("XDG_CONFIG_HOME", "config")?;
    check_directory("XDG_STATE_HOME", "state")?;
    check_directory("XDG_RUNTIME_DIR", "run")?;
    check_directory("INTENDO_HOME", "intendo")?;
    check_directory("INTENDO_AGENTS_DIR", "hub")?;
    if !with_agents {
        check_directory("XDG_CACHE_HOME", "cache")?;
        check_directory("XDG_DATA_HOME", "data")?;
    }

    let data = home.join("app");
    paths::set_custom_data_dir(data.to_str().context("invalid trial path")?);
    // On macOS the cache, state and logs ignore the custom data directory.
    // Resolve their OnceLocks against the private HOME even for a live CLI trial.
    for path in [
        paths::home_dir(),
        paths::data_dir(),
        paths::config_dir(),
        paths::database_dir(),
        paths::settings_file(),
        paths::state_dir(),
        paths::temp_dir(),
        paths::logs_dir(),
    ] {
        ensure!(
            path.starts_with(&home),
            "{} is outside the trial home",
            path.display()
        );
    }
    fs::create_dir_all(paths::config_dir())?;
    if let Some(path) = env::var_os("INTENDO_TRY_SETTINGS") {
        let path = PathBuf::from(path);
        let content =
            fs::read_to_string(&path).with_context(|| format!("reading {}", path.display()))?;
        fs::write(paths::settings_file(), content).context("copying settings into the trial")?;
    }
    if with_agents {
        // SAFETY: main has not started any threads. The child CLIs need their real login.
        unsafe { env::set_var("HOME", &real_home) };
        println!(
            "OPEN --with-agents, network allowed, no sandbox. HOME={} trial={} app={} project={} pictures={}",
            real_home.display(),
            trial.display(),
            data.display(),
            directory("INTENDO_TRY_PROJECT")?.display(),
            directory("VISUAL_TEST_OUTPUT_DIR")?.display()
        );
    }
    Ok(())
}
