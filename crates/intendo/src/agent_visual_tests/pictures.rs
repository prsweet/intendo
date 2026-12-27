mod screens;

use std::collections::BTreeMap;

use agent_hub_client::{BranchId, ProjectState};
use agent_hub_store::{AgentHubStore, ProjectAgents};
use agent_launch::{Connection, ConnectionState};
use agent_ui::TerminalId;
use collections::HashSet;
use gpui::UpdateGlobal as _;
use gpui::{Context, Window};
use hc_terminal::{HcTerminals, KEY_LABEL, TerminalRecord};
use plan_view::{Example, example_project};
use settings::SettingsStore;
use theme::ThemeRegistry;

use super::{branch::BranchFolder, *};

const NARROW: (f32, f32) = (900., 700.);
/// Pictures of made-up agents, to look at. One run shows one theme at one width:
/// `AGENT_PICTURES_LIGHT` and `AGENT_PICTURES_NARROW` choose the other one, and
/// `AGENT_PICTURES_BRANCH` only the pictures of a branch in the editor,
/// `AGENT_PICTURES_CONNECT` only the window that connects agents.
pub fn take_pictures(app_state: Arc<AppState>, cx: &mut VisualTestAppContext) -> Result<()> {
    let folder = tempfile::tempdir()?.keep().canonicalize()?.join("shop");
    std::fs::create_dir_all(&folder)?;
    let branch = BranchFolder::make(&folder)?;
    let agents = cx.update(|cx| {
        theme_settings::load_user_theme(
            &ThemeRegistry::global(cx),
            include_bytes!("../../../../assets/themes/intendo/intendo.json"),
        )?;
        hc_terminal::init_with_socket(None, cx);
        AgentHubStore::init_test(cx);
        let store = AgentHubStore::try_global(cx).context("there is no store")?;
        anyhow::Ok(store.update(cx, |store, cx| store.project(&folder, cx)))
    })?;
    let is_narrow = std::env::var_os("AGENT_PICTURES_NARROW").is_some();
    let (suffix, theme) = match std::env::var_os("AGENT_PICTURES_LIGHT") {
        Some(_) => ("light", "Intendo Light"),
        None => ("dark", "Intendo Dark"),
    };
    use_theme(theme, cx);
    let (size, width) = match is_narrow {
        true => (NARROW, "_narrow"),
        false => (WIDE, ""),
    };
    let mut shown = Shown {
        app: OpenApp::open(&folder, size, app_state, cx)?,
        agents,
        terminals: HashSet::default(),
        own_terminal: None,
        suffix: format!("{width}_{suffix}"),
    };
    if std::env::var_os("AGENT_PICTURES_SCREENS").is_some() {
        return shown.screens(&branch, &folder, cx);
    }
    if std::env::var_os("AGENT_PICTURES_CONNECT").is_some() {
        return shown.connect(cx);
    }
    if std::env::var_os("AGENT_PICTURES_BRANCH").is_none() {
        shown.take_all(is_narrow, cx)?;
    }
    let suffix = shown.suffix.clone();
    shown
        .app
        .take_branch_pictures(&branch, &folder, &suffix, cx)
}

fn use_theme(name: &str, cx: &mut VisualTestAppContext) {
    cx.update(|cx| {
        SettingsStore::update_global(cx, |store, cx| {
            let result = store.set_user_settings(&format!(r#"{{"theme": "{name}"}}"#), cx);
            if let Err(error) = result.result() {
                log::error!("the theme can't be chosen: {error:#}");
            }
        });
        theme_settings::reload_theme(cx);
    });
}

struct Shown {
    app: OpenApp,
    agents: Entity<ProjectAgents>,
    /// The addresses of the agents that have a terminal in this window.
    terminals: HashSet<String>,
    own_terminal: Option<TerminalId>,
    suffix: String,
}

impl Shown {
    fn take_all(&mut self, is_narrow: bool, cx: &mut VisualTestAppContext) -> Result<()> {
        // A terminal stays once it was shown, so each example has all the agents of
        // the ones before it.
        let examples: &[Example] = if is_narrow {
            &[
                Example::Proposed,
                Example::LongNames,
                Example::Ready,
                Example::Running,
            ]
        } else {
            &[
                Example::Empty,
                Example::Proposed,
                Example::LongNames,
                Example::Biggest,
                Example::Ready,
                Example::Changing,
                Example::Running,
                Example::Failed,
            ]
        };
        for example in examples {
            self.set(example_project(*example), cx)?;
            self.picture(&format!("{example:?}").to_lowercase(), cx)?;
            if *example == Example::Ready {
                self.show_branch_of(Example::Ready, cx)?;
                self.picture("finished", cx)?;
                self.app
                    .on_panel(cx, |panel, window, cx| panel.show_manager(window, cx))?;
            }
        }

        self.set(example_project(Example::Running), cx)?;
        self.show_branch_of(Example::Running, cx)?;
        self.picture("swarm", cx)?;

        self.add_own_agents(cx)?;
        self.app.on_panel(cx, |panel, window, cx| {
            panel.show_agent("u1", window, cx);
        })?;
        settle(cx);
        self.picture("own", cx)
    }

    fn connect(&self, cx: &mut VisualTestAppContext) -> Result<()> {
        let cli = |id: &str, name: &str, state, file: Option<&str>| Connection {
            id: id.into(),
            name: name.into(),
            state,
            file: file.map(|file| util::paths::home_dir().join(file)),
            reason: file
                .is_none()
                .then(|| "it has no built-in MCP support".into()),
            current_path: None,
            replies_allowed: false,
        };
        let list = vec![
            cli(
                "claude",
                "Claude Code",
                ConnectionState::Connected,
                Some(".claude.json"),
            ),
            cli(
                "codex",
                "Codex",
                ConnectionState::NotConnected,
                Some(".codex/config.toml"),
            ),
            cli(
                "opencode",
                "OpenCode",
                ConnectionState::OtherPath,
                Some(".config/opencode/opencode.json"),
            ),
            cli("pi", "pi", ConnectionState::Unsupported, None),
        ];
        let words = "Claude Code is connected. A chat that is open now has to be opened again.";
        let window = self.app.window;
        let workspace = window.read_with(cx, |root, _| root.workspace().clone())?;
        cx.update_window(window.into(), |_, window, cx| {
            workspace.update(cx, |workspace, cx| {
                agent_connect::show_example(list, Some(words), workspace, window, cx);
            });
        })?;
        settle(cx);
        self.picture("connect", cx)
    }

    /// The page of the first branch.
    fn show_branch_of(&self, example: Example, cx: &mut VisualTestAppContext) -> Result<()> {
        let state = example_project(example);
        let plan = state.plans.first().context("the example has no plan")?.id;
        self.app.on_panel(cx, |panel, window, cx| {
            panel.show_branch(plan, &BranchId("sessions".into()), window, cx)
        })?;
        settle(cx);
        Ok(())
    }

    fn picture(&self, name: &str, cx: &mut VisualTestAppContext) -> Result<()> {
        self.app
            .picture(&format!("agents_{name}{}", self.suffix), cx)
    }

    /// Has the hub say this about the project, and shows its agents as if they ran.
    fn set(&mut self, state: ProjectState, cx: &mut VisualTestAppContext) -> Result<()> {
        let addresses = state
            .agents
            .iter()
            .map(|agent| agent.address.clone())
            .collect::<Vec<_>>();
        cx.update(|cx| {
            self.agents
                .update(cx, |agents, cx| agents.set_state(Some(state), cx))
        });
        for address in addresses {
            if self.terminals.insert(address.clone()) {
                let output = output_of(&address);
                self.app.on_panel(cx, |panel, window, cx| {
                    panel.show_test_agent(&address, output, window, cx)
                })??;
            }
        }
        settle(cx);
        Ok(())
    }

    /// Agents that the user started, one of which started helpers.
    fn add_own_agents(&mut self, cx: &mut VisualTestAppContext) -> Result<()> {
        let folder = self.agents.read_with(cx, |agents, _| {
            agents.directory().to_string_lossy().into_owned()
        });
        let agents: [(&str, &str, &str, &str, Option<&str>); 4] = [
            (
                "u1",
                "orchestrator",
                "working",
                "Splitting the import into parts",
                None,
            ),
            ("u2", "tests", "working", "⠋ Running cargo test", Some("u1")),
            (
                "u3",
                "the-one-who-looks-at-every-migration-twice",
                "blocked",
                "Asks whether the old column may be dropped before the new one is filled",
                Some("u2"),
            ),
            ("u4", "notes", "done", "Wrote the release notes", None),
        ];
        for (address, name, status, title, parent) in agents {
            // The first is open in a tile, so it is the terminal's record that says
            // what it is.
            let mut labels = BTreeMap::new();
            if address == "u1" {
                let id = match self.own_terminal {
                    Some(id) => id,
                    None => {
                        let output = output_of(address);
                        let id = self.app.on_panel(cx, |panel, window, cx| {
                            panel.show_test_agent(address, output, window, cx)
                        })??;
                        self.own_terminal = Some(id);
                        id
                    }
                };
                labels.insert(KEY_LABEL.to_owned(), id.to_key_string());
            }
            let record = TerminalRecord {
                labels: labels.into_iter().collect(),
                address: address.to_owned(),
                state: "live".to_owned(),
                name: Some(name.to_owned()),
                status: Some(status.to_owned()),
                title: title.to_owned(),
                parent: parent.map(str::to_owned),
                cwd: folder.clone(),
                ..TerminalRecord::default()
            };
            cx.update(|cx| {
                let terminals = HcTerminals::try_global(cx).context("there are no terminals")?;
                terminals.update(cx, |terminals, cx| terminals.add_test_record(record, cx));
                anyhow::Ok(())
            })?;
        }
        settle(cx);
        Ok(())
    }
}

impl OpenApp {
    fn on_panel<R>(
        &self,
        cx: &mut VisualTestAppContext,
        update: impl FnOnce(&mut AgentPanel, &mut Window, &mut Context<AgentPanel>) -> R,
    ) -> Result<R> {
        cx.update_window(self.window.into(), |_, window, cx| {
            self.panel.update(cx, |panel, cx| update(panel, window, cx))
        })
    }
}

fn output_of(address: &str) -> &'static str {
    match address {
        "t1" => {
            "> Keep people signed in for 30 days, and let them pay without an account.\n\n\
             I have looked at how sessions and the cart work. Here is what I propose:\n\
             three branches, and the payment one waits for the sessions one.\n\n\
             The plan is in the chart beside this. Nothing starts before you approve it.\n> "
        }
        _ => {
            "● Reading src/session.rs\n  ⎿ 214 lines\n● Update(src/session.rs)\n  \
             ⎿ Added last_visit, renewed on every request\n● Bash(cargo test -p session)\n  \
             ⎿ test result: ok. 12 passed\n"
        }
    }
}
