#[cfg(target_os = "macos")]
mod capture;
#[cfg(target_os = "macos")]
mod program;
#[cfg(target_os = "macos")]
mod screen;

use std::sync::{Mutex, MutexGuard, PoisonError};

use agent_hub_client::{Role, TerminalScreen};
use anyhow::{Result, bail};
use schemars::JsonSchema;
use serde::Deserialize;

#[cfg(target_os = "macos")]
use {anyhow::Context as _, program::Program, std::path::PathBuf};

#[derive(Debug, Default, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct Input {
    /// Start or replace the program in your folder.
    command: Option<String>,
    /// Type this first.
    text: String,
    /// Then press these, e.g. enter, esc, up, ctrl+c.
    keys: Vec<String>,
    /// Width, initially 100.
    #[schemars(range(min = 2, max = 500))]
    columns: Option<u16>,
    /// Height, initially 30.
    #[schemars(range(min = 1, max = 200))]
    rows: Option<u16>,
}

#[derive(Default)]
pub struct Look {
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    closed: bool,
    #[cfg(target_os = "macos")]
    program: Option<Program>,
    #[cfg(target_os = "macos")]
    capture: Option<capture::Capture>,
}

impl State {
    fn stop(&mut self) -> Result<()> {
        #[cfg(target_os = "macos")]
        if let Some(mut program) = self.program.take() {
            program.stop()?;
        }
        Ok(())
    }
}

impl Look {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    #[cfg(target_os = "macos")]
    pub fn show(&self, input: Input, role: Option<Role>) -> Result<String> {
        let folder = std::env::var_os(agent_hub_client::FOLDER_VARIABLE)
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
            .context("Your folder is unknown. Restart the agent to use look.")?;
        self.run(&folder, input, role)
    }

    #[cfg(not(target_os = "macos"))]
    pub fn show(&self, _: Input, _: Option<Role>) -> Result<String> {
        bail!("This system cannot isolate a terminal. Use your CLI to run the program.")
    }

    #[cfg(all(test, target_os = "macos"))]
    fn in_folder(&self, folder: &std::path::Path, input: Input) -> Result<String> {
        self.run(folder, input, Some(Role::Writer))
    }

    #[cfg(target_os = "macos")]
    fn run(&self, folder: &std::path::Path, input: Input, role: Option<Role>) -> Result<String> {
        let mut state = self.state.try_lock().map_err(|_| {
            anyhow::anyhow!("Wait for the previous look or finish to return before calling look.")
        })?;
        if state.closed {
            bail!("This session ended. Start a new one to use look.");
        }
        // Reject a bad key before it can replace or resize a running terminal.
        keys(&input.keys, false)?;
        if let Some(command) = &input.command {
            if command.trim().is_empty() {
                bail!("Give a command to start a program or leave it out to see the screen.");
            }
            let size = input.size(None)?;
            state.stop()?;
            state.program = Some(Program::start(folder, size, command, program::IDLE)?);
            let save = matches!(role, Some(Role::Writer | Role::Tester));
            state.capture = Some(capture::Capture::new(folder, save.then_some(command)));
        }
        let State {
            program, capture, ..
        } = &mut *state;
        let program = program
            .as_mut()
            .context("No program has started. Call look with a command first.")?;
        let changed = capture.as_mut().and_then(capture::Capture::changed_files);
        let mut answer = program.show(input, capture.as_mut())?;
        if let Some(names) = changed {
            answer.push_str(&format!("\nChanged after this program started: {names}"));
        }
        Ok(answer)
    }

    /// Calls arrive on different threads. Another look must not start a program
    /// between stopping this one and the hub accepting the work.
    pub fn finish<T>(
        &self,
        hand_in: impl FnOnce(Option<TerminalScreen>) -> Result<T>,
    ) -> Result<T> {
        let mut state = self.lock();
        state.stop()?;
        #[cfg(target_os = "macos")]
        let screen = state.capture.as_mut().and_then(capture::Capture::hand_in);
        #[cfg(not(target_os = "macos"))]
        let screen = None;
        // A letter waiting at finish can send the agent back to work without another look.
        let answer = hand_in(screen)?;
        #[cfg(target_os = "macos")]
        {
            state.capture = None;
        }
        Ok(answer)
    }

    pub fn shutdown(&self) -> Result<()> {
        let mut state = self.lock();
        state.closed = true;
        state.stop()
    }
}

#[cfg(target_os = "macos")]
fn keys(names: &[String], application_cursor: bool) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    for key in names {
        let name = key.to_ascii_lowercase();
        let mut parts = name.split('+').collect::<Vec<_>>();
        let last = parts.pop().unwrap_or_default();
        let mut modifier = 0;
        for part in parts {
            modifier |= match part {
                "shift" => 1,
                "alt" => 2,
                "ctrl" | "control" => 4,
                _ => bail!("Unknown modifier in {key}. Use ctrl, alt or shift."),
            };
        }
        let shift = modifier & 1 != 0;
        let alt = modifier & 2 != 0;
        let control = modifier & 4 != 0;
        let modifier = modifier + 1;
        let special = match last {
            "up" => "A",
            "down" => "B",
            "right" => "C",
            "left" => "D",
            "home" => "H",
            "end" => "F",
            "insert" => "2~",
            "del" | "delete" => "3~",
            "pageup" | "pgup" => "5~",
            "pagedown" | "pgdn" => "6~",
            "f1" => "P",
            "f2" => "Q",
            "f3" => "R",
            "f4" => "S",
            "f5" => "15~",
            "f6" => "17~",
            "f7" => "18~",
            "f8" => "19~",
            "f9" => "20~",
            "f10" => "21~",
            "f11" => "23~",
            "f12" => "24~",
            _ => "",
        };
        if !special.is_empty() {
            let sequence = if let Some(number) = special.strip_suffix('~') {
                if modifier == 1 {
                    format!("\x1b[{special}")
                } else {
                    format!("\x1b[{number};{modifier}~")
                }
            } else if modifier != 1 {
                format!("\x1b[1;{modifier}{special}")
            } else if application_cursor || last.starts_with('f') {
                format!("\x1bO{special}")
            } else {
                format!("\x1b[{special}")
            };
            bytes.extend(sequence.bytes());
            continue;
        }
        if alt {
            bytes.push(0x1b);
        }
        let code = match last {
            "enter" | "return" => b'\r',
            "esc" | "escape" => 0x1b,
            "tab" if shift => {
                bytes.extend(b"\x1b[Z");
                continue;
            }
            "tab" => b'\t',
            "backspace" => 0x7f,
            "space" => b' ',
            "backslash" => b'\\',
            _ => match last.as_bytes() {
                [byte] if byte.is_ascii_graphic() => *byte,
                _ => bail!(
                    "Unknown key {key:?}. Try enter, esc, up or ctrl+c, or send words as text."
                ),
            },
        };
        bytes.push(if control {
            code & 0x1f
        } else if shift {
            code.to_ascii_uppercase()
        } else {
            code
        });
    }
    Ok(bytes)
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use rustix::io::Errno;
    use rustix::process::{Pid, test_kill_process};
    use serde_json::{Value, json};

    use super::*;

    fn input(value: Value) -> Input {
        serde_json::from_value(value).unwrap()
    }

    #[test]
    fn a_refused_finish_keeps_the_last_look_until_an_accepted_finish() {
        let folder = capture::tests::repository();
        let look = Look::default();
        look.in_folder(folder.path(), input(json!({"command":"echo hello"})))
            .unwrap();
        let refused: Result<()> = look.finish(|screen| {
            assert!(screen.unwrap().changes.is_empty());
            bail!("a letter arrived")
        });
        assert!(refused.is_err());
        std::fs::write(folder.path().join("file"), "more").unwrap();
        let screen = look.finish(Ok).unwrap().unwrap();
        assert!(screen.changes.paths == ["file"] && screen.ansi.contains("hello"));
        assert!(look.finish(Ok).unwrap().is_none());
    }

    #[test]
    fn the_runner_sees_the_program_without_saving_a_screen() {
        let folder = tempfile::tempdir().unwrap();
        let look = Look::default();
        let words = look
            .run(
                folder.path(),
                input(json!({"command":"echo hello"})),
                Some(Role::Runner),
            )
            .unwrap();
        assert!(words.contains("hello"));
        assert!(look.finish(Ok).unwrap().is_none());
    }

    #[test]
    fn text_is_typed_before_keys_and_the_last_screen_survives_exit() {
        let folder = tempfile::tempdir().unwrap();
        let look = Look::default();
        let show = |value| look.in_folder(folder.path(), input(value));
        assert!(show(json!({})).unwrap_err().to_string().contains("command"));
        let command = "printf 'ready'; read -r line; stty size; echo \"got $line\"; exit 1";
        let first = show(json!({"command": command})).unwrap();
        assert_eq!(first, "100 × 30, runs\nready");
        assert!(show(json!({"keys":["wrong"]})).is_err());
        assert!(show(json!({"columns":1})).is_err());
        let unchanged = show(json!({})).unwrap();
        assert_eq!(unchanged, "100 × 30, runs, screen unchanged");
        let last = show(json!({"text":"abc","keys":["enter"],"columns":80,"rows":18})).unwrap();
        assert!(last.starts_with("80 × 18, ended with 1"), "{last}");
        assert!(last.ends_with("18 80\ngot abc"), "{last}");
        assert!(show(json!({"keys":["enter"]})).is_err());
        assert_eq!(
            show(json!({})).unwrap(),
            "80 × 18, ended with 1, screen unchanged"
        );
    }

    #[test]
    fn the_shell_and_its_child_are_gone_before_the_work_is_handed_in() {
        let folder = tempfile::tempdir().unwrap();
        let look = Look::default();
        let command = "trap '' HUP TERM; sleep 600 & echo $$ $!; wait";
        let running = look
            .in_folder(folder.path(), input(json!({"command":command})))
            .unwrap();
        let ids = running
            .lines()
            .nth(1)
            .unwrap()
            .split_whitespace()
            .map(|raw| Pid::from_raw(raw.parse().unwrap()).unwrap())
            .collect::<Vec<_>>();
        assert_eq!(ids.len(), 2, "{running}");
        for pid in &ids {
            assert!(test_kill_process(*pid).is_ok());
        }
        look.finish(|_| {
            for pid in ids {
                assert_eq!(test_kill_process(pid), Err(Errno::SRCH));
            }
            assert!(
                look.in_folder(folder.path(), input(json!({"command":"true"})))
                    .is_err()
            );
            Ok(())
        })
        .unwrap();
    }

    #[test]
    fn replacing_and_closing_stop_the_program() {
        let folder = tempfile::tempdir().unwrap();
        let look = Look::default();
        let start = || {
            let reply = look
                .in_folder(
                    folder.path(),
                    input(json!({"command":"echo $$; exec sleep 600"})),
                )
                .unwrap();
            Pid::from_raw(reply.lines().nth(1).unwrap().parse().unwrap()).unwrap()
        };
        let first = start();
        let second = start();
        assert_eq!(test_kill_process(first), Err(Errno::SRCH));
        look.shutdown().unwrap();
        assert_eq!(test_kill_process(second), Err(Errno::SRCH));
        assert!(
            look.in_folder(folder.path(), input(json!({"command":"true"})))
                .is_err()
        );
    }

    #[test]
    fn a_program_can_use_its_terminal_and_sees_no_agent_variables() {
        let folder = tempfile::tempdir().unwrap();
        let look = Look::default();
        let command = r#"printf terminal > /dev/tty && printf out > /dev/stdout && printf err > /dev/stderr && echo ok > here && env | grep -E '^(INTENDO|HC_|HERDR)' || exit 0"#;
        let answer = look
            .in_folder(folder.path(), input(json!({"command":command})))
            .unwrap();
        assert_eq!(answer, "100 × 30, ended with 0\nterminalouterr");
        assert!(folder.path().join("here").is_file());
    }

    #[test]
    fn key_names_use_terminal_cursor_mode() {
        let names = ["enter", "esc", "up", "ctrl+c", "alt+x", "shift+tab", "f5"].map(String::from);
        assert_eq!(
            keys(&names, false).unwrap(),
            b"\r\x1b\x1b[A\x03\x1bx\x1b[Z\x1b[15~"
        );
        assert_eq!(keys(&["up".into()], true).unwrap(), b"\x1bOA");
    }

    #[test]
    fn repeated_cursor_updates_and_identical_frames_are_quiet() {
        let folder = tempfile::tempdir().unwrap();
        let look = Look::default();
        let command = r#"for i in 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16 17 18; do printf '\033[?25l\rready'; sleep 0.08; done; echo changed"#;
        let start = std::time::Instant::now();
        let reply = look
            .in_folder(folder.path(), input(json!({"command":command})))
            .unwrap();
        assert_eq!(reply, "100 × 30, runs\nready");
        assert!(start.elapsed() < std::time::Duration::from_millis(1400));
    }

    #[test]
    fn a_new_program_gets_its_input_after_setting_up_the_terminal() {
        let folder = tempfile::tempdir().unwrap();
        let look = Look::default();
        // Casebook's tty.setcbreak flushes the Down key when it arrives before the first frame.
        let command = r#"python3 -B -c 'import tty, sys
tty.setcbreak(0)
print("\033[?1hready", flush=True)
print(sys.stdin.buffer.read(4).hex())'"#;
        let answer = look
            .in_folder(
                folder.path(),
                input(json!({"command": command, "text": "A", "keys": ["down"]})),
            )
            .unwrap();
        assert!(answer.ends_with("ready\n411b4f42"), "{answer}");
    }

    #[test]
    fn a_silent_prompt_gets_its_input_without_the_full_screen_timeout() {
        let folder = tempfile::tempdir().unwrap();
        let look = Look::default();
        let start = std::time::Instant::now();
        let command = r#"read -r name; echo "hello $name""#;
        let answer = look
            .in_folder(
                folder.path(),
                input(json!({"command": command, "text": "Ada", "keys": ["enter"]})),
            )
            .unwrap();
        assert!(answer.ends_with("hello Ada"), "{answer}");
        assert!(start.elapsed() < std::time::Duration::from_secs(4));
    }

    #[test]
    fn a_colour_change_beyond_the_examples_counts() {
        let folder = tempfile::tempdir().unwrap();
        let look = Look::default();
        let show = |value| look.in_folder(folder.path(), input(value)).unwrap();
        let command = r#"stty -echo
printf '\033[31m1\033[0m \033[31m2\033[0m \033[31m3\033[0m \033[32m4\033[0m \033[32m5\033[0m \033[32m6\033[0m \033[31m7\033[0m \033[32m8\033[0m'
read -r key
printf '\033[1;13H\033[32m7\033[0m \033[31m8\033[0m'
read -r key"#;
        let first = show(json!({"command":command}));
        assert!(first.contains("and 1 more"), "{first}");
        assert_eq!(show(json!({"keys":["enter"]})), first);
        assert!(show(json!({})).contains("screen unchanged"));
    }

    #[test]
    fn a_slow_first_frame_is_returned_by_the_starting_call() {
        let folder = tempfile::tempdir().unwrap();
        let look = Look::default();
        let command = "sleep 0.7; echo loaded; read line";
        let answer = look
            .in_folder(folder.path(), input(json!({"command":command})))
            .unwrap();
        assert_eq!(answer, "100 × 30, runs\nloaded");
    }

    #[test]
    fn finishing_also_waits_for_a_child_that_started_a_new_session() {
        let folder = tempfile::tempdir().unwrap();
        let look = Look::default();
        let command = r#"/usr/bin/python3 -B -c 'import os, time; os.setsid(); print(os.getpid(), flush=True); time.sleep(4)' & wait"#;
        let answer = look
            .in_folder(folder.path(), input(json!({"command":command})))
            .unwrap();
        let child = Pid::from_raw(answer.lines().nth(1).unwrap().parse().unwrap()).unwrap();
        assert!(test_kill_process(child).is_ok());
        look.finish(|_| {
            assert_eq!(test_kill_process(child), Err(Errno::SRCH));
            Ok(())
        })
        .unwrap();
    }

    #[test]
    fn replacing_a_shell_as_its_children_exit_does_not_refuse_the_next_call() {
        let folder = tempfile::tempdir().unwrap();
        let look = Look::default();
        let command = "for delay in 01 02 03 04 05 06 07 08; do sleep 0.$delay & done; sleep 0.04";
        for _ in 0..8 {
            let screen = look
                .in_folder(folder.path(), input(json!({"command":command})))
                .unwrap();
            assert!(screen.contains("ended with 0"), "{screen}");
        }
        look.finish(|_| Ok(())).unwrap();
    }
}
