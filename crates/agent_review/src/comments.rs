//! What the user has to say about a branch, until it is sent. It is kept on disk, so that
//! nothing is lost when the window is closed in the middle of it.

mod lines;
mod screens;

use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use agent_hub_client::{
    Author, Branch, BranchId, BranchState, Comment, Plan, PlanId, SendComments, Step, StepId,
    Subject, comments_in_words,
};
use agent_hub_store::ProjectAgents;
use anyhow::Context as _;
use collections::{HashMap, HashSet};
use db::kvp::KeyValueStore;
use gpui::{App, AppContext as _, Context, Entity, EntityId, SharedString, Subscription, Task};
use language::{Buffer, BufferEvent, BufferId};
use project::Project;
use serde::{Deserialize, Serialize};
use util::ResultExt as _;

pub(crate) use lines::Chosen;
pub(crate) use screens::Seen;

/// Typing would write to disk with every key otherwise.
const SAVE_DELAY: Duration = Duration::from_millis(100);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub(crate) struct CommentId(usize);

#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct Drafted {
    #[serde(skip)]
    pub id: CommentId,
    pub text: String,
    about: Subject,
    /// Who Intendo thinks this is for. `None` until git has said who wrote it.
    pub suggested: Option<Author>,
    /// Who the user gave it to instead.
    pub chosen: Option<StepId>,
    #[serde(skip)]
    place: Place,
}

/// Where in its file a comment is now. The lines move while others are added above them.
#[derive(Clone, Default)]
enum Place {
    /// Its file is being opened, or it is not about a file.
    #[default]
    Unknown,
    Found(Entity<Buffer>, Range<language::Anchor>),
    /// Neither its file nor what it was about are there any more.
    Gone,
}

struct Writing {
    comment: CommentId,
    /// The editor or the running program that shows the box for it.
    editor: EntityId,
    /// What it said before, if it is not new.
    previous: Option<String>,
}

#[derive(Clone, PartialEq, Eq)]
pub(crate) enum Sending {
    Idle,
    Sent,
    Failed(SharedString),
}

/// The comments that one agent gets.
pub(crate) struct ForOne<'a> {
    /// `None` if the user has to say who.
    pub step: Option<&'a Step>,
    /// With the number that each one has wherever it is shown.
    pub comments: Vec<(usize, &'a Drafted)>,
}

pub(crate) struct BranchComments {
    agents: Entity<ProjectAgents>,
    pub plan: PlanId,
    pub branch: BranchId,
    /// If only what this step does is open, and not all of the branch.
    pub step: Option<StepId>,
    folder: Arc<Path>,
    /// See [`Opened::since`].
    since: String,
    project: Entity<Project>,
    comments: Vec<Drafted>,
    last_id: usize,
    writing: Option<Writing>,
    sending: Sending,
    save: Option<Task<()>>,
    buffers: HashMap<BufferId, Subscription>,
    _subscription: Subscription,
}

impl BranchComments {
    /// Those that were written in `folder` before are there again.
    pub fn new(
        agents: Entity<ProjectAgents>,
        opened: Opened,
        folder: Arc<Path>,
        project: Entity<Project>,
        cx: &mut Context<Self>,
    ) -> Self {
        let subscription = cx.observe(&agents, |_, _, cx| cx.notify());
        let mut this = Self {
            agents,
            plan: opened.plan,
            branch: opened.branch,
            step: opened.step,
            folder,
            since: opened.since,
            project,
            comments: Vec::new(),
            last_id: 0,
            writing: None,
            sending: Sending::Idle,
            save: None,
            buffers: HashMap::default(),
            _subscription: subscription,
        };
        this.read_saved(cx);
        this
    }

    pub fn agents(&self) -> &Entity<ProjectAgents> {
        &self.agents
    }

    pub fn project(&self) -> &Entity<Project> {
        &self.project
    }

    pub fn folder(&self) -> &Path {
        &self.folder
    }

    pub fn plan<'a>(&self, cx: &'a App) -> Option<&'a Plan> {
        self.agents.read(cx).plan(self.plan)
    }

    pub fn branch<'a>(&self, cx: &'a App) -> Option<&'a Branch> {
        self.plan(cx)?.branch(&self.branch)
    }

    /// Whether the user can change files here. While agents work on the branch, both would
    /// change the same lines.
    pub fn is_editable(&self, cx: &App) -> bool {
        self.step.is_none()
            && self.branch(cx).is_some_and(|branch| {
                let is_quiet = matches!(
                    branch.state,
                    BranchState::Ready { .. } | BranchState::Failed { .. }
                );
                is_quiet && !branch.is_merging()
            })
    }

    /// Everybody who can be asked to change something.
    pub fn writers<'a>(&'a self, cx: &'a App) -> impl Iterator<Item = &'a Step> {
        let steps = self.branch(cx).map_or(&[][..], |branch| &branch.steps);
        steps.iter().filter(|step| step.can_be_corrected())
    }

    pub fn is_for<'a>(&self, comment: &Drafted, cx: &'a App) -> Option<&'a Step> {
        let suggested = comment.suggested.as_ref().map(|author| &author.step);
        let step = comment.chosen.as_ref().or(suggested)?;
        let step = self.branch(cx)?.step(step)?;
        step.can_be_corrected().then_some(step)
    }

    pub fn comment(&self, id: CommentId) -> Option<&Drafted> {
        self.comments.iter().find(|comment| comment.id == id)
    }

    fn comment_mut(&mut self, id: CommentId) -> Option<&mut Drafted> {
        self.comments.iter_mut().find(|comment| comment.id == id)
    }

    /// Those that are written, by who gets them.
    pub fn by_agent<'a>(&'a self, cx: &'a App) -> Vec<ForOne<'a>> {
        let written = self.comments.iter().filter(|it| self.is_written(it));
        let mut written = written.map(|it| (it, self.is_for(it, cx)));
        let mut written = written.by_ref().collect::<Vec<_>>();
        written.sort_by_key(|(comment, _)| comment.position(cx));
        let steps = self.branch(cx).map_or(&[][..], |branch| &branch.steps);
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
                step,
                comments: its.collect(),
            }
        });
        by_agent.filter(|it| !it.comments.is_empty()).collect()
    }

    fn is_written(&self, comment: &Drafted) -> bool {
        let is_open = self.writing.as_ref();
        match is_open.filter(|it| it.comment == comment.id) {
            // It keeps its place and its number while it is changed.
            Some(writing) => writing.previous.is_some(),
            None => !comment.text.trim().is_empty(),
        }
    }

    /// How many could be sent.
    pub fn written(&self) -> usize {
        let comments = self.comments.iter();
        comments.filter(|it| self.is_written(it)).count()
    }

    /// The comment that is being written in this editor.
    pub fn written_in(&self, editor: EntityId) -> Option<CommentId> {
        let writing = self.writing.as_ref()?;
        (writing.editor == editor).then_some(writing.comment)
    }

    /// Whether it has never been added.
    pub fn is_new(&self, id: CommentId) -> bool {
        let writing = self.writing.as_ref();
        writing.is_some_and(|it| it.comment == id && it.previous.is_none())
    }

    pub fn begin(&mut self, chosen: Chosen, editor: EntityId, cx: &mut Context<Self>) {
        let Some(file) = self.file_of(&chosen.buffer, cx) else {
            return;
        };
        self.finish(cx);
        let id = self.next_id();
        let (about, place) = chosen.described(file, cx);
        self.comments.push(Drafted {
            id,
            text: String::new(),
            about,
            suggested: None,
            chosen: None,
            place,
        });
        self.writing = Some(Writing {
            comment: id,
            editor,
            previous: None,
        });
        self.follow(&chosen.buffer, cx);
        self.look_up(id, chosen, cx);
        cx.notify();
    }

    pub fn edit(&mut self, id: CommentId, editor: EntityId, cx: &mut Context<Self>) {
        self.finish(cx);
        let Some(comment) = self.comment(id) else {
            return;
        };
        self.writing = Some(Writing {
            comment: id,
            editor,
            previous: Some(comment.text.clone()),
        });
        cx.notify();
    }

    /// Closes the box, and keeps what is in it.
    pub fn finish(&mut self, cx: &mut Context<Self>) {
        let Some(writing) = self.writing.take() else {
            return;
        };
        let id = writing.comment;
        self.comments
            .retain(|it| it.id != id || !it.text.trim().is_empty());
        self.changed(cx);
    }

    /// Closes the box, and forgets what was typed in it.
    pub fn cancel(&mut self, cx: &mut Context<Self>) {
        let Some(Writing {
            comment, previous, ..
        }) = self.writing.take()
        else {
            return;
        };
        match previous {
            Some(text) => {
                if let Some(comment) = self.comment_mut(comment) {
                    comment.text = text;
                }
                self.changed(cx);
            }
            None => self.remove(comment, cx),
        }
    }

    pub fn set_text(&mut self, id: CommentId, text: String, cx: &mut Context<Self>) {
        if let Some(comment) = self.comment_mut(id)
            && comment.text != text
        {
            comment.text = text;
            self.changed(cx);
        }
    }

    pub fn give_to(&mut self, ids: &[CommentId], step: &StepId, cx: &mut Context<Self>) {
        for comment in self.comments.iter_mut().filter(|it| ids.contains(&it.id)) {
            comment.chosen = Some(step.clone());
        }
        self.changed(cx);
    }

    pub fn remove(&mut self, id: CommentId, cx: &mut Context<Self>) {
        self.comments.retain(|comment| comment.id != id);
        self.changed(cx);
    }

    pub fn sending(&self) -> &Sending {
        &self.sending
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
    pub fn unsaved(&self, cx: &App) -> HashSet<Entity<Buffer>> {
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
        // One that is new and not added yet stays open.
        if self
            .writing
            .as_ref()
            .is_some_and(|it| it.previous.is_some())
        {
            self.finish(cx);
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
        // The agents go on from what the user sees, also where it is not saved yet.
        let unsaved = self.unsaved(cx);
        let saved = self
            .project
            .update(cx, |project, cx| project.save_buffers(unsaved, cx));
        self.sending = Sending::Sent;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let reply = match saved.await.context("saving your edits") {
                Ok(()) => cx.update(|cx| agent_hub_store::call(call, cx)).await,
                Err(error) => Err(error),
            };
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

    fn next_id(&mut self) -> CommentId {
        self.last_id += 1;
        CommentId(self.last_id)
    }

    /// The path of a file from the top of the branch.
    pub fn file_of(&self, buffer: &Entity<Buffer>, cx: &App) -> Option<PathBuf> {
        let file = project::File::from_dyn(buffer.read(cx).file())?;
        let path = file.worktree.read(cx).absolutize(&file.path);
        path.strip_prefix(&self.folder).ok().map(Path::to_owned)
    }

    /// Asks git who wrote the lines, and what was there before the branch.
    fn look_up(&self, id: CommentId, chosen: Chosen, cx: &mut Context<Self>) {
        let git_store = self.project.read(cx).git_store().clone();
        let buffer = chosen.buffer.clone();
        let (blame, diff) = git_store.update(cx, |git_store, cx| {
            (
                git_store.blame_buffer(&buffer, None, cx),
                git_store.open_display_diff(buffer.clone(), cx),
            )
        });
        cx.spawn(async move |this, cx| {
            // A file that git does not know has nobody who wrote it.
            let blame = blame.await.log_err().flatten();
            this.update(cx, |this, cx| {
                let author = this.author_of(&chosen, blame, cx);
                if let Some(comment) = this.comment_mut(id) {
                    comment.suggested = author;
                    this.changed(cx);
                }
            })
            .log_err();
            let Some(diff) = diff.await.log_err() else {
                return;
            };
            this.update(cx, |this, cx| {
                let text = chosen.text_before(&diff, cx);
                if let Some(comment) = this.comment_mut(id)
                    && let Subject::Lines { before, .. } = &mut comment.about
                {
                    *before = text;
                    this.changed(cx);
                }
            })
            .log_err();
        })
        .detach();
    }

    fn author_of(
        &self,
        chosen: &Chosen,
        blame: Option<git::blame::Blame>,
        cx: &App,
    ) -> Option<Author> {
        if let Some(step) = &self.step {
            return Some(Author {
                step: step.clone(),
                reason: agent_hub_client::AuthorReason::WroteTheLines,
            });
        }
        let entries = blame.into_iter().flat_map(|blame| blame.entries);
        let blamed = entries.map(|entry| agent_hub_client::Blamed {
            lines: entry.range,
            commit: entry.sha.to_string(),
        });
        self.branch(cx)?
            .author_of(&chosen.rows, &blamed.collect::<Vec<_>>())
    }

    /// Notices when what a comment is about changes.
    fn follow(&mut self, buffer: &Entity<Buffer>, cx: &mut Context<Self>) {
        let id = buffer.read(cx).remote_id();
        self.buffers.entry(id).or_insert_with(|| {
            cx.subscribe(buffer, |this, _, event, cx| {
                if matches!(event, BufferEvent::Edited { .. } | BufferEvent::Reloaded) {
                    this.changed(cx);
                }
            })
        });
    }

    fn changed(&mut self, cx: &mut Context<Self>) {
        cx.notify();
        self.save = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SAVE_DELAY).await;
            let save = this.update(cx, |this, cx| this.write_down(cx));
            if let Some(save) = save.log_err() {
                save.await.log_err();
            }
        }));
    }

    /// A branch that begins at another commit in the same folder is another one.
    fn saved_as(&self) -> String {
        format!("comments on {} since {}", self.folder.display(), self.since)
    }

    fn write_down(&mut self, cx: &mut Context<Self>) -> Task<anyhow::Result<()>> {
        let comments = self.comments.iter();
        let comments = comments.filter(|comment| !comment.text.trim().is_empty());
        let comments = comments.map(|comment| Drafted {
            about: comment.as_it_is_now(cx),
            ..comment.clone()
        });
        let saved = serde_json::to_string(&comments.collect::<Vec<_>>());
        let (store, key) = (KeyValueStore::global(cx), self.saved_as());
        let is_empty = self.comments.is_empty();
        cx.background_spawn(async move {
            match is_empty {
                true => store.delete_kvp(key).await,
                false => store.write_kvp(key, saved?).await,
            }
        })
    }

    fn read_saved(&mut self, cx: &mut Context<Self>) {
        let saved = KeyValueStore::global(cx).read_kvp(&self.saved_as());
        let Some(saved) = saved.log_err().flatten() else {
            return;
        };
        let comments = serde_json::from_str::<Vec<Drafted>>(&saved).log_err();
        self.comments = comments.unwrap_or_default();
        let mut files = HashSet::default();
        for index in 0..self.comments.len() {
            let id = self.next_id();
            let comment = &mut self.comments[index];
            comment.id = id;
            if let Subject::Lines { file, .. } = &comment.about {
                files.insert(file.clone());
            }
        }
        for file in files {
            self.find_again(file, cx);
        }
    }

    fn find_again(&self, file: PathBuf, cx: &mut Context<Self>) {
        let path = self.folder.join(&file);
        let opened = self.project.update(cx, |project, cx| {
            let path = project.find_project_path(&path, cx)?;
            Some(project.open_buffer(path, cx))
        });
        cx.spawn(async move |this, cx| {
            let buffer = match opened {
                Some(opened) => opened.await.log_err(),
                None => None,
            };
            this.update(cx, |this, cx| {
                if let Some(buffer) = &buffer {
                    this.follow(buffer, cx);
                }
                for comment in &mut this.comments {
                    if matches!(&comment.about, Subject::Lines { file: its, .. } if *its == file) {
                        comment.find(buffer.as_ref(), cx);
                    }
                }
                cx.notify();
            })
            .log_err();
        })
        .detach();
    }
}

/// What of a plan is in a folder.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Opened {
    pub plan: PlanId,
    pub branch: BranchId,
    pub step: Option<StepId>,
    /// The commit that it began from, or the git branch that has it.
    pub since: String,
}

impl Opened {
    pub fn in_folder(folder: &Path, plans: &[Plan]) -> Option<Self> {
        plans.iter().find_map(|plan| {
            plan.branches.iter().find_map(|branch| {
                let place = branch.place.as_ref()?;
                let mut steps = branch.steps.iter();
                let step = steps.find(|step| step.folder.as_deref() == Some(folder));
                (place.folder == folder || step.is_some()).then(|| Self {
                    plan: plan.id,
                    branch: branch.id.clone(),
                    step: step.map(|step| step.draft.id.clone()),
                    // A step began with what was in the branch then.
                    since: match step {
                        Some(_) => place.git_branch.clone(),
                        None => place.started_from.clone(),
                    },
                })
            })
        })
    }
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
