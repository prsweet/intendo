//! Checking the agents' work by hand: open the files or the changes of a branch, comment
//! on lines, and send the comments to whoever wrote them.

mod comment_box;
mod comments;
mod comments_panel;
mod in_editor;
mod open_branch;
mod program_panel;
mod room;
mod saved_screens;
mod screen;
#[cfg(feature = "test-support")]
pub use saved_screens::Screens as SavedScreens;
#[cfg(test)]
mod tests;
mod toolbar;
mod who;

use std::path::{Path, PathBuf};

use agent_hub_store::{AgentHubStore, ProjectAgents};
use agent_ui::{AgentPanel, ReviewChanges, ReviewedBranch, ReviewedBy, ShowCommit};
use anyhow::{Context as _, Result, anyhow};
use collections::HashMap;
use editor::{Editor, ReviewComment, actions::SendReviewToAgent};
use git_ui::{
    branch_diff::BranchDiff,
    commit_view::{CommitView, CommitViewOptions},
    project_diff::ProjectDiff,
};
use gpui::{
    App, AppContext as _, BorrowAppContext as _, Context, Entity, Global, SharedString, Task,
    WeakEntity, Window,
};
use intendo_modes::Mode;
use plan_view::PlanViewEvent;
use workspace::{MultiWorkspace, OpenOptions, Pane, Workspace, notifications::NotifyTaskExt as _};

use open_branch::workspace_of;
use program_panel::ProgramPanel;
use toolbar::BranchToolbar;

/// The agent whose uncommitted changes are being looked at in each folder.
#[derive(Default)]
struct Reviews(HashMap<PathBuf, Review>);

impl Global for Reviews {}

#[derive(Clone)]
struct Review {
    /// `TerminalId::to_key_string` of the agent.
    terminal: String,
    /// Where the agent is. What it changed may be open in another workspace.
    workspace: WeakEntity<Workspace>,
}

pub fn init(cx: &mut App) {
    cx.set_global(Reviews::default());
    cx.set_global(ReviewedBranch(open_branch::branch_in));
    cx.set_global(agent_ui::BranchScreens(saved_screens::view));
    cx.observe_new(|workspace: &mut Workspace, window, cx| {
        workspace.register_action(open_review);
        workspace.register_action(open_branch::open_files);
        workspace.register_action(show_commit);
        workspace.register_action(send_review);
        let Some(window) = window else {
            return;
        };
        add_toolbar(&workspace.active_pane().clone(), window, cx);
        cx.subscribe_in(&cx.entity(), window, |_, _, event, window, cx| {
            if let workspace::Event::PaneAdded(pane) = event {
                add_toolbar(pane, window, cx);
            }
        })
        .detach();
        open_branch::watch(workspace, window, cx);
    })
    .detach();
}

/// Here and not where Intendo builds its toolbars, so that the row is there wherever
/// a branch can be opened.
fn add_toolbar(pane: &Entity<Pane>, window: &mut Window, cx: &mut Context<Workspace>) {
    let workspace = cx.entity();
    pane.update(cx, |pane, cx| {
        pane.toolbar().update(cx, |toolbar, cx| {
            let branch_toolbar = cx.new(|cx| BranchToolbar::new(&workspace, window, cx));
            toolbar.add_item(branch_toolbar, window, cx);
        })
    });
}

/// What the user pressed in the toolbar of a branch.
fn from_toolbar(
    workspace: &WeakEntity<Workspace>,
    event: PlanViewEvent,
    window: &mut Window,
    cx: &mut App,
) {
    let Some(workspace) = workspace.upgrade() else {
        return;
    };
    workspace.update(cx, |workspace, cx| match event {
        PlanViewEvent::ReviewChanges { folder, since } => {
            if let Some((plan, branch)) = open_branch::branch_in(workspace, cx) {
                let review = ReviewChanges {
                    root: folder,
                    since: Some(since),
                    by: ReviewedBy::Branch { plan, branch },
                };
                open_review(workspace, &review, window, cx);
            }
        }
        PlanViewEvent::OpenFile(path) => {
            let opened = workspace.open_abs_path(path, OpenOptions::default(), window, cx);
            opened.detach_and_notify_err(cx.weak_entity(), window, cx);
        }
        PlanViewEvent::OpenTerminal { command, .. } => {
            if let Some(panel) = workspace.panel::<ProgramPanel>(cx) {
                workspace.open_panel::<ProgramPanel>(window, cx);
                panel
                    .update(cx, |panel, cx| panel.run(command, cx))
                    .detach_and_notify_err(cx.weak_entity(), window, cx);
            }
        }
        PlanViewEvent::OpenBranch(..)
        | PlanViewEvent::OpenAgent { .. }
        | PlanViewEvent::OpenFiles { .. }
        | PlanViewEvent::ShowCommit { .. } => {}
    });
}

fn open_review(
    workspace: &mut Workspace,
    action: &ReviewChanges,
    window: &mut Window,
    cx: &mut Context<Workspace>,
) {
    let ReviewChanges { root, since, by } = action.clone();
    let title = since
        .as_deref()
        .map(|since| review_title(&by, &root, since, workspace, cx));
    if let ReviewedBy::Agent { terminal } = by {
        let review = Review {
            terminal,
            workspace: workspace.weak_handle(),
        };
        cx.update_global::<Reviews, _>(|reviews, _| {
            reviews.0.insert(root.clone(), review);
        });
    }
    let since = since.zip(title);

    if works_in(workspace, &root, cx) {
        show_diff(workspace, root, since, window, cx).detach_and_notify_err(
            cx.weak_entity(),
            window,
            cx,
        );
        return;
    }
    // The work is in a folder of its own, so its files open beside this project.
    cx.spawn_in(window, async move |_, cx| {
        let opened = cx.update(|window, cx| workspace_of(root.clone(), window, cx))?;
        let workspace = opened.await.context("opening the folder of the changes")?;
        workspace
            .update_in(cx, |workspace, window, cx| {
                show_diff(workspace, root, since, window, cx)
            })?
            .await
    })
    .detach_and_notify_err(cx.weak_entity(), window, cx);
}

/// Shows what one step changed, or a whole branch once it is merged. The folders that
/// they worked in may be gone, but the project has their commits.
fn show_commit(
    workspace: &mut Workspace,
    action: &ShowCommit,
    window: &mut Window,
    cx: &mut Context<Workspace>,
) {
    let project = workspace.project().read(cx);
    let directory = project.active_project_directory(cx);
    let git_store = project.git_store().read(cx);
    let repository = directory.and_then(|directory| {
        git_store
            .repositories()
            .values()
            .filter(|it| directory.starts_with(&it.read(cx).work_directory_abs_path))
            .max_by_key(|it| it.read(cx).work_directory_abs_path.components().count())
            .cloned()
    });
    let Some(repository) = repository else {
        workspace.show_error(anyhow!("This project is not under git any more"), cx);
        return;
    };
    intendo_modes::set_mode(workspace, Mode::Editor, window, cx);
    CommitView::open(
        action.commit.clone(),
        repository.downgrade(),
        workspace.weak_handle(),
        CommitViewOptions::default(),
        window,
        cx,
    );
}

/// What the tab of the changes is called.
fn review_title(
    by: &ReviewedBy,
    root: &Path,
    since: &str,
    workspace: &Workspace,
    cx: &mut App,
) -> SharedString {
    let title = match by {
        ReviewedBy::Agent { .. } => None,
        ReviewedBy::Branch { plan, branch } => {
            let agents = project_agents(workspace, cx);
            let plan = agents.as_ref().and_then(|it| it.read(cx).plan(*plan));
            plan.and_then(|plan| plan.branch(branch)).map(|branch| {
                let mut steps = branch.steps.iter();
                let step = steps.find(|step| step.folder.as_deref() == Some(root));
                step.map_or(branch.title.as_str(), |step| step.draft.title.as_str())
            })
        }
    };
    title_of(title, since)
}

/// The hub's view of the project whose agents are in `workspace`.
fn project_agents(workspace: &Workspace, cx: &mut App) -> Option<Entity<ProjectAgents>> {
    let directory = workspace.project().read(cx).active_project_directory(cx)?;
    let store = AgentHubStore::try_global(cx)?;
    Some(store.update(cx, |store, cx| store.project(&directory, cx)))
}

fn title_of(title: Option<&str>, since: &str) -> SharedString {
    match title {
        Some(title) => format!("Changes of {title}").into(),
        // A commit's full hash says no more than its start.
        None => format!("Changes since {}", since.get(..7).unwrap_or(since)).into(),
    }
}

/// Whether the folder is part of this workspace, or the workspace part of it.
fn works_in(workspace: &Workspace, root: &Path, cx: &App) -> bool {
    workspace
        .root_paths(cx)
        .iter()
        .any(|path| path.starts_with(root) || root.starts_with(path.as_ref()))
}

/// Shows what is not committed in `root`, or everything since a commit.
fn show_diff(
    workspace: &mut Workspace,
    root: PathBuf,
    since: Option<(String, SharedString)>,
    window: &mut Window,
    cx: &mut Context<Workspace>,
) -> Task<Result<()>> {
    intendo_modes::set_mode(workspace, Mode::Editor, window, cx);
    let Some((since, title)) = since else {
        ProjectDiff::deploy_at(workspace, None, window, cx);
        return Task::ready(Ok(()));
    };
    let project = workspace.project().clone();
    // A folder that was only just opened has not been looked at for git yet.
    let scanned = project.read(cx).wait_for_initial_scan(cx);
    cx.spawn_in(window, async move |workspace, cx| {
        scanned.await;
        workspace.update_in(cx, |workspace, window, cx| {
            let git_store = project.read(cx).git_store().read(cx);
            let mut repositories = git_store.repositories().values();
            let repository = repositories
                .find(|repository| *repository.read(cx).work_directory_abs_path == *root)
                .cloned()
                .with_context(|| format!("{} is not under git any more", root.display()))?;
            BranchDiff::deploy_branch_diff_with_base_ref(
                workspace,
                project,
                repository,
                since.into(),
                None,
                None,
                window,
                cx,
            );
            if let Some(diff) = workspace.active_item_as::<BranchDiff>(cx) {
                diff.update(cx, |diff, cx| diff.set_title(title, cx));
            }
            anyhow::Ok(())
        })?
    })
}

/// The editor holding the comments of the diff that is open.
fn commented_editor(workspace: &Workspace, cx: &App) -> Option<Entity<Editor>> {
    let item = workspace.active_item(cx)?;
    let editor = if let Some(diff) = item.downcast::<ProjectDiff>() {
        diff.read(cx).editor(cx)
    } else {
        item.downcast::<BranchDiff>()?.read(cx).editor(cx)
    };
    Some(editor.read(cx).rhs_editor().clone())
}

fn send_review(
    workspace: &mut Workspace,
    _: &SendReviewToAgent,
    window: &mut Window,
    cx: &mut Context<Workspace>,
) {
    let Some(editor) = commented_editor(workspace, cx) else {
        return;
    };
    let Some(message) = review_message(&editor.read(cx).review_comments(cx)) else {
        return;
    };
    let Some(review) = review_for(workspace, cx) else {
        workspace.show_error(
            anyhow!("There is nobody to send this to. Open an agent in AI mode first."),
            cx,
        );
        return;
    };

    let sent = hc_terminal::send(review.terminal.clone(), message, cx);
    cx.spawn_in(window, async move |_, cx| -> Result<()> {
        // The comments stay in the diff until somebody has them.
        sent.await
            .context("Your comments are still here, but nobody got them")?;
        editor.update(cx, |editor, cx| editor.clear_review_comments(cx));
        cx.update(|window, cx| return_to_agent(&review, window, cx))
    })
    .detach_and_notify_err(cx.weak_entity(), window, cx);
}

/// Who gets the changes that were opened here, or else the agent last used here.
fn review_for(workspace: &Workspace, cx: &App) -> Option<Review> {
    let opened = cx
        .global::<Reviews>()
        .0
        .iter()
        .filter(|(root, review)| {
            review.workspace.upgrade().is_some() && works_in(workspace, root, cx)
        })
        .max_by_key(|(root, _)| root.components().count())
        .map(|(_, review)| review.clone());
    opened.or_else(|| {
        let terminal = workspace
            .panel::<AgentPanel>(cx)?
            .read(cx)
            .active_terminal_id()?;
        Some(Review {
            terminal: terminal.to_key_string(),
            workspace: workspace.weak_handle(),
        })
    })
}

/// Back to the agents, to watch it work on the comments.
fn return_to_agent(review: &Review, window: &mut Window, cx: &mut App) {
    let Some(workspace) = review.workspace.upgrade() else {
        return;
    };
    if let Some(multi_workspace) = window.root::<MultiWorkspace>().flatten() {
        multi_workspace.update(cx, |multi_workspace, cx| {
            multi_workspace.activate(workspace.clone(), None, window, cx);
        });
    }
    workspace.update(cx, |workspace, cx| {
        if let Some(panel) = workspace.panel::<AgentPanel>(cx) {
            panel.update(cx, |panel, cx| {
                let mut terminals = panel.terminals(cx).into_iter();
                let found = terminals.find(|it| it.id.to_key_string() == review.terminal);
                if let Some(found) = found {
                    panel.activate_terminal(found.id, false, window, cx);
                }
            });
        }
        intendo_modes::set_mode(workspace, Mode::Ai, window, cx);
    });
}

/// What the agent reads: each comment under the lines it is about.
fn review_message(comments: &[ReviewComment]) -> Option<String> {
    if comments.is_empty() {
        return None;
    }
    let mut message = String::from("I read your changes. Please go through these comments:\n");
    for (index, comment) in comments.iter().enumerate() {
        let lines = if comment.first_line == comment.last_line {
            comment.first_line.to_string()
        } else {
            format!("{}-{}", comment.first_line, comment.last_line)
        };
        message.push_str(&format!(
            "\n{}. {}:{lines}\n",
            index + 1,
            comment.path.as_unix_str()
        ));
        for line in comment.code.lines() {
            message.push_str(&format!("   > {line}\n"));
        }
        for line in comment.comment.lines() {
            message.push_str(&format!("   {line}\n"));
        }
    }
    Some(message.trim_end().to_owned())
}

/// As if `command` ran in the branch that `workspace` shows, and had printed `output`.
#[cfg(any(test, feature = "test-support"))]
pub fn show_test_program(
    workspace: &mut Workspace,
    command: &str,
    output: &str,
    window: &mut Window,
    cx: &mut Context<Workspace>,
) {
    if let Some(panel) = workspace.panel::<ProgramPanel>(cx) {
        workspace.open_panel::<ProgramPanel>(window, cx);
        panel.update(cx, |panel, cx| {
            panel.show_test_program(command, output, window, cx)
        });
    }
}

/// Where the program is shown that [`show_test_program`] has started.
#[cfg(any(test, feature = "test-support"))]
pub fn test_program_bounds(workspace: &Workspace, cx: &App) -> Option<gpui::Bounds<gpui::Pixels>> {
    let panel = workspace.panel::<ProgramPanel>(cx)?;
    Some(panel.read(cx).screen(cx)?.bounds)
}
