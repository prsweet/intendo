//! Whether the one that stands in for Claude does what the other tests rely on.

use std::os::unix::fs::PermissionsExt as _;
use std::path::PathBuf;
use std::process::Command;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::isolated_core::IsolatedCore;

/// Puts it where Herdr and the hub look for Claude first. All other agents that
/// Intendo knows get a program there that does nothing: the hub asks whatever is
/// installed for its models, and no test may run the user's own.
pub fn install(core: &IsolatedCore) -> PathBuf {
    for agent in agent_launch::known_agents() {
        put(core, agent.program, "#!/bin/sh\nexit 1\n");
    }
    #[cfg(target_os = "macos")]
    put(
        core,
        "login-shell",
        "#!/bin/sh\necho login >> \"$HOME/logins\"\nPATH=\"$HOME/new-bin:$PATH\"\nexec /usr/bin/printenv PATH\n",
    );
    let interpreter = format!("#!{}", python());
    let put_script = |name, script: &str| {
        let script = script.replacen("#!/usr/bin/env python3", &interpreter, 1);
        put(core, name, &script)
    };
    put_script("opencode", include_str!("opencode.py"));
    put_script("claude", include_str!("claude.py"))
}

/// The Python behind `python3`, looked up once. The one of macOS asks Xcode about
/// its licence each time that it is started, which takes long on a busy computer.
// Whoever runs these waits for Python.
#[allow(clippy::disallowed_methods)]
fn python() -> &'static str {
    static PYTHON: OnceLock<String> = OnceLock::new();
    PYTHON.get_or_init(|| {
        let output = Command::new("python3")
            .args(["-c", "import sys; print(sys.executable)"])
            .output()
            .expect("run python3");
        String::from_utf8_lossy(&output.stdout).trim().to_owned()
    })
}

pub fn put(core: &IsolatedCore, name: &str, content: &str) -> PathBuf {
    let program = core.folder("bin").join(name);
    std::fs::write(&program, content).expect("write a program");
    let may_run = std::fs::Permissions::from_mode(0o755);
    std::fs::set_permissions(&program, may_run).expect("make it a program");
    program
}

/// What the one in this terminal wrote down, one entry after the other.
pub fn journal(core: &IsolatedCore, address: &str) -> Vec<Value> {
    let path = core.root.join(".heard").join(format!("{address}.jsonl"));
    let journal = std::fs::read_to_string(path).unwrap_or_default();
    // The last line may not be complete yet.
    let lines = journal.split_inclusive('\n');
    let lines = lines.filter(|line| line.ends_with('\n'));
    lines
        .map(|line| serde_json::from_str(line).expect("an entry"))
        .collect()
}

struct StandIn {
    core: IsolatedCore,
    address: String,
}

/// A tool server with one tool, which says what it was given.
const ECHO: &str = r#"
import json, sys
for line in sys.stdin:
    message = json.loads(line)
    result = {
        "tools/list": {"tools": [{"name": "echo"}]},
        "tools/call": {"content": [{"type": "text", "text": json.dumps(message["params"].get("arguments"))}]},
    }.get(message["method"], {})
    if "id" in message:
        print(json.dumps({"id": message["id"], "result": result}), flush=True)
"#;

impl StandIn {
    fn start(more: &[&str]) -> Self {
        let core = IsolatedCore::start();
        let program = install(&core);
        let file = |name: &str, content: &str| {
            let path = core.root.join(name);
            std::fs::write(&path, content).expect("write a file");
            path.to_string_lossy().into_owned()
        };
        let echo = file("echo.py", ECHO);
        let server = json!({
            "command": python(),
            "args": [echo],
            "env": { "INTENDO_AGENTS_ROLE": "writer" },
        });
        let servers = json!({ "mcpServers": { "test": server } });
        let hook = "grep -q forbidden && decision=deny || decision=allow; \
                    printf '{\"hookSpecificOutput\":{\"decision\":{\"behavior\":\"%s\"}}}' $decision";
        let hook = json!({ "hooks": [{ "type": "command", "command": hook }] });
        let settings = json!({ "hooks": { "PermissionRequest": [hook] } });
        let mut argv = vec![
            program.to_string_lossy().into_owned(),
            "--mcp-config".into(),
            file("mcp.json", &servers.to_string()),
            "--append-system-prompt-file".into(),
            file(
                "standing.md",
                "You make things.\n> when \"again\": write second.txt: 2",
            ),
            "--allowedTools".into(),
            "mcp__test__echo".into(),
        ];
        if !more.contains(&"dontAsk") {
            argv.extend([
                "--settings".into(),
                file("settings.json", &settings.to_string()),
            ]);
        }
        argv.extend(more.iter().map(|&argument| argument.to_owned()));
        let started = core.rpc_call(
            "terminal.run",
            json!({ "argv": argv, "cwd": core.folder("project"), "no_notify": true }),
        );
        let address = started["address"].as_str().expect("an address").to_owned();
        Self { core, address }
    }

    fn tell(&self, text: &str) {
        let message = json!({ "terminal": self.address, "text": text });
        self.core.rpc_call("terminal.send", message);
    }

    /// Waits for what Herdr knows of it.
    fn wait_until(&self, state: &str, turn: u64) {
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            let record = json!({ "terminal": self.address });
            let record = self.core.rpc_call("terminal.get", record);
            if record["status"]["state"] == state && record["turn"] == turn {
                return;
            }
            assert!(
                Instant::now() < deadline,
                "not {state} in turn {turn}: {record}"
            );
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// What came of each order.
    fn done(&self) -> Vec<(String, String, bool)> {
        let journal = journal(&self.core, &self.address);
        let done = journal.iter().filter(|entry| entry["did"].is_string());
        let text = |value: &Value| value.as_str().expect("text").trim().to_owned();
        done.map(|entry| {
            let failed = entry["failed"] == true;
            (text(&entry["did"]), text(&entry["answer"]), failed)
        })
        .collect()
    }

    fn file(&self, name: &str) -> Option<String> {
        std::fs::read_to_string(self.core.root.join("project").join(name)).ok()
    }
}

fn done(order: &str, answer: &str) -> (String, String, bool) {
    (order.into(), answer.into(), false)
}

fn failed(order: &str, answer: &str) -> (String, String, bool) {
    (order.into(), answer.into(), true)
}

#[test]
#[ignore = "needs hc"]
fn it_does_what_its_messages_say_and_nothing_else() {
    let first = "Make a file.\n> write notes/first.txt: 1\\n1\n> call echo {\"answer\": \"done\"}";
    let agent = StandIn::start(&["--permission-mode", "auto", first]);
    agent.wait_until("done", 1);
    assert_eq!(agent.file("notes/first.txt").as_deref(), Some("1\n1\n"));

    agent.tell("What does this project do?");
    agent.wait_until("done", 2);
    assert_eq!(agent.file("second.txt"), None);
    agent.tell("And now\nonce again, please");
    agent.wait_until("done", 3);
    assert_eq!(agent.file("second.txt").as_deref(), Some("2\n"));

    assert_eq!(
        agent.done(),
        [
            done("write notes/first.txt: 1\\n1", ""),
            done("call echo {\"answer\": \"done\"}", "{\"answer\": \"done\"}"),
            done("write second.txt: 2", ""),
        ]
    );
    let journal = journal(&agent.core, &agent.address);
    let told = journal.iter().filter_map(|entry| entry["told"].as_str());
    assert_eq!(
        told.collect::<Vec<_>>(),
        [
            first,
            "What does this project do?",
            "And now\nonce again, please"
        ]
    );
    let standing = journal[0]["standing"].as_str().expect("instructions");
    assert!(standing.starts_with("You make things."), "{standing}");
}

#[test]
#[ignore = "needs hc"]
fn it_asks_its_hook_before_it_does_what_is_not_allowed() {
    let agent = StandIn::start(&["--permission-mode", "auto"]);
    agent.wait_until("idle", 0);
    agent.tell("> run echo fine\n> run echo forbidden\n> write ../outside.txt: 1");
    agent.wait_until("done", 1);
    assert_eq!(
        agent.done(),
        [
            done("run echo fine", "fine"),
            failed("run echo forbidden", "Bash was denied"),
            done("write ../outside.txt: 1", ""),
        ]
    );
}

#[test]
#[ignore = "needs hc"]
fn it_can_not_do_what_it_was_not_given() {
    let agent = StandIn::start(&["--permission-mode", "dontAsk", "--tools", "Read,Bash"]);
    agent.wait_until("idle", 0);
    agent.tell("> write first.txt: 1\n> run touch first.txt\n> call finish {}\n> dance");
    agent.wait_until("done", 1);
    assert_eq!(
        agent.done(),
        [
            failed("write first.txt: 1", "there is no tool Write"),
            failed("run touch first.txt", "Bash is not allowed"),
            failed("call finish {}", "there is no tool finish"),
            failed("dance", "there is no order dance"),
        ]
    );
    assert_eq!(agent.file("first.txt"), None);
}

#[test]
#[ignore = "needs hc"]
fn it_obeys_only_what_is_for_its_role() {
    let agent = StandIn::start(&[]);
    agent.wait_until("idle", 0);
    agent.tell(
        "> writer: write first.txt: 1\n> reviewer: write second.txt: 2\n\
         > writer: when \"again\": write third.txt: 3",
    );
    agent.wait_until("done", 1);
    agent.tell("> writer: write fourth.txt: 4\nThat was wrong, do it again.");
    agent.wait_until("done", 2);
    assert_eq!(
        agent.done(),
        [
            done("write first.txt: 1", ""),
            // The one of its standing instructions, and the one of the message before.
            done("write second.txt: 2", ""),
            done("write third.txt: 3", ""),
        ]
    );
}
