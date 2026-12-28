//! The screens that came with the work of a branch. Nothing here runs the command.

mod frames;
mod marking;

use std::cell::Cell;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;

use agent_hub_client::{Branch, BranchId, BranchScreen, PlanId, StepKind};
use agent_hub_store::ProjectAgents;
use gpui::{
    AnyView, Bounds, Entity, FocusHandle, KeyDownEvent, ObjectFit, Subscription, WeakEntity,
    anchored, canvas, deferred, point,
};
use menu::{Cancel, Confirm};
use ui::{Tooltip, prelude::*};
use util::ResultExt as _;

use self::frames::Frames;
use self::marking::Marking;
use crate::comments::BranchComments;

pub(crate) fn view(
    agents: Entity<ProjectAgents>,
    plan: PlanId,
    branch: BranchId,
    window: &mut Window,
    cx: &mut App,
) -> AnyView {
    cx.new(|cx| {
        let observe = cx.observe_in(&agents, window, |this: &mut Screens, _, window, cx| {
            this.refresh(window, cx)
        });
        let mut theme = cx.theme().clone();
        let settings = cx.observe_global_in::<settings::SettingsStore>(
            window,
            move |this: &mut Screens, window, cx| {
                if !Arc::ptr_eq(&theme, cx.theme()) {
                    theme = cx.theme().clone();
                    this.redraw(window, cx);
                }
            },
        );
        cx.on_release(|this: &mut Screens, cx| this.frames.clear_picture(cx))
            .detach();
        cx.defer_in(window, Screens::refresh);
        Screens {
            agents,
            plan,
            branch,
            frames: Frames::default(),
            large: false,
            focus: cx.focus_handle().tab_stop(true).tab_index(0),
            bounds: Default::default(),
            painted: Default::default(),
            _subscriptions: [observe, settings],
            marking: None,
            comments: None,
            error: None,
            newest: None,
        }
    })
    .into()
}

pub struct Screens {
    agents: Entity<ProjectAgents>,
    plan: PlanId,
    branch: BranchId,
    frames: Frames,
    large: bool,
    focus: FocusHandle,
    bounds: Rc<Cell<Bounds<Pixels>>>,
    painted: Rc<Cell<Option<Paint>>>,
    _subscriptions: [Subscription; 2],
    marking: Option<Marking>,
    comments: Option<(WeakEntity<BranchComments>, Subscription)>,
    error: Option<SharedString>,
    newest: Option<PathBuf>,
}

#[derive(Clone, Copy)]
struct Paint {
    image: gpui::ImageId,
    #[cfg(feature = "test-support")]
    time: std::time::Instant,
}

fn by_time(branch: &Branch) -> Vec<&BranchScreen> {
    let mut screens = branch.screens.iter().collect::<Vec<_>>();
    screens.sort_by_key(|screen| screen.done_ms);
    screens
}

fn caption(branch: &Branch, saved: &BranchScreen) -> String {
    let step = branch.step(&saved.step);
    let name = saved
        .who
        .as_deref()
        .or_else(|| step.map(|step| step.draft.who.name()))
        .unwrap_or("the agent");
    if saved.changes.unknown {
        format!("How it looked before {name}'s last changes")
    } else if saved.commit.is_none()
        || branch.changed_since(saved)
            && branch.screens.iter().max_by_key(|it| it.done_ms) == Some(saved)
    {
        "How it looked before the last changes".into()
    } else if step.is_some_and(|step| matches!(step.draft.kind, StepKind::Test)) {
        format!("How it looked when {name} tried it")
    } else {
        format!("How it looked when {name} handed it in")
    }
}

impl Screens {
    #[cfg(feature = "test-support")]
    pub fn test_bounds(&self) -> Option<Bounds<Pixels>> {
        let frame = self.frames.shown.as_ref()?.as_ref().ok()?;
        let bounds = self.bounds.get();
        (self.painted.get()?.image == frame.image.id && bounds.size.width > px(0.))
            .then_some(bounds)
    }

    #[cfg(feature = "test-support")]
    pub fn test_painted(&self) -> Option<(gpui::ImageId, std::time::Instant)> {
        self.painted.get().map(|paint| (paint.image, paint.time))
    }

    #[cfg(feature = "test-support")]
    pub fn test_frame(&self, cx: &App) -> Option<(gpui::ImageId, String, SharedString, usize)> {
        let branch = self.branch(cx)?;
        let saved = self.shown(branch)?;
        let frame = self.frames.shown.as_ref()?.as_ref().ok()?;
        let index = by_time(branch)
            .iter()
            .position(|it| it.file == saved.file)?;
        Some((
            frame.image.id,
            caption(branch, saved),
            frame.command.clone(),
            index + 1,
        ))
    }

    #[cfg(feature = "test-support")]
    pub fn test_letter(&self, cx: &App) -> Option<String> {
        let comments = self.comments.as_ref()?.0.upgrade()?;
        let comments = comments.read(cx);
        Some(comments.by_agent(cx).first()?.letter(cx))
    }

    fn branch<'a>(&self, cx: &'a App) -> Option<&'a Branch> {
        self.agents.read(cx).plan(self.plan)?.branch(&self.branch)
    }

    fn shown<'a>(&self, branch: &'a Branch) -> Option<&'a BranchScreen> {
        let file = self.frames.shown_file()?;
        branch.screens.iter().find(|saved| saved.file == file)
    }

    fn expand(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.marking.is_some() {
            self.mark_all(window, cx);
            return;
        }
        self.large = true;
        window.focus(&self.focus, cx);
        cx.notify();
    }

    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.marking.is_some() {
            self.stop_marking(cx);
        } else {
            self.large = false;
        }
        window.focus(&self.focus, cx);
        cx.notify();
    }

    fn key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if !self.focus.is_focused(window) {
            return;
        }
        match event.keystroke.key.as_str() {
            "left" => self.move_by(-1, window, cx),
            "right" => self.move_by(1, window, cx),
            "c" if event.keystroke.modifiers == gpui::Modifiers::none() => self.choose(window, cx),
            "enter" => self.expand(window, cx),
            "escape" if self.large || self.marking.is_some() => self.close(window, cx),
            _ => return,
        }
        cx.stop_propagation();
    }

    fn header(
        &self,
        branch: &Branch,
        index: usize,
        saved: &BranchScreen,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let count = branch.screens.len();
        let choosing = self.marking.is_some();
        let command = self
            .frames
            .shown
            .as_ref()
            .and_then(|it| it.as_ref().ok())
            .map(|frame| frame.command.clone());
        let caption = SharedString::from(caption(branch, saved));
        let controls = h_flex()
            .gap_1()
            .flex_none()
            .when(count > 1 && !choosing, |this| {
                this.child(
                    IconButton::new("earlier", IconName::ChevronLeft)
                        .tab_index(0_isize)
                        .disabled(index == 0)
                        .aria_label("Earlier screen")
                        .tooltip(Tooltip::text("Earlier screen (←)"))
                        .on_click(cx.listener(|this, _, window, cx| this.move_by(-1, window, cx))),
                )
                .child(Label::new(format!("{} of {count}", index + 1)).size(LabelSize::Small))
                .child(
                    IconButton::new("later", IconName::ChevronRight)
                        .tab_index(0_isize)
                        .disabled(index + 1 == count)
                        .aria_label("Later screen")
                        .tooltip(Tooltip::text("Later screen (→)"))
                        .on_click(cx.listener(|this, _, window, cx| this.move_by(1, window, cx))),
                )
            })
            .when(!choosing && self.can_comment(cx), |this| {
                this.child(
                    Button::new("comment-on-saved-screen", "Comment on this")
                        .label_size(LabelSize::Small)
                        .tab_index(0_isize)
                        .tooltip(Tooltip::text("Mark something on this screen (C)"))
                        .on_click(cx.listener(|this, _, window, cx| this.choose(window, cx))),
                )
            })
            .when(choosing || self.large, |this| {
                let label = if choosing {
                    "Cancel selection"
                } else {
                    "Close screen"
                };
                this.child(
                    IconButton::new("close-screen", IconName::Close)
                        .tab_index(0_isize)
                        .aria_label(label)
                        .tooltip(Tooltip::text(format!("{label} (Esc)")))
                        .on_click(cx.listener(|this, _, window, cx| this.close(window, cx))),
                )
            })
            .when(!choosing && !self.large, |this| {
                this.child(
                    IconButton::new("expand-screen", IconName::Maximize)
                        .tab_index(0_isize)
                        .aria_label("Expand screen")
                        .tooltip(Tooltip::text("Expand screen (Enter)"))
                        .on_click(cx.listener(|this, _, window, cx| this.expand(window, cx))),
                )
            });
        v_flex()
            .w_full()
            .gap_0p5()
            .child(
                h_flex()
                    .w_full()
                    .min_h_7()
                    .gap_2()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .id("screen-caption")
                            .tooltip(Tooltip::text(caption.clone()))
                            .child(
                                Label::new(caption)
                                    .weight(gpui::FontWeight::SEMIBOLD)
                                    .truncate(),
                            ),
                    )
                    .child(controls),
            )
            .child(
                h_flex()
                    .min_h_7()
                    .gap_1p5()
                    .when(choosing, |this| this.child(self.prompt()))
                    .when_some(command.filter(|_| !choosing), |this, command| {
                        this.child(
                            Icon::new(IconName::Terminal)
                                .color(Color::Muted)
                                .size(IconSize::XSmall),
                        )
                        .child(
                            div()
                                .id("screen-command")
                                .flex_1()
                                .min_w_0()
                                .tooltip(Tooltip::text(command.clone()))
                                .child(
                                    Label::new(command)
                                        .buffer_font(cx)
                                        .size(LabelSize::Small)
                                        .color(Color::Muted)
                                        .truncate(),
                                ),
                        )
                    })
                    .children(self.comment_review(cx)),
            )
    }

    fn picture(&self, window: &Window, cx: &Context<Self>) -> impl IntoElement + use<> {
        let colors = cx.theme().colors();
        let border = if self.focus.is_focused(window) {
            colors.border_focused
        } else {
            colors.border_variant
        };
        let bounds = self.bounds.clone();
        let painted = self.painted.clone();
        let screens = cx.weak_entity();
        div()
            .id("recorded-screen")
            .debug_selector(|| "recorded-screen".into())
            .relative()
            .w_full()
            .when(self.large, |this| this.flex_1().min_h_0())
            .when(!self.large, |this| {
                let this = this
                    .flex_none()
                    .rounded_md()
                    .border_1()
                    .border_color(border);
                if let Some(Ok(frame)) = &self.frames.shown {
                    let size = frame.image.size(0);
                    let ratio = size.width.0 as f32 / size.height.0 as f32;
                    this.max_h(px(296.))
                        .child(div().w_full().aspect_ratio(ratio))
                } else {
                    this.h(px(296.))
                }
            })
            .overflow_hidden()
            .bg(colors.terminal_background)
            .when(!self.large && self.marking.is_none(), |this| {
                this.cursor_pointer()
                    .on_click(cx.listener(|this, _, window, cx| this.expand(window, cx)))
            })
            .map(|this| match &self.frames.shown {
                Some(Ok(frame)) => {
                    let image = frame.image.clone();
                    this.child(
                        canvas(
                            |_, _, _| {},
                            move |area, _, window, cx| {
                                let drawn = ObjectFit::Contain.get_bounds(area, image.size(0));
                                bounds.set(drawn);
                                let id = image.id;
                                window
                                    .paint_image(area, drawn, Default::default(), image, 0, false)
                                    .log_err();
                                if painted.get().is_none_or(|previous| previous.image != id) {
                                    painted.set(Some(Paint {
                                        image: id,
                                        #[cfg(feature = "test-support")]
                                        time: std::time::Instant::now(),
                                    }));
                                    // Starting the next drawing before this paint can hold it up for a whole screen.
                                    window.defer(cx, move |window, cx| {
                                        if let Some(view) = screens.upgrade() {
                                            view.update(cx, |this, cx| {
                                                this.prepare_neighbours(window, cx)
                                            });
                                        }
                                    });
                                }
                            },
                        )
                        .absolute()
                        .inset_0(),
                    )
                }
                Some(Err(_)) => this.child(
                    Label::new("The saved screen could not be read. Run the program to see it.")
                        .size(LabelSize::Small),
                ),
                None => this.child(Label::new("Loading screen…").size(LabelSize::Small)),
            })
            .children(self.overlay(cx))
    }
}

impl Render for Screens {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(branch) = self.branch(cx) else {
            return div();
        };
        let Some(saved) = self.shown(branch) else {
            return div();
        };
        let Some(index) = by_time(branch).iter().position(|it| it.file == saved.file) else {
            return div();
        };
        let show = v_flex()
            .id("saved-screens")
            .key_context("BranchComment")
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::key))
            .on_action(cx.listener(|this, _: &Confirm, window, cx| this.expand(window, cx)))
            .on_action(cx.listener(|this, _: &Cancel, window, cx| this.close(window, cx)))
            .w_full()
            .gap_1p5()
            .child(self.header(branch, index, saved, cx))
            .child(self.picture(window, cx))
            .when_some(saved.changes.names(), |show, names| {
                let note = format!("Changed after this: {names}");
                show.child(
                    div()
                        .id("changed-files")
                        .child(
                            Label::new(note.clone())
                                .size(LabelSize::Small)
                                .color(Color::Muted)
                                .truncate(),
                        )
                        .tooltip(Tooltip::text(note)),
                )
            })
            .when(saved.joined, |show| {
                show.child(
                    Label::new("Work from another step was merged in later.")
                        .size(LabelSize::Small)
                        .color(Color::Muted),
                )
            });
        let inline = v_flex().w_full().gap_1().flex_shrink_0();
        if self.large {
            let size = window.viewport_size();
            let overlay = show
                .occlude()
                .bg(cx.theme().colors().editor_background)
                .w(size.width)
                .h(size.height)
                .p_6();
            inline.h(px(324.)).child(
                deferred(anchored().position(point(px(0.), px(0.))).child(overlay))
                    .with_priority(2),
            )
        } else {
            inline.child(show.flex_none())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use agent_hub_client::{AgentChoice, Attempt};
    use plan_view::{Example, example_project};

    #[test]
    fn saved_screen_remembers_who_handed_it_in_after_a_handoff() {
        let mut state = example_project(Example::Ready);
        let branch = &mut state.plans[0].branches[0];
        let step = &mut branch.steps[0];
        step.draft.who = AgentChoice::saved("Theo");
        let mut record = serde_json::json!({
            "step": step.draft.id, "commit": "abc", "done_ms": 1,
            "file": "screen.json", "outdated": false,
        });
        let old = serde_json::from_value(record.clone()).unwrap();
        assert_eq!(
            caption(branch, &old),
            "How it looked when Theo handed it in"
        );
        record["who"] = "Mia".into();
        let handed_in = serde_json::from_value(record).unwrap();
        assert_eq!(
            caption(branch, &handed_in),
            "How it looked when Mia handed it in"
        );
    }

    #[test]
    fn the_caption_says_what_was_tried_and_what_has_changed_since() {
        let mut state = example_project(Example::Ready);
        let branch = &mut state.plans[0].branches[0];
        let step = &mut branch.steps[0];
        step.draft.who = AgentChoice::saved("Mia");
        let mut saved = BranchScreen {
            who: None,
            step: step.draft.id.clone(),
            commit: Some("abc".into()),
            done_ms: u64::MAX - 1,
            file: "screen.json".into(),
            changes: Default::default(),
            joined: false,
        };
        branch.screens.push(saved.clone());
        assert_eq!(
            caption(branch, &saved),
            "How it looked when Mia handed it in"
        );
        saved.changes.unknown = true;
        assert_eq!(
            caption(branch, &saved),
            "How it looked before Mia's last changes"
        );
        saved.changes.unknown = false;
        branch.steps[0].draft.kind = StepKind::Test;
        assert_eq!(caption(branch, &saved), "How it looked when Mia tried it");
        branch.steps[1].attempts.push(Attempt {
            commit: Some("def".into()),
            done_ms: u64::MAX,
            ..Attempt::default()
        });
        assert_eq!(
            caption(branch, &saved),
            "How it looked before the last changes"
        );
    }
}
