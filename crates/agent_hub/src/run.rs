//! Sets a hub up and keeps it running.

use std::fs::File;
use std::os::unix::fs::{DirBuilderExt as _, PermissionsExt as _};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::Path;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use agent_hub_client::HubLocation;
use anyhow::{Context as _, Result};

use crate::hub::{Hub, Input};
use crate::{files, herdr, overlaps, server};

/// How long a hub that is being replaced may take to leave.
const LOCK_TIMEOUT: Duration = Duration::from_secs(5);
const MAX_LOG_BYTES: u64 = 1024 * 1024;

/// Runs the hub of `location` until it is replaced or not needed any more.
/// Returns at once if there is one already.
pub fn run(location: &HubLocation) -> Result<()> {
    leave_session();
    create_private_directory(location.directory())?;
    let Some(_lock) = lock(location)? else {
        return Ok(());
    };
    let socket = location.socket();
    // Only one that crashed leaves its socket behind.
    remove_if_present(&socket)?;

    let (sender, inputs) = mpsc::channel();
    let overlaps = overlaps::follow({
        let sender = sender.clone();
        move |project, overlaps| {
            if sender.send(Input::Overlaps(project, overlaps)).is_err() {
                log::debug!("the hub ended");
            }
        }
    })?;
    // Before anything is saved, which would make it look done.
    if let Err(error) = files::bring_over() {
        log::error!("the agents saved in Herdr were not brought over: {error:#}");
    }
    let files = files::follow({
        let sender = sender.clone();
        move |project, read| sender.send(Input::Files(project, read)).is_ok()
    })?;
    let mut hub = Hub::new(location, sender.clone(), overlaps, files)?;
    herdr::follow(location.herdr_socket().to_owned(), {
        let sender = sender.clone();
        move |event| sender.send(Input::Herdr(event)).is_ok()
    })?;
    hub.look_around(&inputs);

    let listener = UnixListener::bind(&socket)
        .with_context(|| format!("listening at {}", socket.display()))?;
    std::fs::set_permissions(&socket, std::fs::Permissions::from_mode(0o600))?;
    server::listen(listener, move |client, event| {
        sender.send(Input::Client(client, event)).is_ok()
    })?;
    log::info!("the hub is running");
    hub.run(inputs);
    remove_if_present(&socket)
}

/// The hub's log, which starts over when it has grown too long.
pub fn open_log(location: &HubLocation) -> Result<File> {
    create_private_directory(location.directory())?;
    let path = location.log();
    let is_too_long = std::fs::metadata(&path).is_ok_and(|log| log.len() > MAX_LOG_BYTES);
    File::options()
        .create(true)
        .append(!is_too_long)
        .write(true)
        .truncate(is_too_long)
        .open(&path)
        .with_context(|| format!("opening {}", path.display()))
}

/// Leaves the session of the terminal that this was started from, because the
/// hub stays when the terminal closes.
fn leave_session() {
    // SAFETY: setsid takes no arguments and touches no memory.
    if unsafe { libc::setsid() } == -1 {
        // Whoever leads a process group can't, and does not need to.
        log::debug!("{}", std::io::Error::last_os_error());
    }
}

fn create_private_directory(directory: &Path) -> Result<()> {
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(directory)
        .with_context(|| format!("creating {}", directory.display()))
}

/// `None` if another hub is running.
fn lock(location: &HubLocation) -> Result<Option<File>> {
    let path = location.lock();
    let file = File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .open(&path)
        .with_context(|| format!("opening {}", path.display()))?;
    let deadline = Instant::now() + LOCK_TIMEOUT;
    loop {
        match file.try_lock() {
            Ok(()) => return Ok(Some(file)),
            Err(std::fs::TryLockError::WouldBlock) => {}
            Err(std::fs::TryLockError::Error(error)) => {
                return Err(error).with_context(|| format!("locking {}", path.display()));
            }
        }
        if UnixStream::connect(location.socket()).is_ok() || Instant::now() >= deadline {
            return Ok(None);
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn remove_if_present(path: &Path) -> Result<()> {
    match std::fs::remove_file(path) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
            Err(error).with_context(|| format!("removing {}", path.display()))
        }
        _ => Ok(()),
    }
}
