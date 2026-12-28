use std::{
    cell::{Cell, RefCell},
    path::Path,
    rc::{Rc, Weak},
    sync::Arc,
};

use anyhow::Result;
use futures::channel::oneshot;
use gpui::{
    A11yCallbacks, AnyWindowHandle, BgraImage, Bounds, Capslock, Corners, Decorations,
    DispatchEventResult, DisplayId, ExternalDragPayload, GpuSpecs, KeyDownEvent,
    KeybindingKeystroke, Modifiers, NativeViewId, Pixels, PlatformAtlas, PlatformDisplay,
    PlatformInput, PlatformInputHandler, PlatformWindow, Point, PromptButton, PromptLevel,
    RequestFrameOptions, ResizeEdge, Scene, Size, SystemWindowTab, TextInputConfiguration,
    TextInputStateChange, WindowAppearance, WindowBackgroundAppearance, WindowBounds,
    WindowControlArea, WindowControls, WindowDecorations, WindowInsets, WindowVisibility,
    accesskit, point, px,
};
use raw_window_handle::{
    DisplayHandle, HandleError, HasDisplayHandle, HasWindowHandle, WindowHandle,
};

#[derive(Default)]
pub(crate) struct Windows {
    opened: RefCell<Vec<Weak<Input>>>,
}

pub(super) struct Input {
    pub handle: AnyWindowHandle,
    pub mouse: Cell<Point<Pixels>>,
    reported_active: Cell<bool>,
    on_activation: RefCell<Option<Box<dyn FnMut(bool)>>>,
}

impl Windows {
    pub(super) fn open(
        &self,
        handle: AnyWindowHandle,
        native: Box<dyn PlatformWindow>,
    ) -> Box<dyn PlatformWindow> {
        let input = Rc::new(Input {
            handle,
            mouse: Cell::new(point(px(-1.), px(-1.))),
            reported_active: Cell::new(true),
            on_activation: RefCell::default(),
        });
        self.opened.borrow_mut().push(Rc::downgrade(&input));
        Box::new(HiddenWindow { native, input })
    }

    pub(super) fn front(&self) -> Option<Rc<Input>> {
        self.opened.borrow().iter().rev().find_map(Weak::upgrade)
    }

    // GPUI's activation callback updates the app, which is still borrowed at open and close.
    pub(super) fn sync_focus(&self) {
        let mut opened = self.opened.borrow_mut();
        opened.retain(|window| window.strong_count() > 0);
        let windows = opened.iter().filter_map(Weak::upgrade).collect::<Vec<_>>();
        drop(opened);
        for window in &windows {
            let active = windows
                .last()
                .is_some_and(|front| front.handle == window.handle);
            if window.reported_active.replace(active) != active
                && let Some(callback) = window.on_activation.borrow_mut().as_mut()
            {
                callback(active);
            }
        }
    }
}

struct HiddenWindow {
    native: Box<dyn PlatformWindow>,
    input: Rc<Input>,
}

impl HasWindowHandle for HiddenWindow {
    fn window_handle(&self) -> Result<WindowHandle<'_>, HandleError> {
        self.native.window_handle()
    }
}

impl HasDisplayHandle for HiddenWindow {
    fn display_handle(&self) -> Result<DisplayHandle<'_>, HandleError> {
        self.native.display_handle()
    }
}

impl PlatformWindow for HiddenWindow {
    fn is_active(&self) -> bool {
        self.input.reported_active.get()
    }
    fn on_active_status_change(&self, callback: Box<dyn FnMut(bool)>) {
        self.input.on_activation.replace(Some(callback));
    }
    fn activate(&self) {}
    fn request_attention(&self) {}
    fn modifiers(&self) -> Modifiers {
        Modifiers::default()
    }
    fn capslock(&self) -> Capslock {
        Capslock::default()
    }
    fn mouse_position(&self) -> Point<Pixels> {
        self.input.mouse.get()
    }
    fn is_hovered(&self) -> bool {
        true
    }
    fn on_hover_status_change(&self, _: Box<dyn FnMut(bool)>) {}

    fn bounds(&self) -> Bounds<Pixels> {
        self.native.bounds()
    }
    fn is_maximized(&self) -> bool {
        self.native.is_maximized()
    }
    fn window_bounds(&self) -> WindowBounds {
        self.native.window_bounds()
    }
    fn content_size(&self) -> Size<Pixels> {
        self.native.content_size()
    }
    fn visual_viewport_bounds(&self) -> Bounds<Pixels> {
        self.native.visual_viewport_bounds()
    }
    fn on_visual_viewport_changed(&self, callback: Box<dyn FnMut()>) {
        self.native.on_visual_viewport_changed(callback)
    }
    fn prepare_frame(&self) -> bool {
        self.native.prepare_frame()
    }
    fn resize(&mut self, size: Size<Pixels>) {
        self.native.resize(size)
    }
    fn set_bounds(&mut self, bounds: Bounds<Pixels>, display_id: Option<DisplayId>) {
        self.native.set_bounds(bounds, display_id)
    }
    fn scale_factor(&self) -> f32 {
        self.native.scale_factor()
    }
    fn appearance(&self) -> WindowAppearance {
        self.native.appearance()
    }
    fn display(&self) -> Option<Rc<dyn PlatformDisplay>> {
        self.native.display()
    }
    fn set_input_handler(&mut self, input_handler: PlatformInputHandler) {
        self.native.set_input_handler(input_handler)
    }
    fn take_input_handler(&mut self) -> Option<PlatformInputHandler> {
        self.native.take_input_handler()
    }
    fn set_text_input_configuration(&mut self, configuration: TextInputConfiguration) {
        self.native.set_text_input_configuration(configuration)
    }
    fn prompt(
        &self,
        level: PromptLevel,
        msg: &str,
        detail: Option<&str>,
        answers: &[PromptButton],
    ) -> Option<oneshot::Receiver<usize>> {
        self.native.prompt(level, msg, detail, answers)
    }
    fn visibility(&self) -> WindowVisibility {
        self.native.visibility()
    }
    fn background_appearance(&self) -> WindowBackgroundAppearance {
        self.native.background_appearance()
    }
    fn set_title(&mut self, title: &str) {
        self.native.set_title(title)
    }
    fn set_background_appearance(&self, background_appearance: WindowBackgroundAppearance) {
        self.native.set_background_appearance(background_appearance)
    }
    fn minimize(&self) {
        self.native.minimize()
    }
    fn zoom(&self) {
        self.native.zoom()
    }
    fn toggle_fullscreen(&self) {
        self.native.toggle_fullscreen()
    }
    fn is_fullscreen(&self) -> bool {
        self.native.is_fullscreen()
    }
    fn debug_state(&self) -> serde_json::Value {
        self.native.debug_state()
    }
    fn frame_waker(&self) -> Option<Rc<dyn Fn()>> {
        self.native.frame_waker()
    }
    fn on_request_frame(&self, callback: Box<dyn FnMut(RequestFrameOptions)>) {
        self.native.on_request_frame(callback)
    }
    fn on_input(&self, callback: Box<dyn FnMut(PlatformInput) -> DispatchEventResult>) {
        self.native.on_input(callback)
    }
    fn on_visibility_change(&self, callback: Box<dyn FnMut(WindowVisibility)>) {
        self.native.on_visibility_change(callback)
    }
    fn on_resize(&self, callback: Box<dyn FnMut(Size<Pixels>, f32)>) {
        self.native.on_resize(callback)
    }
    fn on_moved(&self, callback: Box<dyn FnMut()>) {
        self.native.on_moved(callback)
    }
    fn on_display_changed(&self, callback: Box<dyn FnMut()>) {
        self.native.on_display_changed(callback)
    }
    fn on_should_close(&self, callback: Box<dyn FnMut() -> bool>) {
        self.native.on_should_close(callback)
    }
    fn on_hit_test_window_control(&self, callback: Box<dyn FnMut() -> Option<WindowControlArea>>) {
        self.native.on_hit_test_window_control(callback)
    }
    fn on_close(&self, callback: Box<dyn FnOnce()>) {
        self.native.on_close(callback)
    }
    unsafe fn attach_native_view(
        &self,
        id: NativeViewId,
        view: std::ptr::NonNull<std::ffi::c_void>,
    ) -> Option<Box<dyn std::any::Any>> {
        // SAFETY: The caller guarantees the view is live and unattached. We pass it straight through.
        unsafe { self.native.attach_native_view(id, view) }
    }
    fn set_focused_native_view(&self, id: Option<NativeViewId>) {
        self.native.set_focused_native_view(id)
    }
    fn on_hit_test_native_view(
        &self,
        callback: Box<dyn FnMut(Point<Pixels>) -> Option<NativeViewId>>,
    ) {
        self.native.on_hit_test_native_view(callback)
    }
    fn on_native_view_focused(&self, callback: Box<dyn FnMut(NativeViewId)>) {
        self.native.on_native_view_focused(callback)
    }
    fn on_key_down_before_native_view(&self, callback: Box<dyn FnMut(KeyDownEvent) -> bool>) {
        self.native.on_key_down_before_native_view(callback)
    }
    fn on_appearance_changed(&self, callback: Box<dyn FnMut()>) {
        self.native.on_appearance_changed(callback)
    }
    fn on_button_layout_changed(&self, callback: Box<dyn FnMut()>) {
        self.native.on_button_layout_changed(callback)
    }
    fn draw(&self, scene: &Scene) {
        self.native.draw(scene)
    }
    fn schedule_frame(&self) {
        self.native.schedule_frame()
    }
    fn sprite_atlas(&self) -> Arc<dyn PlatformAtlas> {
        self.native.sprite_atlas()
    }
    fn is_subpixel_rendering_supported(&self) -> bool {
        self.native.is_subpixel_rendering_supported()
    }
    fn get_title(&self) -> String {
        self.native.get_title()
    }
    fn tabbed_windows(&self) -> Option<Vec<SystemWindowTab>> {
        self.native.tabbed_windows()
    }
    fn tab_bar_visible(&self) -> bool {
        self.native.tab_bar_visible()
    }
    fn set_edited(&mut self, edited: bool) {
        self.native.set_edited(edited)
    }
    fn set_document_path(&self, path: Option<&Path>) {
        self.native.set_document_path(path)
    }
    fn can_preview_files(&self) -> bool {
        self.native.can_preview_files()
    }
    fn preview_file(&self, path: &Path, dismiss_keystrokes: Vec<KeybindingKeystroke>) {
        self.native.preview_file(path, dismiss_keystrokes)
    }
    fn toggle_simple_fullscreen(&self) {
        self.native.toggle_simple_fullscreen()
    }
    fn is_simple_fullscreen(&self) -> bool {
        self.native.is_simple_fullscreen()
    }
    fn set_traffic_light_position(&self, position: Point<Pixels>) {
        self.native.set_traffic_light_position(position)
    }
    fn set_native_titlebar_visibility(&self, visible: bool) {
        self.native.set_native_titlebar_visibility(visible)
    }
    fn show_character_palette(&self) {
        self.native.show_character_palette()
    }
    fn titlebar_double_click(&self, is_resizable: bool, is_minimizable: bool) {
        self.native
            .titlebar_double_click(is_resizable, is_minimizable)
    }
    fn on_move_tab_to_new_window(&self, callback: Box<dyn FnMut()>) {
        self.native.on_move_tab_to_new_window(callback)
    }
    fn on_merge_all_windows(&self, callback: Box<dyn FnMut()>) {
        self.native.on_merge_all_windows(callback)
    }
    fn on_select_previous_tab(&self, callback: Box<dyn FnMut()>) {
        self.native.on_select_previous_tab(callback)
    }
    fn on_select_next_tab(&self, callback: Box<dyn FnMut()>) {
        self.native.on_select_next_tab(callback)
    }
    fn on_toggle_tab_bar(&self, callback: Box<dyn FnMut()>) {
        self.native.on_toggle_tab_bar(callback)
    }
    fn merge_all_windows(&self) {
        self.native.merge_all_windows()
    }
    fn move_tab_to_new_window(&self) {
        self.native.move_tab_to_new_window()
    }
    fn toggle_window_tab_overview(&self) {
        self.native.toggle_window_tab_overview()
    }
    fn set_tabbing_identifier(&self, identifier: Option<String>) {
        self.native.set_tabbing_identifier(identifier)
    }
    fn native_window_state(&self) -> Option<Vec<u8>> {
        self.native.native_window_state()
    }
    fn restore_native_window_state(&self, state: &[u8]) {
        self.native.restore_native_window_state(state)
    }
    fn show_window_menu(&self, position: Point<Pixels>) {
        self.native.show_window_menu(position)
    }
    fn inner_window_bounds(&self) -> WindowBounds {
        self.native.inner_window_bounds()
    }
    fn request_decorations(&self, decorations: WindowDecorations) {
        self.native.request_decorations(decorations)
    }
    fn start_window_move(&self) {
        self.native.start_window_move()
    }
    fn can_start_external_drag(&self) -> bool {
        self.native.can_start_external_drag()
    }
    fn start_external_drag(&self, payload: &ExternalDragPayload) -> bool {
        self.native.start_external_drag(payload)
    }
    fn start_window_resize(&self, edge: ResizeEdge) {
        self.native.start_window_resize(edge)
    }
    fn set_exclusive_zone(&self, zone: Pixels) {
        self.native.set_exclusive_zone(zone)
    }
    fn set_input_region(&self, region: Option<&[Bounds<Pixels>]>) {
        self.native.set_input_region(region)
    }
    fn window_decorations(&self) -> Decorations {
        self.native.window_decorations()
    }
    fn set_app_id(&mut self, app_id: &str) {
        self.native.set_app_id(app_id)
    }
    fn map_window(&mut self) -> Result<()> {
        self.native.map_window()
    }
    fn window_controls(&self) -> WindowControls {
        self.native.window_controls()
    }
    fn set_client_inset(&self, inset: Pixels) {
        self.native.set_client_inset(inset)
    }
    fn set_client_corner_radii(&self, radii: Corners<Pixels>) {
        self.native.set_client_corner_radii(radii)
    }
    fn gpu_specs(&self) -> Option<GpuSpecs> {
        self.native.gpu_specs()
    }
    fn update_ime_position(&self, bounds: Bounds<Pixels>) {
        self.native.update_ime_position(bounds)
    }
    fn insets(&self) -> WindowInsets {
        self.native.insets()
    }
    fn on_insets_changed(&self, callback: Box<dyn FnMut(WindowInsets)>) {
        self.native.on_insets_changed(callback)
    }
    fn set_back_handler(&self, callback: Box<dyn FnMut()>) {
        self.native.set_back_handler(callback)
    }
    fn set_back_enabled(&self, enabled: bool) {
        self.native.set_back_enabled(enabled)
    }
    fn show_soft_keyboard(&self) {
        self.native.show_soft_keyboard()
    }
    fn hide_soft_keyboard(&self) {
        self.native.hide_soft_keyboard()
    }
    fn text_input_state_changed(&self, change: TextInputStateChange) {
        self.native.text_input_state_changed(change)
    }
    fn play_system_bell(&self) {
        self.native.play_system_bell()
    }
    fn a11y_init(&self, callbacks: A11yCallbacks) {
        self.native.a11y_init(callbacks)
    }
    fn a11y_tree_update(&self, tree_update: accesskit::TreeUpdate) {
        self.native.a11y_tree_update(tree_update)
    }
    fn a11y_update_window_bounds(&self) {
        self.native.a11y_update_window_bounds()
    }
    fn render_to_image(&self, scene: &Scene) -> Result<BgraImage> {
        self.native.render_to_image(scene)
    }
}
