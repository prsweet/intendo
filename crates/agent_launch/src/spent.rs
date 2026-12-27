//! What an agent used, from the records that its CLI keeps of its conversations.

use std::io::Write as _;
use std::path::{Path, PathBuf};

use agent_hub_client::Spent;
use anyhow::{Context as _, Result};
use serde::{Deserialize, Serialize};

use crate::AgentCli;

/// In the folder of a start: one entry whenever the CLI opens a conversation.
const CONVERSATIONS_FILE: &str = "conversations.jsonl";

/// A conversation that an agent had. The names are those of Claude Code, whose hook
/// writes them as they are.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Conversation {
    #[serde(rename = "session_id")]
    pub id: String,
    /// Where the CLI keeps it, if it said so.
    #[serde(default, rename = "transcript_path")]
    pub record: Option<PathBuf>,
}

pub(crate) fn conversations_path(session: &Path) -> PathBuf {
    session.join(CONVERSATIONS_FILE)
}

/// For a CLI that tells our tools which conversation calls them.
pub fn note_conversation(session: &Path, id: &str) -> Result<()> {
    let path = conversations_path(session);
    let mut file = std::fs::OpenOptions::new()
        .append(true)
        .create(true)
        .open(&path)
        .with_context(|| format!("opening {}", path.display()))?;
    file.write_all(entry(id)?.as_bytes())?;
    Ok(())
}

/// What is noted of a conversation that is known by its id alone.
pub(crate) fn entry(id: &str) -> Result<String> {
    let conversation = Conversation {
        id: id.to_owned(),
        record: None,
    };
    Ok(format!("{}\n", serde_json::to_string(&conversation)?))
}

/// The conversations of an agent so far, each once. `session` is the folder of its
/// start.
pub fn conversations(session: &Path) -> Vec<Conversation> {
    // Until it opens one there is no file.
    let text = std::fs::read_to_string(conversations_path(session)).unwrap_or_default();
    let mut found: Vec<Conversation> = Vec::new();
    // An entry that is being written ends this.
    for conversation in serde_json::Deserializer::from_str(&text)
        .into_iter::<Conversation>()
        .map_while(Result::ok)
    {
        if !found.iter().any(|known| known.id == conversation.id) {
            found.push(conversation);
        }
    }
    found
}

/// What an agent has used by now, and what it takes to go on with it later.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Usage {
    pub spent: Spent,
    /// Its last conversation, if its CLI can go on with one.
    pub conversation: Option<String>,
    /// How many tokens that has by now.
    pub context: Option<u64>,
    /// How many its model takes at most, if the CLI says so.
    pub window: Option<u64>,
}

/// How large a conversation is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Size {
    pub tokens: u64,
    /// See [`Usage::window`].
    pub window: Option<u64>,
}

/// What was used in these conversations since then. `None` if the CLI does not say.
pub fn usage(
    cli: &AgentCli,
    conversations: &[Conversation],
    since_ms: u64,
) -> Result<Option<Usage>> {
    let Some(last) = conversations.last() else {
        return Ok(None);
    };
    let read = || {
        let Some(spent) = cli.recipe.spent(conversations, since_ms)? else {
            return Ok(None);
        };
        let size = cli.recipe.size(last)?;
        anyhow::Ok(Some(Usage {
            spent,
            conversation: size.is_some().then(|| last.id.clone()),
            context: size.map(|size| size.tokens),
            window: size.and_then(|size| size.window),
        }))
    };
    read().with_context(|| format!("reading what {} used", cli.name))
}

pub(crate) fn time_ms(text: &str) -> Option<u64> {
    let time = chrono::DateTime::parse_from_rfc3339(text).ok()?;
    u64::try_from(time.timestamp_millis()).ok()
}
