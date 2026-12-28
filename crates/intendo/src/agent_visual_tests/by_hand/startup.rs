use std::{path::PathBuf, sync::Arc};

use anyhow::{Context as _, Result};
use gpui::{AppContext as _, Bounds, VisualTestAppContext, WindowBounds, point, px, size};
use project::Project;
use theme::{ActiveTheme as _, GlobalTheme};
use workspace::{AppState, MultiWorkspace, Workspace};

use super::{Trial, WIDE};
use crate::{Assets, intendo, open_visual_window};

pub(super) fn open(app_state: Arc<AppState>, cx: &mut VisualTestAppContext) -> Result<Trial> {
    let project_path = PathBuf::from(std::env::var("INTENDO_TRY_PROJECT")?).canonicalize()?;
    anyhow::ensure!(project_path.is_dir(), "expected a project folder");
    let pictures = PathBuf::from(std::env::var("VISUAL_TEST_OUTPUT_DIR")?).canonicalize()?;
    cx.update(|cx| {
        let (listener, requests) = intendo::OpenListener::new();
        drop(requests);
        cx.set_global(listener);
        intendo::watch_settings_files(app_state.fs.clone(), cx);
        theme_settings::init(theme::LoadThemes::All(Box::new(Assets)), cx);
        feature_flags::FeatureFlagStore::init(cx);
        menu::init();
        intendo_actions::init();
        git::GitHostingProviderRegistry::default_global(cx);
        git_hosting_providers::init(cx);
        intendo::init(cx);
        Project::init(&app_state.client, cx);
        channel::init(&app_state.client, app_state.user_store.clone(), cx);
        notifications::init(app_state.client.clone(), app_state.user_store.clone(), cx);
        debugger_ui::init(cx);
        debugger_tools::init(cx);
        ui_prompt::init(cx);
        snippet_provider::init(cx);
        snippets_ui::init(cx);
        tasks_ui::init(cx);
        diagnostics::init(cx);
        edit_prediction_ui::init(cx);
        encoding_selector::init(cx);
        language_selector::init(cx);
        line_ending_selector::init(cx);
        lsp_command_selector::init(cx);
        toolchain_selector::init(cx);
        theme_selector::init(cx);
        settings_profile_selector::init(cx);
        language_tools::init(cx);
        file_finder::init(cx);
        tab_switcher::init(cx);
        go_to_line::init(cx);
        outline::init(cx);
        call_hierarchy::init(cx);
        project_symbols::init(cx);
        project_bookmarks::init(cx);
        recent_projects::init(cx);
        vim::init(cx);
        which_key::init(cx);
        pdf_viewer::init(cx);
        json_canvas::init(cx);
        note_graph::init(cx);
        typeset_preview::init(cx);
        markdown_preview::init(cx);
        markdown_writing::init(cx);
        citations::init(cx);
        markdown_export::init(cx);
        intendo_disk_changes::init(cx);
        tabular_data_preview::init(cx);
        svg_preview::init(cx);
        hc_terminal::init(cx);
        agent_hub_store::init(cx);
        agent_connect::init(cx);
        intendo_modes::init(cx);
        agent_review::init(cx);
        intendo_recent_files::init(cx);
        onboarding::init(cx);
        keymap_editor::init(cx);
        cx.clear_key_bindings();
        let (keymap, watcher) = settings::watch_config_file(
            cx.background_executor(),
            app_state.fs.clone(),
            paths::keymap_file().clone(),
        );
        intendo::handle_keymap_file_changes(keymap, watcher, cx);
        intendo::initialize_workspace(app_state.clone(), cx);
    });

    // The built-in registry includes both default and optional servers. Copy only
    // the parsed languages so even a project setting cannot turn an adapter on.
    let bundled = Arc::new(language::LanguageRegistry::new(
        cx.background_executor.clone(),
    ));
    cx.update(|cx| {
        languages::init(
            bundled.clone(),
            app_state.fs.clone(),
            app_state.managed_resources.clone(),
            cx,
        )
    });
    let languages = app_state.languages.clone();
    for name in bundled.language_names() {
        if name == language::PLAIN_TEXT.name() {
            continue;
        }
        let language = cx
            .foreground_executor
            .block_test(bundled.language_for_name(name.as_ref()))
            .with_context(|| format!("loading {name}"))?;
        languages.add(language);
    }
    anyhow::ensure!(
        languages.all_lsp_adapters().is_empty()
            && languages.available_lsp_adapter_names().is_empty(),
        "unexpected language servers in the trial"
    );
    cx.update(|cx| {
        languages.set_theme(cx.theme().clone());
        cx.observe_global::<GlobalTheme>(move |cx| languages.set_theme(cx.theme().clone()))
            .detach();
    });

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
                watch_global_configs: false,
            },
            cx,
        )
    });
    // The Project panel decides whether to open from the visible roots at creation.
    let add_folder = project.update(cx, |project, cx| {
        project.find_or_create_worktree(&project_path, true, cx)
    });
    cx.foreground_executor.block_test(add_folder)?;
    let mut options = cx.update(|cx| intendo::build_window_options(None, cx));
    options.window_bounds = Some(WindowBounds::Windowed(Bounds {
        origin: point(px(0.), px(0.)),
        size: size(px(WIDE.0), px(WIDE.1)),
    }));
    let window = open_visual_window(cx, options, move |window, cx| {
        let workspace = cx.new(|cx| Workspace::new(None, project, app_state, window, cx));
        cx.new(|cx| MultiWorkspace::new(workspace, window, cx))
    })?;
    let workspace = window.read_with(cx, |root: &MultiWorkspace, _| root.workspace().clone())?;
    let panels = workspace
        .update(cx, |workspace, _| workspace.take_panels_task())
        .context("workspace did not start loading its panels")?;
    cx.foreground_executor.block_test(panels)?;
    Ok(Trial {
        window,
        project_path,
        pictures,
    })
}
