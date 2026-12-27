//! Room for the code in a window that is too narrow for everything beside it.

use gpui::{Entity, Pixels, px};
use ui::prelude::*;
use workspace::{MultiWorkspace, Workspace};

/// Less than that, and most lines of code can't be read.
const CODE: Pixels = px(480.);

/// The list of agents gives way to the files of the branch and the comments on them, and
/// then the files to the comments. The user can bring back both.
pub(crate) fn make_room(workspace: &Entity<Workspace>, window: &mut Window, cx: &mut App) {
    let multi_workspace = window.root::<MultiWorkspace>().flatten();
    let agents = multi_workspace.as_ref().and_then(|it| {
        let multi_workspace = it.read(cx);
        let sidebar = multi_workspace.sidebar()?;
        multi_workspace.sidebar_open().then(|| sidebar.width(cx))
    });
    let agents = agents.unwrap_or_default();
    let (files, comments) = {
        let workspace = workspace.read(cx);
        let width = |dock: &Entity<workspace::dock::Dock>| {
            let dock = dock.read(cx);
            let size = dock
                .is_open()
                .then(|| dock.stored_active_panel_size(window, cx));
            size.flatten().unwrap_or_default()
        };
        (width(workspace.left_dock()), width(workspace.right_dock()))
    };

    let (hides_agents, hides_files) =
        gives_way(window.viewport_size().width, agents, files, comments);
    if hides_agents && let Some(multi_workspace) = multi_workspace {
        multi_workspace.update(cx, |it, cx| it.close_sidebar(window, cx));
    }
    if hides_files {
        let dock = workspace.read(cx).left_dock().clone();
        dock.update(cx, |dock, cx| dock.set_open(false, window, cx));
    }
}

/// Whether the agents are hidden, and whether the files are.
fn gives_way(window: Pixels, agents: Pixels, files: Pixels, comments: Pixels) -> (bool, bool) {
    let without_agents = window - files - comments;
    let hides_agents = agents > px(0.) && without_agents - agents < CODE;
    // Without comments there is nothing that the files would have to give way to.
    let hides_files = files > px(0.) && comments > px(0.) && without_agents < CODE;
    (hides_agents, hides_files)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_code_can_be_read_in_every_window() {
        let gives_way = |window, comments| gives_way(px(window), px(300.), px(240.), px(comments));
        assert_eq!(gives_way(1440., 344.), (false, false));
        assert_eq!(gives_way(1280., 344.), (true, false));
        assert_eq!(gives_way(900., 344.), (true, true));
        assert_eq!(gives_way(900., 0.), (true, false));
        assert_eq!(gives_way(1100., 0.), (false, false));
    }
}
