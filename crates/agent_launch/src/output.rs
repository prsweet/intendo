use std::process::Output;
use std::time::Duration;

use anyhow::{Result, bail};
use smol::future::FutureExt as _;
use util::command::{Command, Stdio};

pub const CLI_TIMEOUT: Duration = Duration::from_secs(60);

pub async fn cli_output(command: &mut Command, limit: Duration) -> Result<Output> {
    let command = command.stdin(Stdio::null()).kill_on_drop(true);
    async { Ok(command.output().await?) }.or(late(limit)).await
}

pub(crate) async fn late<T>(limit: Duration) -> Result<T> {
    #[expect(clippy::disallowed_methods, reason = "the hub has no GPUI executor")]
    smol::Timer::after(limit).await;
    bail!(
        "No answer within {} seconds. Run this command in a terminal to check for a prompt, then try again.",
        limit.as_secs()
    )
}

#[cfg(all(test, unix))]
#[test]
fn a_stalled_cli_is_stopped_and_the_user_gets_a_next_step() {
    let mut command = util::command::new_command("sleep");
    let error = smol::block_on(cli_output(command.arg("10"), Duration::from_secs(1)))
        .expect_err("the command should time out");
    assert!(
        error.to_string().contains("Run this command in a terminal"),
        "{error:#}"
    );
}
