use std::os::unix::fs::PermissionsExt as _;

use agent_launch::known_agents;
use serde_json::{Value, json};

use super::servers::Servers;
use super::*;

fn make_env(root: &Path, bin_dir: &Path, exe_path: &Path) -> Env {
    Env {
        home: Some(root.to_path_buf()),
        path: bin_dir.as_os_str().to_os_string(),
        codex_home: Some(root.join("codex-home")),
        claude_config_dir: Some(root.join("claude-cfg")),
        xdg_config_home: Some(root.join("xdg-cfg")),
        exe_path: exe_path.to_path_buf(),
    }
}

fn write_fake_cli(bin_dir: &Path, name: &str, body: &str) {
    std::fs::create_dir_all(bin_dir).expect("mkdir bin");
    let path = bin_dir.join(name);
    let script = format!("#!/bin/sh\n{body}\n");
    std::fs::write(&path, script).expect("write fake cli");
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755))
        .expect("chmod fake cli");
}

fn cli(id: &str) -> AgentCli {
    let mut known = known_agents().iter();
    *known.find(|agent| agent.id == id).expect("a known CLI")
}

#[test]
fn parse_args_handles_subcommands_and_flags() {
    assert_eq!(
        parse_args(&["status".into(), "--json".into()]).expect("status"),
        Command::Status { json: true }
    );
    assert_eq!(
        parse_args(&[
            "connect".into(),
            "--only".into(),
            "claude".into(),
            "codex".into(),
            "--allow-replies".into(),
        ])
        .expect("connect"),
        Command::Connect {
            only: vec!["claude".into(), "codex".into()],
            allow_replies: true,
        }
    );
    assert_eq!(
        parse_args(&["disconnect".into(), "--only=grok,agy".into()]).expect("disconnect"),
        Command::Disconnect {
            only: vec!["grok".into(), "agy".into()],
        }
    );
    assert!(parse_args(&["bogus".into()]).is_err());
    assert!(parse_args(&["connect".into(), "--only".into()]).is_err());
    assert!(parse_args(&["disconnect".into(), "--allow-replies".into()]).is_err());
}

#[test]
fn claude_connect_idempotent_allow_replies_and_disconnect() {
    let temp = tempfile::tempdir().expect("tempdir");
    let bin_dir = temp.path().join("bin");
    let log_file = temp.path().join("claude.log");
    let exe = temp.path().join("intendo-agents");
    std::fs::write(&exe, "").expect("touch exe");
    let exe = std::fs::canonicalize(&exe).expect("canon exe");
    let env = make_env(temp.path(), &bin_dir, &exe);
    let mcp_path = temp.path().join("claude-cfg").join(".claude.json");
    let settings_path = temp.path().join("claude-cfg").join("settings.json");
    std::fs::create_dir_all(mcp_path.parent().expect("parent")).expect("mkdir");
    std::fs::write(
        &mcp_path,
        r#"{"mcpServers":{"other":{"command":"/bin/other"}}}"#,
    )
    .expect("seed claude.json");
    std::fs::write(
        &settings_path,
        r#"{"permissions":{"allow":["Bash(ls)"],"deny":["Read(.env)"]}}"#,
    )
    .expect("seed settings.json");

    write_fake_cli(
        &bin_dir,
        "claude",
        &format!(
            "echo \"$*\" >> '{}'\n\
             if [ \"$1\" = mcp ] && [ \"$2\" = add ]; then\n\
               printf '{{\"mcpServers\":{{\"other\":{{\"command\":\"/bin/other\"}},\"intendo\":{{\"command\":\"%s\"}}}}}}\\n' \"$7\" > \"$CLAUDE_CONFIG_DIR/.claude.json\"\n\
             elif [ \"$1\" = mcp ] && [ \"$2\" = remove ]; then\n\
               printf '{{\"mcpServers\":{{\"other\":{{\"command\":\"/bin/other\"}}}}}}\\n' > \"$CLAUDE_CONFIG_DIR/.claude.json\"\n\
             fi",
            log_file.display()
        ),
    );

    let agent = cli("claude");
    connect_cli(&env, agent, false).expect("connect");
    let status = inspect_cli(&env, agent);
    assert_eq!(status.state, ConnectionState::Connected);
    assert_eq!(status.file.as_ref(), Some(&mcp_path));
    assert!(!status.replies_allowed);
    let calls_after_first = std::fs::read_to_string(&log_file).expect("log");
    assert_eq!(calls_after_first.lines().count(), 1);
    assert!(calls_after_first.contains(&format!(
        "mcp add --scope user intendo -- {}",
        exe.display()
    )));

    // Running connect twice does not invoke claude again.
    connect_cli(&env, agent, false).expect("connect again");
    assert_eq!(
        std::fs::read_to_string(&log_file)
            .expect("log")
            .lines()
            .count(),
        1
    );

    // --allow-replies adds only the three safe tools and preserves existing rules.
    connect_cli(&env, agent, true).expect("connect allow replies");
    let status = inspect_cli(&env, agent);
    assert!(status.replies_allowed);
    let settings: Value =
        serde_json::from_str(&std::fs::read_to_string(&settings_path).expect("read settings"))
            .expect("parse settings");
    let allow: Vec<&str> = settings["permissions"]["allow"]
        .as_array()
        .expect("allow array")
        .iter()
        .filter_map(Value::as_str)
        .collect();
    assert_eq!(
        allow,
        vec![
            "Bash(ls)",
            "mcp__intendo__list_agents",
            "mcp__intendo__check_request",
            "mcp__intendo__reply",
        ]
    );
    assert_eq!(settings["permissions"]["deny"], json!(["Read(.env)"]));

    // Disconnect removes only our server and our three allow rules.
    disconnect_cli(&env, agent).expect("disconnect");
    let status = inspect_cli(&env, agent);
    assert_eq!(status.state, ConnectionState::NotConnected);
    assert!(!status.replies_allowed);
    let settings: Value =
        serde_json::from_str(&std::fs::read_to_string(&settings_path).expect("read settings"))
            .expect("parse settings");
    assert_eq!(settings["permissions"]["allow"], json!(["Bash(ls)"]));
    assert_eq!(settings["permissions"]["deny"], json!(["Read(.env)"]));
}

#[test]
fn codex_adds_env_vars_preserves_comments_and_cleans_up() {
    let temp = tempfile::tempdir().expect("tempdir");
    let bin_dir = temp.path().join("bin");
    let log_file = temp.path().join("codex.log");
    let exe = temp.path().join("intendo-agents");
    std::fs::write(&exe, "").expect("touch exe");
    let exe = std::fs::canonicalize(&exe).expect("canon exe");
    let env = make_env(temp.path(), &bin_dir, &exe);
    let config_path = temp.path().join("codex-home").join("config.toml");
    std::fs::create_dir_all(config_path.parent().expect("parent")).expect("mkdir");
    std::fs::write(
        &config_path,
        "# keep my comment\nmodel = \"gpt-5\"\n\n[mcp_servers.other]\ncommand = \"/bin/other\"\n",
    )
    .expect("seed config.toml");

    write_fake_cli(
        &bin_dir,
        "codex",
        &format!(
            "echo \"$*\" >> '{}'\n\
             if [ \"$1\" = mcp ] && [ \"$2\" = add ]; then\n\
               printf '\\n[mcp_servers.intendo]\\ncommand = \"%s\"\\n' \"$5\" >> \"$CODEX_HOME/config.toml\"\n\
             elif [ \"$1\" = mcp ] && [ \"$2\" = remove ]; then\n\
               printf '# keep my comment\\nmodel = \"gpt-5\"\\n\\n[mcp_servers.other]\\ncommand = \"/bin/other\"\\n' > \"$CODEX_HOME/config.toml\"\n\
             fi",
            log_file.display()
        ),
    );

    let agent = cli("codex");
    connect_cli(&env, agent, true).expect("connect codex");
    let content = std::fs::read_to_string(&config_path).expect("read codex config");
    assert!(content.contains("# keep my comment"), "{content}");
    assert!(content.contains("[mcp_servers.other]"), "{content}");
    assert!(
        content.contains("env_vars = [\"HC_TERMINAL_ID\", \"HC_TERMINAL_SOCKET\"]"),
        "{content}"
    );
    assert!(
        content.contains("mcp_servers.intendo.tools.reply"),
        "{content}"
    );
    assert!(!content.contains("ask_agent"), "{content}");
    let status = inspect_cli(&env, agent);
    assert_eq!(status.state, ConnectionState::Connected);
    assert!(status.replies_allowed);

    // Corrupt file must be refused.
    let bad_temp = tempfile::tempdir().expect("bad tempdir");
    let bad_env = make_env(bad_temp.path(), &bin_dir, &exe);
    let bad_path = bad_temp.path().join("codex-home").join("config.toml");
    std::fs::create_dir_all(bad_path.parent().expect("parent")).expect("mkdir");
    std::fs::write(&bad_path, "[broken\n").expect("write broken");
    assert!(connect_cli(&bad_env, agent, false).is_err());
    assert_eq!(
        std::fs::read_to_string(&bad_path).expect("read"),
        "[broken\n"
    );

    // Disconnect removes our tables cleanly.
    disconnect_cli(&env, agent).expect("disconnect codex");
    let content = std::fs::read_to_string(&config_path).expect("read codex config");
    assert!(content.contains("# keep my comment"), "{content}");
    assert!(content.contains("[mcp_servers.other]"), "{content}");
    assert!(!content.contains("intendo"), "{content}");
}

#[test]
fn opencode_keeps_comments_in_its_settings() {
    let temp = tempfile::tempdir().expect("tempdir");
    let bin_dir = temp.path().join("bin");
    let exe = temp.path().join("intendo-agents");
    std::fs::write(&exe, "").expect("touch exe");
    let exe = std::fs::canonicalize(&exe).expect("canon exe");
    let env = make_env(temp.path(), &bin_dir, &exe);
    let config_dir = temp.path().join("xdg-cfg").join("opencode");
    std::fs::create_dir_all(&config_dir).expect("mkdir");
    let jsonc_path = config_dir.join("opencode.jsonc");
    std::fs::write(
        &jsonc_path,
        format!(
            "{{\n  // top comment\n  \"mcp\": {{\n    \"servers\": {{\n      \"other\": {{\"type\": \"local\", \"command\": [\"/bin/other\"]}},\n      \"intendo\": {{\"type\": \"local\", \"command\": [\"{}\"]}},\n    }},\n  }},\n  \"permissions\": [\n    // keep this rule\n    {{\"action\": \"read\", \"resource\": \"*\", \"effect\": \"allow\"}},\n  ],\n}}\n",
            exe.display()
        ),
    )
    .expect("write opencode.jsonc");

    let agent = cli("opencode");
    let status = inspect_cli(&env, agent);
    assert_eq!(status.state, ConnectionState::Connected);
    assert!(!status.replies_allowed);

    // Its list of rules has a comment in it, which writing it back would lose.
    let before = std::fs::read_to_string(&jsonc_path).expect("read jsonc");
    assert!(connect_cli(&env, agent, true).is_err());
    assert_eq!(
        std::fs::read_to_string(&jsonc_path).expect("read jsonc"),
        before
    );

    disconnect_cli(&env, agent).expect("disconnect opencode");
    let after = std::fs::read_to_string(&jsonc_path).expect("read after");
    assert!(after.contains("// top comment"), "{after}");
    assert!(after.contains("// keep this rule"), "{after}");
    assert!(after.contains("\"other\""), "{after}");
    assert!(!after.contains("intendo"), "{after}");
}

#[test]
fn grok_agy_cursor_other_path_and_pi_unsupported() {
    let temp = tempfile::tempdir().expect("tempdir");
    let bin_dir = temp.path().join("bin");
    let exe = temp.path().join("intendo-agents");
    std::fs::write(&exe, "").expect("touch exe");
    let exe = std::fs::canonicalize(&exe).expect("canon exe");
    let env = make_env(temp.path(), &bin_dir, &exe);

    // pi is unsupported.
    let pi_status = inspect_cli(&env, cli("pi"));
    assert_eq!(pi_status.state, ConnectionState::Unsupported);
    assert!(pi_status.reason.is_some());

    // agy other_path detection and replace.
    let agy_mcp = temp.path().join(".gemini/config/mcp_config.json");
    std::fs::create_dir_all(agy_mcp.parent().expect("parent")).expect("mkdir");
    std::fs::write(
        &agy_mcp,
        r#"{"mcpServers":{"intendo":{"command":"/old/path"}}}"#,
    )
    .expect("write agy mcp");
    let agy = cli("agy");
    assert_eq!(inspect_cli(&env, agy).state, ConnectionState::OtherPath);
    let agy_log = temp.path().join("agy.log");
    write_fake_cli(
        &bin_dir,
        "agy",
        &format!(
            "echo \"$*\" >> '{}'\n\
             if [ \"$1\" = mcp ] && [ \"$2\" = add ]; then\n\
               printf '{{\"mcpServers\":{{\"intendo\":{{\"command\":\"%s\"}}}}}}\\n' \"$5\" > \"$HOME/.gemini/config/mcp_config.json\"\n\
             elif [ \"$1\" = mcp ] && [ \"$2\" = remove ]; then\n\
               printf '{{\"mcpServers\":{{}}}}\\n' > \"$HOME/.gemini/config/mcp_config.json\"\n\
             fi",
            agy_log.display()
        ),
    );
    connect_cli(&env, agy, true).expect("connect agy");
    let calls = std::fs::read_to_string(&agy_log).expect("agy log");
    assert!(calls.contains("mcp remove intendo"), "{calls}");
    assert!(calls.contains("mcp add intendo --"), "{calls}");
    let agy_status = inspect_cli(&env, agy);
    assert_eq!(agy_status.state, ConnectionState::Connected);
    assert!(agy_status.replies_allowed);
    disconnect_cli(&env, agy).expect("disconnect agy");
    assert_eq!(inspect_cli(&env, agy).state, ConnectionState::NotConnected);
    assert!(!inspect_cli(&env, agy).replies_allowed);

    // grok allow rules and cleanup while preserving user comments and unrelated rules.
    let grok_cfg = temp.path().join(".grok/config.toml");
    std::fs::create_dir_all(grok_cfg.parent().expect("parent")).expect("mkdir");
    std::fs::write(
        &grok_cfg,
        "# grok comment\n[permission]\nrules = [\n  { action = \"allow\", tool = \"bash\", pattern = \"git *\" },\n]\n",
    )
    .expect("write grok cfg");
    write_fake_cli(
        &bin_dir,
        "grok",
        "if [ \"$1\" = mcp ] && [ \"$2\" = add ]; then\n\
           printf '\\n[mcp_servers.intendo]\\ncommand = \"%s\"\\n' \"$7\" >> \"$HOME/.grok/config.toml\"\n\
         elif [ \"$1\" = mcp ] && [ \"$2\" = remove ]; then\n\
           /usr/bin/sed '/^\\[mcp_servers\\.intendo\\]/,$d' \"$HOME/.grok/config.toml\" > \"$HOME/.grok/config.toml.new\"\n\
           /bin/mv \"$HOME/.grok/config.toml.new\" \"$HOME/.grok/config.toml\"\n\
         fi",
    );
    let grok = cli("grok");
    connect_cli(&env, grok, true).expect("connect grok");
    let grok_text = std::fs::read_to_string(&grok_cfg).expect("read grok");
    assert!(grok_text.contains("# grok comment"), "{grok_text}");
    assert!(grok_text.contains("git *"), "{grok_text}");
    assert!(grok_text.contains("intendo__reply"), "{grok_text}");
    assert!(!grok_text.contains("ask_agent"), "{grok_text}");
    assert!(inspect_cli(&env, grok).replies_allowed);
    disconnect_cli(&env, grok).expect("disconnect grok");
    let grok_after = std::fs::read_to_string(&grok_cfg).expect("read grok after");
    assert!(grok_after.contains("# grok comment"), "{grok_after}");
    assert!(grok_after.contains("git *"), "{grok_after}");
    assert!(!grok_after.contains("intendo"), "{grok_after}");
    assert_eq!(inspect_cli(&env, grok).state, ConnectionState::NotConnected);

    // cursor-agent edits files directly.
    let cursor = cli("cursor-agent");
    connect_cli(&env, cursor, true).expect("connect cursor");
    let cursor_status = inspect_cli(&env, cursor);
    assert_eq!(cursor_status.state, ConnectionState::Connected);
    assert!(cursor_status.replies_allowed);
    disconnect_cli(&env, cursor).expect("disconnect cursor");
    assert_eq!(
        inspect_cli(&env, cursor).state,
        ConnectionState::NotConnected
    );
    assert!(!inspect_cli(&env, cursor).replies_allowed);
}

#[test]
fn failing_cli_does_not_stop_others() {
    let temp = tempfile::tempdir().expect("tempdir");
    let bin_dir = temp.path().join("bin");
    let exe = temp.path().join("intendo-agents");
    std::fs::write(&exe, "").expect("touch exe");
    let exe = std::fs::canonicalize(&exe).expect("canon exe");
    let env = make_env(temp.path(), &bin_dir, &exe);

    write_fake_cli(&bin_dir, "claude", "exit 1");
    write_fake_cli(
        &bin_dir,
        "agy",
        "if [ \"$1\" = mcp ] && [ \"$2\" = add ]; then\n\
           /bin/mkdir -p \"$HOME/.gemini/config\"\n\
           printf '{\"mcpServers\":{\"intendo\":{\"command\":\"%s\"}}}\\n' \"$5\" > \"$HOME/.gemini/config/mcp_config.json\"\n\
         fi",
    );

    let code = run_connect(&env, &[], false);
    assert_eq!(code, 1);
    assert_eq!(
        inspect_cli(&env, cli("agy")).state,
        ConnectionState::Connected
    );
}

#[test]
fn opencode_rules_are_added_and_removed_without_comments() {
    let temp = tempfile::tempdir().expect("tempdir");
    let path = temp.path().join("opencode.json");
    std::fs::write(&path, "{\n  \"model\": \"a/b\"\n}\n").expect("write");
    let replies = Replies::OpenCode { file: path.clone() };
    assert!(replies.allow(TOOL_SERVER).expect("add"));
    assert!(!replies.allow(TOOL_SERVER).expect("add again"));
    assert!(replies.are_allowed(TOOL_SERVER).expect("status"));
    assert!(replies.forget(TOOL_SERVER).expect("remove"));
    assert_eq!(
        std::fs::read_to_string(&path).expect("read"),
        "{\n  \"model\": \"a/b\"\n}\n"
    );
}

#[test]
fn a_blank_settings_file_and_a_linked_one_are_fine() {
    let temp = tempfile::tempdir().expect("tempdir");
    let blank = temp.path().join("mcp_config.json");
    std::fs::write(&blank, "").expect("write");
    assert_eq!(
        Servers::Json {
            file: blank,
            table: "mcpServers"
        }
        .program(TOOL_SERVER)
        .expect("blank is empty"),
        None
    );

    let dotfiles = temp.path().join("dotfiles.json");
    let linked = temp.path().join("settings.json");
    std::fs::write(&dotfiles, "{}").expect("write");
    std::fs::set_permissions(&dotfiles, std::fs::Permissions::from_mode(0o640)).expect("chmod");
    std::os::unix::fs::symlink(&dotfiles, &linked).expect("link");
    let replies = Replies::Json {
        file: linked.clone(),
        rule: |server, tool| format!("mcp__{server}__{tool}"),
    };
    assert!(replies.allow(TOOL_SERVER).expect("add"));
    assert!(linked.is_symlink(), "a link stays a link");
    assert!(
        std::fs::read_to_string(&dotfiles)
            .expect("read")
            .contains("mcp__intendo__reply")
    );
    let mode = std::fs::metadata(&dotfiles)
        .expect("metadata")
        .permissions()
        .mode();
    assert_eq!(mode & 0o777, 0o640);
}

#[test]
fn grok_rules_written_as_tables_are_understood() {
    let temp = tempfile::tempdir().expect("tempdir");
    let path = temp.path().join("config.toml");
    let original =
        "# mine\n[[permission.rules]]\naction = \"allow\"\ntool = \"bash\"\npattern = \"git *\"\n";
    std::fs::write(&path, original).expect("write");
    let replies = Replies::Grok { file: path.clone() };
    assert!(replies.allow(TOOL_SERVER).expect("add"));
    assert!(!replies.allow(TOOL_SERVER).expect("add again"));
    assert!(replies.are_allowed(TOOL_SERVER).expect("status"));
    assert!(replies.forget(TOOL_SERVER).expect("remove"));
    assert_eq!(std::fs::read_to_string(&path).expect("read"), original);
}

/// The window of the editor reads this.
#[test]
fn the_status_reads_back_as_it_was_written() {
    let temp = tempfile::tempdir().expect("tempdir");
    let bin_dir = temp.path().join("bin");
    let exe = temp.path().join("intendo-agents");
    let env = make_env(temp.path(), &bin_dir, &exe);
    for id in ["codex", "pi"] {
        let status = inspect_cli(&env, cli(id));
        let text = serde_json::to_string(&status).expect("write");
        let read: Connection = serde_json::from_str(&text).expect("read");
        assert_eq!(read, status, "{text}");
        assert_eq!(read.file.is_some(), id == "codex");
    }
}
