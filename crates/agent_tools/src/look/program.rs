use std::collections::HashMap;
use std::path::Path;
use std::process::ExitStatus;
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use alacritty_terminal::Term;
use alacritty_terminal::event::{Event, EventListener, WindowSize};
use alacritty_terminal::event_loop::{EventLoop, EventLoopSender, Msg};
use alacritty_terminal::sync::FairMutex;
use alacritty_terminal::term::{Config, TermMode, test::TermSize};
use alacritty_terminal::tty::{self, Options, Shell};
use anyhow::{Context as _, Result, anyhow, bail};
use rustix::io::Errno;
use rustix::process::{
    Pid, Signal, kill_process, kill_process_group, test_kill_process, test_kill_process_group,
};
use sysinfo::{ProcessRefreshKind, RefreshKind, System};

use super::capture::{self, Capture};
use super::screen::Screen;
use super::{Step, input, screen};

const QUIET: Duration = Duration::from_millis(500);
const BEFORE_INPUT: Duration = Duration::from_secs(2);
const FIRST_FRAME: Duration = Duration::from_secs(10);
/// For what never stands still, and what is not ready by then can be looked at again.
const LIMIT: Duration = Duration::from_secs(5);
pub(super) const IDLE: Duration = Duration::from_secs(600);

pub(super) struct Program {
    terminal: Arc<FairMutex<Term<Listener>>>,
    sender: EventLoopSender,
    activity: Sender<Activity>,
    shared: Arc<Shared>,
    waiter: Option<JoinHandle<Result<()>>>,
    previous: Option<(String, Screen)>,
}

enum WaitFor {
    FirstFrame,
    Update,
}

enum Activity {
    Look,
    Stop,
    Exited,
}

struct State {
    size: WindowSize,
    dirty: bool,
    exit: Option<ExitStatus>,
    ended: bool,
    expired: bool,
}

struct Shared {
    state: Mutex<State>,
    changed: Condvar,
    sender: OnceLock<EventLoopSender>,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

#[derive(Clone)]
struct Listener {
    shared: Arc<Shared>,
    activity: Sender<Activity>,
}

impl EventListener for Listener {
    fn send_event(&self, event: Event) {
        let reply = match event {
            Event::Wakeup => {
                self.shared.lock().dirty = true;
                self.shared.changed.notify_all();
                return;
            }
            // Exit follows ChildExit only after the last bytes have been read.
            Event::ChildExit(status) => {
                self.shared.lock().exit = Some(status);
                return;
            }
            Event::Exit => {
                self.shared.lock().ended = true;
                self.shared.changed.notify_all();
                if let Err(error) = self.activity.send(Activity::Exited) {
                    log::debug!("terminal already stopped: {error}");
                }
                return;
            }
            Event::PtyWrite(text) => text,
            Event::TextAreaSizeRequest(answer) => answer(self.shared.lock().size),
            Event::ColorRequest(index, answer) => answer(screen::palette(index)),
            _ => return,
        };
        if let Some(sender) = self.shared.sender.get()
            && let Err(error) = sender.send(Msg::Input(reply.into_bytes().into()))
        {
            log::warn!("answering the terminal: {error}");
        }
    }
}

/// `chosen`: the columns and rows that were asked for. The others stay as they are.
pub(super) fn size(
    chosen: (Option<u16>, Option<u16>),
    current: Option<WindowSize>,
) -> Result<WindowSize> {
    let (columns, rows) = current.map_or((100, 30), |size| (size.num_cols, size.num_lines));
    let (columns, rows) = (chosen.0.unwrap_or(columns), chosen.1.unwrap_or(rows));
    if !(2..=500).contains(&columns) || !(1..=200).contains(&rows) {
        bail!("Choose between 2 and 500 columns and between 1 and 200 rows.");
    }
    Ok(WindowSize {
        num_cols: columns,
        num_lines: rows,
        cell_width: 8,
        cell_height: 16,
    })
}

impl Program {
    pub(super) fn start(
        folder: &Path,
        size: WindowSize,
        command: &str,
        idle: Duration,
    ) -> Result<Self> {
        let shared = Arc::new(Shared {
            state: Mutex::new(State {
                size,
                dirty: true,
                exit: None,
                ended: false,
                expired: false,
            }),
            changed: Condvar::new(),
            sender: OnceLock::new(),
        });
        let (activity, events) = mpsc::channel();
        let listener = Listener {
            shared: shared.clone(),
            activity: activity.clone(),
        };
        let config = Config {
            scrolling_history: 0,
            ..Config::default()
        };
        let terminal = Arc::new(FairMutex::new(Term::new(
            config,
            &dimensions(size),
            listener.clone(),
        )));
        let arguments = agent_launch::program_arguments(folder, command)
            .context("Cannot prepare the program. Check your folder and try again.")?;
        let options = Options {
            shell: Some(Shell::new("/usr/bin/env".into(), arguments)),
            working_directory: Some(folder.to_owned()),
            drain_on_exit: true,
            ..Options::default()
        };
        let pty = tty::new(&options, size, 0)
            .context("could not start the terminal, check the command and try again")?;
        // tty::new calls setsid, giving the program a group of its own.
        let group = Pid::from_raw(pty.child().id() as i32).context("missing terminal process")?;
        let reader = EventLoop::new(
            terminal.clone(),
            listener,
            pty,
            options.drain_on_exit,
            false,
        )?;
        let sender = reader.channel();
        shared.sender.get_or_init(|| sender.clone());
        let waiter = thread::Builder::new().name("look".into()).spawn({
            let shared = shared.clone();
            move || {
                let reader = reader.spawn();
                loop {
                    match events.recv_timeout(idle) {
                        Ok(Activity::Look) => continue,
                        Err(RecvTimeoutError::Timeout) => shared.lock().expired = true,
                        _ => {}
                    }
                    break;
                }
                let children = if shared.lock().ended {
                    Vec::new()
                } else {
                    descendants(group)
                };
                stop_processes(group, &children)?;
                // Dropping the PTY reaps the child, even if the reader stopped on an I/O error.
                drop(
                    reader
                        .join()
                        .map_err(|_| anyhow!("the terminal reader failed"))?,
                );
                wait_for_end(group, &children)?;
                let mut state = shared.lock();
                state.ended = true;
                shared.changed.notify_all();
                Ok(())
            }
        })?;
        Ok(Self {
            terminal,
            sender,
            activity,
            shared,
            waiter: Some(waiter),
            previous: None,
        })
    }

    pub(super) fn size(&self) -> WindowSize {
        self.shared.lock().size
    }

    pub(super) fn show(
        &mut self,
        step: &Step,
        size: WindowSize,
        capture: Option<&mut Capture>,
    ) -> Result<String> {
        let start = Instant::now();
        let does_nothing = input::is_empty(step);
        let mut wait = WaitFor::Update;
        if self.previous.is_none() {
            if does_nothing {
                wait = WaitFor::FirstFrame;
            } else {
                // Switching to raw mode can flush pending input and change arrow key codes.
                // A silent program may already be waiting for that input.
                self.wait_for_screen(WaitFor::FirstFrame, start + BEFORE_INPUT, None);
            }
        }
        let state = self.shared.lock();
        let resize = size.num_cols != state.size.num_cols || size.num_lines != state.size.num_lines;
        let ended = state.ended || state.exit.is_some() || state.expired;
        drop(state);
        if ended && (resize || !does_nothing) {
            bail!(
                "The program ended. Give a command to start it again or call look with no arguments for its last screen."
            );
        }
        if !ended {
            if self.activity.send(Activity::Look).is_err() {
                bail!("The terminal closed. Call look again for its last screen.");
            }
            if resize {
                self.shared.lock().size = size;
                self.terminal.lock().resize(dimensions(size));
                self.sender
                    .send(Msg::Resize(size))
                    .context("the program ended before it could resize, give a new command")?;
                if !does_nothing {
                    // Another button can be where the one to click was in the old size.
                    self.wait_for_screen(WaitFor::Update, start + BEFORE_INPUT, None);
                }
            }
            let bytes = input::bytes(&self.terminal.lock(), step)?;
            if !bytes.is_empty() {
                self.sender
                    .send(Msg::Input(bytes.into()))
                    .context("the program ended before it could take input, give a new command")?;
            }
        }
        let limit = match wait {
            WaitFor::FirstFrame => FIRST_FRAME,
            WaitFor::Update => LIMIT,
        };
        let (screen, status) = self.wait_for_screen(wait, start + limit, capture);
        let header = format!("{} × {}, {status}", size.num_cols, size.num_lines);
        if let Some((last_header, last_screen)) = &self.previous
            && *last_header == header
            && *last_screen == screen
        {
            return Ok(format!("{header}, screen unchanged"));
        }
        let answer = if screen.words.is_empty() {
            header.clone()
        } else {
            format!("{header}\n{}", screen.words)
        };
        self.previous = Some((header, screen));
        Ok(answer)
    }

    fn wait_for_screen(
        &self,
        wait: WaitFor,
        deadline: Instant,
        capture: Option<&mut Capture>,
    ) -> (Screen, String) {
        let mut quiet = Instant::now() + QUIET;
        let mut screen = Screen::default();
        loop {
            // The reader can send an event while holding the terminal. Always take
            // these locks in that order, and release the terminal before waiting.
            let terminal = self.terminal.lock();
            let mut state = self.shared.lock();
            if state.dirty || state.ended || screen.words.is_empty() {
                let current = screen::describe(&terminal);
                // Many programs shimmer for as long as they are open. That is no reason to wait.
                if !screen.is_written_like(&current) {
                    quiet = Instant::now() + QUIET;
                }
                screen = current;
                state.dirty = false;
            }
            let now = Instant::now();
            let until = if matches!(wait, WaitFor::FirstFrame) && screen.words.is_empty() {
                deadline
            } else {
                quiet.min(deadline)
            };
            if state.ended || now >= until {
                let status = if state.expired {
                    "stopped after 10 minutes without a look".into()
                } else if let Some(status) = state.exit.filter(|_| state.ended) {
                    status.code().map_or_else(
                        || format!("ended by {status}"),
                        |code| format!("ended with {code}"),
                    )
                } else if state.ended {
                    "ended".into()
                } else if screen.words.is_empty() {
                    "runs, nothing on the screen".into()
                } else if now < quiet {
                    "runs, still changing".into()
                } else {
                    "runs".into()
                };
                if let Some(capture) = capture {
                    let size = state.size;
                    let has_quit = state.ended && state.exit.is_some_and(|it| it.success());
                    let full_screen = terminal.mode().contains(TermMode::ALT_SCREEN);
                    drop(state);
                    let ansi = if capture.keeps_screen() {
                        capture::encode(&terminal)
                    } else {
                        None
                    };
                    drop(terminal);
                    capture.record(ansi, size, full_screen, has_quit);
                }
                return (screen, status);
            }
            drop(terminal);
            drop(
                self.shared
                    .changed
                    .wait_timeout(state, until - now)
                    .unwrap_or_else(PoisonError::into_inner),
            );
        }
    }

    pub(super) fn stop(&mut self) -> Result<()> {
        if let Some(waiter) = self.waiter.take() {
            if let Err(error) = self.activity.send(Activity::Stop) {
                log::debug!("terminal already ended: {error}");
            }
            waiter
                .join()
                .map_err(|_| anyhow!("could not wait for the program to stop"))??;
        }
        Ok(())
    }
}

impl Drop for Program {
    fn drop(&mut self) {
        if let Err(error) = self.stop() {
            log::error!("closing the terminal: {error:#}");
        }
    }
}

fn dimensions(size: WindowSize) -> TermSize {
    TermSize::new(usize::from(size.num_cols), usize::from(size.num_lines))
}

// A child can leave the terminal's group with setsid. A double fork that
// has already been reparented cannot be traced back by a process snapshot.
fn descendants(group: Pid) -> Vec<Pid> {
    let system = System::new_with_specifics(
        RefreshKind::nothing().with_processes(ProcessRefreshKind::nothing()),
    );
    let mut by_parent = HashMap::<u32, Vec<Pid>>::new();
    for process in system.processes().values() {
        if let Some(parent) = process.parent()
            && let Some(pid) = Pid::from_raw(process.pid().as_u32() as i32)
        {
            by_parent.entry(parent.as_u32()).or_default().push(pid);
        }
    }
    let mut children = Vec::new();
    let mut parents = vec![group];
    while let Some(parent) = parents.pop() {
        if let Some(found) = by_parent.remove(&(parent.as_raw_pid() as u32)) {
            parents.extend_from_slice(&found);
            children.extend(found);
        }
    }
    children
}

fn stop_processes(group: Pid, children: &[Pid]) -> Result<()> {
    // On Darwin a group consisting only of zombies can return EPERM until reaped.
    // Only the subsequent disappearance of the group confirms that it stopped.
    let stopped = |result: rustix::io::Result<()>| match result {
        Ok(()) | Err(Errno::SRCH | Errno::PERM) => Ok(()),
        Err(error) => Err(error).context("stopping the program and its children"),
    };
    stopped(kill_process_group(group, Signal::KILL))?;
    for child in children {
        stopped(kill_process(*child, Signal::KILL))?;
    }
    Ok(())
}

fn wait_for_end(group: Pid, children: &[Pid]) -> Result<()> {
    // Only the direct child is ours to reap. Its children are reaped by the system.
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        let status = test_kill_process_group(group);
        let mut pending =
            std::iter::once(status).chain(children.iter().copied().map(test_kill_process));
        match pending.find(|result| *result != Err(Errno::SRCH)) {
            None => return Ok(()),
            Some(Ok(()) | Err(Errno::PERM)) if Instant::now() < deadline => {
                thread::park_timeout(Duration::from_millis(10));
            }
            Some(Ok(()) | Err(Errno::PERM)) => {
                bail!("The program still has children. Stop them and try again.")
            }
            Some(Err(error)) => return Err(error).context("checking that the program stopped"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_idle_program_ends_and_keeps_its_screen() {
        let folder = tempfile::tempdir().unwrap();
        let size = size((None, None), None).unwrap();
        let mut program = Program::start(
            folder.path(),
            size,
            "echo ready; exec sleep 600",
            Duration::from_millis(300),
        )
        .unwrap();
        let answer = program.show(&Step::default(), size, None).unwrap();
        assert!(
            answer.contains("stopped") && answer.ends_with("ready"),
            "{answer}"
        );
        program.stop().unwrap();
    }
}
