use std::{
    ffi::OsString,
    path::{Path, PathBuf},
    rc::Rc,
    sync::Arc,
    time::{Duration, Instant},
};

use anyhow::{Result, anyhow};
use futures::channel::oneshot;
use gpui::{
    ActivityGuard, AnyWindowHandle, ClipboardItem, CursorStyle, ForegroundExecutor,
    PathPromptOptions, Platform, PlatformDisplay, PlatformInfo, PlatformKeyboardLayout,
    PlatformTextSystem, PlatformWindow, Task, WindowAppearance, WindowBounds, WindowParams, point,
    px,
};

pub(crate) fn platform(native: Rc<dyn Platform>) -> Rc<dyn Platform> {
    if super::requested() {
        Rc::new(Hidden(native))
    } else {
        native
    }
}

pub(super) fn resize(
    window: AnyWindowHandle,
    size: gpui::Size<gpui::Pixels>,
    cx: &mut gpui::VisualTestAppContext,
) -> Result<()> {
    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        static kCFRunLoopDefaultMode: *const std::ffi::c_void;
        fn CFRunLoopRunInMode(mode: *const std::ffi::c_void, seconds: f64, once: u8) -> i32;
    }

    cx.update_window(window, |_, window, _| window.resize(size))?;
    // MacWindow queues setContentSize on the native main queue, outside the test dispatcher.
    // One turn of the run loop isn't always enough for it.
    let give_up = Instant::now() + Duration::from_secs(2);
    loop {
        // SAFETY: this is the main thread, outside an App borrow, using CoreFoundation's own mode.
        unsafe { CFRunLoopRunInMode(kCFRunLoopDefaultMode, 0.01, 0) };
        let actual = cx.update_window(window, |_, window, cx| {
            window.bounds_changed(cx);
            window.viewport_size()
        })?;
        if actual == size {
            return Ok(());
        }
        anyhow::ensure!(
            Instant::now() < give_up,
            "requested {size:?}, got {actual:?}"
        );
    }
}

// VisualTestPlatform forwards window creation to macOS unchanged. Settings requests
// a focused, visible second window, and can activate it again after creation.
struct Hidden(Rc<dyn Platform>);

impl Platform for Hidden {
    fn open_window(
        &self,
        handle: AnyWindowHandle,
        mut options: WindowParams,
    ) -> Result<Box<dyn PlatformWindow>> {
        options.focus = false;
        options.show = false;
        let mut bounds = options.window_bounds.get_bounds();
        bounds.origin = point(px(-10000.), px(-10000.));
        options.window_bounds = WindowBounds::Windowed(bounds);
        self.0.open_window(handle, options)
    }

    fn platform_info(&self) -> PlatformInfo {
        self.0.platform_info()
    }
    fn foreground_executor(&self) -> ForegroundExecutor {
        self.0.foreground_executor()
    }
    fn text_system(&self) -> Arc<dyn PlatformTextSystem> {
        self.0.text_system()
    }
    fn displays(&self) -> Vec<Rc<dyn PlatformDisplay>> {
        self.0.displays()
    }
    fn primary_display(&self) -> Option<Rc<dyn PlatformDisplay>> {
        self.0.primary_display()
    }
    fn on_displays_changed(&self, callback: Box<dyn FnMut()>) {
        self.0.on_displays_changed(callback)
    }
    fn active_window(&self) -> Option<AnyWindowHandle> {
        None
    }
    fn window_appearance(&self) -> WindowAppearance {
        self.0.window_appearance()
    }
    fn app_path(&self) -> Result<PathBuf> {
        self.0.app_path()
    }
    fn path_for_auxiliary_executable(&self, name: &str) -> Result<PathBuf> {
        self.0.path_for_auxiliary_executable(name)
    }
    fn keyboard_layout(&self) -> Box<dyn PlatformKeyboardLayout> {
        self.0.keyboard_layout()
    }
    fn should_auto_hide_scrollbars(&self) -> bool {
        self.0.should_auto_hide_scrollbars()
    }

    fn run(&self, _: Box<dyn FnOnce()>) {}
    fn quit(&self) {}
    fn restart(&self, _: Option<PathBuf>, _: Vec<OsString>) {}
    fn activate(&self, _: bool) {}
    fn hide(&self) {}
    fn on_quit(&self, _: Box<dyn FnMut() -> bool>) {}
    fn on_reopen(&self, _: Box<dyn FnMut()>) {}
    fn on_keyboard_layout_change(&self, _: Box<dyn FnMut()>) {}
    fn set_cursor_style(&self, _: CursorStyle) {}
    fn hide_cursor_until_mouse_moves(&self) {}
    fn is_cursor_visible(&self) -> bool {
        true
    }
    fn open_url(&self, _: &str) {}
    fn on_open_urls(&self, _: Box<dyn FnMut(Vec<String>)>) {}
    fn register_url_scheme(&self, _: &str) -> Task<Result<()>> {
        Task::ready(Err(anyhow!("URL schemes are disabled in the trial")))
    }
    fn reveal_path(&self, _: &Path) {}
    fn open_with_system(&self, _: &Path) {}
    fn prompt_for_paths(
        &self,
        _: PathPromptOptions,
    ) -> oneshot::Receiver<Result<Option<Vec<PathBuf>>>> {
        cancelled_dialog()
    }
    fn prompt_for_new_path(
        &self,
        _: &Path,
        _: Option<&str>,
    ) -> oneshot::Receiver<Result<Option<PathBuf>>> {
        cancelled_dialog()
    }
    fn read_from_clipboard(&self) -> Option<ClipboardItem> {
        None
    }
    fn write_to_clipboard(&self, _: ClipboardItem) {}
    fn read_from_find_pasteboard(&self) -> Option<ClipboardItem> {
        None
    }
    fn write_to_find_pasteboard(&self, _: ClipboardItem) {}
    fn write_credentials(&self, _: &str, _: &str, _: &[u8]) -> Task<Result<()>> {
        Task::ready(Err(anyhow!("credential storage is disabled in the trial")))
    }
    fn read_credentials(&self, _: &str) -> Task<Result<Option<(String, Vec<u8>)>>> {
        Task::ready(Ok(None))
    }
    fn delete_credentials(&self, _: &str) -> Task<Result<()>> {
        Task::ready(Err(anyhow!("credential storage is disabled in the trial")))
    }
    fn prevent_idle_sleep(&self, _: &str) -> Task<Result<ActivityGuard>> {
        Task::ready(Err(anyhow!("sleep prevention is disabled in the trial")))
    }
}

fn cancelled_dialog<T>() -> oneshot::Receiver<Result<Option<T>>> {
    let (sender, receiver) = oneshot::channel();
    if sender.send(Ok(None)).is_err() {
        log::error!("the trial dialog closed before cancellation");
    }
    receiver
}
