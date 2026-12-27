//! What the user has begun in the files of a branch and nobody has yet. A merge would leave
//! it behind, so it is said wherever a branch can be merged, and not only where it was begun.

use agent_hub_client::{BranchId, PlanId};
use collections::HashMap;
use gpui::{App, AppContext as _, Context, Entity, Global};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Unfinished {
    /// Comments that are not sent.
    pub comments: usize,
    /// Files that are not saved.
    pub files: usize,
}

impl Unfinished {
    pub fn is_nothing(self) -> bool {
        self == Self::default()
    }

    /// A sentence for each.
    pub fn in_words(self) -> Vec<String> {
        let comments = match self.comments {
            0 => None,
            1 => Some("1 comment is not sent yet.".to_owned()),
            count => Some(format!("{count} comments are not sent yet.")),
        };
        let files = match self.files {
            0 => None,
            1 => Some("1 file is not saved yet.".to_owned()),
            count => Some(format!("{count} files are not saved yet.")),
        };
        comments.into_iter().chain(files).collect()
    }
}

/// For all windows, as a branch may be merged in another one.
#[derive(Default)]
pub struct UnfinishedWork(HashMap<(PlanId, BranchId), Unfinished>);

struct GlobalUnfinishedWork(Entity<UnfinishedWork>);
impl Global for GlobalUnfinishedWork {}

impl UnfinishedWork {
    pub fn global(cx: &mut App) -> Entity<Self> {
        if let Some(global) = cx.try_global::<GlobalUnfinishedWork>() {
            return global.0.clone();
        }
        let this = cx.new(|_| Self::default());
        cx.set_global(GlobalUnfinishedWork(this.clone()));
        this
    }

    /// `None` if nobody has looked yet.
    pub fn of(&self, plan: PlanId, branch: &BranchId) -> Option<Unfinished> {
        self.0.get(&(plan, branch.clone())).copied()
    }

    pub fn set(
        &mut self,
        plan: PlanId,
        branch: &BranchId,
        unfinished: Unfinished,
        cx: &mut Context<Self>,
    ) {
        let before = self.0.insert((plan, branch.clone()), unfinished);
        if before != Some(unfinished) {
            cx.notify();
        }
    }
}
