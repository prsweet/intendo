#![cfg(unix)]

#[path = "tools/isolated_core.rs"]
mod isolated_core;
#[path = "tools/mcp_client.rs"]
mod mcp_client;

use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use isolated_core::IsolatedCore;
use mcp_client::McpClient;
use serde_json::json;

/// The agents of these tests.
impl IsolatedCore {
    /// Runs a program that behaves like an agent: it reports its status, keeps
    /// what it was given, and does what the first line of a task says.
    fn run_agent(&self, name: &str, cwd: &Path) -> String {
        self.start_terminal(name, cwd, json!({}))
    }

    fn start_terminal(&self, name: &str, cwd: &Path, environment: serde_json::Value) -> String {
        self.start_program("agent.sh", name, cwd, environment)
    }

    /// `program` is what Herdr takes it for.
    fn start_program(
        &self,
        program: &str,
        name: &str,
        cwd: &Path,
        mut environment: serde_json::Value,
    ) -> String {
        environment["RECEIVED"] = json!(self.received_path(name));
        let result = self.rpc_call(
            "terminal.run",
            json!({
                "argv": ["/bin/sh", self.agent_script(program)],
                "name": name,
                "env": environment,
                "cwd": cwd,
                "no_notify": true,
            }),
        );
        let address = result["address"].as_str().expect("address").to_owned();
        self.wait_until_reported(&address);
        address
    }

    fn agent_script(&self, name: &str) -> PathBuf {
        let path = self.root.join(name);
        let script = r#"
report() { printf '\033]7501;state=%s\007' "$1"; }
wait_for() { until [ -e "$RECEIVED.$1" ]; do sleep 0.05; done; }
if [ -n "$TEST_TOOL_SERVER" ]; then
    "$TEST_TOOL_SERVER" < "$RECEIVED.in" > "$RECEIVED.out" &
fi
report idle
task=
while IFS= read -r line; do
    printf '%s\n' "$line" >> "$RECEIVED"
    case "$line" in
        "do "*) task=${line#do } ;;
        "(Request "*)
            report working
            case "$task" in
                exit) exit 0 ;;
                ask) sleep 0.2; report blocked; wait_for go; report working ;;
                wait) wait_for go ;;
            esac
            sleep 0.2
            printf 'finished %s\n' "$task"
            report idle ;;
        "take a turn") report working; sleep 0.2; report idle ;;
    esac
done
"#;
        std::fs::write(&path, script).expect("write agent");
        path
    }

    fn received_path(&self, name: &str) -> PathBuf {
        self.root.join(format!("{name}.received"))
    }

    fn received(&self, name: &str) -> String {
        std::fs::read_to_string(self.received_path(name)).unwrap_or_default()
    }

    /// Waits until the agent was given something with `text` in it.
    fn wait_received(&self, name: &str, text: &str) {
        let deadline = Instant::now() + Duration::from_secs(20);
        while !self.received(name).contains(text) {
            assert!(
                Instant::now() < deadline,
                "{name} never got {text:?}, only: {}",
                self.received(name)
            );
            std::thread::sleep(Duration::from_millis(30));
        }
    }

    /// Lets an agent go on that waits in its task.
    fn let_go(&self, name: &str) {
        std::fs::write(self.root.join(format!("{name}.received.go")), "").expect("write go");
    }

    fn wait_until_reported(&self, address: &str) {
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline {
            let record = self.rpc_call("terminal.get", json!({ "terminal": address }));
            if record["reported"].as_bool() == Some(true) || record["status"].is_object() {
                return;
            }
            std::thread::sleep(Duration::from_millis(30));
        }
        panic!("terminal {address} never emitted OSC 7501 status");
    }

    fn save_agent(&self, name: &str, description: &str, command: &str, instructions: &str) {
        let folder = self.folder(&format!("home/agents/{name}"));
        let content =
            format!("---\ndescription: {description}\ncommand: {command}\n---\n{instructions}\n");
        std::fs::write(folder.join("agent.md"), content).expect("write the agent");
    }
}

fn agent(core: &IsolatedCore, name: &str, cwd: &Path) -> (String, McpClient) {
    agent_with_hold(core, name, cwd, "")
}

// The server has to be a child of the terminal. Pipes let the test play the CLI.
#[allow(clippy::disallowed_methods)]
fn agent_with_hold(core: &IsolatedCore, name: &str, cwd: &Path, hold: &str) -> (String, McpClient) {
    let input = core.root.join(format!("{name}.received.in"));
    let output = core.root.join(format!("{name}.received.out"));
    assert!(
        std::process::Command::new("mkfifo")
            .args([&input, &output])
            .status()
            .unwrap()
            .success()
    );
    let address = core.start_terminal(
        name,
        cwd,
        json!({
            "TEST_TOOL_SERVER": mcp_client::PROGRAM,
            "INTENDO_AGENTS_HOLD_SECONDS": hold,
            "INTENDO_AGENTS_DIR": core.root.join("hub"),
            "INTENDO_HOME": core.root.join("home"),
            "HOME": core.root,
        }),
    );
    let stdin = std::fs::OpenOptions::new().write(true).open(input).unwrap();
    let stdout = std::fs::File::open(output).unwrap();
    (address, McpClient::connected(None, stdin, stdout, "test"))
}

/// The tools once they name `text`. Other things change them too, such as the models
/// of an installed CLI, so one notification is not enough.
fn tools_naming(client: &mut McpClient, text: &str) -> String {
    loop {
        let tools = client.call("tools/list", json!({})).to_string();
        if tools.contains(text) {
            return tools;
        }
        client.wait_notification("notifications/tools/list_changed");
    }
}

#[test]
#[ignore = "needs hc"]
fn an_agent_asks_another_and_gets_its_reply() {
    let core = IsolatedCore::start();
    let (_, mut orc) = agent(&core, "orc", &core.folder("proj-a"));
    let (_, mut worker) = agent(&core, "worker", &core.folder("proj-a"));

    let ask = orc.send_tool("ask_agent", json!({ "agent": "Worker", "task": "do wait" }));
    core.wait_received("worker", "(Request 1 from orc.");
    let received = core.received("worker");
    assert!(received.starts_with("do wait\n\n(Request 1"), "{received}");
    // Nothing else is held up, and the caller hears what is going on.
    assert_eq!(orc.call("ping", json!({}))["result"], json!({}));
    let progress = orc.wait_notification("notifications/progress");
    assert_eq!(progress["params"]["message"], "worker is working on it");
    let (list, _) = orc.call_tool("list_agents", json!({}));
    assert!(list.contains("- 1: orc asked worker"), "{list}");

    let reply = json!({ "id": 1, "text": "All done" });
    assert!(orc.call_tool("reply", reply.clone()).1, "it is not for orc");
    assert_eq!(
        worker.call_tool("reply", reply.clone()),
        ("orc has your answer to request 1.".to_owned(), false)
    );
    let (answer, is_error) = orc.tool_result(ask);
    assert!(
        answer.contains("worker answered request 1:\n\nAll done"),
        "{answer}"
    );
    assert!(!is_error);
    assert!(worker.call_tool("reply", reply).1, "it has its answer");
    assert_eq!(core.received("orc"), "", "nothing is typed into the asker");
}

/// The service of a CLI calls a tool for one of its chats.
fn call_for(
    service: &mut McpClient,
    chat: &str,
    name: &str,
    arguments: serde_json::Value,
) -> (String, bool) {
    let params = json!({ "name": name, "arguments": arguments, "_meta": { "threadId": chat } });
    let id = service.send_request("tools/call", params);
    service.tool_result(id)
}

#[test]
#[ignore = "needs hc"]
fn a_chat_of_a_service_is_known_by_its_first_answer() {
    let core = IsolatedCore::start();
    let project = core.folder("proj-a");
    let (_, mut orc) = agent(&core, "orc", &project);
    let mut service = McpClient::start_named(core.program(&project), "codex-mcp-client");
    let maker = core.start_program("codex", "maker", &project, json!({}));
    core.start_program("codex", "tester", &project, json!({}));

    let work = |service: &mut McpClient| call_for(service, "chat-1", "my_work", json!({})).0;
    assert!(work(&mut service).contains("call `remember`"));
    let ask = orc.send_tool("ask_agent", json!({ "agent": "maker", "task": "do wait" }));
    core.wait_received("maker", "(Request 1-");
    let received = core.received("maker");
    let (_, number) = received.split_once("(Request ").unwrap();
    let (number, _) = number.split_once(' ').unwrap();
    let reply = |number: &str| json!({ "id": number, "text": "All done" });
    let (refusal, is_error) = call_for(&mut service, "chat-1", "reply", reply("1"));
    assert!(
        is_error && refusal.contains("with the letters"),
        "{refusal}"
    );
    let (told, is_error) = call_for(&mut service, "chat-1", "reply", reply(number));
    assert_eq!(told, "orc has your answer to request 1.");
    assert!(!is_error);
    assert!(orc.tool_result(ask).0.contains("All done"));
    core.let_go("maker");

    // From now on that chat is the maker, and another one of the service is not.
    let task = json!({ "agent": "orc", "task": "do nothing", "wait": false });
    let (asked, _) = call_for(&mut service, "chat-1", "ask_agent", task.clone());
    assert!(asked.contains("comes to you as a message"), "{asked}");
    core.wait_received("orc", "from maker.");
    orc.call_tool("reply", json!({ "id": 2, "text": "Seen" }));
    core.wait_received("maker", "orc answered request 2:\n\nSeen");
    let (list, _) = call_for(&mut service, "chat-1", "list_agents", json!({}));
    let own = list.lines().find(|line| line.contains(&maker)).unwrap();
    assert!(own.contains("you"), "{own}");
    let (other, _) = call_for(&mut service, "chat-2", "ask_agent", task);
    assert!(other.contains("Call check_request"), "{other}");
    core.wait_received("orc", "from codex");

    // It stays known to the next hub.
    core.stop_hub();
    let (list, _) = call_for(&mut service, "chat-1", "list_agents", json!({}));
    let own = list.lines().find(|line| line.contains(&maker)).unwrap();
    assert!(own.contains("you"), "{own}");
}

#[test]
#[ignore = "needs hc"]
fn an_agent_that_does_not_reply_is_reminded_and_then_read() {
    let core = IsolatedCore::start();
    let (_, mut orc) = agent(&core, "orc", &core.folder("proj-a"));
    let (_, mut worker) = agent(&core, "worker", &core.folder("proj-a"));
    let ask = json!({ "agent": "worker", "task": "do nothing" });
    let (answer, _) = orc.call_tool("ask_agent", ask);
    assert!(
        core.received("worker")
            .contains("Request 1 from orc is still open")
    );
    assert!(answer.contains("stopped without answering"), "{answer}");
    assert!(answer.contains("finished nothing"), "{answer}");

    let reply = json!({ "id": 1, "text": "Late" });
    assert!(!worker.call_tool("reply", reply).1);
    let (answer, _) = orc.call_tool("check_request", json!({ "id": 1 }));
    assert!(answer.contains("Late"), "{answer}");
}

#[test]
#[ignore = "needs hc"]
fn requests_wait_for_the_user_and_end_with_the_program() {
    let core = IsolatedCore::start();
    let (_, mut orc) = agent(&core, "orc", &core.folder("proj-a"));
    let _worker = core.run_agent("worker", &core.folder("proj-a"));
    let ask = orc.send_tool("ask_agent", json!({ "agent": "worker", "task": "do ask" }));
    loop {
        let progress = orc.wait_notification("notifications/progress");
        if progress["params"]["message"] == "worker is waiting for the user" {
            break;
        }
    }
    core.let_go("worker");
    let (answer, _) = orc.tool_result(ask);
    assert!(answer.contains("finished ask"), "{answer}");

    let ask = json!({ "agent": "worker", "task": "do exit" });
    let (answer, is_error) = orc.call_tool("ask_agent", ask);
    assert!(
        answer.contains("worker ended before it answered"),
        "{answer}"
    );
    assert!(is_error);
}

#[test]
#[ignore = "needs hc"]
fn a_busy_agent_gets_tasks_one_after_the_other() {
    let core = IsolatedCore::start();
    let (_, mut orc) = agent(&core, "orc", &core.folder("proj-a"));
    let _worker = core.run_agent("worker", &core.folder("proj-a"));
    let first = orc.send_tool("ask_agent", json!({ "agent": "worker", "task": "do wait" }));
    core.wait_received("worker", "do wait");
    let second = orc.send_tool("ask_agent", json!({ "agent": "worker", "task": "do more" }));
    std::thread::sleep(Duration::from_millis(500));
    assert!(!core.received("worker").contains("do more"));
    core.let_go("worker");
    assert!(orc.tool_result(first).0.contains("finished wait"));
    assert!(orc.tool_result(second).0.contains("finished more"));
}

#[test]
#[ignore = "needs hc"]
fn agents_only_know_their_own_project() {
    let core = IsolatedCore::start();
    let (_, mut orc) = agent(&core, "orc", &core.folder("proj-a"));
    let _other = core.run_agent("other", &core.folder("proj-b"));
    let shell = core.rpc_call(
        "terminal.run",
        json!({ "argv": ["/bin/sh"], "name": "shell", "cwd": core.folder("proj-a") }),
    );
    let (list, _) = orc.call_tool("list_agents", json!({}));
    assert!(
        list.contains("- orc (") && list.contains(", you)"),
        "{list}"
    );
    assert!(
        !list.contains("other (") && !list.contains("shell"),
        "{list}"
    );
    for name in ["other", "shell", shell["address"].as_str().unwrap()] {
        let ask = json!({ "agent": name, "task": "do it" });
        let (answer, is_error) = orc.call_tool("ask_agent", ask);
        assert!(is_error, "{answer}");
        assert!(orc.call_tool("stop_agent", json!({ "agent": name })).1);
    }

    let mut outsider = McpClient::start(core.program(&core.folder("proj-b")));
    let (list, _) = outsider.call_tool("list_agents", json!({}));
    assert!(list.contains("- other ("), "{list}");
    let ask = json!({ "agent": "other", "task": "do it" });
    let (answer, _) = outsider.call_tool("ask_agent", ask);
    assert!(answer.contains("finished it"), "{answer}");
}

#[test]
#[ignore = "needs hc"]
fn a_saved_agent_starts_when_it_is_asked() {
    let core = IsolatedCore::start();
    let (_, mut orc) = agent(&core, "orc", &core.folder("proj-a"));
    let tools = orc.call("tools/list", json!({}));
    assert!(
        !tools
            .to_string()
            .contains("Saved agents, started when asked: reviewer")
    );
    let command = format!(
        "RECEIVED='{}' exec /bin/sh '{}'",
        core.received_path("reviewer").display(),
        core.agent_script("agent.sh").display()
    );
    core.save_agent("reviewer", "Reviews code", &command, "You review.");
    tools_naming(&mut orc, "Saved agents, started when asked: reviewer");
    let ask = json!({ "agent": "reviewer", "task": "do check" });
    let (answer, _) = orc.call_tool("ask_agent", ask.clone());
    assert!(answer.contains("finished check"), "{answer}");
    let received = core.received("reviewer");
    assert!(
        received.starts_with("You review.\n\ndo check\n"),
        "{received}"
    );

    // It is still there, so it is not started again.
    orc.call_tool("ask_agent", ask);
    let (list, _) = orc.call_tool("list_agents", json!({}));
    let running = list.split("Saved agents:").next().unwrap();
    assert_eq!(running.matches("- reviewer").count(), 1, "{list}");
    let (stopped, _) = orc.call_tool("stop_agent", json!({ "agent": "reviewer" }));
    assert_eq!(stopped, "reviewer was stopped.");
}

#[test]
#[ignore = "needs hc"]
fn an_agent_that_never_reports_is_ready_when_quiet() {
    let core = IsolatedCore::start();
    let (_, mut orc) = agent(&core, "orc", &core.folder("proj-a"));
    orc.call("tools/list", json!({}));
    let received = core.received_path("quiet");
    let command = format!(
        "read -r line; printf '%s %s' \"$line\" \"$INTENDO_AGENTS_DIR\" > '{}'; sleep 60",
        received.display()
    );
    core.save_agent("quiet", "Says nothing", &command, "");
    tools_naming(&mut orc, "quiet");
    let ask = json!({ "agent": "quiet", "task": "Hello", "wait": false });
    let (answer, is_error) = orc.call_tool("ask_agent", ask);
    assert!(!is_error, "{answer}");
    // Its own tools have to find this hub too.
    let folder = core.root.join("hub");
    core.wait_received("quiet", &format!("Hello {}", folder.display()));
}

#[test]
#[ignore = "needs hc"]
fn an_answer_that_takes_too_long_comes_as_a_message() {
    let core = IsolatedCore::start();
    let (_, mut orc) = agent_with_hold(&core, "orc", &core.folder("proj-a"), "1");
    let (_, mut worker) = agent(&core, "worker", &core.folder("proj-a"));
    let ask = json!({ "agent": "worker", "task": "do wait" });
    let (answer, _) = orc.call_tool("ask_agent", ask);
    assert!(
        answer.contains("worker is still busy with it (request 1)"),
        "{answer}"
    );
    assert_eq!(core.received("orc"), "");
    worker.call_tool("reply", json!({ "id": 1, "text": "It took a while" }));
    core.wait_received("orc", "worker answered request 1:\n\nIt took a while");
}

#[test]
#[ignore = "needs hc"]
fn an_answer_that_nobody_waits_for_any_more_comes_as_a_message() {
    let core = IsolatedCore::start();
    let (_, mut orc) = agent(&core, "orc", &core.folder("proj-a"));
    let (_, mut worker) = agent(&core, "worker", &core.folder("proj-a"));
    let ask = orc.send_tool("ask_agent", json!({ "agent": "worker", "task": "do wait" }));
    core.wait_received("worker", "(Request 1");
    orc.notify("notifications/cancelled", json!({ "requestId": ask }));
    // The tools take one message after the other, so this one comes after it.
    let (_, is_error) = orc.call_tool("list_agents", json!({}));
    assert!(!is_error);
    worker.call_tool("reply", json!({ "id": 1, "text": "Done by now" }));
    core.wait_received("orc", "worker answered request 1:\n\nDone by now");
}

#[test]
#[ignore = "needs hc"]
fn teardown_ends_herdr_before_asking_the_hub_to_leave() {
    let core = IsolatedCore::start();
    let herdr = core.socket_path();
    std::fs::create_dir_all(core.hub().directory()).unwrap();
    let hub = UnixListener::bind(core.hub().socket()).unwrap();
    let stopped = std::thread::spawn(move || {
        let (_client, _) = hub.accept().unwrap();
        UnixStream::connect(herdr).is_err()
    });
    drop(core);
    assert!(
        stopped.join().unwrap(),
        "a terminal could start another hub"
    );
}

#[test]
#[ignore = "needs hc"]
fn a_new_hub_goes_on_where_the_last_one_was() {
    let core = IsolatedCore::start();
    let (_, mut orc) = agent(&core, "orc", &core.folder("proj-a"));
    let (_, mut worker) = agent(&core, "worker", &core.folder("proj-a"));
    let ask = orc.send_tool("ask_agent", json!({ "agent": "worker", "task": "do wait" }));
    core.wait_received("worker", "(Request 1");
    orc.wait_notification("notifications/progress");
    core.stop_hub();
    let reply = json!({ "id": 1, "text": "Still here" });
    let (answer, is_error) = worker.call_tool("reply", reply);
    assert!(!is_error, "{answer}");
    assert!(orc.tool_result(ask).0.contains("Still here"));
    assert_eq!(core.received("worker").matches("(Request 1").count(), 1);
}
