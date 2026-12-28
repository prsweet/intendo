//! Which folders are followed in git: those of the agents on screen.

use super::{tiles::Tiles, *};

impl AgentPanel {
    /// Follows the folders of the agents on screen, and no others.
    pub(in crate::agent_panel) fn track_changes(&mut self, cx: &mut Context<Self>) {
        let shown = match self.page(cx) {
            _ if !self.is_active => Vec::new(),
            None => Vec::from_iter(self.manager_terminal(cx)),
            Some(page) => {
                let tiles = self.herdr.swarm.tiles(&page);
                let mut shown = tiles.map(Tiles::terminal_ids).unwrap_or_default();
                if self.shows_pinned_manager() {
                    shown.extend(self.manager_terminal(cx));
                }
                shown
            }
        };
        let wanted = shown
            .into_iter()
            .filter_map(|id| Some((id, self.tile_directory(id, cx)?)))
            .collect::<HashMap<_, _>>();
        if wanted == self.herdr.tracked {
            return;
        }
        let previous = std::mem::replace(&mut self.herdr.tracked, wanted.clone());
        self.herdr.changes.update(cx, |changes, cx| {
            // Added first, so a folder that stays is never dropped in between.
            for (id, directory) in &wanted {
                if previous.get(id) != Some(directory) {
                    changes.track(directory.clone(), cx);
                }
            }
            for (id, directory) in &previous {
                if wanted.get(id) != Some(directory) {
                    changes.untrack(directory, cx);
                }
            }
        });
    }

    /// Where the agent is now, which may not be where it was started.
    fn tile_directory(&self, terminal_id: TerminalId, cx: &App) -> Option<PathBuf> {
        if !self.project.read(cx).is_local() || self.machine_of(terminal_id, cx).is_some() {
            return None;
        }
        // What the branch changed is not the work of the user's own terminal.
        if self.branch_of_user_terminal(terminal_id, cx).is_some() {
            return None;
        }
        let terminal = self.terminals.get(&terminal_id)?;
        terminal
            .view
            .read(cx)
            .terminal()
            .read(cx)
            .working_directory()
            .or_else(|| terminal.working_directory.clone())
    }
}
