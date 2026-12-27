//! Comments on what a program shows.

use std::path::{Path, PathBuf};

use agent_changes::changed_since;
use agent_hub_client::{Author, AuthorReason, BranchScreen, ScreenTime, Subject};
use anyhow::{Context as _, Result};
use gpui::{AppContext as _, AsyncApp, Context, EntityId, Task, WeakEntity};
use util::{ResultExt as _, command::new_command};
use uuid::Uuid;

use super::{BranchComments, Chosen, CommentId, Drafted, Place, Writing};
use crate::screen::written_in;

/// In the folder that git has for the branch. Every agent may read there, nothing in it
/// becomes part of the branch, and git removes it together with the branch.
const PICTURES: &str = "intendo-pictures";

/// What the user marked on the screen of a program.
pub(crate) struct Seen {
    pub saved: Option<BranchScreen>,
    pub command: String,
    pub text: String,
    /// It is drawn while the user begins to write.
    pub picture: Task<Result<Vec<u8>>>,
}

impl BranchComments {
    pub fn begin_on_screen(
        &mut self,
        seen: Seen,
        shown_in: EntityId,
        cx: &mut Context<Self>,
    ) -> CommentId {
        self.finish(cx);
        let id = self.next_id();
        let writer = seen.saved.as_ref().and_then(|saved| {
            let step = self.branch(cx)?.step(&saved.step)?;
            step.can_be_corrected().then(|| Author {
                step: saved.step.clone(),
                reason: AuthorReason::HandedInScreen,
            })
        });
        let screen = seen.saved.as_ref().map(|saved| saved.file.clone());
        let when = if seen.saved.as_ref().is_some_and(|saved| saved.outdated()) {
            ScreenTime::BeforeChanges
        } else {
            ScreenTime::Current
        };
        let about = Subject::Screen {
            commit: seen.saved.and_then(|saved| saved.commit),
            when,
            command: seen.command,
            text: seen.text.clone(),
            picture: None,
            written_in: None,
        };
        let mut draft = Drafted::new(id, about, Place::Unknown);
        let needs_writer = writer.is_none();
        draft.screen = screen;
        draft.suggested = writer;
        self.comments.push(draft);
        self.writing = Some(Writing {
            comment: id,
            editor: shown_in,
            previous: None,
        });
        self.keep_picture(id, seen.picture, cx);
        if needs_writer {
            self.look_up_words(id, seen.text, cx);
        }
        cx.notify();
        id
    }

    fn keep_picture(
        &mut self,
        id: CommentId,
        picture: Task<Result<Vec<u8>>>,
        cx: &mut Context<Self>,
    ) {
        self.drawing.insert(id);
        let folder = self.pictures(cx);
        let branch = self.folder.clone();
        let fs = self.project.read(cx).fs().clone();
        let kept = cx.background_spawn(async move {
            // The branch page can be the first to open the folder, before the editor has
            // found its repository. Git already knows where this worktree keeps its files.
            let folder = match folder {
                Some(folder) => folder,
                None => {
                    let found = new_command("git")
                        .current_dir(&branch)
                        .args(["rev-parse", "--absolute-git-dir"])
                        .output()
                        .await?;
                    anyhow::ensure!(found.status.success(), "the branch has no git folder");
                    let directory = String::from_utf8(found.stdout)?;
                    let directory = Path::new(directory.trim_end_matches(['\r', '\n']));
                    anyhow::ensure!(directory.is_absolute(), "git returned no folder");
                    directory.join(PICTURES)
                }
            };
            let path = folder.join(format!("{}.png", Uuid::new_v4()));
            fs.create_dir(&folder).await?;
            fs.write(&path, &picture.await?).await?;
            anyhow::Ok(path)
        });
        cx.spawn(async move |this, cx| {
            // The text of the screen says most of it, so a comment goes without one too.
            let path = kept.await.context("drawing the screen").log_err();
            this.update(cx, |this, cx| {
                this.drawing.remove(&id);
                cx.notify();
                if let Some(path) = path
                    && let Some(comment) = this.comment_mut(id)
                    && let Subject::Screen { picture, .. } = &mut comment.about
                {
                    *picture = Some(path);
                    this.changed(cx);
                }
            })
            .log_err();
        })
        .detach();
    }

    fn pictures(&self, cx: &Context<Self>) -> Option<PathBuf> {
        let repositories = self.project.read(cx).repositories(cx);
        let mut repositories = repositories.values().map(|it| it.read(cx));
        let its = repositories.find(|it| it.work_directory_abs_path == self.folder)?;
        Some(its.repository_dir_abs_path.join(PICTURES))
    }

    /// Whoever wrote the words that are on the screen is likely to be the one to ask. If the
    /// branch has none of them, only the user can know who it is.
    fn look_up_words(&self, id: CommentId, text: String, cx: &mut Context<Self>) {
        let (folder, since) = (self.folder.clone(), self.since.clone());
        cx.spawn(async move |this, cx| {
            let found = find_words(text, folder.to_path_buf(), since);
            let found = cx.background_spawn(found).await.log_err().flatten();
            let author = match &found {
                Some((file, row)) => author_at(&this, &folder.join(file), *row, cx).await,
                None => None,
            };
            this.update(cx, |this, cx| {
                let author = author.or_else(|| {
                    let mut writers = this.writers(cx);
                    let only = writers.next().filter(|_| writers.next().is_none())?;
                    Some(Author {
                        step: only.draft.id.clone(),
                        reason: AuthorReason::WorkedLast,
                    })
                });
                if let Some(comment) = this.comment_mut(id) {
                    comment.suggested = author;
                    if let Subject::Screen { written_in, .. } = &mut comment.about {
                        *written_in = found.map(|(file, _)| file);
                    }
                    this.changed(cx);
                }
            })
            .log_err();
        })
        .detach();
    }
}

/// In which of the files that the branch has changed, and in which line.
async fn find_words(
    text: String,
    folder: PathBuf,
    since: String,
) -> Result<Option<(PathBuf, u32)>> {
    let changed = changed_since(folder.clone(), since).await?;
    let files = changed.into_iter().filter(|file| !file.binary);
    // One that the branch has removed can't be read, and shows nothing any more.
    let files = files.filter_map(|file| {
        let contents = std::fs::read_to_string(folder.join(&file.path)).ok()?;
        Some((file.path, contents))
    });
    let files = files.collect::<Vec<_>>();
    let contents = files.iter().map(|(_, contents)| contents.as_str());
    let found = written_in(&text, contents);
    Ok(found.and_then(|(index, row)| Some((files.get(index)?.0.clone(), row))))
}

async fn author_at(
    this: &WeakEntity<BranchComments>,
    path: &Path,
    row: u32,
    cx: &mut AsyncApp,
) -> Option<Author> {
    let opened = this.update(cx, |this, cx| {
        this.project.update(cx, |project, cx| {
            let path = project.find_project_path(path, cx)?;
            Some(project.open_buffer(path, cx))
        })
    });
    let buffer = opened.log_err()??.await.log_err()?;
    let blame = this.update(cx, |this, cx| {
        let git_store = this.project.read(cx).git_store().clone();
        git_store.update(cx, |git_store, cx| {
            git_store.blame_buffer(&buffer, None, cx)
        })
    });
    let blame = blame.log_err()?.await.log_err().flatten();
    let chosen = Chosen {
        buffer,
        rows: row..row + 1,
    };
    let author = this.read_with(cx, |this, cx| this.author_of(&chosen, blame, cx));
    author.log_err().flatten()
}
