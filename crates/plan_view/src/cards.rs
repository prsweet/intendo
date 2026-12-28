use std::rc::Rc;

use agent_hub_client::{
    AgentChoice, BranchState, NewAgent, PlanState, Role, Standing, StepKind, StepState, now_ms,
};
use agent_picker::{AgentOptions, AgentPicker};
use gpui::{AnyElement, ClickEvent, Div, MouseButton, MouseDownEvent, Stateful};
use ui::{Tooltip, prelude::*};

use crate::layout::Spot;
use crate::tree::{Mark, Place, TreeBranch, TreeStep};
use crate::usage::Tokens;
use crate::words::{
    GOES_ON_NOW, LED_LATER, NOT_ITS_OWN, branch_line, branch_name, starts_from, step_line,
    step_name, waits_for,
};
use crate::{PlanView, PlanViewEvent, StandingIcon, standing_label_color};

const TITLE_LINE: f32 = 18.;

/// What the cards of one frame have in common.
pub(crate) struct CardStyle {
    unsaved: Vec<NewAgent>,
    options: Rc<AgentOptions>,
    awaits_decision: bool,
    /// Whether the user can still say who does what.
    can_choose: bool,
    overview_text: Option<Rems>,
}

/// What the user can do about who does something.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Changing {
    Nothing,
    Chooses,
    /// It has begun, and somebody else goes on with it, as this says.
    HandsOver(&'static str),
}

/// The first line of a card.
struct Top<'a> {
    icon: Option<AnyElement>,
    name: String,
    mark: Mark,
    /// Of what the card is in. What is said there is not said again.
    mark_around: Mark,
    /// Why somebody else than the project manager added it.
    why_later: Option<&'a str>,
    tokens: Option<Tokens>,
}

impl CardStyle {
    pub(crate) fn new(view: &PlanView) -> Self {
        let proposal = view.proposal();
        let plan = view.tree.as_ref().map(|tree| &tree.plan);
        Self {
            unsaved: view.edits().new_agents(proposal.unwrap_or_default()),
            options: view.options.clone(),
            awaits_decision: proposal.is_some(),
            can_choose: plan
                .is_some_and(|plan| matches!(plan.state, PlanState::Proposed | PlanState::Running)),
            overview_text: view.chart.overview_text(),
        }
    }

    /// `goes_on`: what it means for whoever does it now, if it has begun.
    fn changing(&self, can_choose: bool, goes_on: Option<&'static str>) -> Changing {
        match goes_on {
            _ if !self.can_choose || !can_choose => Changing::Nothing,
            Some(goes_on) if !self.awaits_decision => Changing::HandsOver(goes_on),
            _ => Changing::Chooses,
        }
    }
}

impl PlanView {
    pub(crate) fn render_card(
        &self,
        spot: &Spot,
        style: &CardStyle,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if let Some(size) = style.overview_text {
            return self.render_overview_card(spot, size, style, cx);
        }
        let card = match spot {
            Spot::ProjectManager => self.render_manager_card(cx),
            Spot::At(place) => match self.find(place) {
                Some((branch, Some(step))) => {
                    Some(self.render_step_card(place, branch, step, style, cx))
                }
                Some((branch, None)) => Some(self.render_branch_card(place, branch, style, cx)),
                None => None,
            },
            Spot::ToBePlanned(place) => self.render_to_be_planned(place, cx),
        };
        card.unwrap_or_else(|| gpui::Empty.into_any_element())
    }

    /// Only what it is and how it stands.
    fn render_overview_card(
        &self,
        spot: &Spot,
        size: Rems,
        style: &CardStyle,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (title, standing, mark, place) = match spot {
            Spot::ProjectManager => {
                let needs_you = self.tree.as_ref().is_some_and(|tree| tree.by_needs_you);
                let standing = needs_you.then_some(Standing::NeedsYou);
                ("Project manager".into(), standing, Mark::Same, None)
            }
            Spot::At(place) => {
                let Some((branch, step)) = self.find(place) else {
                    return gpui::Empty.into_any_element();
                };
                let (title, standing, mark) = match step {
                    Some(step) => (&step.step.draft.title, step.standing, step.mark),
                    None => (&branch.branch.title, branch.standing, branch.mark),
                };
                // Everything waits before it is approved.
                let is_telling = !(style.awaits_decision && standing == Standing::Waiting);
                let standing = (is_telling && mark != Mark::Gone).then_some(standing);
                (
                    SharedString::from(title.clone()),
                    standing,
                    mark,
                    Some(place),
                )
            }
            Spot::ToBePlanned(_) => return placeholder(cx).into_any_element(),
        };
        let color = mark_word(mark).map_or(Color::Default, |(_, color)| color);
        let card = self
            .card(spot.clone(), mark, cx)
            .justify_center()
            .child(
                h_flex()
                    .gap_1p5()
                    .children(standing.map(|standing| {
                        div()
                            .flex_shrink_0()
                            .child(StandingIcon::new(standing).size(IconSize::Custom(size)))
                    }))
                    .child(
                        div().min_w_0().flex_1().line_clamp(2).child(
                            Label::new(title.clone())
                                .size(LabelSize::Custom(size))
                                .line_height_style(LineHeightStyle::UiLabel)
                                .color(color)
                                .when(mark == Mark::Gone, |this| this.strikethrough()),
                        ),
                    ),
            )
            .tooltip(Tooltip::text(title));
        match place {
            Some(place) => card.on_click(self.opens(place, cx)),
            None => card,
        }
        .into_any_element()
    }

    fn render_manager_card(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let tree = self.tree.as_ref()?;
        let address = tree.plan.by.address.clone();
        let tokens = self.tokens_of(&Spot::ProjectManager);
        Some(
            self.card(Spot::ProjectManager, Mark::Same, cx)
                .justify_center()
                .child(
                    h_flex()
                        .gap_1p5()
                        .when(tree.by_needs_you, |this| {
                            this.child(StandingIcon::new(Standing::NeedsYou))
                        })
                        .when(!tree.by_needs_you, |this| {
                            this.child(
                                Icon::new(IconName::ListTree)
                                    .size(IconSize::Small)
                                    .color(Color::Muted),
                            )
                        })
                        .child(
                            div().flex_1().min_w_0().child(
                                Label::new("Project manager")
                                    .size(LabelSize::Small)
                                    .weight(gpui::FontWeight::SEMIBOLD)
                                    .truncate(),
                            ),
                        )
                        .children(tokens.map(tokens_label)),
                )
                .when_some(address, |this, address| {
                    this.on_click(cx.listener(move |this, _, window, cx| {
                        this.select(Spot::ProjectManager, window, cx);
                        cx.emit(PlanViewEvent::OpenAgent {
                            address: address.clone(),
                        });
                    }))
                })
                .into_any_element(),
        )
    }

    fn render_branch_card(
        &self,
        place: &Place,
        branch: &TreeBranch,
        style: &CardStyle,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let is_quiet = branch.mark == Mark::Gone
            || (style.awaits_decision && branch.standing == Standing::Waiting);
        let line = match &self.tree {
            _ if branch.mark == Mark::Gone => String::new(),
            // The card beside it says so.
            _ if branch.standing == Standing::Working && branch.is_to_be_planned() => String::new(),
            Some(tree) if !is_quiet => self
                .held_back(branch, now_ms())
                .unwrap_or_else(|| branch_line(branch, tree)),
            Some(tree) => waits_for(branch, tree)
                .or_else(|| starts_from(&branch.branch.from))
                .unwrap_or_default(),
            None => String::new(),
        };
        let manager = branch.branch.manager.as_ref().map(|manager| {
            let goes_on = match branch.branch.state {
                BranchState::Waiting => None,
                BranchState::Ready { .. } => Some(LED_LATER),
                _ => Some(GOES_ON_NOW),
            };
            let changing = style.changing(branch.can_choose(), goes_on);
            let role = Role::BranchManager;
            h_flex()
                .h_5()
                .min_w_0()
                .gap_1p5()
                .child(div().flex_shrink_0().child(small("Led by")))
                .child(self.render_agent(place, &manager.choice, role, changing, style, cx))
        });
        let spot = Spot::At(place.clone());
        let top = Top {
            icon: (!is_quiet).then(|| StandingIcon::new(branch.standing).into_any_element()),
            name: branch_name(branch),
            mark: branch.mark,
            mark_around: Mark::Same,
            why_later: None,
            tokens: self.tokens_of(&spot),
        };
        if self.layout.stacked {
            let title = SharedString::from(branch.branch.title.clone());
            return self
                .card(spot, branch.mark, cx)
                .justify_center()
                .bg(cx.theme().colors().panel_background)
                .child(
                    h_flex()
                        .gap_2()
                        .child(top.icon.unwrap_or_else(|| {
                            Icon::new(IconName::GitBranch)
                                .size(IconSize::Small)
                                .color(Color::Muted)
                                .into_any_element()
                        }))
                        .child(small(top.name))
                        .children(mark_label(top.mark))
                        .child(
                            div()
                                .id("branch-title")
                                .min_w_0()
                                .flex_1()
                                .child(
                                    Label::new(title.clone())
                                        .weight(gpui::FontWeight::SEMIBOLD)
                                        .truncate(),
                                )
                                .tooltip(Tooltip::text(title)),
                        )
                        .when(!line.is_empty(), |this| {
                            this.child(
                                div()
                                    .id("branch-status")
                                    .min_w_0()
                                    .max_w_1_3()
                                    .child(render_line(line.clone(), branch.standing))
                                    .tooltip(Tooltip::text(line)),
                            )
                        })
                        .children(manager)
                        .children(top.tokens.map(tokens_label)),
                )
                .on_click(self.opens(place, cx))
                .into_any_element();
        }
        self.card(spot, branch.mark, cx)
            .child(render_top(top))
            .child(render_title(&branch.branch.title, branch.mark))
            .child(
                at_the_bottom()
                    .children(manager)
                    .child(render_line(line, branch.standing)),
            )
            .on_click(self.opens(place, cx))
            .into_any_element()
    }

    fn render_step_card(
        &self,
        place: &Place,
        branch: &TreeBranch,
        step: &TreeStep,
        style: &CardStyle,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let draft = &step.step.draft;
        let has_begun = step.step.state != StepState::Waiting;
        let icon = if has_begun || !style.awaits_decision {
            StandingIcon::new(step.standing).into_any_element()
        } else {
            let icon = match draft.kind {
                StepKind::Write { .. } => IconName::Pencil,
                StepKind::Review { .. } => IconName::Eye,
                StepKind::Test => IconName::PlayOutlined,
                StepKind::Read => IconName::Book,
            };
            Icon::new(icon)
                .size(IconSize::Small)
                .color(Color::Muted)
                .into_any_element()
        };
        let agent = self.render_agent(
            place,
            &draft.who,
            draft.kind.role(),
            style.changing(step.can_choose(), has_begun.then_some(GOES_ON_NOW)),
            style,
            cx,
        );
        let spot = Spot::At(place.clone());
        let top = Top {
            icon: Some(icon),
            name: step_name(step, self.project.read(cx).state()),
            mark: step.mark,
            mark_around: branch.mark,
            why_later: step.step.why_later.as_deref(),
            tokens: self.tokens_of(&spot),
        };
        let card = self.card(spot, step.mark, cx);
        let colors = cx.theme().status();
        card.when(step.standing == Standing::NeedsYou, |this| {
            this.border_color(colors.warning)
                .bg(colors.warning_background)
        })
        .when(step.standing == Standing::Failed, |this| {
            this.border_color(colors.error).bg(colors.error_background)
        })
        .child(render_top(top))
        .child(render_title(&draft.title, step.mark))
        .child(
            at_the_bottom()
                .child(h_flex().h_5().min_w_0().child(agent))
                .child(render_line(step_line(step, branch), step.standing)),
        )
        .on_click(self.opens(place, cx))
        .into_any_element()
    }

    fn render_to_be_planned(&self, place: &Place, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (branch, _) = self.find(place)?;
        let text = match branch.standing {
            Standing::Waiting => "Its manager will plan the steps",
            _ => "Its manager plans the steps",
        };
        let tokens = self.tokens_of(&Spot::ToBePlanned(place.clone()));
        Some(
            placeholder(cx)
                .when(self.layout.stacked, |this| {
                    this.flex_row().justify_center().items_center()
                })
                .gap_1()
                .child(small(text))
                .children(tokens.map(tokens_label))
                .into_any_element(),
        )
    }

    fn card(&self, spot: Spot, mark: Mark, cx: &mut Context<Self>) -> Stateful<Div> {
        let is_selected = self.selected.as_ref() == Some(&spot);
        let colors = cx.theme().colors();
        let id = match &spot {
            Spot::ProjectManager => "project-manager".to_owned(),
            Spot::At(place) | Spot::ToBePlanned(place) => place.to_string(),
        };
        let border = match is_selected {
            true => colors.border_focused,
            false => colors.border,
        };
        v_flex()
            .id(SharedString::from(id.clone()))
            .debug_selector(move || id)
            .size_full()
            .px_2p5()
            .py_1p5()
            .gap_0p5()
            .rounded_lg()
            .border_1()
            .border_color(border)
            .font_family(theme::theme_settings(cx).ui_font(cx).family.clone())
            .text_color(colors.text)
            .bg(colors.elevated_surface_background)
            .when(!is_selected, |this| {
                this.hover(|this| this.border_color(colors.border_selected))
            })
            .when(mark == Mark::Gone, |this| this.opacity(0.6).border_dashed())
            .overflow_hidden()
            .cursor_pointer()
    }

    fn render_agent(
        &self,
        place: &Place,
        proposed: &AgentChoice,
        role: Role,
        changing: Changing,
        style: &CardStyle,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let can_choose = changing != Changing::Nothing;
        let chosen = self.edits().agent(place, proposed).clone();
        let (new_because, changed_because) = match &chosen {
            AgentChoice::New(agent) => (Some(agent.why.clone()), None),
            AgentChoice::Saved { why, .. } => (None, why.clone()),
        };
        let is_selected = self.selected.as_ref() == Some(&Spot::At(place.clone()));
        let on_choose = {
            let view = cx.entity();
            let place = place.clone();
            let target = self.tree.as_ref().and_then(|tree| {
                let proposal = tree.proposal.as_ref().map(|_| tree.plan.proposed());
                Some((
                    tree.plan.id,
                    proposal,
                    tree.branch(&place.branch)?.branch.revision,
                ))
            });
            move |chosen, _: &mut Window, cx: &mut App| {
                if let Some((plan, proposal, revision)) = target {
                    view.update(cx, |this, cx| {
                        this.choose_agent(plan, proposal, revision, &place, chosen, cx)
                    })
                }
            }
        };
        let id = SharedString::from(format!("agent of {place}"));
        let program = style
            .options
            .cli_of(&chosen)
            .and_then(|cli| match cli.id.as_str() {
                "codex" => Some(IconName::AiOpenAi),
                "claude" => Some(IconName::AiClaude),
                _ => None,
            });
        let picker = AgentPicker::new(id.clone(), role, chosen, style.options.clone(), on_choose)
            .with_unsaved(style.unsaved.clone())
            .disabled(!can_choose)
            .hands_over(match changing {
                Changing::HandsOver(goes_on) => Some(goes_on),
                Changing::Nothing | Changing::Chooses => None,
            })
            .when(is_selected, |this| this.tab_index(0));
        h_flex()
            .min_w_0()
            .gap_1()
            .children(
                program.map(|icon| Icon::new(icon).size(IconSize::XSmall).color(Color::Muted)),
            )
            .child(
                div()
                    .min_w_0()
                    .debug_selector(move || id.into())
                    // The name lines up with the title, not the button around it.
                    .when(can_choose, |this| {
                        this.ml_neg_1()
                            .on_mouse_down(MouseButton::Left, keep_from_card)
                    })
                    .child(picker),
            )
            .when_some(changed_because, |this, why| {
                this.child(
                    div()
                        .id("changed-agent")
                        .flex_shrink_0()
                        .child(
                            Icon::new(IconName::Info)
                                .size(IconSize::XSmall)
                                .color(Color::Muted),
                        )
                        .tooltip(Tooltip::text(format!("{NOT_ITS_OWN}: {why}"))),
                )
            })
            .when_some(new_because, |this, why| {
                this.child(
                    div()
                        .id("new-agent")
                        .flex_shrink_0()
                        .child(small("New").color(Color::Created))
                        .when(!why.is_empty(), |this| {
                            this.tooltip(Tooltip::text(format!("A new agent: {why}")))
                        }),
                )
            })
    }

    pub(crate) fn opens(
        &self,
        place: &Place,
        cx: &Context<Self>,
    ) -> impl Fn(&ClickEvent, &mut Window, &mut App) + use<> {
        let view = cx.entity();
        let place = place.clone();
        move |_, window, cx| {
            view.update(cx, |this, cx| {
                this.select(Spot::At(place.clone()), window, cx);
                this.open_detail(place.clone(), cx);
            })
        }
    }
}

fn keep_from_card(_: &MouseDownEvent, _: &mut Window, cx: &mut App) {
    cx.stop_propagation();
}

/// Where cards will be that don't exist yet.
fn placeholder(cx: &App) -> Div {
    v_flex()
        .size_full()
        .justify_center()
        .items_center()
        .rounded_md()
        .border_1()
        .border_dashed()
        .border_color(cx.theme().colors().border)
        .font_family(theme::theme_settings(cx).ui_font(cx).family.clone())
}

/// What a card has below its title, however long that is.
fn at_the_bottom() -> Div {
    v_flex().w_full().mt_auto().gap_1()
}

fn render_top(top: Top) -> impl IntoElement {
    let is_later = top.mark == Mark::Same;
    let why_later = top.why_later.filter(|_| is_later).map(|why| {
        let why = match why.is_empty() {
            true => "The branch manager added this after you approved the plan.".into(),
            false => format!("The branch manager added this after you approved the plan: {why}"),
        };
        div()
            .id("later")
            .flex_shrink_0()
            .child(small("Added later").color(Color::Created))
            .tooltip(Tooltip::text(why))
    });
    h_flex()
        .h_4()
        .flex_shrink_0()
        .gap_1p5()
        .children(top.icon.map(|icon| div().flex_shrink_0().child(icon)))
        .child(div().flex_1().min_w_0().child(small(top.name).truncate()))
        .children(why_later)
        .children(mark_label(top.mark).filter(|_| top.mark != top.mark_around))
        .children(top.tokens.map(tokens_label))
}

fn tokens_label(tokens: Tokens) -> impl IntoElement {
    div()
        .id("tokens")
        .flex_shrink_0()
        .child(small(tokens.label))
        .tooltip(Tooltip::text(tokens.explained))
}

fn render_title(title: &str, mark: Mark) -> impl IntoElement + use<> {
    let title = SharedString::from(title.to_owned());
    div()
        .id("title")
        .w_full()
        .line_height(rems_from_px(TITLE_LINE))
        .line_clamp(1)
        .text_ellipsis()
        .child(
            Label::new(title.clone())
                .weight(gpui::FontWeight::SEMIBOLD)
                .truncate()
                .when(mark == Mark::Gone, |this| this.strikethrough()),
        )
        .tooltip(Tooltip::text(title))
}

fn render_line(line: String, standing: Standing) -> impl IntoElement {
    h_flex()
        .h_4()
        .child(small(line).color(standing_label_color(standing)).truncate())
}

fn small(text: impl Into<SharedString>) -> Label {
    Label::new(text).size(LabelSize::Small).color(Color::Muted)
}

fn mark_word(mark: Mark) -> Option<(&'static str, Color)> {
    match mark {
        Mark::Same => None,
        Mark::New => Some(("Added", Color::Created)),
        Mark::Different => Some(("Changed", Color::Modified)),
        Mark::Gone => Some(("Removed", Color::Deleted)),
    }
}

fn mark_label(mark: Mark) -> Option<Label> {
    let (text, color) = mark_word(mark)?;
    Some(Label::new(text).size(LabelSize::Small).color(color))
}
