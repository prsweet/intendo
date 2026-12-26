use std::ops::Range;

use agent_hub_client::AgentChoice;
use editor::actions::{MoveLeft, MoveRight};
use gpui::{
    DismissEvent, Entity, EventEmitter, FocusHandle, Focusable, ListSizingBehavior, ScrollStrategy,
    Subscription, UniformListScrollHandle, uniform_list,
};
use intendo_actions::editor::{MoveDown, MoveUp};
use menu::{
    Cancel, Confirm, SelectChild, SelectFirst, SelectLast, SelectNext, SelectParent, SelectPrevious,
};
use ui::{ListItem, ListItemSpacing, Tooltip, prelude::*, utils::WithRemSize};
use ui_input::{ErasedEditorEvent, InputField};

use crate::options::{Aspect, Does, Entry};
use crate::{OnChoose, Question};

/// With more entries than this, typing looks for one.
const MAX_WITHOUT_SEARCH: usize = 8;

/// Agent, model and effort side by side. Choosing one leads on to the next.
pub(crate) struct AgentMenu {
    question: Entity<Question>,
    on_choose: OnChoose,
    focus_handle: FocusHandle,
    columns: [Column; 3],
    active: Aspect,
    /// Who gets it once the button is pressed.
    next: Option<AgentChoice>,
    hand_over: FocusHandle,
    _subscriptions: [Subscription; 2],
}

#[derive(Default)]
struct Column {
    search: Option<Search>,
    highlighted: usize,
    scroll: UniformListScrollHandle,
}

#[derive(Clone, Copy)]
enum Side {
    Left,
    Right,
}

struct Search {
    field: Entity<InputField>,
    _subscription: Subscription,
}

impl EventEmitter<DismissEvent> for AgentMenu {}

impl Focusable for AgentMenu {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        match &self.column(self.active).search {
            Some(search) => search.field.focus_handle(cx),
            None => self.focus_handle.clone(),
        }
    }
}

impl AgentMenu {
    pub(crate) fn new(
        question: Entity<Question>,
        on_choose: OnChoose,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus_handle = cx.focus_handle();
        let subscriptions = [
            cx.observe_in(&question, window, |this, _, window, cx| {
                this.add_searches(window, cx);
                cx.notify();
            }),
            cx.on_focus_out(&focus_handle, window, |_, _, _, cx| cx.emit(DismissEvent)),
        ];
        let mut this = Self {
            question,
            on_choose,
            focus_handle,
            columns: Default::default(),
            active: Aspect::Agent,
            next: None,
            hand_over: cx.focus_handle(),
            _subscriptions: subscriptions,
        };
        this.add_searches(window, cx);
        for aspect in Aspect::ALL {
            this.highlight_chosen(aspect, cx);
        }
        this
    }

    fn column(&self, aspect: Aspect) -> &Column {
        let [agent, model, effort] = &self.columns;
        match aspect {
            Aspect::Agent => agent,
            Aspect::Model => model,
            Aspect::Effort => effort,
        }
    }

    fn column_mut(&mut self, aspect: Aspect) -> &mut Column {
        let [agent, model, effort] = &mut self.columns;
        match aspect {
            Aspect::Agent => agent,
            Aspect::Model => model,
            Aspect::Effort => effort,
        }
    }

    fn query(&self, aspect: Aspect, cx: &App) -> String {
        let search = self.column(aspect).search.as_ref();
        search.map_or(String::new(), |search| search.field.read(cx).text(cx))
    }

    /// With what is chosen in this menu so far.
    fn question(&self, cx: &App) -> Question {
        let question = self.question.read(cx).clone();
        match &self.next {
            Some(next) => Question {
                chosen: next.clone(),
                ..question
            },
            None => question,
        }
    }

    fn entries(&self, aspect: Aspect, cx: &App) -> Vec<Entry> {
        let query = self.query(aspect, cx);
        self.question(cx).entries(aspect, &query)
    }

    fn add_searches(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        for aspect in Aspect::ALL {
            let has_many = self.question(cx).entries(aspect, "").len() > MAX_WITHOUT_SEARCH;
            if has_many && self.column(aspect).search.is_none() {
                self.add_search(aspect, window, cx);
            }
        }
    }

    fn add_search(&mut self, aspect: Aspect, window: &mut Window, cx: &mut Context<Self>) {
        let placeholder = match aspect {
            Aspect::Agent => "Search agents",
            Aspect::Model => "Search or type a model",
            Aspect::Effort => "Search efforts",
        };
        let field = cx.new(|cx| InputField::new(window, cx, placeholder));
        let this = cx.weak_entity();
        let editor = field.read(cx).editor().clone();
        let subscription = editor.subscribe(
            Box::new(move |event, _, cx| {
                if event == ErasedEditorEvent::BufferEdited {
                    this.update(cx, |this, cx| this.highlight(aspect, 0, cx))
                        .ok();
                }
            }),
            window,
            cx,
        );
        let had_focus = self.active == aspect && self.focus_handle.is_focused(window);
        self.column_mut(aspect).search = Some(Search {
            field,
            _subscription: subscription,
        });
        if had_focus {
            window.focus(&self.focus_handle(cx), cx);
        }
    }

    fn highlight_chosen(&mut self, aspect: Aspect, cx: &mut Context<Self>) {
        let entries = self.entries(aspect, cx);
        let chosen = entries.iter().position(|entry| entry.is_chosen);
        self.highlight(aspect, chosen.unwrap_or(0), cx);
    }

    fn highlight(&mut self, aspect: Aspect, index: usize, cx: &mut Context<Self>) {
        let column = self.column_mut(aspect);
        column.highlighted = index;
        column.scroll.scroll_to_item(index, ScrollStrategy::Nearest);
        cx.notify();
    }

    fn move_by(&mut self, step: isize, window: &mut Window, cx: &mut Context<Self>) {
        let count = self.entries(self.active, cx).len();
        if count > 0 {
            let highlighted = self.column(self.active).highlighted.min(count - 1);
            let next = (highlighted as isize + step).rem_euclid(count as isize);
            self.move_to(next as usize, window, cx);
        }
    }

    fn move_to(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        // Enter is for this one again, and not for the button.
        self.activate(self.active, window, cx);
        self.highlight(self.active, index, cx);
    }

    /// Goes to the next column that has something in it, if there is one.
    fn go(&mut self, to: Side, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let position = self.active as usize;
        let has_entries = |aspect: &Aspect| !self.entries(*aspect, cx).is_empty();
        let next = match to {
            Side::Right => Aspect::ALL.into_iter().skip(position + 1).find(has_entries),
            Side::Left => Aspect::ALL
                .into_iter()
                .take(position)
                .rev()
                .find(has_entries),
        };
        if let Some(next) = next {
            self.activate(next, window, cx);
        }
        next.is_some()
    }

    fn activate(&mut self, aspect: Aspect, window: &mut Window, cx: &mut Context<Self>) {
        self.active = aspect;
        window.focus(&self.focus_handle(cx), cx);
        cx.notify();
    }

    fn confirm(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.hand_over.is_focused(window) {
            return self.hand_over(window, cx);
        }
        self.confirm_entry(
            self.active,
            self.column(self.active).highlighted,
            window,
            cx,
        );
    }

    fn confirm_entry(
        &mut self,
        aspect: Aspect,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(entry) = self.entries(aspect, cx).into_iter().nth(index) else {
            return;
        };
        if entry.blocked.is_some() {
            return;
        }
        self.active = aspect;
        match entry.does {
            Does::AskForModel => {
                if self.column(aspect).search.is_none() {
                    self.add_search(aspect, window, cx);
                }
                self.activate(aspect, window, cx);
            }
            Does::Choose(choice) => {
                self.highlight(aspect, index, cx);
                let hands_over = self.question.read(cx).hands_over.is_some();
                if hands_over {
                    self.next = Some(choice);
                } else {
                    self.question.update(cx, |question, cx| {
                        question.chosen = choice.clone();
                        cx.notify();
                    });
                    (self.on_choose)(choice, window, cx);
                }
                for later in Aspect::ALL.into_iter().skip(aspect as usize + 1) {
                    self.highlight_chosen(later, cx);
                }
                if !self.go(Side::Right, window, cx) {
                    match hands_over {
                        true => window.focus(&self.hand_over, cx),
                        false => cx.emit(DismissEvent),
                    }
                }
            }
        }
    }

    fn hand_over(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(next) = self.somebody_else(cx) {
            (self.on_choose)(next, window, cx);
            cx.emit(DismissEvent);
        }
    }

    fn somebody_else(&self, cx: &App) -> Option<AgentChoice> {
        let chosen = &self.question.read(cx).chosen;
        self.next.clone().filter(|next| !next.runs_like(chosen))
    }

    fn render_hand_over(
        &self,
        what_follows: &'static str,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let next = self.somebody_else(cx);
        let label = match &next {
            Some(next) => format!("Hand over to {}", next.name()),
            None => "Hand over".to_owned(),
        };
        h_flex()
            .p_2()
            .pl_2p5()
            .gap_2()
            .justify_between()
            .border_t_1()
            .border_color(cx.theme().colors().border_variant)
            .child(
                Label::new(what_follows)
                    .size(LabelSize::XSmall)
                    .color(Color::Muted),
            )
            .child(
                div()
                    .flex_shrink_0()
                    .debug_selector(|| "hand-over".into())
                    .child(
                        Button::new("hand-over", label)
                            .style(ButtonStyle::Filled)
                            .label_size(LabelSize::Small)
                            .track_focus(&self.hand_over)
                            .disabled(next.is_none())
                            .on_click(
                                cx.listener(|this, _, window, cx| this.hand_over(window, cx)),
                            ),
                    ),
            )
    }

    fn moves_in_search(&self, cx: &App) -> bool {
        !self.query(self.active, cx).is_empty()
    }

    fn render_column(&self, aspect: Aspect, cx: &mut Context<Self>) -> Option<AnyElement> {
        let count = self.entries(aspect, cx).len();
        let column = self.column(aspect);
        if count == 0 && column.search.is_none() {
            return None;
        }
        let (title, width) = match aspect {
            Aspect::Agent => ("Agent", rems(17.)),
            Aspect::Model => ("Model", rems(13.)),
            Aspect::Effort => ("Effort", rems(7.5)),
        };
        let id = title.to_lowercase();
        let rows = uniform_list(
            SharedString::from(format!("{id}-entries")),
            count,
            cx.processor(move |this, range, _, cx| this.render_entries(aspect, range, cx)),
        )
        .with_sizing_behavior(ListSizingBehavior::Infer)
        .track_scroll(&column.scroll)
        .flex_grow(1.);
        let selector = format!("{id}-column");
        let search = column.search.as_ref().map(|search| {
            let selector = format!("{id}-search");
            let field = search.field.clone();
            div().debug_selector(|| selector).child(field)
        });
        let column = v_flex()
            .debug_selector(|| selector)
            .id(SharedString::from(id))
            .role(gpui::Role::ListBox)
            .aria_label(title)
            .w(width)
            // As many as are offered without a search field fit, at two lines each.
            .max_h(rems(26.))
            .flex_shrink_0()
            .p_1()
            .gap_1()
            .child(
                Label::new(title)
                    .size(LabelSize::XSmall)
                    .color(Color::Muted)
                    .ml_1p5(),
            )
            .children(search)
            .when(count == 0, |this| {
                this.child(
                    Label::new("Nothing found")
                        .size(LabelSize::Small)
                        .color(Color::Muted)
                        .ml_1p5(),
                )
            })
            .child(rows);
        Some(column.into_any_element())
    }

    fn render_entries(
        &self,
        aspect: Aspect,
        range: Range<usize>,
        cx: &mut Context<Self>,
    ) -> Vec<ListItem> {
        let is_active = aspect == self.active;
        let highlighted = self.column(aspect).highlighted;
        let entries = self.entries(aspect, cx);
        // Every row of the list has to be as high as the first one.
        let has_details = entries
            .iter()
            .any(|entry| entry.detail.is_some() || entry.blocked.is_some());
        entries
            .into_iter()
            .enumerate()
            .skip(range.start)
            .take(range.len())
            .map(|(index, entry)| {
                let is_blocked = entry.blocked.is_some();
                let color = match is_blocked {
                    true => Color::Disabled,
                    false => Color::Default,
                };
                let detail = entry.blocked.or(entry.detail);
                let tooltip = detail.clone().unwrap_or_else(|| entry.label.clone());
                ListItem::new(index)
                    .inset(true)
                    .spacing(ListItemSpacing::Sparse)
                    .focused(is_active && index == highlighted)
                    .toggle_state(entry.is_chosen)
                    .selectable(!is_blocked)
                    .aria_role(gpui::Role::ListBoxOption)
                    .aria_label(entry.label.clone())
                    .tooltip(Tooltip::text(tooltip))
                    .child(
                        v_flex()
                            .min_w_0()
                            .child(
                                Label::new(entry.label)
                                    .size(LabelSize::Small)
                                    .color(color)
                                    .truncate(),
                            )
                            .children(has_details.then(|| {
                                Label::new(detail.unwrap_or_else(|| "\u{a0}".into()))
                                    .size(LabelSize::XSmall)
                                    .color(Color::Muted)
                                    .truncate()
                            })),
                    )
                    .end_slot::<Icon>(entry.is_chosen.then(|| {
                        Icon::new(IconName::Check)
                            .size(IconSize::XSmall)
                            .color(Color::Muted)
                    }))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.confirm_entry(aspect, index, window, cx)
                    }))
            })
            .collect()
    }

    /// What the choice means for the agent as it is saved.
    fn note(&self, cx: &App) -> Option<String> {
        let question = self.question(cx);
        if !question.offers_saved {
            return None;
        }
        let name = question.chosen.name();
        match &question.chosen {
            AgentChoice::New(_) => Some(format!("Will be saved as {name}, to be used again.")),
            AgentChoice::Saved { .. } => question
                .options
                .is_changed(&question.chosen)
                .then(|| format!("Changed only here. {name} stays as it is saved.")),
        }
    }
}

impl Render for AgentMenu {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let columns = Aspect::ALL
            .into_iter()
            .filter_map(|aspect| self.render_column(aspect, cx))
            .collect::<Vec<_>>();
        let border = cx.theme().colors().border_variant;
        let menu = v_flex()
            .debug_selector(|| "agent-menu".into())
            .key_context("AgentPicker menu")
            .track_focus(&self.focus_handle)
            .elevation_2(cx)
            .occlude()
            .on_action(cx.listener(|_, _: &Cancel, _, cx| cx.emit(DismissEvent)))
            .on_action(cx.listener(|this, _: &Confirm, window, cx| this.confirm(window, cx)))
            .on_action(cx.listener(|this, _: &SelectNext, window, cx| this.move_by(1, window, cx)))
            .on_action(cx.listener(|this, _: &MoveDown, window, cx| this.move_by(1, window, cx)))
            .on_action(
                cx.listener(|this, _: &SelectPrevious, window, cx| this.move_by(-1, window, cx)),
            )
            .on_action(cx.listener(|this, _: &MoveUp, window, cx| this.move_by(-1, window, cx)))
            .on_action(cx.listener(|this, _: &SelectFirst, window, cx| this.move_to(0, window, cx)))
            .on_action(cx.listener(|this, _: &SelectLast, window, cx| {
                let count = this.entries(this.active, cx).len();
                this.move_to(count.saturating_sub(1), window, cx)
            }))
            .on_action(cx.listener(|this, _: &SelectChild, window, cx| {
                this.go(Side::Right, window, cx);
            }))
            .on_action(cx.listener(|this, _: &SelectParent, window, cx| {
                this.go(Side::Left, window, cx);
            }))
            // An empty search field has no use for these.
            .capture_action(cx.listener(|this, _: &MoveRight, window, cx| {
                if !this.moves_in_search(cx) {
                    cx.stop_propagation();
                    this.go(Side::Right, window, cx);
                }
            }))
            .capture_action(cx.listener(|this, _: &MoveLeft, window, cx| {
                if !this.moves_in_search(cx) {
                    cx.stop_propagation();
                    this.go(Side::Left, window, cx);
                }
            }))
            .on_mouse_down_out(cx.listener(|_, _, _, cx| cx.emit(DismissEvent)))
            .child(
                h_flex()
                    .items_stretch()
                    .children(columns.into_iter().enumerate().map(|(index, column)| {
                        div()
                            .when(index > 0, |this| this.border_l_1().border_color(border))
                            .child(column)
                    })),
            )
            .children(self.note(cx).map(|note| {
                div()
                    .px_2p5()
                    .py_1p5()
                    .border_t_1()
                    .border_color(border)
                    .child(Label::new(note).size(LabelSize::XSmall).color(Color::Muted))
            }))
            .when_some(self.question.read(cx).hands_over, |this, what_follows| {
                this.child(self.render_hand_over(what_follows, cx))
            });
        // A menu is as large as any other, also when its button is zoomed out.
        WithRemSize::new(theme::theme_settings(cx).ui_font_size(cx)).child(menu)
    }
}
