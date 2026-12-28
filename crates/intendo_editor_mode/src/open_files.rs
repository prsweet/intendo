use std::collections::{HashMap, HashSet};

use editor::{Editor, EditorEvent};
use gpui::{
    Action, Entity, EventEmitter, FocusHandle, Focusable, ScrollStrategy, Subscription,
    UniformListScrollHandle, WeakEntity,
};
use settings::{Settings, SettingsStore};
use ui::prelude::*;
use workspace::{
    Event, MultiWorkspaceEvent, Pane, Panel, SaveIntent, TabBarSettings, Workspace,
    dock::{DockPosition, PanelEvent},
    pane,
};

use crate::{
    ShowOpenFiles,
    files::{Files, Key},
    header::PROJECT,
    location::Location,
    symbols::{Outline, OutlineChanged, Symbols},
};

mod kinds;
mod navigation;
mod rows;
mod shelf;
use shelf::{Row, Shelf};

pub(crate) struct OpenFiles {
    pub(crate) location: Entity<Location>,
    workspace: WeakEntity<Workspace>,
    focus: FocusHandle,
    files: Files,
    expanded: HashSet<Key>,
    outlines: HashMap<Key, Expanded>,
    active: Option<Key>,
    main: Shelf,
    priority: Shelf,
    heading: &'static str,
    selection: usize,
    all: Option<AllFiles>,
    panes: Vec<Subscription>,
    first_choice: bool,
    visible: bool,
    #[cfg(test)]
    kind_lookups: usize,
}

struct Expanded {
    symbols: Entity<Symbols>,
    _changes: Subscription,
    revealed: Option<usize>,
}

struct AllFiles {
    filter: Entity<Editor>,
    matches: Vec<(Key, usize)>,
    scroll: UniformListScrollHandle,
    _edits: Subscription,
}

#[derive(Clone, Copy)]
enum Intent {
    Open,
    Close,
    Pin,
    Unpin,
    Toggle,
    Jump(usize, language::Anchor),
}

impl OpenFiles {
    pub(crate) fn new(
        workspace: &Workspace,
        location: Entity<Location>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let handle = workspace.weak_handle();
        if let Some(entity) = handle.upgrade() {
            cx.subscribe_in(
                &entity,
                window,
                |this, workspace, event: &Event, window, cx| match event {
                    Event::PaneAdded(_) | Event::PaneRemoved => {
                        let panes = workspace.read(cx).panes().to_vec();
                        this.bind_panes(&panes, window, cx);
                        this.rebuild(window, cx);
                    }
                    Event::ActiveItemChanged
                        if this.visible && this.active != Key::active(workspace.read(cx), cx) =>
                    {
                        this.refresh(window, cx)
                    }
                    Event::ZoomChanged => this.visibility(window, cx),
                    _ => {}
                },
            )
            .detach();
        }
        if let Some(root) = workspace.multi_workspace().and_then(WeakEntity::upgrade) {
            cx.subscribe_in(
                &root,
                window,
                |this, _, event: &MultiWorkspaceEvent, window, cx| {
                    if matches!(event, MultiWorkspaceEvent::ActiveWorkspaceChanged { .. }) {
                        this.visibility(window, cx);
                    }
                },
            )
            .detach();
        }
        cx.observe_in(workspace.left_dock(), window, |this, _, window, cx| {
            this.visibility(window, cx)
        })
        .detach();
        cx.observe_global_in::<SettingsStore>(window, |this, window, cx| this.refresh(window, cx))
            .detach();
        let dock = workspace.left_dock().read(cx);
        let first_choice = !dock.was_restored
            && !workspace.is_restoring()
            && dock
                .visible_panel()
                .is_some_and(|panel| panel.persistent_name() == PROJECT)
            && workspace.visible_worktrees(cx).any(|tree| {
                tree.read(cx)
                    .root_entry()
                    .is_some_and(|entry| entry.is_dir())
            })
            && workspace.active_item(cx).is_none_or(|item| {
                workspace.active_pane().read(cx).preview_item_id() == Some(item.item_id())
            });
        let mut panel = Self {
            location,
            workspace: handle,
            focus: cx.focus_handle(),
            files: Files::default(),
            expanded: HashSet::new(),
            outlines: HashMap::new(),
            active: None,
            main: Shelf::new(),
            priority: Shelf::new(),
            heading: "",
            selection: 0,
            all: None,
            panes: Vec::new(),
            first_choice,
            visible: false,
            #[cfg(test)]
            kind_lookups: 0,
        };
        panel.bind_panes(workspace.panes(), window, cx);
        // Dock restoration may activate us while Workspace is still leased.
        cx.defer_in(window, |this, window, cx| this.visibility(window, cx));
        panel
    }

    fn bind_panes(&mut self, panes: &[Entity<Pane>], window: &mut Window, cx: &mut Context<Self>) {
        self.panes.clear();
        for pane in panes {
            self.panes
                .push(cx.subscribe_in(pane, window, Self::pane_event));
            let mut preview = pane.read(cx).preview_item_id();
            self.panes
                .push(cx.observe_in(pane, window, move |this, pane, window, cx| {
                    let previous = std::mem::replace(&mut preview, pane.read(cx).preview_item_id());
                    if previous != preview {
                        if previous.is_some()
                            && preview.is_none()
                            && pane
                                .read(cx)
                                .active_item()
                                .is_some_and(|item| Some(item.item_id()) == previous)
                            && pane.read(cx).has_focus(window, cx)
                        {
                            this.first_file(&pane, window, cx);
                        }
                        if this.visible {
                            cx.notify();
                        }
                    }
                }));
        }
    }

    fn pane_event(
        &mut self,
        pane: &Entity<Pane>,
        event: &pane::Event,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            pane::Event::ActivateItem {
                local,
                focus_changed,
            } => {
                if *local && *focus_changed {
                    self.first_file(pane, window, cx);
                }
                self.refresh(window, cx);
            }
            pane::Event::ItemPinned | pane::Event::ItemUnpinned => {
                // Pane queues its move after the pin count changes.
                cx.defer_in(window, |this, window, cx| this.refresh(window, cx));
            }
            pane::Event::ChangeItemTitle if self.visible => {
                if let Some(workspace) = self.workspace.upgrade()
                    && self.files.titles_changed(pane, workspace.read(cx), cx)
                {
                    self.rebuild(window, cx);
                } else {
                    self.refresh(window, cx);
                }
            }
            pane::Event::AddItem { .. } | pane::Event::RemovedItem { .. } => {
                self.rebuild(window, cx)
            }
            _ => {}
        }
    }

    pub(super) fn chose_header(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.first_choice = false;
        if name == Self::persistent_name() && self.all.is_some() {
            self.back(window, cx);
        }
    }

    fn first_file(&mut self, pane: &Entity<Pane>, window: &mut Window, cx: &mut Context<Self>) {
        if !self.first_choice {
            return;
        }
        let Some(item) = pane.read(cx).active_item() else {
            return;
        };
        if pane.read(cx).preview_item_id() == Some(item.item_id())
            || item.single_file_project_path(cx).is_none()
        {
            return;
        }
        self.first_choice = false;
        if let Some(workspace) = self.workspace.upgrade() {
            let pane = pane.downgrade();
            let item = item.item_id();
            window.defer(cx, move |window, cx| {
                workspace.update(cx, |workspace, cx| {
                    let dock = workspace.left_dock().read(cx);
                    if !dock.was_restored
                        && !workspace.is_restoring()
                        && workspace.zoomed_item().is_none()
                        && workspace.active_pane().read(cx).has_focus(window, cx)
                        && dock
                            .visible_panel()
                            .is_some_and(|panel| panel.persistent_name() == PROJECT)
                        && workspace.active_pane() == &pane
                        && workspace
                            .active_item(cx)
                            .is_some_and(|active| active.item_id() == item)
                        && workspace.active_pane().read(cx).preview_item_id() != Some(item)
                    {
                        workspace.open_panel::<Self>(window, cx);
                        workspace.serialize_workspace(window, cx);
                    }
                })
            });
        }
    }

    fn visibility(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(workspace) = self.workspace.upgrade() else {
            return;
        };
        let workspace = workspace.read(cx);
        let dock = workspace.left_dock().read(cx);
        let panel = dock.visible_panel().map(|panel| panel.persistent_name());
        self.first_choice &= panel == Some(PROJECT) && !dock.was_restored;
        let visible = panel == Some(Self::persistent_name())
            && workspace.zoomed_item().is_none()
            && workspace.multi_workspace().is_none_or(|root| {
                root.upgrade()
                    .is_some_and(|root| root.read(cx).workspace() == &self.workspace)
            });
        if self.visible == visible {
            return;
        }
        self.visible = visible;
        if visible {
            self.rebuild(window, cx);
        } else {
            self.outlines.clear();
            self.files.entries.clear();
            self.all = None;
        }
    }

    fn rebuild(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.visible {
            return;
        }
        let Some(workspace) = self.workspace.upgrade() else {
            return;
        };
        self.files.rebuild(workspace.read(cx), window, cx);
        self.expanded
            .retain(|key| self.files.entries.contains_key(key));
        self.refresh(window, cx);
    }

    fn refresh(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.visible {
            return;
        }
        let Some(workspace) = self.workspace.upgrade() else {
            return;
        };
        let workspace = workspace.read(cx);
        let active = Key::active(workspace, cx);
        let switched = active != self.active;
        if switched {
            if let Some(previous) = self.active.take() {
                self.expanded.remove(&previous);
            }
            self.active = active;
            self.expanded.extend(self.active.iter().cloned());
        }
        if self.all.is_some() {
            self.outlines.clear();
            self.filter(cx);
            return;
        }
        let order = self.files.order(workspace, self.active.as_ref(), cx);
        let visible = order
            .main
            .iter()
            .chain(&order.priority)
            .filter(|key| self.expanded.contains(*key))
            .cloned()
            .collect::<HashSet<_>>();
        self.outlines.retain(|key, _| visible.contains(key));
        for key in visible {
            if self.outlines.contains_key(&key) {
                continue;
            }
            let Some(item) = self
                .files
                .entries
                .get(&key)
                .and_then(|file| file.item.upgrade())
            else {
                continue;
            };
            if let Some(symbols) = self.location.update(cx, |location, cx| {
                location.symbols_for(item.as_ref(), window, cx)
            }) {
                let changed = key.clone();
                let changes = cx.subscribe_in(
                    &symbols,
                    window,
                    move |this, symbols, _: &OutlineChanged, window, cx| {
                        this.symbols_changed(&changed, symbols, window, cx);
                    },
                );
                self.outlines.insert(
                    key,
                    Expanded {
                        symbols,
                        _changes: changes,
                        revealed: None,
                    },
                );
            }
        }
        self.heading = order.heading;
        self.main.replace(order.main, &self.outlines, cx);
        self.priority.replace(order.priority, &self.outlines, cx);
        if switched {
            self.selection = self
                .active
                .as_ref()
                .and_then(|key| self.main.position(key))
                .unwrap_or_default();
            self.main.scroll.scroll_to_reveal_item(self.selection);
        }
        self.selection = self.selection.min(self.len().saturating_sub(1));
        cx.notify();
    }

    fn symbols_changed(
        &mut self,
        key: &Key,
        symbols: &Entity<Symbols>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(expanded) = self.outlines.get_mut(key) else {
            return;
        };
        if &expanded.symbols != symbols {
            return;
        }
        let active = self.active.as_ref() == Some(key);
        let (shelf, offset) = if active || !TabBarSettings::get_global(cx).show {
            (&mut self.main, 0)
        } else {
            (&mut self.priority, self.main.len())
        };
        let Some(index) = shelf.position(key) else {
            return;
        };
        let start = index + 1;
        if let Outline::Ready { rows, current } = symbols.read(cx).outline() {
            if let Some(previous) = shelf.resize(index, rows.len()) {
                let end = start + previous;
                let count = rows.len().max(1);
                if self.selection >= offset + end {
                    self.selection = self.selection - end + start + count;
                } else if self.selection >= offset + start {
                    self.selection = if rows.is_empty() {
                        offset + index
                    } else {
                        self.selection.min(offset + start + count - 1)
                    };
                }
            }
            if active
                && expanded.revealed != current
                && let Some(current) = current
                && !self.focus.contains_focused(window, cx)
            {
                shelf.scroll.scroll_to_reveal_item(start + current);
            }
            expanded.revealed = current;
        }
        cx.notify();
    }

    fn len(&self) -> usize {
        self.all.as_ref().map_or_else(
            || self.main.len() + self.priority.len(),
            |all| all.matches.len(),
        )
    }

    fn filter(&mut self, cx: &mut Context<Self>) {
        let Some(all) = self.all.as_mut() else { return };
        let Some(workspace) = self.workspace.upgrade() else {
            return;
        };
        let query = all.filter.read(cx).text(cx).trim().to_lowercase();
        all.matches.clear();
        for (number, pane) in workspace.read(cx).panes().iter().enumerate() {
            for item in pane.read(cx).items() {
                let key = Key {
                    pane: pane.downgrade(),
                    item: item.item_id(),
                };
                if self
                    .files
                    .entries
                    .get(&key)
                    .is_some_and(|file| file.matches(&query))
                {
                    all.matches.push((key, number + 1));
                }
            }
        }
        self.selection = self.selection.min(all.matches.len().saturating_sub(1));
        all.scroll
            .scroll_to_item(self.selection, ScrollStrategy::Nearest);
        cx.notify();
    }

    fn show_all(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let filter = cx.new(|cx| {
            let mut editor = Editor::single_line(window, cx);
            editor.set_placeholder_text("Filter by file or folder", window, cx);
            editor
        });
        let edits = cx.subscribe(&filter, |this, _, event: &EditorEvent, cx| {
            if matches!(event, EditorEvent::BufferEdited) {
                this.selection = 0;
                this.filter(cx);
            }
        });
        window.focus(&filter.focus_handle(cx), cx);
        self.all = Some(AllFiles {
            filter,
            matches: Vec::new(),
            scroll: UniformListScrollHandle::new(),
            _edits: edits,
        });
        self.selection = 0;
        self.outlines.clear();
        self.filter(cx);
    }

    fn run(&mut self, key: &Key, intent: Intent, window: &mut Window, cx: &mut Context<Self>) {
        let Some(workspace) = self.workspace.upgrade() else {
            return;
        };
        if !self.visible {
            return;
        }
        let Some((pane, index)) = key.resolve(workspace.read(cx), cx) else {
            self.rebuild(window, cx);
            return;
        };
        let pinned = index < pane.read(cx).pinned_count();
        match intent {
            Intent::Pin if !pinned => {
                pane.update(cx, |pane, cx| pane.pin_tab_at(index, window, cx))
            }
            Intent::Unpin if pinned => {
                pane.update(cx, |pane, cx| pane.unpin_tab_at(index, window, cx))
            }
            Intent::Pin | Intent::Unpin => self.refresh(window, cx),
            Intent::Close => pane.update(cx, |pane, cx| {
                pane.close_item_by_id(key.item, SaveIntent::Close, window, cx)
                    .detach_and_log_err(cx)
            }),
            Intent::Toggle => {
                if !self.expanded.remove(key) {
                    self.expanded.insert(key.clone());
                }
                self.refresh(window, cx);
            }
            Intent::Open | Intent::Jump(..) => {
                let jump = if let Intent::Jump(row, anchor) = intent {
                    let Some(expanded) = self.outlines.get(key) else {
                        return;
                    };
                    let Outline::Ready { rows, .. } = expanded.symbols.read(cx).outline() else {
                        return;
                    };
                    if rows
                        .get(row)
                        .is_none_or(|item| item.selection_range.start != anchor)
                    {
                        return;
                    }
                    Some((expanded.symbols.clone(), row))
                } else {
                    None
                };
                pane.update(cx, |pane, cx| {
                    pane.activate_item(index, true, true, window, cx)
                });
                if let Some((symbols, row)) = jump {
                    symbols.update(cx, |symbols, cx| symbols.jump(row, window, cx));
                }
                if self.all.take().is_some() {
                    self.selection = 0;
                    self.refresh(window, cx);
                }
            }
        }
    }
}

impl EventEmitter<PanelEvent> for OpenFiles {}

impl Focusable for OpenFiles {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Panel for OpenFiles {
    fn persistent_name() -> &'static str {
        "OpenFiles"
    }
    fn panel_key() -> &'static str {
        "open_files"
    }
    fn activation_focus_handle(&self, cx: &App) -> FocusHandle {
        self.all
            .as_ref()
            .map_or_else(|| self.focus.clone(), |all| all.filter.focus_handle(cx))
    }
    fn position(&self, _: &Window, _: &App) -> DockPosition {
        DockPosition::Left
    }
    fn position_is_valid(&self, position: DockPosition) -> bool {
        position == DockPosition::Left
    }
    fn set_position(&mut self, _: DockPosition, _: &mut Window, _: &mut Context<Self>) {}
    fn default_size(&self, _: &Window, _: &App) -> Pixels {
        px(240.)
    }
    fn icon(&self, _: &Window, _: &App) -> Option<IconName> {
        Some(IconName::FileMultiple)
    }
    fn icon_tooltip(&self, _: &Window, _: &App) -> Option<&'static str> {
        Some("Open files")
    }
    fn toggle_action(&self) -> Box<dyn Action> {
        Box::new(ShowOpenFiles)
    }
    fn activation_priority(&self) -> u32 {
        4
    }
}
