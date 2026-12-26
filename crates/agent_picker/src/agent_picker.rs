//! Chooses who does something: a saved agent or a new one, and on which model and
//! effort. The chart, the box for a new agent and the choice of the project
//! manager all use this, so that choosing works the same everywhere.

mod menu;
mod options;

use std::rc::Rc;

use agent_hub_client::{AgentChoice, NewAgent, Role};
use gpui::{Anchor, FontWeight};
use ui::{ButtonLike, PopoverMenu, Tooltip, prelude::*};

use crate::menu::AgentMenu;

pub use options::AgentOptions;

type OnChoose = Rc<dyn Fn(AgentChoice, &mut Window, &mut App)>;

#[derive(IntoElement)]
pub struct AgentPicker {
    id: ElementId,
    question: Question,
    is_disabled: bool,
    tab_index: Option<isize>,
    on_choose: OnChoose,
}

/// What there is to decide. The menu follows it while it is open, as a CLI can take
/// seconds to say which models it has.
#[derive(Clone, PartialEq)]
struct Question {
    role: Role,
    chosen: AgentChoice,
    options: Rc<AgentOptions>,
    unsaved: Vec<NewAgent>,
    offers_saved: bool,
    /// What becomes of whoever does it now, if somebody may be at work already.
    hands_over: Option<&'static str>,
}

impl AgentPicker {
    /// Offers only what is suited for `role`.
    pub fn new(
        id: impl Into<ElementId>,
        role: Role,
        chosen: AgentChoice,
        options: Rc<AgentOptions>,
        on_choose: impl Fn(AgentChoice, &mut Window, &mut App) + 'static,
    ) -> Self {
        Self {
            id: id.into(),
            question: Question {
                role,
                chosen,
                options,
                unsaved: Vec::new(),
                offers_saved: true,
                hands_over: None,
            },
            is_disabled: false,
            tab_index: None,
            on_choose: Rc::new(on_choose),
        }
    }

    /// Only the CLI, model and effort, for an agent that is being described.
    pub fn without_saved(mut self) -> Self {
        self.question.offers_saved = false;
        self
    }

    /// Offers these too, which somebody proposed and nobody has saved yet.
    pub fn with_unsaved(mut self, unsaved: Vec<NewAgent>) -> Self {
        self.question.unsaved = unsaved;
        self
    }

    /// Somebody may be at work on it already, whom a choice ends. So it only counts once
    /// it is complete and a button is pressed. `what_follows` is said beside that.
    pub fn hands_over(mut self, what_follows: Option<&'static str>) -> Self {
        self.question.hands_over = what_follows;
        self
    }

    /// Only shows who it is.
    pub fn disabled(mut self, is_disabled: bool) -> Self {
        self.is_disabled = is_disabled;
        self
    }

    /// Lets the Tab key reach it.
    pub fn tab_index(mut self, tab_index: isize) -> Self {
        self.tab_index = Some(tab_index);
        self
    }
}

impl RenderOnce for AgentPicker {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let Question {
            chosen,
            options,
            offers_saved,
            ..
        } = &self.question;
        let name = offers_saved.then(|| SharedString::from(chosen.name().to_owned()));
        let runs_on = options.runs_on(chosen);
        let summary = match &name {
            Some(name) if runs_on.is_empty() => name.clone(),
            Some(name) => format!("{name} · {runs_on}").into(),
            None => runs_on.clone(),
        };
        // The name of the agent takes some of the room.
        let runs_on = match offers_saved {
            true => options.runs_on_in_short(chosen),
            false => runs_on,
        };
        let label = h_flex()
            .min_w_0()
            .text_ui_sm(cx)
            .when_some(name, |this, name| {
                this.child(
                    div()
                        .flex_shrink_0()
                        .max_w_40()
                        .truncate()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(cx.theme().colors().text)
                        .child(name),
                )
                .when(!runs_on.is_empty(), |this| {
                    this.child(
                        div()
                            .flex_shrink_0()
                            .text_color(cx.theme().colors().text_muted)
                            .child("\u{a0}·\u{a0}"),
                    )
                })
            })
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_color(cx.theme().colors().text_muted)
                    .child(runs_on),
            );
        if self.is_disabled {
            return label
                .id(self.id)
                .tooltip(Tooltip::text(summary))
                .into_any_element();
        }

        let shown = window.use_keyed_state(self.id.clone(), cx, |_, _| self.question.clone());
        let unsaved = self.question.unsaved;
        let question = Question {
            // A choice can add one, and lines must not move while the user chooses.
            unsaved: shown.read(cx).unsaved.clone(),
            ..self.question
        };
        if *shown.read(cx) != question {
            shown.update(cx, |shown, cx| {
                *shown = question;
                cx.notify();
            });
        }
        let on_choose = self.on_choose;
        let trigger = ButtonLike::new("choose-agent")
            .style(ButtonStyle::Subtle)
            .size(ButtonSize::Compact)
            .aria_label(format!("Agent: {summary}"))
            .when_some(self.tab_index, |this, tab_index| this.tab_index(tab_index))
            .child(
                h_flex().min_w_0().gap_1().child(label).child(
                    Icon::new(IconName::ChevronDown)
                        .size(IconSize::XSmall)
                        .color(Color::Muted),
                ),
            );
        PopoverMenu::new(self.id)
            .trigger_with_tooltip(trigger, Tooltip::text(summary))
            .anchor(Anchor::TopLeft)
            .menu(move |window, cx| {
                shown.update(cx, |shown, _| shown.unsaved.clone_from(&unsaved));
                let menu =
                    cx.new(|cx| AgentMenu::new(shown.clone(), on_choose.clone(), window, cx));
                Some(menu)
            })
            .into_any_element()
    }
}

#[cfg(test)]
mod tests;
