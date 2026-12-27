//! Who gets a comment, and how to give it to somebody else.

use agent_hub_client::{Branch, Step};
use gpui::{Anchor, Entity};
use ui::{ContextMenu, PopoverMenu, Tooltip, prelude::*};

use crate::comments::{BranchComments, CommentId};

/// As the chart counts them.
pub(crate) fn step_number(branch: &Branch, step: &Step) -> Option<usize> {
    let mut steps = branch.steps.iter();
    let index = steps.position(|it| it.draft.id == step.draft.id)?;
    Some(index + 1)
}

/// The name of whoever gets these comments. All of them have the same one.
pub(crate) fn choose_who(
    id: impl Into<SharedString>,
    comments: Entity<BranchComments>,
    ids: Vec<CommentId>,
    cx: &App,
) -> impl IntoElement {
    let id = ElementId::from(id.into());
    let shown = comments.read(cx);
    let step = ids.first().and_then(|id| shown.comment(*id));
    let step = step.and_then(|comment| shown.is_for(comment, cx));
    let name = step.map_or("Choose who", |step| step.draft.who.name());
    let name = SharedString::from(name.to_owned());
    PopoverMenu::new((id.clone(), "menu"))
        .trigger_with_tooltip(
            Button::new((id, "who"), name)
                .label_size(LabelSize::Small)
                .tab_index(0_isize)
                .end_icon(
                    Icon::new(IconName::ChevronDown)
                        .size(IconSize::XSmall)
                        .color(Color::Muted),
                ),
            Tooltip::text("Give it to somebody else"),
        )
        .anchor(Anchor::TopLeft)
        .menu(move |window, cx| {
            let comments = comments.clone();
            let ids = ids.clone();
            Some(ContextMenu::build(window, cx, move |menu, _, cx| {
                let shown = comments.read(cx);
                let branch = shown.branch(cx);
                let writers = shown.writers(cx).filter_map(|step| {
                    let number = step_number(branch?, step)?;
                    let name = step.draft.who.name();
                    let label = format!("{name}, step {number}: {}", step.draft.title);
                    Some((step.draft.id.clone(), label))
                });
                let writers = writers.collect::<Vec<_>>();
                writers.into_iter().fold(menu, |menu, (step, label)| {
                    let (comments, ids) = (comments.clone(), ids.clone());
                    menu.entry(label, None, move |_, cx| {
                        comments.update(cx, |comments, cx| comments.give_to(&ids, &step, cx))
                    })
                })
            }))
        })
}
