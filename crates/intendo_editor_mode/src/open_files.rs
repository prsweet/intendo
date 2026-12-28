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
    files::{Change, Files, Key},
    header::PROJECT,
    location::Location,
    symbols::{Outline, OutlineChanged, Symbols},
};

mod navigation;
mod rows;
mod shelf;
#[cfg(test)]
mod tests;
use navigation::Selection;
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
    selection: Selection,
    all: Option<AllFiles>,
    panes: Vec<Subscription>,
    first_choice: bool,
    visible: bool,
    #[cfg(test)]
    orderings: usize,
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
    #[cfg(test)]
    pub(crate) fn lookup_counts(&self, cx: &App) -> (usize, usize, usize) {
        (
            self.files.name_lookups,
            self.location.read(cx).name_lookups,
            self.orderings,
        )
    }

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
        cx.subscribe(
            workspace.project(),
            |this, project, event: &project::Event, cx| {
                if this.visible
                    && matches!(
                        event,
                        project::Event::WorktreeAdded(_) | project::Event::WorktreeRemoved(_)
                    )
                {
                    this.files.refresh_folders(project.read(cx), cx);
                    if this.all.is_some() {
                        this.filter(cx);
                    } else {
                        cx.notify();
                    }
                }
            },
        )
        .detach();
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
            selection: Selection::Follow,
            all: None,
            panes: Vec::new(),
            first_choice,
            visible: false,
            #[cfg(test)]
            orderings: 0,
        };
        cx.on_focus_out(&panel.focus, window, |this, _, _, cx| {
            if this.all.is_none() && this.selection != Selection::Follow {
                this.selection = Selection::Follow;
                cx.notify();
            }
        })
        .detach();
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
            self.files.clear();
            self.selection = Selection::Follow;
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
        let changed = cx.listener(Self::item_changed);
        self.files.rebuild(&workspace, window, cx, changed);
        self.expanded
            .retain(|key| self.files.entries.contains_key(key));
        self.refresh(window, cx);
    }

    fn item_changed(&mut self, key: &Key, window: &mut Window, cx: &mut Context<Self>) {
        let Some(workspace) = self.workspace.upgrade() else {
            return;
        };
        let query = self
            .all
            .as_ref()
            .map(|all| all.filter.read(cx).text(cx).trim().to_lowercase())
            .unwrap_or_default();
        match self
            .files
            .update(key, &query, workspace.read(cx), window, cx)
        {
            Some(Change::Matches) => self.filter(cx),
            Some(Change::Order)
                if self.all.is_none()
                    && self.active.as_ref() != Some(key)
                    && TabBarSettings::get_global(cx).show =>
            {
                self.refresh(window, cx);
            }
            Some(_) => cx.notify(),
            None => {}
        }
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
            if !self.focus.contains_focused(window, cx) {
                self.selection = Selection::Follow;
            }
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
        #[cfg(test)]
        {
            self.orderings += 1;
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
                    move |this, symbols, change: &OutlineChanged, window, cx| {
                        this.symbols_changed(&changed, symbols, change, window, cx);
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
        self.restore_selection(cx);
        if switched
            && self.selection == Selection::Follow
            && let Some(index) = self.active.as_ref().and_then(|key| self.main.position(key))
        {
            self.main.scroll.scroll_to_reveal_item(index);
        }
        self.reveal_current(window, cx);
        cx.notify();
    }

    fn reveal_current(&mut self, window: &Window, cx: &App) {
        let Some(key) = &self.active else { return };
        let Some(expanded) = self.outlines.get_mut(key) else {
            return;
        };
        let Outline::Ready { current, .. } = expanded.symbols.read(cx).outline() else {
            return;
        };
        if expanded.revealed != current
            && let Some(row) = current
            && (self.selection == Selection::Follow || !self.focus.contains_focused(window, cx))
            && let Some(index) = self.main.position(key)
        {
            self.main.scroll.scroll_to_reveal_item(index + 1 + row);
        }
        expanded.revealed = current;
    }

    fn symbols_changed(
        &mut self,
        key: &Key,
        symbols: &Entity<Symbols>,
        change: &OutlineChanged,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self
            .outlines
            .get(key)
            .is_none_or(|expanded| &expanded.symbols != symbols)
        {
            return;
        }
        let active = self.active.as_ref() == Some(key);
        if matches!(change, OutlineChanged::Rows)
            && let Outline::Ready { rows, .. } = symbols.read(cx).outline()
        {
            let shelf = if active || !TabBarSettings::get_global(cx).show {
                &mut self.main
            } else {
                &mut self.priority
            };
            if let Some(index) = shelf.position(key) {
                shelf.resize(index, rows.len());
            }
            self.restore_selection(cx);
        }
        if active {
            self.reveal_current(window, cx);
        }
        cx.notify();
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
                    self.selection = Selection::Follow;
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
