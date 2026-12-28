use std::{cell::RefCell, rc::Rc};

use editor::{MultiBuffer, SelectionEffects};
use gpui::{StyleRefinement, WeakEntity, size};
use intendo_modes::{Mode, TitleBarCenter, set_mode};
use language::{Capability, Point};
use settings::Settings as _;
use workspace::{
    Pane, SaveIntent, TabBarSettings, ToolbarItemEvent, ToolbarItemLocation, ToolbarItemView,
    item::ItemHandle,
};

use super::*;
use crate::symbols::Symbols;

struct Title {
    workspace: WeakEntity<Workspace>,
    side: Pixels,
    after_menu: FocusHandle,
}

fn set_interface_size(font_size: f32, cx: &mut VisualTestContext) {
    cx.update(|_, cx| {
        SettingsStore::update_global(cx, |store, cx| {
            store.update_user_settings(cx, |settings| {
                settings.theme.ui_font_size = Some(font_size.into());
            });
        });
        cx.refresh_windows();
    });
}

impl Render for Title {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let center = self
            .workspace
            .upgrade()
            .and_then(|workspace| (cx.global::<TitleBarCenter>().0)(workspace.read(cx), cx));
        h_flex()
            .w_full()
            .h(ui::utils::platform_title_bar_height(window))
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
            .child(
                div()
                    .id("after-menu")
                    .track_focus(&self.after_menu)
                    .tab_index(0)
                    .flex_none()
                    .w(self.side),
            )
    }
}

struct Control<const RIGHT: bool>(&'static str);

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
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().debug_selector(|| self.0.into()).child(self.0)
    }
}

impl Folder {
    pub(super) fn install_title(&self, cx: &mut VisualTestContext) {
        // As in the app. Tests have a smaller one by default.
        set_interface_size(16., cx);
        cx.simulate_resize(size(px(1400.), px(800.)));
        cx.update(|window, cx| {
            register_title::<Title, Control<false>, Control<true>>(
                cx,
                |_, menu, _| menu,
                |_, menu, _| menu,
            );
            cx.bind_keys([
                gpui::KeyBinding::new("escape", menu::Cancel, Some("menu")),
                gpui::KeyBinding::new("down", menu::SelectNext, Some("menu")),
                gpui::KeyBinding::new("up", menu::SelectPrevious, Some("menu")),
                gpui::KeyBinding::new("enter", menu::Confirm, Some("menu")),
            ]);
            let pane = self.workspace.read(cx).active_pane();
            let toolbar = pane.read(cx).toolbar().clone();
            toolbar.update(cx, |toolbar, cx| {
                toolbar.add_item(cx.new(|_| Control::<false>("Pane path")), window, cx);
                toolbar.add_item(cx.new(|_| Control::<true>("Quick actions")), window, cx);
            });
            window
                .subscribe(
                    &self.workspace,
                    cx,
                    |_, event: &workspace::Event, window, cx| {
                        if let workspace::Event::PaneAdded(pane) = event {
                            let toolbar = pane.read(cx).toolbar().clone();
                            toolbar.update(cx, |toolbar, cx| {
                                toolbar.add_item(
                                    cx.new(|_| Control::<false>("Other path")),
                                    window,
                                    cx,
                                );
                                toolbar.add_item(
                                    cx.new(|_| Control::<true>("Other actions")),
                                    window,
                                    cx,
                                );
                            });
                        }
                    },
                )
                .detach();
        });
        self.install(cx);
        self.show_title(cx);
    }

    fn show_title(&self, cx: &mut VisualTestContext) {
        self.workspace.update_in(cx, |workspace, window, cx| {
            let title = cx.new(|cx| Title {
                workspace: workspace.weak_handle(),
                side: px(230.),
                after_menu: cx.focus_handle(),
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
    let field = cx.debug_bounds("Title field").unwrap();
    assert_eq!(field.size.height, px(24.));
    assert_eq!(
        field.center().y,
        cx.debug_bounds("Empty title space").unwrap().center().y
    );
    open_actions(cx);
    assert!(cx.debug_bounds("MENU_ITEM-Find a file").is_some());
    assert!(cx.debug_bounds("Quick actions").is_none());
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

fn open_actions(cx: &mut VisualTestContext) {
    click("Title actions", cx);
    focus_menu(cx);
}

/// A menu gets the keyboard two frames after it opened.
fn focus_menu(cx: &mut VisualTestContext) {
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
    assert!(cx.debug_bounds("Symbol one").is_some());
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
    assert!(cx.debug_bounds("Symbol one").is_none());
    click("Show Open", cx);
    settle(cx);
    assert!(cx.debug_bounds("Symbol one").is_some());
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
    assert!(cx.debug_bounds("Symbol one").is_none());
    assert!(cx.debug_bounds("Title symbol one").is_some());
    settle(cx);
    cx.dispatch_action(ShowOpenFiles);
    cx.run_until_parked();
    settle(cx);
    assert!(cx.debug_bounds("Symbol one").is_some());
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
    click("Symbol two", cx);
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
    assert!(!left.read_with(cx, |pane, _| pane.shows_nav_history_buttons()));
    click("Symbol two", cx);
    assert!(right.read_with(cx, |pane, _| pane.can_navigate_backward()));
    let back = cx.debug_bounds("Title Back").unwrap().center();
    cx.simulate_mouse_down(back, gpui::MouseButton::Left, Modifiers::none());
    cx.update(|window, cx| window.focus(&editor.focus_handle(cx), cx));
    cx.run_until_parked();
    assert!(cx.debug_bounds("Title file lib.rs").is_some());
    assert!(!right.read_with(cx, |pane, _| pane.shows_nav_history_buttons()));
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
async fn the_symbol_arrow_follows_a_short_filename(cx: &mut TestAppContext) {
    let (folder, cx) = folder(cx).await;
    folder.install_title(cx);
    folder
        .fs
        .insert_file("/garden/red/a.rs", b"fn one() {}\n".to_vec())
        .await;
    cx.run_until_parked();
    folder.choose("red/a.rs", Choice::Open, cx).await;
    let name = cx.debug_bounds("Title filename").unwrap();
    let symbol = cx.debug_bounds("Title symbol one").unwrap();
    assert!(name.size.width < px(56.));
    assert!((px(0.)..=px(6.)).contains(&(symbol.left() - name.right())));
}

#[gpui::test]
async fn a_short_filename_leaves_its_folder_whole(cx: &mut TestAppContext) {
    let (folder, cx) = folder(cx).await;
    folder.install_title(cx);
    let contest = Path::new("/garden/contest");
    folder.fs.create_dir(contest).await.unwrap();
    let mut widths = Vec::new();
    for name in ["a.rs", "a_much_longer_name.rs"] {
        let path = format!("/garden/contest/{name}");
        folder.fs.insert_file(path, Vec::new()).await;
        cx.run_until_parked();
        let path = format!("contest/{name}");
        folder.choose(&path, Choice::Open, cx).await;
        widths.push(cx.debug_bounds("Title folder contest").unwrap().size.width);
    }
    assert_eq!(widths[0], widths[1]);
}

#[gpui::test]
async fn the_field_fits_the_title_at_small_and_large_interface_sizes(cx: &mut TestAppContext) {
    let (folder, cx) = folder(cx).await;
    folder.install_title(cx);
    folder.choose("red/main.rs", Choice::Open, cx).await;
    for font_size in [13_f32, 20.] {
        set_interface_size(font_size, cx);
        cx.simulate_resize(size(px(1400.), px(800.)));
        cx.run_until_parked();
        let title = cx.debug_bounds("Empty title space").unwrap();
        let field = cx.debug_bounds("Title field").unwrap();
        assert!(title.top() <= field.top() && field.bottom() <= title.bottom());
        let height = rems_from_px(24_f32).to_pixels(px(font_size));
        let width = rems_from_px(560_f32).to_pixels(px(font_size));
        assert!((field.size.height - height).abs() <= px(1.));
        assert!((field.size.width - width).abs() <= px(1.));

        cx.simulate_resize(size(px(900.), px(800.)));
        cx.run_until_parked();
        assert_eq!(
            cx.debug_bounds("Title symbol one").is_some(),
            font_size == 13.
        );
        assert_eq!(
            cx.debug_bounds("Title folder red").is_some(),
            font_size == 13.
        );
        assert!(cx.debug_bounds("Title Back").is_some());
    }
}

#[gpui::test]
async fn the_symbol_folder_and_arrows_give_way_before_the_file(cx: &mut TestAppContext) {
    let (folder, cx) = folder(cx).await;
    folder.install_title(cx);
    folder
        .fs
        .insert_file("/garden/red/long_file_name.rs", b"fn one() {}\n".to_vec())
        .await;
    cx.run_until_parked();
    folder
        .choose("red/long_file_name.rs", Choice::Open, cx)
        .await;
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
    assert!(cx.debug_bounds("Title file long_file_name.rs").is_some());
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
async fn ai_returns_the_path_and_arrows_to_both_panes(cx: &mut TestAppContext) {
    let (folder, cx) = folder(cx).await;
    folder.install_title(cx);
    folder.choose("lib.rs", Choice::Open, cx).await;
    let first = folder.pane(cx);
    folder
        .workspace
        .update_in(cx, |workspace, window, cx| {
            workspace.split_and_clone(first.clone(), SplitDirection::Right, window, cx)
        })
        .await
        .unwrap();
    cx.run_until_parked();
    let second = folder.pane(cx);
    assert_ne!(first, second);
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
        assert_eq!(cx.debug_bounds("Other path").is_some(), mode == Mode::Ai);
        assert_eq!(cx.debug_bounds("Other actions").is_some(), mode == Mode::Ai);
        assert_eq!(
            first.read_with(cx, |pane, _| pane.shows_nav_history_buttons()),
            mode == Mode::Ai
        );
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

#[gpui::test]
async fn the_keyboard_opens_editor_actions_and_escape_returns_to_text(cx: &mut TestAppContext) {
    let (folder, cx) = folder(cx).await;
    folder.install_title(cx);
    let editor = folder.choose("lib.rs", Choice::Open, cx).await;
    let after = folder.workspace.read_with(cx, |workspace, cx| {
        workspace
            .titlebar_item()
            .unwrap()
            .downcast::<Title>()
            .ok()
            .unwrap()
            .read(cx)
            .after_menu
            .clone()
    });
    cx.update(|window, cx| {
        window.focus(&after, cx);
        window.focus_prev(cx);
    });
    cx.run_until_parked();
    cx.simulate_keystrokes("enter");
    cx.simulate_event(gpui::KeyUpEvent {
        keystroke: gpui::Keystroke::parse("enter").unwrap(),
    });
    focus_menu(cx);
    assert!(cx.debug_bounds("MENU_ITEM-Find a file").is_some());
    cx.simulate_keystrokes("down escape");
    cx.run_until_parked();
    assert!(cx.debug_bounds("MENU_ITEM-Find a file").is_none());
    cx.update(|window, cx| assert!(editor.focus_handle(cx).is_focused(window)));
}

#[gpui::test]
async fn editor_controls_reach_the_editor_after_the_submenu_takes_focus(cx: &mut TestAppContext) {
    let (folder, cx) = folder(cx).await;
    folder.install_title(cx);
    let editor = folder.choose("lib.rs", Choice::Open, cx).await;
    let before = editor.read_with(cx, |editor, cx| editor.line_numbers_enabled(cx));
    open_actions(cx);
    cx.dispatch_action(menu::SelectLast);
    cx.simulate_keystrokes("up enter");
    cx.run_until_parked();
    let wrap = cx.debug_bounds("MENU_ITEM-Wrap lines").unwrap();
    let numbers = cx.debug_bounds("MENU_ITEM-Line numbers").unwrap();
    assert_eq!(wrap.left(), numbers.left());
    cx.simulate_keystrokes("down enter");
    cx.run_until_parked();
    assert_ne!(
        editor.read_with(cx, |editor, cx| editor.line_numbers_enabled(cx)),
        before
    );
    cx.update(|window, cx| assert!(editor.focus_handle(cx).is_focused(window)));
}

#[gpui::test]
async fn the_menu_switches_tabs_and_opens_the_full_list_from_project(cx: &mut TestAppContext) {
    let (folder, cx) = folder(cx).await;
    folder.install_title(cx);
    folder.choose("lib.rs", Choice::Open, cx).await;
    folder.choose("apple.rs", Choice::Open, cx).await;
    for (entry, visible) in [
        ("MENU_ITEM-Hide tabs", false),
        ("MENU_ITEM-Show tabs", true),
    ] {
        open_actions(cx);
        click(entry, cx);
        cx.update(|_, cx| assert_eq!(TabBarSettings::get_global(cx).show, visible));
        assert_eq!(cx.debug_bounds("TAB-1").is_some(), visible);
    }
    click("Show Project", cx);
    open_actions(cx);
    click("MENU_ITEM-All open files", cx);
    assert_eq!(folder.visible(cx), Some("OpenFiles"));
    assert!(cx.debug_bounds("All open files").is_none());
    assert!(cx.debug_bounds("File lib.rs").is_some());
    assert!(cx.debug_bounds("File apple.rs").is_some());
}

#[gpui::test]
async fn switching_focus_keeps_both_editors_and_their_tabs_in_place(cx: &mut TestAppContext) {
    let (folder, cx) = folder(cx).await;
    folder.install_title(cx);
    folder.choose("apple.rs", Choice::Open, cx).await;
    let first = folder.choose("lib.rs", Choice::Open, cx).await;
    let left = folder.pane(cx);
    folder
        .workspace
        .update_in(cx, |workspace, window, cx| {
            workspace.split_and_clone(left.clone(), SplitDirection::Right, window, cx)
        })
        .await
        .unwrap();
    cx.run_until_parked();
    let second = folder.active(cx);
    let right = folder.pane(cx);
    let layout = |cx: &mut VisualTestContext| {
        assert!(cx.debug_bounds("Pane path").is_none());
        assert!(cx.debug_bounds("Other path").is_none());
        (
            first.read_with(cx, |editor, _| *editor.last_bounds().unwrap()),
            second.read_with(cx, |editor, _| *editor.last_bounds().unwrap()),
            cx.debug_bounds("TAB-0").unwrap(),
            cx.debug_bounds("TAB-1").unwrap(),
        )
    };
    let before = layout(cx);
    cx.update(|window, cx| window.focus(&first.focus_handle(cx), cx));
    cx.run_until_parked();
    assert_eq!(folder.pane(cx), left);
    assert_eq!(layout(cx), before);

    let selected = folder.choose("red/main.rs", Choice::Open, cx).await;
    open_actions(cx);
    click("MENU_ITEM-Split right", cx);
    let new_pane = folder.pane(cx);
    assert_ne!(new_pane, left);
    assert_ne!(new_pane, right);
    assert_eq!(
        folder
            .workspace
            .read_with(cx, |workspace, _| workspace.panes().len()),
        3
    );
    assert!(cx.debug_bounds("Title file main.rs").is_some());
    assert_eq!(
        folder
            .active(cx)
            .read_with(cx, |editor, cx| editor.buffer().read(cx).as_singleton()),
        selected.read_with(cx, |editor, cx| editor.buffer().read(cx).as_singleton())
    );
}

#[gpui::test]
async fn a_background_split_keeps_search_controls_and_restores_file_paths_without_tabs(
    cx: &mut TestAppContext,
) {
    let (folder, cx) = folder(cx).await;
    folder.install_title(cx);
    let editor = folder.choose("lib.rs", Choice::Open, cx).await;
    let left = folder.pane(cx);
    let right = folder.workspace.update_in(cx, |workspace, window, cx| {
        let pane = workspace.split_pane(left.clone(), SplitDirection::Right, window, cx);
        let buffer = editor.read(cx).buffer().read(cx).as_singleton().unwrap();
        let project = workspace.project().clone();
        let file =
            cx.new(|cx| Editor::for_buffer(buffer.clone(), Some(project.clone()), window, cx));
        let results = cx.new(|cx| {
            let mut results = MultiBuffer::new(Capability::ReadOnly);
            results.set_excerpts_for_buffer(buffer, [Point::zero()..Point::new(1, 0)], 0, cx);
            results.set_title("Search results".into(), cx);
            results
        });
        let search = cx.new(|cx| Editor::for_multibuffer(results, Some(project), window, cx));
        pane.update(cx, |pane, cx| {
            pane.add_item(Box::new(file), false, false, None, window, cx);
            pane.add_item(Box::new(search), false, false, None, window, cx);
        });
        window.focus(&editor.focus_handle(cx), cx);
        pane
    });
    cx.run_until_parked();
    assert_eq!(folder.pane(cx), left);
    assert!(!right.read_with(cx, |pane, _| pane.shows_nav_history_buttons()));
    assert!(cx.debug_bounds("Other path").is_some());
    assert!(cx.debug_bounds("Other actions").is_some());
    right.update_in(cx, |pane, window, cx| {
        pane.activate_item(0, false, false, window, cx)
    });
    cx.run_until_parked();
    assert_eq!(folder.pane(cx), left);
    assert!(cx.debug_bounds("Other path").is_none());
    assert!(cx.debug_bounds("Other actions").is_none());
    hide_tabs(cx);
    assert!(cx.debug_bounds("Pane path").is_some());
    assert!(cx.debug_bounds("Other path").is_some());
    folder.workspace.update_in(cx, Workspace::join_all_panes);
    cx.run_until_parked();
    assert!(cx.debug_bounds("Pane path").is_none());
}

#[gpui::test]
async fn shrinking_the_window_reveals_the_whole_active_tab(cx: &mut TestAppContext) {
    let (folder, cx) = folder(cx).await;
    folder.install_title(cx);
    for name in ["red/main.rs", "blue/main.rs", "lib.rs", "apple.rs"] {
        folder.choose(name, Choice::Open, cx).await;
    }
    cx.simulate_resize(size(px(650.), px(800.)));
    cx.run_until_parked();
    let tab = cx.debug_bounds("TAB-3").unwrap();
    let editor = folder
        .active(cx)
        .read_with(cx, |editor, _| *editor.last_bounds().unwrap());
    assert!(tab.left() >= editor.left());
    assert!(tab.right() <= cx.debug_bounds("ICON-Plus").unwrap().left());
}
