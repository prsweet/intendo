//! What the user has to say about a branch, until it is sent. It is kept on disk, so that
//! nothing is lost when the window is closed in the middle of it.

mod drafts;
mod lines;
mod screens;
mod sending;

use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use agent_hub_client::{
    Author, Branch, BranchId, BranchState, Plan, PlanId, Step, StepId, Subject,
};
use agent_hub_store::ProjectAgents;
use collections::{HashMap, HashSet};
use gpui::{App, Context, Entity, EntityId, SharedString, Subscription, Task};
use language::{Buffer, BufferEvent, BufferId};
use project::{Project, ProjectPath};
use serde::{Deserialize, Serialize};
use util::ResultExt as _;

pub(crate) use drafts::look_for_saved;
pub(crate) use lines::Chosen;
use lines::Surroundings;
pub(crate) use screens::Seen;
use sending::SentComment;
pub(crate) use sending::{SentToOne, keep_unfinished};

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
    /// `None` until it is sent, and again once the user has changed it.
    sent_as: Option<SentAs>,
    surroundings: Surroundings,
    #[serde(skip)]
    place: Place,
}

#[derive(Clone, Serialize, Deserialize)]
struct SentAs {
    /// See [`agent_hub_client::Comment::id`].
    id: String,
    /// How often the step had been done by then. If nobody heard that it arrived, it may
    /// be done long before it is sent again.
    attempts: usize,
}

/// Where in its file a comment is now. The lines move while others are added above them.
#[derive(Clone, Default)]
enum Place {
    /// Its file is being opened, or it is not about a file.
    #[default]
    Unknown,
    Found(Entity<Buffer>, Range<language::Anchor>),
    /// Something like it was found again, but not all that was around it. It may be meant
    /// or not.
    Similar(Entity<Buffer>, Range<language::Anchor>),
    /// Neither its file nor what it was about are there any more.
    Gone,
}

struct Writing {
    comment: CommentId,
    /// The editor or the running program that shows the box for it.
    editor: EntityId,
    /// What it was before, if it is not new.
    previous: Option<Drafted>,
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
    /// Those that agents have, until they are done and others are sent.
    sent: Vec<SentComment>,
    last_id: usize,
    writing: Option<Writing>,
    sending: Sending,
    /// While what has changed is not on disk yet.
    save: Option<Task<()>>,
    /// What the user has saved and git may not know yet.
    new_files: HashSet<ProjectPath>,
    /// When the user last saved a file of the branch.
    saved_ms: u64,
    buffers: HashMap<BufferId, Subscription>,
    _subscriptions: [Subscription; 3],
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
        let subscriptions = [
            cx.observe(&agents, |_, _, cx| cx.notify()),
            cx.on_release(|this, cx| this.save_now(cx).detach()),
            cx.on_app_quit(|this, cx| this.save_now(cx)),
        ];
        let mut this = Self {
            agents,
            plan: opened.plan,
            branch: opened.branch,
            step: opened.step,
            folder,
            since: opened.since,
            project,
            comments: Vec::new(),
            sent: Vec::new(),
            last_id: 0,
            writing: None,
            sending: Sending::Idle,
            save: None,
            new_files: HashSet::default(),
            saved_ms: 0,
            buffers: HashMap::default(),
            _subscriptions: subscriptions,
        };
        this.read_saved(cx);
        this.follow_saves(cx);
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

    /// It is another commit once more of the project was brought into the branch.
    pub fn begins_at(&mut self, since: String, cx: &mut Context<Self>) {
        if self.since != since {
            self.since = since;
            cx.notify();
        }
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

    /// Also the one that is being written now: what the user has typed is meant to be sent.
    fn is_written(&self, comment: &Drafted) -> bool {
        let writing = self.writing.as_ref();
        // It keeps its place and its number while it is changed.
        let is_changed =
            writing.is_some_and(|it| it.comment == comment.id && it.previous.is_some());
        is_changed || !comment.text.trim().is_empty()
    }

    /// How many could be sent.
    pub fn written(&self) -> usize {
        let comments = self.comments.iter();
        comments.filter(|it| self.is_written(it)).count()
    }

    /// Without the one that is being written.
    pub fn added(&self) -> usize {
        let comments = self.comments.iter().filter(|it| self.is_written(it));
        comments.filter(|it| !self.is_new(it.id)).count()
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
        self.comments.push(Drafted::new(id, about, place));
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
        if self.is_on_its_way(id) {
            return;
        }
        self.finish(cx);
        let Some(comment) = self.comment(id) else {
            return;
        };
        self.writing = Some(Writing {
            comment: id,
            editor,
            previous: Some(comment.clone()),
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
            Some(previous) => {
                if let Some(comment) = self.comment_mut(comment) {
                    comment.text = previous.text;
                    comment.chosen = previous.chosen;
                    // An agent may have it already.
                    comment.sent_as = previous.sent_as;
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
            comment.sent_as = None;
            self.changed(cx);
        }
    }

    pub fn give_to(&mut self, ids: &[CommentId], step: &StepId, cx: &mut Context<Self>) {
        for id in ids {
            let is_for = self.comment(*id).and_then(|it| self.is_for(it, cx));
            let is_the_same = is_for.is_some_and(|it| it.draft.id == *step);
            if self.is_on_its_way(*id) || is_the_same {
                continue;
            }
            if let Some(comment) = self.comment_mut(*id) {
                comment.chosen = Some(step.clone());
                comment.sent_as = None;
            }
        }
        self.changed(cx);
    }

    pub fn remove(&mut self, id: CommentId, cx: &mut Context<Self>) {
        if !self.is_on_its_way(id) {
            self.comments.retain(|comment| comment.id != id);
            self.changed(cx);
        }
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
}

impl Drafted {
    fn new(id: CommentId, about: Subject, place: Place) -> Self {
        Self {
            id,
            text: String::new(),
            about,
            suggested: None,
            chosen: None,
            sent_as: None,
            surroundings: Surroundings::default(),
            place,
        }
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
