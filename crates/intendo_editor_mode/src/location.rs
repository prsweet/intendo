use std::{any::TypeId, collections::HashMap};

use editor::{Editor, EditorSettings};
use gpui::{
    Action, Entity, EntityId, FocusHandle, Focusable, Global, Subscription, WeakEntity,
    WeakFocusHandle,
};
use intendo_modes::{Mode, TitleBarCenter};
use settings::{Settings, SettingsStore};
use ui::{ContextMenu, ContextMenuEntry, prelude::*};
use workspace::{
    Event, MultiWorkspaceEvent, Pane, TabBarSettings, Toolbar, ToolbarItemView, Workspace,
    item::{ItemEvent, ItemHandle},
};

use crate::{
    open_files::OpenFiles,
    symbols::{Outline, OutlineChanged, Symbols},
};

mod controls;

struct TitleItems {
    host: TypeId,
    breadcrumbs: fn(&Toolbar) -> Option<EntityId>,
    quick_actions: fn(&Toolbar) -> Option<EntityId>,
    file_actions: fn(&Entity<Editor>, ContextMenu, &mut App) -> ContextMenu,
    extra_controls: fn(&Editor, ContextMenu, &App) -> ContextMenu,
}

impl Global for TitleItems {}

/// Only the application knows both the title type and the pane's quick actions.
pub fn register_title<Title: Render, Path: ToolbarItemView, Actions: ToolbarItemView>(
    cx: &mut App,
    file_actions: fn(&Entity<Editor>, ContextMenu, &mut App) -> ContextMenu,
    extra_controls: fn(&Editor, ContextMenu, &App) -> ContextMenu,
) {
    cx.set_global(TitleItems {
        host: TypeId::of::<Title>(),
        breadcrumbs: |toolbar| toolbar.item_of_type::<Path>().map(|item| item.entity_id()),
        quick_actions: |toolbar| {
            toolbar
                .item_of_type::<Actions>()
                .map(|item| item.entity_id())
        },
        file_actions,
        extra_controls,
    });
    cx.set_global(TitleBarCenter(|workspace, cx| {
        let panel = workspace.panel::<OpenFiles>(cx)?;
        let location = &panel.read(cx).location;
        location.read(cx).active.as_ref()?;
        Some(location.clone().into())
    }));
}

/// Reserve the tick column even when the option is off.
pub fn editor_toggle(
    focus: &FocusHandle,
    label: &'static str,
    action: impl Action,
    checked: bool,
) -> ContextMenuEntry {
    let focus = focus.clone();
    ContextMenuEntry::new(label)
        .toggleable(IconPosition::Start, checked)
        .action(action.boxed_clone())
        .handler(move |window, cx| {
            window.focus(&focus, cx);
            window.dispatch_action(action.boxed_clone(), cx);
        })
}

pub(crate) struct Location {
    workspace: WeakEntity<Workspace>,
    shared: HashMap<EntityId, WeakEntity<Symbols>>,
    active: Option<Active>,
    panes: HashMap<WeakEntity<Pane>, Subscription>,
    space: Space,
    #[cfg(test)]
    pub(crate) draws: usize,
    #[cfg(test)]
    pub(crate) name_lookups: usize,
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Space {
    File,
    Arrows,
    Folder,
    Symbol,
}

impl Space {
    fn for_width(width: Pixels, rem_size: Pixels) -> Self {
        let threshold = |width: f32| rems_from_px(width).to_pixels(rem_size);
        if width >= threshold(480.) {
            Self::Symbol
        } else if width >= threshold(360.) {
            Self::Folder
        } else if width >= threshold(240.) {
            Self::Arrows
        } else {
            Self::File
        }
    }
}

struct Active {
    pane: WeakEntity<Pane>,
    item: Option<EntityId>,
    focus: WeakFocusHandle,
    name: SharedString,
    folder: Option<SharedString>,
    symbol: Option<SharedString>,
    editor: Option<WeakEntity<Editor>>,
    history: Option<History>,
    symbols: Option<Entity<Symbols>>,
    _subscriptions: Vec<Subscription>,
}

#[derive(PartialEq)]
struct History {
    back: bool,
    forward: bool,
}

impl History {
    fn of(pane: &Pane) -> Self {
        Self {
            back: pane.can_navigate_backward(),
            forward: pane.can_navigate_forward(),
        }
    }
}

impl Location {
    pub(crate) fn new(workspace: &Workspace, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let handle = workspace.weak_handle();
        let mut title = workspace.titlebar_item().map(|item| item.entity_id());
        if let Some(workspace) = handle.upgrade() {
            cx.observe_in(&workspace, window, move |this, workspace, window, cx| {
                let next = workspace
                    .read(cx)
                    .titlebar_item()
                    .map(|item| item.entity_id());
                if next != title {
                    title = next;
                    this.refresh(window, cx);
                }
            })
            .detach();
            cx.subscribe_in(
                &workspace,
                window,
                |this, workspace, event: &Event, window, cx| {
                    if matches!(event, Event::PaneRemoved | Event::PaneAdded(_)) {
                        this.refresh(window, cx);
                    } else if matches!(event, Event::ActiveItemChanged)
                        && let Some(active) = &this.active
                    {
                        // ActiveItemChanged also fires on every breadcrumb and caret move.
                        let pane = workspace.read(cx).active_pane();
                        if pane != &active.pane
                            || active.item != pane.read(cx).active_item().map(|item| item.item_id())
                        {
                            this.active = Some(this.bind(pane.clone(), window, cx));
                            cx.notify();
                        }
                    }
                },
            )
            .detach();
        }
        cx.subscribe_in(
            workspace.project(),
            window,
            |this, _, event: &project::Event, _, cx| {
                if matches!(
                    event,
                    project::Event::WorktreeAdded(_) | project::Event::WorktreeRemoved(_)
                ) {
                    this.update_name(cx);
                }
            },
        )
        .detach();
        for dock in workspace.all_docks() {
            cx.observe_in(dock, window, Self::dock_changed).detach();
        }
        if let Some(root) = workspace.multi_workspace().and_then(WeakEntity::upgrade) {
            cx.subscribe_in(
                &root,
                window,
                |this, _, event: &MultiWorkspaceEvent, window, cx| {
                    if matches!(event, MultiWorkspaceEvent::ActiveWorkspaceChanged { .. }) {
                        this.refresh(window, cx);
                    }
                },
            )
            .detach();
        }
        cx.observe_global_in::<SettingsStore>(window, Self::refresh)
            .detach();
        cx.defer_in(window, Self::refresh);
        Self {
            workspace: handle,
            shared: HashMap::new(),
            active: None,
            panes: HashMap::new(),
            space: Space::File,
            #[cfg(test)]
            draws: 0,
            #[cfg(test)]
            name_lookups: 0,
        }
    }

    // Neither consumer owns a cache. The last visible reference cancels the task.
    pub(crate) fn symbols_for(
        &mut self,
        item: &dyn ItemHandle,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<Entity<Symbols>> {
        if let Some(symbols) = self
            .shared
            .get(&item.item_id())
            .and_then(WeakEntity::upgrade)
        {
            return Some(symbols);
        }
        self.shared.retain(|_, weak| weak.is_upgradable());
        let symbols = Symbols::of(item, window, cx)?;
        self.shared.insert(item.item_id(), symbols.downgrade());
        Some(symbols)
    }

    fn dock_changed(
        &mut self,
        _: Entity<workspace::dock::Dock>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(workspace) = self.workspace.upgrade()
            && self.active.is_some() != self.mounted(workspace.read(cx), cx)
        {
            self.refresh(window, cx);
        }
    }

    fn mounted(&self, workspace: &Workspace, cx: &App) -> bool {
        cx.try_global::<TitleItems>().is_some_and(|items| {
            workspace
                .titlebar_item()
                .is_some_and(|title| title.entity_type() == items.host)
        }) && Mode::current(workspace, cx) != Some(Mode::Ai)
            && workspace.multi_workspace().is_none_or(|root| {
                root.upgrade()
                    .is_some_and(|root| root.read(cx).workspace() == &self.workspace)
            })
    }

    fn refresh(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(workspace) = self.workspace.upgrade() else {
            return;
        };
        let workspace = workspace.read(cx);
        let mounted = self.mounted(workspace, cx);
        let panes = if mounted {
            workspace.panes().to_vec()
        } else {
            Vec::new()
        };
        let title = workspace.titlebar_item();
        let active = mounted.then(|| workspace.active_pane().clone());
        self.panes.retain(|weak, _| {
            if panes.iter().any(|pane| pane == weak) {
                return true;
            }
            if let Some(pane) = weak.upgrade() {
                Self::restore(&pane, cx);
            }
            false
        });
        for pane in panes {
            self.panes.entry(pane.downgrade()).or_insert_with(|| {
                pane.update(cx, |pane, cx| {
                    pane.display_nav_history_buttons(None);
                    cx.notify();
                });
                cx.subscribe(&pane, |this, pane, event: &workspace::pane::Event, cx| {
                    if matches!(
                        event,
                        workspace::pane::Event::ActivateItem { .. }
                            | workspace::pane::Event::RemovedItem { .. }
                            | workspace::pane::Event::AddItem { .. }
                    ) {
                        this.place_controls(&pane, cx);
                    }
                })
            });
        }
        for pane in self.panes.keys().filter_map(WeakEntity::upgrade) {
            self.place_controls(&pane, cx);
        }
        let was_mounted = self.active.is_some();
        self.active = active.map(|pane| self.bind(pane, window, cx));
        if was_mounted != mounted
            && let Some(title) = title
        {
            App::notify(cx, title.entity_id());
        }
        if was_mounted || mounted {
            cx.notify();
        }
    }

    fn restore(pane: &Entity<Pane>, cx: &mut App) {
        pane.update(cx, |pane, cx| {
            pane.toolbar()
                .update(cx, |toolbar, cx| toolbar.set_items_in_title(Vec::new(), cx));
            pane.display_nav_history_buttons(Some(
                TabBarSettings::get_global(cx).show_nav_history_buttons,
            ));
            cx.notify();
        });
    }

    fn place_controls(&self, pane: &Entity<Pane>, cx: &mut App) {
        let pane = pane.read(cx);
        let toolbar = pane.toolbar().clone();
        let mut moved = Vec::new();
        if pane
            .active_item()
            .is_some_and(|item| ordinary_file(item.as_ref(), cx))
        {
            let items = cx.global::<TitleItems>();
            // Without tabs the path is the only name on an inactive split.
            if self.panes.len() == 1 || TabBarSettings::get_global(cx).show {
                moved.extend((items.breadcrumbs)(toolbar.read(cx)));
            }
            if EditorSettings::get_global(cx).toolbar.quick_actions {
                moved.extend((items.quick_actions)(toolbar.read(cx)));
            }
        }
        toolbar.update(cx, |toolbar, cx| toolbar.set_items_in_title(moved, cx));
    }

    fn bind(&mut self, pane: Entity<Pane>, window: &mut Window, cx: &mut Context<Self>) -> Active {
        let toolbar = pane.read(cx).toolbar().clone();
        let item = pane.read(cx).active_item();
        let history = (item.is_some()
            && self.space >= Space::Arrows
            && TabBarSettings::get_global(cx).show_nav_history_buttons)
            .then(|| History::of(pane.read(cx)));
        let mut subscriptions = Vec::new();
        if history.is_some() {
            subscriptions.push(cx.observe(&toolbar, |this, _, cx| this.history_changed(cx)));
        }
        if let Some(item) = &item {
            #[cfg(test)]
            {
                self.name_lookups += 1;
            }
            let location = cx.weak_entity();
            subscriptions.push(item.subscribe_to_item_events(
                window,
                cx,
                Box::new(move |event, _, cx| {
                    if matches!(event, ItemEvent::UpdateTab)
                        && let Some(location) = location.upgrade()
                    {
                        location.update(cx, |this, cx| this.update_name(cx));
                    }
                }),
            ));
        }
        let mut active = Active {
            pane: pane.downgrade(),
            focus: item
                .as_ref()
                .map_or_else(|| pane.focus_handle(cx), |item| item.item_focus_handle(cx))
                .downgrade(),
            item: item.as_ref().map(|item| item.item_id()),
            name: item
                .as_ref()
                .map_or_else(|| "Find a file".into(), |item| item.tab_content_text(0, cx)),
            folder: None,
            symbol: None,
            editor: None,
            history,
            symbols: None,
            _subscriptions: Vec::new(),
        };
        if let Some(item) = item.as_deref()
            && ordinary_file(item, cx)
        {
            let settings = &EditorSettings::get_global(cx).toolbar;
            if settings.quick_actions {
                active.editor = item.downcast::<Editor>().map(|editor| editor.downgrade());
            }
            if settings.breadcrumbs {
                active.folder = folder(item, self.space, cx);
                if self.space >= Space::Symbol
                    && let Some(symbols) = self.symbols_for(item, window, cx)
                {
                    active.symbol = current(&symbols, cx);
                    subscriptions.push(cx.subscribe(
                        &symbols,
                        |this, symbols, _: &OutlineChanged, cx| {
                            if let Some(active) = &mut this.active
                                && active.symbols.as_ref() == Some(&symbols)
                            {
                                let symbol = current(&symbols, cx);
                                if active.symbol != symbol {
                                    active.symbol = symbol;
                                    cx.notify();
                                }
                            }
                        },
                    ));
                    active.symbols = Some(symbols);
                }
            }
        }
        active._subscriptions = subscriptions;
        active
    }

    fn update_name(&mut self, cx: &mut Context<Self>) {
        let Some(active) = &mut self.active else {
            return;
        };
        let Some(pane) = active.pane.upgrade() else {
            return;
        };
        let Some(item) = pane.read(cx).active_item() else {
            return;
        };
        if Some(item.item_id()) != active.item {
            return;
        }
        #[cfg(test)]
        {
            self.name_lookups += 1;
        }
        let name = item.tab_content_text(0, cx);
        let folder = folder(item.as_ref(), self.space, cx);
        if active.name != name || active.folder != folder {
            active.name = name;
            active.folder = folder;
            cx.notify();
        }
    }

    fn history_changed(&mut self, cx: &mut Context<Self>) {
        if let Some(active) = &mut self.active
            && let Some(pane) = active.pane.upgrade()
            && let Some(history) = &mut active.history
        {
            let next = History::of(pane.read(cx));
            if *history != next {
                *history = next;
                cx.notify();
            }
        }
    }
}

fn ordinary_file(item: &dyn ItemHandle, cx: &App) -> bool {
    item.show_toolbar(cx) && Symbols::source(item, cx).is_some()
}

fn folder(item: &dyn ItemHandle, space: Space, cx: &App) -> Option<SharedString> {
    if space < Space::Folder
        || !EditorSettings::get_global(cx).toolbar.breadcrumbs
        || !ordinary_file(item, cx)
    {
        return None;
    }
    let path = item.single_file_project_path(cx)?;
    let editor = item.downcast::<editor::Editor>()?;
    let project = editor.read(cx).project()?.read(cx);
    let path = project.short_full_path_for_project_path(&path, cx)?;
    let separator = project.path_style(cx).primary_separator();
    let (parent, _) = path.rsplit_once(separator)?;
    Some(parent.replace(separator, " / ").into())
}

fn current(symbols: &Entity<Symbols>, cx: &App) -> Option<SharedString> {
    let Outline::Ready {
        rows,
        current: Some(index),
    } = symbols.read(cx).outline()
    else {
        return None;
    };
    Some(rows.get(index)?.name.clone())
}
