//! Comments that nobody has yet are on disk, so that a closed window loses nothing.

use std::path::PathBuf;
use std::time::Duration;

use agent_hub_client::{BranchId, PlanId, StepId, Subject};
use agent_hub_store::{ProjectAgents, Unfinished, UnfinishedWork};
use anyhow::Result;
use collections::HashSet;
use db::kvp::KeyValueStore;
use gpui::{App, AppContext as _, Context, Entity, Task, TaskExt as _};
use util::ResultExt as _;

use super::{BranchComments, Drafted};

/// Typing would write to disk with every key otherwise.
const SAVE_DELAY: Duration = Duration::from_millis(100);

/// Not by the commit that the branch began at, as that is another one once more of the
/// project was brought in.
fn saved_as(plan: PlanId, branch: &BranchId, step: Option<&StepId>) -> String {
    let step = step.map(|step| format!(", step {step}"));
    let step = step.unwrap_or_default();
    format!("comments on plan {plan}, branch {branch}{step}")
}

fn read(key: &str, cx: &App) -> Vec<Drafted> {
    let saved = KeyValueStore::global(cx).read_kvp(key);
    let saved = saved.log_err().flatten();
    let comments = saved.and_then(|saved| serde_json::from_str(&saved).log_err());
    comments.unwrap_or_default()
}

fn forget(key: String, cx: &App) {
    let store = KeyValueStore::global(cx);
    let forgotten = cx.background_spawn(async move { store.delete_kvp(key).await });
    forgotten.detach_and_log_err(cx);
}

/// Finds out in which branches of a project the user has begun to comment before Intendo
/// was closed. Nobody has opened them since, and they can be merged without that.
pub(crate) fn look_for_saved(agents: &Entity<ProjectAgents>, cx: &mut App) {
    let work = UnfinishedWork::global(cx);
    let plans = agents.read(cx).plans().iter();
    let branches = plans.flat_map(|plan| plan.branches.iter().map(|branch| (plan.id, branch)));
    let places = branches.flat_map(|(plan, branch)| {
        let steps = branch.steps.iter().map(|step| Some(step.draft.id.clone()));
        let steps = [None].into_iter().chain(steps);
        steps.map(move |step| (plan, branch.id.clone(), step, branch.state.is_over()))
    });
    for (plan, branch, step, is_over) in places.collect::<Vec<_>>() {
        let step = step.as_ref();
        let known = work.read(cx).of_step(plan, &branch, step);
        // Nobody will send them any more once the branch is over.
        let is_left = is_over && known != Some(Unfinished::default());
        if known.is_some() && !is_left {
            continue;
        }
        let key = saved_as(plan, &branch, step);
        let mut comments = read(&key, cx).len();
        if comments > 0 && is_over {
            comments = 0;
            forget(key, cx);
        }
        let unfinished = Unfinished { comments, files: 0 };
        work.update(cx, |work, cx| work.set(plan, &branch, step, unfinished, cx));
    }
}

impl BranchComments {
    pub(super) fn changed(&mut self, cx: &mut Context<Self>) {
        cx.notify();
        self.save = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SAVE_DELAY).await;
            let save = this.update(cx, |this, cx| this.write_down(cx));
            if let Some(save) = save.log_err() {
                save.await.log_err();
            }
            this.update(cx, |this, _| this.save = None).log_err();
        }));
    }

    /// For when there is no time left to wait.
    pub(super) fn save_now(&mut self, cx: &App) -> Task<()> {
        // Written without a change, it could bring back what the branch has taken over.
        if self.save.take().is_none() {
            return Task::ready(());
        }
        let saved = self.write_down(cx);
        cx.background_spawn(async move {
            saved.await.log_err();
        })
    }

    pub(super) fn write_down(&self, cx: &App) -> Task<Result<()>> {
        let comments = self.comments.iter();
        let comments = comments.filter(|comment| !comment.text.trim().is_empty());
        let comments = comments.map(|comment| Drafted {
            about: comment.as_it_is_now(cx),
            surroundings: comment.surroundings_now(cx),
            ..comment.clone()
        });
        let comments = comments.collect::<Vec<_>>();
        let store = KeyValueStore::global(cx);
        let key = saved_as(self.plan, &self.branch, self.step.as_ref());
        cx.background_spawn(async move {
            match comments.is_empty() {
                true => store.delete_kvp(key).await,
                false => {
                    let comments = serde_json::to_string(&comments)?;
                    store.write_kvp(key, comments).await
                }
            }
        })
    }

    pub(super) fn read_saved(&mut self, cx: &mut Context<Self>) {
        let saved = read(&saved_as(self.plan, &self.branch, self.step.as_ref()), cx);
        self.add_saved(saved, cx);
        self.take_over_from_steps(cx);
    }

    fn add_saved(&mut self, saved: Vec<Drafted>, cx: &mut Context<Self>) {
        let mut files = HashSet::default();
        for mut comment in saved {
            comment.id = self.next_id();
            if let Subject::Lines { file, .. } = &comment.about {
                files.insert(file.clone());
            }
            self.comments.push(comment);
        }
        for file in files {
            self.find_again(file, cx);
        }
    }

    /// What the user wrote about the work of one step is about the branch once that work
    /// is in it. The folder it was written in is gone then.
    pub fn take_over_from_steps(&mut self, cx: &mut Context<Self>) {
        if self.step.is_some() {
            return;
        }
        let steps = self.branch(cx).map_or(&[][..], |branch| &branch.steps);
        let done = steps.iter().filter(|step| step.folder.is_none());
        let done = done.map(|step| step.draft.id.clone()).collect::<Vec<_>>();
        let work = UnfinishedWork::global(cx);
        let mut taken_over = Vec::new();
        for step in done {
            let known = work.read(cx).of_step(self.plan, &self.branch, Some(&step));
            if known == Some(Unfinished::default()) {
                continue;
            }
            let key = saved_as(self.plan, &self.branch, Some(&step));
            let saved = read(&key, cx);
            let nothing = Unfinished::default();
            work.update(cx, |work, cx| {
                work.set(self.plan, &self.branch, Some(&step), nothing, cx)
            });
            if !saved.is_empty() {
                self.add_saved(saved, cx);
                taken_over.push(key);
            }
        }
        if taken_over.is_empty() {
            return;
        }
        cx.notify();
        // Where they were is only forgotten once they are written down here.
        let written = self.write_down(cx);
        let store = KeyValueStore::global(cx);
        let moved = cx.background_spawn(async move {
            written.await?;
            for key in taken_over {
                store.delete_kvp(key).await?;
            }
            anyhow::Ok(())
        });
        moved.detach_and_log_err(cx);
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
                let mut unknown = Vec::new();
                for comment in &mut this.comments {
                    if matches!(&comment.about, Subject::Lines { file: its, .. } if *its == file) {
                        comment.find(buffer.as_ref(), cx);
                        // Intendo may have been closed before git had answered.
                        if comment.suggested.is_none()
                            && let Some(lines) = comment.lines(cx)
                        {
                            unknown.push((comment.id, lines));
                        }
                    }
                }
                for (id, lines) in unknown {
                    this.look_up(id, lines, cx);
                }
                cx.notify();
            })
            .log_err();
        })
        .detach();
    }
}
