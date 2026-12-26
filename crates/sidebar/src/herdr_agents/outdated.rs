//! Says that something that runs is older than what is installed, and offers to change
//! that: Intendo itself, or the Herdr that the agents run in.

use agent_hub_store::Problem;
use hc_terminal::HcTerminals;

use super::*;

struct Banner {
    message: String,
    is_busy: bool,
    action: Option<(&'static str, fn(&mut App))>,
}

impl Banner {
    fn of(cx: &App) -> Option<Self> {
        if agent_hub_store::problem(cx) == Some(Problem::Outdated) {
            return Some(Self {
                message: "Intendo was updated. Reopen it to see your agents and plans again."
                    .to_owned(),
                is_busy: false,
                action: Some(("Reopen Intendo", workspace::reload)),
            });
        }
        Self::of_herdr(HcTerminals::try_global(cx)?.read(cx))
    }

    fn of_herdr(terminals: &HcTerminals) -> Option<Self> {
        let outdated = terminals.outdated_server();
        if terminals.is_upgrading() {
            return Some(Self {
                message: "Switching to the built-in agent engine. Running agents stay open."
                    .to_owned(),
                is_busy: true,
                action: None,
            });
        }
        let switch: fn(&mut App) = |cx| hc_terminal::switch_to_bundled(cx).detach_and_log_err(cx);
        if let Some(error) = terminals.upgrade_error() {
            let can_retry = outdated.is_some_and(|outdated| outdated.can_upgrade);
            return Some(Self {
                message: error.to_owned(),
                is_busy: false,
                action: can_retry.then_some(("Try again", switch)),
            });
        }
        let outdated = outdated?;
        let installed = match &outdated.installed_version {
            Some(version) => format!(" ({version})"),
            None => String::new(),
        };
        let bundled = &outdated.bundled_version;
        let (advice, action) = if outdated.can_upgrade {
            let target = match bundled {
                Some(version) => format!("version {version}"),
                None => "the built-in version".to_owned(),
            };
            (
                format!(
                    "is too old for some features. Switch to {target} without stopping running \
                     agents."
                ),
                Some(("Use built-in version", switch)),
            )
        } else if bundled.is_some() {
            (
                "is too old to switch automatically. Close it when your agents finish, then \
                 reopen Intendo."
                    .to_owned(),
                None,
            )
        } else {
            (
                "is too old for some features. Update it when your agents finish.".to_owned(),
                None,
            )
        };
        Some(Self {
            message: format!("The installed agent engine{installed} {advice}"),
            is_busy: false,
            action,
        })
    }
}

impl Sidebar {
    pub(crate) fn render_outdated_banner(&self, cx: &App) -> Option<AnyElement> {
        if !agents_are_terminals(cx) {
            return None;
        }
        let Banner {
            message,
            is_busy,
            action,
        } = Banner::of(cx)?;
        let (icon, color) = match is_busy {
            true => (IconName::LoadCircle, Color::Accent),
            false => (IconName::Warning, Color::Warning),
        };
        let icon = Icon::new(icon).size(IconSize::XSmall).color(color);
        let colors = cx.theme().colors();
        Some(
            v_flex()
                .debug_selector(|| "outdated-banner".into())
                .w_full()
                .px_2p5()
                .py_2()
                .gap_1p5()
                .bg(colors.surface_background)
                .border_t_1()
                .border_color(colors.border)
                .child(
                    h_flex()
                        .gap_1p5()
                        .items_start()
                        .child(div().pt_0p5().flex_none().child(match is_busy {
                            true => icon.with_rotate_animation(2).into_any_element(),
                            false => icon.into_any_element(),
                        }))
                        .child(
                            div().flex_1().min_w_0().child(
                                Label::new(message)
                                    .size(LabelSize::Small)
                                    .color(Color::Muted),
                            ),
                        ),
                )
                .children(action.map(|(label, act)| {
                    h_flex().child(
                        Button::new("act-on-outdated", label)
                            .style(ButtonStyle::Outlined)
                            .on_click(move |_, _, cx| act(cx)),
                    )
                }))
                .into_any_element(),
        )
    }
}
