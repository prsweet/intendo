//! A conversation with the manager of a project or one of its branches.

mod draft;
mod transcript;

#[cfg(test)]
mod tests;

use agent_hub_client::{AgentStatus, MessageId, Seat, is_command};
use agent_hub_store::ProjectAgents;
use editor::{
    Editor, EditorEvent,
    actions::{Backtab, MoveToEnd, Tab},
};
use gpui::{Entity, EventEmitter, FocusHandle, Focusable, ListSizingBehavior, Subscription, list};
use intendo_actions::editor::MoveUp;
use menu::Confirm;
use ui::{CommonAnimationExt as _, prelude::*};

use draft::{DeliveryEvent, Draft};
use transcript::Transcript;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AgentChatEvent {
    OpenTerminal,
    Stop,
}

pub struct AgentChat {
    project: Entity<ProjectAgents>,
    with: Seat,
    transcript: Transcript,
    editor: Entity<Editor>,
    draft: Entity<Draft>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<AgentChatEvent> for AgentChat {}

impl Focusable for AgentChat {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.editor.focus_handle(cx)
    }
}

impl AgentChat {
    /// The owner handles terminal and stop requests for this seat.
    pub fn new(
        project: Entity<ProjectAgents>,
        with: Seat,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let directory = project.read(cx).directory().to_owned();
        let draft = Draft::open(&directory, &with, cx);
        let editor = cx.new(|cx| {
            let mut editor = Editor::auto_height(2, 8, window, cx);
            let placeholder = match &with {
                Seat::ProjectManager => "Write to the project manager…",
                Seat::BranchManager { .. } => "Write to the branch manager…",
                Seat::Employee { .. } => "Write a message…",
            };
            editor.set_placeholder_text(placeholder, window, cx);
            let text = draft.read(cx).text.clone();
            if !text.is_empty() {
                editor.set_text(text, window, cx);
                editor.move_to_end(&MoveToEnd, window, cx);
            }
            editor
        });

        let subscriptions = vec![
            cx.observe(&project, |this, _, cx| {
                this.sync(cx);
                cx.notify();
            }),
            cx.subscribe(&editor, |this, editor, event: &EditorEvent, cx| {
                if matches!(event, EditorEvent::BufferEdited) {
                    let text = editor.read(cx).text(cx);
                    this.draft.update(cx, |draft, cx| draft.edit(text, cx));
                }
            }),
            cx.subscribe(&draft, |this, _, event: &DeliveryEvent, cx| {
                this.sync(cx);
                if matches!(event, DeliveryEvent::CommandSent) {
                    cx.emit(AgentChatEvent::OpenTerminal);
                }
            }),
            cx.observe_in(&draft, window, |this, draft, window, cx| {
                if this.editor.read(cx).text(cx) != draft.read(cx).text {
                    let text = draft.read(cx).text.clone();
                    this.set_input(text, window, cx);
                }
                cx.notify();
            }),
        ];
        let mut chat = Self {
            transcript: Transcript::new(cx),
            project,
            with,
            draft,
            editor,
            _subscriptions: subscriptions,
        };
        chat.sync(cx);
        chat
    }

    fn sync(&mut self, cx: &mut Context<Self>) {
        self.draft.update(cx, |draft, cx| {
            if let Some(state) = self.project.read(cx).state() {
                draft.seen(state);
            }
        });
        let project = self.project.read(cx);
        let name = project
            .agents()
            .iter()
            .find(|agent| agent.seat.as_ref() == Some(&self.with))
            .map(|agent| agent.name.as_str())
            .filter(|name| !name.is_empty())
            .unwrap_or(match self.with {
                Seat::ProjectManager => "Project manager",
                Seat::BranchManager { .. } => "Branch manager",
                Seat::Employee { .. } => "Agent",
            });
        let changes =
            self.transcript
                .sync(project.state(), &self.with, self.draft.read(cx), name, cx);
        self.transcript.apply(changes, cx);
    }

    fn set_input(&self, text: String, window: &mut Window, cx: &mut App) {
        self.editor.update(cx, |editor, cx| {
            editor.set_text(text, window, cx);
            editor.move_to_end(&MoveToEnd, window, cx);
        });
    }

    fn send(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.submit(None, window, cx);
    }

    fn choose(&mut self, id: MessageId, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        // A click can finish after a newer message has replaced the question.
        if let Some(choice) = self.transcript.choice(id, index) {
            self.submit(Some(choice), window, cx);
        }
    }

    fn submit(
        &mut self,
        choice: Option<SharedString>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let directory = self.project.read(cx).directory().to_owned();
        let last = self.transcript.last_id();
        self.draft.update(cx, |draft, cx| {
            draft.send(directory, self.with.clone(), last, choice, cx)
        });
        window.focus(&self.focus_handle(cx), cx);
    }

    fn recall(&mut self, _: &MoveUp, window: &mut Window, cx: &mut Context<Self>) {
        if self.editor.read(cx).is_empty(cx)
            && let Some(text) = self.transcript.last_sent(cx)
        {
            cx.stop_propagation();
            self.set_input(text.to_string(), window, cx);
        }
    }

    fn composer(&self, window: &Window, cx: &Context<Self>) -> Div {
        let colors = cx.theme().colors();
        let draft = self.draft.read(cx);
        let command = is_command(&draft.text);
        let working = self.project.read(cx).agents().iter().any(|agent| {
            agent.seat.as_ref() == Some(&self.with) && agent.status == AgentStatus::Working
        });
        let focused = self.editor.focus_handle(cx).is_focused(window);
        let border = if focused {
            colors.border_focused
        } else {
            colors.border
        };
        let hint = if command {
            "Opens beside the chat"
        } else if working {
            "Working"
        } else {
            "Type / for a CLI command"
        };
        v_flex()
            .w_full()
            .flex_shrink_0()
            .p_3()
            .gap_1p5()
            .when_some(draft.failure(), |this, reason| {
                this.child(
                    div().debug_selector(|| "chat-send-error".into()).child(
                        Label::new(reason.clone())
                            .size(LabelSize::Small)
                            .color(Color::Error),
                    ),
                )
            })
            .when(draft.has_next(), |this| {
                this.child(
                    h_flex()
                        .gap_1()
                        .flex_wrap()
                        .child(Label::new("Your next draft is saved.").size(LabelSize::Small))
                        .child(
                            Button::new("chat-recover-next", "Discard failed message")
                                .tab_index(0_isize)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.draft.update(cx, Draft::discard_failed);
                                })),
                        ),
                )
            })
            .child(
                v_flex()
                    .w_full()
                    .gap_2()
                    .p_2()
                    .rounded_lg()
                    .border_1()
                    .border_color(border)
                    .bg(colors.editor_background)
                    .child(
                        div()
                            .w_full()
                            .key_context("AgentChat")
                            .on_action(
                                cx.listener(|this, _: &Confirm, window, cx| this.send(window, cx)),
                            )
                            .capture_action(cx.listener(Self::recall))
                            .capture_action(|_: &Tab, window, cx| {
                                cx.stop_propagation();
                                window.focus_next(cx);
                            })
                            .capture_action(|_: &Backtab, window, cx| {
                                cx.stop_propagation();
                                window.focus_prev(cx);
                            })
                            .child(self.editor.clone()),
                    )
                    .child(
                        h_flex()
                            .w_full()
                            .gap_1p5()
                            .child(
                                Button::new("chat-terminal", "Terminal")
                                    .start_icon(Icon::new(IconName::Terminal).size(IconSize::Small))
                                    .tab_index(0_isize)
                                    .on_click(cx.listener(|_, _, _, cx| {
                                        cx.emit(AgentChatEvent::OpenTerminal)
                                    })),
                            )
                            .child(
                                h_flex()
                                    .flex_1()
                                    .min_w_0()
                                    .gap_1()
                                    .overflow_hidden()
                                    .when(working && !command, |this| {
                                        this.child(
                                            Icon::new(IconName::LoadCircle)
                                                .size(IconSize::Small)
                                                .color(Color::Accent)
                                                .with_rotate_animation(2),
                                        )
                                    })
                                    .child(
                                        Label::new(hint)
                                            .size(LabelSize::Small)
                                            .color(Color::Muted)
                                            .truncate(),
                                    ),
                            )
                            .when(working, |this| {
                                this.child(
                                    div().debug_selector(|| "chat-stop".into()).child(
                                        Button::new("chat-stop", "Stop")
                                            .tab_index(0_isize)
                                            .on_click(cx.listener(|_, _, _, cx| {
                                                cx.emit(AgentChatEvent::Stop)
                                            })),
                                    ),
                                )
                            })
                            .child(
                                Button::new(
                                    "chat-send",
                                    if command {
                                        "Run in terminal"
                                    } else if working {
                                        "Queue"
                                    } else {
                                        "Send"
                                    },
                                )
                                .style(ButtonStyle::Filled)
                                .disabled(draft.text.trim().is_empty() || draft.sending().is_some())
                                .tab_index(0_isize)
                                .on_click(cx.listener(|this, _, window, cx| this.send(window, cx))),
                            ),
                    ),
            )
    }
}

impl Render for AgentChat {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let messages = list(
            self.transcript.list.clone(),
            cx.processor(|this, index, window, cx| this.transcript.render_row(index, window, cx)),
        )
        .with_sizing_behavior(ListSizingBehavior::Auto)
        .w_full()
        .flex_1()
        .min_h_0();
        v_flex()
            .size_full()
            .min_w_0()
            .min_h_0()
            .overflow_hidden()
            .child(messages)
            .child(self.composer(window, cx))
    }
}
