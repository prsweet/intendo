//! Checking the agents' work by hand: open the diff of what was changed, comment on
//! lines, and send the comments back to whoever has to deal with them.

use std::path::{Path, PathBuf};

use agent_hub_client::{BranchDecision, BranchId, DecideBranch, PlanId};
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
    App, AppContext as _, BorrowAppContext as _, Context, Entity, EventEmitter, Global,
    SharedString, Task, WeakEntity, Window,
};
use intendo_modes::Mode;
use plan_view::BranchActions;
use std::sync::Arc;
use ui::prelude::*;
use workspace::{
    ItemHandle, MultiWorkspace, OpenMode, Pane, ToolbarItemEvent, ToolbarItemLocation,
    ToolbarItemView, Workspace, notifications::NotifyTaskExt as _,
};

/// Whose work is being looked at in each folder.
#[derive(Default)]
struct Reviews(HashMap<PathBuf, Review>);

impl Global for Reviews {}

#[derive(Clone)]
struct Review {
    by: ReviewedBy,
    /// Where the agents are. What they changed may be open in another workspace.
    workspace: WeakEntity<Workspace>,
    /// For the review of a branch, to know what can be done with it.
    agents: Option<Entity<ProjectAgents>>,
}

pub fn init(cx: &mut App) {
    cx.set_global(Reviews::default());
    cx.set_global(ReviewedBranch(reviewed_branch));
    cx.observe_new(|workspace: &mut Workspace, window, cx| {
        workspace.register_action(open_review);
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
    })
    .detach();
}

/// Here and not where Intendo builds its toolbars, so that the row is there wherever
/// changes can be reviewed.
fn add_toolbar(pane: &Entity<Pane>, window: &mut Window, cx: &mut Context<Workspace>) {
    pane.update(cx, |pane, cx| {
        pane.toolbar().update(cx, |toolbar, cx| {
            let review_toolbar = cx.new(|_| ReviewToolbar::default());
            toolbar.add_item(review_toolbar, window, cx);
        })
    });
}

fn open_review(
    workspace: &mut Workspace,
    action: &ReviewChanges,
    window: &mut Window,
    cx: &mut Context<Workspace>,
) {
    let ReviewChanges { root, since, by } = action.clone();
    let agents = match by {
        ReviewedBy::Agent { .. } => None,
        ReviewedBy::Branch { .. } => project_agents(workspace, cx),
    };
    let title = since
        .as_deref()
        .map(|since| review_title(&by, &root, since, agents.as_ref(), cx));
    let review = Review {
        by,
        workspace: workspace.weak_handle(),
        agents,
    };
    let since = since.zip(title);
    cx.update_global::<Reviews, _>(|reviews, _| {
        reviews.0.insert(root.clone(), review);
    });

    if works_in(workspace, &root, cx) {
        show_diff(workspace, root, since, window, cx).detach_and_notify_err(
            cx.weak_entity(),
            window,
            cx,
        );
        return;
    }
    // The work is in a folder of its own, so its files open beside this project.
    let Some(multi_workspace) = window.root::<MultiWorkspace>().flatten() else {
        return;
    };
    cx.spawn_in(window, async move |_, cx| {
        let workspace = multi_workspace
            .update_in(cx, |multi_workspace, window, cx| {
                let folders = vec![root.clone()];
                multi_workspace.open_project(folders, OpenMode::Activate, window, cx)
            })?
            .await
            .context("opening the folder of the changes")?;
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

/// The hub's view of the project whose agents are in `workspace`.
fn project_agents(workspace: &Workspace, cx: &mut App) -> Option<Entity<ProjectAgents>> {
    let directory = workspace.project().read(cx).active_project_directory(cx)?;
    let store = AgentHubStore::try_global(cx)?;
    Some(store.update(cx, |store, cx| store.project(&directory, cx)))
}

/// What the tab of the changes is called.
fn review_title(
    by: &ReviewedBy,
    root: &Path,
    since: &str,
    agents: Option<&Entity<ProjectAgents>>,
    cx: &App,
) -> SharedString {
    let title = match by {
        ReviewedBy::Agent { .. } => None,
        ReviewedBy::Branch { plan, branch } => agents
            .and_then(|agents| agents.read(cx).plan(*plan))
            .and_then(|plan| plan.branch(branch))
            .map(|branch| {
                let mut steps = branch.steps.iter();
                let step = steps.find(|step| step.folder.as_deref() == Some(root));
                step.map_or(branch.title.as_str(), |step| step.draft.title.as_str())
            }),
    };
    title_of(title, since)
}

fn title_of(title: Option<&str>, since: &str) -> SharedString {
    match title {
        Some(title) => format!("Changes of {title}").into(),
        // A commit's full hash says no more than its start.
        None => format!("Changes since {}", since.get(..7).unwrap_or(since)).into(),
    }
}

/// The branch whose changes are in front in `workspace`.
fn reviewed_branch(workspace: &Workspace, cx: &App) -> Option<(PlanId, BranchId)> {
    let diff = workspace.active_item(cx)?.downcast::<BranchDiff>()?;
    let folder = diff.read(cx).folder(cx)?;
    match &cx.try_global::<Reviews>()?.0.get(&*folder)?.by {
        ReviewedBy::Agent { .. } => None,
        ReviewedBy::Branch { plan, branch } => Some((*plan, branch.clone())),
    }
}

/// Above the changes of a branch: the way back to it, and what can be done with it.
#[derive(Default)]
struct ReviewToolbar {
    shown: Option<ShownReview>,
}

struct ShownReview {
    folder: Arc<Path>,
    review: Review,
    actions: Entity<BranchActions>,
}

impl EventEmitter<ToolbarItemEvent> for ReviewToolbar {}

impl ToolbarItemView for ReviewToolbar {
    fn set_active_pane_item(
        &mut self,
        active_pane_item: Option<&dyn ItemHandle>,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> ToolbarItemLocation {
        let diff = active_pane_item.and_then(|item| item.downcast::<BranchDiff>());
        let folder = diff.and_then(|diff| diff.read(cx).folder(cx));
        let previous = self.shown.take();
        self.shown = folder.and_then(|folder| {
            let review = cx.try_global::<Reviews>()?.0.get(&*folder)?.clone();
            let ReviewedBy::Branch { plan, branch } = review.by.clone() else {
                return None;
            };
            let agents = review.agents.clone()?;
            // Kept, so a note that is being typed survives looking elsewhere.
            let kept = previous.filter(|shown| shown.folder == folder);
            let actions = kept.map(|shown| shown.actions).unwrap_or_else(|| {
                cx.new(|cx| {
                    let mut actions = BranchActions::new(agents, plan, branch, cx);
                    actions.show_as_toolbar(cx);
                    actions
                })
            });
            Some(ShownReview {
                folder,
                review,
                actions,
            })
        });
        match self.shown {
            Some(_) => ToolbarItemLocation::Secondary,
            None => ToolbarItemLocation::Hidden,
        }
    }
}

impl Render for ReviewToolbar {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(shown) = &self.shown else {
            return div();
        };
        let review = shown.review.clone();
        div().child(
            h_flex()
                .items_start()
                .gap_2()
                .child(
                    div().debug_selector(|| "back-to-branch".into()).child(
                        Button::new("back-to-branch", "Back to the branch")
                            .tab_index(0_isize)
                            .start_icon(Icon::new(IconName::ArrowLeft).size(IconSize::XSmall))
                            .on_click(cx.listener(move |_, _, window, cx| {
                                return_to_agent(&review, window, cx)
                            })),
                    ),
                )
                .child(div().flex_1().min_w_0().child(shown.actions.clone())),
        )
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

    let sent = send_to(&review.by, message, cx);
    cx.spawn_in(window, async move |_, cx| -> Result<()> {
        // The comments stay in the diff until somebody has them.
        sent.await
            .context("Your comments are still here, but nobody got them")?;
        editor.update(cx, |editor, cx| editor.clear_review_comments(cx));
        cx.update(|window, cx| return_to_agent(&review, window, cx))
    })
    .detach_and_notify_err(cx.weak_entity(), window, cx);
}

fn send_to(by: &ReviewedBy, message: String, cx: &mut App) -> Task<Result<()>> {
    match by {
        ReviewedBy::Agent { terminal } => hc_terminal::send(terminal.clone(), message, cx),
        ReviewedBy::Branch { plan, branch } => {
            let sent_back = DecideBranch {
                plan: *plan,
                branch: branch.clone(),
                decision: BranchDecision::SendBack { note: message },
            };
            let decided = agent_hub_store::call(sent_back, cx);
            cx.background_spawn(async move { decided.await.map(drop) })
        }
    }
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
            by: ReviewedBy::Agent {
                terminal: terminal.to_key_string(),
            },
            workspace: workspace.weak_handle(),
            agents: None,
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
            panel.update(cx, |panel, cx| match &review.by {
                ReviewedBy::Agent { terminal } => {
                    let found = panel
                        .terminals(cx)
                        .into_iter()
                        .find(|it| it.id.to_key_string() == *terminal);
                    if let Some(found) = found {
                        panel.activate_terminal(found.id, false, window, cx);
                    }
                }
                ReviewedBy::Branch { plan, branch } => panel.show_branch(*plan, branch, window, cx),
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

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{TestAppContext, VisualTestContext};
    use plan_view::{Example, example_project};
    use project::{FakeFs, Project};
    use serde_json::json;
    use settings::SettingsStore;
    use util::{path, rel_path::rel_path};

    #[gpui::test]
    async fn above_the_changes_of_a_branch_are_merge_and_the_way_back(cx: &mut TestAppContext) {
        cx.update(|cx| {
            let settings = SettingsStore::test(cx);
            cx.set_global(settings);
            theme_settings::init(theme::LoadThemes::JustBase, cx);
            editor::init(cx);
            intendo_modes::init(cx);
            AgentHubStore::init_test(cx);
            init(cx);
        });
        let fs = FakeFs::new(cx.executor());
        let folder = json!({ ".git": {}, "session.rs": "new\n" });
        fs.insert_tree(path!("/project"), folder).await;
        fs.set_merge_base_content_for_repo(
            path!("/project/.git").as_ref(),
            &[("session.rs", "old\n".to_string())],
        );
        let project = Project::test(fs, [path!("/project").as_ref()], cx).await;
        let (multi_workspace, cx) =
            cx.add_window_view(|window, cx| MultiWorkspace::test_new(project, window, cx));
        let workspace = multi_workspace.read_with(cx, |it, _| it.workspace().clone());

        let state = example_project(Example::Ready);
        let branch = state.plans.first().and_then(|plan| plan.branches.first());
        let by = ReviewedBy::Branch {
            plan: state.plans[0].id,
            branch: branch.map(|branch| branch.id.clone()).unwrap(),
        };
        let agents = cx.update(|_, cx| {
            let store = AgentHubStore::try_global(cx).unwrap();
            store.update(cx, |store, cx| {
                store.project(path!("/project").as_ref(), cx)
            })
        });
        agents.update(cx, |agents, cx| agents.set_state(Some(state), cx));
        cx.run_until_parked();

        let review = ReviewChanges {
            root: path!("/project").into(),
            since: Some("1057b00420ee52d9".into()),
            by,
        };
        workspace.update_in(cx, |workspace, window, cx| {
            open_review(workspace, &review, window, cx)
        });
        let cx: &mut VisualTestContext = cx;
        cx.run_until_parked();

        assert!(cx.debug_bounds("back-to-branch").is_some());
        assert!(cx.debug_bounds("merge-branch").is_some());
    }

    #[test]
    fn the_tab_says_what_is_looked_at_and_no_long_hash() {
        let hash = "1057b00420ee52d9078a78527c5878bae10c5c68";
        assert_eq!(title_of(Some("Search"), hash), "Changes of Search");
        assert_eq!(title_of(None, hash), "Changes since 1057b00");
        assert_eq!(title_of(None, "main"), "Changes since main");
    }

    #[test]
    fn a_review_reads_like_a_numbered_list() {
        assert_eq!(review_message(&[]), None);
        let comment =
            |path: &str, first_line, last_line, code: &str, comment: &str| ReviewComment {
                path: rel_path(path).into(),
                first_line,
                last_line,
                code: code.into(),
                comment: comment.into(),
            };
        let message = review_message(&[
            comment("src/main.rs", 4, 4, "    let x = 1;", "Name this better"),
            comment("src/lib.rs", 10, 11, "a\nb", "Two lines.\nWhy both?"),
        ]);
        assert_eq!(
            message.as_deref(),
            Some(
                "I read your changes. Please go through these comments:\n\
                 \n1. src/main.rs:4\n   >     let x = 1;\n   Name this better\n\
                 \n2. src/lib.rs:10-11\n   > a\n   > b\n   Two lines.\n   Why both?"
            )
        );
    }
}
