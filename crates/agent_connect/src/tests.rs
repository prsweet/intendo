use std::os::unix::fs::PermissionsExt as _;

use gpui::{TestAppContext, VisualTestContext};
use project::Project;
use workspace::{AppState, MultiWorkspace};

use super::*;

/// Answers as `intendo-agents` does. One file is the settings of the CLI, and what it is
/// asked is written down.
fn stand_in(folder: &Path, refuses: bool) -> PathBuf {
    let program = folder.join("intendo-agents");
    let script = format!(
        r#"#!/bin/sh
cd '{}' || exit 1
echo "$*" >> asked
case "$1" in
status)
    state=$(cat state)
    echo '[{{"id":"claude","name":"Claude Code","status":"'$state'","file":"/home/.claude.json"}},{{"id":"pi","name":"pi","status":"unsupported","reason":"it has no built-in MCP support","replies_allowed":false}}]' ;;
*)
    if {refuses}; then echo "Claude Code (claude): failed: the settings are not valid JSON" >&2; exit 1; fi
    if [ "$1" = connect ]; then echo connected > state; else echo not_connected > state; fi ;;
esac
"#,
        folder.display()
    );
    std::fs::write(folder.join("state"), "not_connected").unwrap();
    std::fs::write(&program, script).unwrap();
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
    program
}

async fn open(
    program: Result<PathBuf>,
    cx: &mut TestAppContext,
) -> (Entity<Picker<Clis>>, &mut VisualTestContext) {
    cx.executor().allow_parking();
    let state = cx.update(AppState::test);
    cx.update(|cx| menu_keys(cx));
    let project = Project::test(state.fs.clone(), [], cx).await;
    let (window, cx) =
        cx.add_window_view(|window, cx| MultiWorkspace::test_new(project, window, cx));
    let workspace = window.read_with(cx, |window, _| window.workspace().clone());
    workspace.update_in(cx, |workspace, window, cx| {
        ConnectWindow::toggle(program, workspace, window, cx);
    });
    let picker = workspace.update(cx, |workspace, cx| {
        let window = workspace.active_modal::<ConnectWindow>(cx).unwrap();
        window.read(cx).picker.clone()
    });
    settle(&picker, cx).await;
    (picker, cx)
}

fn menu_keys(cx: &mut App) {
    cx.bind_keys([
        gpui::KeyBinding::new("enter", menu::Confirm, None),
        gpui::KeyBinding::new("down", menu::SelectNext, None),
    ]);
}

/// The program is a real one, so the test has to wait for it.
async fn settle(picker: &Entity<Picker<Clis>>, cx: &mut VisualTestContext) {
    picker
        .condition(cx, |picker, _| {
            matches!(picker.delegate.work, Work::Nothing)
        })
        .await;
    cx.run_until_parked();
}

fn stands(picker: &Entity<Picker<Clis>>, cx: &mut VisualTestContext) -> ConnectionState {
    picker.read_with(cx, |picker, _| picker.delegate.list[0].state)
}

fn said(picker: &Entity<Picker<Clis>>, cx: &mut VisualTestContext) -> Option<Outcome> {
    picker.read_with(cx, |picker, _| picker.delegate.last.clone())
}

#[gpui::test]
async fn enter_connects_the_agent_and_takes_it_back(cx: &mut TestAppContext) {
    let folder = tempfile::tempdir().unwrap();
    let program = stand_in(folder.path(), false);
    let (picker, cx) = open(Ok(program), cx).await;
    let asked = || std::fs::read_to_string(folder.path().join("asked")).unwrap();
    assert_eq!(stands(&picker, cx), ConnectionState::NotConnected);
    assert_eq!(asked(), "status --json\n", "looking changes nothing");

    cx.simulate_keystrokes("enter");
    settle(&picker, cx).await;
    assert_eq!(stands(&picker, cx), ConnectionState::Connected);
    let Some(Outcome::Done(words)) = said(&picker, cx) else {
        panic!("nothing was said");
    };
    assert!(words.contains("has to be opened again"), "{words}");
    assert!(asked().contains("connect --only claude\n"), "{}", asked());
    assert!(!asked().contains("allow"), "it only gives the tools");

    cx.simulate_keystrokes("enter");
    settle(&picker, cx).await;
    assert_eq!(stands(&picker, cx), ConnectionState::NotConnected);
    assert!(
        asked().contains("disconnect --only claude\n"),
        "{}",
        asked()
    );
}

#[gpui::test]
async fn what_did_not_work_is_said_with_the_reason(cx: &mut TestAppContext) {
    let folder = tempfile::tempdir().unwrap();
    let program = stand_in(folder.path(), true);
    let (picker, cx) = open(Ok(program), cx).await;
    cx.simulate_keystrokes("enter");
    settle(&picker, cx).await;
    assert_eq!(stands(&picker, cx), ConnectionState::NotConnected);
    let words = "Claude Code was not connected. the settings are not valid JSON";
    assert_eq!(said(&picker, cx), Some(Outcome::Failed(words.into())));
}

#[gpui::test]
async fn a_cli_without_a_way_to_get_tools_does_nothing_on_enter(cx: &mut TestAppContext) {
    let folder = tempfile::tempdir().unwrap();
    let program = stand_in(folder.path(), false);
    let (picker, cx) = open(Ok(program), cx).await;
    cx.simulate_keystrokes("down enter");
    settle(&picker, cx).await;
    picker.read_with(cx, |picker, _| {
        assert_eq!(picker.delegate.selected, 1);
        assert!(picker.delegate.change().is_none());
    });
    let asked = std::fs::read_to_string(folder.path().join("asked")).unwrap();
    assert_eq!(asked, "status --json\n");
}

#[gpui::test]
async fn a_missing_program_is_said_and_not_waited_for(cx: &mut TestAppContext) {
    let (picker, cx) = open(Err(anyhow::anyhow!("intendo-agents is missing")), cx).await;
    let words = "intendo-agents is missing";
    assert_eq!(said(&picker, cx), Some(Outcome::Failed(words.into())));
}
