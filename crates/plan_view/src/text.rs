use std::path::PathBuf;

use gpui::{Entity, EventEmitter, WeakEntity};
use markdown::{Markdown, MarkdownElement, MarkdownFont, MarkdownStyle};
use ui::prelude::*;

use crate::PlanViewEvent;

/// Where links in an agent's text lead: files are looked for where it worked.
pub(crate) struct TextLinks<V> {
    folder: PathBuf,
    view: WeakEntity<V>,
}

impl<V: EventEmitter<PlanViewEvent>> TextLinks<V> {
    pub(crate) fn new(folder: PathBuf, view: WeakEntity<V>) -> Self {
        Self { folder, view }
    }

    fn open(&self, link: &str, cx: &mut App) {
        if link.contains("://") {
            cx.open_url(link);
            return;
        }
        let path = self.folder.join(link);
        // Whoever showed the text may be gone by now.
        self.view
            .update(cx, |_, cx| cx.emit(PlanViewEvent::OpenFile(path)))
            .ok();
    }
}

pub(crate) fn rendered<V: EventEmitter<PlanViewEvent>>(
    text: &Entity<Markdown>,
    links: TextLinks<V>,
    window: &Window,
    cx: &App,
) -> MarkdownElement {
    let mut style = MarkdownStyle::themed(MarkdownFont::Agent, window, cx);
    style.base_text_style.font_size = rems(0.8125).into();
    MarkdownElement::new(text.clone(), style).on_url_click(move |link, _, cx| links.open(&link, cx))
}

/// Leaves it alone if it is the same, so that nothing the user selected is lost.
pub(crate) fn set_text(text: &Entity<Markdown>, source: &str, cx: &mut App) {
    if text.read(cx).source().as_ref() != source {
        let source = source.to_owned();
        text.update(cx, |text, cx| text.replace(source, cx));
    }
}
