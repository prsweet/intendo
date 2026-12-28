//! A branch in the editor: its files, what it changed in them, and comments on that.

use agent_hub_client::{Attempt, BranchId, BranchState, PlanId, ProjectState, StepKind, StepState};
use agent_hub_store::{AgentHubStore, test_hub::TestHub};
use agent_ui::{OpenBranchFiles, ReviewChanges, ReviewedBy};
use editor::Editor;
use gpui::{Focusable as _, TaskExt as _};
use language::Point;
use plan_view::{Example, example_project};
use project_panel::ProjectPanel;

use super::*;

const BEFORE: &str = "\
use std::time::{Duration, SystemTime};

const DAYS: u64 = 7;

pub struct Session {
    pub customer: String,
    pub started: SystemTime,
}

impl Session {
    pub fn is_over(&self, now: SystemTime) -> bool {
        now > self.started + days(DAYS)
    }
}

fn days(count: u64) -> Duration {
    Duration::from_secs(count * 24 * 60 * 60)
}
";

const STATUS: &str = "\
pub fn show(session: &Session, now: SystemTime) {
    println!(\"{} {} days left\", session.customer, session.days_left(now));
}
";

const SCREEN: &str = "\
\x1b[1mShop\x1b[0m  \x1b[2mstatus of the sessions\x1b[0m

  \x1b[32m●\x1b[0m ada      30 days left
  \x1b[33m●\x1b[0m grace     2 days left
  \x1b[31m●\x1b[0m linus    \x1b[7m over \x1b[0m

\x1b[2m3 sessions\x1b[0m
";

/// A copy of the project that has what two steps did in it.
pub(super) struct BranchFolder {
    folder: PathBuf,
    since: String,
    commits: [String; 2],
}

impl BranchFolder {
    /// Makes `project` a repository with this branch.
    pub fn make(project: &Path) -> Result<Self> {
        std::fs::write(project.join("session.rs"), BEFORE)?;
        std::fs::write(project.join("cart.rs"), "pub struct Cart;\n")?;
        git(project, &["init", "--quiet", "--initial-branch=main"])?;
        git(project, &["add", "."])?;
        git(project, &["commit", "--quiet", "-m", "base"])?;
        let since = git(project, &["rev-parse", "HEAD"])?;
        let folder = project.with_file_name("sessions");
        let place = folder.to_string_lossy().into_owned();
        let branch = "intendo/sessions";
        git(
            project,
            &["worktree", "add", "--quiet", "-b", branch, &place],
        )?;

        let after = BEFORE
            .replace("= 7;", "= 30;")
            .replace(
                "    pub started: SystemTime,\n",
                "    /// Every visit makes it last longer.\n    pub last_visit: SystemTime,\n",
            )
            .replace("self.started", "self.last_visit")
            .replace(
                "}\n\nfn days",
                "\n    pub fn renew(&mut self, now: SystemTime) {\n        \
                 self.last_visit = now;\n    }\n}\n\nfn days",
            )
            .replace("    }\n}\n\n    pub fn renew", "    }\n\n    pub fn renew");
        std::fs::write(folder.join("session.rs"), after)?;
        std::fs::write(folder.join("status.rs"), STATUS)?;
        let first = commit_all(&folder, "Keep the last visit")?;
        std::fs::create_dir_all(folder.join("docs"))?;
        std::fs::write(
            folder.join("docs/sessions.md"),
            "# Sessions\n\nA session lasts 30 days after the last visit.\n",
        )?;
        let second = commit_all(&folder, "Write down how long one lasts")?;
        Ok(Self {
            folder,
            since,
            commits: [first, second],
        })
    }

    /// A project in which the first branch is this one.
    pub(super) fn project(&self, root: &Path) -> Result<ProjectState> {
        self.project_for(root, Example::Ready)
    }

    pub(super) fn project_for(&self, root: &Path, example: Example) -> Result<ProjectState> {
        let mut state = example_project(example);
        state.root = root.to_owned();
        let plan = state.plans.first_mut().context("there is no plan")?;
        let branch = plan.branches.first_mut().context("there is no branch")?;
        let place = branch.place.as_mut().context("it has no folder")?;
        place.folder = self.folder.clone();
        place.started_from = self.since.clone();
        let steps = branch.steps.iter_mut();
        let writers = steps.filter(|step| matches!(step.draft.kind, StepKind::Write { .. }));
        for (number, step) in writers.enumerate() {
            step.attempts = vec![Attempt {
                commit: match step.draft.id.0.as_str() {
                    "visit" => self.commits.first().cloned(),
                    "docs" => self.commits.last().cloned(),
                    _ => None,
                },
                start: Some(number as u64 + 10),
                done_ms: number as u64 + 1,
                ..Attempt::default()
            }];
        }
        if branch.state.is_over() {
            branch.place = None;
        }
        Ok(state)
    }
}

fn commit_all(folder: &Path, message: &str) -> Result<String> {
    git(folder, &["add", "."])?;
    git(folder, &["commit", "--quiet", "-m", message])?;
    git(folder, &["rev-parse", "HEAD"])
}

pub(super) fn git(folder: &Path, arguments: &[&str]) -> Result<String> {
    #[allow(clippy::disallowed_methods, reason = "nothing else runs meanwhile")]
    let output = std::process::Command::new("git")
        .current_dir(folder)
        .args(["-c", "user.name=a", "-c", "user.email=a@example.com"])
        .args(arguments)
        .output()?;
    anyhow::ensure!(output.status.success(), "git {arguments:?} failed");
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_owned())
}

impl OpenApp {
    pub(super) fn take_branch_pictures(
        &self,
        branch: &BranchFolder,
        root: &Path,
        suffix: &str,
        cx: &mut VisualTestAppContext,
    ) -> Result<()> {
        let state = branch.project(root)?;
        let plan = state.plans.first().context("there is no plan")?.id;
        // The store lets go of a project that nobody looks at.
        let _agents = cx.update(|cx| {
            let store = AgentHubStore::try_global(cx).context("there is no store")?;
            anyhow::Ok([root, &branch.folder].map(|folder| {
                let agents = store.update(cx, |store, cx| store.project(folder, cx));
                let state = state.clone();
                agents.update(cx, |agents, cx| agents.set_state(Some(state), cx));
                agents
            }))
        })?;
        let open = OpenBranchFiles {
            root: branch.folder.clone(),
            since: branch.since.clone(),
        };
        self.dispatch(Box::new(open), cx)?;
        self.add_file_tree(cx)?;
        self.open_file(&branch.folder.join("session.rs"), cx)?;
        self.comment_on(3, "Take this from the settings, not from here.", cx)?;
        self.press("enter", cx);
        self.comment_on(11, "What if the clock was set back?", cx)?;
        self.picture(&format!("agents_branch_writing{suffix}"), cx)?;

        self.press("enter", cx);
        self.picture(&format!("agents_branch{suffix}"), cx)?;

        self.mark_on_screen(suffix, cx)?;
        self.send(root, &state, cx)?;
        self.picture(&format!("agents_branch_sent{suffix}"), cx)?;
        self.review(branch, plan, cx)?;
        self.picture(&format!("agents_review{suffix}"), cx)
    }

    fn send(
        &self,
        root: &Path,
        before: &ProjectState,
        cx: &mut VisualTestAppContext,
    ) -> Result<()> {
        let mut state = before.clone();
        let plan = state.plans.first_mut().context("there is no plan")?;
        let branch = plan.branches.first_mut().context("there is no branch")?;
        branch.state = BranchState::Working;
        for step in &mut branch.steps {
            if step.can_be_corrected() {
                step.state = StepState::Working;
            }
        }
        let folder = branch.place.as_ref().map(|place| place.folder.clone());
        let folders = [root.to_path_buf(), folder.context("it has no folder")?];
        let reply = serde_json::to_value(&*plan)?;
        let hub = cx.update(TestHub::init);
        hub.answer(move |_| Ok(reply.clone()));
        let action = cx.update(|cx| cx.build_action("branch::SendComments", None))?;
        self.dispatch(action, cx)?;
        cx.update(|cx| {
            let store = AgentHubStore::try_global(cx).context("there is no store")?;
            for folder in folders {
                let agents = store.update(cx, |store, cx| store.project(&folder, cx));
                agents.update(cx, |agents, cx| agents.set_state(Some(state.clone()), cx));
            }
            anyhow::Ok(())
        })?;
        settle(cx);
        Ok(())
    }

    fn mark_on_screen(&self, suffix: &str, cx: &mut VisualTestAppContext) -> Result<()> {
        let workspace = self.workspace(cx)?;
        cx.update_window(self.window.into(), |_, window, cx| {
            workspace.update(cx, |workspace, cx| {
                agent_review::show_test_program(workspace, "shop status", SCREEN, window, cx)
            })
        })?;
        settle(cx);
        let action = cx.update(|cx| cx.build_action("branch::CommentOnProgram", None))?;
        self.dispatch(action, cx)?;
        let screen = cx.read(|cx| agent_review::test_program_bounds(workspace.read(cx), cx));
        let corner = screen.context("nothing can be marked")?.origin;
        let window = self.window.into();
        let at = |x, y| corner + gpui::point(px(x), px(y));
        let (button, modifiers) = (gpui::MouseButton::Left, gpui::Modifiers::none());
        cx.simulate_mouse_down(window, at(24., 40.), button, modifiers);
        cx.simulate_mouse_move(window, at(220., 74.), button, modifiers);
        cx.simulate_mouse_up(window, at(220., 74.), button, modifiers);
        settle(cx);
        cx.simulate_input(window, "Say on which day it ends.");
        settle(cx);
        self.picture(&format!("agents_branch_marking{suffix}"), cx)?;
        self.press("enter", cx);
        self.picture(&format!("agents_branch_marked{suffix}"), cx)?;

        let size = cx.update_window(window, |_, window, _| window.viewport_size())?;
        let show_what_they_get = gpui::point(size.width - px(70.), size.height - px(112.));
        cx.simulate_click(window, show_what_they_get, modifiers);
        settle(cx);
        self.picture(&format!("agents_branch_letter{suffix}"), cx)?;
        cx.simulate_click(window, show_what_they_get, modifiers);
        Ok(())
    }

    fn review(
        &self,
        branch: &BranchFolder,
        plan: PlanId,
        cx: &mut VisualTestAppContext,
    ) -> Result<()> {
        let action = ReviewChanges {
            root: branch.folder.clone(),
            since: Some(branch.since.clone()),
            by: ReviewedBy::Branch {
                plan,
                branch: BranchId("sessions".into()),
            },
        };
        self.dispatch(Box::new(action), cx)
    }

    /// The one in front.
    fn workspace(&self, cx: &VisualTestAppContext) -> Result<Entity<Workspace>> {
        self.window
            .read_with(cx, |root: &MultiWorkspace, _| root.workspace().clone())
    }

    fn add_file_tree(&self, cx: &mut VisualTestAppContext) -> Result<()> {
        let workspace = self.workspace(cx)?;
        let (weak_workspace, async_window_cx) = cx
            .update_window(self.window.into(), |_, window, cx| {
                (workspace.downgrade(), window.to_async(cx))
            })?;
        cx.background_executor.allow_parking();
        let panel = cx
            .foreground_executor
            .block_test(ProjectPanel::load(weak_workspace, async_window_cx))?;
        cx.background_executor.forbid_parking();
        cx.update_window(self.window.into(), |_, window, cx| {
            workspace.update(cx, |workspace, cx| {
                workspace.add_panel(panel, window, cx);
                workspace.open_panel::<ProjectPanel>(window, cx);
            })
        })?;
        settle(cx);
        Ok(())
    }

    fn open_file(&self, path: &Path, cx: &mut VisualTestAppContext) -> Result<()> {
        let workspace = self.workspace(cx)?;
        cx.update_window(self.window.into(), |_, window, cx| {
            workspace.update(cx, |workspace, cx| {
                let options = workspace::OpenOptions::default();
                workspace
                    .open_abs_path(path.to_owned(), options, window, cx)
                    .detach_and_log_err(cx);
            })
        })?;
        settle(cx);
        Ok(())
    }

    /// Counts lines from 1. The box stays open.
    fn comment_on(&self, line: u32, text: &str, cx: &mut VisualTestAppContext) -> Result<()> {
        let workspace = self.workspace(cx)?;
        let action = cx.update_window(self.window.into(), |_, window, cx| {
            let editor = workspace.read(cx).active_item_as::<Editor>(cx);
            let editor = editor.context("no file is open")?;
            editor.update(cx, |editor, cx| {
                let point = Point::new(line - 1, 0);
                editor.change_selections(Default::default(), window, cx, |selections| {
                    selections.select_ranges([point..point])
                });
                window.focus(&editor.focus_handle(cx), cx);
            });
            Ok::<_, anyhow::Error>(cx.build_action("branch::CommentOnLines", None)?)
        })??;
        self.dispatch(action, cx)?;
        cx.simulate_input(self.window.into(), text);
        settle(cx);
        Ok(())
    }

    pub(super) fn press(&self, key: &str, cx: &mut VisualTestAppContext) {
        cx.simulate_keystrokes(self.window.into(), key);
        settle(cx);
    }

    fn dispatch(&self, action: Box<dyn gpui::Action>, cx: &mut VisualTestAppContext) -> Result<()> {
        cx.update_window(self.window.into(), |_, window, cx| {
            window.dispatch_action(action, cx)
        })?;
        settle(cx);
        Ok(())
    }
}
