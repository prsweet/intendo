//! How the comments get to the agents, together with what the user has edited.

use agent_hub_client::{Comment, SendComments, comments_in_words};
use agent_hub_store::{Unfinished, UnfinishedWork};
use anyhow::{Context as _, Result};
use collections::HashSet;
use futures::future::try_join_all;
use gpui::{App, Context, Entity, Task, TaskExt as _};
use language::{Buffer, BufferEvent};
use project::{ProjectPath, buffer_store::BufferStoreEvent};
use util::ResultExt as _;
use uuid::Uuid;

use super::{BranchComments, CommentId, ForOne, Sending};

/// So that the user is asked wherever they merge the branch.
pub(crate) fn keep_unfinished(comments: &Entity<BranchComments>, cx: &mut App) {
    fn keep(comments: &BranchComments, files: usize, cx: &mut App) {
        let unfinished = Unfinished {
            comments: comments.written(),
            files,
        };
        let (plan, branch) = (comments.plan, &comments.branch);
        let step = comments.step.as_ref();
        UnfinishedWork::global(cx)
            .update(cx, |work, cx| work.set(plan, branch, step, unfinished, cx));
    }
    let keep_now = |comments: Entity<BranchComments>, cx: &mut App| {
        comments.update(cx, |comments, cx| {
            keep(comments, comments.unsaved(cx).len(), cx)
        });
    };
    keep_now(comments.clone(), cx);
    cx.observe(comments, keep_now).detach();
    // The comments are on disk then, and about its files the user was asked.
    cx.observe_release(comments, |comments, cx| keep(comments, 0, cx))
        .detach();
}

impl BranchComments {
    pub fn sending(&self) -> &Sending {
        &self.sending
    }

    /// Whether it is being sent right now. What an agent may have already can't be changed.
    pub fn is_on_its_way(&self, id: CommentId) -> bool {
        let is_sent = self.comment(id).is_some_and(|it| it.sent_as.is_some());
        self.sending == Sending::Sent && is_sent
    }

    /// Why nothing can be sent now, for the user.
    pub fn cannot_send(&self, cx: &App) -> Option<&'static str> {
        let branch = self.branch(cx);
        let has_nobody = || self.by_agent(cx).iter().any(|it| it.step.is_none());
        match branch {
            None => Some("Nothing is known about this branch right now."),
            Some(branch) if branch.state.is_over() => Some("This branch is closed."),
            Some(branch) if branch.is_merging() => Some("The branch is being merged."),
            Some(_) if has_nobody() => Some("Choose who gets each comment."),
            Some(_) => None,
        }
    }

    /// The files of the branch that the user has edited and not saved.
    fn unsaved(&self, cx: &App) -> HashSet<Entity<Buffer>> {
        let files = self.project.read(cx).opened_buffers(cx).into_iter();
        let edited = files.filter(|file| file.read(cx).is_dirty());
        edited
            .filter(|file| self.file_of(file, cx).is_some())
            .collect()
    }

    pub fn send(&mut self, cx: &mut Context<Self>) {
        if self.sending == Sending::Sent || self.cannot_send(cx).is_some() {
            return;
        }
        self.finish(cx);
        for comment in &mut self.comments {
            let id = &mut comment.sent_as;
            id.get_or_insert_with(|| Uuid::new_v4().to_string());
        }
        let for_all = self.by_agent(cx);
        let sent = for_all.iter().flat_map(|it| it.for_the_agent(cx));
        let (ids, comments): (HashSet<_>, Vec<_>) = sent.unzip();
        if comments.is_empty() {
            return;
        }
        let call = SendComments {
            plan: self.plan,
            branch: self.branch.clone(),
            comments,
        };
        // Should Intendo end before it hears that they have arrived, they are sent again
        // under the same ids, and the hub knows them.
        let noted = self.write_down(cx);
        // The agents go on from what the user sees, also where it is not saved yet.
        let unsaved = self.unsaved(cx);
        let edited = unsaved.iter().filter_map(|file| project_path(file, cx));
        self.new_files.extend(edited.collect::<Vec<_>>());
        let saved = self
            .project
            .update(cx, |project, cx| project.save_buffers(unsaved, cx));
        self.sending = Sending::Sent;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let reply = async {
                noted.await.log_err();
                saved.await.context("saving your edits")?;
                let added = this.update(cx, |this, cx| this.add_to_git(cx))?;
                added.await.context("adding your new files")?;
                cx.update(|cx| agent_hub_store::call(call, cx)).await
            };
            let reply = reply.await;
            this.update(cx, |this, cx| {
                match reply {
                    Ok(_) => {
                        this.sending = Sending::Idle;
                        this.comments.retain(|comment| !ids.contains(&comment.id));
                        this.changed(cx);
                    }
                    // They stay until somebody has them.
                    Err(error) => {
                        this.sending = Sending::Failed(format!("{error:#}").into());
                        cx.notify();
                    }
                };
            })
            .log_err();
        })
        .detach();
    }

    /// A new file belongs to the branch once the user has saved it. What programs leave
    /// behind in the folder does not. Heard from the file itself, as it may be saved by
    /// itself or under a new name.
    pub(super) fn follow_saves(&mut self, cx: &mut Context<Self>) {
        let files = self.project.read(cx).buffer_store().clone();
        for file in self.project.read(cx).opened_buffers(cx) {
            self.follow_saves_of(&file, cx);
        }
        cx.subscribe(&files, |this, _, event, cx| {
            if let BufferStoreEvent::BufferAdded(file) = event {
                this.follow_saves_of(file, cx);
            }
        })
        .detach();
    }

    fn follow_saves_of(&mut self, file: &Entity<Buffer>, cx: &mut Context<Self>) {
        cx.subscribe(file, |this, file, event, cx| {
            // Another project may be open beside it.
            if matches!(event, BufferEvent::Saved) && this.file_of(&file, cx).is_some() {
                this.new_files.extend(project_path(&file, cx));
                this.add_to_git(cx).detach_and_log_err(cx);
            }
        })
        .detach();
    }

    fn add_to_git(&mut self, cx: &mut Context<Self>) -> Task<Result<()>> {
        let project = self.project.read(cx);
        let git_store = project.git_store().clone();
        let files = self.new_files.iter().filter(|file| {
            let entry = project.entry_for_path(file, cx);
            entry.is_some_and(|entry| !entry.is_ignored)
        });
        let files = files.cloned().collect::<Vec<_>>();
        let places = files.iter().filter_map(|file| {
            let git_store = git_store.read(cx);
            git_store.repository_and_path_for_project_path(file, cx)
        });
        let added = places.collect::<Vec<_>>().into_iter();
        let added = added.map(|(repository, path)| {
            repository.update(cx, |repository, cx| {
                repository.stage_entries(vec![path], cx)
            })
        });
        let added = try_join_all(added.collect::<Vec<_>>());
        cx.spawn(async move |this, cx| {
            added.await?;
            this.update(cx, |this, _| {
                this.new_files.retain(|file| !files.contains(file));
            })
        })
    }
}

fn project_path(file: &Entity<Buffer>, cx: &App) -> Option<ProjectPath> {
    let file = project::File::from_dyn(file.read(cx).file())?;
    Some(ProjectPath {
        worktree_id: file.worktree.read(cx).id(),
        path: file.path.clone(),
    })
}

impl ForOne<'_> {
    pub fn ids(&self) -> Vec<CommentId> {
        self.comments
            .iter()
            .map(|(_, comment)| comment.id)
            .collect()
    }

    /// Word for word what the agent reads about them.
    pub fn letter(&self, cx: &App) -> String {
        let comments = self.for_the_agent(cx).map(|(_, comment)| comment);
        comments_in_words(&comments.collect::<Vec<_>>())
    }

    fn for_the_agent<'a>(&'a self, cx: &'a App) -> impl Iterator<Item = (CommentId, Comment)> + 'a {
        let step = self.step.map(|step| step.draft.id.clone());
        let comments = step.map(|step| {
            self.comments.iter().map(move |(_, comment)| {
                let suggested = comment.suggested.as_ref().map(|it| &it.step);
                let for_the_agent = Comment {
                    id: comment.sent_as.clone().unwrap_or_default(),
                    step: step.clone(),
                    text: comment.text.trim().to_owned(),
                    about: comment.as_it_is_now(cx),
                    is_moved: suggested != Some(&step),
                };
                (comment.id, for_the_agent)
            })
        });
        comments.into_iter().flatten()
    }
}
