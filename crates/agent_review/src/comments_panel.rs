//! All comments on a branch that nobody has yet, by who gets them, and the button that
//! sends them.

use agent_hub_client::{AuthorReason, Step, StepState, Subject, tokens_in_words};
use agent_picker::AgentOptions;
use gpui::{
    Action, Entity, EventEmitter, FocusHandle, Focusable, ObjectFit, Subscription, WeakEntity,
    actions, img,
};
use plan_view::{StandingIcon, primary_button, standing_label};
use ui::{Tooltip, prelude::*};
use workspace::{
    Workspace,
    dock::{DockPosition, Panel, PanelEvent},
};

use crate::comment_box::CommentBox;
use crate::comments::{BranchComments, CommentId, Drafted, ForOne, Sending, SentToOne};
use crate::in_editor::numbered;
use crate::open_branch::{Then, show_comment};
use crate::who::{choose_chat, choose_who, step_number};

actions!(
    branch,
    [
        /// Comments on the selected lines, for the agent that wrote them.
        CommentOnLines,
        /// Shows or hides the comments on this branch.
        ToggleComments,
        /// Sends the comments on this branch to the agents that they are for.
        SendComments,
    ]
);

const WIDTH: Pixels = px(344.);
const PICTURE_WIDTH: Pixels = px(232.);

pub(crate) struct CommentsPanel {
    comments: Entity<BranchComments>,
    workspace: WeakEntity<Workspace>,
    focus_handle: FocusHandle,
    /// The texts as the agents get them, in place of the list.
    shows_letters: bool,
    /// What is about a line is changed at that line, all else in the list.
    changing: Option<(CommentId, Entity<CommentBox>)>,
    _subscription: Subscription,
}

impl CommentsPanel {
    pub fn new(
        comments: Entity<BranchComments>,
        workspace: WeakEntity<Workspace>,
        cx: &mut Context<Self>,
    ) -> Self {
        let subscription = cx.observe(&comments, |this: &mut Self, comments, cx| {
            let comments = comments.read(cx);
            this.shows_letters &= comments.written() > 0;
            let changed = comments.written_in(cx.entity_id());
            this.changing.take_if(|(id, _)| changed != Some(*id));
            cx.notify();
        });
        Self {
            comments,
            workspace,
            focus_handle: cx.focus_handle(),
            shows_letters: false,
            changing: None,
            _subscription: subscription,
        }
    }

    pub fn comments(&self) -> &Entity<BranchComments> {
        &self.comments
    }

    fn render_for_one(
        &self,
        for_one: &ForOne,
        options: &AgentOptions,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let ids = for_one.ids();
        let id = for_one.step.map_or("", |step| &step.draft.id.0);
        let id = SharedString::from(format!("comments-for-{id}"));
        let runs_on = for_one.step.map(|step| {
            let runs_on = options.runs_on_in_short(&step.draft.who);
            Label::new(runs_on)
                .size(LabelSize::Small)
                .color(Color::Muted)
        });
        let how = for_one.step.map(|step| {
            // One employee may have done several steps, and gets the comments on each apart.
            let branch = self.comments.read(cx).branch(cx);
            let number = branch.and_then(|branch| step_number(branch, step));
            let number = number.map(|number| {
                Label::new(format!("Step {number}."))
                    .size(LabelSize::Small)
                    .color(Color::Muted)
            });
            h_flex()
                .gap_1()
                .children(number)
                .children(self.how_it_goes_on(step, cx))
        });
        let letter = self.shows_letters.then(|| {
            div()
                .debug_selector(|| "letter".into())
                .w_full()
                .p_2()
                .rounded_md()
                .bg(cx.theme().colors().editor_background)
                .child(
                    Label::new(for_one.letter(cx))
                        .size(LabelSize::Small)
                        .buffer_font(cx),
                )
        });
        let comments = for_one.comments.iter().filter(|_| !self.shows_letters);
        let comments = comments.map(|(number, comment)| {
            let changing = self.changing.as_ref();
            match changing.filter(|(changing, _)| *changing == comment.id) {
                Some((_, comment_box)) => h_flex()
                    .w_full()
                    .items_start()
                    .gap_2()
                    .child(div().pt_0p5().child(numbered(*number, cx)))
                    .child(div().flex_1().min_w_0().child(comment_box.clone()))
                    .into_any_element(),
                None => self.render_comment(*number, comment, cx).into_any_element(),
            }
        });
        let comments = comments.collect::<Vec<_>>();
        v_flex()
            .w_full()
            .gap_2()
            .child(
                v_flex()
                    .w_full()
                    .child(
                        h_flex()
                            .gap_1()
                            .child(choose_who(id, self.comments.clone(), ids, cx))
                            .children(runs_on),
                    )
                    .children(how.map(|how| div().pl_1().child(how))),
            )
            .children(letter)
            .children(comments)
    }

    /// Whether the agent knows its work still, as that is what the tokens depend on.
    fn how_it_goes_on(&self, step: &Step, cx: &App) -> Option<AnyElement> {
        if is_there(step) {
            let is_at_work = step.state == StepState::Working;
            let at_work = if is_at_work { "at work" } else { "still there" };
            let at_work = Label::new(format!("Is {at_work}, and gets it right away"))
                .size(LabelSize::Small)
                .color(Color::Muted);
            return Some(at_work.into_any_element());
        }
        let comments = self.comments.read(cx);
        let again = comments.plan(cx)?.again(&comments.branch, step);
        let choice = choose_chat(step, again, self.comments.clone(), cx);
        let choice = div().debug_selector(|| "choose-chat".into()).child(choice);
        Some(choice.into_any_element())
    }

    fn render_comment(
        &self,
        number: usize,
        comment: &Drafted,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let id = comment.id;
        let is_on_its_way = self.comments.read(cx).is_on_its_way(id);
        let about = about_in_words(comment, cx);
        let is_outdated = comment.is_outdated(cx);
        let guess = guessed(comment)
            .map(|text| Label::new(text).size(LabelSize::Small).color(Color::Muted));
        let outdated = is_outdated.then(|| {
            Label::new("The code has changed since you wrote this")
                .size(LabelSize::Small)
                .color(Color::Warning)
        });
        let picture = match comment.as_it_is_now(cx) {
            Subject::Screen { picture, .. } => picture,
            Subject::Lines { .. } => None,
        };
        let picture = picture.map(|path| {
            let picture = img(path)
                // Its height follows from this.
                .w(PICTURE_WIDTH)
                .max_h(px(180.))
                .object_fit(ObjectFit::Contain);
            h_flex()
                .debug_selector(|| "screen-picture".into())
                .mt_1()
                .p_1()
                .rounded_md()
                .border_1()
                .border_color(cx.theme().colors().border)
                .child(picture)
        });
        let button = |name: &'static str, icon, tip: &'static str| {
            IconButton::new((name, number), icon)
                .icon_size(IconSize::XSmall)
                .tab_index(0_isize)
                .disabled(is_on_its_way)
                .aria_label(tip)
                .tooltip(Tooltip::text(tip))
        };
        let edit = button("edit-comment", IconName::Pencil, "Change this comment")
            .on_click(cx.listener(move |this, _, window, cx| this.change(id, window, cx)));
        let remove = button("remove-comment", IconName::Close, "Remove this comment").on_click(
            cx.listener(move |this, _, _, cx| {
                this.comments
                    .update(cx, |comments, cx| comments.remove(id, cx))
            }),
        );
        h_flex()
            .debug_selector(move || format!("comment-{number}"))
            .w_full()
            .items_start()
            .gap_2()
            .child(div().pt_0p5().child(numbered(number, cx)))
            .child(
                v_flex()
                    .id(("comment", number))
                    .flex_1()
                    .min_w_0()
                    .cursor_pointer()
                    .on_click(
                        cx.listener(move |this, _, window, cx| {
                            this.show(id, Then::Look, window, cx)
                        }),
                    )
                    .child(Label::new(comment.text.trim().to_owned()))
                    .child(Label::new(about).size(LabelSize::Small).color(Color::Muted))
                    .children(guess)
                    .children(outdated)
                    .children(picture),
            )
            .child(
                h_flex()
                    .flex_shrink_0()
                    .child(div().debug_selector(|| "edit-comment".into()).child(edit))
                    .child(remove),
            )
    }

    fn change(&mut self, id: CommentId, window: &mut Window, cx: &mut Context<Self>) {
        let comment = self.comments.read(cx).comment(id);
        if comment.is_some_and(|comment| !comment.is_about_a_screen()) {
            self.show(id, Then::Change, window, cx);
            return;
        }
        let this = cx.entity_id();
        self.comments
            .update(cx, |comments, cx| comments.edit(id, this, cx));
        let comments = self.comments.clone();
        let comment_box = cx.new(|cx| CommentBox::new(comments, id, window, cx));
        self.changing = Some((id, comment_box));
        cx.notify();
    }

    fn show(&self, id: CommentId, then: Then, window: &mut Window, cx: &mut Context<Self>) {
        let workspace = self.workspace.clone();
        window.defer(cx, move |window, cx| {
            show_comment(&workspace, id, then, window, cx)
        });
    }

    fn render_empty(&self) -> impl IntoElement + use<> {
        v_flex().gap_1().child(Label::new("No comments yet")).child(
            Label::new(
                "Point at a line and press + beside it. Your comment goes to the agent \
                     that wrote the line.",
            )
            .size(LabelSize::Small)
            .color(Color::Muted),
        )
    }

    /// So that the user sees that they arrived, and what became of them.
    fn render_sent(&self, sent: &SentToOne) -> impl IntoElement + use<> {
        let quiet = |text: String| Label::new(text).size(LabelSize::Small).color(Color::Muted);
        let texts = sent.texts.iter().map(|text| quiet((*text).to_owned()));
        v_flex()
            .debug_selector(|| "sent-comments".into())
            .w_full()
            .gap_1()
            .child(
                h_flex()
                    .gap_1p5()
                    .child(StandingIcon::new(sent.standing))
                    .child(Label::new(sent.step.draft.who.name().to_owned()))
                    .child(quiet(standing_label(sent.standing).into())),
            )
            .child(v_flex().pl_5().gap_1().children(texts.collect::<Vec<_>>()))
    }

    /// What it takes, and the button.
    fn render_send(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let comments = self.comments.read(cx);
        let count = comments.written();
        let takes = comments.plan(cx).map(|plan| {
            let for_all = comments.by_agent(cx);
            let steps = for_all.iter().filter_map(|it| it.step);
            // Whoever is at work knows everything already, so that takes little.
            let begin = steps.filter(|step| !is_there(step)).collect::<Vec<_>>();
            if begin.is_empty() && for_all.iter().any(|it| it.step.is_some()) {
                return "Goes into the work in progress".into();
            }
            let takes = begin.iter();
            let takes = takes.map(|step| {
                let again = plan.again(&comments.branch, step);
                again.tokens(comments.chosen_chat(step).unwrap_or_default())
            });
            format!("About {} tokens", tokens_in_words(takes.sum()))
        });
        let cannot_send = comments.cannot_send(cx);
        let below = match (comments.sending(), cannot_send) {
            (Sending::Failed(error), _) => Label::new(error.clone()).color(Color::Error),
            (_, Some(why)) => Label::new(why).color(Color::Muted),
            _ => Label::new("The project manager is told what you sent.").color(Color::Muted),
        };
        let is_sending = *comments.sending() == Sending::Sent;
        let label = match count {
            1 => "Send 1 comment".to_owned(),
            count => format!("Send {count} comments"),
        };
        let letters = match self.shows_letters {
            true => "Show the list",
            false => "Show what they get",
        };
        let this = cx.entity();
        let send = primary_button(
            "send-comments",
            label,
            is_sending,
            is_sending || cannot_send.is_some(),
            move |_, cx| this.update(cx, |this, cx| this.send(cx)),
            cx,
        );
        v_flex()
            .w_full()
            .p_3()
            .gap_2()
            .border_t_1()
            .border_color(cx.theme().colors().border)
            .child(
                h_flex()
                    .w_full()
                    .justify_between()
                    .children(takes.map(Label::new))
                    .child(
                        div().debug_selector(|| "show-letters".into()).child(
                            Button::new("show-letters", letters)
                                .label_size(LabelSize::Small)
                                .tab_index(0_isize)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.shows_letters = !this.shows_letters;
                                    cx.notify();
                                })),
                        ),
                    ),
            )
            .child(below.size(LabelSize::Small))
            .child(
                v_flex()
                    .debug_selector(|| "send-comments".into())
                    .child(send),
            )
    }

    pub fn send(&mut self, cx: &mut Context<Self>) {
        self.comments.update(cx, |comments, cx| comments.send(cx));
    }
}

/// Whether whoever does the step has not left, also while its work is checked or reviewed.
fn is_there(step: &Step) -> bool {
    let has_not_ended = matches!(
        step.state,
        StepState::Working | StepState::Checking | StepState::InReview { .. }
    );
    step.agent.is_some() && has_not_ended
}

fn about_in_words(comment: &Drafted, cx: &App) -> String {
    match comment.as_it_is_now(cx) {
        Subject::Lines {
            file, first, last, ..
        } => {
            let name = file.file_name().unwrap_or(file.as_os_str());
            let name = name.to_string_lossy();
            match first == last {
                true => format!("{name}, line {first}"),
                false => format!("{name}, lines {first} to {last}"),
            }
        }
        Subject::Screen {
            command,
            commit: Some(commit),
            ..
        } => format!(
            "Picture of {command} · {}",
            commit.chars().take(8).collect::<String>()
        ),
        Subject::Screen {
            command,
            written_in,
            ..
        } => match written_in {
            Some(file) => format!("Picture of {command}. The words are in {}.", file.display()),
            None => format!("Picture of {command}"),
        },
    }
}

/// Says so if nobody is known to have written this.
fn guessed(comment: &Drafted) -> Option<&'static str> {
    if comment.chosen.is_some() {
        return None;
    }
    match comment.suggested.as_ref()?.reason {
        AuthorReason::WroteTheLines | AuthorReason::HandedInScreen => None,
        AuthorReason::ChangedTheFile => Some("A guess: it changed the file, not these lines"),
        AuthorReason::WorkedLast => Some("A guess: it worked here last"),
    }
}

impl Focusable for CommentsPanel {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl EventEmitter<PanelEvent> for CommentsPanel {}

impl Panel for CommentsPanel {
    fn persistent_name() -> &'static str {
        "BranchComments"
    }

    fn panel_key() -> &'static str {
        "BranchComments"
    }

    fn position(&self, _: &Window, _: &App) -> DockPosition {
        DockPosition::Right
    }

    fn position_is_valid(&self, position: DockPosition) -> bool {
        position == DockPosition::Right
    }

    fn set_position(&mut self, _: DockPosition, _: &mut Window, _: &mut Context<Self>) {}

    fn default_size(&self, _: &Window, _: &App) -> Pixels {
        WIDTH
    }

    fn icon(&self, _: &Window, _: &App) -> Option<IconName> {
        Some(IconName::Chat)
    }

    fn icon_tooltip(&self, _: &Window, _: &App) -> Option<&'static str> {
        Some("Comments on this branch")
    }

    fn icon_label(&self, _: &Window, cx: &App) -> Option<String> {
        let count = self.comments.read(cx).written();
        (count > 0).then(|| count.to_string())
    }

    fn toggle_action(&self) -> Box<dyn Action> {
        Box::new(ToggleComments)
    }

    fn activation_priority(&self) -> u32 {
        8
    }
}

impl Render for CommentsPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let cx = &*cx;
        let comments = self.comments.read(cx);
        let options = comments.agents().read(cx).state().map(AgentOptions::of);
        let options = options.unwrap_or_default();
        let for_all = comments.by_agent(cx);
        let lists = for_all
            .iter()
            .map(|it| self.render_for_one(it, &options, cx));
        let lists = lists.collect::<Vec<_>>();
        let is_empty = lists.is_empty();
        let sent = comments.sent(cx);
        let sent = sent.iter().map(|it| self.render_sent(it));
        let sent = sent.collect::<Vec<_>>();
        v_flex()
            .key_context("BranchComments")
            .track_focus(&self.focus_handle)
            .debug_selector(|| "comments-panel".into())
            .size_full()
            .child(
                v_flex()
                    .id("comments")
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .p_3()
                    .gap_5()
                    .overflow_y_scroll()
                    .when(is_empty && sent.is_empty(), |this| {
                        this.child(self.render_empty())
                    })
                    .children(lists)
                    .children(sent),
            )
            .when(!is_empty, |this| this.child(self.render_send(cx)))
    }
}
