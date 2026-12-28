//! How the comments get to the agents, together with what the user has edited.

use agent_hub_client::{
    ChatChoice, Comment, ScreenTime, SendComments, Standing, Step, StepId, Subject,
    comments_in_words, now_ms,
};
use agent_hub_store::{Unfinished, UnfinishedWork};
use anyhow::{Context as _, Result, bail};
use collections::HashSet;
use gpui::{App, Context, Entity, Task, TaskExt as _};
use language::{Buffer, BufferEvent};
use project::{ProjectPath, buffer_store::BufferStoreEvent};
use util::ResultExt as _;
use uuid::Uuid;

use super::{BranchComments, CommentId, ForOne, Sending, SentAs};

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

/// What became of the comments that one agent got.
pub(crate) struct SentToOne<'a> {
    pub step: &'a Step,
    pub standing: Standing,
    pub texts: &'a [String],
}

impl BranchComments {
    /// Those that are written, by who gets them.
    pub fn by_agent<'a>(&'a self, cx: &'a App) -> Vec<ForOne<'a>> {
        let written = self.comments.iter().filter(|it| self.is_written(it));
        let mut written = written.map(|it| (it, self.is_for(it, cx)));
        let mut written = written.by_ref().collect::<Vec<_>>();
        written.sort_by_key(|(comment, _)| comment.position(cx));
        let branch = self.branch(cx);
        let current_screen = branch
            .and_then(|it| it.current_screen())
            .map(|it| it.file.as_path());
        let steps = branch.map_or(&[][..], |branch| &branch.steps);
        let somebody = steps.iter().map(Some).chain([None]);
        let mut number = 0;
        let by_agent = somebody.map(|step| {
            let id = |step: Option<&Step>| step.map(|step| step.draft.id.clone());
            let its = written.iter().filter(|(_, its)| id(*its) == id(step));
            let its = its.map(|(comment, _)| {
                number += 1;
                (number, *comment)
            });
            ForOne {
                current_screen,
                step,
                comments: its.collect(),
            }
        });
        by_agent.filter(|it| !it.comments.is_empty()).collect()
    }

    /// What the agents have, by who has it.
    pub fn sent<'a>(&'a self, cx: &'a App) -> Vec<SentToOne<'a>> {
        let steps = self.branch(cx).map_or(&[][..], |branch| &branch.steps);
        let agents = self.agents.read(cx).agents();
        steps
            .iter()
            .filter(|step| !step.sent_comments.is_empty())
            .map(|step| SentToOne {
                step,
                standing: step.standing(agents),
                texts: &step.sent_comments,
            })
            .collect()
    }

    /// When a file of the branch was last changed, by the user or by an agent.
    pub fn changed_ms(&self, cx: &App) -> u64 {
        let steps = self.branch(cx).map_or(&[][..], |branch| &branch.steps);
        let attempts = steps.iter().flat_map(|step| &step.attempts);
        let changed = attempts.filter(|attempt| attempt.commit.is_some());
        let changed = changed.map(|attempt| attempt.done_ms).max();
        changed.unwrap_or(0).max(self.saved_ms)
    }

    /// It holds until the step was done again, also for comments that are sent in between.
    pub fn chosen_chat(&self, step: &Step) -> Option<ChatChoice> {
        let (chat, attempts) = self.chats.get(&step.draft.id)?;
        (*attempts == step.attempts.len()).then_some(*chat)
    }

    pub fn choose_chat(&mut self, step: &StepId, chat: ChatChoice, cx: &mut Context<Self>) {
        let branch = self.branch(cx);
        let attempts = branch.and_then(|branch| Some(branch.step(step)?.attempts.len()));
        if let Some(attempts) = attempts {
            self.chats.insert(step.clone(), (chat, attempts));
            cx.notify();
        }
    }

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
            Some(_) if self.comments.iter().any(|it| self.drawing.contains(&it.id)) => {
                Some("The picture is still being drawn.")
            }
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
            comment.sent_as.get_or_insert_with(|| SentAs {
                id: Uuid::new_v4().to_string(),
            });
        }
        let for_all = self.by_agent(cx);
        let sent = for_all.iter().flat_map(|it| it.for_the_agent(cx));
        let (ids, comments): (HashSet<_>, Vec<_>) = sent.unzip();
        if comments.is_empty() {
            return;
        }
        let steps = for_all.iter().filter_map(|it| it.step);
        let chats = steps.filter_map(|step| Some((step.draft.id.clone(), self.chosen_chat(step)?)));
        let chats = chats.collect();
        let call = SendComments {
            plan: self.plan,
            branch: self.branch.clone(),
            comments,
            chats,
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
                noted.await.context("saving your comments")?;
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
                this.saved_ms = now_ms();
                cx.notify();
                this.new_files.extend(project_path(&file, cx));
                this.add_to_git(cx).detach_and_log_err(cx);
            }
        })
        .detach();
    }

    fn add_to_git(&mut self, cx: &mut Context<Self>) -> Task<Result<()>> {
        let project = self.project.read(cx);
        let git_store = project.git_store().read(cx);
        let mut pending = Vec::new();
        let mut places = Vec::new();
        for file in &self.new_files {
            let entry = project.entry_for_path(file, cx);
            if entry.is_some_and(|entry| entry.is_ignored) {
                continue;
            }
            let place =
                entry.and_then(|_| git_store.repository_and_path_for_project_path(file, cx));
            match place {
                Some((repository, path)) => places.push((file.clone(), repository, path)),
                None => pending.push(format!("Git cannot find {} yet.", file.path.as_unix_str())),
            }
        }
        let mut additions = Vec::new();
        for (file, repository, path) in places {
            let added = repository.update(cx, |repository, cx| {
                repository.stage_entries(vec![path], cx)
            });
            additions.push((file, added));
        }
        cx.spawn(async move |this, cx| {
            for (file, added) in additions {
                match added.await {
                    Ok(()) => this.update(cx, |this, _| {
                        this.new_files.remove(&file);
                    })?,
                    Err(error) => pending.push(format!("{}: {error:#}", file.path.as_unix_str())),
                }
            }
            if !pending.is_empty() {
                bail!("{}", pending.join("\n"));
            }
            Ok(())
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
                // A correction can finish between writing the comment and sending it.
                let mut about = comment.as_it_is_now(cx);
                if let Subject::Screen { when, .. } = &mut about
                    && *when == ScreenTime::Current
                    && comment.screen.is_some()
                    && comment.screen.as_deref() != self.current_screen
                {
                    *when = ScreenTime::Earlier;
                }
                let for_the_agent = Comment {
                    id: comment
                        .sent_as
                        .as_ref()
                        .map_or_else(String::new, |it| it.id.clone()),
                    step: step.clone(),
                    text: comment.text.trim().to_owned(),
                    about,
                    is_moved: suggested != Some(&step),
                };
                (comment.id, for_the_agent)
            })
        });
        comments.into_iter().flatten()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::comments::{Drafted, Place};
    use plan_view::{Example, example_project};

    #[gpui::test]
    fn a_draft_still_refers_to_the_screen_that_was_marked(cx: &mut gpui::TestAppContext) {
        let project = example_project(Example::Ready);
        let step = &project.plans[0].branches[0].steps[0];
        let about = Subject::Screen {
            command: "run".into(),
            text: "before".into(),
            commit: Some("abc".into()),
            when: ScreenTime::Current,
            picture: None,
            written_in: None,
        };
        let mut comment = Drafted::new(CommentId(1), about, Place::Unknown);
        comment.screen = Some("first".into());
        let draft = serde_json::to_vec(&comment).unwrap();
        let restored: Drafted = serde_json::from_slice(&draft).unwrap();
        cx.update(|cx| {
            let mut letter = ForOne {
                step: Some(step),
                current_screen: Some("first".as_ref()),
                comments: vec![(1, &restored)],
            };
            assert!(letter.letter(cx).contains("From commit abc."));
            letter.current_screen = Some("second".as_ref());
            assert!(letter.letter(cx).contains("at commit abc, not now."));
        });
    }
}
