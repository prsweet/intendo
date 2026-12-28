//! Drive a real project off screen. Each line on stdin gets an ok or error reply.

mod hidden;
mod startup;
mod trial;
mod window;

use std::io::BufRead as _;
use std::sync::mpsc::{TryRecvError, channel};
use std::time::Instant;

use gpui::{MouseButton, PinchEvent, ScrollDelta, ScrollEvent, TouchPhase};
use util::paths::PathWithPosition;

use super::*;
use crate::intendo;
use window::Windows;

pub(crate) use hidden::platform;
pub(crate) use trial::{prepare, requested};

const HELP: &str = "one of: open <path>[:line] | size <width> <height> | appearance light|dark | \
    click <x> <y> | move <x> <y> | drag <x> <y> <to x> <to y> | scroll <x> <y> <by> | \
    pinch <x> <y> <by> | key <keystrokes> | type <text> | action <name> [json] | \
    wait <seconds> | picture <name> | help | quit";

struct Trial {
    window: WindowHandle<MultiWorkspace>,
    project_path: PathBuf,
    pictures: PathBuf,
}

pub(crate) fn stdout_is_a_pty() -> bool {
    // The trial has no log file to open.
    true
}

pub(crate) fn handle_open_request(_: intendo::OpenRequest, _: Arc<AppState>, _: &mut App) {
    eprintln!("error external open requests are disabled in the trial");
}

pub(crate) async fn restore_or_create_workspace(
    _: Arc<AppState>,
    _: &mut gpui::AsyncApp,
) -> Result<()> {
    anyhow::bail!("workspace restoration is disabled in the trial")
}

pub(crate) fn try_by_hand(
    app_state: Arc<AppState>,
    windows: &Windows,
    cx: &mut VisualTestAppContext,
) -> Result<()> {
    cx.background_executor.allow_parking();
    let app = startup::open(app_state, cx)?;
    cx.background_executor.forbid_parking();
    settle(cx);
    let (sender, lines) = channel();
    std::thread::spawn(move || {
        for line in std::io::stdin().lock().lines().map_while(Result::ok) {
            if sender.send(line).is_err() {
                return;
            }
        }
    });
    println!("ok, {HELP}");
    let mut last = Instant::now();
    loop {
        match lines.try_recv() {
            Ok(line) if line.trim() == "quit" => return Ok(()),
            Ok(line) => match app.obey(&line, windows, cx) {
                Ok(()) => println!("ok {line}"),
                Err(error) => println!("error {error:#}"),
            },
            Err(TryRecvError::Empty) => {}
            Err(TryRecvError::Disconnected) => return Ok(()),
        }
        let passed = last.elapsed();
        last = Instant::now();
        pass_frame(Duration::from_millis(10), passed, windows, cx);
    }
}

/// Nothing asks the hidden window for frames, so what waits for its next one is run here.
/// A menu takes the keyboard that way.
fn pass_frame(real: Duration, shown: Duration, windows: &Windows, cx: &mut VisualTestAppContext) {
    pass_time(real, shown, cx);
    windows.sync_focus();
    for window in cx.read(|cx| cx.windows()) {
        cx.update_window(window, |_, window, cx| window.simulate_next_frame(cx))
            .log_err();
    }
}

impl Trial {
    fn open_file(&self, input: &str, cx: &mut VisualTestAppContext) -> Result<()> {
        let target = PathWithPosition::parse_str(input);
        let path = self
            .project_path
            .join(target.path)
            .canonicalize()
            .with_context(|| format!("opening {input}"))?;
        anyhow::ensure!(
            path.starts_with(&self.project_path) && path.is_file(),
            "expected a file inside the project"
        );
        let workspace = self
            .window
            .read_with(cx, |root, _| root.workspace().clone())?;
        let open = cx.update_window(self.window.into(), |_, window, cx| {
            workspace.update(cx, |workspace, cx| {
                workspace.open_abs_path(path, workspace::OpenOptions::default(), window, cx)
            })
        })?;
        cx.background_executor.allow_parking();
        let item = cx.foreground_executor.block_test(open);
        cx.background_executor.forbid_parking();
        let item = item?;
        if let Some(line) = target.row {
            let editor = item
                .downcast::<editor::Editor>()
                .context("line numbers require a text file")?;
            cx.update_window(self.window.into(), |_, window, cx| {
                editor.update(cx, |editor, cx| {
                    let buffer = editor
                        .buffer()
                        .read(cx)
                        .as_singleton()
                        .context("expected a single file")?;
                    let snapshot = buffer.read(cx).snapshot();
                    let point = snapshot.point_from_external_input(line.saturating_sub(1), 0);
                    editor.go_to_singleton_buffer_point(point, window, cx);
                    anyhow::Ok(())
                })
            })??;
        }
        Ok(())
    }

    fn obey(&self, line: &str, windows: &Windows, cx: &mut VisualTestAppContext) -> Result<()> {
        let input = windows.front().context("no open trial window")?;
        let window = input.handle;
        let (command, rest) = line.trim().split_once(' ').unwrap_or((line.trim(), ""));
        let numbers = || {
            let numbers = rest.split_whitespace().map(str::parse::<f32>);
            numbers.collect::<Result<Vec<_>, _>>().context(HELP)
        };
        match command {
            "help" => println!("{HELP}"),
            "open" => self.open_file(rest, cx)?,
            "size" => {
                let dimensions = numbers()?;
                let [width, height] = dimensions.as_slice() else {
                    anyhow::bail!("size <width> <height>");
                };
                anyhow::ensure!(
                    width.is_finite() && *width > 0. && height.is_finite() && *height > 0.,
                    "expected positive dimensions"
                );
                hidden::resize(window, size(px(*width), px(*height)), cx)?;
            }
            "appearance" => {
                let appearance = match rest.trim() {
                    "light" => theme::Appearance::Light,
                    "dark" => theme::Appearance::Dark,
                    _ => anyhow::bail!("appearance light|dark"),
                };
                cx.update(|cx| {
                    theme::SystemAppearance::global_mut(cx).0 = appearance;
                    theme_settings::reload_theme(cx);
                    theme_settings::reload_icon_theme(cx);
                });
            }
            "click" | "move" => {
                let position = position(&numbers()?)?;
                input.mouse.set(position);
                cx.simulate_mouse_move(window, position, None, Modifiers::default());
                if command == "click" {
                    cx.simulate_click(window, position, Modifiers::default());
                }
            }
            "drag" => {
                let numbers = numbers()?;
                let from = position(&numbers)?;
                let to = position(numbers.get(2..).context(HELP)?)?;
                let button = MouseButton::Left;
                input.mouse.set(from);
                cx.simulate_mouse_move(window, from, None, Modifiers::default());
                cx.simulate_mouse_down(window, from, button, Modifiers::default());
                // The first move begins to drag, and only the next one is where to.
                for position in [(from + to) * 0.5, to] {
                    input.mouse.set(position);
                    cx.simulate_mouse_move(window, position, button, Modifiers::default());
                }
                cx.simulate_mouse_up(window, to, button, Modifiers::default());
            }
            "pinch" => {
                let numbers = numbers()?;
                let by = *numbers.get(2).context(HELP)?;
                let position = position(&numbers)?;
                input.mouse.set(position);
                cx.simulate_event(
                    window,
                    PinchEvent {
                        position,
                        delta: by,
                        phase: TouchPhase::Moved,
                        ..Default::default()
                    },
                );
            }
            "scroll" => {
                let numbers = numbers()?;
                let by = numbers.get(2).context(HELP)?;
                let position = position(&numbers)?;
                input.mouse.set(position);
                cx.simulate_event(
                    window,
                    ScrollEvent {
                        position,
                        delta: ScrollDelta::Pixels(point(px(0.), px(*by))),
                        ..Default::default()
                    },
                );
            }
            "key" => cx.simulate_keystrokes(window, rest),
            "type" => cx.simulate_input(window, rest),
            "wait" => {
                // A window that closes during the wait must leave the focus order.
                drop(input);
                let seconds = *numbers()?.first().context(HELP)?;
                let end = Instant::now() + Duration::try_from_secs_f32(seconds)?;
                let step = Duration::from_millis(20);
                while Instant::now() < end {
                    pass_frame(step, step, windows, cx);
                }
            }
            "picture" => {
                anyhow::ensure!(!rest.is_empty() && !rest.contains('/'), "picture <name>");
                cx.update_window(window, |_, window, _| window.refresh())?;
                cx.run_until_parked();
                let path = self.pictures.join(format!("{rest}.png"));
                screenshot::capture(window, cx)?.save(&path)?;
                println!("{}", path.display());
            }
            "action" => cx.update_window(window, |_, window, cx| {
                let (name, data) = match rest.trim().split_once(char::is_whitespace) {
                    Some((name, json)) => (name, Some(serde_json::from_str(json)?)),
                    None => (rest.trim(), None),
                };
                let action = cx.build_action(name, data)?;
                window.dispatch_action(action, cx);
                anyhow::Ok(())
            })??,
            _ => anyhow::bail!("{HELP}"),
        }
        Ok(())
    }
}

fn position(numbers: &[f32]) -> Result<gpui::Point<Pixels>> {
    match numbers {
        [x, y, ..] => Ok(point(px(*x), px(*y))),
        _ => anyhow::bail!("{HELP}"),
    }
}
