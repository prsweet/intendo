use gpui::{ClickEvent, Div, Role};
use ui::{CommonAnimationExt as _, Tooltip, prelude::*};

use crate::sending::Sending;

/// A button that decides something. While that is under way it says so, and no other
/// one can be pressed.
pub(crate) fn decides<B: Copy + PartialEq>(
    id: &'static str,
    label: impl Into<SharedString>,
    button: B,
    sending: &Sending<B>,
    on_click: impl Fn(&mut Window, &mut App) + 'static,
) -> Button {
    Button::new(id, label)
        .tab_index(0_isize)
        .loading(sending.is_sending(button))
        .disabled(sending.is_busy())
        .on_click(move |_, window, cx| on_click(window, cx))
}

/// The one thing that a view is for, as a solid fill. `crates/ui` has no button that
/// is this strong in dark themes.
pub fn primary_button(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    is_loading: bool,
    is_disabled: bool,
    on_click: impl Fn(&mut Window, &mut App) + 'static,
    cx: &App,
) -> impl IntoElement {
    let label = label.into();
    let colors = cx.theme().colors();
    let text = Color::Custom(colors.editor_background);
    let focus_border = colors.text;
    h_flex()
        .id(id)
        .role(Role::Button)
        .aria_label(label.clone())
        .tab_index(0)
        .flex_shrink_0()
        .h(rems_from_px(22_f32))
        .px_2()
        .gap_1()
        .justify_center()
        .rounded_sm()
        .border_1()
        .border_color(colors.text_accent)
        .bg(colors.text_accent)
        .focus_visible(move |style| style.border_color(focus_border))
        .when(is_loading, |this| {
            this.child(
                Icon::new(IconName::LoadCircle)
                    .size(IconSize::Small)
                    .color(text)
                    .with_rotate_animation(2),
            )
        })
        .child(Label::new(label).color(text))
        .map(|this| {
            if is_loading || is_disabled {
                this.opacity(0.6)
            } else {
                this.cursor_pointer()
                    .hover(|style| style.opacity(0.9))
                    .on_click(move |_, window, cx| on_click(window, cx))
            }
        })
}

/// A [`primary_button`] that decides something, like [`decides`].
pub(crate) fn primary<B: Copy + PartialEq>(
    id: &'static str,
    label: impl Into<SharedString>,
    button: B,
    sending: &Sending<B>,
    on_click: impl Fn(&mut Window, &mut App) + 'static,
    cx: &App,
) -> impl IntoElement {
    let is_sending = sending.is_sending(button);
    primary_button(id, label, is_sending, sending.is_busy(), on_click, cx)
}

/// Makes a number that stands beside it smaller or bigger. Tests find it by `selector`.
pub(crate) fn step_button(
    id: &'static str,
    selector: String,
    icon: IconName,
    label: &'static str,
    is_possible: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Div {
    let button = IconButton::new(id, icon)
        .icon_size(IconSize::XSmall)
        .aria_label(label)
        .tooltip(Tooltip::text(label))
        .disabled(!is_possible)
        .tab_index(0_isize)
        .on_click(on_click);
    div().debug_selector(move || selector).child(button)
}

/// Tests find it by its id.
pub(crate) fn findable(id: &'static str, element: impl IntoElement) -> Div {
    div()
        .flex_shrink_0()
        .debug_selector(move || id.into())
        .child(element)
}

/// What went wrong, right where it was clicked.
pub(crate) fn failure(text: impl Into<SharedString>) -> impl IntoElement {
    h_flex()
        .debug_selector(|| "failure".into())
        .w_full()
        .items_start()
        .gap_1p5()
        .child(
            div().flex_shrink_0().pt_0p5().child(
                Icon::new(IconName::XCircle)
                    .size(IconSize::Small)
                    .color(Color::Error),
            ),
        )
        .child(
            div()
                .min_w_0()
                .flex_1()
                .child(Label::new(text).size(LabelSize::Small)),
        )
}
