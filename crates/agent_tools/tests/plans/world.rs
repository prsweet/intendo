//! A project with its own Herdr, hub and `~/.intendo`, and the user in front of it,
//! who does what the editor does and looks at what there is afterwards.

// Whoever runs these waits for git and the hub.
#![allow(clippy::disallowed_methods)]

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant};

use agent_hub_client::{
    AgentChoice, AnswerPermission, Branch, BranchDecision, BranchId, BranchState, Call,
    ChooseAgent, ChosenAgent, ClientKind, DecideBranch, DecidePlan, DecideStep, Decision,
    HubClient, HubEvent, MANAGER_WINDOW_VARIABLE, Merging, Need, Plan, PlanState, ProjectState,
    Refusal, Seat, StartManager, Step, StepDecision, StepId, WatchProject,
};
use futures::StreamExt as _;
use futures::executor::block_on;
use serde_json::{Value, json};

use crate::isolated_core::IsolatedCore;
use crate::stand_in;

mod versions;
pub use versions::Version;

enum Editor {
    Six(versions::Six),
    Current(HubClient),
}

/// How long anything may take.
const LIMIT: Duration = Duration::from_secs(60);

pub enum ManagerWindow {
    Off,
    On,
}

pub struct World {
    pub core: IsolatedCore,
    /// The user's git project.
    pub project: PathBuf,
    hub: Option<Child>,
    manager_window: ManagerWindow,
    client: Option<Editor>,
    events: Option<Receiver<HubEvent>>,
    pub state: ProjectState,
}

impl World {
    /// A project with one commit, and these saved agents, which all are the stand-in.
    pub fn new() -> Self {
        Self::start(ManagerWindow::Off)
    }

    pub fn start(manager_window: ManagerWindow) -> Self {
        let mut world = Self::prepare(manager_window);
        world.start_hub();
        world
    }

    fn prepare(manager_window: ManagerWindow) -> Self {
        let core = IsolatedCore::start();
        stand_in::install(&core);
        let saved = ["manager", "lead", "writer", "checker", "looker"].map(|name| (name, "claude"));
        for (name, cli) in saved.into_iter().chain([("locked", "opencode")]) {
            let folder = core.folder(&format!("home/agents/{name}"));
            let content = format!("---\ndescription: Does what it is told\ncli: {cli}\n---\n");
            std::fs::write(folder.join("agent.md"), content).expect("write the agent");
        }
        let project = core.folder("shop");
        let world = Self {
            core,
            project,
            hub: None,
            manager_window,
            client: None,
            events: None,
            state: ProjectState::default(),
        };
        world.git(&["init", "--quiet", "--initial-branch", "main"]);
        world.git(&["config", "user.name", "Test"]);
        world.git(&["config", "user.email", "test@example.com"]);
        world.commit("README.md", "A shop\n", "Begin");
        world
    }

    /// The hub of this Herdr, started and watched as the editor does.
    pub fn start_hub(&mut self) {
        self.start_current(Path::new(crate::mcp_client::PROGRAM));
    }

    fn spawn_hub(&self, program: &Path) -> Child {
        let location = self.core.hub();
        let mut command = self
            .core
            .in_project(crate::mcp_client::program_at(program), &self.core.root);
        // A real login shell can put the user's programs ahead of the stand-ins.
        #[cfg(target_os = "macos")]
        command.env("SHELL", self.core.root.join("bin/login-shell"));
        if let ManagerWindow::On = self.manager_window {
            command.env(MANAGER_WINDOW_VARIABLE, "1");
        }
        command
            .arg("hub")
            .arg("--herdr-socket")
            .arg(location.herdr_socket())
            .arg("--directory")
            .arg(location.directory())
            .stdin(Stdio::null())
            .stdout(Stdio::null());
        command.spawn().expect("start the hub")
    }

    fn start_current(&mut self, program: &Path) {
        let mut hub = self.spawn_hub(program);
        let location = self.core.hub();
        let deadline = Instant::now() + LIMIT;
        let (client, mut events) = loop {
            match HubClient::connect(&location.socket(), &ClientKind::Editor) {
                Ok(connected) => break connected,
                Err(error) => {
                    // Ours leaves if the tools of an agent have started one meanwhile.
                    let ended = hub.try_wait().expect("look at the hub");
                    assert!(
                        Instant::now() < deadline,
                        "no hub, ours ended with {ended:?}: {error:#}"
                    );
                    std::thread::sleep(Duration::from_millis(20));
                }
            }
        };
        let (sender, received) = mpsc::channel();
        std::thread::spawn(move || {
            while let Some(event) = block_on(events.next()) {
                if sender.send(event).is_err() {
                    break;
                }
            }
        });
        self.hub = Some(hub);
        self.events = Some(received);
        self.client = Some(Editor::Current(client));
        self.watch();
    }

    fn watch(&mut self) {
        self.state = self
            .call(WatchProject {
                directory: Some(self.project.clone()),
            })
            .expect("watch the project");
    }

    /// As if it crashed.
    pub fn kill_hub(&mut self) {
        self.client = None;
        self.events = None;
        if let Some(mut hub) = self.hub.take() {
            hub.kill().expect("kill the hub");
            hub.wait().expect("wait for the hub");
        }
    }

    pub fn call<C: Call + Send + 'static>(&self, call: C) -> anyhow::Result<C::Reply>
    where
        C::Reply: Send + 'static,
    {
        let client = match self.client.as_ref().expect("the hub runs") {
            Editor::Six(editor) => return editor.call(call),
            Editor::Current(client) => client.clone(),
        };
        let (sender, reply) = mpsc::channel();
        std::thread::spawn(move || sender.send(block_on(client.call(call))));
        match reply.recv_timeout(LIMIT) {
            Ok(reply) => reply,
            Err(_) => panic!("{} was not answered.\n{}", C::METHOD, self.report()),
        }
    }

    /// Waits until `found` finds something, as the hub tells what changes.
    pub fn wait<T>(&mut self, what: &str, mut found: impl FnMut(&Self) -> Option<T>) -> T {
        let deadline = Instant::now() + LIMIT;
        loop {
            if matches!(self.client, Some(Editor::Six(_))) {
                self.watch();
            }
            while let Some(Ok(event)) = self.events.as_ref().map(Receiver::try_recv) {
                if let HubEvent::ProjectChanged(change) = event {
                    self.state.apply(change);
                }
            }
            if let Some(found) = found(self) {
                return found;
            }
            assert!(
                Instant::now() < deadline,
                "it never came to this: {what}\n{}",
                self.report()
            );
            // Not everything that a test waits for is something that the hub tells.
            std::thread::sleep(Duration::from_millis(30));
        }
    }

    /// Everything that may help to understand a failure.
    pub fn report(&self) -> String {
        let state = serde_json::to_string_pretty(&(&self.state.agents, &self.state.plans))
            .unwrap_or_default();
        let log = std::fs::read_to_string(self.core.hub().log()).unwrap_or_default();
        let journals = self
            .journals()
            .iter()
            .map(|(address, journal)| {
                let entries = journal.iter().map(|entry| {
                    let mut entry = entry.clone();
                    // The long parts that hide what happened.
                    if let Some(entry) = entry.as_object_mut() {
                        entry.remove("standing");
                        entry.remove("started");
                    }
                    entry.to_string()
                });
                format!("== {address}\n{}", entries.collect::<Vec<_>>().join("\n"))
            })
            .collect::<Vec<_>>()
            .join("\n");
        format!("{state}\n{journals}\n== hub.log\n{log}")
    }

    /// Every agent that there ever was, with what it wrote down.
    pub fn journals(&self) -> Vec<(String, Vec<Value>)> {
        let Ok(folder) = std::fs::read_dir(self.core.root.join(".heard")) else {
            return Vec::new();
        };
        let mut journals = folder
            .map(|entry| {
                let path = entry.expect("a journal").path();
                let address = path.file_stem().expect("a name").to_string_lossy();
                (
                    address.clone().into_owned(),
                    stand_in::journal(&self.core, &address),
                )
            })
            .collect::<Vec<_>>();
        journals.sort_by(|a, b| a.0.cmp(&b.0));
        journals
    }

    /// The texts that whoever had this role was told, the first included.
    pub fn told(&self, role: &str) -> Vec<String> {
        self.entries(role, "told")
    }

    /// What came of the orders of whoever had this role: the order, then the answer.
    pub fn answers(&self, role: &str, order: &str) -> Vec<String> {
        let journals = self.journals();
        let of_role = journals.iter().filter(|(_, journal)| is_of(journal, role));
        of_role
            .flat_map(|(_, journal)| journal)
            .filter(|entry| {
                entry["did"]
                    .as_str()
                    .is_some_and(|did| did.starts_with(order))
            })
            .filter_map(|entry| entry["answer"].as_str().map(str::to_owned))
            .collect()
    }

    fn entries(&self, role: &str, key: &str) -> Vec<String> {
        let journals = self.journals();
        let of_role = journals.iter().filter(|(_, journal)| is_of(journal, role));
        of_role
            .flat_map(|(_, journal)| journal)
            .filter_map(|entry| entry[key].as_str().map(str::to_owned))
            .collect()
    }

    /// Starts the project manager, as the button in the app does.
    pub fn start_manager(&mut self) -> String {
        let who = AgentChoice::saved("manager");
        let started = self
            .call(StartManager {
                directory: self.project.clone(),
                who,
            })
            .expect("start the manager");
        self.wait("the manager is idle", |world| {
            let record = world
                .core
                .rpc_call("terminal.get", json!({ "terminal": started.address }));
            (record["status"]["state"] == "idle").then_some(())
        });
        started.address
    }

    /// What the user types into the terminal of an agent.
    pub fn say(&self, address: &str, text: &str) {
        let message = json!({ "terminal": address, "text": text });
        self.core.rpc_call("terminal.send", message);
    }

    /// The user answers a question that is open in the terminal. Herdr keeps anything else out
    /// of it, as text could pick an answer.
    pub fn answer(&self, address: &str, text: &str) {
        let message = json!({ "terminal": address, "text": text, "force": true });
        self.core.rpc_call("terminal.send", message);
    }

    /// The user tells a fresh project manager to propose this plan.
    pub fn propose(&mut self, plan: Value) -> Plan {
        let manager = self.start_manager();
        self.say(
            &manager,
            &format!("Please do this.\n> call propose_plan {plan}"),
        );
        self.wait("a plan is proposed", |world| {
            world.state.plans.first().cloned()
        })
    }

    pub fn decide(&self, plan: &Plan, decision: Decision) {
        self.call(DecidePlan {
            about: plan.proposed(),
            id: plan.id,
            decision,
        })
        .expect("decide about the plan");
    }

    pub fn approve(&self, plan: &Plan) {
        self.decide(
            plan,
            Decision::Approve {
                choices: Vec::new(),
                limits: BTreeMap::new(),
            },
        );
    }

    fn revision(&self, plan: &Plan, branch: &str) -> u64 {
        let project = self
            .call(agent_hub_client::WatchProject {
                directory: Some(self.project.clone()),
            })
            .unwrap();
        let current = project
            .plans
            .iter()
            .find(|current| current.id == plan.id)
            .unwrap();
        find_branch(current, branch).unwrap().revision
    }

    pub fn decide_branch(&self, plan: &Plan, branch: &str, decision: BranchDecision) {
        self.call(DecideBranch {
            revision: self.revision(plan, branch),
            plan: plan.id,
            branch: BranchId(branch.into()),
            decision,
        })
        .expect("decide about the branch");
    }

    pub fn decide_step(&self, plan: &Plan, branch: &str, step: &str, decision: StepDecision) {
        self.call(DecideStep {
            revision: self.revision(plan, branch),
            plan: plan.id,
            branch: BranchId(branch.into()),
            step: StepId(step.into()),
            decision,
        })
        .expect("decide about the step");
    }

    /// Gives a step of a running plan to a saved agent.
    pub fn hand_over(&self, plan: &Plan, branch: &str, step: &str, to: &str) {
        self.call(ChooseAgent {
            revision: self.revision(plan, branch),
            plan: plan.id,
            chosen: ChosenAgent {
                branch: BranchId(branch.into()),
                step: Some(StepId(step.into())),
                who: AgentChoice::saved(to),
            },
        })
        .expect("give the step to somebody else");
    }

    /// The address of the agent that does this step now.
    pub fn works_on(&mut self, branch: &str, step: &str) -> String {
        self.wait_plan(&format!("somebody works on {branch}/{step}"), |plan| {
            let step = find_branch(plan, branch)?.step(&StepId(step.into()))?;
            step.agent.as_ref()?.address.clone()
        })
    }

    /// A file that orders can wait for, which `release` creates.
    pub fn flag(&self, name: &str) -> PathBuf {
        self.core.root.join(name)
    }

    pub fn release(&self, name: &str) {
        std::fs::write(self.flag(name), "").expect("write a flag");
    }

    pub fn answer_permission(&self, id: u64, allow: bool) {
        self.call(AnswerPermission { id, allow })
            .expect("answer the permission");
    }

    /// Waits until `plan` is as `found` wants it.
    pub fn wait_plan<T>(&mut self, what: &str, found: impl Fn(&Plan) -> Option<T>) -> T {
        self.wait(what, |world| world.state.plans.first().and_then(&found))
    }

    pub fn wait_branch(&mut self, branch: &str, what: &str, is: impl Fn(&BranchState) -> bool) {
        self.wait_plan(&format!("{branch} is {what}"), |plan| {
            find_branch(plan, branch)
                .filter(|branch| is(&branch.state))
                .map(drop)
        });
    }

    pub fn wait_ready(&mut self, branch: &str) {
        self.wait_branch(branch, "ready", |state| {
            matches!(state, BranchState::Ready { .. })
        });
    }

    pub fn wait_step(&mut self, branch: &str, step: &str, what: &str, is: impl Fn(&Step) -> bool) {
        self.wait_plan(&format!("{branch}/{step} is {what}"), |plan| {
            let step = find_branch(plan, branch)?.step(&StepId(step.into()))?;
            is(step).then_some(())
        });
    }

    /// Merges, and waits until it is done.
    pub fn merge(&mut self, plan: &Plan, branch: &str) {
        self.decide_branch(plan, branch, BranchDecision::Merge);
        self.wait_branch(branch, "merged", |state| {
            matches!(state, BranchState::Merged { .. })
        });
    }

    /// Tries to merge, and waits until it is clear that nothing was merged.
    pub fn refused(&mut self, plan: &Plan, branch: &str) -> Refusal {
        self.decide_branch(plan, branch, BranchDecision::Merge);
        self.wait_plan(
            &format!("{branch} is not merged"),
            |plan| match find_branch(plan, branch)?.merging()? {
                Merging::Refused(refusal) => Some(refusal.clone()),
                Merging::Checking | Merging::Joining { .. } => None,
            },
        )
    }

    /// Waits until some agent needs the user for something that `wanted` accepts.
    pub fn wait_need<T>(&mut self, what: &str, wanted: impl Fn(&Need) -> Option<T>) -> T {
        self.wait(what, |world| {
            world
                .state
                .agents
                .iter()
                .find_map(|agent| match &agent.status {
                    agent_hub_client::AgentStatus::NeedsUser(need) => wanted(need),
                    _ => None,
                })
        })
    }

    /// Runs git in the user's project and returns what it says.
    pub fn git(&self, arguments: &[&str]) -> String {
        self.try_git(arguments)
            .unwrap_or_else(|error| panic!("{error}"))
    }

    fn try_git(&self, arguments: &[&str]) -> Result<String, String> {
        let mut command = Command::new("git");
        // Inherited GIT_DIR and config overrides can point outside this test even with -C.
        command
            .env_clear()
            .env("PATH", self.core.path())
            .arg("-C")
            .arg(&self.project)
            .args(arguments)
            .env("HOME", &self.core.root)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .stdin(Stdio::null());
        let output = command.output().expect("run git");
        if output.status.success() {
            Ok(String::from_utf8_lossy(&output.stdout).trim().to_owned())
        } else {
            let error = String::from_utf8_lossy(&output.stderr);
            Err(format!("git {arguments:?}: {error}"))
        }
    }

    /// Writes a file of the project and commits it.
    pub fn commit(&self, file: &str, content: &str, message: &str) {
        std::fs::write(self.project.join(file), content).expect("write a file");
        self.git(&["add", file]);
        self.git(&["commit", "--quiet", "-m", message]);
    }

    pub fn file(&self, name: &str) -> Option<String> {
        std::fs::read_to_string(self.project.join(name)).ok()
    }

    /// The titles of the commits of `main`, the oldest first, without the merges.
    pub fn commits(&self) -> Vec<String> {
        let log = self.git(&["log", "--no-merges", "--reverse", "--format=%s", "main"]);
        log.lines().map(str::to_owned).collect()
    }

    /// Nothing of the plan is left: no folder, git branch, agent or session folder.
    /// The project manager is the one that stays. The hub removes all this after it
    /// has said that a branch is merged, so it takes a moment.
    pub fn assert_cleaned_up(&mut self) {
        let deadline = Instant::now() + LIMIT;
        self.wait("nothing is left of the plan", |world| {
            let left = world.left_over();
            if left.is_empty() {
                return Some(());
            }
            assert!(Instant::now() < deadline, "still there: {left:#?}");
            None
        });
    }

    fn left_over(&self) -> Vec<String> {
        let mut left = Vec::new();
        for agent in &self.state.agents {
            if agent.seat != Some(Seat::ProjectManager) {
                left.push(format!("agent {}", agent.name));
            }
        }
        let branches = self.git(&["for-each-ref", "--format=%(refname:short)", "refs/heads"]);
        let branches = branches.lines().filter(|branch| *branch != "main");
        left.extend(branches.map(|branch| format!("git branch {branch}")));
        // Git fails if it looks while the hub removes the last one.
        match self.try_git(&["worktree", "list"]) {
            Ok(worktrees) => left.extend(
                worktrees
                    .lines()
                    .skip(1)
                    .map(|line| format!("worktree {line}")),
            ),
            Err(error) => left.push(error),
        }

        let projects = self.core.root.join("home/projects");
        let folders = walk(&projects, &|path| {
            path.parent()
                .is_some_and(|parent| parent.ends_with("worktrees"))
        });
        left.extend(folders.iter().map(|folder| format!("folder {folder:?}")));
        for (address, journal) in self.journals() {
            let session = session_of(&journal);
            if !is_of(&journal, "project-manager") && session.exists() {
                left.push(format!("session folder of {address}: {session:?}"));
            }
        }
        left
    }
}

impl Drop for World {
    fn drop(&mut self) {
        // Herdr ends the agents first. The tools of one that is still there would
        // start another hub as soon as this one is gone.
        let stopped = self.core.run_hc(&["server", "stop"]);
        if !stopped.status.success() {
            eprintln!("warning: stopping Herdr failed: {stopped:?}");
        }
        self.core.stop_hub();
        if let Some(mut hub) = self.hub.take()
            && !matches!(hub.try_wait(), Ok(Some(_)))
        {
            hub.kill().ok();
            hub.wait().ok();
        }
    }
}

/// The folder of the files that this agent was pointed to when it was started.
fn session_of(journal: &[Value]) -> PathBuf {
    let started = journal
        .first()
        .and_then(|first| first["started"].as_array());
    let mut arguments = started.into_iter().flatten().filter_map(Value::as_str);
    arguments.find(|argument| *argument == "--mcp-config");
    let config = arguments.next().expect("it was given our tools");
    Path::new(config).parent().expect("a folder").to_path_buf()
}

fn is_of(journal: &[Value], role: &str) -> bool {
    journal.first().is_some_and(|first| first["role"] == role)
}

pub fn find_branch<'a>(plan: &'a Plan, id: &str) -> Option<&'a Branch> {
    plan.branch(&BranchId(id.into()))
}

pub fn is_running(plan: &Plan) -> bool {
    plan.state == PlanState::Running
}

/// Every folder below `top` that `wanted` picks.
fn walk(top: &Path, wanted: &dyn Fn(&Path) -> bool) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(top) else {
        return Vec::new();
    };
    let mut found = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            if wanted(&path) {
                found.push(path);
            } else {
                found.extend(walk(&path, wanted));
            }
        }
    }
    found
}
