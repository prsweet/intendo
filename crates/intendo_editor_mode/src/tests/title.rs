use std::{cell::RefCell, rc::Rc};

use editor::{MultiBuffer, SelectionEffects};
use gpui::{StyleRefinement, WeakEntity, size};
use intendo_modes::{Mode, TitleBarCenter, set_mode};
use language::{Capability, Point};
use workspace::{
    Pane, SaveIntent, ToolbarItemEvent, ToolbarItemLocation, ToolbarItemView, item::ItemHandle,
};

use super::*;
use crate::symbols::Symbols;

struct Title {
    workspace: WeakEntity<Workspace>,
    side: Pixels,
}

impl Render for Title {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let center = self
            .workspace
            .upgrade()
            .and_then(|workspace| (cx.global::<TitleBarCenter>().0)(workspace.read(cx), cx));
        h_flex()
            .w_full()
            .h(px(35.))
            .child(
                div()
                    .flex_none()
                    .w(self.side)
                    .h_full()
                    .debug_selector(|| "Empty title space".into()),
            )
            .children(
                center.map(|view| {
                    view.cached(StyleRefinement::default().flex_1().h_full().min_w_0())
                }),
            )
            .child(div().flex_none().w(self.side))
    }
}

#[derive(Default)]
struct Control<const RIGHT: bool> {
    pressed: Option<usize>,
}

impl<const RIGHT: bool> EventEmitter<ToolbarItemEvent> for Control<RIGHT> {}

impl<const RIGHT: bool> ToolbarItemView for Control<RIGHT> {
    fn set_active_pane_item(
        &mut self,
        item: Option<&dyn ItemHandle>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> ToolbarItemLocation {
        if item.is_none() {
            ToolbarItemLocation::Hidden
        } else if RIGHT {
            ToolbarItemLocation::PrimaryRight
        } else {
            ToolbarItemLocation::PrimaryLeft
        }
    }
}

impl<const RIGHT: bool> Render for Control<RIGHT> {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        h_flex()
            .debug_selector(|| {
                if RIGHT {
                    "Quick actions".into()
                } else {
                    "Pane path".into()
                }
            })
            .children([1, 2].map(|index| {
                Button::new(("action", index), format!("Action {index}"))
                    .tab_index(0_isize)
                    .on_click(cx.listener(move |control, _, _, _| control.pressed = Some(index)))
            }))
    }
}

impl Folder {
    pub(super) fn install_title(&self, cx: &mut VisualTestContext) {
        cx.simulate_resize(size(px(1400.), px(800.)));
        cx.update(|_, cx| register_title::<Title, Control<false>, Control<true>>(cx));
        self.install(cx);
        let toolbar = self
            .pane(cx)
            .read_with(cx, |pane, _| pane.toolbar().clone());
        toolbar.update_in(cx, |toolbar, window, cx| {
            toolbar.add_item(cx.new(|_| Control::<false>::default()), window, cx);
            toolbar.add_item(cx.new(|_| Control::<true>::default()), window, cx);
        });
        self.show_title(cx);
    }

    fn show_title(&self, cx: &mut VisualTestContext) {
        self.workspace.update_in(cx, |workspace, window, cx| {
            let title = cx.new(|_| Title {
                workspace: workspace.weak_handle(),
                side: px(230.),
            });
            workspace.set_titlebar_item(title.into(), window, cx);
        });
        cx.run_until_parked();
    }

    pub(super) fn pane(&self, cx: &VisualTestContext) -> Entity<Pane> {
        self.workspace
            .read_with(cx, |workspace, _| workspace.active_pane().clone())
    }

    fn draws(&self, cx: &VisualTestContext) -> usize {
        self.workspace.read_with(cx, |workspace, cx| {
            workspace
                .panel::<OpenFiles>(cx)
                .unwrap()
                .read(cx)
                .location
                .read(cx)
                .draws
        })
    }

    fn check_controls(&self, cx: &mut VisualTestContext) {
        let in_title = cx.debug_bounds("Title file lib.rs").is_some();
        assert_eq!(cx.debug_bounds("Title Back").is_some(), in_title);
        assert_eq!(cx.debug_bounds("Title Forward").is_some(), in_title);
        assert_eq!(cx.debug_bounds("Title actions").is_some(), in_title);
        assert_ne!(cx.debug_bounds("Pane path").is_some(), in_title);
        assert_ne!(cx.debug_bounds("Quick actions").is_some(), in_title);
        assert_ne!(
            self.pane(cx)
                .read_with(cx, |pane, _| pane.shows_nav_history_buttons()),
            in_title
        );
    }
}

#[gpui::test]
async fn hiding_and_rebuilding_the_title_moves_controls_once(cx: &mut TestAppContext) {
    let (folder, cx) = folder(cx).await;
    folder.install_title(cx);
    folder.choose("lib.rs", Choice::Open, cx).await;
    assert!(cx.debug_bounds("Title file lib.rs").is_some());
    folder.check_controls(cx);
    open_actions(cx);
    assert!(cx.debug_bounds("Quick actions").is_some());
    cx.simulate_keystrokes("left right right right enter");
    cx.simulate_event(gpui::KeyUpEvent {
        keystroke: gpui::Keystroke::parse("enter").unwrap(),
    });
    let pressed = folder.pane(cx).read_with(cx, |pane, cx| {
        pane.toolbar()
            .read(cx)
            .item_of_type::<Control<true>>()
            .unwrap()
            .read(cx)
            .pressed
    });
    assert_eq!(pressed, Some(2));
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    folder.check_controls(cx);
    open_actions(cx);
    cx.simulate_keystrokes("right");
    click("Empty title space", cx);
    folder.check_controls(cx);
    folder
        .workspace
        .update_in(cx, Workspace::clear_titlebar_item);
    cx.run_until_parked();
    assert!(cx.debug_bounds("Title file lib.rs").is_none());
    folder.check_controls(cx);
    folder.show_title(cx);
    assert!(cx.debug_bounds("Title file lib.rs").is_some());
    folder.check_controls(cx);
}

/// A menu gets the keyboard two frames after it opened.
fn open_actions(cx: &mut VisualTestContext) {
    click("Title actions", cx);
    for _ in 0..2 {
        cx.update(|window, cx| window.simulate_next_frame(cx));
        cx.run_until_parked();
    }
}

pub(super) fn settle(cx: &mut VisualTestContext) {
    cx.executor()
        .advance_clock(std::time::Duration::from_millis(500));
    cx.run_until_parked();
}

fn observe_outlines(cx: &mut VisualTestContext) -> Rc<RefCell<Vec<WeakEntity<Symbols>>>> {
    let created = Rc::new(RefCell::new(Vec::new()));
    cx.update(|_, cx| {
        let created = created.clone();
        cx.observe_new(move |_: &mut Symbols, _, cx| created.borrow_mut().push(cx.weak_entity()))
            .detach();
    });
    created
}

#[gpui::test]
async fn one_outline_survives_closing_open_and_moving_inside_a_function(cx: &mut TestAppContext) {
    let (folder, cx) = folder(cx).await;
    folder.install_title(cx);
    let created = observe_outlines(cx);
    let editor = folder.choose("lib.rs", Choice::Open, cx).await;
    assert!(cx.debug_bounds("Symbol fn one").is_some());
    assert!(cx.debug_bounds("Title symbol one").is_some());
    settle(cx);
    let draws = folder.draws(cx);
    assert!(draws > 0);
    move_caret(&editor, 5, cx);
    settle(cx);
    assert_eq!(folder.draws(cx), draws);
    click("Show Project", cx);
    move_caret(&editor, 6, cx);
    settle(cx);
    assert!(cx.debug_bounds("Title symbol one").is_some());
    assert!(cx.debug_bounds("Symbol fn one").is_none());
    click("Show Open", cx);
    settle(cx);
    assert!(cx.debug_bounds("Symbol fn one").is_some());
    assert_eq!(created.borrow().len(), 1);
    let symbols = created.borrow().first().unwrap().upgrade().unwrap();
    assert_eq!(symbols.read_with(cx, |symbols, _| symbols.requests), 1);
    editor.update_in(cx, |editor, window, cx| editor.insert("x", window, cx));
    cx.run_until_parked();
    settle(cx);
    assert_eq!(created.borrow().len(), 1);
    assert_eq!(symbols.read_with(cx, |symbols, _| symbols.requests), 2);
}

#[gpui::test]
async fn the_title_alone_supplies_the_outline_when_open_appears_later(cx: &mut TestAppContext) {
    let (folder, cx) = folder(cx).await;
    folder.restore(None, cx);
    folder.install_title(cx);
    let created = observe_outlines(cx);
    folder.choose("lib.rs", Choice::Open, cx).await;
    assert!(cx.debug_bounds("Symbol fn one").is_none());
    assert!(cx.debug_bounds("Title symbol one").is_some());
    settle(cx);
    cx.dispatch_action(ShowOpenFiles);
    cx.run_until_parked();
    settle(cx);
    assert!(cx.debug_bounds("Symbol fn one").is_some());
    assert_eq!(created.borrow().len(), 1);
    let symbols = created.borrow().first().unwrap().upgrade().unwrap();
    assert_eq!(symbols.read_with(cx, |symbols, _| symbols.requests), 1);
}

#[gpui::test]
async fn path_and_symbol_dispatch_the_existing_picker_actions(cx: &mut TestAppContext) {
    let (folder, cx) = folder(cx).await;
    folder.install_title(cx);
    let actions = Rc::new(RefCell::new(Vec::new()));
    folder.workspace.update(cx, |workspace, cx| {
        let actions = actions.clone();
        workspace.register_action(move |_, _: &workspace::ToggleFileFinder, _, _| {
            actions.borrow_mut().push("file");
        });
        cx.notify();
    });
    let editor = folder.choose("lib.rs", Choice::Open, cx).await;
    editor.update(cx, |editor, cx| {
        let actions = actions.clone();
        editor
            .register_action(move |_: &intendo_actions::outline::ToggleOutline, _, _| {
                actions.borrow_mut().push("symbol");
            })
            .detach();
        cx.notify();
    });
    cx.run_until_parked();
    click("Title file lib.rs", cx);
    click("Title symbol one", cx);
    assert_eq!(*actions.borrow(), ["file", "symbol"]);
}

fn move_caret(editor: &Entity<Editor>, column: u32, cx: &mut VisualTestContext) {
    editor.update_in(cx, |editor, window, cx| {
        editor.change_selections(
            SelectionEffects::no_scroll().nav_history(false),
            window,
            cx,
            |selections| {
                let point = Point::new(0, column);
                selections.select_ranges([point..point]);
            },
        );
    });
    cx.run_until_parked();
}

pub(super) fn caret(editor: &Entity<Editor>, cx: &VisualTestContext) -> Point {
    editor.read_with(cx, |editor, cx| {
        editor
            .selections
            .newest_anchor()
            .head()
            .to_point(&editor.buffer().read(cx).read(cx))
    })
}

#[gpui::test]
async fn back_after_a_symbol_jump_follows_the_focused_pane(cx: &mut TestAppContext) {
    let (folder, cx) = folder(cx).await;
    folder.install_title(cx);
    let editor = folder.choose("lib.rs", Choice::Open, cx).await;
    let left = folder.pane(cx);
    click("Symbol fn two", cx);
    assert_eq!(caret(&editor, cx), Point::new(1, 3));
    assert!(cx.debug_bounds("Title symbol two").is_some());
    folder
        .workspace
        .update_in(cx, |workspace, window, cx| {
            workspace.split_and_clone(left.clone(), SplitDirection::Right, window, cx)
        })
        .await
        .unwrap();
    cx.run_until_parked();
    let other = folder.choose("red/main.rs", Choice::Open, cx).await;
    let right = folder.pane(cx);
    assert_ne!(right, left);
    assert!(cx.debug_bounds("Title file main.rs").is_some());
    assert!(left.read_with(cx, |pane, _| pane.shows_nav_history_buttons()));
    click("Symbol fn two", cx);
    assert!(right.read_with(cx, |pane, _| pane.can_navigate_backward()));
    let back = cx.debug_bounds("Title Back").unwrap().center();
    cx.simulate_mouse_down(back, gpui::MouseButton::Left, Modifiers::none());
    cx.update(|window, cx| window.focus(&editor.focus_handle(cx), cx));
    cx.run_until_parked();
    assert!(cx.debug_bounds("Title file lib.rs").is_some());
    assert!(right.read_with(cx, |pane, _| pane.shows_nav_history_buttons()));
    cx.simulate_mouse_up(back, gpui::MouseButton::Left, Modifiers::none());
    cx.run_until_parked();
    assert_eq!(caret(&editor, cx), Point::new(1, 3));
    assert_eq!(caret(&other, cx), Point::new(1, 3));
    click("Title Back", cx);
    assert_eq!(caret(&editor, cx), Point::zero());
    click("Title Forward", cx);
    assert_eq!(caret(&editor, cx), Point::new(1, 3));
    assert_eq!(caret(&other, cx), Point::new(1, 3));
}

#[gpui::test]
async fn an_empty_pane_rename_close_and_unsaved_buffer_use_the_tab_title(cx: &mut TestAppContext) {
    let (folder, cx) = folder(cx).await;
    folder.install_title(cx);
    assert!(cx.debug_bounds("Title file Find a file").is_some());
    assert!(cx.debug_bounds("Title Back").is_none());
    assert!(cx.debug_bounds("Title Forward").is_none());
    let editor = folder.choose("lib.rs", Choice::Open, cx).await;
    folder
        .fs
        .rename(
            Path::new("/garden/lib.rs"),
            Path::new("/garden/fruit.rs"),
            Default::default(),
        )
        .await
        .unwrap();
    cx.run_until_parked();
    assert!(cx.debug_bounds("Title file fruit.rs").is_some());
    folder
        .pane(cx)
        .update_in(cx, |pane, window, cx| {
            pane.close_item_by_id(editor.entity_id(), SaveIntent::Close, window, cx)
        })
        .await
        .unwrap();
    cx.run_until_parked();
    assert!(cx.debug_bounds("Title file Find a file").is_some());
    let draft = folder
        .workspace
        .update_in(cx, Editor::new_in_workspace)
        .await
        .unwrap();
    draft.update_in(cx, |editor, window, cx| editor.insert("draft", window, cx));
    cx.run_until_parked();
    assert!(cx.debug_bounds("Title file draft").is_some());
}

#[gpui::test]
async fn the_symbol_folder_and_arrows_give_way_before_the_file(cx: &mut TestAppContext) {
    let (folder, cx) = folder(cx).await;
    folder.install_title(cx);
    folder.choose("red/main.rs", Choice::Open, cx).await;
    for (width, symbol, folder, arrows) in [
        (1400., true, true, true),
        (900., false, true, true),
        (800., false, false, true),
        (600., false, false, false),
    ] {
        cx.simulate_resize(size(px(width), px(800.)));
        cx.run_until_parked();
        assert_eq!(cx.debug_bounds("Title symbol one").is_some(), symbol);
        assert_eq!(cx.debug_bounds("Title folder red").is_some(), folder);
        assert_eq!(cx.debug_bounds("Title Back").is_some(), arrows);
        assert!(cx.debug_bounds("Title filename").unwrap().size.width >= px(56.));
    }
    let title = folder.workspace.read_with(cx, |workspace, _| {
        workspace
            .titlebar_item()
            .unwrap()
            .downcast::<Title>()
            .ok()
            .unwrap()
    });
    cx.simulate_resize(size(px(1100.), px(800.)));
    title.update(cx, |title, cx| {
        title.side = px(470.);
        cx.notify();
    });
    cx.run_until_parked();
    let name = cx.debug_bounds("Title filename").unwrap();
    assert!(name.left() >= px(470.) && name.right() <= px(630.) && name.size.width >= px(56.));
    assert!(cx.debug_bounds("Title Back").is_none());
    assert!(cx.debug_bounds("Title folder red").is_none());
    assert!(cx.debug_bounds("Title symbol one").is_none());
    cx.simulate_resize(size(px(1600.), px(800.)));
    cx.update(|_, cx| {
        SettingsStore::update_global(cx, |settings, cx| {
            settings.update_user_settings(cx, |content| {
                content.editor.toolbar.get_or_insert_default().breadcrumbs = Some(false);
            });
        })
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("Title file main.rs").is_some());
    assert!(cx.debug_bounds("Title symbol one").is_none());
    assert!(cx.debug_bounds("Title folder red").is_none());
}

struct Agents(FocusHandle);

impl EventEmitter<PanelEvent> for Agents {}

impl Focusable for Agents {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.0.clone()
    }
}

impl Render for Agents {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().track_focus(&self.0)
    }
}

impl Panel for Agents {
    fn persistent_name() -> &'static str {
        "AgentPanel"
    }
    fn panel_key() -> &'static str {
        Self::persistent_name()
    }
    fn position(&self, _: &Window, _: &App) -> DockPosition {
        DockPosition::Right
    }
    fn position_is_valid(&self, position: DockPosition) -> bool {
        position == DockPosition::Right
    }
    fn set_position(&mut self, _: DockPosition, _: &mut Window, _: &mut Context<Self>) {}
    fn default_size(&self, _: &Window, _: &App) -> Pixels {
        px(300.)
    }
    fn icon(&self, _: &Window, _: &App) -> Option<IconName> {
        None
    }
    fn icon_tooltip(&self, _: &Window, _: &App) -> Option<&'static str> {
        None
    }
    fn toggle_action(&self) -> Box<dyn Action> {
        Box::new(intendo_modes::ToggleMode)
    }
    fn activation_priority(&self) -> u32 {
        0
    }
}

#[gpui::test]
async fn ai_returns_the_path_and_arrows_to_the_pane(cx: &mut TestAppContext) {
    let (folder, cx) = folder(cx).await;
    folder.install_title(cx);
    folder.choose("lib.rs", Choice::Open, cx).await;
    folder.workspace.update_in(cx, |workspace, window, cx| {
        let agents = cx.new(|cx| Agents(cx.focus_handle()));
        workspace.add_panel(agents, window, cx);
    });
    for mode in [Mode::Ai, Mode::Editor] {
        folder.workspace.update_in(cx, |workspace, window, cx| {
            set_mode(workspace, mode, window, cx)
        });
        cx.run_until_parked();
        assert_eq!(
            cx.debug_bounds("Title file lib.rs").is_some(),
            mode == Mode::Editor
        );
        folder.check_controls(cx);
    }
}

#[gpui::test]
async fn an_image_and_a_diff_keep_their_toolbar(cx: &mut TestAppContext) {
    let (folder, cx) = folder(cx).await;
    folder
        .fs
        .create_dir(Path::new("/garden/.git"))
        .await
        .unwrap();
    cx.run_until_parked();
    folder.install_title(cx);
    let editor = folder.choose("lib.rs", Choice::Open, cx).await;
    let project = folder
        .workspace
        .read_with(cx, |workspace, _| workspace.project().clone());
    folder
        .fs
        .insert_file("/garden/image.ppm", b"P3\n1 1\n255\n0 0 0\n".to_vec())
        .await;
    cx.run_until_parked();
    let image = project
        .update(cx, |project, cx| {
            let path = project
                .project_path_for_absolute_path(Path::new("/garden/image.ppm"), cx)
                .unwrap();
            project.open_image(path, cx)
        })
        .await
        .unwrap();
    folder.workspace.update_in(cx, |workspace, window, cx| {
        let image = cx.new(|cx| image_viewer::ImageView::new(image, project.clone(), window, cx));
        workspace.add_item_to_active_pane(Box::new(image), None, true, window, cx);
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("Title file image.ppm").is_some());
    assert!(cx.debug_bounds("Title actions").is_none());
    assert!(cx.debug_bounds("Pane path").is_some());
    assert!(cx.debug_bounds("Quick actions").is_some());

    let buffer = editor.read_with(cx, |editor, cx| {
        editor.buffer().read(cx).as_singleton().unwrap()
    });
    let diff = project
        .update(cx, |project, cx| {
            project.open_uncommitted_diff(buffer.clone(), cx)
        })
        .await
        .unwrap();
    folder.workspace.update_in(cx, |workspace, window, cx| {
        let excerpts = cx.new(|cx| {
            let mut excerpts = MultiBuffer::new(Capability::ReadWrite);
            excerpts.set_excerpts_for_buffer(buffer, [Point::zero()..Point::new(1, 0)], 0, cx);
            excerpts.add_diff(diff, cx);
            excerpts.set_title("Changes".into(), cx);
            excerpts
        });
        let editor = cx.new(|cx| Editor::for_multibuffer(excerpts, Some(project), window, cx));
        workspace.add_item_to_active_pane(Box::new(editor), None, true, window, cx);
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("Title file Changes").is_some());
    assert!(cx.debug_bounds("Title actions").is_none());
    assert!(cx.debug_bounds("Pane path").is_some());
    assert!(cx.debug_bounds("Quick actions").is_some());
}
