//! A Herdr of its own with a hub of its own, for tests that need the real ones. Nothing
//! of the user's is near it. A test crate that uses it needs `mcp_client.rs` too.
#![allow(
    dead_code,
    reason = "each test crate that includes this file uses a part of it"
)]

use std::io::{BufRead as _, BufReader, Write as _};
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

use agent_hub_client::{ClientKind, ExitHub, HubClient, HubLocation};
use serde_json::{Value, json};

use crate::mcp_client::program;

/// Is stopped and removed with everything in it when it is dropped.
pub struct IsolatedCore {
    pub root: PathBuf,
    session: String,
    hc_bin: PathBuf,
}

impl IsolatedCore {
    pub fn start() -> Self {
        static COUNTER: AtomicU32 = AtomicU32::new(0);
        let sequence = COUNTER.fetch_add(1, Ordering::Relaxed);
        let pid = std::process::id();
        let root = PathBuf::from(format!("/var/tmp/at-{pid}-{sequence}"));
        if root.exists() {
            std::fs::remove_dir_all(&root).expect("clean stale test root");
        }
        for subdir in [
            "run",
            "state",
            "config/herdr-core/templates",
            "hub",
            "home",
            "bin",
        ] {
            std::fs::create_dir_all(root.join(subdir)).expect("create test subdir");
        }
        let session = format!("t{sequence}");
        let hc_bin = find_hc_binary();
        let core = Self {
            root,
            session,
            hc_bin,
        };
        let output = core.run_hc(&["server", "start"]);
        assert!(
            output.status.success(),
            "failed to start isolated hc core: stdout={} stderr={}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        let deadline = Instant::now() + Duration::from_secs(10);
        while !core.socket_path().exists() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(
            core.socket_path().exists(),
            "isolated core socket did not appear"
        );
        core
    }

    pub fn socket_path(&self) -> PathBuf {
        self.root
            .join("run")
            .join("herdr-core")
            .join(format!("{}.sock", self.session))
    }

    pub fn hub(&self) -> HubLocation {
        HubLocation::new(&self.root.join("hub"), self.socket_path())
    }

    /// A new one starts as soon as somebody needs it.
    pub fn stop_hub(&self) {
        let deadline = Instant::now() + Duration::from_secs(10);
        while let Ok((hub, _)) = HubClient::connect(&self.hub().socket(), &ClientKind::Editor) {
            // It stays while a message is on its way into a terminal.
            let stopped = futures::executor::block_on(hub.call(ExitHub {}));
            if stopped.is_ok() || Instant::now() > deadline {
                return;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    /// A folder in it, such as a project to work in.
    pub fn folder(&self, name: &str) -> PathBuf {
        let folder = self.root.join(name);
        std::fs::create_dir_all(&folder).expect("create a folder");
        folder
    }

    /// Our program, with this Herdr and a hub of its own.
    pub fn program(&self, directory: &Path) -> Command {
        self.in_project(program(), directory)
    }

    pub fn in_project(&self, mut command: Command, directory: &Path) -> Command {
        command
            .current_dir(directory)
            .env("HOME", &self.root)
            .env("HC_TERMINAL_SOCKET", self.socket_path())
            .env("INTENDO_AGENTS_DIR", self.root.join("hub"))
            .env("INTENDO_HOME", self.root.join("home"))
            .env("PATH", self.path())
            .env("XDG_CONFIG_HOME", self.root.join("config"));
        command
    }

    /// `bin` of the test comes first, so a program in it stands in for an installed one.
    pub fn path(&self) -> std::ffi::OsString {
        let present = std::env::var_os("PATH").unwrap_or_default();
        let folders = std::iter::once(self.root.join("bin")).chain(std::env::split_paths(&present));
        std::env::join_paths(folders).expect("a path without a colon in it")
    }

    // Tests must invoke the real `hc` binary against an isolated session.
    #[allow(clippy::disallowed_methods)]
    pub fn run_hc(&self, args: &[&str]) -> Output {
        let mut command = Command::new(&self.hc_bin);
        for (key, _) in std::env::vars_os() {
            if key.to_string_lossy().starts_with("HC_") {
                command.env_remove(key);
            }
        }
        command
            .env("HOME", &self.root)
            .env("PATH", self.path())
            .env("INTENDO_HOME", self.root.join("home"))
            .env("SHELL", "/bin/sh")
            .env("HC_SESSION", &self.session)
            .env("XDG_RUNTIME_DIR", self.root.join("run"))
            .env("XDG_STATE_HOME", self.root.join("state"))
            .env("XDG_CONFIG_HOME", self.root.join("config"))
            .stdin(Stdio::null())
            .args(args)
            .output()
            .expect("run hc")
    }

    pub fn rpc_call(&self, method: &str, params: Value) -> Value {
        let mut stream =
            std::os::unix::net::UnixStream::connect(self.socket_path()).expect("connect hc");
        let request = json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": method,
            "params": params,
        });
        writeln!(stream, "{request}").expect("write rpc");
        let mut line = String::new();
        BufReader::new(stream)
            .read_line(&mut line)
            .expect("read rpc reply");
        let reply: Value = serde_json::from_str(&line).expect("parse rpc reply");
        assert!(reply.get("error").is_none(), "rpc {method} failed: {reply}");
        reply["result"].clone()
    }
}

impl Drop for IsolatedCore {
    fn drop(&mut self) {
        // Tools in a live terminal would start another hub as soon as this one left.
        let stop = self.run_hc(&["server", "stop"]);
        if !stop.status.success() {
            eprintln!(
                "warning: failed to stop isolated core {}: {}",
                self.session,
                String::from_utf8_lossy(&stop.stderr)
            );
        }
        self.stop_hub();
        if let Err(err) = std::fs::remove_dir_all(&self.root) {
            eprintln!("warning: failed to remove {}: {err}", self.root.display());
        }
    }
}

fn find_hc_binary() -> PathBuf {
    if let Some(path_var) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path_var) {
            let candidate = dir.join("hc");
            if candidate.is_file() {
                return candidate;
            }
        }
    }
    if let Some(home) = std::env::var_os("HOME") {
        let candidate = PathBuf::from(home).join(".local/bin/hc");
        if candidate.is_file() {
            return candidate;
        }
    }
    PathBuf::from("hc")
}
