//! Terminals that live in herdr-core (`hc`), so the shell or agent inside keeps
//! running when the window closes and is there again on the next launch.
//!
//! Each terminal carries the editor's own key for it as a label. Restoring asks
//! `hc` for that label, so the only thing saved on the editor's side is which
//! machine a terminal runs on, when it is not this one.

mod programs;
mod screen;
mod server;
mod terminals;

use std::path::PathBuf;

use gpui::App;

use crate::server::ServerSources;

pub use hc_client::{Foreground, TerminalRecord};
pub use programs::{
    CommandLine, Machine, OpenOptions, Placement, Program, Unreachable, adopt, end, ended,
    interrupt, machines, open, place, put_file, run, send, set_labels, show, still_title,
};
pub use screen::HcBackend;
pub use server::{BundledHerdr, BundledKind, OutdatedServer};
pub use terminals::{HcTerminals, ensure_running, switch_to_bundled};

/// Carries the editor's key of a terminal. A program that is started with it is
/// what [`open`] finds under that key.
pub const KEY_LABEL: &str = "intendo.terminal";
/// On a program that was started outside the editor and only opened in it.
const ADOPTED_LABEL: &str = "intendo.adopted";

pub fn init(cx: &mut App) {
    terminals::init_with_sources(
        hc_client::default_socket_path(),
        ServerSources::system(false),
        true,
        cx,
    );
    if let Some(terminals) = HcTerminals::try_global(cx) {
        terminals.update(cx, |terminals, cx| {
            terminals.stay_connected(cx);
        });
    }
}

pub fn init_with_socket(socket: Option<PathBuf>, cx: &mut App) {
    let explicit_socket = socket.is_some();
    terminals::init_with_sources(socket, ServerSources::system(explicit_socket), false, cx);
}

#[cfg(any(test, feature = "test-support"))]
pub fn init_for_test(
    socket: Option<PathBuf>,
    data_dir: PathBuf,
    bundled: Option<BundledHerdr>,
    search_dirs: Vec<PathBuf>,
    cx: &mut App,
) {
    terminals::init_with_sources(
        socket,
        ServerSources {
            data_dir,
            bundled,
            search_dirs,
            explicit_socket: true,
        },
        true,
        cx,
    );
}
