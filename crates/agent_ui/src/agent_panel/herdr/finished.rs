//! The page of a branch on which nobody works any more: what came of it.

use std::path::PathBuf;

use agent_changes::{LinesChanged, changed_since};
use agent_hub_client::{Branch, BranchState};
use gpui::Task;
use ui::DiffStat;

use super::*;

/// Whether the page shows the result, as there is nobody at work to show and no
/// terminal of the user's.
pub(super) fn is_finished(branch: &Branch, has_tiles: bool) -> bool {
    let is_done_with = matches!(
        branch.state,
        BranchState::Ready { .. } | BranchState::Failed { .. }
    ) || branch.state.is_over();
    is_done_with && !has_tiles
}

/// The files that the branch changes. They stay when the branch is merged and its
/// folder is gone.
#[derive(Default)]
pub(super) struct ChangedFiles {
    screens: Option<gpui::AnyView>,
    /// The folder, the commit it started from and the state it was read in.
    read_for: Option<(PathBuf, String, BranchState)>,
    files: Vec<LinesChanged>,
    error: Option<SharedString>,
    _reading: Option<Task<()>>,
}

impl ChangedFiles {
    pub(super) fn new(screens: Option<gpui::AnyView>) -> Self {
        Self {
            screens,
            ..Self::default()
        }
    }

    pub(super) fn read(&mut self, branch: &Branch, cx: &mut Context<Self>) {
        let Some(place) = &branch.place else {
            return;
        };
        let wanted = (
            place.folder.clone(),
            place.started_from.clone(),
            branch.state.clone(),
        );
        if self.read_for.as_ref() == Some(&wanted) {
            return;
        }
        let read = cx.background_spawn(changed_since(wanted.0.clone(), wanted.1.clone()));
        self.read_for = Some(wanted);
        self._reading = Some(cx.spawn(async move |this, cx| {
            let read = read.await;
            this.update(cx, |this, cx| {
                match read {
                    Ok(files) => {
                        this.files = files;
                        this.error = None;
                    }
                    Err(error) => {
                        this.error = Some(format!("The changes can't be read: {error:#}").into());
                    }
                }
                cx.notify();
            })
            .log_err();
        }));
    }
}

impl Render for ChangedFiles {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let border = cx.theme().colors().border_variant;
        v_flex()
            .debug_selector(|| "changed-files".into())
            .children(self.screens.clone())
            .w_full()
            .children(
                self.error
                    .clone()
                    .map(|error| Label::new(error).size(LabelSize::Small).color(Color::Muted)),
            )
            .children(self.files.iter().enumerate().map(|(index, file)| {
                h_flex()
                    .w_full()
                    .py_1()
                    .gap_2()
                    .when(index > 0, |this| this.border_t_1().border_color(border))
                    .child(
                        div().flex_1().min_w_0().child(
                            Label::new(file.path.display().to_string())
                                .size(LabelSize::Small)
                                .truncate(),
                        ),
                    )
                    .child(match file.binary {
                        true => Label::new("Binary")
                            .size(LabelSize::Small)
                            .color(Color::Muted)
                            .into_any_element(),
                        false => DiffStat::new(
                            SharedString::from(format!("lines-{index}")),
                            file.added as usize,
                            file.removed as usize,
                        )
                        .into_any_element(),
                    })
            }))
    }
}
