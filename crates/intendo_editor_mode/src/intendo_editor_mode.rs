mod files;
mod header;
mod location;
mod open_files;
mod symbols;
#[cfg(test)]
mod tests;

use gpui::{App, AppContext as _, Context, Window, actions};
use workspace::Workspace;

use crate::{header::Header, location::Location, open_files::OpenFiles};
pub use location::{editor_toggle, register_title};

actions!(
    editor_mode,
    [
        /// Shows open files and the current file's symbols in the left dock.
        ShowOpenFiles,
    ]
);

pub fn init(cx: &mut App) {
    cx.observe_new(|workspace: &mut Workspace, _, _| {
        workspace.register_action(|workspace, _: &ShowOpenFiles, window, cx| {
            workspace.focus_panel::<OpenFiles>(window, cx);
        });
    })
    .detach();
}

pub fn install(workspace: &mut Workspace, window: &mut Window, cx: &mut Context<Workspace>) {
    let location = cx.new(|cx| Location::new(workspace, window, cx));
    let panel = cx.new(|cx| OpenFiles::new(workspace, location, window, cx));
    workspace.add_panel(panel, window, cx);
    let header = cx.new(|cx| Header::new(workspace, cx));
    workspace.left_dock().update(cx, |dock, cx| {
        dock.header = Some(header.into());
        cx.notify();
    });
}
