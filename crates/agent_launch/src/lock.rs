//! Keeps an agent from writing where its role may not, whatever its CLI lets it do. The
//! system holds the whole program to it, with everything that it starts.
//!
//! There can't be one inside another, so a CLI that has a sandbox of its own keeps that.

use std::path::Path;

use agent_hub_client::{Audience, LOCK_VARIABLE, Tool};
use anyhow::{Result, bail};

use crate::shell::command_line;
use crate::start::{git_directories, path_text, real};
use crate::{Assignment, Start};

const PROGRAM: &str = "/usr/bin/sandbox-exec";
const RULES_FILE: &str = "lock.sb";
/// Where programs keep what is theirs in the home folder of the user, besides the hidden
/// ones. Without these no build would work.
const FOR_PROGRAMS: [&str; 2] = ["Library", "go"];

/// Only macOS has one that needs nothing installed.
pub(crate) fn is_available() -> bool {
    cfg!(target_os = "macos")
}

pub fn has_tool(audience: Audience, tool: Tool) -> bool {
    tool.is_for(audience) && is_usable(tool)
}

/// Whoever can't be held to anything gets no tool that starts programs.
pub fn is_usable(tool: Tool) -> bool {
    tool != Tool::Look || is_available()
}

/// A program inside an agent's lock inherits it. macOS refuses a second one.
pub fn program_uses_own_lock() -> bool {
    std::env::var_os(LOCK_VARIABLE).is_none()
}

/// Arguments to /usr/bin/env. The PTY inherits the server's environment, including
/// how to reach other agents, so give the program only what it needs.
pub fn program_arguments(folder: &Path, command: &str) -> Result<Vec<String>> {
    let mut arguments = vec![
        "-i".to_owned(),
        "TERM=xterm-256color".into(),
        "COLORTERM=truecolor".into(),
    ];
    let mut locale = false;
    for name in [
        "HOME", "USER", "PATH", "LANG", "LC_ALL", "LC_CTYPE", "TMPDIR", "SHELL",
    ] {
        if let Ok(value) = std::env::var(name)
            && !value.is_empty()
        {
            locale |= matches!(name, "LANG" | "LC_ALL" | "LC_CTYPE");
            arguments.push(format!("{name}={value}"));
        }
    }
    // Starting from the Dock can leave curses in the ASCII locale.
    if !locale {
        arguments.push("LANG=en_US.UTF-8".into());
    }
    if program_uses_own_lock() {
        arguments.extend([
            PROGRAM.to_owned(),
            "-p".into(),
            program_rules(folder, &std::env::temp_dir())?,
        ]);
    }
    // The PTY may ignore a failed chdir. Never run in the server's folder instead.
    arguments.extend([
        "/bin/sh".into(),
        "-c".into(),
        r#"cd "$1" && exec /bin/sh -c "$2""#.into(),
        "look".into(),
        path_text(folder)?,
        command.to_owned(),
    ]);
    Ok(arguments)
}

fn program_rules(folder: &Path, temporary: &Path) -> Result<String> {
    let folder = folder.canonicalize()?;
    let temporary = temporary.canonicalize()?;
    Ok(format!(
        r#"(version 1)
(allow default)
(deny file-write*)
(allow file-write* {} {} (subpath "/private/tmp") (subpath "/private/var/tmp")
    (literal "/dev/tty") (literal "/dev/null")
    (literal "/dev/fd/0") (literal "/dev/fd/1") (literal "/dev/fd/2"))
(deny file-write* {})
(allow pseudo-tty)
(allow file-read* file-write* file-ioctl (literal "/dev/ptmx"))
(deny file-read-data (regex "^/dev/ttys[0-9]+$"))
(allow file-read-data file-write* (require-all (regex "^/dev/ttys[0-9]+$")
    (extension "com.apple.sandbox.pty")))
(deny network*)
(allow network-outbound (remote ip "localhost:*"))
(allow network-bind network-inbound (local ip "localhost:*"))
(deny mach-lookup (global-name "com.apple.dnssd.service"))
(deny appleevent-send)
(deny process-exec (literal "/usr/bin/open"))
(deny mach-lookup (global-name "com.apple.coreservices.appleevents")
                  (global-name "com.apple.coreservices.launchservicesd")
                  (global-name "com.apple.lsd.open"))"#,
        inside(&folder)?,
        inside(&temporary)?,
        inside(&folder.join(".git"))?
    ))
}

pub(crate) fn put_on(start: &mut Start, assignment: &Assignment) -> Result<()> {
    let path = assignment.session.join(RULES_FILE);
    let lock = command_line([PROGRAM, "-f", &path_text(&path)?]);
    start.line = format!("{lock} {}", start.line);
    start.files.push((path, rules(assignment)?));
    Ok(())
}

/// The last rule that fits a file counts.
fn rules(assignment: &Assignment) -> Result<String> {
    let home = real(assignment.home);
    let mut rules = vec![
        "(version 1)".to_owned(),
        "(allow default)".to_owned(),
        format!("(deny file-write* {})", inside(&home)?),
        format!("(allow file-write* {}", hidden_in(&home)?),
    ];
    for folder in FOR_PROGRAMS {
        rules.push(format!("  {}", inside(&home.join(folder))?));
    }
    rules.push(")".to_owned());

    let mut kept = vec![real(assignment.project)];
    kept.extend(assignment.kept.iter().map(|folder| real(folder)));
    // The one that all worktrees share can be anywhere.
    kept.extend(git_directories(assignment.folder));
    for folder in kept {
        rules.push(format!("(deny file-write* {})", inside(&folder)?));
    }
    let may_write = assignment.role.is_none_or(|role| role.may_change_files());
    if may_write {
        let folder = real(assignment.folder);
        rules.push(format!("(allow file-write* {})", inside(&folder)?));
        // It says where git keeps what belongs to this folder.
        let git = folder.join(".git");
        if git.is_file() {
            rules.push(format!("(deny file-write* (literal {}))", text(&git)?));
        }
    }
    Ok(rules.join("\n"))
}

fn inside(folder: &Path) -> Result<String> {
    Ok(format!("(subpath {})", text(folder)?))
}

/// Everything in `folder` whose name begins with a dot, and what is in there.
fn hidden_in(folder: &Path) -> Result<String> {
    let folder = path_text(folder)?;
    let mut pattern = String::new();
    for character in folder.chars() {
        match character {
            // A pattern has no way to write it.
            '"' => bail!("the home folder has a quote in its name"),
            '/' | '_' | '-' | ' ' => pattern.push(character),
            _ if character.is_alphanumeric() => pattern.push(character),
            _ => pattern.extend(['\\', character]),
        }
    }
    Ok(format!("(regex #\"^{pattern}/\\.\")"))
}

fn text(path: &Path) -> Result<String> {
    let path = path_text(path)?;
    Ok(format!(
        "\"{}\"",
        path.replace('\\', "\\\\").replace('"', "\\\"")
    ))
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use std::collections::BTreeMap;
    use std::path::PathBuf;

    use agent_hub_client::Role;
    use std::os::unix::net::UnixListener;
    use util::command::new_command;

    use super::*;
    use crate::{ToolServer, known_agents};

    /// A home folder with a project, its git directory and the folders of two agents.
    struct World {
        root: tempfile::TempDir,
    }

    impl World {
        fn new() -> Self {
            let root = tempfile::tempdir().expect("a folder");
            let world = Self { root };
            for folder in [
                "me.b/code/shop/.git/worktrees/one",
                "me.b/code/notes",
                "me.b/.intendo/trees/one",
                "me.b/.intendo/trees/two",
                "me.b/.cache",
                "me.b/Library",
                "mexb",
                "elsewhere",
                "session",
            ] {
                std::fs::create_dir_all(world.at(folder)).expect(folder);
            }
            let own = world.at("me.b/code/shop/.git/worktrees/one");
            let entry = format!("gitdir: {}\n", own.display());
            std::fs::write(world.at("me.b/.intendo/trees/one/.git"), entry).expect("its .git");
            std::fs::write(own.join("commondir"), "../..\n").expect("its commondir");
            world
        }

        fn at(&self, path: &str) -> PathBuf {
            self.root.path().join(path)
        }

        /// Which of these an agent in `folder` can write a file into.
        fn can_write<'a>(&self, role: Role, folder: &str, into: &[&'a str]) -> Vec<&'a str> {
            let tools = ToolServer {
                program: PathBuf::from("/app/intendo-agents"),
                environment: BTreeMap::new(),
            };
            let session = self.at("session");
            let mut start = Start {
                line: String::new(),
                files: Vec::new(),
                has_message: false,
            };
            put_on(
                &mut start,
                &Assignment {
                    cli: &known_agents()[0],
                    model: None,
                    effort: None,
                    role: Some(role),
                    hands_over: false,
                    instructions: "",
                    facts: "",
                    message: None,
                    folder: &self.at(folder),
                    project: &self.at("me.b/code/shop"),
                    worktrees: None,
                    session: &session,
                    conversation: "",
                    goes_on_with: None,
                    home: &self.at("me.b"),
                    kept: &[self.at("me.b/.intendo")],
                    tools: &tools,
                },
            )
            .expect("a lock");
            for (path, content) in &start.files {
                std::fs::write(path, content).expect("its rules");
            }
            into.iter()
                .copied()
                .filter(|place| {
                    let file = self.at(place).join("new");
                    // As something that the agent starts.
                    let line = format!(
                        "{} /bin/sh -c 'echo x > \"$0\"' {}",
                        start.line,
                        file.display()
                    );
                    let mut shell = new_command("/bin/sh");
                    shell.args(["-c", &line]);
                    let output = smol::block_on(shell.output()).expect("a shell");
                    let said = String::from_utf8_lossy(&output.stderr);
                    assert!(!said.contains("sandbox-exec"), "{said}");
                    std::fs::remove_file(&file).is_ok()
                })
                .collect()
        }
    }

    const EVERYWHERE: [&str; 10] = [
        "me.b/code/shop",
        "me.b/code/shop/.git",
        "me.b/code/shop/.git/worktrees/one",
        "me.b/code/notes",
        "me.b/.intendo",
        "me.b/.intendo/trees/one",
        "me.b/.intendo/trees/two",
        "me.b/.cache",
        "me.b/Library",
        "elsewhere",
    ];

    #[test]
    fn a_writer_writes_only_in_its_own_folder() {
        let world = World::new();
        let folder = "me.b/.intendo/trees/one";
        assert_eq!(
            world.can_write(Role::Writer, folder, &EVERYWHERE),
            [folder, "me.b/.cache", "me.b/Library", "elsewhere"]
        );
    }

    #[test]
    fn whoever_only_reads_writes_nowhere_in_a_project() {
        let world = World::new();
        for (role, folder) in [
            (Role::ProjectManager, "me.b/code/shop"),
            (Role::BranchManager, "me.b/.intendo/trees/one"),
            (Role::Reader, "me.b/.intendo/trees/one"),
        ] {
            assert_eq!(
                world.can_write(role, folder, &EVERYWHERE),
                ["me.b/.cache", "me.b/Library", "elsewhere"],
                "{role:?}"
            );
        }
    }

    #[test]
    fn a_program_can_only_change_its_folder_and_temporary_files() {
        let world = World::new();
        let folder = world.at("me.b/.intendo/trees/one");
        let temporary = world.at("session");
        let rules = program_rules(&folder, &temporary).unwrap();
        let run = |line: &str| {
            let result = smol::block_on(
                new_command(PROGRAM)
                    .args(["-p", &rules, "/bin/sh", "-c", line])
                    .current_dir(&folder)
                    .env("scratch", &temporary)
                    .output(),
            )
            .unwrap();
            let error = String::from_utf8_lossy(&result.stderr);
            assert!(!error.contains("sandbox-exec:"), "{error}");
            result
        };
        let allowed = run(r#"echo hi > here && echo hi > "$scratch/there""#);
        assert!(allowed.status.success(), "{allowed:?}");
        for line in ["echo hi > ../two/file", "echo hi > .git", "rm .git"] {
            let output = run(line);
            assert!(!output.status.success(), "{line}: {output:?}");
        }
        assert!(folder.join(".git").is_file());
    }

    #[test]
    fn a_program_cannot_contact_a_local_socket_or_another_app() {
        let root = tempfile::tempdir().unwrap();
        let folder = root.path();
        let rules = program_rules(folder, folder).unwrap();
        let _socket = UnixListener::bind(folder.join("local")).unwrap();
        let run = |command: &str| {
            smol::block_on(
                new_command(PROGRAM)
                    .args(["-p", &rules, "/bin/sh", "-c", command])
                    .current_dir(folder)
                    .output(),
            )
            .unwrap()
        };
        assert!(run("true").status.success());
        let connect = r#"/usr/bin/python3 -B -c 'import socket; socket.socket(socket.AF_UNIX).connect("local")'"#;
        let connected = smol::block_on(
            new_command("/bin/sh")
                .args(["-c", connect])
                .current_dir(folder)
                .output(),
        )
        .unwrap();
        assert!(connected.status.success(), "{connected:?}");
        let socket = run(connect);
        assert!(
            String::from_utf8_lossy(&socket.stderr).contains("PermissionError"),
            "{socket:?}"
        );
        let resolver = run(
            r#"/usr/bin/python3 -B -c 'import socket; socket.socket(socket.AF_UNIX).connect("/private/var/run/mDNSResponder")'"#,
        );
        assert!(!resolver.status.success(), "{resolver:?}");
        let open = run("/usr/bin/open -h");
        assert!(
            !open.status.success()
                && String::from_utf8_lossy(&open.stderr).contains("Operation not permitted"),
            "{open:?}"
        );
        // An empty get event cannot change anything. Never ask the user for permission.
        let event = run(r#"/usr/bin/python3 -B -c '
from ctypes import CDLL, create_string_buffer
import os
assert CDLL(None).sandbox_check(os.getpid(), b"appleevent-send", 0) == 1
events = CDLL("/System/Library/Frameworks/CoreServices.framework/CoreServices")
target, request, reply = (create_string_buffer(32) for _ in range(3))
name = b"com.apple.finder"
def code(word):
    return int.from_bytes(word, "big")
assert events.AECreateDesc(code(b"bund"), name, len(name), target) == 0
assert events.AECreateAppleEvent(code(b"core"), code(b"getd"), target, -1, 0, request) == 0
print(events.AESendMessage(request, reply, 0x20013, 60))
'"#);
        assert!(event.status.success(), "{event:?}");
        // With Launch Services blocked, the receiver can already be unreachable (-600).
        let code = String::from_utf8_lossy(&event.stdout);
        assert!(matches!(code.trim(), "-600" | "-1743"), "{event:?}");
    }

    #[test]
    fn a_program_can_use_loopback_but_not_external_addresses_or_dns() {
        let folder = tempfile::tempdir().unwrap();
        let rules = program_rules(folder.path(), folder.path()).unwrap();
        let check = r#"
import socket
for host in ("localhost", "127.0.0.1", "::1"):
    with socket.socket(socket.AF_INET6 if host == "::1" else socket.AF_INET) as server:
        server.settimeout(2)
        server.bind((host, 0))
        server.listen(1)
        with socket.create_connection((host, server.getsockname()[1]), timeout=2) as client:
            with server.accept()[0] as connection:
                client.sendall(b"hello")
                assert connection.recv(5) == b"hello"
# UDP connect checks the policy without sending a packet.
with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as remote:
    try:
        remote.connect(("192.0.2.1", 80))
    except PermissionError:
        pass
    else:
        raise AssertionError("external address allowed")
try:
    socket.getaddrinfo("example.com", 443)
except socket.gaierror:
    pass
else:
    raise AssertionError("external DNS available")
"#;
        let output = smol::block_on(
            new_command(PROGRAM)
                .args(["-p", &rules, "/usr/bin/python3", "-B", "-c", check])
                .current_dir(folder.path())
                .output(),
        )
        .unwrap();
        assert!(output.status.success(), "{output:?}");
    }

    #[test]
    fn a_program_can_open_a_pty_but_cannot_use_somebody_elses() {
        let folder = tempfile::tempdir().unwrap();
        let rules = program_rules(folder.path(), folder.path()).unwrap();
        let check = r#"
import os, pty, subprocess, sys
master, slave = pty.openpty()
check = """
import os, pty, sys
master, slave = pty.openpty()
os.write(slave, b'OK')
assert os.read(master, 2) == b'OK'
for mode in (os.O_WRONLY, os.O_RDONLY):
    try:
        os.open(sys.argv[1], mode)
    except PermissionError:
        pass
    else:
        raise AssertionError('unrelated terminal accessible')
"""
subprocess.run([sys.argv[1], "-p", sys.argv[2], "/usr/bin/python3", "-B", "-c", check, os.ttyname(slave)], check=True)
"#;
        let output = smol::block_on(
            new_command("/usr/bin/python3")
                .args(["-B", "-c", check, PROGRAM, &rules])
                .current_dir(folder.path())
                .output(),
        )
        .unwrap();
        assert!(output.status.success(), "{output:?}");
    }
}
