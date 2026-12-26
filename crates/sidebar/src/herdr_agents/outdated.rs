//! Says that the Herdr that runs is too old, and offers to switch to the one inside.

use hc_terminal::HcTerminals;

use super::*;

impl Sidebar {
    pub(crate) fn render_outdated_server_banner(&self, cx: &App) -> Option<AnyElement> {
        if !agents_are_terminals(cx) {
            return None;
        }
        let terminals = HcTerminals::try_global(cx)?;
        let terminals = terminals.read(cx);
        let is_upgrading = terminals.is_upgrading();
        let upgrade_error = terminals.upgrade_error().map(str::to_owned);
        let outdated = terminals.outdated_server().cloned();
        if !is_upgrading && upgrade_error.is_none() && outdated.is_none() {
            return None;
        }

        let colors = cx.theme().colors();
        let (message, action_label) = if is_upgrading {
            (
                "Switching to the built-in agent engine. Running agents stay open.".to_owned(),
                None,
            )
        } else if let Some(error) = upgrade_error {
            let can_retry = outdated
                .as_ref()
                .is_some_and(|outdated| outdated.can_upgrade);
            (error, can_retry.then_some("Try again"))
        } else if let Some(outdated) = outdated {
            let version_part = outdated
                .installed_version
                .as_deref()
                .map(|version| format!(" ({version})"))
                .unwrap_or_default();
            if outdated.can_upgrade {
                let target = outdated
                    .bundled_version
                    .as_deref()
                    .map(|version| format!("version {version}"))
                    .unwrap_or_else(|| "the built-in version".to_owned());
                (
                    format!(
                        "The installed agent engine{version_part} is too old for some features. Switch to {target} without stopping running agents."
                    ),
                    Some("Use built-in version"),
                )
            } else if outdated.bundled_version.is_some() {
                (
                    format!(
                        "The installed agent engine{version_part} is too old to switch automatically. Close it when your agents finish, then reopen Intendo."
                    ),
                    None,
                )
            } else {
                (
                    format!(
                        "The installed agent engine{version_part} is too old for some features. Update it when your agents finish."
                    ),
                    None,
                )
            }
        } else {
            return None;
        };

        Some(
            v_flex()
                .id("herdr-outdated-banner")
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
                        .child(
                            div().pt_0p5().flex_none().child(
                                Icon::new(if is_upgrading {
                                    IconName::LoadCircle
                                } else {
                                    IconName::Warning
                                })
                                .size(IconSize::XSmall)
                                .color(if is_upgrading {
                                    Color::Accent
                                } else {
                                    Color::Warning
                                })
                                .when(is_upgrading, |icon| icon.with_rotate_animation(2)),
                            ),
                        )
                        .child(
                            Label::new(message)
                                .size(LabelSize::Small)
                                .color(Color::Muted),
                        ),
                )
                .when_some(action_label, |this, action_label| {
                    this.child(
                        h_flex().child(
                            Button::new("switch-to-bundled-herdr", action_label)
                                .style(ButtonStyle::Outlined)
                                .on_click(|_, _, cx| {
                                    hc_terminal::switch_to_bundled(cx).detach_and_log_err(cx);
                                }),
                        ),
                    )
                })
                .into_any_element(),
        )
    }
}
