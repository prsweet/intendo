//! INTENDO: AI mode in a window that nobody sees. `pictures` shows made-up agents,
//! `by_hand` opens a real project with real ones.

mod branch;
mod by_hand;
mod pictures;

use super::*;
use agent_ui::AgentPanel;
use intendo_modes::Mode;

pub use by_hand::try_by_hand;
pub use pictures::take_pictures;

const WIDE: (f32, f32) = (1440., 900.);

/// The app with one project open in AI mode.
struct OpenApp {
    window: WindowHandle<MultiWorkspace>,
    panel: Entity<AgentPanel>,
    pictures: PathBuf,
}

impl OpenApp {
    /// Agents have to be set up before.
    fn open(
        folder: &Path,
        (width, height): (f32, f32),
        app_state: Arc<AppState>,
        cx: &mut VisualTestAppContext,
    ) -> Result<Self> {
        cx.update(|cx| {
            intendo_modes::init(cx);
            agent_review::init(cx);
            let keymap = settings::KeymapFile::load_asset_allow_partial_failure(
                settings::DEFAULT_KEYMAP_PATH,
                cx,
            )?;
            cx.bind_keys(keymap);
            anyhow::Ok(())
        })?;
        let project = cx.update(|cx| {
            Project::local(
                app_state.client.clone(),
                app_state.managed_resources.clone(),
                app_state.user_store.clone(),
                app_state.languages.clone(),
                app_state.fs.clone(),
                None,
                project::LocalProjectFlags {
                    init_worktree_trust: false,
                    ..Default::default()
                },
                cx,
            )
        });
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds {
                origin: point(px(0.), px(0.)),
                size: size(px(width), px(height)),
            })),
            focus: false,
            show: false,
            ..Default::default()
        };
        let window_project = project.clone();
        let window = open_visual_window(cx, options, move |window, cx| {
            let workspace =
                cx.new(|cx| Workspace::new(None, window_project, app_state, window, cx));
            cx.new(|cx| MultiWorkspace::new(workspace, window, cx))
        })?;
        let workspace =
            window.read_with(cx, |root: &MultiWorkspace, _| root.workspace().clone())?;

        let add_folder = project.update(cx, |project, cx| {
            project.find_or_create_worktree(folder, true, cx)
        });
        cx.background_executor.allow_parking();
        cx.foreground_executor.block_test(add_folder)?;
        let (weak_workspace, async_window_cx) = cx
            .update_window(window.into(), |_, window, cx| {
                (workspace.downgrade(), window.to_async(cx))
            })?;
        let panel = cx
            .foreground_executor
            .block_test(AgentPanel::load(weak_workspace, async_window_cx))?;
        cx.background_executor.forbid_parking();

        cx.update_window(window.into(), |root, window, cx| {
            let multi_workspace: Entity<MultiWorkspace> = root
                .downcast()
                .ok()
                .context("the window has another root")?;
            let sidebar = cx.new(|cx| sidebar::Sidebar::new(multi_workspace.clone(), window, cx));
            multi_workspace.update(cx, |multi_workspace, cx| {
                multi_workspace.register_sidebar(sidebar, cx);
            });
            workspace.update(cx, |workspace, cx| {
                workspace.add_panel(panel.clone(), window, cx);
                intendo_modes::set_mode(workspace, Mode::Ai, window, cx);
            });
            anyhow::Ok(())
        })??;

        // Only saved, not compared: they show the clock.
        let pictures = std::env::var("VISUAL_TEST_OUTPUT_DIR")
            .map_or_else(|_| PathBuf::from("target/visual_tests"), PathBuf::from);
        std::fs::create_dir_all(&pictures)?;
        let app = Self {
            window,
            panel,
            pictures,
        };
        settle(cx);
        Ok(app)
    }

    fn picture(&self, name: &str, cx: &mut VisualTestAppContext) -> Result<()> {
        cx.update_window(self.window.into(), |_, window, _| window.refresh())?;
        cx.run_until_parked();
        let path = self.pictures.join(format!("{name}.png"));
        screenshot::capture(self.window.into(), cx)?.save(&path)?;
        println!("{}", path.display());
        Ok(())
    }
}

/// Lets real work, such as git, finish between turns of the test's own clock.
fn settle(cx: &mut VisualTestAppContext) {
    for _ in 0..40 {
        pass_time(Duration::from_millis(25), Duration::from_millis(100), cx);
    }
}

/// Waits for `real` time, while `shown` passes for the app.
fn pass_time(real: Duration, shown: Duration, cx: &mut VisualTestAppContext) {
    cx.background_executor.allow_parking();
    std::thread::sleep(real);
    cx.advance_clock(shown);
    cx.run_until_parked();
    cx.background_executor.forbid_parking();
}
