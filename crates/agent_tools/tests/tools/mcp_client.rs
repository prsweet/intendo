//! Talks to the tools the way a CLI does, which is over the standard input and output
//! of the compiled program.
#![allow(clippy::disallowed_methods)]

use std::io::{BufRead as _, BufReader, Read, Write};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::time::Duration;

use serde_json::{Value, json};

pub const PROGRAM: &str = env!("CARGO_BIN_EXE_intendo-agents");

/// The program, without anything of the Herdr that the tests may run in. A newer program asks
/// an older hub to leave, so a test that reaches the user's own one ends it.
pub fn program() -> Command {
    program_at(Path::new(PROGRAM))
}

pub fn program_at(file: &Path) -> Command {
    let mut command = Command::new(file);
    for (key, _) in std::env::vars_os() {
        let name = key.to_string_lossy();
        if ["HC_", "INTENDO_", "XDG_"]
            .iter()
            .any(|it| name.starts_with(it))
        {
            command.env_remove(key);
        }
    }
    command.env("HOME", "/nowhere");
    command
}

pub struct McpClient {
    child: Option<Child>,
    stdin: Box<dyn Write + Send>,
    replies: Receiver<Value>,
    pub notifications: Vec<Value>,
    next_id: u64,
}

impl McpClient {
    pub fn start(command: Command) -> Self {
        Self::start_named(command, "test")
    }

    pub fn start_named(mut command: Command, name: &str) -> Self {
        command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit());
        let mut child = command.spawn().expect("spawn intendo-agents");
        let stdin = child.stdin.take().expect("stdin");
        let stdout = child.stdout.take().expect("stdout");
        Self::connected(Some(child), stdin, stdout, name)
    }

    pub fn connected(
        child: Option<Child>,
        stdin: impl Write + Send + 'static,
        stdout: impl Read + Send + 'static,
        name: &str,
    ) -> Self {
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let reader = BufReader::new(stdout);
            for line in reader.lines() {
                let Ok(line) = line else { break };
                if line.trim().is_empty() {
                    continue;
                }
                let value: Value = serde_json::from_str(&line).expect("valid JSON-RPC on stdout");
                if tx.send(value).is_err() {
                    break;
                }
            }
        });

        let mut client = Self {
            child,
            stdin: Box::new(stdin),
            replies: rx,
            notifications: Vec::new(),
            next_id: 1,
        };
        let init = client.call(
            "initialize",
            json!({
                "protocolVersion": "2025-03-26",
                "capabilities": {},
                "clientInfo": { "name": name, "version": "1.0" }
            }),
        );
        assert_eq!(init["result"]["protocolVersion"], "2025-03-26");
        client.notify("notifications/initialized", json!({}));
        client
    }

    pub fn send_request(&mut self, method: &str, params: Value) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        let msg = json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": method,
            "params": params,
        });
        writeln!(self.stdin, "{msg}").expect("write stdin");
        self.stdin.flush().expect("flush stdin");
        id
    }

    pub fn notify(&mut self, method: &str, params: Value) {
        let msg = json!({
            "jsonrpc": "2.0",
            "method": method,
            "params": params,
        });
        writeln!(self.stdin, "{msg}").expect("write notification");
        self.stdin.flush().expect("flush notification");
    }

    pub fn wait_reply(&mut self, expected_id: u64) -> Value {
        self.wait_for(|message| message["id"].as_u64() == Some(expected_id))
    }

    pub fn wait_notification(&mut self, method: &str) -> Value {
        let is_it = |message: &Value| message["method"].as_str() == Some(method);
        match self.notifications.iter().position(is_it) {
            Some(index) => self.notifications.remove(index),
            None => self.wait_for(is_it),
        }
    }

    pub fn wait_for(&mut self, is_it: impl Fn(&Value) -> bool) -> Value {
        loop {
            let message = self
                .replies
                .recv_timeout(Duration::from_secs(30))
                .expect("a message in time");
            if is_it(&message) {
                return message;
            }
            assert!(message.get("id").is_none(), "unexpected reply: {message}");
            self.notifications.push(message);
        }
    }

    pub fn call(&mut self, method: &str, params: Value) -> Value {
        let id = self.send_request(method, params);
        self.wait_reply(id)
    }

    pub fn send_tool(&mut self, name: &str, arguments: Value) -> u64 {
        let params = json!({
            "name": name,
            "arguments": arguments,
            "_meta": { "progressToken": "p" },
        });
        self.send_request("tools/call", params)
    }

    pub fn tool_result(&mut self, id: u64) -> (String, bool) {
        let reply = self.wait_reply(id);
        let text = reply["result"]["content"][0]["text"]
            .as_str()
            .unwrap_or_else(|| panic!("no text in {reply}"));
        (text.to_owned(), reply["result"]["isError"] == true)
    }

    pub fn call_tool(&mut self, name: &str, arguments: Value) -> (String, bool) {
        let id = self.send_tool(name, arguments);
        self.tool_result(id)
    }
}

impl Drop for McpClient {
    fn drop(&mut self) {
        let Some(child) = &mut self.child else { return };
        if let Err(err) = child.kill() {
            eprintln!("warning: stopping intendo-agents failed: {err}");
        }
        if let Err(err) = child.wait() {
            eprintln!("warning: waiting for intendo-agents failed: {err}");
        }
    }
}
