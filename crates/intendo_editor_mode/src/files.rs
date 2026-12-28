use std::{
    collections::{HashMap, HashSet},
    path::Path,
};

use editor::Editor;
use file_icons::FileIcons;
use gpui::{App, Entity, EntityId, SharedString, WeakEntity, Window};
use language::Buffer;
use settings::Settings as _;
use ui::{Icon, IconName};
use workspace::{ItemHandle, Pane, WeakItemHandle, Workspace, pane};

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
    search: String,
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
}

pub(super) struct Order {
    pub main: Vec<Key>,
    pub priority: Vec<Key>,
    pub heading: &'static str,
}

impl Files {
    fn folder(item: &dyn ItemHandle, workspace: &Workspace, cx: &App) -> SharedString {
        let Some(path) = item.single_file_project_path(cx) else {
            return SharedString::default();
        };
        let Some(tree) = workspace
            .project()
            .read(cx)
            .worktree_for_id(path.worktree_id, cx)
        else {
            return SharedString::default();
        };
        let full = tree.read(cx).root_name().join(&path.path);
        full.as_unix_str()
            .rsplit_once('/')
            .map_or("", |(folder, _)| folder)
            .to_owned()
            .into()
    }

    // A dirty mark and a save also send ChangeItemTitle. Neither needs another disambiguation.
    pub fn titles_changed(&self, pane: &Entity<Pane>, workspace: &Workspace, cx: &App) -> bool {
        pane.read(cx).items().any(|item| {
            let key = Key {
                pane: pane.downgrade(),
                item: item.item_id(),
            };
            self.entries.get(&key).is_none_or(|file| {
                file.name != item.tab_content_text(0, cx)
                    || file.folder != Self::folder(item.as_ref(), workspace, cx)
            })
        })
    }

    // Tab detail depends on the other names, including names in other splits.
    pub fn rebuild(&mut self, workspace: &Workspace, window: &Window, cx: &App) {
        self.entries.clear();
        let mut unique = HashMap::new();
        let mut items = Vec::new();
        for pane in workspace.panes() {
            for item in pane.read(cx).items() {
                let key = Key {
                    pane: pane.downgrade(),
                    item: item.item_id(),
                };
                let buffer = item
                    .downcast::<Editor>()
                    .filter(|editor| editor.read(cx).mode().is_full())
                    .and_then(|editor| editor.read(cx).buffer().read(cx).as_singleton())
                    .filter(|buffer| buffer.read(cx).base_buffer().is_none())
                    .map(|buffer| buffer.downgrade());
                let name = item.tab_content_text(0, cx);
                let folder = Self::folder(item.as_ref(), workspace, cx);
                let search = if folder.is_empty() {
                    name.to_lowercase()
                } else {
                    format!("{folder}/{name}").to_lowercase()
                };
                let file = File {
                    item: item.downgrade_item(),
                    buffer,
                    name,
                    detail: None,
                    folder,
                    search,
                };
                unique.entry(file.identity()).or_insert_with(|| {
                    items.push(item.boxed_clone());
                    items.len() - 1
                });
                self.entries.insert(key, file);
            }
        }
        let details = pane::tab_details(&items, window, cx);
        for file in self.entries.values_mut() {
            if let Some(&level) = unique
                .get(&file.identity())
                .and_then(|index| details.get(*index))
                && level > 0
                && let Some(item) = file.item.upgrade()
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
                        dirty |= item.is_dirty(cx) || item.has_conflict(cx);
                        priority.push(key);
                    }
                } else if item.is_dirty(cx) || item.has_conflict(cx) {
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
