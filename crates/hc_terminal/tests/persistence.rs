#![cfg(unix)]

use collections::HashMap;
use gpui::{
    AppContext as _, Bounds, Entity, ScrollDelta, ScrollEvent, TestAppContext, VisualTestContext,
    point, px, size,
};
use hc_terminal::{HcTerminals, KEY_LABEL, OpenOptions, Placement, Program};
use settings::SettingsStore;
use std::cell::RefCell;
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};
use std::rc::Rc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};
use task::Shell;
use terminal::{
    Event as TerminalEvent, ExternalTerminalOptions, MouseInputMode, Terminal, TerminalBounds,
    TerminalBuilder,
    terminal_settings::{AlternateScroll, CursorShape as SettingsCursorShape},
};
use util::paths::PathStyle;

const CELL_WIDTH: f32 = 8.0;
const LINE_HEIGHT: f32 = 16.0;

struct IsolatedCore {
    root: PathBuf,
    session: String,
    hc_bin: PathBuf,
}

impl IsolatedCore {
    fn start() -> Self {
        static COUNTER: AtomicU32 = AtomicU32::new(0);
        let sequence = COUNTER.fetch_add(1, Ordering::Relaxed);
        let pid = std::process::id();
        let root = PathBuf::from(format!("/var/tmp/hct-{pid}-{sequence}"));
        let _ = std::fs::remove_dir_all(&root);
        for subdir in ["run", "state", "config"] {
            std::fs::create_dir_all(root.join(subdir)).unwrap();
        }
        let session = format!("p{sequence}");
        let hc_bin = find_hc_binary();
        let core = Self {
            root,
            session,
            hc_bin,
        };
        let output = core.run_hc(&["server", "start"]);
        assert!(
            output.status.success(),
            "failed to start isolated hc core: stdout={} stderr={}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        let deadline = Instant::now() + Duration::from_secs(10);
        while !core.socket_path().exists() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(
            core.socket_path().exists(),
            "isolated core socket did not appear"
        );
        core
    }

    fn socket_path(&self) -> PathBuf {
        self.root
            .join("run")
            .join("herdr-core")
            .join(format!("{}.sock", self.session))
    }

    // Tests must invoke the real `hc` binary in an isolated session.
    #[allow(clippy::disallowed_methods)]
    fn command(&self) -> Command {
        let mut command = Command::new(&self.hc_bin);
        for (key, _) in std::env::vars_os() {
            if key.to_string_lossy().starts_with("HC_") {
                command.env_remove(key);
            }
        }
        command
            .env("HOME", &self.root)
            .env("SHELL", "/bin/sh")
            .env("HC_SESSION", &self.session)
            .env("XDG_RUNTIME_DIR", self.root.join("run"))
            .env("XDG_STATE_HOME", self.root.join("state"))
            .env("XDG_CONFIG_HOME", self.root.join("config"))
            .stdin(Stdio::null());
        command
    }

    // Tests must invoke the real `hc` binary in an isolated session.
    #[allow(clippy::disallowed_methods)]
    fn run_hc(&self, args: &[&str]) -> Output {
        self.command().args(args).output().unwrap()
    }

    fn rpc_call(&self, method: &str, params: serde_json::Value) -> Option<serde_json::Value> {
        use std::io::{BufRead as _, BufReader, Write as _};
        let mut stream = std::os::unix::net::UnixStream::connect(self.socket_path()).ok()?;
        let request = serde_json::json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": method,
            "params": params
        });
        writeln!(stream, "{request}").ok()?;
        let mut line = String::new();
        BufReader::new(stream).read_line(&mut line).ok()?;
        let reply: serde_json::Value = serde_json::from_str(&line).ok()?;
        reply.get("result").cloned()
    }

    fn live_pid_for_key(&self, key: &str) -> Option<u64> {
        let result = self.rpc_call(
            "terminal.list",
            serde_json::json!({ "labels": { KEY_LABEL: key } }),
        )?;
        let terminals = result.get("terminals")?.as_array()?;
        terminals
            .iter()
            .find(|record| record.get("state").and_then(|v| v.as_str()) == Some("live"))
            .and_then(|record| record.get("pid").and_then(|v| v.as_u64()))
    }

    fn core_pid(&self) -> Option<u32> {
        self.rpc_call("server.status", serde_json::json!({}))?
            .get("pid")?
            .as_u64()
            .and_then(|pid| u32::try_from(pid).ok())
    }

    // Tests must signal only this isolated core process to simulate a restart.
    #[allow(clippy::disallowed_methods)]
    fn sigterm_core(&self) {
        let core_pid = self.core_pid().expect("isolated core pid before SIGTERM");
        let status = Command::new("kill")
            .args(["-TERM", &core_pid.to_string()])
            .status()
            .unwrap();
        assert!(status.success(), "kill -TERM {core_pid} failed: {status}");
        let deadline = Instant::now() + Duration::from_secs(10);
        while self.core_pid().is_some() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(
            self.core_pid().is_none(),
            "isolated core pid {core_pid} did not exit after SIGTERM"
        );
    }

    fn start_existing(&self) {
        let output = self.run_hc(&["server", "start"]);
        assert!(
            output.status.success(),
            "failed to restart isolated hc core: stdout={} stderr={}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        let deadline = Instant::now() + Duration::from_secs(10);
        while self.core_pid().is_none() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(
            self.core_pid().is_some(),
            "restarted isolated core did not answer server.status"
        );
    }
}

impl Drop for IsolatedCore {
    fn drop(&mut self) {
        // Bring the core up first so it adopts any surviving holders after a SIGTERM test.
        let _ = self.run_hc(&["server", "status"]);
        let _ = self.run_hc(&["server", "stop"]);
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn find_hc_binary() -> PathBuf {
    if let Some(path_var) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path_var) {
            let candidate = dir.join("hc");
            if candidate.is_file() {
                return candidate;
            }
        }
    }
    if let Some(home) = std::env::var_os("HOME") {
        let candidate = PathBuf::from(home).join(".local/bin/hc");
        if candidate.is_file() {
            return candidate;
        }
    }
    PathBuf::from("hc")
}

fn init_test_window(cx: &mut TestAppContext, socket: Option<PathBuf>) -> &mut VisualTestContext {
    cx.update(|cx| {
        let settings_store = SettingsStore::test(cx);
        cx.set_global(settings_store);
        hc_terminal::init_with_socket(socket, cx);
    });
    cx.executor().allow_parking();
    cx.add_empty_window()
}

fn bounds_for(columns: u16, rows: u16) -> TerminalBounds {
    TerminalBounds::new(
        px(LINE_HEIGHT),
        px(CELL_WIDTH),
        Bounds::new(
            point(px(0.0), px(0.0)),
            size(
                px(CELL_WIDTH * columns as f32),
                px(LINE_HEIGHT * rows as f32),
            ),
        ),
    )
}

fn shell_options(key: &str, history_lines: usize) -> OpenOptions {
    OpenOptions {
        key: key.to_owned(),
        working_directory: Some(PathBuf::from("/var/tmp")),
        shell: Shell::Program("/bin/sh".to_owned()),
        env: HashMap::default(),
        history_lines,
    }
}

fn build_and_show_terminal(
    program: Program,
    columns: u16,
    rows: u16,
    window: &mut VisualTestContext,
) -> Entity<Terminal> {
    let resumed = program.resumed;
    let backend = program.backend.clone();
    let terminal = window.update(|window, cx| {
        let builder = TerminalBuilder::new_external(
            ExternalTerminalOptions {
                backend,
                resumed,
                cursor_shape: SettingsCursorShape::default(),
                alternate_scroll: AlternateScroll::On,
                max_scroll_history_lines: Some(10_000),
                path_hyperlink_regexes: Vec::new(),
                path_hyperlink_timeout: Duration::from_millis(50),
                window_id: window.window_handle().window_id().as_u64(),
                path_style: PathStyle::local(),
            },
            cx.background_executor(),
        );
        let terminal = cx.new(|cx| builder.subscribe(cx));
        program.show_in(&terminal, cx);
        terminal
    });
    // Nothing attaches until the first resize triggers laid_out.
    terminal.update_in(window, |terminal, window, cx| {
        terminal.set_size(bounds_for(columns, rows));
        terminal.sync(MouseInputMode::ReportToTerminal, window, cx);
    });
    terminal
}

fn wait_until(
    window: &mut VisualTestContext,
    timeout: Duration,
    what: &str,
    mut condition: impl FnMut(&mut VisualTestContext) -> bool,
) {
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        window.run_until_parked();
        if condition(window) {
            return;
        }
        std::thread::sleep(Duration::from_millis(15));
    }
    panic!("timed out after {timeout:?} waiting for {what}");
}

fn sync_and_read_content(terminal: &Entity<Terminal>, window: &mut VisualTestContext) -> String {
    terminal.update_in(window, |terminal, window, cx| {
        terminal.sync(MouseInputMode::ReportToTerminal, window, cx);
        terminal.get_content()
    })
}

fn cell_coords_of(
    terminal: &Entity<Terminal>,
    window: &mut VisualTestContext,
    target: char,
) -> Vec<(i32, usize)> {
    terminal.update_in(window, |terminal, window, cx| {
        terminal.sync(MouseInputMode::ReportToTerminal, window, cx);
        terminal.with_renderable_cells(|cells| {
            cells
                .filter(|indexed| indexed.cell.character() == target)
                .map(|indexed| (indexed.point.line, indexed.point.column))
                .collect()
        })
    })
}

#[gpui::test]
#[ignore]
async fn open_type_and_see_output(cx: &mut TestAppContext) {
    let core = IsolatedCore::start();
    let window = init_test_window(cx, Some(core.socket_path()));

    let program = window
        .update(|_, cx| hc_terminal::open(shell_options("test-open-type", 1000), cx))
        .await
        .unwrap();
    assert!(!program.resumed);
    let terminal = build_and_show_terminal(program, 80, 24, window);

    terminal.update(window, |terminal, _| {
        // Split the token in the command so PTY echo cannot satisfy the assertion.
        terminal.input(b"printf '%s_%s\\n' INTENDO_TERM OPEN_OK\r".to_vec());
    });

    wait_until(window, Duration::from_secs(10), "shell output", |window| {
        sync_and_read_content(&terminal, window).contains("INTENDO_TERM_OPEN_OK")
    });
}

#[gpui::test]
#[ignore]
async fn a_program_that_has_ended_is_not_replaced_by_a_shell(cx: &mut TestAppContext) {
    let core = IsolatedCore::start();
    let window = init_test_window(cx, Some(core.socket_path()));
    let key = "test-ended";

    let shown = window
        .update(|_, cx| hc_terminal::show(key.to_owned(), 1000, cx))
        .await;
    assert!(shown.is_err());
    assert_eq!(core.live_pid_for_key(key), None);

    window
        .update(|_, cx| hc_terminal::open(shell_options(key, 1000), cx))
        .await
        .unwrap();
    let shown = window
        .update(|_, cx| hc_terminal::show(key.to_owned(), 1000, cx))
        .await
        .unwrap();
    assert!(shown.resumed);
}

#[gpui::test]
#[ignore]
async fn drop_and_reopen_same_key_resumes_same_pid_with_history(cx: &mut TestAppContext) {
    let core = IsolatedCore::start();
    let window = init_test_window(cx, Some(core.socket_path()));
    let key = "test-reopen-history";

    let first_program = window
        .update(|_, cx| hc_terminal::open(shell_options(key, 1000), cx))
        .await
        .unwrap();
    assert!(!first_program.resumed);
    let first_pid = core.live_pid_for_key(key).expect("live pid after open");
    let first_terminal = build_and_show_terminal(first_program, 80, 24, window);

    first_terminal.update(window, |terminal, _| {
        terminal.input(b"printf '%s_%s\\n' HISTORY_MARKER REOPEN_42\r".to_vec());
        // Push enough lines that the marker scrolls well into scrollback history.
        terminal.input(
            b"i=0; while [ $i -lt 50 ]; do printf 'SCROLL_LINE_%d\\n' $i; i=$((i+1)); done\r"
                .to_vec(),
        );
    });

    wait_until(
        window,
        Duration::from_secs(10),
        "marker and scrolled lines before drop",
        |window| {
            let content = sync_and_read_content(&first_terminal, window);
            content.contains("HISTORY_MARKER_REOPEN_42") && content.contains("SCROLL_LINE_49")
        },
    );

    drop(first_terminal);
    window.run_until_parked();
    std::thread::sleep(Duration::from_millis(100));

    let second_program = window
        .update(|_, cx| hc_terminal::open(shell_options(key, 1000), cx))
        .await
        .unwrap();
    assert!(second_program.resumed, "expected resumed=true on reopen");
    assert_eq!(core.live_pid_for_key(key), Some(first_pid));

    let second_terminal = build_and_show_terminal(second_program, 80, 24, window);
    wait_until(
        window,
        Duration::from_secs(10),
        "resumed terminal history repaint",
        |window| {
            let content = sync_and_read_content(&second_terminal, window);
            content.contains("HISTORY_MARKER_REOPEN_42") && content.contains("SCROLL_LINE_49")
        },
    );
}

#[gpui::test]
#[ignore]
async fn fullscreen_alt_screen_preserves_raw_lf_column_across_resize(cx: &mut TestAppContext) {
    let core = IsolatedCore::start();
    let window = init_test_window(cx, Some(core.socket_path()));

    let program = window
        .update(|_, cx| hc_terminal::open(shell_options("test-alt-lf", 1000), cx))
        .await
        .unwrap();
    let terminal = build_and_show_terminal(program, 80, 24, window);

    // Wait for the initial attach before changing PTY modes.
    terminal.update(window, |terminal, _| {
        terminal.input(b"printf '%s_%s\\n' READY ALT\r".to_vec());
    });
    wait_until(window, Duration::from_secs(10), "shell ready", |window| {
        sync_and_read_content(&terminal, window).contains("READY_ALT")
    });

    // Disable onlcr so LF leaves the PTY as raw 0x0a.
    // On a 1-based cursor at row 3 col 10: 'A' writes at (2, 9), cursor moves to (2, 10),
    // raw LF moves down to (3, 10), and 'B' writes at (3, 10) instead of (3, 0).
    terminal.update(window, |terminal, _| {
        terminal.input(b"stty -onlcr; printf '\\033[?1049h\\033[2J\\033[3;10HA\\nB'\r".to_vec());
    });

    wait_until(
        window,
        Duration::from_secs(10),
        "alt screen initial LF column placement",
        |window| {
            let a_coords = cell_coords_of(&terminal, window, 'A');
            let b_coords = cell_coords_of(&terminal, window, 'B');
            a_coords == vec![(2, 9)] && b_coords == vec![(3, 10)]
        },
    );

    terminal.update_in(window, |terminal, window, cx| {
        terminal.set_size(bounds_for(100, 30));
        terminal.sync(MouseInputMode::ReportToTerminal, window, cx);
    });
    std::thread::sleep(Duration::from_millis(100));

    terminal.update(window, |terminal, _| {
        terminal.input(b"printf '\\033[2J\\033[6;15HX\\nY'\r".to_vec());
    });

    wait_until(
        window,
        Duration::from_secs(10),
        "alt screen post-resize LF column placement",
        |window| {
            let x_coords = cell_coords_of(&terminal, window, 'X');
            let y_coords = cell_coords_of(&terminal, window, 'Y');
            x_coords == vec![(5, 14)] && y_coords == vec![(6, 15)]
        },
    );
}

#[gpui::test]
#[ignore]
async fn sideways_scrolling_reaches_the_program(cx: &mut TestAppContext) {
    let core = IsolatedCore::start();
    let window = init_test_window(cx, Some(core.socket_path()));

    let program = window
        .update(|_, cx| hc_terminal::open(shell_options("test-sideways", 1000), cx))
        .await
        .unwrap();
    let terminal = build_and_show_terminal(program, 80, 24, window);

    // `cat -v` spells out the mouse reports that it gets.
    terminal.update(window, |terminal, _| {
        terminal.input(
            b"stty raw -echo; printf '\\033[?1000h\\033[?1006h%s_%s' MOUSE ON; cat -v\r".to_vec(),
        );
    });
    wait_until(window, Duration::from_secs(10), "mouse mode", |window| {
        sync_and_read_content(&terminal, window).contains("MOUSE_ON")
    });

    for (lines, report) in [(1., "^[[<66;"), (-1., "^[[<67;")] {
        terminal.update(window, |terminal, _| {
            let event = ScrollEvent {
                delta: ScrollDelta::Lines(point(lines, 0.)),
                ..Default::default()
            };
            terminal.scroll_wheel(&event, 1., MouseInputMode::ReportToTerminal);
        });
        wait_until(window, Duration::from_secs(10), report, |window| {
            sync_and_read_content(&terminal, window).contains(report)
        });
    }
}

#[gpui::test]
#[ignore]
async fn end_terminates_program_and_emits_close_terminal(cx: &mut TestAppContext) {
    let core = IsolatedCore::start();
    let window = init_test_window(cx, Some(core.socket_path()));
    let key = "test-end-closes";

    let program = window
        .update(|_, cx| hc_terminal::open(shell_options(key, 1000), cx))
        .await
        .unwrap();
    assert!(core.live_pid_for_key(key).is_some());
    let terminal = build_and_show_terminal(program, 80, 24, window);

    let events = Rc::new(RefCell::new(Vec::new()));
    let events_clone = events.clone();
    let _subscription = window.update(|_, cx| {
        cx.subscribe(&terminal, move |_, event, _| {
            events_clone.borrow_mut().push(event.clone());
        })
    });

    terminal.update(window, |terminal, _| {
        terminal.input(b"printf '%s_%s\\n' ALIVE NOW\r".to_vec());
    });
    wait_until(window, Duration::from_secs(10), "shell alive", |window| {
        sync_and_read_content(&terminal, window).contains("ALIVE_NOW")
    });

    window.update(|_, cx| {
        hc_terminal::end(key.to_owned(), cx);
    });

    wait_until(
        window,
        Duration::from_secs(10),
        "CloseTerminal event after end()",
        |_| {
            events
                .borrow()
                .iter()
                .any(|event| matches!(event, TerminalEvent::CloseTerminal))
                && core.live_pid_for_key(key).is_none()
        },
    );
}

#[gpui::test]
#[ignore]
async fn two_keys_opened_concurrently_get_different_programs(cx: &mut TestAppContext) {
    let core = IsolatedCore::start();
    let window = init_test_window(cx, Some(core.socket_path()));

    let (first_program, second_program) = window.update(|_, cx| {
        let first = hc_terminal::open(shell_options("test-two-a", 1000), cx);
        let second = hc_terminal::open(shell_options("test-two-b", 1000), cx);
        (first, second)
    });
    let (first_result, second_result) = futures::join!(first_program, second_program);
    let first_program = first_result.unwrap();
    let second_program = second_result.unwrap();
    assert!(!first_program.resumed);
    assert!(!second_program.resumed);

    let first_pid = core.live_pid_for_key("test-two-a").expect("first pid");
    let second_pid = core.live_pid_for_key("test-two-b").expect("second pid");
    assert_ne!(first_pid, second_pid);

    let first_terminal = build_and_show_terminal(first_program, 80, 24, window);
    let second_terminal = build_and_show_terminal(second_program, 80, 24, window);

    first_terminal.update(window, |terminal, _| {
        terminal.input(b"printf '%s_%s\\n' ONLY FIRST\r".to_vec());
    });
    second_terminal.update(window, |terminal, _| {
        terminal.input(b"printf '%s_%s\\n' ONLY SECOND\r".to_vec());
    });

    wait_until(
        window,
        Duration::from_secs(10),
        "independent output on both terminals",
        |window| {
            let first = sync_and_read_content(&first_terminal, window);
            let second = sync_and_read_content(&second_terminal, window);
            first.contains("ONLY_FIRST")
                && second.contains("ONLY_SECOND")
                && !first.contains("ONLY_SECOND")
                && !second.contains("ONLY_FIRST")
        },
    );
}

#[gpui::test]
#[ignore]
async fn osc_7501_status_updates_and_emits_bell_on_working_to_blocked(cx: &mut TestAppContext) {
    let core = IsolatedCore::start();
    let window = init_test_window(cx, Some(core.socket_path()));
    let key = "test-status-bell";

    let program = window
        .update(|_, cx| hc_terminal::open(shell_options(key, 1000), cx))
        .await
        .unwrap();
    let terminal = build_and_show_terminal(program, 80, 24, window);

    let bell_count = Rc::new(RefCell::new(0usize));
    let bell_count_clone = bell_count.clone();
    let _subscription = window.update(|_, cx| {
        cx.subscribe(&terminal, move |_, event, _| {
            if matches!(event, TerminalEvent::Bell) {
                *bell_count_clone.borrow_mut() += 1;
            }
        })
    });

    // Wait until the shell is attached before sending OSC 7501.
    terminal.update(window, |terminal, _| {
        terminal.input(b"printf '%s_%s\\n' STATUS READY\r".to_vec());
    });
    wait_until(window, Duration::from_secs(10), "shell ready", |window| {
        sync_and_read_content(&terminal, window).contains("STATUS_READY")
    });

    terminal.update(window, |terminal, _| {
        terminal.input(b"printf '\\033]7501;state=working\\033\\\\'\r".to_vec());
    });
    wait_until(
        window,
        Duration::from_secs(10),
        "status=working",
        |window| {
            window.update(|_, cx| {
                HcTerminals::try_global(cx)
                    .and_then(|global| global.read(cx).status(key).map(str::to_owned))
                    .as_deref()
                    == Some("working")
            })
        },
    );
    assert_eq!(
        *bell_count.borrow(),
        0,
        "initial working report must not ring bell"
    );

    terminal.update(window, |terminal, _| {
        terminal.input(b"printf '\\033]7501;state=blocked\\033\\\\'\r".to_vec());
    });
    wait_until(
        window,
        Duration::from_secs(10),
        "status=blocked and Event::Bell",
        |window| {
            let status_is_blocked = window.update(|_, cx| {
                HcTerminals::try_global(cx)
                    .and_then(|global| global.read(cx).status(key).map(str::to_owned))
                    .as_deref()
                    == Some("blocked")
            });
            status_is_blocked && *bell_count.borrow() > 0
        },
    );
}

fn wait_until_advancing_clock(
    window: &mut VisualTestContext,
    timeout: Duration,
    what: &str,
    mut condition: impl FnMut(&mut VisualTestContext) -> bool,
) {
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        window.run_until_parked();
        if condition(window) {
            return;
        }
        window
            .background_executor
            .advance_clock(Duration::from_millis(250));
        std::thread::sleep(Duration::from_millis(15));
    }
    panic!("timed out after {timeout:?} waiting for {what}");
}

#[gpui::test]
#[ignore]
async fn open_without_server_errors_quickly(cx: &mut TestAppContext) {
    let missing_socket = PathBuf::from(format!(
        "/var/tmp/hc-missing-{}-{}.sock",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let _ = std::fs::remove_file(&missing_socket);
    let window = init_test_window(cx, Some(missing_socket));

    let started = Instant::now();
    let result = window
        .update(|_, cx| hc_terminal::open(shell_options("test-no-server", 1000), cx))
        .await;
    assert!(
        result.is_err(),
        "expected open() to fail when no server listens"
    );
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "open() took too long to fail: {:?}",
        started.elapsed()
    );
}

#[gpui::test]
#[ignore]
async fn reconnect_keeps_pid_repaints_without_duplicates_and_delivers_queued_input(
    cx: &mut TestAppContext,
) {
    let core = IsolatedCore::start();
    let window = init_test_window(cx, Some(core.socket_path()));
    let key = "test-reconnect-survives";

    let program = window
        .update(|_, cx| hc_terminal::open(shell_options(key, 1000), cx))
        .await
        .unwrap();
    let original_pid = core.live_pid_for_key(key).expect("initial live pid");
    let terminal = build_and_show_terminal(program, 80, 24, window);

    terminal.update(window, |terminal, _| {
        terminal.input(b"printf '%s_%s\\n' BEFORE_RESTART 77\r".to_vec());
    });
    wait_until(
        window,
        Duration::from_secs(10),
        "initial output before SIGTERM",
        |window| sync_and_read_content(&terminal, window).contains("BEFORE_RESTART_77"),
    );

    // SIGTERM sets core.restart = true in herdr-core so holders keep running while the core is down.
    core.sigterm_core();

    wait_until(
        window,
        Duration::from_secs(10),
        "disconnect notice while core is down",
        |window| {
            sync_and_read_content(&terminal, window)
                .contains("Lost the connection to hc. Reconnecting")
        },
    );

    terminal.update(window, |terminal, _| {
        terminal.input(b"printf '%s_%s\\n' TYPED_WHILE AWAY\r".to_vec());
    });

    core.start_existing();
    assert_eq!(
        core.live_pid_for_key(key),
        Some(original_pid),
        "shell pid must survive core SIGTERM + start"
    );

    wait_until_advancing_clock(
        window,
        Duration::from_secs(15),
        "reattach and queued input delivery",
        |window| sync_and_read_content(&terminal, window).contains("TYPED_WHILE_AWAY"),
    );

    // Give any trailing repaint bytes a moment to arrive before checking for duplicates.
    std::thread::sleep(Duration::from_millis(200));
    window.run_until_parked();
    let content = sync_and_read_content(&terminal, window);
    assert_eq!(
        content.matches("BEFORE_RESTART_77").count(),
        1,
        "expected BEFORE_RESTART_77 exactly once after repaint; content:\n{content}"
    );
    assert_eq!(
        content.matches("TYPED_WHILE_AWAY").count(),
        1,
        "expected TYPED_WHILE_AWAY exactly once; content:\n{content}"
    );
    assert_eq!(core.live_pid_for_key(key), Some(original_pid));

    // Confirm live typing continues working after reattach.
    terminal.update(window, |terminal, _| {
        terminal.input(b"printf '%s_%s\\n' AFTER_REATTACH 99\r".to_vec());
    });
    wait_until(
        window,
        Duration::from_secs(10),
        "post-reattach typing",
        |window| sync_and_read_content(&terminal, window).contains("AFTER_REATTACH_99"),
    );
}

#[gpui::test]
#[ignore]
async fn reconnect_when_program_did_not_survive_shows_ended_notice_and_stops(
    cx: &mut TestAppContext,
) {
    let core = IsolatedCore::start();
    let window = init_test_window(cx, Some(core.socket_path()));
    let key = "test-reconnect-gone";

    let program = window
        .update(|_, cx| hc_terminal::open(shell_options(key, 1000), cx))
        .await
        .unwrap();
    let original_pid = core.live_pid_for_key(key).expect("initial live pid");
    let terminal = build_and_show_terminal(program, 80, 24, window);

    terminal.update(window, |terminal, _| {
        terminal.input(b"printf '%s_%s\\n' GONE READY\r".to_vec());
    });
    wait_until(
        window,
        Duration::from_secs(10),
        "shell ready before core SIGTERM",
        |window| sync_and_read_content(&terminal, window).contains("GONE_READY"),
    );
    // It ends by itself while the core is away. One that is killed is recovered.
    terminal.update(window, |terminal, _| {
        terminal.input(b"sleep 3; exit\r".to_vec());
    });

    // SIGTERM drops the socket cleanly (StreamEvent::Disconnected), putting hc_terminal into reconnect.
    core.sigterm_core();

    wait_until(
        window,
        Duration::from_secs(10),
        "disconnect notice after core SIGTERM",
        |window| {
            sync_and_read_content(&terminal, window)
                .contains("Lost the connection to hc. Reconnecting")
        },
    );

    #[allow(clippy::disallowed_methods)]
    let is_running = |_: &mut VisualTestContext| {
        Command::new("kill")
            .args(["-0", &original_pid.to_string()])
            .stderr(Stdio::null())
            .status()
            .unwrap()
            .success()
    };
    wait_until(
        window,
        Duration::from_secs(10),
        "the shell to exit while the core is away",
        |window| !is_running(window),
    );

    core.start_existing();
    wait_until(
        window,
        Duration::from_secs(5),
        "core to mark the shell finished",
        |_| core.live_pid_for_key(key).is_none(),
    );

    wait_until_advancing_clock(
        window,
        Duration::from_secs(15),
        "ended notice after core restart without program",
        |window| {
            sync_and_read_content(&terminal, window)
                .contains("The program in this terminal has ended.")
        },
    );

    // Advance past all RECONNECT_DELAYS (sum = 60s) to confirm it does not keep retrying.
    for _ in 0..20 {
        window
            .background_executor
            .advance_clock(Duration::from_secs(5));
        window.run_until_parked();
    }
    let content = sync_and_read_content(&terminal, window);
    assert_eq!(
        content
            .matches("The program in this terminal has ended.")
            .count(),
        1,
        "expected ended notice exactly once; content:\n{content}"
    );
    assert_eq!(
        content
            .matches("Lost the connection to hc. Reconnecting")
            .count(),
        1,
        "expected reconnect loop to stop after ended notice; content:\n{content}"
    );
    assert!(
        !content.contains("hc did not answer"),
        "must not fall through to retry-exhausted notice; content:\n{content}"
    );
}

#[gpui::test]
#[ignore]
async fn foreground_cd_and_sleep_updates_working_directory_and_title(cx: &mut TestAppContext) {
    let core = IsolatedCore::start();
    let target_dir = core.root.join("fg-target-dir");
    std::fs::create_dir_all(&target_dir).unwrap();
    let expected_dir = std::fs::canonicalize(&target_dir).unwrap();
    let window = init_test_window(cx, Some(core.socket_path()));

    let program = window
        .update(|_, cx| hc_terminal::open(shell_options("test-foreground", 1000), cx))
        .await
        .unwrap();
    let terminal = build_and_show_terminal(program, 80, 24, window);

    terminal.update(window, |terminal, _| {
        let command = format!("cd '{}' && sleep 30\r", target_dir.display());
        terminal.input(command.into_bytes());
    });

    wait_until(
        window,
        Duration::from_secs(10),
        "working_directory and title to reflect cd + sleep 30",
        |window| {
            terminal.read_with(window, |terminal, _| {
                let cwd_matches = terminal
                    .working_directory()
                    .and_then(|path| std::fs::canonicalize(path).ok())
                    .as_deref()
                    == Some(expected_dir.as_path());
                let title = terminal.title(false);
                cwd_matches && title.contains("fg-target-dir") && title.contains("sleep 30")
            })
        },
    );
}

#[gpui::test]
#[ignore]
async fn osc_7501_done_and_error_statuses_emit_bell(cx: &mut TestAppContext) {
    let core = IsolatedCore::start();
    let window = init_test_window(cx, Some(core.socket_path()));
    let key = "test-status-done-error";

    let program = window
        .update(|_, cx| hc_terminal::open(shell_options(key, 1000), cx))
        .await
        .unwrap();
    let terminal = build_and_show_terminal(program, 80, 24, window);

    let bell_count = Rc::new(RefCell::new(0usize));
    let bell_count_clone = bell_count.clone();
    let _subscription = window.update(|_, cx| {
        cx.subscribe(&terminal, move |_, event, _| {
            if matches!(event, TerminalEvent::Bell) {
                *bell_count_clone.borrow_mut() += 1;
            }
        })
    });

    terminal.update(window, |terminal, _| {
        terminal.input(b"printf '%s_%s\\n' STATUS READY\r".to_vec());
    });
    wait_until(window, Duration::from_secs(10), "shell ready", |window| {
        sync_and_read_content(&terminal, window).contains("STATUS_READY")
    });

    let report = |terminal: &Entity<Terminal>, window: &mut VisualTestContext, state: &str| {
        terminal.update(window, |terminal, _| {
            terminal.input(format!("printf '\\033]7501;state={state}\\033\\\\'\r").into_bytes());
        });
    };
    let status_is = |window: &mut VisualTestContext, expected: &str| {
        window.update(|_, cx| {
            HcTerminals::try_global(cx)
                .and_then(|global| global.read(cx).status(key).map(str::to_owned))
                .as_deref()
                == Some(expected)
        })
    };

    report(&terminal, window, "working");
    wait_until(window, Duration::from_secs(10), "status=working", |w| {
        status_is(w, "working")
    });
    assert_eq!(
        *bell_count.borrow(),
        0,
        "initial working report must not ring bell"
    );

    report(&terminal, window, "done");
    wait_until(
        window,
        Duration::from_secs(10),
        "status=done and first Bell",
        |w| status_is(w, "done") && *bell_count.borrow() == 1,
    );

    report(&terminal, window, "working");
    wait_until(
        window,
        Duration::from_secs(10),
        "status=working again",
        |w| status_is(w, "working"),
    );
    assert_eq!(
        *bell_count.borrow(),
        1,
        "returning to working must not ring bell"
    );

    report(&terminal, window, "error");
    wait_until(
        window,
        Duration::from_secs(10),
        "status=error and second Bell",
        |w| status_is(w, "error") && *bell_count.borrow() == 2,
    );
}

#[gpui::test]
#[ignore]
async fn a_long_command_line_reaches_the_shell_whole(cx: &mut TestAppContext) {
    let core = IsolatedCore::start();
    let window = init_test_window(cx, Some(core.socket_path()));
    let options = OpenOptions {
        shell: Shell::WithArguments {
            program: "/bin/zsh".to_owned(),
            args: vec!["-f".to_owned()],
            title_override: None,
        },
        ..shell_options("test-long-line", 1000)
    };
    let program = window
        .update(|_, cx| hc_terminal::open(options, cx))
        .await
        .unwrap();
    let terminal = build_and_show_terminal(program, 80, 24, window);
    wait_until(window, Duration::from_secs(10), "a prompt", |window| {
        terminal.read_with(window, |terminal, _| terminal.is_ready_for_paste())
    });

    // Longer than a tty takes before a shell is reading, with a tab-free newline.
    let text = "a".repeat(3000);
    terminal.update(window, |terminal, _| {
        terminal.run_line(&format!("x='{text}\nb'; clear; echo \"len=${{#x}}\""));
    });
    wait_until(window, Duration::from_secs(10), "the length", |window| {
        sync_and_read_content(&terminal, window).contains("len=3002")
    });
}

#[gpui::test]
#[ignore]
async fn a_message_is_typed_and_submitted(cx: &mut TestAppContext) {
    let core = IsolatedCore::start();
    let window = init_test_window(cx, Some(core.socket_path()));
    let program = window
        .update(|_, cx| hc_terminal::open(shell_options("test-send", 1000), cx))
        .await
        .unwrap();
    let terminal = build_and_show_terminal(program, 80, 24, window);

    window
        .update(|_, cx| {
            hc_terminal::send(
                "test-send".to_owned(),
                "printf '%s_%s\\n' SENT OK".to_owned(),
                cx,
            )
        })
        .await
        .unwrap();
    wait_until(window, Duration::from_secs(10), "the reply", |window| {
        sync_and_read_content(&terminal, window).contains("SENT_OK")
    });

    let missing = window
        .update(|_, cx| hc_terminal::send("nobody".to_owned(), "hi".to_owned(), cx))
        .await;
    assert!(missing.is_err(), "comments must not be lost silently");
}

impl IsolatedCore {
    fn hc_json(&self, args: &[&str]) -> serde_json::Value {
        let output = self.run_hc(args);
        assert!(
            output.status.success(),
            "hc {args:?} failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        serde_json::from_slice(&output.stdout).unwrap()
    }

    fn live_addresses(&self) -> Vec<String> {
        self.hc_json(&["ls", "--json"])["terminals"]
            .as_array()
            .unwrap()
            .iter()
            .map(|record| record["address"].as_str().unwrap().to_owned())
            .collect()
    }
}

#[gpui::test]
#[ignore]
async fn a_program_started_elsewhere_is_opened_and_let_go_of(cx: &mut TestAppContext) {
    let core = IsolatedCore::start();
    let window = init_test_window(cx, Some(core.socket_path()));
    let started = core.hc_json(&["run", "--bg", "--json", "--no-parent", "/bin/cat"]);
    let address = started["address"].as_str().unwrap().to_owned();
    let helper = core.hc_json(&["run", "--bg", "--json", "--parent", &address, "/bin/cat"]);
    let helper = helper["address"].as_str().unwrap().to_owned();

    let terminals = window.update(|_, cx| HcTerminals::try_global(cx).unwrap());
    terminals.update(window, |terminals, cx| terminals.stay_connected(cx));
    wait_until(window, Duration::from_secs(10), "both records", |window| {
        terminals.read_with(window, |terminals, _| {
            terminals.records().any(|record| {
                record.address == helper && record.parent.as_deref() == Some(address.as_str())
            }) && terminals.records().any(|record| record.address == address)
        })
    });

    window
        .update(|_, cx| hc_terminal::adopt(address.clone(), "adopted".to_owned(), cx))
        .await
        .unwrap();
    let twice = window
        .update(|_, cx| hc_terminal::adopt(address.clone(), "again".to_owned(), cx))
        .await;
    assert!(twice.is_err(), "one program must not get two tiles");

    let program = window
        .update(|_, cx| hc_terminal::open(shell_options("adopted", 100), cx))
        .await
        .unwrap();
    assert!(program.resumed, "it must not start a second program");
    let terminal = build_and_show_terminal(program, 80, 24, window);
    terminal.update(window, |terminal, _| terminal.input(b"hello\r".to_vec()));
    wait_until(window, Duration::from_secs(10), "the echo", |window| {
        sync_and_read_content(&terminal, window).contains("hello")
    });

    window
        .update(|_, cx| {
            hc_terminal::set_labels("adopted".to_owned(), vec![("pr".into(), "12".into())], cx)
        })
        .await
        .unwrap();
    wait_until(window, Duration::from_secs(10), "the label", |window| {
        terminals.read_with(window, |terminals, _| {
            terminals.labels("adopted") == [("pr".to_owned(), "12".to_owned())]
        })
    });

    window.update(|_, cx| hc_terminal::end("adopted".to_owned(), cx));
    wait_until(window, Duration::from_secs(10), "letting go", |window| {
        terminals.read_with(window, |terminals, _| {
            terminals
                .records()
                .any(|record| record.address == address && HcTerminals::key_of(record).is_none())
        })
    });
    assert!(
        core.live_addresses().contains(&address),
        "removing it here must not end somebody else's program"
    );
}

#[gpui::test]
#[ignore]
async fn a_program_comes_back_in_place_after_its_holder_dies(cx: &mut TestAppContext) {
    let core = IsolatedCore::start();
    let window = init_test_window(cx, Some(core.socket_path()));
    let program = window
        .update(|_, cx| hc_terminal::open(shell_options("kept", 1000), cx))
        .await
        .unwrap();
    let terminal = build_and_show_terminal(program, 80, 24, window);
    let first_pid = core.live_pid_for_key("kept").unwrap();
    let address = core.live_addresses()[0].clone();
    assert_eq!(core.hc_json(&["get", &address])["keep"], true);

    let status = core
        .rpc_call("server.status", serde_json::json!({}))
        .unwrap();
    let holder = status["holder"]["pid"].as_u64().unwrap();
    // Only this test's own holder, as a crash would.
    #[allow(clippy::disallowed_methods)]
    let killed = Command::new("kill")
        .args(["-KILL", &holder.to_string()])
        .status()
        .unwrap();
    assert!(killed.success());

    wait_until_advancing_clock(window, Duration::from_secs(30), "a new shell", |_| {
        core.live_pid_for_key("kept")
            .is_some_and(|pid| pid != first_pid)
    });
    let mut asked = Instant::now() - Duration::from_secs(5);
    wait_until_advancing_clock(window, Duration::from_secs(30), "the same tile", |window| {
        // Input typed before the tile is attached again may be lost.
        if asked.elapsed() > Duration::from_secs(2) {
            asked = Instant::now();
            terminal.update(window, |terminal, _| {
                terminal.input(b"printf '%s_%s\\n' BACK AGAIN\r".to_vec())
            });
        }
        sync_and_read_content(&terminal, window).contains("BACK_AGAIN")
    });
    assert_eq!(core.live_addresses(), [address]);
}

#[gpui::test]
#[ignore]
async fn a_program_runs_on_another_machine(cx: &mut TestAppContext) {
    let core = IsolatedCore::start();
    // A second core on this computer, reached the way a machine is.
    let added = core.run_hc(&[
        "machine",
        "add",
        "--name",
        "box",
        "--via",
        "/bin/sh -c",
        "--session",
        "far",
    ]);
    assert!(
        added.status.success(),
        "adding the machine: {}",
        String::from_utf8_lossy(&added.stderr)
    );
    let far_directory = core.root.join("far-folder");
    std::fs::create_dir_all(&far_directory).unwrap();
    let window = init_test_window(cx, Some(core.socket_path()));

    let machines = window
        .update(|_, cx| hc_terminal::machines(cx))
        .await
        .unwrap();
    assert_eq!(machines.len(), 1);
    assert_eq!(machines[0].name, "box");

    window.update(|_, cx| {
        hc_terminal::place(
            "remote".to_owned(),
            Placement {
                machine: "box".to_owned(),
                directory: Some(far_directory.to_string_lossy().into_owned()),
            },
            cx,
        )
    });
    let program = window
        .update(|_, cx| hc_terminal::open(shell_options("remote", 100), cx))
        .await
        .unwrap();
    let terminal = build_and_show_terminal(program, 80, 24, window);
    terminal.update(window, |terminal, _| terminal.run_line("pwd"));
    wait_until(
        window,
        Duration::from_secs(15),
        "the far folder",
        |window| sync_and_read_content(&terminal, window).contains("far-folder"),
    );
    assert!(
        core.live_addresses()
            .iter()
            .any(|address| address.starts_with("box/"))
    );

    let file = core.root.join("note.txt");
    std::fs::write(&file, "from here").unwrap();
    let sent = window
        .update(|_, cx| hc_terminal::put_file("remote".to_owned(), file, cx))
        .await
        .unwrap();
    assert_eq!(std::fs::read_to_string(&sent).unwrap(), "from here");

    // With the machine gone, no shell on this computer may take its place.
    drop(terminal);
    window.run_until_parked();
    let removed = core.run_hc(&["machine", "rm", "box"]);
    assert!(removed.status.success());
    let error = window
        .update(|_, cx| hc_terminal::open(shell_options("remote", 100), cx))
        .await
        .err()
        .unwrap();
    assert!(error.is::<hc_terminal::Unreachable>(), "{error:#}");
    // Tests must invoke the real `hc` binary in an isolated session.
    #[allow(clippy::disallowed_methods)]
    let stopped = core
        .command()
        .env("HC_SESSION", "far")
        .args(["server", "stop"])
        .output()
        .unwrap();
    assert!(stopped.status.success());
}

#[gpui::test]
#[ignore]
async fn interrupt_stops_what_the_program_is_doing(cx: &mut TestAppContext) {
    let core = IsolatedCore::start();
    let window = init_test_window(cx, Some(core.socket_path()));
    let program = window
        .update(|_, cx| hc_terminal::open(shell_options("busy", 100), cx))
        .await
        .unwrap();
    let terminal = build_and_show_terminal(program, 80, 24, window);
    terminal.update(window, |terminal, _| {
        terminal.run_line("sleep 300; printf '%s_%s\\n' SLEEP OVER")
    });
    let terminals = window.update(|_, cx| HcTerminals::try_global(cx).unwrap());
    wait_until(window, Duration::from_secs(10), "sleep", |window| {
        terminals.read_with(window, |terminals, _| {
            terminals
                .record("busy")
                .and_then(|record| record.foreground.as_ref())
                .is_some_and(|foreground| foreground.name == "sleep")
        })
    });
    window
        .update(|_, cx| hc_terminal::interrupt("busy".to_owned(), cx))
        .await
        .unwrap();
    wait_until(window, Duration::from_secs(10), "the shell", |window| {
        terminals.read_with(window, |terminals, _| {
            terminals
                .record("busy")
                .and_then(|record| record.foreground.as_ref())
                .is_none_or(|foreground| foreground.name != "sleep")
        })
    });
}

/// The agents' hub starts programs with the editor's label, for a tile to show.
#[gpui::test]
#[ignore]
async fn a_program_started_by_others_with_our_label_is_found(cx: &mut TestAppContext) {
    let core = IsolatedCore::start();
    let started = core
        .rpc_call(
            "terminal.run",
            serde_json::json!({
                "argv": ["sleep", "300"],
                "labels": { KEY_LABEL: "from-hub" },
            }),
        )
        .unwrap();
    let window = init_test_window(cx, Some(core.socket_path()));
    let program = window
        .update(|_, cx| hc_terminal::open(shell_options("from-hub", 100), cx))
        .await
        .unwrap();
    assert!(program.resumed, "{started}");
}

/// Real Herdr reports every capability Intendo needs and triggers no upgrade warning.
#[gpui::test]
#[ignore]
async fn real_herdr_satisfies_compatibility_check(cx: &mut TestAppContext) {
    let core = IsolatedCore::start();
    let window = init_test_window(cx, Some(core.socket_path()));
    window
        .update(|_, cx| hc_terminal::ensure_running(cx))
        .await
        .unwrap();
    let terminals = window.update(|_, cx| HcTerminals::try_global(cx).unwrap());
    terminals.read_with(window, |terminals, _| {
        assert!(terminals.is_connected());
        assert_eq!(terminals.outdated_server(), None);
    });
}
