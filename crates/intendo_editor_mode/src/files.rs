use std::{
    collections::{HashMap, HashSet},
    path::Path,
    rc::Rc,
};

use file_icons::FileIcons;
use gpui::{App, Entity, EntityId, SharedString, Subscription, WeakEntity, Window};
use language::Buffer;
use project::Project;
use settings::Settings as _;
use ui::{Icon, IconName};
use workspace::{ItemHandle, Pane, WeakItemHandle, Workspace, item::ItemEvent, pane};

use crate::symbols::Symbols;

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(super) struct Key {
    pub pane: WeakEntity<Pane>,
    pub item: EntityId,
}

impl Key {
    pub fn active(workspace: &Workspace, cx: &App) -> Option<Self> {
        let pane = workspace.active_pane();
        Some(Self {
            pane: pane.downgrade(),
            item: pane.read(cx).active_item()?.item_id(),
        })
    }

    pub fn resolve(&self, workspace: &Workspace, cx: &App) -> Option<(Entity<Pane>, usize)> {
        let pane = self.pane.upgrade()?;
        if !workspace.panes().contains(&pane) {
            return None;
        }
        let index = pane
            .read(cx)
            .items()
            .position(|item| item.item_id() == self.item)?;
        Some((pane, index))
    }
}

pub(super) struct File {
    pub item: Box<dyn WeakItemHandle>,
    pub buffer: Option<WeakEntity<Buffer>>,
    pub name: SharedString,
    pub detail: Option<SharedString>,
    pub folder: SharedString,
    pub split: Option<usize>,
    mark: Mark,
    search: String,
    _events: Subscription,
}

#[derive(Clone, Copy, PartialEq)]
enum Mark {
    Clean,
    Unsaved,
    Conflict,
}

impl Mark {
    fn of(item: &dyn ItemHandle, cx: &App) -> Self {
        if item.has_conflict(cx) {
            Self::Conflict
        } else if item.is_dirty(cx) {
            Self::Unsaved
        } else {
            Self::Clean
        }
    }
}

pub(super) enum Change {
    Row,
    Order,
    Matches,
}

impl File {
    pub fn icon(&self, item: &dyn ItemHandle, window: &Window, cx: &App) -> Icon {
        item.tab_icon(window, cx)
            .or_else(|| {
                self.buffer.as_ref().and_then(|_| {
                    FileIcons::get_icon(Path::new(&*self.name), cx).map(Icon::from_path)
                })
            })
            .unwrap_or_else(|| Icon::new(IconName::File))
    }

    fn search_text(name: &str, folder: &str) -> String {
        if folder.is_empty() {
            name.to_lowercase()
        } else {
            format!("{folder}/{name}").to_lowercase()
        }
    }

    pub fn matches(&self, query: &str) -> bool {
        self.search.contains(query)
    }

    fn identity(&self) -> EntityId {
        self.buffer
            .as_ref()
            .map_or(self.item.id(), |buffer| buffer.entity_id())
    }
}

#[derive(Default)]
pub(super) struct Files {
    pub entries: HashMap<Key, File>,
    names: HashMap<SharedString, HashSet<Key>>,
    #[cfg(test)]
    pub name_lookups: usize,
}

pub(super) struct Order {
    pub main: Vec<Key>,
    pub priority: Vec<Key>,
    pub heading: &'static str,
}

impl Files {
    fn folder(item: &dyn ItemHandle, project: &Project, cx: &App) -> SharedString {
        let Some(path) = item.single_file_project_path(cx) else {
            return SharedString::default();
        };
        let Some(full) = project.short_full_path_for_project_path(&path, cx) else {
            return SharedString::default();
        };
        let separator = project.path_style(cx).primary_separator();
        full.rsplit_once(separator)
            .map(|(folder, _)| folder.replace(separator, "/").into())
            .unwrap_or_default()
    }

    pub fn refresh_folders(&mut self, project: &Project, cx: &App) {
        for file in self.entries.values_mut() {
            if let Some(item) = file.item.upgrade() {
                file.folder = Self::folder(item.as_ref(), project, cx);
                file.search = File::search_text(&file.name, &file.folder);
            }
        }
    }

    pub fn clear(&mut self) {
        self.entries.clear();
        self.names.clear();
    }

    fn name(&mut self, item: &dyn ItemHandle, cx: &App) -> SharedString {
        #[cfg(test)]
        {
            self.name_lookups += 1;
        }
        item.tab_content_text(0, cx)
    }

    pub fn rebuild(
        &mut self,
        workspace: &Entity<Workspace>,
        window: &mut Window,
        cx: &mut App,
        changed: impl Fn(&Key, &mut Window, &mut App) + 'static,
    ) {
        let changed = Rc::new(changed);
        let mut previous = std::mem::take(&mut self.entries);
        self.names.clear();
        for pane in workspace.read(cx).panes().to_vec() {
            let items = pane.read(cx).items().cloned().collect::<Vec<_>>();
            for item in items {
                let key = Key {
                    pane: pane.downgrade(),
                    item: item.item_id(),
                };
                let file = previous.remove(&key).unwrap_or_else(|| {
                    let name = self.name(item.as_ref(), cx);
                    let folder =
                        Self::folder(item.as_ref(), workspace.read(cx).project().read(cx), cx);
                    let buffer =
                        Symbols::source(item.as_ref(), cx).map(|(_, buffer)| buffer.downgrade());
                    let changed = changed.clone();
                    let key = key.clone();
                    // The pane drops the item id when it forwards UpdateTab.
                    let events = item.subscribe_to_item_events(
                        window,
                        cx,
                        Box::new(move |event, window, cx| {
                            if matches!(event, ItemEvent::UpdateTab) {
                                changed(&key, window, cx);
                            }
                        }),
                    );
                    File {
                        search: File::search_text(&name, &folder),
                        item: item.downgrade_item(),
                        buffer,
                        name,
                        folder,
                        mark: Mark::of(item.as_ref(), cx),
                        detail: None,
                        split: None,
                        _events: events,
                    }
                });
                self.names
                    .entry(file.name.clone())
                    .or_default()
                    .insert(key.clone());
                self.entries.insert(key, file);
            }
        }
        for group in self.names.values() {
            Self::details(&mut self.entries, group, workspace.read(cx), window, cx);
        }
    }

    pub fn update(
        &mut self,
        key: &Key,
        query: &str,
        workspace: &Workspace,
        window: &Window,
        cx: &App,
    ) -> Option<Change> {
        let item = self.entries.get(key)?.item.upgrade()?;
        let name = self.name(item.as_ref(), cx);
        let folder = Self::folder(item.as_ref(), workspace.project().read(cx), cx);
        let file = self.entries.get_mut(key)?;
        let mark = Mark::of(item.as_ref(), cx);
        let previous = std::mem::replace(&mut file.mark, mark);
        let mut change = if (previous == Mark::Clean) != (mark == Mark::Clean) {
            Change::Order
        } else {
            Change::Row
        };
        if file.name == name && file.folder == folder {
            return (previous != mark).then_some(change);
        }

        let search = File::search_text(&name, &folder);
        if !query.is_empty() && file.matches(query) != search.contains(query) {
            change = Change::Matches;
        }
        file.search = search;
        file.folder = folder;
        let old = std::mem::replace(&mut file.name, name.clone());
        if old != name {
            if let Some(group) = self.names.get_mut(&old) {
                group.remove(key);
                if group.is_empty() {
                    self.names.remove(&old);
                } else {
                    Self::details(&mut self.entries, group, workspace, window, cx);
                }
            }
            self.names
                .entry(name.clone())
                .or_default()
                .insert(key.clone());
        }
        if let Some(group) = self.names.get(&name) {
            Self::details(&mut self.entries, group, workspace, window, cx);
        }
        Some(change)
    }

    fn details(
        entries: &mut HashMap<Key, File>,
        group: &HashSet<Key>,
        workspace: &Workspace,
        window: &Window,
        cx: &App,
    ) {
        if group.len() == 1 {
            if let Some(file) = group.iter().next().and_then(|key| entries.get_mut(key)) {
                file.detail = None;
                file.split = None;
            }
            return;
        }
        let mut unique = HashMap::new();
        let mut items = Vec::new();
        for key in group {
            if let Some(file) = entries.get(key)
                && let Some(item) = file.item.upgrade()
            {
                let (_, copies) = unique.entry(file.identity()).or_insert_with(|| {
                    items.push(item);
                    (items.len() - 1, 0usize)
                });
                *copies += 1;
            }
        }
        let details = pane::tab_details(&items, window, cx);
        for key in group {
            let Some(file) = entries.get_mut(key) else {
                continue;
            };
            let Some(&(index, copies)) = unique.get(&file.identity()) else {
                continue;
            };
            file.split = if copies > 1 {
                workspace
                    .panes()
                    .iter()
                    .position(|pane| pane == &key.pane)
                    .map(|index| index + 1)
            } else {
                None
            };
            file.detail = None;
            if let Some(&level) = details.get(index)
                && level > 0
                && let Some(item) = items.get(index)
            {
                let label = item.tab_content_text(level, cx);
                if let Some((parent, _)) = label.rsplit_once(['/', '\\']) {
                    file.detail = Some(parent.to_owned().into());
                }
            }
        }
    }

    pub fn order(&self, workspace: &Workspace, active: Option<&Key>, cx: &App) -> Order {
        let tabs = workspace::TabBarSettings::get_global(cx).show;
        let mut main = Vec::new();
        let mut priority = Vec::new();
        let mut seen = HashSet::new();
        if tabs
            && let Some(key) = active
            && let Some(file) = self.entries.get(key)
        {
            main.push(key.clone());
            seen.insert(file.identity());
        }
        let mut pinned = false;
        let mut dirty = false;
        let mut unsaved = Vec::new();
        for pane in workspace.panes() {
            let state = pane.read(cx);
            for (index, item) in state.items().enumerate() {
                let key = Key {
                    pane: pane.downgrade(),
                    item: item.item_id(),
                };
                if !tabs {
                    main.push(key);
                } else if index < state.pinned_count() {
                    if let Some(file) = self.entries.get(&key)
                        && seen.insert(file.identity())
                    {
                        pinned = true;
                        dirty |= file.mark != Mark::Clean;
                        priority.push(key);
                    }
                } else if self
                    .entries
                    .get(&key)
                    .is_some_and(|file| file.mark != Mark::Clean)
                {
                    unsaved.push(key);
                }
            }
        }
        for key in unsaved {
            if let Some(file) = self.entries.get(&key)
                && seen.insert(file.identity())
            {
                dirty = true;
                priority.push(key);
            }
        }
        let heading = match (pinned, dirty) {
            (true, true) => "Pinned and unsaved",
            (true, false) => "Pinned",
            _ => "Unsaved",
        };
        Order {
            main,
            priority,
            heading,
        }
    }
}
