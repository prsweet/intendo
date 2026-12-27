#[cfg(target_os = "macos")]
mod capture;
#[cfg(target_os = "macos")]
mod input;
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
use {
    anyhow::Context as _,
    program::Program,
    std::path::PathBuf,
    std::time::{Duration, Instant},
};

/// As many as the schema says.
#[cfg(target_os = "macos")]
const STEPS: usize = 12;
/// Some CLIs give a tool a minute.
#[cfg(target_os = "macos")]
const ALL_STEPS: Duration = Duration::from_secs(40);

#[derive(Debug, Default, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct Input {
    /// Start or replace the program in your folder.
    command: Option<String>,
    /// Click on these words of the screen, or on a cell such as "12,5" (column, line).
    click: Option<String>,
    /// Point there without a click.
    hover: Option<String>,
    /// Then type this.
    text: String,
    /// Then press these, e.g. enter, esc, up, ctrl+c.
    keys: Vec<String>,
    /// What to do after that, one by one. You get the screen after each, for much less than
    /// another call takes.
    #[schemars(length(max = 12))]
    then: Vec<Step>,
    /// Width, initially 100.
    #[schemars(range(min = 2, max = 500))]
    columns: Option<u16>,
    /// Height, initially 30.
    #[schemars(range(min = 1, max = 200))]
    rows: Option<u16>,
}

#[derive(Debug, Default, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
struct Step {
    /// As above.
    click: Option<String>,
    /// As above.
    hover: Option<String>,
    /// As above.
    text: String,
    /// As above.
    keys: Vec<String>,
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
        let sizes = (input.columns, input.rows);
        let Input {
            command,
            click,
            hover,
            text,
            keys,
            then,
            ..
        } = input;
        let first = Step {
            click,
            hover,
            text,
            keys,
        };
        // Reject a mistake before it can replace or resize a running terminal.
        if then.len() > STEPS {
            bail!("Give at most {STEPS} steps in `then`.");
        }
        for step in std::iter::once(&first).chain(&then) {
            input::check(step)?;
        }
        if let Some(command) = &command {
            if command.trim().is_empty() {
                bail!("Give a command to start a program or leave it out to see the screen.");
            }
            let size = program::size(sizes, None)?;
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
        let size = program::size(sizes, Some(program.size()))?;
        let changed = capture.as_mut().and_then(capture::Capture::changed_files);
        let deadline = Instant::now() + ALL_STEPS;
        let mut answer = match program.show(&first, size, capture.as_mut()) {
            // It is not known yet what can be clicked in a program that has only started.
            Err(error) if command.is_some() => {
                let screen = program.show(&Step::default(), size, capture.as_mut())?;
                bail!("{error:#}\n{screen}");
            }
            answer => answer?,
        };
        for (index, step) in then.iter().enumerate() {
            let shown = if Instant::now() < deadline {
                program.show(step, size, capture.as_mut())
            } else {
                Err(anyhow::anyhow!("The steps took too long."))
            };
            // What was seen before counts all the same, and would take a call to see again.
            match shown {
                Ok(screen) => answer.push_str(&format!("\n\nthen[{index}]: {screen}")),
                Err(error) => {
                    // At the end it would be read as if all of it had to be done again.
                    answer = format!(
                        "then[{index}] and what follows was not done: {error:#}\nAll before it \
                         was done:\n\n{answer}"
                    );
                    break;
                }
            }
        }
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

    /// Has the whole screen, says where it is clicked, and ends as it is told to.
    const CLICKS: &str = r#"python3 -B -c 'import sys, tty
tty.setcbreak(0)
print("\033[?1049h\033[?1003h\033[?1006h東京 [run] [stop]", flush=True)
keys = ""
while True:
    keys += sys.stdin.read(1)
    if keys[-1] in "Mm" and "<" in keys:
        print(keys.split("<")[-1], flush=True); keys = ""
    elif keys == "q":
        print("\033[?1003l\033[?1049lbye"); break
    elif keys == "x":
        print("\033[?1003l\033[?1049lbroken"); sys.exit(3)'"#;

    #[test]
    fn several_steps_in_one_call_show_the_screen_after_each() {
        let folder = tempfile::tempdir().unwrap();
        let look = Look::default();
        let show = |value| look.in_folder(folder.path(), input(value)).unwrap();
        let answer = show(json!({"command": CLICKS, "columns": 40, "then": [
            {"click": "[stop]"}, {"hover": "2,1"}, {"click": "[start]"}, {"keys": ["q"]},
        ]}));
        let parts = answer.split("\n\n").collect::<Vec<_>>();
        let [stopped, begin, click, hover] = parts.as_slice() else {
            panic!("{answer}")
        };
        assert_eq!(*begin, "40 × 30, runs\n東京 [run] [stop]");
        // The middle of the word, whose letters begin after two wide ones.
        assert!(click.starts_with("then[0]: 40 × 30, runs\n"), "{click}");
        assert!(click.ends_with("\n35;15;1M\n0;15;1M\n0;15;1m"), "{click}");
        assert!(hover.ends_with("0;15;1m\n35;2;1M"), "{hover}");
        assert_eq!(
            *stopped,
            "then[2] and what follows was not done: \"[start]\" is not on the screen.\n\
             All before it was done:"
        );
    }

    #[test]
    fn a_click_with_a_new_size_waits_until_the_buttons_are_in_their_new_place() {
        let folder = tempfile::tempdir().unwrap();
        let look = Look::default();
        let show = |value| look.in_folder(folder.path(), input(value)).unwrap();
        let command = r#"python3 -B -c 'import os, signal, sys, time, tty
tty.setcbreak(0)
def draw(*_):
    time.sleep(0.2)
    print("\033[2J\033[H\033[?1000h\033[?1006h" + " " * (os.get_terminal_size().columns - 40) + "[Run]", flush=True)
signal.signal(signal.SIGWINCH, draw); draw()
said = ""
while not said.endswith("m"): said += sys.stdin.read(1)
print(said.split("<")[-1])'"#;
        show(json!({"command": command, "columns": 80}));
        let clicked = show(json!({"columns": 120, "click": "[Run]"}));
        assert!(clicked.ends_with("0;83;1m"), "{clicked}");
    }

    #[test]
    fn what_can_not_be_clicked_in_a_new_program_comes_with_its_screen() {
        let folder = tempfile::tempdir().unwrap();
        let look = Look::default();
        let show = |value| look.in_folder(folder.path(), input(value));
        let refused = show(json!({"command": CLICKS, "click": "[start]"})).unwrap_err();
        assert_eq!(
            refused.to_string(),
            "\"[start]\" is not on the screen.\n100 × 30, runs\n東京 [run] [stop]"
        );
        // Nothing of a call with a mistake is done.
        let steps = json!([{"keys": ["enter"]}, {"click": "2,1", "hover": "2,1"}]);
        assert!(show(json!({"then": steps})).is_err());
        assert!(show(json!({"then": vec![json!({}); STEPS + 1]})).is_err());
        assert_eq!(show(json!({})).unwrap(), "100 × 30, runs, screen unchanged");
    }

    #[test]
    fn the_screen_from_before_the_program_was_quit_is_handed_in() {
        for (end, seen) in [("q", "[run]"), ("x", "broken")] {
            let folder = capture::tests::repository();
            let look = Look::default();
            let steps = json!([{"keys": [end]}, {}]);
            let answer = look
                .in_folder(
                    folder.path(),
                    input(json!({"command": CLICKS, "then": steps})),
                )
                .unwrap();
            assert!(answer.contains("then[1]"), "{answer}");
            let screen = look.finish(Ok).unwrap().unwrap();
            assert!(screen.ansi.contains(seen), "{end}: {}", screen.ansi);
        }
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
    fn colours_that_never_stand_still_are_not_waited_for() {
        let folder = tempfile::tempdir().unwrap();
        let look = Look::default();
        let command = r#"while :; do for i in 1 2 3 4; do printf "\033[H\033[3${i}mlogo"; sleep 0.05; done; done"#;
        let start = std::time::Instant::now();
        let reply = look
            .in_folder(
                folder.path(),
                input(json!({"command":command, "then":[{}]})),
            )
            .unwrap();
        assert!(reply.starts_with("100 × 30, runs\nlogo\n"), "{reply}");
        assert!(start.elapsed() < std::time::Duration::from_secs(3));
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
