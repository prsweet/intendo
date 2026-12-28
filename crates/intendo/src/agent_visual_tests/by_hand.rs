use std::io::BufRead as _;
use std::sync::mpsc::{TryRecvError, channel};
use std::time::Instant;

use gpui::{MouseButton, PinchEvent, ScrollDelta, ScrollEvent, TouchPhase, UpdateGlobal as _};
use settings::SettingsStore;

use super::*;

const HELP: &str = "one of: click <x> <y> | move <x> <y> | drag <x> <y> <to x> <to y> | \
     scroll <x> <y> <by> | pinch <x> <y> <by> | key <keystrokes> | type <text> | action <name> | \
     wait <seconds> | picture <name> | quit";

/// Opens the project in `INTENDO_TRY_PROJECT` with real agents, and does what the
/// lines on stdin say. Each is answered with a line that begins with `ok` or `error`.
/// This way the whole app can be tried from a shell.
///
/// Herdr, the hub and `~/.intendo` are those of the environment. `script/try-agents`
/// gives it its own. The user's settings are those in the file `INTENDO_TRY_SETTINGS`,
/// if there is one.
pub fn try_by_hand(app_state: Arc<AppState>, cx: &mut VisualTestAppContext) -> Result<()> {
    let folder = std::env::var("INTENDO_TRY_PROJECT").context("INTENDO_TRY_PROJECT is not set")?;
    cx.update(|cx| {
        hc_terminal::init(cx);
        agent_hub_store::init(cx);
        agent_connect::init(cx);
    });
    if let Ok(path) = std::env::var("INTENDO_TRY_SETTINGS") {
        let settings = std::fs::read_to_string(&path).with_context(|| format!("reading {path}"))?;
        cx.update(|cx| {
            SettingsStore::update_global(cx, |store, cx| {
                store.set_user_settings(&settings, cx).result()
            })
        })?;
    }
    let app = OpenApp::open(&PathBuf::from(folder).canonicalize()?, WIDE, app_state, cx)?;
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
            Ok(line) => match app.obey(&line, cx) {
                Ok(()) => println!("ok {line}"),
                Err(error) => println!("error {error:#}"),
            },
            Err(TryRecvError::Empty) => {}
            Err(TryRecvError::Disconnected) => return Ok(()),
        }
        let passed = last.elapsed();
        last = Instant::now();
        pass_time(Duration::from_millis(10), passed, cx);
    }
}

impl OpenApp {
    fn obey(&self, line: &str, cx: &mut VisualTestAppContext) -> Result<()> {
        let window = self.window.into();
        let (command, rest) = line.trim().split_once(' ').unwrap_or((line.trim(), ""));
        let numbers = || {
            let numbers = rest.split_whitespace().map(str::parse::<f32>);
            numbers.collect::<Result<Vec<_>, _>>().context(HELP)
        };
        match command {
            "click" => {
                let position = position(&numbers()?)?;
                cx.simulate_mouse_move(window, position, None, Modifiers::default());
                cx.simulate_click(window, position, Modifiers::default());
            }
            "move" => {
                let position = position(&numbers()?)?;
                cx.simulate_mouse_move(window, position, None, Modifiers::default());
            }
            "drag" => {
                let numbers = numbers()?;
                let from = position(&numbers)?;
                let to = position(numbers.get(2..).context(HELP)?)?;
                let button = MouseButton::Left;
                cx.simulate_mouse_move(window, from, None, Modifiers::default());
                cx.simulate_mouse_down(window, from, button, Modifiers::default());
                // The first move begins to drag, and only the next one is where to.
                for position in [(from + to) * 0.5, to] {
                    cx.simulate_mouse_move(window, position, button, Modifiers::default());
                }
                cx.simulate_mouse_up(window, to, button, Modifiers::default());
            }
            "pinch" => {
                let numbers = numbers()?;
                let by = *numbers.get(2).context(HELP)?;
                cx.simulate_event(
                    window,
                    PinchEvent {
                        position: position(&numbers)?,
                        delta: by,
                        phase: TouchPhase::Moved,
                        ..Default::default()
                    },
                );
            }
            "scroll" => {
                let numbers = numbers()?;
                let by = numbers.get(2).context(HELP)?;
                cx.simulate_event(
                    window,
                    ScrollEvent {
                        position: position(&numbers)?,
                        delta: ScrollDelta::Pixels(point(px(0.), px(*by))),
                        ..Default::default()
                    },
                );
            }
            "key" => cx.simulate_keystrokes(window, rest),
            "type" => cx.simulate_input(window, rest),
            "wait" => {
                let seconds = *numbers()?.first().context(HELP)?;
                let end = Instant::now() + Duration::try_from_secs_f32(seconds)?;
                let step = Duration::from_millis(20);
                while Instant::now() < end {
                    pass_time(step, step, cx);
                }
            }
            "picture" => self.picture(rest, cx)?,
            "action" => cx.update_window(window, |_, window, cx| {
                let action = cx.build_action(rest, None)?;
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
