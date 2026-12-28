//! A workspace that shows the folder of a branch. That is found out from the plans, so it
//! doesn't matter how the folder was opened, or whether Intendo was closed in between.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use agent_changes::changed_since;
use agent_hub_client::{Branch, BranchId, PlanId, Subject};
use agent_hub_store::{AgentHubStore, ProjectAgents};
use agent_ui::{AgentPanel, OpenBranchFiles};
use anyhow::{Context as _, Result, anyhow};
use editor::Editor;
use git_ui::branch_diff::BranchDiff;
use gpui::{AsyncWindowContext, Context, Entity, Subscription, Task, WeakEntity};
use intendo_modes::Mode;
use language::Point;
use project_panel::ProjectPanel;
use ui::prelude::*;
use util::ResultExt as _;
use workspace::{
    ItemHandle, MultiWorkspace, OpenMode, OpenOptions, RemovalIntent, Workspace, item::ItemEvent,
    notifications::NotifyTaskExt as _,
};

use crate::comments::{BranchComments, CommentId, Opened, keep_unfinished, look_for_saved};
use crate::comments_panel::{CommentOnLines, CommentsPanel, SendComments, ToggleComments};
use crate::in_editor;
use crate::program_panel::{CommentOnProgram, ProgramPanel, ToggleProgram};
use crate::room::make_room;

/// Looks up whose folder a workspace shows, until that is known.
struct Finder {
    workspace: WeakEntity<Workspace>,
    folder: Option<(Entity<ProjectAgents>, Subscription)>,
    leaving: Option<Task<()>>,
    waiting: Vec<Subscription>,
    _project_subscription: Subscription,
}

pub(crate) fn watch(workspace: &mut Workspace, window: &mut Window, cx: &mut Context<Workspace>) {
    workspace.register_action(|workspace, _: &ToggleComments, window, cx| {
        workspace.toggle_panel_focus::<CommentsPanel>(window, cx);
    });
    workspace.register_action(|workspace, _: &CommentOnLines, window, cx| {
        let item = workspace.active_item(cx);
        if let Some(editor) = item.and_then(|item| editor_of(&*item, cx)) {
            editor.update(cx, |editor, cx| {
                let snapshot = editor.snapshot(window, cx).display_snapshot;
                let selection = editor.selections.newest_display(&snapshot);
                let rows = selection.start.row()..selection.end.row();
                editor.show_diff_review_overlay(rows, window, cx);
            });
        }
    });
    workspace.register_action(|workspace, _: &ToggleProgram, window, cx| {
        workspace.toggle_panel_focus::<ProgramPanel>(window, cx);
    });
    workspace.register_action(|workspace, _: &CommentOnProgram, window, cx| {
        if let Some(panel) = workspace.panel::<ProgramPanel>(cx) {
            workspace.open_panel::<ProgramPanel>(window, cx);
            panel.update(cx, |panel, cx| panel.choose(window, cx));
        }
    });
    workspace.register_action(|workspace, _: &SendComments, _, cx| {
        if let Some(comments) = comments_in(workspace, cx) {
            comments.update(cx, |comments, cx| comments.send(cx));
        }
    });

    let project = workspace.project().clone();
    let this = cx.weak_entity();
    let finder = cx.new(|cx| {
        // The workspace is only being made now.
        cx.defer_in(window, Finder::look);
        Finder {
            workspace: this,
            folder: None,
            leaving: None,
            waiting: Vec::new(),
            _project_subscription: cx.subscribe_in(&project, window, Finder::project_changed),
        }
    });
    // It lives as long as the workspace.
    cx.on_release(move |_, _| drop(finder)).detach();
}

impl Finder {
    fn project_changed(
        &mut self,
        _: &Entity<project::Project>,
        event: &project::Event,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            // The workspace may be the one that is adding it.
            project::Event::WorktreeAdded(_) => cx.defer_in(window, Self::look),
            project::Event::WorktreePathsChanged { .. } => {
                cx.defer_in(window, Self::leave_if_removed)
            }
            _ => {}
        }
    }

    fn look(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(workspace), None) = (self.workspace.upgrade(), &self.folder) else {
            return;
        };
        let folders = workspace.read(cx).root_paths(cx);
        let ([folder], Some(store)) = (&folders[..], AgentHubStore::try_global(cx)) else {
            return;
        };
        let agents = store.update(cx, |store, cx| store.project(folder, cx));
        let subscription = cx.observe_in(&agents, window, {
            let folder = folder.clone();
            move |this, agents, window, cx| {
                this.show(&agents, &folder, window, cx);
                this.leave_if_removed(window, cx);
            }
        });
        self.show(&agents, folder, window, cx);
        self.folder = Some((agents, subscription));
    }

    fn show(
        &self,
        agents: &Entity<ProjectAgents>,
        folder: &Arc<Path>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(opened) = Opened::in_folder(folder, agents.read(cx).plans()) else {
            look_for_saved(agents, cx);
            return;
        };
        self.workspace
            .update(cx, |workspace, cx| match comments_in(workspace, cx) {
                None => show_as_branch(workspace, agents, opened, folder.clone(), window, cx),
                Some(comments) => {
                    show_since(workspace, &opened, cx);
                    comments.update(cx, |comments, cx| {
                        comments.begins_at(opened.since, cx);
                        comments.take_over_from_steps(cx);
                    });
                }
            })
            .log_err();
    }

    /// After a merge the folder is gone. The editor would follow it to where it is being
    /// deleted, and show that as one more project.
    fn leave_if_removed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.waiting.clear();
        let Some(workspace) = self.workspace.upgrade() else {
            return;
        };
        let shown = workspace.read(cx);
        let Some(comments) = comments_in(shown, cx) else {
            return;
        };
        let folder = comments.read(cx).folder().to_owned();
        let folders = shown.root_paths(cx);
        // With another one that the user has added, it is no longer only for the branch.
        let [root] = &folders[..] else {
            return;
        };
        // Another folder may be there already under the same name.
        let has_moved = **root != *folder;
        let fs = shown.app_state().fs.clone();
        self.leaving = Some(cx.spawn_in(window, async move |this, cx| {
            if has_moved || matches!(fs.metadata(&folder).await, Ok(None)) {
                this.update_in(cx, |this, window, cx| this.leave(&comments, window, cx))
                    .log_err();
            }
        }));
    }

    fn wait_for_edits(
        &mut self,
        workspace: &Entity<Workspace>,
        comments: &Entity<BranchComments>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if comments.read(cx).is_being_written() {
            self.waiting.push(
                cx.observe_in(comments, window, |this, comments, window, cx| {
                    if !comments.read(cx).is_being_written() {
                        this.leave_if_removed(window, cx);
                    }
                }),
            );
            return true;
        }
        let dirty = workspace.read(cx).items(cx).find(|item| item.is_dirty(cx));
        let Some(item) = dirty.map(|item| item.boxed_clone()) else {
            return false;
        };
        let finder = cx.weak_entity();
        self.waiting.push(item.subscribe_to_item_events(
            window,
            cx,
            Box::new(move |event, window, cx| {
                if event == ItemEvent::UpdateTab {
                    finder
                        .update(cx, |this, cx| this.leave_if_removed(window, cx))
                        .log_err();
                }
            }),
        ));
        let id = item.item_id();
        self.waiting.push(
            cx.subscribe_in(workspace, window, move |this, _, event, window, cx| {
                if let workspace::Event::ItemRemoved { item_id } = event
                    && *item_id == id
                {
                    this.leave_if_removed(window, cx);
                }
            }),
        );
        true
    }

    /// Closes the workspace of a branch whose folder is gone, unless the user would lose what
    /// they are writing in it. Whoever is looking at it gets back to the project.
    fn leave(
        &mut self,
        comments: &Entity<BranchComments>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let workspace = self.workspace.clone();
        let (Some(shown), Some(windows)) = (
            workspace.upgrade(),
            window.root::<MultiWorkspace>().flatten(),
        ) else {
            return;
        };
        let Some(root) = root_of(comments, cx) else {
            return;
        };
        // What there is to go back to is known only once it is merged.
        let is_merging = comments.read(cx).branch(cx).is_some_and(Branch::is_merging);
        if is_merging || self.wait_for_edits(&shown, comments, window, cx) {
            return;
        }
        let is_seen = windows.read(cx).workspace() == &shown;
        let back = is_seen.then(|| go_back(comments, window, cx));
        window
            .spawn(cx, {
                let workspace = workspace.clone();
                async move |cx| {
                    if let Some(back) = back {
                        back.await?;
                    }
                    let removed = windows.update_in(cx, |windows, window, cx| {
                        let Some(workspace) = workspace.upgrade() else {
                            return Task::ready(Ok(false));
                        };
                        let key = workspace.read(cx).project_group_key(cx);
                        let intent = match key.path_list().paths() == [root] {
                            true => RemovalIntent::KeepProject,
                            false => RemovalIntent::CloseProject,
                        };
                        windows.remove([workspace], intent, window, cx)
                    })?;
                    removed.await.map(drop)
                }
            })
            .detach_and_notify_err(workspace, window, cx);
    }
}

/// What the project had when the branch began is not new in it.
fn show_since(workspace: &Workspace, opened: &Opened, cx: &mut Context<Workspace>) {
    let git_store = workspace.project().read(cx).git_store().clone();
    let since = SharedString::from(opened.since.clone());
    git_store.update(cx, |git_store, cx| git_store.show_since(since, cx));
}

fn show_as_branch(
    workspace: &mut Workspace,
    agents: &Entity<ProjectAgents>,
    opened: Opened,
    folder: Arc<Path>,
    window: &mut Window,
    cx: &mut Context<Workspace>,
) {
    show_since(workspace, &opened, cx);
    let project = workspace.project().clone();
    let comments = cx.new(|cx| BranchComments::new(agents.clone(), opened, folder, project, cx));
    keep_unfinished(&comments, cx);
    let this = cx.weak_entity();
    let panel = cx.new(|cx| CommentsPanel::new(comments.clone(), this, cx));
    workspace.add_panel(panel, window, cx);
    // What one step does can't be run apart from the rest.
    if comments.read(cx).step.is_none() {
        let this = cx.weak_entity();
        let panel = cx.new(|cx| ProgramPanel::new(comments.clone(), this, window, cx));
        workspace.add_panel(panel, window, cx);
    }

    for item in workspace
        .items(cx)
        .map(|item| item.boxed_clone())
        .collect::<Vec<_>>()
    {
        attach(&*item, &comments, window, cx);
    }
    cx.subscribe_in(&cx.entity(), window, {
        let comments = comments.clone();
        move |_, _, event, window, cx| {
            if let workspace::Event::ItemAdded { item } = event {
                attach(&**item, &comments, window, cx);
            }
        }
    })
    .detach();
    // The list opens with the first comment, and stays as the user leaves it after that.
    let mut before = comments.read(cx).added();
    cx.observe_in(&comments, window, move |workspace, comments, window, cx| {
        let added = comments.read(cx).added();
        if before == 0 && added > 0 {
            workspace.open_panel::<CommentsPanel>(window, cx);
            let this = cx.entity();
            window.defer(cx, move |window, cx| {
                if let Some(root) = window.root::<MultiWorkspace>().flatten()
                    && root.read(cx).workspace() == &this
                {
                    make_room(&this, window, cx);
                }
            });
        }
        before = added;
    })
    .detach();
    cx.notify();
}

fn attach(
    item: &dyn ItemHandle,
    comments: &Entity<BranchComments>,
    window: &mut Window,
    cx: &mut Context<Workspace>,
) {
    let Some(editor) = editor_of(item, cx) else {
        return;
    };
    let file = editor.read(cx).buffer().read(cx).as_singleton();
    let is_elsewhere = file.is_some_and(|file| comments.read(cx).file_of(&file, cx).is_none());
    if !is_elsewhere {
        in_editor::attach(&editor, comments, window, cx);
    }
}

pub(crate) fn comments_in(workspace: &Workspace, cx: &App) -> Option<Entity<BranchComments>> {
    let panel = workspace.panel::<CommentsPanel>(cx)?;
    Some(panel.read(cx).comments().clone())
}

pub(crate) fn branch_in(workspace: &Workspace, cx: &App) -> Option<(PlanId, BranchId)> {
    let comments = comments_in(workspace, cx)?;
    let comments = comments.read(cx);
    Some((comments.plan, comments.branch.clone()))
}

pub(crate) fn editor_of(item: &dyn ItemHandle, cx: &App) -> Option<Entity<Editor>> {
    match item.downcast::<BranchDiff>() {
        Some(diff) => Some(diff.read(cx).editor(cx).read(cx).rhs_editor().clone()),
        None => item.act_as::<Editor>(cx),
    }
}

/// The workspace that shows `folder`, which is opened beside the others if there is none.
pub(crate) fn workspace_of(
    folder: PathBuf,
    window: &mut Window,
    cx: &mut App,
) -> Task<Result<Entity<Workspace>>> {
    let Some(multi_workspace) = window.root::<MultiWorkspace>().flatten() else {
        return Task::ready(Err(anyhow!("this window has no projects")));
    };
    multi_workspace.update(cx, |multi_workspace, cx| {
        let shows = |workspace: &&Entity<Workspace>| {
            let folders = workspace.read(cx).root_paths(cx);
            folders.iter().any(|its| **its == *folder)
        };
        let shown = multi_workspace.workspaces().find(shows).cloned();
        match shown {
            Some(workspace) => {
                multi_workspace.activate(workspace.clone(), None, window, cx);
                Task::ready(Ok(workspace))
            }
            None => multi_workspace.open_project(vec![folder], OpenMode::Activate, window, cx),
        }
    })
}

/// The same drafts and unsaved buffers as in the editor, without leaving the branch page.
pub(crate) fn comments_for(
    agents: Entity<ProjectAgents>,
    folder: PathBuf,
    window: &mut Window,
    cx: &mut App,
) -> Task<Result<Entity<BranchComments>>> {
    let Some(root) = window.root::<MultiWorkspace>().flatten() else {
        return Task::ready(Err(anyhow!("this window has no projects")));
    };
    let opened = root.update(cx, |root, cx| {
        let shown = root
            .workspaces()
            .find(|workspace| {
                workspace
                    .read(cx)
                    .root_paths(cx)
                    .iter()
                    .any(|path| **path == *folder)
            })
            .cloned();
        if let Some(shown) = shown {
            return Task::ready(Ok(shown));
        }
        let paths = workspace::PathList::new(std::slice::from_ref(&folder));
        root.find_or_create_local_workspace(paths, None, None, OpenMode::Add, None, window, cx)
    });
    window.spawn(cx, async move |cx| {
        let workspace = opened.await?;
        workspace.update_in(cx, |workspace, window, cx| {
            if let Some(comments) = comments_in(workspace, cx) {
                return Ok(comments);
            }
            let opened = Opened::in_folder(&folder, agents.read(cx).plans())
                .context("the branch is no longer open")?;
            show_as_branch(workspace, &agents, opened, folder.into(), window, cx);
            comments_in(workspace, cx).context("opening the branch comments")
        })?
    })
}

/// Opens the files of a branch, and one that it has changed.
pub(crate) fn open_files(
    _: &mut Workspace,
    action: &OpenBranchFiles,
    window: &mut Window,
    cx: &mut Context<Workspace>,
) {
    let OpenBranchFiles { root, since } = action.clone();
    cx.spawn_in(window, async move |_, cx| {
        let opened = cx.update(|window, cx| workspace_of(root.clone(), window, cx))?;
        let workspace = opened.await.context("opening the folder of the branch")?;
        let has_files = workspace.update_in(cx, |workspace, window, cx| {
            intendo_modes::set_mode(workspace, Mode::Editor, window, cx);
            workspace.open_panel::<ProjectPanel>(window, cx);
            workspace.items(cx).next().is_some()
        })?;
        cx.update(|window, cx| make_room(&workspace, window, cx))?;
        if has_files {
            return Ok(());
        }
        open_first_changed(&workspace, root, since, cx).await
    })
    .detach_and_notify_err(cx.weak_entity(), window, cx);
}

async fn open_first_changed(
    workspace: &Entity<Workspace>,
    root: PathBuf,
    since: String,
    cx: &mut AsyncWindowContext,
) -> Result<()> {
    let changed = changed_since(root.clone(), since);
    let changed = cx.background_spawn(changed).await?;
    let files = changed.into_iter().filter(|file| !file.binary);
    let mut files = files.map(|file| root.join(file.path));
    let Some(file) = files.find(|file| file.is_file()) else {
        return Ok(());
    };
    let opened = workspace.update_in(cx, |workspace, window, cx| {
        workspace.open_abs_path(file, OpenOptions::default(), window, cx)
    })?;
    opened.await.map(drop)
}

/// What the user wants with a comment.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Then {
    Look,
    Change,
}

/// Goes to the lines that a comment is about, or opens its picture.
pub(crate) fn show_comment(
    workspace: &WeakEntity<Workspace>,
    id: CommentId,
    then: Then,
    window: &mut Window,
    cx: &mut App,
) {
    let opened = workspace.update(cx, |workspace, cx| {
        let comments = comments_in(workspace, cx)?;
        let comments = comments.read(cx);
        let about = comments.comment(id)?.as_it_is_now(cx);
        let (path, row) = match about {
            Subject::Lines { file, first, .. } => (comments.folder().join(file), first),
            Subject::Screen { picture, .. } => (picture?, 0),
        };
        let opened = workspace.open_abs_path(path, OpenOptions::default(), window, cx);
        Some((opened, row))
    });
    let Some((opened, first)) = opened.log_err().flatten() else {
        return;
    };
    window
        .spawn(cx, async move |cx| {
            let item = opened.await?;
            cx.update(|window, cx| {
                let Some(editor) = editor_of(&*item, cx) else {
                    return;
                };
                editor.update(cx, |editor, cx| {
                    let point = Point::new(first.saturating_sub(1), 0);
                    editor.go_to_singleton_buffer_point(point, window, cx);
                });
                if then == Then::Change {
                    in_editor::edit(&editor, id, cx);
                }
            })
        })
        .detach_and_notify_err(workspace.clone(), window, cx);
}

/// Back to the agents of the project.
pub(crate) fn back_to_project(
    comments: &Entity<BranchComments>,
    workspace: WeakEntity<Workspace>,
    window: &mut Window,
    cx: &mut App,
) {
    go_back(comments, window, cx).detach_and_notify_err(workspace, window, cx);
}

/// At the page of the branch, or at the manager if the plan is over: its pages are gone.
fn go_back(
    comments: &Entity<BranchComments>,
    window: &mut Window,
    cx: &mut App,
) -> Task<Result<()>> {
    let Some(root) = root_of(comments, cx) else {
        return Task::ready(Ok(()));
    };
    let comments = comments.read(cx);
    let (plan, branch) = (comments.plan, comments.branch.clone());
    let agents = comments.agents().clone();
    let opened = workspace_of(root, window, cx);
    window.spawn(cx, async move |cx| {
        let project = opened.await.context("opening the project")?;
        project.update_in(cx, |workspace, window, cx| {
            let mut plans = agents.read(cx).plans().iter();
            let goes_on = plans.any(|its| its.id == plan && its.state.is_open());
            if let Some(panel) = workspace.panel::<AgentPanel>(cx) {
                panel.update(cx, |panel, cx| match goes_on {
                    true => panel.show_branch(plan, &branch, window, cx),
                    false => panel.show_manager(window, cx),
                });
            }
            intendo_modes::set_mode(workspace, Mode::Ai, window, cx);
        })
    })
}

fn root_of(comments: &Entity<BranchComments>, cx: &App) -> Option<PathBuf> {
    let agents = comments.read(cx).agents().read(cx);
    Some(agents.state()?.root.clone())
}
