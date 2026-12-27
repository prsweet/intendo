//! Comments that nobody has yet are on disk, so that a closed window loses nothing.

use std::path::PathBuf;
use std::time::Duration;

use agent_hub_client::{Branch, BranchId, PlanId, StepId, Subject};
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

/// Finds out in which branches of a project the user has begun to comment before Intendo
/// was closed. Nobody has opened them since, and they can be merged without that.
pub(crate) fn look_for_saved(agents: &Entity<ProjectAgents>, cx: &mut App) {
    let work = UnfinishedWork::global(cx);
    let is_new = |(plan, branch): &(PlanId, Branch)| {
        let known = work.read(cx).of(*plan, &branch.id);
        // Nobody will send them any more.
        let is_left = branch.state.is_over() && known != Some(Unfinished::default());
        known.is_none() || is_left
    };
    let plans = agents.read(cx).plans().iter();
    let branches = plans.flat_map(|plan| {
        let branches = plan.branches.iter();
        branches.map(|branch| (plan.id, branch.clone()))
    });
    for (plan, branch) in branches.filter(is_new).collect::<Vec<_>>() {
        let key = saved_as(plan, &branch.id, None);
        let mut comments = read(&key, cx).len();
        if comments > 0 && branch.state.is_over() {
            comments = 0;
            let store = KeyValueStore::global(cx);
            let forgotten = cx.background_spawn(async move { store.delete_kvp(key).await });
            forgotten.detach_and_log_err(cx);
        }
        let unfinished = Unfinished { comments, files: 0 };
        work.update(cx, |work, cx| work.set(plan, &branch.id, unfinished, cx));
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
        }));
    }

    pub(super) fn write_down(&self, cx: &mut Context<Self>) -> Task<Result<()>> {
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
        self.comments = read(&saved_as(self.plan, &self.branch, self.step.as_ref()), cx);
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
