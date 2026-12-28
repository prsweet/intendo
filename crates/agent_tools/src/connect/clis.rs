//! Where each CLI keeps its servers, how it is told about one, and where it keeps what
//! may be used without asking.

use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};

use agent_launch::{AgentCli, CLI_TIMEOUT, cli_output};
use anyhow::{Context as _, Result, bail};
use util::command::new_command;

use super::replies::Replies;
use super::servers::Servers;

#[derive(Clone, Debug)]
pub struct Env {
    pub home: Option<PathBuf>,
    pub path: OsString,
    pub codex_home: Option<PathBuf>,
    pub claude_config_dir: Option<PathBuf>,
    pub xdg_config_home: Option<PathBuf>,
    pub exe_path: PathBuf,
}

impl Env {
    pub fn from_process() -> Result<Self> {
        let exe = std::env::current_exe().context("failed to determine current binary path")?;
        let exe_path = std::fs::canonicalize(&exe).unwrap_or(exe);
        Ok(Self {
            home: non_empty_path("HOME"),
            path: std::env::var_os("PATH").unwrap_or_default(),
            codex_home: non_empty_path("CODEX_HOME"),
            claude_config_dir: non_empty_path("CLAUDE_CONFIG_DIR"),
            xdg_config_home: non_empty_path("XDG_CONFIG_HOME"),
            exe_path,
        })
    }

    fn home(&self) -> Result<&Path> {
        self.home
            .as_deref()
            .context("HOME environment variable is not set")
    }

    fn claude_folder(&self) -> Result<PathBuf> {
        match &self.claude_config_dir {
            Some(folder) => Ok(folder.clone()),
            None => Ok(self.home()?.join(".claude")),
        }
    }

    /// Outside of its folder, unless that was moved.
    fn claude_servers(&self) -> Result<PathBuf> {
        match &self.claude_config_dir {
            Some(folder) => Ok(folder.join(".claude.json")),
            None => Ok(self.home()?.join(".claude.json")),
        }
    }

    fn codex_folder(&self) -> Result<PathBuf> {
        match &self.codex_home {
            Some(folder) => Ok(folder.clone()),
            None => Ok(self.home()?.join(".codex")),
        }
    }

    fn config_folder(&self) -> Result<PathBuf> {
        match &self.xdg_config_home {
            Some(folder) => Ok(folder.clone()),
            None => Ok(self.home()?.join(".config")),
        }
    }

    fn opencode_config(&self) -> Result<PathBuf> {
        let folder = self.config_folder()?.join("opencode");
        let with_comments = folder.join("opencode.jsonc");
        match with_comments.exists() {
            true => Ok(with_comments),
            false => Ok(folder.join("opencode.json")),
        }
    }

    /// Runs a CLI with the same folders as this program looks at.
    pub fn run(&self, program: &str, args: &[&str]) -> Result<()> {
        let exe = find_executable(program, &self.path)
            .with_context(|| format!("could not find {program} on PATH"))?;
        let mut command = new_command(&exe);
        command.args(args);
        command.env("PATH", &self.path);
        if let Some(home) = &self.home {
            command.env("HOME", home);
        }
        if let Some(codex_home) = &self.codex_home {
            command.env("CODEX_HOME", codex_home);
        }
        if let Some(claude_dir) = &self.claude_config_dir {
            command.env("CLAUDE_CONFIG_DIR", claude_dir);
        }
        if let Some(xdg) = &self.xdg_config_home {
            command.env("XDG_CONFIG_HOME", xdg);
        }
        let output = smol::block_on(cli_output(&mut command, CLI_TIMEOUT))
            .with_context(|| format!("failed to run {program} {}", args.join(" ")))?;
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            let stdout = String::from_utf8_lossy(&output.stdout);
            let detail = if !stderr.trim().is_empty() {
                stderr.trim()
            } else {
                stdout.trim()
            };
            if detail.is_empty() {
                bail!("{program} {} exited with {}", args.join(" "), output.status);
            }
            bail!(
                "{program} {} exited with {}: {detail}",
                args.join(" "),
                output.status
            );
        }
        Ok(())
    }
}

fn non_empty_path(name: &str) -> Option<PathBuf> {
    std::env::var_os(name)
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
}

/// How a server is added to a CLI or removed from it.
#[derive(Clone, Copy)]
pub enum Way {
    /// By the CLI itself, with these arguments around the name.
    Told {
        before: &'static [&'static str],
        after: &'static [&'static str],
    },
    /// In its file, because the CLI has no command for it.
    Written,
}

pub struct Setup {
    pub servers: Servers,
    pub add: Way,
    pub remove: Way,
    pub replies: Replies,
}

const ADD: Way = Way::Told {
    before: &["mcp", "add"],
    after: &["--"],
};
const REMOVE: Way = Way::Told {
    before: &["mcp", "remove"],
    after: &[],
};
const ADD_FOR_USER: Way = Way::Told {
    before: &["mcp", "add", "--scope", "user"],
    after: &["--"],
};
const REMOVE_FOR_USER: Way = Way::Told {
    before: &["mcp", "remove", "--scope", "user"],
    after: &[],
};

impl Setup {
    /// `None` for a CLI that can't use the tools of others.
    pub fn of(cli: &AgentCli, env: &Env) -> Result<Option<Self>> {
        let json = |file, table| Servers::Json { file, table };
        Ok(Some(match cli.id {
            "claude" => Self {
                servers: json(env.claude_servers()?, "mcpServers"),
                add: ADD_FOR_USER,
                remove: REMOVE_FOR_USER,
                replies: Replies::Json {
                    file: env.claude_folder()?.join("settings.json"),
                    rule: |server, tool| format!("mcp__{server}__{tool}"),
                },
            },
            "codex" => {
                let file = env.codex_folder()?.join("config.toml");
                Self {
                    servers: Servers::Codex { file: file.clone() },
                    add: ADD,
                    remove: REMOVE,
                    replies: Replies::Codex { file },
                }
            }
            "agy" => {
                let folder = env.home()?.join(".gemini");
                Self {
                    servers: json(folder.join("config/mcp_config.json"), "mcpServers"),
                    add: ADD,
                    remove: REMOVE,
                    replies: Replies::Json {
                        file: folder.join("antigravity-cli/settings.json"),
                        rule: |server, tool| format!("mcp({server}/{tool})"),
                    },
                }
            }
            "grok" => {
                let file = env.home()?.join(".grok/config.toml");
                Self {
                    servers: Servers::Grok { file: file.clone() },
                    add: ADD_FOR_USER,
                    remove: REMOVE_FOR_USER,
                    replies: Replies::Grok { file },
                }
            }
            "opencode" => {
                let file = env.opencode_config()?;
                Self {
                    servers: Servers::OpenCode { file: file.clone() },
                    add: Way::Told {
                        before: &["mcp", "add", "--global"],
                        after: &["--"],
                    },
                    remove: Way::Written,
                    replies: Replies::OpenCode { file },
                }
            }
            "gemini" => Self {
                servers: json(env.home()?.join(".gemini/settings.json"), "mcpServers"),
                add: Way::Told {
                    before: &["mcp", "add", "--scope", "user"],
                    after: &[],
                },
                remove: REMOVE_FOR_USER,
                replies: Replies::AlwaysAsked,
            },
            "amp" => {
                let file = env.config_folder()?.join("amp/settings.json");
                Self {
                    servers: json(file, "amp.mcpServers"),
                    add: ADD,
                    remove: Way::Written,
                    replies: Replies::AlwaysAsked,
                }
            }
            "cursor-agent" => {
                let folder = env.home()?.join(".cursor");
                Self {
                    servers: json(folder.join("mcp.json"), "mcpServers"),
                    add: Way::Written,
                    remove: Way::Written,
                    replies: Replies::Json {
                        file: folder.join("cli-config.json"),
                        rule: |server, tool| format!("Mcp({server}:{tool})"),
                    },
                }
            }
            _ => return Ok(None),
        }))
    }
}

fn find_executable(program: &str, search_path: &OsStr) -> Option<PathBuf> {
    for dir in std::env::split_paths(search_path) {
        if dir.as_os_str().is_empty() {
            continue;
        }
        let candidate = dir.join(program);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            if std::fs::metadata(&candidate).is_ok_and(|metadata| {
                metadata.is_file() && (metadata.permissions().mode() & 0o111 != 0)
            }) {
                return Some(candidate);
            }
        }
        #[cfg(not(unix))]
        {
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}
