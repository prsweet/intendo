mod row;
#[cfg(test)]
mod tests;

use chrono::Local;
use gpui::{FocusHandle, ScrollHandle, Stateful};
use ui::{Tooltip, prelude::*};
use workspace::dock::Panel;

use self::row::{Action as RowAction, Row};
use super::{AgentPanel, Page, attention::Answer};

gpui::actions!(
    agent,
    [
        /// Focus the list of work waiting for you.
        FocusWaitingList,
    ]
);

const VISIBLE_ROWS: usize = 3;

pub(super) struct WaitingList {
    pub(super) folded: bool,
    shows_all: bool,
    details: Option<SharedString>,
    heading: FocusHandle,
    scroll: ScrollHandle,
}

impl WaitingList {
    pub(super) fn new(cx: &App) -> Self {
        Self {
            folded: false,
            shows_all: false,
            details: None,
            heading: cx.focus_handle().tab_index(0).tab_stop(true),
            scroll: ScrollHandle::default(),
        }
    }

    pub(super) fn reset(&mut self) {
        self.shows_all = false;
        self.details = None;
        self.scroll = ScrollHandle::default();
    }
}

impl AgentPanel {
    pub(super) fn show_waiting(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self
            .herdr
            .project_state(cx)
            .is_none_or(|project| project.waiting().is_empty())
        {
            self.activation_focus_handle(cx).focus(window, cx);
            return;
        }
        let list = &mut self.herdr.waiting_list;
        list.scroll.scroll_to_item(0);
        list.heading.focus(window, cx);
        if list.folded {
            list.folded = false;
            self.serialize(cx);
        }
        cx.notify();
    }

    pub(super) fn with_waiting_list(&self, panel: Div, cx: &mut Context<Self>) -> Div {
        let Some(project) = self.herdr.project_state(cx) else {
            return panel;
        };
        let waiting = project.waiting();
        let count = waiting.len();
        let Some(first) = waiting.first() else {
            return panel;
        };
        let list = &self.herdr.waiting_list;
        let more = count.saturating_sub(VISIBLE_ROWS);
        let heading = h_flex()
            .px_2()
            .py_1()
            .gap_2()
            .flex_none()
            .child(
                div().debug_selector(|| "fold-waiting".into()).child(
                    Button::new("fold-waiting", format!("Waiting for you · {count}"))
                        .track_focus(&list.heading)
                        .label_size(LabelSize::Small)
                        .color(Color::Warning)
                        .start_icon(
                            Icon::new(IconName::Warning)
                                .size(IconSize::Small)
                                .color(Color::Warning),
                        )
                        .end_icon(
                            Icon::new(if list.folded {
                                IconName::ChevronUp
                            } else {
                                IconName::ChevronDown
                            })
                            .size(IconSize::XSmall),
                        )
                        .tooltip(Tooltip::text(if list.folded {
                            "Show requests"
                        } else {
                            "Collapse requests"
                        }))
                        .on_click(cx.listener(|this, _, window, cx| {
                            let list = &mut this.herdr.waiting_list;
                            list.folded = !list.folded;
                            this.serialize(cx);
                            this.activation_focus_handle(cx).focus(window, cx);
                            cx.notify();
                        })),
                ),
            )
            .child(
                div().min_w_0().flex_1().child(
                    Label::new(if list.folded {
                        let first = Row::describe(project, *first);
                        format!("{} · {}", first.who, first.what)
                    } else {
                        "Oldest first".to_owned()
                    })
                    .size(LabelSize::Small)
                    .color(Color::Muted)
                    .single_line()
                    .truncate(),
                ),
            )
            .when(!list.folded && more > 0, |heading| {
                let label = if list.shows_all {
                    "Show fewer".to_owned()
                } else {
                    format!("{more} more")
                };
                heading.child(
                    div().debug_selector(|| "more-waiting".into()).child(
                        Button::new("more-waiting", label)
                            .tab_index(0_isize)
                            .label_size(LabelSize::Small)
                            .on_click(cx.listener(|this, event: &gpui::ClickEvent, window, cx| {
                                let list = &mut this.herdr.waiting_list;
                                list.shows_all = !list.shows_all;
                                if !list.shows_all {
                                    list.scroll.scroll_to_item(0);
                                }
                                if !event.is_keyboard() {
                                    this.activation_focus_handle(cx).focus(window, cx);
                                }
                                cx.notify();
                            })),
                    ),
                )
            });
        let mut strip = v_flex()
            .id("waiting-list")
            .tab_group()
            .debug_selector(|| "waiting-list".into())
            .flex_none()
            .max_h(gpui::relative(1. / 3.))
            .overflow_hidden()
            .bg(cx.theme().colors().panel_background)
            .border_t_1()
            .border_color(cx.theme().colors().border)
            .on_action(cx.listener(|this, _: &menu::Cancel, window, cx| {
                this.activation_focus_handle(cx).focus(window, cx);
            }))
            .child(heading);
        if !list.folded {
            let limit = if list.shows_all { count } else { VISIBLE_ROWS };
            let mut handles = Vec::new();
            let rows = waiting
                .into_iter()
                .take(limit)
                .enumerate()
                .map(|(index, item)| {
                    let handle = cx.focus_handle();
                    let row = Row::describe(project, item);
                    let view = self.render_waiting_row(row, index, cx).track_focus(&handle);
                    handles.push(handle);
                    view
                })
                .collect::<Vec<_>>();
            strip = strip.child(
                v_flex()
                    .id("waiting-rows")
                    .min_h_0()
                    .overflow_y_scroll()
                    .track_scroll(&list.scroll)
                    .children(rows),
            );
            // A tab stop can be outside the visible third of the window.
            let scroll = list.scroll.clone();
            let reveal = move |window: &Window, cx: &App| {
                if let Some(index) = handles
                    .iter()
                    .position(|handle| handle.contains_focused(window, cx))
                {
                    scroll.scroll_to_item(index);
                }
            };
            strip = strip
                .capture_action({
                    let reveal = reveal.clone();
                    move |_: &menu::SelectNext, window, cx| {
                        cx.stop_propagation();
                        window.focus_next(cx);
                        reveal(window, cx);
                    }
                })
                .capture_action(move |_: &menu::SelectPrevious, window, cx| {
                    cx.stop_propagation();
                    window.focus_prev(cx);
                    reveal(window, cx);
                })
                .on_action(cx.listener(|this, _: &menu::SelectFirst, _, cx| {
                    let scroll = &this.herdr.waiting_list.scroll;
                    let mut offset = scroll.offset();
                    offset.y += scroll.bounds().size.height;
                    scroll.set_offset(offset);
                    cx.notify();
                }))
                .on_action(cx.listener(|this, _: &menu::SelectLast, _, cx| {
                    let scroll = &this.herdr.waiting_list.scroll;
                    let mut offset = scroll.offset();
                    offset.y -= scroll.bounds().size.height;
                    scroll.set_offset(offset);
                    cx.notify();
                }));
        }
        panel
            .on_action(
                cx.listener(|this, _: &FocusWaitingList, window, cx| this.show_waiting(window, cx)),
            )
            .debug_selector(|| "work-overview".into())
            .child(strip)
    }

    fn render_waiting_row(&self, row: Row, index: usize, cx: &Context<Self>) -> Stateful<Div> {
        let key = SharedString::from(row.action.key());
        let expanded = self.herdr.waiting_list.details.as_ref() == Some(&key);
        let answer = match &row.action {
            RowAction::Permission { id, .. } => self.herdr.attention.answer(*id),
            RowAction::Point(id) => self.herdr.attention.point_answer(*id),
            _ => None,
        };
        let sending = matches!(answer, Some(Answer::OnItsWay));
        let detail = match &row.action {
            RowAction::Permission { detail, .. } if !detail.is_empty() => Some(detail.clone()),
            RowAction::File(path) => Some(format!("{}\n{}", path.display(), row.what)),
            RowAction::Question(_) => Some(row.what.clone()),
            _ => None,
        };
        let mut buttons = h_flex().flex_none().gap_1();
        if detail.is_some() {
            let key = key.clone();
            buttons = buttons.child(
                Button::new("details", if expanded { "Hide details" } else { "Details" })
                    .tab_index(0_isize)
                    .label_size(LabelSize::Small)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let list = &mut this.herdr.waiting_list;
                        list.details = (!expanded).then(|| key.clone());
                        list.scroll.scroll_to_top_of_item(index);
                        cx.notify();
                    })),
            );
        }
        let button = |label: String| {
            Button::new("open", label)
                .tab_index(0_isize)
                .label_size(LabelSize::Small)
                .style(ButtonStyle::Outlined)
        };
        let open_terminal = |address: &str, name: &str| {
            let address = address.to_owned();
            button(row::terminal_label(name)).on_click(cx.listener(move |this, _, window, cx| {
                this.show_waiting_terminal(&address, window, cx);
            }))
        };
        buttons = match &row.action {
            RowAction::Plan(plan) => {
                let plan = *plan;
                buttons.child(button("View map".into()).on_click(cx.listener(
                    move |this, _, window, cx| {
                        if !this.open_plan(plan, None, window, cx) {
                            this.activation_focus_handle(cx).focus(window, cx);
                        }
                    },
                )))
            }
            RowAction::Branch(plan, branch) => {
                let plan = *plan;
                let branch = branch.clone();
                buttons.child(div().debug_selector(|| "view-changes".into()).child(
                    button("View changes".into()).on_click(cx.listener(
                        move |this, _, window, cx| {
                            this.restore_branch_tiles(&Page::Branch(plan, branch.clone()));
                            this.show_branch(plan, &branch, window, cx);
                            if this.shows_pinned_manager()
                                && let Some(manager) = this.manager_terminal(cx)
                            {
                                this.activate_terminal(manager, true, window, cx);
                            }
                        },
                    )),
                ))
            }
            RowAction::Terminal(address) | RowAction::Question(address) => {
                buttons.child(open_terminal(address, &row.who))
            }
            RowAction::File(path) => {
                let path = path.clone();
                buttons.child(button("Open file".into()).on_click(cx.listener(
                    move |this, _, window, cx| {
                        this.open_file(path.clone(), window, cx);
                    },
                )))
            }
            RowAction::Permission {
                id, allow_label, ..
            } => {
                let id = *id;
                buttons
                    .when(sending, |buttons| {
                        buttons.child(
                            Label::new("Sending…")
                                .size(LabelSize::Small)
                                .color(Color::Muted),
                        )
                    })
                    .children(
                        [("Deny", false), (*allow_label, true)].map(|(label, allow)| {
                            div().debug_selector(move || format!("{label}-{id}")).child(
                                Button::new(label, label)
                                    .tab_index(0_isize)
                                    .label_size(LabelSize::Small)
                                    .style(ButtonStyle::Outlined)
                                    .disabled(sending)
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.answer_permission(id, allow, cx);
                                        this.activation_focus_handle(cx).focus(window, cx);
                                    })),
                            )
                        }),
                    )
            }
            RowAction::Point(id) => {
                let id = *id;
                let manager = self
                    .herdr
                    .project_state(cx)
                    .and_then(|state| state.project_manager());
                buttons
                    .children(manager.map(|manager| open_terminal(&manager.address, &manager.name)))
                    .child(
                        div()
                            .debug_selector(move || format!("done-point-{}", id.0))
                            .child(
                                Button::new("done", if sending { "Closing…" } else { "Done" })
                                    .tab_index(0_isize)
                                    .label_size(LabelSize::Small)
                                    .style(ButtonStyle::Outlined)
                                    .disabled(sending)
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.close_point(id, cx);
                                        this.activation_focus_handle(cx).focus(window, cx);
                                    })),
                            ),
                    )
            }
        };

        let summary = format!("{} · {}", row.who, row.what);
        let selector = format!("waiting-{key}");
        v_flex()
            .id(key)
            .debug_selector(move || selector)
            .flex_none()
            .px_3()
            .py_1()
            .gap_1()
            .border_t_1()
            .border_color(cx.theme().colors().border_variant)
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        h_flex()
                            .id("subject")
                            .flex_1()
                            .min_w_0()
                            .gap_2()
                            .tooltip(Tooltip::text(summary))
                            .child(
                                div().max_w(gpui::relative(0.35)).child(
                                    Label::new(row.who)
                                        .size(LabelSize::Small)
                                        .weight(gpui::FontWeight::SEMIBOLD)
                                        .single_line()
                                        .truncate(),
                                ),
                            )
                            .child(
                                div().flex_1().min_w_0().child(
                                    Label::new(row.what)
                                        .size(LabelSize::Small)
                                        .single_line()
                                        .truncate(),
                                ),
                            ),
                    )
                    .children(row.since.map(|time| {
                        let time = time.with_timezone(&Local);
                        let format = if time.date_naive() == Local::now().date_naive() {
                            "%H:%M"
                        } else {
                            "%d %b %H:%M"
                        };
                        Label::new(time.format(format).to_string())
                            .size(LabelSize::Small)
                            .color(Color::Muted)
                    }))
                    .child(buttons),
            )
            .when(expanded, |view| {
                view.children(detail.map(|text| {
                    div()
                        .debug_selector(|| "waiting-detail".into())
                        .text_ui_sm(cx)
                        .when(matches!(row.action, RowAction::Permission { .. }), |view| {
                            view.font_buffer(cx)
                        })
                        .child(text)
                }))
            })
            .when_some(answer, |view, answer| match answer {
                Answer::Failed(error) => view.child(
                    div()
                        .debug_selector(|| "waiting-error".into())
                        .text_ui_sm(cx)
                        .text_color(cx.theme().status().error)
                        .child(error.clone()),
                ),
                Answer::OnItsWay => view,
            })
    }
}
