// INTENDO: The watcher can report a change after the user has already closed the tab.
use super::*;
use anyhow::Context as _;
use language::Buffer;
use project::File;

pub(super) fn refresh_item(
    project: &Entity<Project>,
    item: &dyn ItemHandle,
    cx: &mut App,
) -> Task<Result<()>> {
    if !item.is_dirty(cx) || !item.can_save(cx) {
        return Task::ready(Ok(()));
    }
    let buffers = item
        .project_paths(cx)
        .into_iter()
        .filter_map(|path| project.read(cx).get_open_buffer(&path, cx))
        .collect::<Vec<_>>();
    refresh_before_save(buffers, cx)
}

pub fn refresh_before_save(
    buffers: impl IntoIterator<Item = Entity<Buffer>>,
    cx: &mut App,
) -> Task<Result<()>> {
    let mut refreshes = Vec::new();
    for buffer in buffers {
        let Some(file) = File::from_dyn(buffer.read(cx).file()) else {
            continue;
        };
        if !buffer.read(cx).is_dirty() || file.disk_state.mtime().is_none() {
            continue;
        }
        let (worktree, path) = (file.worktree.clone(), file.path.clone());
        if let Some(refresh) = worktree.update(cx, |worktree, cx| {
            Some(worktree.as_local()?.refresh_entry(path, None, cx))
        }) {
            refreshes.push((buffer, refresh));
        }
    }
    if refreshes.is_empty() {
        return Task::ready(Ok(()));
    }
    cx.spawn(async move |cx| {
        for (buffer, refresh) in refreshes {
            // There is no entry for a file that the project leaves out, such as a commit
            // message in .git. Nothing is known about it then, and it has to be saved.
            let Err(error) = refresh.await else { continue };
            // This is also how a deletion is reported, and that has a prompt of its own.
            let is_deleted = buffer.read_with(cx, |buffer, _| {
                buffer
                    .file()
                    .is_some_and(|file| file.disk_state().is_deleted())
            });
            if !is_deleted {
                return Err(error).context("Could not check the file on disk.");
            }
        }
        Ok(())
    })
}

/// Whether something was typed while the item was being written. A file without a name
/// can't be saved among search results, and mustn't keep their tab open for ever.
pub(super) fn has_later_edits(
    project: &WeakEntity<Project>,
    item: &dyn ItemHandle,
    cx: &App,
) -> bool {
    if item.buffer_kind(cx) != ItemBufferKind::Multibuffer {
        return item.is_dirty(cx);
    }
    let Some(project) = project.upgrade() else {
        return false;
    };
    let project = project.read(cx);
    item.project_paths(cx)
        .iter()
        .filter_map(|path| project.get_open_buffer(path, cx))
        .any(|buffer| buffer.read(cx).is_dirty() && !buffer.read(cx).read_only())
}

pub(super) async fn save_as(
    project: &Entity<Project>,
    pane: &Entity<Pane>,
    item: &dyn ItemHandle,
    path: ProjectPath,
    cx: &mut AsyncWindowContext,
) -> Result<bool> {
    let workspace = pane
        .read_with(cx, |pane, _| pane.workspace.clone())
        .upgrade()
        .ok_or_else(|| anyhow::anyhow!("The window was closed."))?;
    let (tabs, destination, prompt) = cx.update(|window, cx| {
        if item.project_path(cx).as_ref() == Some(&path) {
            return (Vec::new(), None, None);
        }
        let tabs = workspace
            .read(cx)
            .panes()
            .iter()
            .filter_map(|pane| {
                let tab = pane.read(cx).item_for_path(path.clone(), cx)?;
                Some((pane.clone(), tab))
            })
            .collect::<Vec<_>>();
        let destination = project.read(cx).get_open_buffer(&path, cx);
        let dirty = tabs.iter().any(|(_, tab)| tab.is_dirty(cx))
            || destination
                .as_ref()
                .is_some_and(|buffer| buffer.read(cx).is_dirty());
        let prompt = dirty.then(|| {
            let absolute = project.read(cx).absolute_path(&path, cx);
            let name = absolute
                .as_deref()
                .and_then(|path| path.file_name())
                .and_then(|name| name.to_str())
                .or_else(|| path.path.file_name())
                .unwrap_or("This file");
            window.prompt(
                PromptLevel::Warning,
                &format!("{name} is open and has unsaved changes. Saving here replaces them."),
                None,
                &["Replace", "Cancel"],
                cx,
            )
        });
        let destination = destination.map(|buffer| (buffer.clone(), buffer.read(cx).version()));
        (tabs, destination, prompt)
    })?;
    if let Some(prompt) = prompt
        && !matches!(prompt.await, Ok(0))
    {
        return Ok(false);
    }

    cx.update(|window, cx| item.save_as(project.clone(), path.clone(), window, cx))?
        .await?;
    cx.update(|window, cx| {
        // Replace only the version the user agreed to lose.
        if let Some((buffer, version)) = destination
            && buffer.read(cx).is_dirty()
            && buffer.read(cx).version() != version
        {
            return false;
        }
        for (owner, tab) in tabs {
            if tab.project_path(cx).as_ref() == Some(&path) {
                owner.update(cx, |owner, cx| {
                    owner.remove_item(tab.item_id(), false, true, window, cx);
                });
            }
        }
        !item.is_dirty(cx)
    })
}
