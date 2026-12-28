//! What goes on only when the user does something: a card for each, at the bottom of
//! every view, so that nobody has to be looked for.

use std::collections::BTreeMap;

use agent_hub_client::{
    Agent, AgentStatus, AnswerPermission, FileProblem, Need, OpenPoints, PointId, PointState,
    UserPoints,
};

use super::*;

/// More are a click away. The agents stay what the window is about.
const MOST_CARDS: usize = 3;

#[derive(Default)]
pub(super) struct Attention {
    shows_all: bool,
    /// How far the user's answers are, by the number of the permission.
    answers: HashMap<u64, Answer>,
    closing: BTreeMap<PointId, Answer>,
}

pub(super) enum Answer {
    OnItsWay,
    Failed(SharedString),
}

#[derive(Debug, PartialEq)]
enum Card {
    Agent(Agent),
    File(FileProblem),
}

/// Agents before files, and whoever has waited longest first. `since` says when an
/// agent began to wait.
fn cards(project: &ProjectState, since: impl Fn(&str) -> Option<u64>) -> Vec<Card> {
    let waiting = project
        .agents
        .iter()
        .filter(|agent| agent.status.needs_user())
        .sorted_by_key(|agent| since(&agent.address).unwrap_or(u64::MAX));
    let agents = waiting.cloned().map(Card::Agent);
    let files = project.problems.iter().cloned().map(Card::File);
    agents.chain(files).collect()
}

impl Attention {
    pub(super) fn answer(&self, id: u64) -> Option<&Answer> {
        self.answers.get(&id)
    }

    pub(super) fn point_answer(&self, id: PointId) -> Option<&Answer> {
        self.closing.get(&id)
    }

    pub(super) fn forget_answered(&mut self, project: &ProjectState) {
        let agents = project.agents.iter();
        let asked = agents
            .filter_map(|agent| match &agent.status {
                AgentStatus::NeedsUser(Need::Permission(permission)) => Some(permission.id),
                _ => None,
            })
            .collect::<HashSet<_>>();
        self.answers.retain(|id, _| asked.contains(id));
        self.closing.retain(|id, _| {
            project
                .points
                .iter()
                .any(|point| point.id == *id && matches!(point.state, PointState::Open { .. }))
        });
    }
}

impl AgentPanel {
    pub(super) fn close_point(&mut self, id: PointId, cx: &mut Context<Self>) {
        let Some(project) = &self.herdr.project else {
            return;
        };
        if matches!(
            self.herdr.attention.point_answer(id),
            Some(Answer::OnItsWay)
        ) {
            return;
        }
        let close = UserPoints {
            directory: project.agents.read(cx).directory().to_path_buf(),
            action: OpenPoints::Close {
                id,
                result: "Done by the user".into(),
                users_words: None,
            },
        };
        self.herdr.attention.closing.insert(id, Answer::OnItsWay);
        let answered = agent_hub_store::call(close, cx);
        cx.spawn(async move |this, cx| {
            if let Err(error) = answered.await {
                this.update(cx, |this, cx| {
                    // The point may have closed in the chat or the user changed projects.
                    if let Some(answer) = this.herdr.attention.closing.get_mut(&id) {
                        *answer = Answer::Failed(format!("{error:#}").into());
                        cx.notify();
                    }
                })?;
            }
            anyhow::Ok(())
        })
        .detach_and_log_err(cx);
        cx.notify();
    }

    pub(super) fn answer_permission(&mut self, id: u64, allow: bool, cx: &mut Context<Self>) {
        self.herdr.attention.answers.insert(id, Answer::OnItsWay);
        let answered = agent_hub_store::call(AnswerPermission { id, allow }, cx);
        cx.spawn(async move |this, cx| {
            // Its card goes when the hub says that the agent goes on.
            if let Err(error) = answered.await {
                this.update(cx, |this, cx| {
                    let failed = Answer::Failed(format!("{error:#}").into());
                    this.herdr.attention.answers.insert(id, failed);
                    cx.notify();
                })?;
            }
            anyhow::Ok(())
        })
        .detach_and_log_err(cx);
        cx.notify();
    }

    /// `None` if nothing needs the user.
    pub(super) fn render_attention(
        &self,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        let project = self.herdr.project_state(cx)?;
        let since = |address: &str| {
            let terminals = HcTerminals::try_global(cx)?.read(cx);
            let mut records = terminals.records();
            records.find(|record| record.address == address)?.status_ms
        };
        let cards = cards(project, since);
        if cards.is_empty() {
            return None;
        }
        let more = cards.len().saturating_sub(MOST_CARDS);
        let shows_all = self.herdr.attention.shows_all;
        let shown = if shows_all { cards.len() } else { MOST_CARDS };
        let rows = cards
            .iter()
            .take(shown)
            .enumerate()
            .map(|(index, card)| match card {
                Card::Agent(agent) => self.render_agent_card(index, agent, cx),
                Card::File(file) => self.render_file_card(index, file, cx),
            })
            .collect::<Vec<_>>();
        let label = match shows_all {
            true => "Show fewer".to_owned(),
            false => format!("{more} more"),
        };
        let colors = cx.theme().colors();
        Some(
            v_flex()
                .id("attention")
                .flex_none()
                .max_h_1_2()
                .overflow_y_scroll()
                .border_t_1()
                .border_color(cx.theme().status().warning.opacity(0.35))
                .bg(colors
                    .panel_background
                    .blend(cx.theme().status().warning.opacity(0.06)))
                .children(rows)
                .when(more > 0, |this| {
                    this.child(
                        h_flex().px_2().py_1().child(
                            Button::new("more-cards", label)
                                .tab_index(0_isize)
                                .label_size(LabelSize::Small)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    let shows_all = &mut this.herdr.attention.shows_all;
                                    *shows_all = !*shows_all;
                                    cx.notify();
                                })),
                        ),
                    )
                }),
        )
    }

    fn render_agent_card(&self, index: usize, agent: &Agent, cx: &mut Context<Self>) -> Div {
        let need = agent_hub_store::need_in_words(agent).unwrap_or_default();
        let place = agent.seat.as_ref().and_then(|seat| match seat {
            agent_hub_client::Seat::ProjectManager => None,
            agent_hub_client::Seat::BranchManager { plan, branch }
            | agent_hub_client::Seat::Employee { plan, branch, .. } => {
                Some(self.branch(*plan, branch, cx)?.title.clone())
            }
        });
        let permission = match &agent.status {
            AgentStatus::NeedsUser(Need::Permission(permission)) => Some(permission),
            _ => None,
        };
        let go_label = match &agent.status {
            AgentStatus::NeedsUser(Need::Answer { .. }) => "Answer",
            _ => "Look",
        };
        let address = agent.address.clone();
        let go = Button::new(("go", index), go_label)
            .tab_index(0_isize)
            .label_size(LabelSize::Small)
            .style(ButtonStyle::Tinted(ui::TintColor::Warning))
            .end_icon(Icon::new(IconName::ArrowRight).size(IconSize::XSmall))
            .on_click(cx.listener(move |this, _, window, cx| {
                this.show_agent(&address, window, cx);
            }));
        let answer = permission.and_then(|asked| self.herdr.attention.answer(asked.id));
        let is_on_its_way = matches!(answer, Some(Answer::OnItsWay));
        let error = match answer {
            Some(Answer::Failed(error)) => Some(error.clone()),
            Some(Answer::OnItsWay) | None => None,
        };
        let buttons =
            permission.map(|asked| {
                [("Deny", false), ("Allow", true)].map(|(label, allow)| {
                    let id = asked.id;
                    div().debug_selector(move || format!("{label}-{id}")).child(
                        Button::new((label, index), label)
                            .tab_index(0_isize)
                            .label_size(LabelSize::Small)
                            .style(ButtonStyle::Outlined)
                            .disabled(is_on_its_way)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.answer_permission(id, allow, cx)
                            })),
                    )
                })
            });
        let detail = permission.map(|asked| asked.detail.clone());
        let selector = format!("card-{}", agent.address);
        render_card(
            index,
            format!("{} {need}", agent.name),
            place,
            detail,
            error,
            cx,
        )
        .debug_selector(move || selector)
        .child(
            h_flex()
                .flex_none()
                .gap_1()
                .child(
                    div()
                        .debug_selector(move || format!("go-{index}"))
                        .child(go),
                )
                .children(buttons.into_iter().flatten()),
        )
    }

    fn render_file_card(&self, index: usize, file: &FileProblem, cx: &mut Context<Self>) -> Div {
        let path = file.path.clone();
        let name = file.path.file_name().unwrap_or(file.path.as_os_str());
        let subject = format!("{} can't be read as it is", name.to_string_lossy());
        render_card(index, subject, None, Some(file.problem.clone()), None, cx).child(
            div()
                .flex_none()
                .debug_selector(move || format!("go-{index}"))
                .child(
                    Button::new(("go", index), "Open file")
                        .tab_index(0_isize)
                        .label_size(LabelSize::Small)
                        .style(ButtonStyle::Outlined)
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.open_file(path.clone(), window, cx)
                        })),
                ),
        )
    }
}

fn render_card(
    index: usize,
    subject: String,
    place: Option<String>,
    detail: Option<String>,
    error: Option<SharedString>,
    cx: &App,
) -> Div {
    let colors = cx.theme().colors();
    h_flex()
        .w_full()
        .px_2()
        .py_1p5()
        .gap_2()
        .items_start()
        .when(index > 0, |this| {
            this.border_t_1().border_color(colors.border_variant)
        })
        .child(
            div().flex_none().pt_0p5().child(
                Icon::new(IconName::Warning)
                    .size(IconSize::Small)
                    .color(Color::Warning),
            ),
        )
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .gap_0p5()
                .text_ui_sm(cx)
                .child(
                    h_flex()
                        .gap_2()
                        .items_start()
                        .child(div().min_w_0().child(subject))
                        .children(place.map(|place| {
                            Label::new(place)
                                .size(LabelSize::Small)
                                .color(Color::Muted)
                                .truncate()
                        })),
                )
                .children(detail.filter(|it| !it.is_empty()).map(|detail| {
                    // In full: what is cut off could be what matters.
                    div()
                        .id(("card-detail", index))
                        .max_h_32()
                        .overflow_y_scroll()
                        .font_buffer(cx)
                        .text_color(colors.text_muted)
                        .child(detail)
                }))
                .children(
                    error.map(|error| Label::new(error).size(LabelSize::Small).color(Color::Error)),
                ),
        )
}

#[cfg(test)]
mod tests {
    use agent_hub_client::Permission;
    use gpui::{Modifiers, TestAppContext};

    use super::{super::test_project::*, *};

    fn needs(address: &str, need: Need) -> Agent {
        Agent {
            address: address.into(),
            name: address.into(),
            status: AgentStatus::NeedsUser(need),
            ..Agent::default()
        }
    }

    #[test]
    fn whoever_waits_longest_is_first_and_files_are_last() {
        let project = ProjectState {
            agents: vec![
                needs("unknown", Need::Start),
                needs("late", Need::Screen),
                Agent::default(),
                needs("early", Need::Unfinished),
            ],
            problems: vec![FileProblem {
                path: "agents/worker/agent.md".into(),
                problem: "`cli` is missing".into(),
            }],
            ..ProjectState::default()
        };
        let since = |address: &str| match address {
            "early" => Some(1),
            "late" => Some(2),
            _ => None,
        };
        let names = cards(&project, since)
            .iter()
            .map(|card| match card {
                Card::Agent(agent) => agent.name.clone(),
                Card::File(file) => file.path.display().to_string(),
            })
            .collect::<Vec<_>>();
        assert_eq!(
            names,
            ["early", "late", "unknown", "agents/worker/agent.md"]
        );
    }

    #[gpui::test]
    async fn a_permission_is_answered_where_it_is_asked(cx: &mut TestAppContext) {
        let (test, mut cx) = TestPanel::open(cx).await;
        let permission = Need::Permission(Permission {
            id: 7,
            tool: "Bash".into(),
            detail: "cargo test --workspace".into(),
        });
        let mut state = ProjectState {
            connected: true,
            agents: vec![needs("t9", permission)],
            ..ProjectState::default()
        };
        test.set(state.clone(), &mut cx);
        let allow = cx.debug_bounds("Allow-7").unwrap();
        cx.simulate_click(allow.center(), Modifiers::none());
        cx.run_until_parked();
        test.panel.read_with(&cx, |panel, _| {
            let answers = &panel.herdr.attention.answers;
            assert!(
                matches!(answers.get(&7), Some(Answer::Failed(error)) if error.contains("hc socket")),
                "why it did not work is on the card"
            );
        });

        state.agents[0].status = AgentStatus::Working;
        test.set(state, &mut cx);
        assert!(cx.debug_bounds("Allow-7").is_none());
        test.panel.read_with(&cx, |panel, _| {
            assert!(panel.herdr.attention.answers.is_empty());
        });
    }

    #[gpui::test]
    async fn at_most_three_cards_until_the_user_wants_more(cx: &mut TestAppContext) {
        let (test, mut cx) = TestPanel::open(cx).await;
        let mut agents = ["t1", "t2", "t3", "t4", "t5"]
            .map(|address| needs(address, Need::Screen))
            .to_vec();
        agents[0].address = test.run_agent("t1", &mut cx).address;
        test.set(
            ProjectState {
                connected: true,
                agents,
                ..ProjectState::default()
            },
            &mut cx,
        );
        assert!(cx.debug_bounds("card-t3").is_some());
        assert!(cx.debug_bounds("card-t4").is_none());
        test.panel.update(&mut cx, |panel, cx| {
            panel.herdr.attention.shows_all = true;
            cx.notify();
        });
        cx.run_until_parked();
        assert!(cx.debug_bounds("card-t5").is_some());

        let look = cx.debug_bounds("go-0").unwrap();
        cx.simulate_click(look.center(), Modifiers::none());
        cx.run_until_parked();
        assert_eq!(test.place(&cx), Place::Page(Page::Own));
        let terminal_id = test.terminal("t1", &cx);
        test.panel.read_with(&cx, |panel, _| {
            assert_eq!(panel.active_terminal_id(), Some(terminal_id));
        });
    }
}
