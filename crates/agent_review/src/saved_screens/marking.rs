use agent_ui::OpenBranchFiles;
use gpui::{
    Anchor, CursorStyle, Entity, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Point,
    Task, anchored, deferred, point,
};
use plan_view::primary_button;
use terminal::TerminalBounds;
use ui::prelude::*;
use util::ResultExt as _;

use super::Screens;
use crate::comment_box::CommentBox;
use crate::comments::{CommentId, Seen};
use crate::open_branch::comments_for;
use crate::screen::{Marked, font, frame};

pub(super) enum Marking {
    Choosing(Option<(Point<Pixels>, Point<Pixels>)>),
    Opening {
        _task: Task<()>,
    },
    Writing {
        id: CommentId,
        marked: Marked,
        input: Entity<CommentBox>,
    },
}

impl Screens {
    pub(super) fn can_comment(&self, cx: &App) -> bool {
        self.frames.shown.as_ref().is_some_and(Result::is_ok)
            && self.branch(cx).is_some_and(|branch| {
                branch.place.is_some()
                    && !branch.state.is_over()
                    && !branch.is_merging()
                    && branch.steps.iter().any(|step| step.can_be_corrected())
            })
    }

    pub(super) fn choose(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.marking.is_none() && self.can_comment(cx) {
            self.frames.stay_here();
            self.error = None;
            self.marking = Some(Marking::Choosing(None));
            window.focus(&self.focus, cx);
            cx.notify();
        }
    }

    pub(super) fn stop_marking(&mut self, cx: &mut Context<Self>) {
        if let Some(Marking::Writing { id, .. }) = self.marking.take()
            && let Some(comments) = self
                .comments
                .as_ref()
                .and_then(|(comments, _)| comments.upgrade())
            && comments.read(cx).written_in(cx.entity_id()) == Some(id)
        {
            comments.update(cx, |comments, cx| comments.finish(cx));
        }
    }

    fn terminal_bounds(&self) -> Option<TerminalBounds> {
        let frame = self.frames.shown.as_ref()?.as_ref().ok()?;
        let area = self.bounds.get();
        Some(TerminalBounds::new(
            area.size.height / frame.rows as f32,
            area.size.width / frame.columns as f32,
            area,
        ))
    }

    fn press(&mut self, event: &MouseDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        if self.bounds.get().contains(&event.position) {
            self.marking = Some(Marking::Choosing(Some((event.position, event.position))));
            cx.notify();
        }
    }

    fn drag(&mut self, event: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(Marking::Choosing(Some((_, to)))) = &mut self.marking {
            *to = event.position;
            cx.notify();
        }
    }

    fn release(&mut self, event: &MouseUpEvent, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(Marking::Choosing(Some((from, _)))) = self.marking
            && let Some(screen) = self.terminal_bounds()
        {
            self.write_about(Marked::between(from, event.position, &screen), window, cx);
        }
    }

    pub(super) fn mark_all(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if matches!(self.marking, Some(Marking::Choosing(_)))
            && let Some(screen) = self.terminal_bounds()
        {
            self.write_about(Marked::all(&screen), window, cx);
        }
    }

    fn write_about(&mut self, marked: Marked, window: &mut Window, cx: &mut Context<Self>) {
        let Some(branch) = self.branch(cx) else {
            return;
        };
        let Some(place) = &branch.place else { return };
        let Some(Ok(frame)) = &self.frames.shown else {
            return;
        };
        let text = frame.screen.text(&marked);
        let font = font(cx);
        let mark = cx.theme().colors().text_accent.into();
        let renderer = cx.svg_renderer();
        let screen = frame.screen.clone();
        let selection = marked.clone();
        let picture =
            cx.background_spawn(async move { screen.picture(&selection, &font, mark, &renderer) });
        let seen = Seen {
            saved: Some(frame.saved.clone()),
            command: frame.command.to_string(),
            text,
            picture,
        };
        let opened = comments_for(self.agents.clone(), place.folder.clone(), window, cx);
        let task = cx.spawn_in(window, async move |this, cx| {
            let opened = opened.await;
            this.update_in(cx, |this, window, cx| {
                this.marking = None;
                cx.notify();
                let Some(comments) = opened.log_err().filter(|comments| {
                    let comments = comments.read(cx);
                    comments.plan == this.plan
                        && comments.branch == this.branch
                        && this.can_comment(cx)
                }) else {
                    this.error = Some(
                        "Could not open the comments. Open the branch in the editor and try again."
                            .into(),
                    );
                    return;
                };
                let owner = cx.entity_id();
                let id =
                    comments.update(cx, |comments, cx| comments.begin_on_screen(seen, owner, cx));
                let input = cx.new(|cx| CommentBox::new(comments.clone(), id, window, cx));
                let observe = cx.observe_in(&comments, window, |this, comments, window, cx| {
                    if let Some(Marking::Writing { id, .. }) = this.marking
                        && comments.read(cx).written_in(cx.entity_id()) != Some(id)
                    {
                        this.marking = None;
                        window.focus(&this.focus, cx);
                    }
                    cx.notify();
                });
                this.comments = Some((comments.downgrade(), observe));
                this.marking = Some(Marking::Writing { id, marked, input });
            })
            .log_err();
        });
        self.marking = Some(Marking::Opening { _task: task });
        cx.notify();
    }

    pub(super) fn prompt(&self) -> impl IntoElement + use<> {
        let text = match self.marking {
            Some(Marking::Choosing(_)) => "Drag or click a line. Enter takes it all.",
            Some(Marking::Opening { .. }) => "Opening comments…",
            Some(Marking::Writing { .. }) => "Enter saves the comment. Esc cancels.",
            None => "",
        };
        Label::new(text)
            .size(LabelSize::Small)
            .color(Color::Muted)
            .truncate()
    }

    pub(super) fn overlay(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let screen = self.terminal_bounds()?;
        let overlay = div().absolute().inset_0().occlude();
        Some(match self.marking.as_ref()? {
            Marking::Opening { .. } => return None,
            Marking::Choosing(drag) => {
                let area =
                    drag.map(|(from, to)| Marked::between(from, to, &screen).bounds(&screen));
                overlay
                    .id("choose-saved-screen")
                    .cursor(CursorStyle::Crosshair)
                    .on_mouse_down(MouseButton::Left, cx.listener(Self::press))
                    .on_mouse_move(cx.listener(Self::drag))
                    .on_mouse_up(MouseButton::Left, cx.listener(Self::release))
                    .on_mouse_up_out(MouseButton::Left, cx.listener(Self::release))
                    .children(area.map(|area| frame(area, cx)))
                    .into_any_element()
            }
            Marking::Writing { marked, input, .. } => {
                let area = marked.bounds(&screen);
                let width = px(510.).min(screen.bounds.size.width);
                let mut beside = area;
                beside.origin.x = beside.left().min(screen.bounds.right() - width);
                let input = anchored()
                    .attach(beside, Anchor::BottomLeft)
                    .anchor(Anchor::TopLeft)
                    .offset(point(px(0.), px(6.)))
                    .child(div().occlude().w(width).child(input.clone()));
                overlay
                    .child(frame(area, cx))
                    .child(deferred(input).with_priority(3))
                    .into_any_element()
            }
        })
    }

    pub(super) fn comment_review(&self, cx: &Context<Self>) -> Option<AnyElement> {
        if let Some(error) = &self.error {
            return Some(
                Label::new(error.clone())
                    .color(Color::Error)
                    .size(LabelSize::Small)
                    .into_any_element(),
            );
        }
        if self.marking.is_some() {
            return None;
        }
        let count = self.comments.as_ref()?.0.upgrade()?.read(cx).added();
        if count == 0 {
            return None;
        }
        let place = self.branch(cx)?.place.as_ref()?;
        let action = OpenBranchFiles {
            root: place.folder.clone(),
            since: place.started_from.clone(),
        };
        let label = if count == 1 {
            "Review and send 1 comment".to_owned()
        } else {
            format!("Review and send {count} comments")
        };
        let this = cx.weak_entity();
        let review = primary_button(
            "review-screen-comments",
            label,
            false,
            false,
            move |window, cx| {
                this.update(cx, |this, cx| {
                    this.large = false;
                    window.dispatch_action(Box::new(action.clone()), cx);
                    cx.notify();
                })
                .log_err();
            },
            cx,
        );
        Some(h_flex().justify_end().child(review).into_any_element())
    }
}
