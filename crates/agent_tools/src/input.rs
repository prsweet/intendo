//! What the CLI says to its tools, and the moment in which an update can take over: a
//! CLI starts its tools only once, so the new version goes on with the same input and
//! output.

#[cfg(unix)]
pub use on_unix::Input;

#[cfg(not(unix))]
pub use elsewhere::Input;

#[cfg(unix)]
mod on_unix {
    use std::fs::File;
    use std::io::{BufRead as _, BufReader};
    use std::os::fd::AsFd as _;
    use std::path::Path;

    use agent_hub::Program;
    use anyhow::{Context as _, Result};
    use rustix::event::{PollFd, PollFlags, Timespec, poll};
    use rustix::io::Errno;

    /// How often an idle server looks whether it was replaced.
    const LOOK_INTERVAL: Timespec = Timespec {
        tv_sec: 30,
        tv_nsec: 0,
    };

    pub struct Input {
        /// Not the one of the standard library, which does not say what it has read ahead.
        lines: BufReader<File>,
        program: Program,
    }

    impl Input {
        pub fn open() -> Result<Self> {
            let input = std::io::stdin().as_fd().try_clone_to_owned();
            Ok(Self {
                lines: BufReader::new(File::from(input.context("opening the input")?)),
                program: Program::running()?,
            })
        }

        /// `None` at the end. `hand_over` gets the program that replaced this one, and
        /// only when nothing was read that would be lost with this process.
        pub fn next_line(&mut self, hand_over: impl Fn(&Path)) -> Result<Option<String>> {
            while self.lines.buffer().is_empty() {
                let has_input = self.wait()?;
                if self.program.is_replaced() {
                    hand_over(self.program.path());
                }
                if has_input {
                    break;
                }
            }
            let mut line = String::new();
            let length = self.lines.read_line(&mut line).context("reading")?;
            Ok((length > 0).then_some(line))
        }

        fn wait(&self) -> Result<bool> {
            let mut input = [PollFd::new(self.lines.get_ref(), PollFlags::IN)];
            match poll(&mut input, Some(&LOOK_INTERVAL)) {
                Ok(ready) => Ok(ready > 0),
                Err(Errno::INTR) => Ok(false),
                Err(error) => Err(error).context("waiting for the CLI"),
            }
        }
    }
}

#[cfg(not(unix))]
mod elsewhere {
    use std::path::Path;

    use anyhow::Result;

    pub struct Input;

    impl Input {
        pub fn open() -> Result<Self> {
            Ok(Self)
        }

        pub fn next_line(&mut self, _hand_over: impl Fn(&Path)) -> Result<Option<String>> {
            let mut line = String::new();
            let length = std::io::stdin().read_line(&mut line)?;
            Ok((length > 0).then_some(line))
        }
    }
}
