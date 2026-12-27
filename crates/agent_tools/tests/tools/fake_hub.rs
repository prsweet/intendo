//! A hub that only knows what a test tells it and keeps what it is asked. It stands
//! where the tools look for the hub of a Herdr, so they never start a real one.

use std::io::{BufRead as _, BufReader, Read as _, Write as _};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use agent_hub_client::{
    Agent, Asked, Branch, Call, ChangeBranch, ChangePlan, HearUser, Hello, HubLocation, MyWork,
    PROJECT_CHANGED, PROTOCOL, Party, Permitted, Plan, PlanId, ProjectChange, ProjectState,
    ProposePlan, ROLE_VARIABLE, Role, Seat, Step, WatchProject, Welcome, Work,
};
use serde::Serialize;
use serde_json::{Value, json};

/// The terminal that every caller is in.
pub const TERMINAL: &str = "t1";

pub struct FakeHub {
    folder: tempfile::TempDir,
    shared: Arc<Mutex<Shared>>,
}

struct Shared {
    project: ProjectState,
    calls: Vec<(String, Value)>,
    permission: Option<bool>,
    refusal: Option<String>,
    news: Vec<String>,
    watchers: Vec<UnixStream>,
}

fn lock(shared: &Mutex<Shared>) -> MutexGuard<'_, Shared> {
    shared.lock().unwrap_or_else(PoisonError::into_inner)
}

impl FakeHub {
    /// `seat`: where the caller sits.
    pub fn start(mut project: ProjectState, seat: Option<Seat>) -> Self {
        project.connected = true;
        project.agents.push(Agent {
            address: TERMINAL.into(),
            name: "caller".into(),
            seat,
            ..Agent::default()
        });
        // The path of a socket can't be long, which the usual temporary folder is.
        let folder = tempfile::Builder::new()
            .prefix("at-")
            .tempdir_in("/var/tmp")
            .expect("a folder");
        let shared = Arc::new(Mutex::new(Shared {
            project,
            calls: Vec::new(),
            permission: None,
            refusal: None,
            news: Vec::new(),
            watchers: Vec::new(),
        }));
        let hub = Self { folder, shared };
        let herdr = UnixListener::bind(hub.herdr_socket()).unwrap();
        std::thread::spawn(move || {
            for stream in herdr.incoming().flatten() {
                std::thread::spawn(move || terminal_get(stream));
            }
        });
        let location = HubLocation::new(&hub.agents_folder(), hub.herdr_socket());
        std::fs::create_dir_all(location.directory()).expect("make the hub's folder");
        let listener = UnixListener::bind(location.socket()).expect("listen");
        let shared = hub.shared.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let shared = shared.clone();
                std::thread::spawn(move || serve(stream, &shared));
            }
        });
        hub
    }

    fn agents_folder(&self) -> PathBuf {
        self.folder.path().join("agents")
    }

    fn herdr_socket(&self) -> PathBuf {
        self.folder.path().join("herdr.sock")
    }

    /// What has to be set for the tools of the caller.
    pub fn environment(&self, role: Option<Role>) -> Vec<(&'static str, String)> {
        let text = |path: &Path| path.to_string_lossy().into_owned();
        let mut environment = vec![
            ("INTENDO_AGENTS_DIR", text(&self.agents_folder())),
            ("INTENDO_HOME", text(self.folder.path())),
            ("HC_TERMINAL_SOCKET", text(&self.herdr_socket())),
            ("HC_TERMINAL_ID", TERMINAL.to_owned()),
        ];
        if let Some(role) = role {
            environment.push((ROLE_VARIABLE, role.id().to_owned()));
        }
        environment
    }

    pub fn set_up(&self, mut command: Command, role: Option<Role>) -> Command {
        command
            .envs(self.environment(role))
            .env("HOME", self.folder.path())
            .current_dir(self.folder.path());
        command
    }

    /// Everything that was asked with this method.
    pub fn calls<C: Call>(&self) -> Vec<C> {
        let calls = lock(&self.shared).calls.clone();
        let calls = calls.into_iter().filter(|(method, _)| method == C::METHOD);
        calls
            .map(|(_, call)| serde_json::from_value(call).expect("a call as in the contract"))
            .collect()
    }

    pub fn answer_permissions(&self, allowed: Option<bool>) {
        lock(&self.shared).permission = allowed;
    }

    /// The next plan is refused with these words.
    pub fn refuse_next_plan(&self, why: &str) {
        lock(&self.shared).refusal = Some(why.to_owned());
    }

    /// What the user did, to be told once.
    pub fn user_did(&self, news: &str) {
        lock(&self.shared).news.push(news.to_owned());
    }

    pub fn change(&self, change: ProjectChange) {
        let mut shared = lock(&self.shared);
        shared.project.apply(change.clone());
        let message = json!({ "jsonrpc": "2.0", "method": PROJECT_CHANGED, "params": change });
        // Whoever has gone does not have to hear of it.
        shared
            .watchers
            .retain_mut(|watcher| writeln!(watcher, "{message}").is_ok());
    }
}

fn terminal_get(mut stream: UnixStream) {
    let mut input = BufReader::new(stream.try_clone().unwrap());
    input.read_line(&mut String::new()).unwrap();
    writeln!(stream, "{}", json!({"id":0,"result":{"framed":true}})).unwrap();
    let mut header = [0; 9];
    input.read_exact(&mut header).unwrap();
    let mut payload = vec![0; u32::from_le_bytes(header[5..].try_into().unwrap()) as usize];
    input.read_exact(&mut payload).unwrap();
    let call: Value = serde_json::from_slice(&payload).unwrap();
    assert_eq!(call["method"], "terminal.get");
    let address = call["params"]["terminal"].as_str().unwrap();
    let pid = match address {
        "no-pid" => None,
        "other" => Some(2),
        _ => {
            let session = rustix::process::getsid(None).unwrap();
            Some(session.as_raw_nonzero().get())
        }
    };
    let state = if address == "finished" {
        "finished"
    } else {
        "live"
    };
    let payload = serde_json::to_vec(&json!({"id":call["id"],"result":{
        "address":address, "state":state, "pid":pid
    }}))
    .unwrap();
    header[5..].copy_from_slice(&(payload.len() as u32).to_le_bytes());
    stream.write_all(&header).unwrap();
    stream.write_all(&payload).unwrap();
}

fn serve(stream: UnixStream, shared: &Mutex<Shared>) {
    let mut output = stream.try_clone().expect("share the socket");
    for line in BufReader::new(stream).lines() {
        let Ok(line) = line else { return };
        let message: Value = serde_json::from_str(&line).expect("a message");
        let method = message["method"].as_str().expect("a method");
        let mut shared = lock(shared);
        shared
            .calls
            .push((method.to_owned(), message["params"].clone()));
        let result = match shared.answer(method, message["params"].clone()) {
            Ok(result) => json!({ "id": message["id"], "result": result }),
            Err(error) => json!({ "id": message["id"], "error": { "message": error } }),
        };
        if writeln!(output, "{result}").is_err() {
            return;
        }
        if method == WatchProject::METHOD {
            let watcher = output.try_clone().expect("share the socket");
            shared.watchers.push(watcher);
        }
    }
}

fn read<C: Call>(call: Value) -> C {
    serde_json::from_value(call).expect("a call as in the contract")
}

fn reply<C: Call>(reply: C::Reply) -> Result<Value, String>
where
    C::Reply: Serialize,
{
    serde_json::to_value(reply).map_err(|error| error.to_string())
}

impl Shared {
    fn answer(&mut self, method: &str, call: Value) -> Result<Value, String> {
        match method {
            Hello::METHOD => reply::<Hello>(Welcome {
                protocol: PROTOCOL,
                restarting: false,
            }),
            WatchProject::METHOD => reply::<WatchProject>(self.project.clone()),
            agent_hub_client::ChatTerminals::METHOD => Ok(json!([])),
            ProposePlan::METHOD => {
                if let Some(refusal) = self.refusal.take() {
                    return Err(refusal);
                }
                let ProposePlan {
                    title,
                    branches,
                    why_team,
                    asked: _,
                } = read(call);
                let plan = Plan {
                    why_team,
                    ..Plan::new(
                        PlanId(self.project.plans.len() as u64 + 1),
                        self.project.project.clone(),
                        title,
                        Party {
                            address: Some(TERMINAL.into()),
                            name: "caller".into(),
                        },
                        0,
                        branches.into_iter().map(Branch::new).collect(),
                    )
                };
                self.project.plans.push(plan.clone());
                reply::<ProposePlan>(plan)
            }
            ChangePlan::METHOD => {
                let ChangePlan { id, .. } = read(call);
                let plan = self.project.plans.iter().find(|plan| plan.id == id);
                reply::<ChangePlan>(plan.cloned().ok_or("there is no such plan")?)
            }
            HearUser::METHOD => reply::<HearUser>(std::mem::take(&mut self.news)),
            ChangeBranch::METHOD => {
                let ChangeBranch { steps, .. } = read(call);
                let seat = self.project.agent(TERMINAL).and_then(|it| it.seat.clone());
                let Some(Seat::BranchManager { plan, branch }) = seat else {
                    return Err("you don't lead a branch".to_owned());
                };
                let plan = self.project.plans.iter_mut().find(|it| it.id == plan);
                let plan = plan.ok_or("there is no such plan")?;
                for it in plan.branches.iter_mut().filter(|it| it.id == branch) {
                    it.steps = steps.iter().cloned().map(Step::new).collect();
                }
                reply::<ChangeBranch>(plan.clone())
            }
            "plan.decide_branch" | "plan.decide_step" => {
                serde_json::to_value(self.project.plans.first()).map_err(|error| error.to_string())
            }
            "work.finish" | "work.remember" => Ok(Value::Null),
            MyWork::METHOD => reply::<MyWork>(Work {
                text: "You review step `api`.".into(),
            }),
            "work.ask" => {
                serde_json::to_value(Asked { manager: None }).map_err(|error| error.to_string())
            }
            "work.tell" => serde_json::to_value(Party {
                address: None,
                name: "worker".into(),
            })
            .map_err(|error| error.to_string()),
            "permission.ask" => serde_json::to_value(Permitted {
                allowed: self.permission,
            })
            .map_err(|error| error.to_string()),
            _ => Err(format!("this hub does not know {method}")),
        }
    }
}

#[test]
fn a_chat_is_only_in_the_live_terminal_that_it_runs_in() {
    use crate::mcp_client::{McpClient, program};
    use agent_hub_client::ClientKind;
    for address in [TERMINAL, "finished", "other", "no-pid"] {
        let hub = FakeHub::start(ProjectState::default(), None);
        let mut command = hub.set_up(program(), None);
        command.env("HC_TERMINAL_ID", address);
        let mut client = McpClient::start(command);
        client.call_tool("list_agents", json!({}));
        match &hub.calls::<Hello>()[0].client {
            ClientKind::AgentTools { terminal } => {
                assert_eq!(address, TERMINAL);
                assert_eq!(terminal, address);
            }
            ClientKind::Assistant { name, directory } => {
                assert_ne!(address, TERMINAL);
                assert_eq!(name, "test");
                assert_eq!(directory, &hub.folder.path().canonicalize().unwrap());
            }
            ClientKind::Editor => panic!("no editor"),
        }
    }
}
