use std::{
    hash::{DefaultHasher, Hash, Hasher},
    ops::Range,
};

use gpui::{FontWeight, Role, list, uniform_list};
use language::{ParseStatus, ToPoint as _};

use super::kinds::Kind;
use super::*;

struct CachedKind {
    version: clock::Global,
    kind: Option<Kind>,
}

// A press must not transfer to the replacement row if the list changes before release.
fn row_id(name: &'static str, identity: impl Hash) -> ElementId {
    let mut hasher = DefaultHasher::new();
    identity.hash(&mut hasher);
    ElementId::NamedInteger(name.into(), hasher.finish())
}

impl OpenFiles {
    fn file_row(
        &self,
        key: &Key,
        index: usize,
        window: &Window,
        cx: &Context<Self>,
    ) -> Option<AnyElement> {
        let file = self.files.entries.get(key)?;
        let item = file.item.upgrade()?;
        let pane = key.pane.upgrade()?;
        let pane = pane.read(cx);
        let preview = pane.preview_item_id() == Some(key.item);
        let active = self.active.as_ref() == Some(key);
        let pinned = if active {
            pane.is_active_item_pinned()
        } else {
            pane.items()
                .take(pane.pinned_count())
                .any(|item| item.item_id() == key.item)
        };
        let selected = self.focus.contains_focused(window, cx)
            && match &self.selection {
                Selection::Follow => active || (self.active.is_none() && index == 0),
                Selection::File(selected) => selected == key,
                _ => false,
            };
        let expanded = self.outlines.contains_key(key);
        let colors = cx.theme().colors();
        let height = if self.all.is_some() {
            45.
        } else if index >= self.main.len() {
            28.
        } else {
            32_f32
        };
        let mut title = file.name.to_string();
        if !file.folder.is_empty() {
            title.push_str(&format!(", {}", file.folder));
        }
        if item.has_conflict(cx) {
            title.push_str(", conflict");
        } else if item.is_dirty(cx) {
            title.push_str(", unsaved");
        }
        if pinned {
            title.push_str(", pinned");
        }
        if preview {
            title.push_str(", preview");
        }
        let name = div()
            .min_w_0()
            .truncate()
            .text_size(rems_from_px(13_f32))
            .when(active, |name| name.font_weight(FontWeight::SEMIBOLD))
            .when(preview, |name| name.italic())
            .child(file.name.clone());
        let number = if let Some(all) = &self.all {
            let (_, number) = all.matches.get(index)?;
            (self.workspace.upgrade()?.read(cx).panes().len() > 1).then_some(*number)
        } else if !TabBarSettings::get_global(cx).show {
            file.split
        } else {
            None
        };
        if let Some(number) = number {
            title.push_str(&format!(", pane {number}"));
        }
        let detail = if self.all.is_some() {
            (!file.folder.is_empty()).then(|| file.folder.clone())
        } else {
            file.detail.clone()
        };
        let detail = match (number, detail) {
            (Some(number), Some(path)) => Some(format!("Pane {number} · {path}").into()),
            (Some(number), None) => Some(format!("Pane {number}").into()),
            (None, detail) => detail,
        };
        let caption = if self.all.is_some() {
            v_flex()
        } else {
            h_flex().gap_1p5()
        }
        .child(name)
        .when_some(detail, |caption, detail| {
            caption.child(
                div()
                    .truncate()
                    .text_color(colors.text_muted)
                    .text_size(rems_from_px(11_f32))
                    .debug_selector(|| format!("File detail {detail}"))
                    .child(detail),
            )
        })
        .flex_1()
        .min_w_0();
        let open = key.clone();
        let button = h_flex()
            .id("open")
            .role(Role::Button)
            .aria_label(title)
            .aria_selected(active)
            .h_full()
            .min_w_0()
            .flex_1()
            .gap_1p5()
            .cursor_pointer()
            .child(file.icon(item.as_ref(), window, cx).size(IconSize::Small))
            .child(caption)
            .children(pane::render_item_indicator(item.boxed_clone(), cx))
            .when(pinned && self.all.is_some(), |row| {
                row.child(
                    Icon::new(IconName::Pin)
                        .size(IconSize::XSmall)
                        .color(Color::Accent),
                )
            })
            .on_click(
                cx.listener(move |this, _, window, cx| this.run(&open, Intent::Open, window, cx)),
            );
        let mut row = h_flex()
            .id(row_id("file", key))
            .debug_selector(|| format!("File {}", file.name))
            .group("file-row")
            .w_full()
            .h(rems_from_px(height))
            .rounded_md()
            .pr_0p5()
            .hover(|style| style.bg(colors.ghost_element_hover))
            .when(active, |row| row.bg(colors.element_selected))
            .when(selected, |row| {
                row.border_1().border_color(colors.border_focused)
            });
        if self.all.is_some() {
            row = row.pl_2();
        } else if file.buffer.is_some() {
            let toggle = key.clone();
            let (icon, label) = if expanded {
                (IconName::ChevronDown, "Hide")
            } else {
                (IconName::ChevronRight, "Show")
            };
            row = row.child(
                IconButton::new("fold", icon)
                    .icon_size(IconSize::XSmall)
                    .icon_color(Color::Muted)
                    .aria_label(format!("{label} symbols in {}", file.name))
                    .aria_expanded(expanded)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.run(&toggle, Intent::Toggle, window, cx)
                    })),
            );
        } else {
            row = row.pl_6();
        }
        row = row.child(button);
        if self.all.is_none() && (active || pinned) {
            let target = key.clone();
            let (intent, label, color) = if pinned {
                (Intent::Unpin, "Unpin", Color::Accent)
            } else {
                (Intent::Pin, "Pin", Color::Muted)
            };
            row = row.child(
                IconButton::new("pin", IconName::Pin)
                    .icon_color(color)
                    .icon_size(IconSize::Small)
                    .aria_label(format!("{label} {}", file.name))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.run(&target, intent, window, cx)
                    })),
            );
        }
        if self.all.is_some() || !TabBarSettings::get_global(cx).show {
            let target = key.clone();
            row = row.child(
                IconButton::new("close", IconName::Close)
                    .visible_on_hover("file-row")
                    .icon_size(IconSize::Small)
                    .aria_label(format!("Close {}", file.name))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.run(&target, Intent::Close, window, cx)
                    })),
            );
        }
        Some(row.into_any_element())
    }

    fn outline_row(
        &mut self,
        index: usize,
        window: &mut Window,
        cx: &Context<Self>,
    ) -> Option<AnyElement> {
        let row = self.row(index)?;
        let key = row.key();
        if matches!(row, Row::File(_)) {
            return self.file_row(key, index, window, cx);
        }
        let outline = self.outlines.get(key)?.symbols.read(cx).outline();
        let colors = cx.theme().colors();
        let base = h_flex()
            .ml(rems_from_px(12_f32))
            .border_l_1()
            .border_color(colors.border)
            .h(rems_from_px(29_f32))
            .px_2()
            .gap_2()
            .text_size(rems_from_px(13_f32));
        let (Row::Symbol(_, position), Outline::Ready { rows, current }) = (&row, &outline) else {
            let text = match outline {
                Outline::Loading => "Loading symbols…",
                Outline::Ready { .. } => "No symbols in this file",
            };
            return Some(
                base.text_color(colors.text_muted)
                    .child(text)
                    .into_any_element(),
            );
        };
        let symbol = rows.get(*position)?;
        let target = symbol.selection_range.start;
        let buffer = self.files.entries.get(key)?.buffer.as_ref()?.upgrade()?;
        let buffer = buffer.read(cx);
        let snapshot = buffer.as_text_snapshot();
        let language = buffer.language().map(|language| language.id());
        let id = row_id(
            "symbol",
            (
                key,
                position,
                &symbol.range,
                &symbol.selection_range,
                language,
            ),
        );
        // GPUI retires this state when the row scrolls out of view. Cache unknown kinds too.
        let kind = window.with_global_id(id.clone(), |id, window| {
            window.with_element_state::<Option<CachedKind>, _>(id, |previous, _| {
                let cached = previous
                    .flatten()
                    .filter(|entry| &entry.version == snapshot.version())
                    .or_else(|| {
                        if *buffer.parse_status().borrow() == ParseStatus::Parsing {
                            return None;
                        }
                        #[cfg(test)]
                        {
                            self.kind_lookups += 1;
                        }
                        Some(CachedKind {
                            version: snapshot.version().clone(),
                            kind: kinds::classify(&buffer.snapshot(), symbol),
                        })
                    });
                (cached.as_ref().and_then(|entry| entry.kind), cached)
            })
        });
        let (glyph, word, syntax) = match kind {
            Some(Kind::Function) => ("ƒ", "function ", Some("function")),
            Some(Kind::Type) => ("T", "type ", Some("type")),
            Some(Kind::Value) => ("◇", "value ", None),
            Some(Kind::Heading) => ("#", "heading ", None),
            None => ("", "", None),
        };
        let color = syntax
            .and_then(|name| cx.theme().syntax().style_for_name(name))
            .and_then(|style| style.color)
            .unwrap_or(colors.text_muted);
        let line = target
            .is_valid(snapshot)
            .then(|| target.to_point(snapshot).row + 1);
        let current = self.active.as_ref() == Some(key) && *current == Some(*position);
        let caption = if current {
            div()
                .text_color(colors.text_accent)
                .font_weight(FontWeight::SEMIBOLD)
                .child(symbol.text.clone())
                .into_any_element()
        } else {
            outline::render_item(symbol, std::iter::empty(), cx).into_any_element()
        };
        let name = match symbol.name_ranges.as_slice() {
            [range] if kind.is_some() => symbol.text.get(range.clone()).unwrap_or(&symbol.text),
            _ => &symbol.text,
        };
        let label = if let Some(line) = line {
            format!("{word}{name}, line {line}")
        } else {
            format!("{word}{name}")
        };
        let selected = self.focus.contains_focused(window, cx)
            && matches!(&self.selection, Selection::Symbol(selected, anchor) if selected == key && *anchor == target);
        let key = key.clone();
        let intent = Intent::Jump(*position, target);
        Some(
            base.id(id)
                .debug_selector(|| format!("Symbol {}", symbol.text))
                .role(Role::Button)
                .aria_label(label)
                .aria_selected(current)
                .cursor_pointer()
                .hover(|style| style.bg(colors.ghost_element_hover))
                .when(current, |row| row.bg(colors.ghost_element_selected))
                .when(selected, |row| {
                    row.border_1().border_color(colors.border_focused)
                })
                .child(
                    h_flex()
                        .flex_none()
                        .ml(rems_from_px(symbol.depth.min(6) as f32 * 8.))
                        .w(rems_from_px(9_f32))
                        .justify_center()
                        .font_family("Lilex")
                        .text_size(rems_from_px(14_f32))
                        .text_color(color)
                        .child(glyph),
                )
                .child(div().flex_1().min_w_0().truncate().child(caption))
                .when_some(line, |row, line| {
                    row.child(
                        div()
                            .text_color(colors.text_muted)
                            .text_size(rems_from_px(11_f32))
                            .child(line.to_string()),
                    )
                })
                .on_click(
                    cx.listener(move |this, _, window, cx| this.run(&key, intent, window, cx)),
                )
                .into_any_element(),
        )
    }

    fn all_files(&self, all: &AllFiles, cx: &Context<Self>) -> Div {
        let colors = cx.theme().colors();
        v_flex()
            .size_full()
            .gap_2()
            .p_2()
            .child(
                h_flex()
                    .gap_1()
                    .child(
                        IconButton::new("back", IconName::ArrowLeft)
                            .aria_label("Back to outline")
                            .on_click(cx.listener(|this, _, window, cx| this.back(window, cx))),
                    )
                    .child(
                        div()
                            .flex_1()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("All open files"),
                    )
                    .child(
                        Label::new(self.files.entries.len().to_string())
                            .color(Color::Muted)
                            .size(LabelSize::Small),
                    ),
            )
            .child(
                div()
                    .id("filter-open-files")
                    .rounded_md()
                    .px_2()
                    .py_1()
                    .border_1()
                    .border_color(colors.border_focused)
                    .aria_label("Filter open files")
                    .child(all.filter.clone()),
            )
            .when_else(
                all.matches.is_empty(),
                |view| view.child(Label::new("No open files match.").color(Color::Muted)),
                |view| {
                    view.child(
                        div().flex_1().min_h_0().child(
                            uniform_list(
                                "all-open-files",
                                all.matches.len(),
                                cx.processor(|this, range: Range<usize>, window, cx| {
                                    range
                                        .map(|index| {
                                            this.all
                                                .as_ref()
                                                .and_then(|all| all.matches.get(index))
                                                .and_then(|(key, _)| {
                                                    this.file_row(key, index, window, cx)
                                                })
                                                .unwrap_or_else(|| div().into_any_element())
                                        })
                                        .collect::<Vec<_>>()
                                }),
                            )
                            .track_scroll(&all.scroll)
                            .size_full(),
                        ),
                    )
                },
            )
    }
}

impl Render for OpenFiles {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = cx.theme().colors();
        let view = self
            .controls(cx)
            .size_full()
            .overflow_hidden()
            .text_size(rems_from_px(13_f32));
        if let Some(all) = &self.all {
            return view.child(self.all_files(all, cx));
        }
        let footer_selected = (self.selection == Selection::All || self.len() == 0)
            && self.focus.contains_focused(window, cx);
        view.child(
            v_flex()
                .min_h_0()
                .flex_1()
                .px(rems_from_px(7_f32))
                .pt_2()
                .child(div().min_h_0().flex_1().when_else(
                    self.main.len() == 0,
                    |body| body.child(Label::new("No file open").color(Color::Muted)),
                    |body| {
                        body.child(
                            list(
                                self.main.scroll.clone(),
                                cx.processor(|this, index, window, cx| {
                                    this.outline_row(index, window, cx)
                                        .unwrap_or_else(|| div().into_any_element())
                                }),
                            )
                            .size_full(),
                        )
                    },
                ))
                .when(self.priority.len() > 0, |body| {
                    body.child(
                        v_flex()
                            .flex_none()
                            .h(rems_from_px(29. + 29. * self.priority.len() as f32))
                            .max_h(relative(0.4))
                            .border_t_1()
                            .border_color(colors.border)
                            .child(
                                div()
                                    .px_2()
                                    .py_1()
                                    .text_color(colors.text_muted)
                                    .text_size(rems_from_px(12_f32))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(self.heading),
                            )
                            .child(
                                div().min_h_0().flex_1().child(
                                    list(
                                        self.priority.scroll.clone(),
                                        cx.processor(|this, index: usize, window, cx| {
                                            this.outline_row(index + this.main.len(), window, cx)
                                                .unwrap_or_else(|| div().into_any_element())
                                        }),
                                    )
                                    .size_full(),
                                ),
                            ),
                    )
                }),
        )
        .child(
            div()
                .flex_none()
                .border_t_1()
                .border_color(colors.border)
                .px(rems_from_px(7_f32))
                .py(rems_from_px(5_f32))
                .child(
                    h_flex()
                        .id("all-files")
                        .debug_selector(|| "All open files".into())
                        .role(Role::Button)
                        .aria_label(format!("All open files, {}", self.files.entries.len()))
                        .px_2()
                        .gap_2()
                        .rounded_md()
                        .h(rems_from_px(30_f32))
                        .cursor_pointer()
                        .hover(|style| style.bg(colors.ghost_element_hover))
                        .when(footer_selected, |button| {
                            button.border_1().border_color(colors.border_focused)
                        })
                        .child(Icon::new(IconName::FileMultiple).size(IconSize::Small))
                        .child(div().flex_1().truncate().child("All open files"))
                        .child(
                            Label::new(self.files.entries.len().to_string())
                                .color(Color::Muted)
                                .size(LabelSize::Small),
                        )
                        .on_click(cx.listener(|this, _, window, cx| this.show_all(window, cx))),
                ),
        )
    }
}
