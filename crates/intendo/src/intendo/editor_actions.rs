use editor::{Editor, actions::ToggleCodeActions};
use gpui::{App, Entity, Focusable as _};
use intendo_editor_mode::editor_toggle;
use markdown_preview::markdown_preview_view::MarkdownPreviewView;
use project::ProjectItem as _;
use repl::{JupyterSettings, SessionSupport};
use svg_preview::svg_preview_view::SvgPreviewView;
use tabular_data_preview::TabularDataPreviewPane;
use ui::ContextMenu;
use vim_mode_setting::VimModeSetting;

pub(super) fn file_actions(
    editor: &Entity<Editor>,
    mut menu: ContextMenu,
    cx: &mut App,
) -> ContextMenu {
    let markdown = MarkdownPreviewView::is_markdown_file(editor, cx);
    if let Some(label) = typeset_preview::preview_label_for_editor(editor, cx) {
        menu = menu.action(label, Box::new(typeset_preview::OpenLivePreview));
    } else if markdown {
        menu = menu.action("Preview Markdown", Box::new(markdown_preview::OpenPreview));
    } else if SvgPreviewView::is_svg_file(editor.read(cx).buffer(), cx) {
        menu = menu.action("Preview SVG", Box::new(svg_preview::OpenPreview));
    } else if TabularDataPreviewPane::is_tabular_data_file(editor, cx) {
        menu = menu.action("Preview table", Box::new(tabular_data_preview::OpenPreview));
    }
    if markdown {
        let live = markdown_live_preview::is_live_preview_enabled(editor.read(cx), cx);
        menu = menu.action(
            if live {
                "Show source"
            } else {
                "Show live preview"
            },
            Box::new(markdown_live_preview::ToggleLivePreview),
        );
    }

    let state = editor.read(cx);
    if state.code_actions_enabled_for_toolbar(cx)
        && state.has_available_code_actions_for_selection()
    {
        menu = menu.action("Code actions", Box::new(ToggleCodeActions::default()));
    }
    if JupyterSettings::enabled(cx)
        && state
            .project()
            .is_some_and(|project| !project.read(cx).is_via_collab())
        && matches!(
            repl::session(editor.downgrade(), cx),
            SessionSupport::ActiveSession(_) | SessionSupport::Inactive(_)
        )
    {
        menu = menu.action("Run code", Box::new(repl::Run {}));
    }
    menu
}

pub(super) fn extra_controls(editor: &Editor, mut menu: ContextMenu, cx: &App) -> ContextMenu {
    let focus = editor.focus_handle(cx);
    if let Some(project) = editor.project()
        && let Some(buffer) = editor.buffer().read(cx).as_singleton()
        && let Some(path) = buffer.read(cx).project_path(cx)
        && project
            .read(cx)
            .git_store()
            .read(cx)
            .repository_and_path_for_project_path(&path, cx)
            .is_some()
    {
        menu.push_item(editor_toggle(
            &focus,
            "Blame in the line",
            editor::actions::ToggleGitBlameInline,
            editor.git_blame_inline_enabled(),
        ));
        menu.push_item(editor_toggle(
            &focus,
            "Blame beside the lines",
            git::Blame,
            editor.show_git_blame_gutter(),
        ));
    }
    menu.item(editor_toggle(
        &focus,
        "Vim mode",
        vim::ToggleVimMode,
        VimModeSetting::is_enabled(cx),
    ))
}
