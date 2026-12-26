//! Who waits for whom. Git can do several things at once in one repository, as long as
//! each has folders and git branches of its own. It can even add several worktrees. What
//! they share are its settings, the names, and the project's own folder, and where git
//! finds something locked it fails instead of waiting.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use smol::lock::{Mutex, MutexGuard, MutexGuardArc, RwLock, RwLockReadGuard, RwLockWriteGuard};

#[derive(Debug, Default)]
pub struct Turns {
    everybody: RwLock<()>,
    /// By the folder around those of a branch and its steps.
    branches: Mutex<HashMap<PathBuf, Arc<Mutex<()>>>>,
    settings: Mutex<()>,
}

/// As long as somebody has it, nothing else is done in this branch.
pub struct BranchTurn<'a> {
    _in_branch: MutexGuardArc<()>,
    _among_others: RwLockReadGuard<'a, ()>,
}

impl Turns {
    /// For whatever changes the project itself, or takes something away.
    pub async fn alone(&self) -> RwLockWriteGuard<'_, ()> {
        let turn = self.everybody.write().await;
        // Nobody can be waiting for one of these now.
        self.branches.lock().await.clear();
        turn
    }

    /// For what stays within one branch. `folder`: that of the branch or of a step.
    pub async fn in_branch(&self, folder: &Path) -> BranchTurn<'_> {
        let among_others = self.everybody.read().await;
        let around = folder.parent().unwrap_or(folder).to_owned();
        let branch = self
            .branches
            .lock()
            .await
            .entry(around)
            .or_default()
            .clone();
        BranchTurn {
            _in_branch: branch.lock_arc().await,
            _among_others: among_others,
        }
    }

    /// For what concerns no branch that others know: a new one, or commits, which never
    /// change.
    pub async fn among_others(&self) -> RwLockReadGuard<'_, ()> {
        self.everybody.read().await
    }

    /// For changing git's settings or finding a name that is free, within one of the other
    /// turns. Whoever is alone does not need it.
    pub async fn with_settings(&self) -> MutexGuard<'_, ()> {
        self.settings.lock().await
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use smol::future::{block_on, or};

    use super::*;

    // There is no GPUI here that could have a clock of its own.
    #[allow(clippy::disallowed_methods)]
    async fn waits<T>(turn: impl Future<Output = T>) -> bool {
        let gets_it = async {
            turn.await;
            false
        };
        let gives_up = async {
            smol::Timer::after(Duration::from_millis(20)).await;
            true
        };
        or(gets_it, gives_up).await
    }

    #[test]
    fn branches_only_wait_for_themselves_and_for_whoever_is_alone() {
        block_on(async {
            let turns = Turns::default();
            let one = Path::new("/worktrees/one/branch");
            let in_one = turns.in_branch(one).await;
            assert!(waits(turns.in_branch(Path::new("/worktrees/one/step"))).await);
            assert!(!waits(turns.in_branch(Path::new("/worktrees/two/branch"))).await);
            assert!(!waits(turns.among_others()).await);
            assert!(waits(turns.alone()).await);
            drop(in_one);

            let alone = turns.alone().await;
            assert!(waits(turns.in_branch(one)).await);
            assert!(waits(turns.among_others()).await);
            drop(alone);
            assert!(!waits(turns.in_branch(one)).await);
        });
    }
}
