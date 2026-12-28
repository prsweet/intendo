//! `intendo-agents`: the tools that let agents work together.
//!
//! Without arguments it serves them to the CLI that started it. `hub` runs the
//! program in the background that knows all agents, which the first of these
//! servers starts. `take-over` goes on as such a server after an update, with a CLI
//! that has introduced itself already. `hook` answers a CLI that asks whether it may do something.
//! `list` tells the user who runs where. Everything else is for connecting the CLIs for good.

mod connect;
mod hook;
mod hub_link;
mod input;
mod list;
mod look;
mod mcp;
#[cfg(unix)]
mod terminal_owner;
mod tools;

use std::io::Write;
use std::path::PathBuf;
use std::sync::{Mutex, PoisonError};

use agent_hub_client::HubLocation;
use anyhow::{Context as _, Result, anyhow, bail};

fn main() {
    // A macOS dispatch worker blocks all signals, and a program that the window starts from
    // one begins that way. async-process needs SIGCHLD to wake waits for git and other
    // children, and without SIGTERM the hub holds up whoever shuts the Mac down.
    #[cfg(target_os = "macos")]
    unsafe {
        let mut set = 0;
        libc::sigfillset(&mut set);
        let error = libc::pthread_sigmask(libc::SIG_UNBLOCK, &set, std::ptr::null_mut());
        if error != 0 {
            eprintln!(
                "intendo-agents: could not unblock the signals: {}",
                std::io::Error::from_raw_os_error(error)
            );
            std::process::exit(1);
        }
    }
    let arguments = std::env::args().skip(1).collect::<Vec<_>>();
    let result = match arguments.first().map(String::as_str) {
        None => {
            // Standard output belongs to the protocol.
            log_to(Box::new(std::io::stderr()), log::LevelFilter::Warn);
            mcp::serve(None)
        }
        Some(mcp::TAKE_OVER) => {
            log_to(Box::new(std::io::stderr()), log::LevelFilter::Warn);
            mcp::serve(arguments.get(1).map(String::as_str))
        }
        Some("hub") => run_hub(arguments.get(1..).unwrap_or_default()),
        Some("hook") => {
            log_to(Box::new(std::io::stderr()), log::LevelFilter::Warn);
            match arguments.get(1) {
                Some(cli) => hook::run(cli, arguments.get(2).map(String::as_str)),
                None => Err(anyhow!("usage: intendo-agents hook <cli> [<what it says>]")),
            }
        }
        Some("list" | "ls") => {
            log_to(Box::new(std::io::stderr()), log::LevelFilter::Warn);
            list::run(arguments.get(1..).unwrap_or_default())
        }
        Some(_) => {
            log_to(Box::new(std::io::stderr()), log::LevelFilter::Warn);
            std::process::exit(connect::run_cli(&arguments))
        }
    };
    if let Err(error) = result {
        log::error!("{error:#}");
        eprintln!("intendo-agents: {error:#}");
        if error.is::<agent_hub_client::CannotSave>() {
            std::process::exit(agent_hub_client::CannotSave::EXIT_CODE);
        }
        std::process::exit(1);
    }
}

#[cfg(unix)]
fn run_hub(arguments: &[String]) -> Result<()> {
    let location = hub_location(arguments)?;
    let log = agent_hub::open_log(&location)?;
    log_to(Box::new(log), log::LevelFilter::Info);
    // Nobody sees what it prints.
    std::panic::set_hook(Box::new(|panic| log::error!("{panic}")));
    agent_hub::run(&location)
}

#[cfg(not(unix))]
fn run_hub(arguments: &[String]) -> Result<()> {
    hub_location(arguments)?;
    bail!("agents can't reach each other on this system yet")
}

fn hub_location(arguments: &[String]) -> Result<HubLocation> {
    let (mut directory, mut herdr_socket) = (None, None);
    for pair in arguments.chunks(2) {
        match pair {
            [name, value] if name == "--directory" => directory = Some(PathBuf::from(value)),
            [name, value] if name == "--herdr-socket" => herdr_socket = Some(PathBuf::from(value)),
            _ => bail!("usage: intendo-agents hub --herdr-socket <path> --directory <path>"),
        }
    }
    Ok(HubLocation::at(
        directory.context("--directory is missing")?,
        herdr_socket.context("--herdr-socket is missing")?,
    ))
}

struct Logger {
    output: Mutex<Box<dyn Write + Send>>,
}

impl log::Log for Logger {
    fn enabled(&self, _: &log::Metadata<'_>) -> bool {
        true
    }

    fn log(&self, record: &log::Record<'_>) {
        let mut output = self.output.lock().unwrap_or_else(PoisonError::into_inner);
        let time = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |time| time.as_secs());
        // There is nowhere left to report that the log itself can't be written.
        writeln!(output, "{time} {}: {}", record.level(), record.args()).ok();
    }

    fn flush(&self) {
        let mut output = self.output.lock().unwrap_or_else(PoisonError::into_inner);
        output.flush().ok();
    }
}

fn log_to(output: Box<dyn Write + Send>, level: log::LevelFilter) {
    let logger = Logger {
        output: Mutex::new(output),
    };
    if log::set_boxed_logger(Box::new(logger)).is_ok() {
        log::set_max_level(level);
    }
}
