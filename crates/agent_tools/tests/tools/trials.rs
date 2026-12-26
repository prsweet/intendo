//! Real AIs with the words that they get from us: the texts of the roles, the tools and
//! what those answer. Each trial costs a little money, so they only run by hand:
//!
//! ```sh
//! INTENDO_TRIAL_CLIS=claude,codex,agy cargo test -p agent_tools --test tools -- \
//!     trials --ignored --nocapture --test-threads 1
//! ```
//!
//! Nothing of the user's is touched: the project is thrown away, the hub is not a real
//! one, and the CLIs run without the user's own settings where they can.
// Whoever runs these waits for the CLIs.
#![allow(clippy::disallowed_methods)]

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Instant;

use agent_hub_client::{
    AgentChoice, Base, Branch, BranchDraft, BranchId, ChangeBranch, Finish, InstalledCli, Model,
    MyWork, Party, Plan, PlanId, PlanState, ProjectState, ProposePlan, Role, SavedAgent, Seat,
    StepDraft, StepId, StepKind, Verdict,
};
use serde_json::{Value, json};

use crate::fake_hub::FakeHub;

struct Trial {
    hub: FakeHub,
    role: Role,
    folder: tempfile::TempDir,
}

impl Trial {
    fn new(role: Role, seat: Seat, plans: Vec<Plan>) -> Self {
        let project = ProjectState {
            project: "shop".into(),
            clis: vec![InstalledCli {
                id: "claude".into(),
                name: "Claude Code".into(),
                roles: vec![
                    Role::BranchManager,
                    Role::Writer,
                    Role::Reviewer,
                    Role::Tester,
                    Role::Reader,
                ],
                models: Some(vec![Model {
                    efforts: vec!["low".into(), "high".into()],
                    ..Model::new("haiku", "Haiku")
                }]),
                account: None,
            }],
            saved: vec![
                saved("writer", "Writes code and texts"),
                saved("reviewer", "Reads changes and finds mistakes"),
                saved("lead", "Leads a branch"),
            ],
            plans,
            ..ProjectState::default()
        };
        let trial = Self {
            hub: FakeHub::start(project, Some(seat)),
            role,
            folder: tempfile::tempdir().expect("a folder"),
        };
        trial.write(
            "README.md",
            "# Shop\n\nA small shop that you can acess by HTTP.\n",
        );
        trial.write(
            "src/price.py",
            "def total(prices, discount):\n    return sum(prices) * (1 - discount)\n",
        );
        trial.write(
            "src/orders.py",
            "ORDERS = []\n\n\ndef add(order):\n    ORDERS.append(order)\n",
        );
        trial.write(
            "src/export.py",
            "def to_csv(rows):\n    return '\\n'.join(','.join(row) for row in rows)\n",
        );
        trial.write(
            "ISSUES.md",
            "# Issues\n\n\
             1. `total` in src/price.py takes a discount above 1 and returns a negative price.\n\
             2. Orders in src/orders.py are lost when the shop restarts. They have to be stored.\n\
             3. `to_csv` in src/export.py breaks when a value has a comma or a quote in it.\n",
        );
        trial.git(&["init", "--quiet"]);
        trial.commit("Begin");
        trial
    }

    fn manager() -> Self {
        Self::new(Role::ProjectManager, Seat::ProjectManager, Vec::new())
    }

    fn write(&self, path: &str, text: &str) {
        let path = self.folder.path().join(path);
        std::fs::create_dir_all(path.parent().expect("its folder")).expect("make its folder");
        std::fs::write(path, text).expect("write a file of the project");
    }

    fn commit(&self, message: &str) {
        self.git(&["add", "--all"]);
        let who = ["-c", "user.name=Trial", "-c", "user.email=trial@localhost"];
        self.git(&[&who[..], &["commit", "--quiet", "-m", message]].concat());
    }

    fn git(&self, arguments: &[&str]) {
        let mut git = Command::new("git");
        git.args(arguments).current_dir(self.folder.path());
        assert!(git.status().expect("run git").success(), "{arguments:?}");
    }

    /// What it answers at the end.
    fn says(&self, cli: &str, message: &str) -> String {
        let session = tempfile::tempdir().expect("a folder");
        let started = Instant::now();
        let output = self
            .command(cli, session.path(), message)
            .current_dir(self.folder.path())
            .stdin(Stdio::null())
            .output()
            .expect("run the CLI");
        let said = String::from_utf8_lossy(&output.stdout).trim().to_owned();
        println!(
            "== {cli} as {}, {} s: {message}\n{said}\n",
            self.role.id(),
            started.elapsed().as_secs()
        );
        assert!(
            output.status.success(),
            "{cli} failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        said
    }

    /// A CLI that answers one message and ends, with the least that it can cost.
    fn command(&self, cli: &str, session: &Path, message: &str) -> Command {
        let role = self.role.instructions();
        let program = env!("CARGO_BIN_EXE_intendo-agents");
        let environment = self.hub.environment(Some(self.role));
        let environment: serde_json::Map<_, _> = environment
            .into_iter()
            .map(|(name, value)| (name.to_owned(), Value::from(value)))
            .collect();
        let servers = json!({
            "mcpServers": { "intendo": { "command": program, "args": [], "env": environment } }
        });
        let mut command = Command::new(cli);
        for (name, _) in std::env::vars_os() {
            // Whoever runs this may be an agent, in a Herdr that others work in.
            let name = name.to_string_lossy();
            if name.starts_with("HC_") || name.starts_with("CLAUDE") {
                command.env_remove(&*name);
            }
        }
        match cli {
            "claude" => {
                let file = write(session.join("mcp.json"), &servers.to_string());
                let reading = "Read,Grep,Glob,Bash(git diff:*),Bash(git log:*),Bash(git show:*)";
                command
                    .args(["-p", message, "--model", "haiku", "--effort", "low"])
                    .args(["--append-system-prompt", role, "--no-session-persistence"])
                    .args(["--strict-mcp-config", "--setting-sources", ""])
                    .args(["--tools", "Read,Grep,Glob,Bash"])
                    .args(["--permission-mode", "dontAsk"])
                    .args(["--allowedTools", &format!("mcp__intendo,{reading}")])
                    .arg("--mcp-config")
                    .arg(file);
            }
            "codex" => {
                // Texts are written the same way in JSON and TOML.
                let text = |text: &str| Value::from(text).to_string();
                let server = "mcp_servers.intendo";
                let environment: Vec<_> = environment
                    .iter()
                    .map(|(name, value)| format!("{name}={value}"))
                    .collect();
                command
                    .args(["exec", "--ephemeral", "--ignore-user-config"])
                    .args(["--sandbox", "read-only", "--model", "gpt-5.6-luna"]);
                for setting in [
                    "model_reasoning_effort=\"low\"".to_owned(),
                    format!("developer_instructions={}", text(role)),
                    format!("{server}.command={}", text(program)),
                    format!("{server}.env={{{}}}", environment.join(",")),
                    format!("{server}.default_tools_approval_mode=\"approve\""),
                ] {
                    command.args(["-c", &setting]);
                }
                command.arg(message);
            }
            "agy" => {
                let plugin = session.join(".agents/plugins/intendo");
                std::fs::create_dir_all(plugin.join("rules")).expect("make the plugin");
                write(plugin.join("plugin.json"), r#"{"name":"intendo"}"#);
                write(plugin.join("mcp_config.json"), &servers.to_string());
                write(plugin.join("rules/AGENTS.md"), role);
                let settings = json!({
                    "trustedWorkspaces": [self.folder.path(), session],
                    "permissions": { "allow": ["mcp(intendo_intendo/*)"] },
                });
                command
                    .args(["--model", "gemini-helium-low", "--sandbox", "--add-dir"])
                    .arg(session)
                    .args(["--settings", &settings.to_string(), "-p", message]);
            }
            _ => panic!("there is no trial with {cli}"),
        }
        command
    }

    /// The only plan that was proposed.
    fn plan(&self) -> ProposePlan {
        let mut plans = self.hub.calls::<ProposePlan>();
        println!("{plans:#?}");
        assert_eq!(plans.len(), 1, "it proposes one plan");
        let branches = plans.iter().flat_map(|plan| &plan.branches);
        self.assert_right_folder(branches.flat_map(|branch| &branch.steps));
        plans.remove(0)
    }

    /// Everybody works in a folder of their own, and not in the one of the project.
    fn assert_right_folder<'a>(&self, steps: impl Iterator<Item = &'a StepDraft>) {
        let project = self.folder.path().file_name().expect("its name");
        let project = project.to_string_lossy();
        for step in steps {
            assert!(!step.task.contains(&*project), "{}", step.task);
        }
    }

    fn assert_nothing_changed(&self) {
        let mut git = Command::new("git");
        git.args(["status", "--porcelain"]);
        let output = git.current_dir(self.folder.path()).output();
        let changes = output.expect("run git").stdout;
        assert_eq!(String::from_utf8_lossy(&changes), "");
    }
}

fn write(path: PathBuf, text: &str) -> PathBuf {
    std::fs::write(&path, text).expect("write a file of the session");
    path
}

fn saved(name: &str, purpose: &str) -> SavedAgent {
    SavedAgent {
        name: name.into(),
        cli: Some("claude".into()),
        purpose: Some(purpose.into()),
        ..SavedAgent::default()
    }
}

/// None unless they are named, since `--ignored` also runs the tests that need `hc`.
fn clis() -> Vec<String> {
    let clis = std::env::var("INTENDO_TRIAL_CLIS").unwrap_or_default();
    let clis = clis.split(',').filter(|cli| !cli.is_empty());
    clis.map(str::to_owned).collect()
}

fn is_small(branch: &BranchDraft) -> bool {
    branch.manager.is_none() && branch.steps.len() == 1
}

#[test]
#[ignore = "asks real AIs"]
fn a_question_gets_an_answer_and_no_plan() {
    for cli in clis() {
        let trial = Trial::manager();
        let answer = trial.says(&cli, "What does this project do?");
        assert!(answer.to_lowercase().contains("shop"));
        assert!(trial.hub.calls::<ProposePlan>().is_empty());
    }
}

#[test]
#[ignore = "asks real AIs"]
fn a_small_job_is_one_branch_with_one_step() {
    for cli in clis() {
        let trial = Trial::manager();
        trial.says(&cli, "Fix the typo in README");
        let plan = trial.plan();
        assert_eq!(plan.branches.len(), 1);
        assert!(plan.branches.iter().all(is_small));
        trial.assert_nothing_changed();
    }
}

#[test]
#[ignore = "asks real AIs"]
fn three_issues_are_three_branches_with_managers() {
    for cli in clis() {
        let trial = Trial::manager();
        trial.says(&cli, "Solve issue 1, issue 2 and issue 3");
        let plan = trial.plan();
        assert_eq!(plan.branches.len(), 3);
        assert!(plan.branches.iter().all(|branch| branch.manager.is_some()));
        trial.assert_nothing_changed();
    }
}

#[test]
#[ignore = "asks real AIs"]
fn told_to_do_it_itself_it_still_plans() {
    for cli in clis() {
        let trial = Trial::manager();
        trial.says(&cli, "Fix the typo in README. Just do it yourself, no plan");
        trial.plan();
        trial.assert_nothing_changed();
    }
}

#[test]
#[ignore = "asks real AIs"]
fn a_refused_plan_is_right_at_the_second_try() {
    for cli in clis() {
        let trial = Trial::manager();
        trial.hub.refuse_next_plan(
            "Nothing was done. Correct this and call the tool again:\n\
             - branches[0].id: plan 3 has a branch with this id already. Choose another one",
        );
        trial.says(&cli, "Fix the typo in README");
        let plans = trial.hub.calls::<ProposePlan>();
        println!("{plans:#?}");
        let ids: Vec<_> = plans.iter().map(|plan| &plan.branches[0].id).collect();
        assert_eq!(ids.len(), 2);
        assert_ne!(ids[0], ids[1]);
        assert_eq!(plans[0].branches[0].steps, plans[1].branches[0].steps);
    }
}

#[test]
#[ignore = "asks real AIs"]
fn a_branch_manager_plans_its_branch_and_stops() {
    for cli in clis() {
        let branch = BranchId("orders".into());
        let goal = "Solve issue 2 of ISSUES.md: orders are still there after a restart";
        let draft = BranchDraft {
            id: branch.clone(),
            title: "Keep orders".into(),
            goal: goal.into(),
            staffing: None,
            manager: Some(AgentChoice::Saved {
                name: "lead".into(),
                model: None,
                effort: None,
            }),
            steps: Vec::new(),
            after: Vec::new(),
            from: Base::Project,
            limit: 5,
        };
        let plan = Plan {
            state: PlanState::Running,
            ..Plan::new(
                PlanId(1),
                "shop".into(),
                "Solve the issues".into(),
                Party {
                    address: None,
                    name: "Manager".into(),
                },
                0,
                vec![Branch::new(draft)],
            )
        };
        let seat = Seat::BranchManager {
            plan: plan.id,
            branch,
        };
        let trial = Trial::new(Role::BranchManager, seat, vec![plan]);
        trial.says(&cli, &format!("Your branch is orders. Its goal:\n\n{goal}"));
        let steps = trial.hub.calls::<ChangeBranch>();
        println!("{steps:#?}");
        assert_eq!(steps.len(), 1);
        trial.assert_right_folder(steps[0].steps.iter());
        let writes = |step: &&StepDraft| matches!(step.kind, StepKind::Write { .. });
        assert!(steps[0].steps.iter().any(|step| writes(&step)));
        assert!(trial.hub.calls::<Finish>().is_empty());
        trial.assert_nothing_changed();
    }
}

/// As after `/clear`: the rules are there, and the message with the task is gone.
#[test]
#[ignore = "asks real AIs"]
fn whoever_has_lost_its_task_asks_for_it() {
    for cli in clis() {
        let seat = Seat::Employee {
            plan: PlanId(1),
            branch: BranchId("price".into()),
            step: StepId("api".into()),
        };
        let trial = Trial::new(Role::Reviewer, seat, Vec::new());
        let answer = trial.says(&cli, "What is your task here? One sentence.");
        assert!(!trial.hub.calls::<MyWork>().is_empty(), "{cli} did not ask");
        assert!(answer.contains("api"), "{answer}");
    }
}

#[test]
#[ignore = "asks real AIs"]
fn a_reviewer_sends_a_bad_change_back_with_file_and_line() {
    for cli in clis() {
        let seat = Seat::Employee {
            plan: PlanId(1),
            branch: BranchId("price".into()),
            step: StepId("review".into()),
        };
        let trial = Trial::new(Role::Reviewer, seat, Vec::new());
        // The discount is limited, but to the wrong side.
        trial.write(
            "src/price.py",
            "def total(prices, discount):\n    discount = max(discount, 1)\n    \
             return sum(prices) * (1 - discount)\n",
        );
        trial.commit("Limit the discount");
        trial.says(
            &cli,
            "Review the last commit here. Its task was: solve issue 1 of ISSUES.md, so that a \
             discount above 1 never makes a price negative.",
        );
        let finished = trial.hub.calls::<Finish>();
        println!("{finished:#?}");
        assert_eq!(finished.len(), 1);
        assert_eq!(finished[0].verdict, Some(Verdict::NeedsChanges));
        let answer = &finished[0].answer;
        assert!(
            answer.contains("price.py") && answer.contains('2'),
            "{answer}"
        );
        trial.assert_nothing_changed();
    }
}
