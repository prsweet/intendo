//! The program that runs in the folder of a branch, below its files. The user marks what
//! they mean on its screen, and says what should be different.

use agent_hub_client::now_ms;
use agent_hub_store::branch_terminals;
use agent_ui::run_in_branch;
use anyhow::Result;
use gpui::{
    Action, Anchor, Bounds, CursorStyle, Entity, EventEmitter, FocusHandle, Focusable, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, Point, Subscription, Task, WeakEntity, actions,
    anchored, canvas, deferred, outline,
};
use hc_terminal::HcTerminals;
use menu::{Cancel, Confirm};
use settings::{IntoGpui as _, Settings as _};
use terminal::{TerminalBounds, terminal_settings::TerminalSettings};
use terminal_view::TerminalView;
use theme_settings::ThemeSettings;
use ui::{Tooltip, prelude::*};
use util::ResultExt as _;
use workspace::{
    Workspace,
    dock::{DockPosition, Panel, PanelEvent},
};

use crate::comment_box::CommentBox;
use crate::comments::{BranchComments, CommentId, Seen};
use crate::screen::{Marked, Screen};

actions!(
    branch,
    [
        /// Shows or hides the program that runs in this branch.
        ToggleProgram,
        /// Comments on what the program that runs in this branch shows.
        CommentOnProgram,
    ]
);

const WRITING_WIDTH: Pixels = px(540.);

pub(crate) struct ProgramPanel {
    comments: Entity<BranchComments>,
    workspace: WeakEntity<Workspace>,
    focus_handle: FocusHandle,
    program: Option<Program>,
    marking: Option<Marking>,
    _subscriptions: Vec<Subscription>,
}

struct Program {
    /// What Herdr knows it by.
    key: String,
    command: SharedString,
    started_ms: u64,
    /// `None` until it is there, or if it can't be shown.
    view: Option<Entity<TerminalView>>,
    _open: Task<()>,
}

enum Marking {
    Choosing {
        focus: FocusHandle,
        /// Where the mouse was pressed, and where it is.
        drag: Option<(Point<Pixels>, Point<Pixels>)>,
    },
    Writing {
        comment: CommentId,
        area: Bounds<Pixels>,
        comment_box: Entity<CommentBox>,
    },
}

impl ProgramPanel {
    pub fn new(
        comments: Entity<BranchComments>,
        workspace: WeakEntity<Workspace>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut subscriptions = vec![cx.observe(&comments, Self::comments_changed)];
        if let Some(terminals) = HcTerminals::try_global(cx) {
            subscriptions.push(cx.observe_in(&terminals, window, |this, _, window, cx| {
                this.find_program(window, cx)
            }));
        }
        // It may have been started before Intendo was opened.
        cx.defer_in(window, Self::find_program);
        Self {
            comments,
            workspace,
            focus_handle: cx.focus_handle(),
            program: None,
            marking: None,
            _subscriptions: subscriptions,
        }
    }

    /// Starts the command in the folder of the branch, in place of what runs there.
    pub fn run(&self, command: Option<String>, cx: &mut Context<Self>) -> Task<Result<()>> {
        let comments = self.comments.read(cx);
        let (plan, branch) = (comments.plan, comments.branch.clone());
        let folder = comments.folder().to_path_buf();
        let project = comments.project().clone();
        run_in_branch(&project, (plan, &branch), folder, command, cx)
    }

    fn find_program(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let comments = self.comments.read(cx);
        let found = branch_terminals(comments.plan, &comments.branch, cx);
        let found = found.into_iter().rev();
        let mut found = found.filter_map(|it| Some((it.key, it.runs?, it.started_ms)));
        let Some((key, command, started_ms)) = found.next() else {
            if self.program.take().is_some() {
                self.marking = None;
                cx.notify();
            }
            return;
        };
        if self.program.as_ref().is_some_and(|it| it.key == key) {
            return;
        }
        let project = comments.project().clone();
        let terminal = project.update(cx, |project, cx| {
            project.show_persistent_program(key.clone(), cx)
        });
        let open = cx.spawn_in(window, async move |this, cx| {
            let Some(terminal) = terminal.await.log_err() else {
                return;
            };
            this.update_in(cx, |this, window, cx| this.show(terminal, window, cx))
                .log_err();
        });
        self.marking = None;
        self.program = Some(Program {
            key,
            command: command.into(),
            started_ms,
            view: None,
            _open: open,
        });
        cx.notify();
    }

    fn show(
        &mut self,
        terminal: Entity<terminal::Terminal>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let project = self.comments.read(cx).project().downgrade();
        let workspace = self.workspace.clone();
        let view = cx.new(|cx| TerminalView::new(terminal, workspace, None, project, window, cx));
        if let Some(program) = &mut self.program {
            program.view = Some(view);
        }
        cx.notify();
    }

    fn view(&self) -> Option<&Entity<TerminalView>> {
        self.program.as_ref()?.view.as_ref()
    }

    /// The user is to mark what they mean.
    pub fn choose(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.view().is_none() {
            return;
        }
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        self.marking = Some(Marking::Choosing { focus, drag: None });
        cx.notify();
    }

    fn stop_choosing(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.marking = None;
        if let Some(view) = self.view() {
            window.focus(&view.focus_handle(cx), cx);
        }
        cx.notify();
    }

    fn comments_changed(&mut self, _: Entity<BranchComments>, cx: &mut Context<Self>) {
        let written = self.comments.read(cx).written_in(cx.entity_id());
        if let Some(Marking::Writing { comment, .. }) = &self.marking
            && written != Some(*comment)
        {
            self.marking = None;
        }
        // The code may have changed.
        cx.notify();
    }

    pub(crate) fn screen(&self, cx: &App) -> Option<TerminalBounds> {
        let terminal = self.view()?.read(cx).terminal().read(cx);
        Some(terminal.last_content().terminal_bounds)
    }

    fn press(&mut self, event: &MouseDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(Marking::Choosing { drag, .. }) = &mut self.marking {
            *drag = Some((event.position, event.position));
            cx.notify();
        }
    }

    fn drag(&mut self, event: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(Marking::Choosing {
            drag: Some((_, to)),
            ..
        }) = &mut self.marking
        {
            *to = event.position;
            cx.notify();
        }
    }

    fn release(&mut self, _: &MouseUpEvent, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(Marking::Choosing {
            drag: Some((from, to)),
            ..
        }) = &self.marking
            && let Some(screen) = self.screen(cx)
        {
            self.write_about(Marked::between(*from, *to, &screen), window, cx);
        }
    }

    fn mark_all(&mut self, _: &Confirm, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(screen) = self.screen(cx) {
            self.write_about(Marked::all(&screen), window, cx);
        }
    }

    fn write_about(&mut self, marked: Marked, window: &mut Window, cx: &mut Context<Self>) {
        let Some(program) = &self.program else {
            return;
        };
        let Some(view) = &program.view else {
            return;
        };
        let command = program.command.to_string();
        let content = view.read(cx).terminal().read(cx).last_content();
        let area = marked.bounds(&content.terminal_bounds);
        let screen = Screen::of(content, cx.theme());
        let text = screen.text(&marked);
        let font = font(cx);
        let mark = cx.theme().colors().text_accent.into();
        let renderer = cx.svg_renderer();
        let picture =
            cx.background_spawn(async move { screen.picture(&marked, &font, mark, &renderer) });
        let seen = Seen {
            command,
            text,
            picture,
        };
        let this = cx.entity_id();
        let comments = self.comments.clone();
        let comment = comments.update(cx, |comments, cx| comments.begin_on_screen(seen, this, cx));
        let comment_box = cx.new(|cx| CommentBox::new(comments, comment, window, cx));
        self.marking = Some(Marking::Writing {
            comment,
            area,
            comment_box,
        });
        cx.notify();
    }

    fn render_header(&self, program: &Program, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let is_choosing = matches!(self.marking, Some(Marking::Choosing { .. }));
        let command = Label::new(program.command.clone());
        let command = command.size(LabelSize::Small).buffer_font(cx).truncate();
        let is_old = program.started_ms < self.comments.read(cx).changed_ms(cx);
        let is_old = is_old.then(|| {
            Label::new("Started before the last change")
                .size(LabelSize::Small)
                .color(Color::Warning)
        });
        h_flex()
            .w_full()
            .h_8()
            .px_2()
            .gap_2()
            .justify_between()
            .border_b_1()
            .border_color(cx.theme().colors().border_variant)
            .child(
                h_flex()
                    .min_w_0()
                    .gap_3()
                    .child(div().min_w_0().child(command))
                    .children(is_old.map(|is_old| {
                        div()
                            .flex_shrink_0()
                            .debug_selector(|| "old-program".into())
                            .child(is_old)
                    })),
            )
            .map(|this| match is_choosing {
                true => {
                    let text = "Drag over what you mean, or click a line. Enter takes all of it.";
                    let text = Label::new(text).size(LabelSize::Small).color(Color::Muted);
                    this.child(text.truncate())
                }
                false => this.child(
                    div().debug_selector(|| "comment-on-program".into()).child(
                        Button::new("comment-on-program", "Comment on this")
                            .label_size(LabelSize::Small)
                            .tab_index(0_isize)
                            .disabled(program.view.is_none())
                            .tooltip(Tooltip::text("Mark something on this screen"))
                            .on_click(cx.listener(|this, _, window, cx| this.choose(window, cx))),
                    ),
                ),
            })
    }

    fn render_choosing(
        &self,
        focus: &FocusHandle,
        drag: Option<(Point<Pixels>, Point<Pixels>)>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let area = drag.zip(self.screen(cx));
        let area =
            area.map(|((from, to), screen)| Marked::between(from, to, &screen).bounds(&screen));
        div()
            .id("choose-on-screen")
            .debug_selector(|| "choose-on-screen".into())
            .key_context("BranchComment")
            .track_focus(focus)
            .on_action(cx.listener(Self::mark_all))
            .on_action(cx.listener(|this, _: &Cancel, window, cx| this.stop_choosing(window, cx)))
            .absolute()
            .inset_0()
            .occlude()
            .cursor(CursorStyle::Crosshair)
            .on_mouse_down(MouseButton::Left, cx.listener(Self::press))
            .on_mouse_move(cx.listener(Self::drag))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::release))
            .children(area.map(|area| frame(area, cx)))
    }

    fn render_marking(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        Some(match self.marking.as_ref()? {
            Marking::Choosing { focus, drag } => {
                self.render_choosing(focus, *drag, cx).into_any_element()
            }
            Marking::Writing {
                area, comment_box, ..
            } => {
                let screen = self.screen(cx)?.bounds;
                let width = WRITING_WIDTH.min(screen.size.width);
                let mut beside = *area;
                beside.origin.x = beside.left().min(screen.right() - width);
                let comment_box = div().occlude().w(width).child(comment_box.clone());
                let comment_box = anchored()
                    .attach(beside, Anchor::BottomLeft)
                    .anchor(Anchor::TopLeft)
                    .offset(gpui::point(px(0.), px(6.)))
                    .child(comment_box);
                div()
                    .absolute()
                    .inset_0()
                    .child(frame(*area, cx))
                    .child(deferred(comment_box))
                    .into_any_element()
            }
        })
    }
}

/// Around what is marked.
fn frame(area: Bounds<Pixels>, cx: &App) -> impl IntoElement + use<> {
    let color = cx.theme().colors().text_accent;
    canvas(
        |_, _, _| {},
        move |_, _, window, _| {
            let around = area.dilate(px(3.));
            window.paint_quad(outline(around, color, gpui::BorderStyle::Solid));
        },
    )
    .absolute()
    .size_full()
}

/// The one that the user reads terminals in.
fn font(cx: &App) -> String {
    let its_own = TerminalSettings::get_global(cx).font_family.clone();
    match its_own {
        Some(family) => family.into_gpui().to_string(),
        None => ThemeSettings::get_global(cx).buffer_font.family.to_string(),
    }
}

impl Focusable for ProgramPanel {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        match self.view() {
            Some(view) => view.focus_handle(cx),
            None => self.focus_handle.clone(),
        }
    }
}

impl EventEmitter<PanelEvent> for ProgramPanel {}

impl Panel for ProgramPanel {
    fn persistent_name() -> &'static str {
        "BranchProgram"
    }

    fn panel_key() -> &'static str {
        "BranchProgram"
    }

    fn position(&self, _: &Window, _: &App) -> DockPosition {
        DockPosition::Bottom
    }

    fn position_is_valid(&self, position: DockPosition) -> bool {
        position == DockPosition::Bottom
    }

    fn set_position(&mut self, _: DockPosition, _: &mut Window, _: &mut Context<Self>) {}

    fn default_size(&self, _: &Window, _: &App) -> Pixels {
        px(280.)
    }

    fn icon(&self, _: &Window, _: &App) -> Option<IconName> {
        self.program.as_ref().map(|_| IconName::PlayOutlined)
    }

    fn icon_tooltip(&self, _: &Window, _: &App) -> Option<&'static str> {
        Some("What runs in this branch")
    }

    fn toggle_action(&self) -> Box<dyn Action> {
        Box::new(ToggleProgram)
    }

    fn activation_priority(&self) -> u32 {
        9
    }
}

impl Render for ProgramPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let marking = self.render_marking(cx);
        let content = match &self.program {
            None => {
                let text = "Nothing runs here. Press Run above a file.";
                let text = Label::new(text).size(LabelSize::Small).color(Color::Muted);
                v_flex().p_3().child(text)
            }
            Some(program) => v_flex()
                .size_full()
                .child(self.render_header(program, cx))
                .child(
                    div()
                        .relative()
                        .flex_1()
                        .min_h_0()
                        .w_full()
                        .children(program.view.clone())
                        .children(marking),
                ),
        };
        div()
            .debug_selector(|| "program-panel".into())
            .track_focus(&self.focus_handle)
            .size_full()
            .bg(cx.theme().colors().terminal_background)
            .child(content)
    }
}

#[cfg(any(test, feature = "test-support"))]
impl ProgramPanel {
    /// As if `command` ran in the branch and had printed `output`.
    pub fn show_test_program(
        &mut self,
        command: &str,
        output: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let settings = TerminalSettings::get_global(cx).clone();
        let builder = terminal::TerminalBuilder::new_display_only(
            settings.cursor_shape,
            settings.alternate_scroll,
            settings.max_scroll_history_lines,
            cx.entity_id().as_u64(),
            cx.background_executor(),
            util::paths::PathStyle::local(),
        );
        let terminal = cx.new(|cx| builder.subscribe(cx));
        terminal.update(cx, |terminal, cx| {
            terminal.write_output(output.as_bytes(), cx)
        });
        self.program = Some(Program {
            key: String::new(),
            command: command.to_owned().into(),
            started_ms: now_ms(),
            view: None,
            _open: Task::ready(()),
        });
        self.show(terminal, window, cx);
    }
}
