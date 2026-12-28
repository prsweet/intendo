//! Does in Herdr what the core decided, and hears from it what happened.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use agent_launch::AgentCli;
use anyhow::Result;
use futures::StreamExt as _;
use hc_client::{HcClient, HcError, HcEvent, TerminalRecord};
use serde_json::{Value, json};
use util::ResultExt as _;

use crate::core::{AfterACrash, Launch, NotLaunched, Sent};

const RECONNECT_INTERVAL: Duration = Duration::from_secs(1);

pub enum HerdrEvent {
    Connected(HcClient, Vec<TerminalRecord>),
    Changed(HcEvent),
    Disconnected,
}

/// Stays connected for as long as `send` returns true.
pub fn follow(socket: PathBuf, send: impl Fn(HerdrEvent) -> bool + Send + 'static) -> Result<()> {
    std::thread::Builder::new()
        .name("herdr".into())
        .spawn(move || {
            loop {
                if let Err(error) = smol::block_on(follow_once(&socket, &send)) {
                    log::debug!("Herdr can't be reached: {error:#}");
                }
                if !send(HerdrEvent::Disconnected) {
                    return;
                }
                std::thread::sleep(RECONNECT_INTERVAL);
            }
        })?;
    Ok(())
}

async fn follow_once(socket: &Path, send: &impl Fn(HerdrEvent) -> bool) -> Result<()> {
    let client = HcClient::connect(socket)?;
    let (records, mut events) = client.subscribe().await?;
    if !send(HerdrEvent::Connected(client, records)) {
        return Ok(());
    }
    while let Some(event) = events.next().await {
        if event == HcEvent::Disconnected || !send(HerdrEvent::Changed(event)) {
            break;
        }
    }
    Ok(())
}

/// Enough for the whole of a tall screen, as some show their questions in the middle.
const QUESTION_SCREEN_LINES: usize = 120;

pub async fn send(
    client: &HcClient,
    address: &str,
    text: &str,
    only_if_idle: bool,
    cli: Option<&'static AgentCli>,
) -> Sent {
    if let Some(cli) = cli {
        let screen = read_screen(client, address, QUESTION_SCREEN_LINES).await;
        if cli.shows_limit(&screen) {
            return Sent::ModelLimit;
        }
        if cli.shows_question(&screen) {
            return Sent::Question;
        }
    }
    let mut params = json!({ "terminal": address, "text": text });
    if only_if_idle {
        params["if"] = json!("idle");
    }
    let error = match client.call("terminal.send", params).await {
        Ok(sent) => {
            return match sent.get("turn").and_then(Value::as_u64) {
                Some(turn) => Sent::In { turn },
                None => Sent::Unknown,
            };
        }
        Err(error) => error,
    };
    match HcError::of(&error) {
        Some(refusal) => match refusal.kind.as_str() {
            "blocked" | "status_mismatch" => Sent::NotNow,
            // Of what can be unavailable, only this promises that nothing was typed.
            "unavailable" if refusal.message.ends_with("has not settled") => Sent::NotNow,
            "unavailable" => Sent::Unknown,
            _ => Sent::Refused(refusal.message.clone()),
        },
        None => {
            log::warn!("sending to {address}: {error:#}");
            Sent::Unknown
        }
    }
}

pub async fn launch(
    client: &HcClient,
    launch: &Launch,
    line: &str,
) -> Result<TerminalRecord, NotLaunched> {
    let mut params = json!({
        "line": line,
        "labels": launch.labels,
        "env": launch.environment,
        // It stays when the agent that asked for it ends.
        "outlive_parent": true,
        "keep": launch.after_a_crash == AfterACrash::HerdrStartsIt,
        "no_notify": true,
    });
    if let Some(directory) = &launch.directory {
        params["cwd"] = json!(directory);
    }
    if let Some(machine) = &launch.machine {
        params["on"] = json!(machine);
    }
    match &launch.parent {
        Some(parent) => {
            params["parent"] = json!(parent);
            params["caller"] = json!(parent);
        }
        None => params["no_parent"] = json!(true),
    }
    client
        .run(params, launch.name.as_deref())
        .await
        .map_err(|error| match HcError::of(&error) {
            Some(refusal) => NotLaunched::Refused(refusal.message.clone()),
            None => NotLaunched::Unreachable(format!("{error:#}")),
        })
}

/// The screen and up to `lines` of what scrolled off it.
pub async fn read_screen(client: &HcClient, address: &str, lines: usize) -> String {
    let params = json!({ "terminal": address, "lines": lines });
    match client.call("terminal.read", params).await {
        Ok(screen) => {
            let text = screen.get("text").and_then(Value::as_str);
            text.unwrap_or_default().trim_end().to_owned()
        }
        Err(error) => {
            log::warn!("reading the screen of {address}: {error:#}");
            String::new()
        }
    }
}

/// Returns the terminal as it still is if that failed: the core has it with its new labels.
pub async fn label(
    client: &HcClient,
    address: &str,
    labels: &BTreeMap<String, String>,
) -> Option<TerminalRecord> {
    let labels = json!({ "terminal": address, "labels": labels });
    let error = client.call("terminal.label", labels).await.err()?;
    log::error!("labelling {address}: {error:#}");
    let terminal = json!({ "terminal": address });
    // Without a connection, all of them are read again once there is one.
    let record = client.call("terminal.get", terminal).await.ok()?;
    serde_json::from_value(record).log_err()
}

pub async fn end(client: &HcClient, address: &str) {
    if let Err(error) = client
        .call("terminal.kill", json!({ "terminal": address }))
        .await
    {
        log::warn!("ending {address}: {error:#}");
    }
}
