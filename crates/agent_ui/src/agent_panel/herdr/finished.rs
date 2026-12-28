//! The page of a branch on which nobody works any more: what came of it.

use std::path::PathBuf;

use agent_changes::{LinesChanged, changed_since};
use agent_hub_client::{Branch, BranchState};
use gpui::Task;
use ui::{CopyButton, DiffStat};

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
    reading: Option<Task<()>>,
    show_all: bool,
}

impl ChangedFiles {
    pub(super) fn new(screens: Option<gpui::AnyView>) -> Self {
        Self {
            screens,
            ..Self::default()
        }
    }

    pub(super) fn read(&mut self, branch: &Branch, cx: &mut Context<Self>) {
        let Some(place) = branch
            .place
            .as_ref()
            .filter(|_| !branch.state.is_over() && !branch.only_looks())
        else {
            self.read_for = None;
            self.reading = None;
            self.error = None;
            if !matches!(branch.state, BranchState::Merged { .. }) {
                self.files.clear();
            }
            cx.notify();
            return;
        };
        let wanted = (
            place.folder.clone(),
            place.started_from.clone(),
            branch.state.clone(),
        );
        if self.read_for.as_ref() != Some(&wanted) {
            self.read_for = Some(wanted);
            self.refresh(cx);
        }
    }

    pub(super) fn invalidate(&mut self) {
        self.read_for = None;
        self.reading = None;
        self.files.clear();
        self.show_all = false;
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        let Some((folder, since, _)) = &self.read_for else {
            return;
        };
        let read = cx.background_spawn(changed_since(folder.clone(), since.clone()));
        self.error = None;
        self.reading = Some(cx.spawn(async move |this, cx| {
            let read = read.await;
            this.update(cx, |this, cx| {
                this.reading = None;
                match read {
                    Ok(files) => this.files = files,
                    Err(error) => {
                        this.files.clear();
                        this.error = Some(format!("{error:#}").into());
                    }
                }
                cx.notify();
            })
            .log_err();
        }));
        cx.notify();
    }

    fn render_files(&self, cx: &Context<Self>) -> Option<Div> {
        const PREVIEW: usize = 5;
        let muted = |text| Label::new(text).size(LabelSize::Small).color(Color::Muted);
        if let Some(error) = &self.error {
            return Some(
                h_flex()
                    .gap_2()
                    .flex_wrap()
                    .child(
                        Icon::new(IconName::Warning)
                            .size(IconSize::Small)
                            .color(Color::Warning),
                    )
                    .child(muted("Couldn’t load file changes"))
                    .child(
                        Button::new("retry-changes", "Retry")
                            .tab_index(0_isize)
                            .tooltip(Tooltip::text(error.clone()))
                            .on_click(cx.listener(|this, _, _, cx| this.refresh(cx))),
                    ),
            );
        }
        let refresh = self.read_for.as_ref().map(|_| {
            IconButton::new("refresh-changes", IconName::RotateCw)
                .icon_size(IconSize::XSmall)
                .tab_index(0_isize)
                .aria_label("Refresh file changes")
                .tooltip(Tooltip::text("Refresh file changes"))
                .disabled(self.reading.is_some())
                .on_click(cx.listener(|this, _, _, cx| this.refresh(cx)))
        });
        if self.files.is_empty() {
            return refresh.map(|refresh| {
                h_flex()
                    .gap_2()
                    .child(muted(if self.reading.is_some() {
                        "Loading file changes…"
                    } else {
                        "No tracked files changed"
                    }))
                    .child(refresh)
            });
        }
        let count = self.files.len();
        let visible = if self.show_all { count } else { PREVIEW };
        let border = cx.theme().colors().border_variant;
        let added = self.files.iter().map(|file| file.added as usize).sum();
        let removed = self.files.iter().map(|file| file.removed as usize).sum();
        Some(
            v_flex()
                .w_full()
                .child(
                    h_flex()
                        .gap_2()
                        .pb_1p5()
                        .child(
                            Label::new(if count == 1 {
                                "1 file changed".to_owned()
                            } else {
                                format!("{count} files changed")
                            })
                            .weight(gpui::FontWeight::SEMIBOLD),
                        )
                        .child(DiffStat::new("total-changes", added, removed))
                        .child(div().flex_1())
                        .children(refresh),
                )
                .children(
                    self.files
                        .iter()
                        .take(visible)
                        .enumerate()
                        .map(|(index, file)| {
                            let path = SharedString::from(file.path.display().to_string());
                            h_flex()
                                .id(("result-file", index))
                                .group("result-file")
                                .w_full()
                                .min_h_7()
                                .gap_2()
                                .border_t_1()
                                .border_color(border)
                                .child(
                                    Icon::new(IconName::File)
                                        .size(IconSize::Small)
                                        .color(Color::Muted),
                                )
                                .child(
                                    div()
                                        .id("path")
                                        .flex_1()
                                        .min_w_0()
                                        .tooltip(Tooltip::text(path.clone()))
                                        .child(
                                            Label::new(path.clone())
                                                .size(LabelSize::Small)
                                                .buffer_font(cx)
                                                .truncate(),
                                        ),
                                )
                                .child(
                                    CopyButton::new("copy-path", path)
                                        .icon_size(IconSize::XSmall)
                                        .visible_on_hover("result-file")
                                        .tooltip_label("Copy relative path"),
                                )
                                .child(match file.binary {
                                    true => muted("Binary").into_any_element(),
                                    false => DiffStat::new(
                                        SharedString::from(format!("lines-{index}")),
                                        file.added as usize,
                                        file.removed as usize,
                                    )
                                    .into_any_element(),
                                })
                        }),
                )
                .when(count > PREVIEW, |this| {
                    let label = if self.show_all {
                        "Show fewer files".to_owned()
                    } else {
                        format!("Show all {count} files")
                    };
                    this.child(
                        h_flex().pt_1().child(
                            Button::new("toggle-files", label)
                                .tab_index(0_isize)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.show_all = !this.show_all;
                                    cx.notify();
                                })),
                        ),
                    )
                }),
        )
    }
}

impl Render for ChangedFiles {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        v_flex()
            .debug_selector(|| "changed-files".into())
            .w_full()
            .gap_2()
            .children(self.screens.clone())
            .children(self.render_files(cx))
    }
}
