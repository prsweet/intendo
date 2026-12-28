//! Plans from the first sentence to the merge, with everything real except the AI:
//! Herdr, the hub, the tools, git and the files. `claude.py` stands in for the AI and
//! does what the tests write into its messages, word for word. `opencode.py` is the same
//! one, started as OpenCode is.
//!
//! They need `hc` and take a while, so they only run when they are asked for:
//!
//! ```sh
//! cargo test -p agent_tools --test plans -- --ignored
//! ```
#![cfg(unix)]

#[path = "../tools/isolated_core.rs"]
mod isolated_core;
#[expect(dead_code, reason = "the stand-in talks to the tools, not these tests")]
#[path = "../tools/mcp_client.rs"]
mod mcp_client;

mod approval;
mod changes;
mod deaths;
mod handing_over;
mod history;
mod leading;
mod locked;
mod many;
mod merging;
mod orders;
mod permissions;
mod questions;
mod recall;
mod refusals;
mod retries;
mod stand_in;
mod talking;
mod trying;
mod unfinished;
mod update;
mod whole_way;
mod world;
