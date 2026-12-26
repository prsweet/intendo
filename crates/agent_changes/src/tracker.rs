//! Keeps the summaries of the folders on screen up to date.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use collections::HashMap;
use gpui::{AppContext as _, Context, Task};

use crate::{ChangeSummary, summarize};

pub(crate) const BASE_INTERVAL: Duration = Duration::from_secs(2);
const SLOW_REFRESH_THRESHOLD: Duration = Duration::from_millis(500);
const MAX_INTERVAL: Duration = Duration::from_secs(15);

pub(crate) fn next_interval(current: Duration, elapsed: Duration) -> Duration {
    if elapsed > SLOW_REFRESH_THRESHOLD {
        current.saturating_mul(2).min(MAX_INTERVAL)
    } else {
        BASE_INTERVAL
    }
}

struct TrackedFolder {
    ref_count: usize,
    // Guards against stale completions after an untrack + immediate re-track.
    generation: u64,
    summary: Option<ChangeSummary>,
    in_flight: bool,
    pending_refresh: bool,
    interval: Duration,
    error_logged: bool,
    _poll_task: Task<()>,
}

pub struct ChangeTracker {
    next_generation: u64,
    folders: HashMap<PathBuf, TrackedFolder>,
}

impl ChangeTracker {
    pub fn new(_cx: &mut Context<Self>) -> Self {
        Self {
            next_generation: 0,
            folders: HashMap::default(),
        }
    }

    pub fn track(&mut self, directory: PathBuf, cx: &mut Context<Self>) {
        if let Some(folder) = self.folders.get_mut(&directory) {
            folder.ref_count += 1;
            return;
        }

        let generation = self.next_generation;
        self.next_generation = self.next_generation.wrapping_add(1);

        let poll_directory = directory.clone();
        let poll_task = cx.spawn(async move |this, cx| {
            loop {
                let delay = this
                    .read_with(cx, |tracker, _| {
                        tracker
                            .folders
                            .get(&poll_directory)
                            .filter(|folder| folder.generation == generation)
                            .map(|folder| folder.interval)
                    })
                    .ok()
                    .flatten();
                let Some(delay) = delay else {
                    return;
                };
                cx.background_executor().timer(delay).await;
                let keep_going = this
                    .update(cx, |tracker, cx| {
                        let still_tracked = tracker
                            .folders
                            .get(&poll_directory)
                            .is_some_and(|folder| folder.generation == generation);
                        if !still_tracked {
                            return false;
                        }
                        tracker.start_refresh(&poll_directory, false, cx);
                        true
                    })
                    .unwrap_or(false);
                if !keep_going {
                    return;
                }
            }
        });

        self.folders.insert(
            directory.clone(),
            TrackedFolder {
                ref_count: 1,
                generation,
                summary: None,
                in_flight: false,
                pending_refresh: false,
                interval: BASE_INTERVAL,
                error_logged: false,
                _poll_task: poll_task,
            },
        );
        self.start_refresh(&directory, false, cx);
    }

    pub fn untrack(&mut self, directory: &Path, _cx: &mut Context<Self>) {
        let should_remove = match self.folders.get_mut(directory) {
            Some(folder) if folder.ref_count > 1 => {
                folder.ref_count -= 1;
                false
            }
            Some(_) => true,
            None => false,
        };
        if should_remove {
            self.folders.remove(directory);
        }
    }

    pub fn summary(&self, directory: &Path) -> Option<&ChangeSummary> {
        self.folders
            .get(directory)
            .and_then(|folder| folder.summary.as_ref())
    }

    pub fn refresh(&mut self, directory: &Path, cx: &mut Context<Self>) {
        self.start_refresh(directory, true, cx);
    }

    fn start_refresh(
        &mut self,
        directory: &Path,
        queue_if_in_flight: bool,
        cx: &mut Context<Self>,
    ) {
        let generation = match self.folders.get_mut(directory) {
            Some(folder) if folder.in_flight => {
                if queue_if_in_flight {
                    folder.pending_refresh = true;
                }
                return;
            }
            Some(folder) => {
                folder.in_flight = true;
                folder.pending_refresh = false;
                folder.generation
            }
            None => return,
        };

        let target = directory.to_path_buf();
        let target_for_work = target.clone();
        cx.spawn(async move |this, cx| {
            let started = Instant::now();
            let result = cx
                .background_spawn(async move { summarize(&target_for_work).await })
                .await;
            let elapsed = started.elapsed();

            let update_result = this.update(cx, |tracker, cx| {
                let Some(folder) = tracker.folders.get_mut(&target) else {
                    return;
                };
                if folder.generation != generation {
                    return;
                }
                folder.in_flight = false;
                folder.interval = next_interval(folder.interval, elapsed);

                match result {
                    Ok(new_summary) => {
                        folder.error_logged = false;
                        if folder.summary != new_summary {
                            folder.summary = new_summary;
                            cx.notify();
                        }
                    }
                    Err(error) => {
                        if !folder.error_logged {
                            folder.error_logged = true;
                            log::error!(
                                "agent_changes: failed to summarize {}: {error:#}",
                                target.display()
                            );
                        }
                    }
                }

                if folder.pending_refresh {
                    tracker.start_refresh(&target, false, cx);
                }
            });
            if update_result.is_err() {
                log::debug!("agent_changes: tracker dropped before refresh finished");
            }
        })
        .detach();
    }
}
