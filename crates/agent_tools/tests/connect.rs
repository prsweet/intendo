#![cfg(unix)]

use std::os::unix::fs::PermissionsExt as _;
use std::path::Path;
use std::process::{Command, Output};

use serde_json::Value;

fn write_script(dir: &Path, name: &str, body: &str) {
    let path = dir.join(name);
    std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).expect("write fake cli");
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755))
        .expect("chmod fake cli");
}

// Tests invoke the compiled `intendo-agents` binary against isolated temp directories and fake CLIs.
#[allow(clippy::disallowed_methods)]
fn run_bin(temp: &Path, bin_dir: &Path, args: &[&str]) -> Output {
    let mut command = Command::new(env!("CARGO_BIN_EXE_intendo-agents"));
    for (key, _) in std::env::vars_os() {
        if key.to_string_lossy().starts_with("HC_") {
            command.env_remove(key);
        }
    }
    command
        .args(args)
        .env("HOME", temp)
        .env("CODEX_HOME", temp.join("codex-home"))
        .env("CLAUDE_CONFIG_DIR", temp.join("claude-cfg"))
        .env("XDG_CONFIG_HOME", temp.join("xdg-cfg"))
        .env("PATH", bin_dir)
        .output()
        .expect("run intendo-agents")
}

#[test]
fn connect_finishes_when_the_window_blocks_sigchld() -> anyhow::Result<()> {
    use std::time::Duration;

    let temp = tempfile::tempdir()?;
    let root = temp.path();
    let bin = root.join("bin");
    std::fs::create_dir(&bin)?;
    std::fs::create_dir(root.join("codex-home"))?;
    write_script(
        &bin,
        "codex",
        r#"exec >/dev/null 2>&1
printf '[mcp_servers.intendo]\ncommand = "%s"\n' "$5" > "$CODEX_HOME/config.toml"
/bin/chmod 600 "$CODEX_HOME/config.toml""#,
    );
    // Start Connect with the mask it inherits from a dispatch worker,
    // without changing the signal mask of the test runner.
    let mut command = util::command::new_command("python3");
    command
        .env_clear()
        .env("HOME", root)
        .env("CODEX_HOME", root.join("codex-home"))
        .args([
            "-I",
            "-S",
            "-c",
            r#"
import os, signal, sys
signal.pthread_sigmask(signal.SIG_BLOCK, {signal.SIGCHLD})
os.environ["PATH"] = sys.argv[1]
os.execv(sys.argv[2], sys.argv[2:])
"#,
        ])
        .arg(&bin)
        .arg(env!("CARGO_BIN_EXE_intendo-agents"))
        .args(["connect", "--only", "codex"]);
    let output = smol::block_on(agent_launch::cli_output(
        &mut command,
        Duration::from_secs(3),
    ))?;
    assert!(root.join("codex-home/config.toml").is_file());
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    Ok(())
}

#[test]
#[expect(clippy::disallowed_methods, reason = "a test may wait for a program")]
fn the_hub_can_be_stopped_when_the_window_blocks_all_signals() -> anyhow::Result<()> {
    use std::os::unix::process::ExitStatusExt as _;
    use std::time::{Duration, Instant};

    let temp = tempfile::tempdir()?;
    let directory = temp.path().join("hub");
    let mut command = util::command::new_std_command("python3");
    command
        .env_clear()
        .env("HOME", temp.path())
        .args([
            "-I",
            "-S",
            "-c",
            r#"
import os, signal, sys
signal.pthread_sigmask(signal.SIG_BLOCK, signal.valid_signals())
os.execv(sys.argv[1], sys.argv[1:])
"#,
        ])
        .arg(env!("CARGO_BIN_EXE_intendo-agents"))
        .arg("hub")
        .arg("--herdr-socket")
        .arg(temp.path().join("no-herdr.sock"))
        .arg("--directory")
        .arg(&directory);
    let mut hub = command.spawn()?;
    let deadline = Instant::now() + Duration::from_secs(20);
    while !directory.join("hub.sock").exists() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(20));
    }
    let is_running = directory.join("hub.sock").exists();
    // SAFETY: this only sends a signal, to the hub of this test.
    unsafe { libc::kill(hub.id() as libc::pid_t, libc::SIGTERM) };
    let deadline = Instant::now() + Duration::from_secs(5);
    let status = loop {
        match hub.try_wait()? {
            Some(status) => break Some(status),
            None if Instant::now() >= deadline => break None,
            None => std::thread::sleep(Duration::from_millis(20)),
        }
    };
    if status.is_none() {
        hub.kill()?;
        hub.wait()?;
    }
    assert!(is_running, "the hub did not start");
    assert_eq!(status.and_then(|it| it.signal()), Some(libc::SIGTERM));
    Ok(())
}

#[test]
fn cli_status_connect_idempotent_and_disconnect_with_isolated_home() {
    let temp = tempfile::tempdir().expect("tempdir");
    let root = temp.path();
    let bin_dir = root.join("bin");
    std::fs::create_dir_all(&bin_dir).expect("mkdir bin");
    std::fs::create_dir_all(root.join("claude-cfg")).expect("mkdir claude-cfg");
    std::fs::create_dir_all(root.join("codex-home")).expect("mkdir codex-home");
    std::fs::create_dir_all(root.join("xdg-cfg/amp")).expect("mkdir amp");
    std::fs::create_dir_all(root.join(".gemini")).expect("mkdir .gemini");

    let exe = std::fs::canonicalize(env!("CARGO_BIN_EXE_intendo-agents")).expect("canon exe");
    let claude_log = root.join("claude.log");
    let codex_log = root.join("codex.log");
    let gemini_log = root.join("gemini.log");

    std::fs::write(
        root.join("claude-cfg/.claude.json"),
        r#"{"mcpServers":{"keep":{"command":"/bin/keep"}}}"#,
    )
    .expect("seed claude.json");
    std::fs::write(
        root.join("codex-home/config.toml"),
        "# user note\n[mcp_servers.keep]\ncommand = \"/bin/keep\"\n",
    )
    .expect("seed codex config");
    std::fs::write(
        root.join(".gemini/settings.json"),
        r#"{"mcpServers":{"intendo":{"command":"/old/intendo-agents"}}}"#,
    )
    .expect("seed gemini settings");
    std::fs::write(
        root.join("xdg-cfg/amp/settings.json"),
        r#"{"amp.mcpServers":{"keep":{"command":"/bin/keep"}}}"#,
    )
    .expect("seed amp settings");

    write_script(
        &bin_dir,
        "claude",
        &format!(
            "echo \"$*\" >> '{}'\n\
             if [ \"$1\" = mcp ] && [ \"$2\" = add ]; then\n\
               printf '{{\"mcpServers\":{{\"keep\":{{\"command\":\"/bin/keep\"}},\"intendo\":{{\"command\":\"%s\"}}}}}}\\n' \"$7\" > \"$CLAUDE_CONFIG_DIR/.claude.json\"\n\
             elif [ \"$1\" = mcp ] && [ \"$2\" = remove ]; then\n\
               printf '{{\"mcpServers\":{{\"keep\":{{\"command\":\"/bin/keep\"}}}}}}\\n' > \"$CLAUDE_CONFIG_DIR/.claude.json\"\n\
             fi",
            claude_log.display()
        ),
    );
    write_script(
        &bin_dir,
        "codex",
        &format!(
            "echo \"$*\" >> '{}'\n\
             if [ \"$1\" = mcp ] && [ \"$2\" = add ]; then\n\
               printf '\\n[mcp_servers.intendo]\\ncommand = \"%s\"\\n' \"$5\" >> \"$CODEX_HOME/config.toml\"\n\
             elif [ \"$1\" = mcp ] && [ \"$2\" = remove ]; then\n\
               printf '# user note\\n[mcp_servers.keep]\\ncommand = \"/bin/keep\"\\n' > \"$CODEX_HOME/config.toml\"\n\
             fi",
            codex_log.display()
        ),
    );
    write_script(
        &bin_dir,
        "gemini",
        &format!(
            "echo \"$*\" >> '{}'\n\
             if [ \"$1\" = mcp ] && [ \"$2\" = add ]; then\n\
               printf '{{\"mcpServers\":{{\"intendo\":{{\"command\":\"%s\"}}}}}}\\n' \"$6\" > \"$HOME/.gemini/settings.json\"\n\
             elif [ \"$1\" = mcp ] && [ \"$2\" = remove ]; then\n\
               printf '{{\"mcpServers\":{{}}}}\\n' > \"$HOME/.gemini/settings.json\"\n\
             fi",
            gemini_log.display()
        ),
    );
    write_script(
        &bin_dir,
        "amp",
        "if [ \"$1\" = mcp ] && [ \"$2\" = add ]; then\n\
           printf '{\"amp.mcpServers\":{\"keep\":{\"command\":\"/bin/keep\"},\"intendo\":{\"command\":\"%s\"}}}\\n' \"$5\" > \"$XDG_CONFIG_HOME/amp/settings.json\"\n\
         fi",
    );
    write_script(&bin_dir, "pi", "exit 0");

    // Check initial status --json covers not_connected, other_path, and unsupported.
    let status_out = run_bin(root, &bin_dir, &["status", "--json"]);
    assert!(
        status_out.status.success(),
        "stderr={}",
        String::from_utf8_lossy(&status_out.stderr)
    );
    let statuses: Vec<Value> =
        serde_json::from_slice(&status_out.stdout).expect("parse status json");
    let find_status = |id: &str| {
        statuses
            .iter()
            .find(|item| item["id"].as_str() == Some(id))
            .unwrap_or_else(|| panic!("missing {id} in {statuses:?}"))
    };
    assert_eq!(find_status("claude")["status"], "not_connected");
    assert_eq!(find_status("codex")["status"], "not_connected");
    assert_eq!(find_status("gemini")["status"], "other_path");
    assert_eq!(find_status("amp")["status"], "not_connected");
    assert_eq!(find_status("pi")["status"], "unsupported");
    assert!(find_status("pi")["reason"].as_str().is_some());

    // Connect only claude and codex with --allow-replies; gemini and amp stay untouched.
    let connect_out = run_bin(
        root,
        &bin_dir,
        &["connect", "--only", "claude", "codex", "--allow-replies"],
    );
    assert!(
        connect_out.status.success(),
        "stdout={} stderr={}",
        String::from_utf8_lossy(&connect_out.stdout),
        String::from_utf8_lossy(&connect_out.stderr)
    );
    assert!(!gemini_log.exists(), "--only must not touch gemini");

    let claude_calls_1 = std::fs::read_to_string(&claude_log).expect("claude log");
    let codex_calls_1 = std::fs::read_to_string(&codex_log).expect("codex log");
    let codex_cfg_1 =
        std::fs::read_to_string(root.join("codex-home/config.toml")).expect("codex cfg");
    assert!(codex_cfg_1.contains(&exe.to_string_lossy().into_owned()));
    assert!(codex_cfg_1.contains("env_vars = [\"HC_TERMINAL_ID\", \"HC_TERMINAL_SOCKET\"]"));
    assert!(codex_cfg_1.contains("mcp_servers.intendo.tools.list_agents"));
    assert!(codex_cfg_1.contains("mcp_servers.intendo.tools.check_request"));
    assert!(codex_cfg_1.contains("mcp_servers.intendo.tools.reply"));
    assert!(!codex_cfg_1.contains("ask_agent"));
    assert!(!codex_cfg_1.contains("start_agent"));
    assert!(!codex_cfg_1.contains("stop_agent"));

    // Second connect changes nothing.
    let connect_out_2 = run_bin(
        root,
        &bin_dir,
        &["connect", "--only", "claude", "codex", "--allow-replies"],
    );
    assert!(connect_out_2.status.success());
    assert_eq!(
        std::fs::read_to_string(&claude_log).expect("claude log 2"),
        claude_calls_1
    );
    assert_eq!(
        std::fs::read_to_string(&codex_log).expect("codex log 2"),
        codex_calls_1
    );

    // Connect gemini and amp (no trust: true, no per-tool auto-allow).
    let connect_rest = run_bin(
        root,
        &bin_dir,
        &["connect", "--only", "gemini", "amp", "--allow-replies"],
    );
    assert!(
        connect_rest.status.success(),
        "stderr={}",
        String::from_utf8_lossy(&connect_rest.stderr)
    );
    let gemini_cfg = std::fs::read_to_string(root.join(".gemini/settings.json")).expect("gemini");
    assert!(!gemini_cfg.contains("trust"), "must never set trust: true");
    let status_after = run_bin(root, &bin_dir, &["status", "--json"]);
    let statuses: Vec<Value> = serde_json::from_slice(&status_after.stdout).expect("status after");
    let find_after = |id: &str| {
        statuses
            .iter()
            .find(|item| item["id"].as_str() == Some(id))
            .expect("entry")
    };
    assert_eq!(find_after("claude")["status"], "connected");
    assert_eq!(find_after("claude")["replies_allowed"], true);
    assert_eq!(find_after("codex")["status"], "connected");
    assert_eq!(find_after("codex")["replies_allowed"], true);
    assert_eq!(find_after("gemini")["status"], "connected");
    assert_eq!(find_after("gemini")["replies_allowed"], false);
    assert_eq!(find_after("amp")["status"], "connected");
    assert_eq!(find_after("amp")["replies_allowed"], false);

    // Disconnect removes only our entries and leaves keep entries and comments intact.
    let disc_out = run_bin(root, &bin_dir, &["disconnect"]);
    assert!(
        disc_out.status.success(),
        "stderr={}",
        String::from_utf8_lossy(&disc_out.stderr)
    );
    let claude_after =
        std::fs::read_to_string(root.join("claude-cfg/.claude.json")).expect("claude after");
    assert!(claude_after.contains("/bin/keep"));
    assert!(!claude_after.contains("intendo-agents"));
    let codex_after =
        std::fs::read_to_string(root.join("codex-home/config.toml")).expect("codex after");
    assert!(codex_after.contains("# user note"));
    assert!(codex_after.contains("[mcp_servers.keep]"));
    assert!(!codex_after.contains("intendo-agents"));
    let amp_after =
        std::fs::read_to_string(root.join("xdg-cfg/amp/settings.json")).expect("amp after");
    assert!(amp_after.contains("/bin/keep"));
    assert!(!amp_after.contains("intendo-agents"));
}
