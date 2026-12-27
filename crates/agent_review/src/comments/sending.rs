//! How the comments get to the agents, together with what the user has edited.

use agent_hub_client::{
    ChatChoice, Comment, ScreenTime, SendComments, Standing, Step, StepId, StepState, Subject,
    comments_in_words, now_ms,
};
use agent_hub_store::{Unfinished, UnfinishedWork};
use anyhow::{Context as _, Result};
use collections::HashSet;
use futures::future::try_join_all;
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

/// What an agent has been told.
#[derive(Clone)]
pub(super) struct SentComment {
    step: StepId,
    text: String,
    /// See [`SentAs::attempts`].
    attempts: usize,
}

/// What became of the comments that one agent got.
pub(crate) struct SentToOne<'a> {
    pub step: &'a Step,
    pub standing: Standing,
    pub texts: Vec<&'a str>,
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
        let sent = steps.iter().filter_map(|step| {
            let its = || self.sent.iter().filter(|it| it.step == step.draft.id);
            its().next()?;
            let standing = match step.standing(agents) {
                // The step was done before they came, too.
                Standing::Done if its().any(|it| !it.is_done_in(step)) => Standing::Waiting,
                standing => standing,
            };
            Some(SentToOne {
                step,
                standing,
                texts: its().map(|it| it.text.as_str()).collect(),
            })
        });
        sent.collect()
    }

    fn have_arrived(
        &mut self,
        ids: &HashSet<CommentId>,
        sent: Vec<SentComment>,
        cx: &mut Context<Self>,
    ) {
        let branch = self.agents.read(cx).plan(self.plan);
        let branch = branch.and_then(|plan| plan.branch(&self.branch));
        self.sent.retain(|it| {
            let step = branch.and_then(|branch| branch.step(&it.step));
            step.is_some_and(|step| !it.is_done_in(step))
        });
        self.sent.extend(sent);
        self.comments.retain(|comment| !ids.contains(&comment.id));
        self.changed(cx);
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
        let attempts = self.comments.iter().map(|comment| {
            let step = self.is_for(comment, cx);
            step.map_or(0, |step| step.attempts.len())
        });
        let attempts = attempts.collect::<Vec<_>>();
        for (comment, attempts) in self.comments.iter_mut().zip(attempts) {
            comment.sent_as.get_or_insert_with(|| SentAs {
                id: Uuid::new_v4().to_string(),
                attempts,
            });
        }
        let for_all = self.by_agent(cx);
        let sent = for_all.iter().flat_map(|it| it.for_the_agent(cx));
        let (ids, comments): (HashSet<_>, Vec<_>) = sent.unzip();
        if comments.is_empty() {
            return;
        }
        let told = for_all
            .iter()
            .filter_map(|it| Some((it.step?, &it.comments)));
        let told = told.flat_map(|(step, comments)| {
            comments.iter().map(|(_, comment)| SentComment {
                step: step.draft.id.clone(),
                text: comment.text.trim().to_owned(),
                attempts: comment.sent_as.as_ref().map_or(0, |it| it.attempts),
            })
        });
        let told = told.collect::<Vec<_>>();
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
                        this.have_arrived(&ids, told, cx);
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

impl SentComment {
    fn is_done_in(&self, step: &Step) -> bool {
        matches!(step.state, StepState::Done { .. }) && step.attempts.len() > self.attempts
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
