//! What can be done with a program in Herdr: starting one, opening it here, typing
//! into it and ending it. Each is found by the editor's key for it.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;

use anyhow::{Context as _, Result};
use collections::HashMap;
use db::kvp::KeyValueStore;
use gpui::{App, AppContext as _, AsyncApp, BackgroundExecutor, Entity, Task, TaskExt as _};
use hc_client::{HcClient, TerminalRecord};
use serde::{Deserialize, Serialize};
use serde_json::json;
use task::Shell;
use util::ResultExt as _;

use crate::screen::HcBackend;
use crate::terminals::HcTerminals;
use crate::{ADOPTED_LABEL, KEY_LABEL};

const PLACEMENT_KEY_PREFIX: &str = "intendo-hc-placement-";
/// `hc` refuses larger files.
const MAX_FILE_BYTES: u64 = 8 * 1024 * 1024;
/// Until the view that shows it is laid out.
pub const INITIAL_COLUMNS: u16 = 80;
pub const INITIAL_ROWS: u16 = 24;

pub struct OpenOptions {
    /// Stable across launches; the same key finds the same program again.
    pub key: String,
    pub working_directory: Option<PathBuf>,
    pub shell: Shell,
    pub env: HashMap<String, String>,
    pub history_lines: usize,
}

/// A program to start with a line of `sh` instead of a shell to type into.
pub struct CommandLine {
    pub line: String,
    pub working_directory: Option<PathBuf>,
    pub environment: BTreeMap<String, String>,
    /// Besides the editor's key.
    pub labels: BTreeMap<String, String>,
}

/// Where a program runs when that is not this machine. Kept across launches, so
/// a program that can't be reached is not mistaken for one that ended.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Placement {
    pub machine: String,
    /// On that machine. Its home folder if unset.
    pub directory: Option<String>,
}

/// The program is on another machine and can't be opened now. A local terminal
/// must not be shown in its place.
#[derive(Debug)]
pub struct Unreachable {
    pub machine: String,
}

impl std::fmt::Display for Unreachable {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "Could not open this agent on {}", self.machine)
    }
}

impl std::error::Error for Unreachable {}

/// A machine added to `hc`.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct Machine {
    pub name: String,
    /// `connected`, `connecting`, `unreachable` and so on.
    #[serde(default)]
    pub state: String,
}

/// A program in `hc`, waiting to be shown by a [`Terminal`].
pub struct Program {
    pub backend: Arc<HcBackend>,
    /// Whether the program was already running before this call.
    pub resumed: bool,
}

/// Finds the program saved under `options.key`, or starts one.
pub fn open(options: OpenOptions, cx: &App) -> Task<Result<Program>> {
    let (key, history_lines) = (options.key.clone(), options.history_lines);
    open_saved(key, history_lines, Some(options), cx)
}

/// Finds the program saved under `key`. Fails if it has ended, where [`open`]
/// would show a new shell as if that were the program.
pub fn show(key: String, history_lines: usize, cx: &App) -> Task<Result<Program>> {
    open_saved(key, history_lines, None, cx)
}

fn open_saved(
    key: String,
    history_lines: usize,
    if_ended: Option<OpenOptions>,
    cx: &App,
) -> Task<Result<Program>> {
    let terminals = HcTerminals::global(cx);
    cx.spawn(async move |cx| {
        let terminals = terminals?;
        let placement = placement_of(&terminals, &key, cx);
        let opened = async {
            let client = HcTerminals::client_or_start(&terminals, cx).await?;
            cx.background_spawn(open_with_client(
                client,
                key,
                history_lines,
                if_ended,
                placement.clone(),
                cx.background_executor().clone(),
            ))
            .await
        }
        .await;
        match placement {
            Some(Placement { machine, .. }) => opened.context(Unreachable { machine }),
            None => opened,
        }
    })
}

/// Starts a program under `key`, for [`open`] to show.
pub fn run(key: String, command: CommandLine, cx: &App) -> Task<Result<()>> {
    let terminals = HcTerminals::global(cx);
    cx.spawn(async move |cx| {
        let client = HcTerminals::client_or_start(&terminals?, cx).await?;
        let mut labels = command.labels;
        labels.insert(KEY_LABEL.to_owned(), key);
        let params = json!({
            "line": command.line,
            "cwd": command.working_directory,
            "env": command.environment,
            "labels": labels,
            "keep": true,
            "no_parent": true,
            "size": { "cols": INITIAL_COLUMNS, "rows": INITIAL_ROWS },
        });
        client
            .run(params, None)
            .await
            .context("starting an hc terminal")?;
        Ok(())
    })
}

/// Has the program that will be opened under `key` run on another machine.
pub fn place(key: String, placement: Placement, cx: &mut App) {
    let Some(terminals) = HcTerminals::try_global(cx) else {
        return;
    };
    terminals.update(cx, |terminals, _| {
        terminals.set_placement(&key, Some(placement.clone()))
    });
    let store = KeyValueStore::global(cx);
    cx.background_spawn(async move {
        let value = serde_json::to_string(&placement)?;
        store.write_kvp(placement_key(&key), value).await
    })
    .detach_and_log_err(cx);
}

fn placement_key(key: &str) -> String {
    format!("{PLACEMENT_KEY_PREFIX}{key}")
}

/// Where the program under `key` was placed, also in an earlier launch.
fn placement_of(
    terminals: &Entity<HcTerminals>,
    key: &str,
    cx: &mut AsyncApp,
) -> Option<Placement> {
    if let Some(known) = terminals.read_with(cx, |terminals, _| terminals.placement(key).cloned()) {
        return Some(known);
    }
    let store = cx.update(|cx| KeyValueStore::global(cx));
    let saved = store.read_kvp(&placement_key(key)).log_err().flatten()?;
    let placement: Placement = serde_json::from_str(&saved).log_err()?;
    terminals.update(cx, |terminals, _| {
        terminals.set_placement(key, Some(placement.clone()))
    });
    Some(placement)
}

/// Files a running program under `key`, so [`open`] shows it instead of starting
/// a new one. It keeps belonging to whoever started it: [`end`] lets go of it.
pub fn adopt(address: String, key: String, cx: &mut App) -> Task<Result<()>> {
    let terminals = match HcTerminals::global(cx) {
        Ok(terminals) => terminals,
        Err(error) => return Task::ready(Err(error)),
    };
    // At once, so a second click does not adopt it twice.
    let is_taken = terminals.update(cx, |terminals, cx| !terminals.take(&address, &key, cx));
    if is_taken {
        return Task::ready(Err(anyhow::anyhow!("This agent is already open")));
    }
    if let Some((machine, _)) = address.split_once('/') {
        let placement = Placement {
            machine: machine.to_owned(),
            directory: None,
        };
        place(key.clone(), placement, cx);
    }
    cx.spawn(async move |cx| {
        let labelled = async {
            let client = HcTerminals::client(&terminals, cx).await?;
            client
                .call(
                    "terminal.label",
                    json!({
                        "terminal": address,
                        "labels": { KEY_LABEL: key, ADOPTED_LABEL: "1" },
                    }),
                )
                .await
        }
        .await;
        if labelled.is_err() {
            terminals.update(cx, |terminals, cx| terminals.give_back(&address, cx));
        }
        labelled.context("opening the agent").map(drop)
    })
}

/// The machines added to `hc`, besides this one.
pub fn machines(cx: &App) -> Task<Result<Vec<Machine>>> {
    let Some(terminals) = HcTerminals::try_global(cx) else {
        return Task::ready(Ok(Vec::new()));
    };
    cx.spawn(async move |cx| {
        let client = HcTerminals::client(&terminals, cx).await?;
        let mut result = client
            .call("machine.list", json!({}))
            .await
            .context("listing the machines of hc")?;
        serde_json::from_value(result["machines"].take()).context("reading the machines of hc")
    })
}

/// Replaces the labels of the program under `key`, except the editor's own.
pub fn set_labels(key: String, labels: Vec<(String, String)>, cx: &App) -> Task<Result<()>> {
    with_program(key, cx, async move |client, record| {
        let mut changes = visible_labels(&record)
            .map(|(name, _)| (name.to_owned(), String::new()))
            .collect::<HashMap<_, _>>();
        changes.extend(labels);
        if changes.is_empty() {
            return Ok(());
        }
        client
            .call(
                "terminal.label",
                json!({ "terminal": record.address, "labels": changes }),
            )
            .await
            .context("labelling the agent")?;
        Ok(())
    })
}

/// Those that people and scripts put on it.
pub fn visible_labels(record: &TerminalRecord) -> impl Iterator<Item = (&str, &str)> {
    record
        .labels
        .iter()
        .map(|(name, value)| (name.as_str(), value.as_str()))
        .filter(|(name, _)| !name.starts_with("intendo."))
}

/// A title without the spinner some agents animate in front of it.
pub fn still_title(title: &str) -> &str {
    title
        .trim_start_matches(|character: char| !character.is_alphanumeric())
        .trim_end()
}

/// Presses the key that stops what the program under `key` is doing.
pub fn interrupt(key: String, cx: &App) -> Task<Result<()>> {
    with_program(key, cx, async move |client, record| {
        client
            .call("terminal.interrupt", json!({ "terminal": record.address }))
            .await
            .context("stopping the agent")?;
        Ok(())
    })
}

/// Copies a file to the machine the program under `key` runs on, and returns
/// where it is there.
pub fn put_file(key: String, path: PathBuf, cx: &App) -> Task<Result<String>> {
    let executor = cx.background_executor().clone();
    with_program(key, cx, async move |client, record| {
        let name = path
            .file_name()
            .context("only a file can be sent")?
            .to_string_lossy()
            .into_owned();
        let data = executor
            .spawn(async move {
                let metadata = std::fs::metadata(&path)?;
                anyhow::ensure!(metadata.is_file(), "Only files can be sent");
                anyhow::ensure!(
                    metadata.len() <= MAX_FILE_BYTES,
                    "Files over 8 MB can't be sent"
                );
                anyhow::Ok(base64::Engine::encode(
                    &base64::engine::general_purpose::STANDARD,
                    std::fs::read(&path)?,
                ))
            })
            .await?;
        let result = client
            .call(
                "terminal.put",
                json!({ "terminal": record.address, "name": name, "data": data }),
            )
            .await
            .context("sending the file")?;
        let path = result["path"].as_str().context("hc returned no path")?;
        Ok(path.to_owned())
    })
}

fn with_program<T: 'static>(
    key: String,
    cx: &App,
    action: impl AsyncFnOnce(HcClient, TerminalRecord) -> Result<T> + 'static,
) -> Task<Result<T>> {
    let terminals = HcTerminals::global(cx);
    cx.spawn(async move |cx| {
        let client = HcTerminals::client(&terminals?, cx).await?;
        let record = find(&client, &key)
            .await?
            .context("this agent is not running any more")?;
        action(client, record).await
    })
}

/// Ends the program saved under `key`, whether or not it is shown anywhere. One
/// that was started outside the editor keeps running there.
pub fn end(key: String, cx: &App) {
    ended(key, cx).detach_and_log_err(cx);
}

/// Does what [`end`] does, and says when it is done.
pub fn ended(key: String, cx: &App) -> Task<Result<()>> {
    let Some(terminals) = HcTerminals::try_global(cx) else {
        return Task::ready(Ok(()));
    };
    let store = KeyValueStore::global(cx);
    cx.spawn(async move |cx| {
        let client = HcTerminals::client(&terminals, cx).await?;
        if let Some(record) = find(&client, &key).await? {
            if record.labels.contains_key(ADOPTED_LABEL) {
                client
                    .call(
                        "terminal.label",
                        // An empty label is a removed one.
                        json!({
                            "terminal": record.address,
                            "labels": { KEY_LABEL: "", ADOPTED_LABEL: "" },
                        }),
                    )
                    .await
                    .context("letting go of an hc terminal")?;
            } else {
                client
                    .call("terminal.kill", json!({ "terminal": record.address }))
                    .await
                    .context("ending an hc terminal")?;
            }
        }
        terminals.update(cx, |terminals, _| terminals.set_placement(&key, None));
        store.delete_kvp(placement_key(&key)).await
    })
}

/// Types `text` into the program saved under `key` and submits it, the way that
/// program expects. Fails without typing anything if the program is waiting for
/// an answer, since the text would be taken as that answer.
pub fn send(key: String, text: String, cx: &App) -> Task<Result<()>> {
    with_program(key, cx, async move |client, record| {
        client
            .call(
                "terminal.send",
                json!({ "terminal": record.address, "text": text }),
            )
            .await
            .context("sending to the agent")?;
        Ok(())
    })
}

async fn open_with_client(
    client: HcClient,
    key: String,
    history_lines: usize,
    if_ended: Option<OpenOptions>,
    placement: Option<Placement>,
    executor: BackgroundExecutor,
) -> Result<Program> {
    if let Some(placement) = &placement {
        // While a machine is away, `hc` lists none of its programs.
        client
            .call("machine.connect", json!({ "machine": placement.machine }))
            .await
            .context("connecting to the machine")?;
    }
    let (record, resumed) = match find(&client, &key).await? {
        Some(record) => (record, true),
        None => {
            let options = if_ended.context("This agent has ended")?;
            (start(&client, &options, placement.as_ref()).await?, false)
        }
    };
    if resumed && !record.keep && !record.labels.contains_key(ADOPTED_LABEL) {
        // Started before programs were kept.
        client
            .call(
                "terminal.keep",
                json!({ "terminal": record.address, "keep": true }),
            )
            .await
            .log_err();
    }
    let backend = HcBackend::new(client, record, key, history_lines, executor);
    Ok(Program {
        backend: Arc::new(backend),
        resumed,
    })
}

pub async fn find(client: &HcClient, key: &str) -> Result<Option<TerminalRecord>> {
    let result = client
        .call("terminal.list", json!({ "labels": { KEY_LABEL: key } }))
        .await
        .context("listing hc terminals")?;
    let terminals = result
        .get("terminals")
        .cloned()
        .context("hc listed no terminals field")?;
    let records: Vec<TerminalRecord> =
        serde_json::from_value(terminals).context("reading the hc terminal list")?;
    Ok(records.into_iter().find(|record| record.state == "live"))
}

async fn start(
    client: &HcClient,
    options: &OpenOptions,
    placement: Option<&Placement>,
) -> Result<TerminalRecord> {
    if let Some(placement) = placement {
        // This machine's shell, folder and environment mean nothing over there.
        let params = json!({
            "on": placement.machine,
            "cwd": placement.directory,
            "labels": { KEY_LABEL: options.key },
            "keep": true,
            "no_parent": true,
            "size": { "cols": INITIAL_COLUMNS, "rows": INITIAL_ROWS },
        });
        return client
            .run(params, None)
            .await
            .context("starting an hc terminal on another machine");
    }
    let argv = match &options.shell {
        // hc picks the login shell itself, as a local terminal would.
        Shell::System => Vec::new(),
        Shell::Program(program) => vec![program.clone()],
        Shell::WithArguments { program, args, .. } => std::iter::once(program.clone())
            .chain(args.iter().cloned())
            .collect(),
    };
    // An editor started from inside hc would otherwise pass on whose child it is.
    let env = options
        .env
        .iter()
        .filter(|(name, _)| !name.starts_with("HC_") && name.as_str() != "SHLVL")
        .collect::<HashMap<_, _>>();
    let params = json!({
        "argv": argv,
        "cwd": options.working_directory,
        "env": env,
        "labels": { KEY_LABEL: options.key },
        "keep": true,
        "no_parent": true,
        "size": { "cols": INITIAL_COLUMNS, "rows": INITIAL_ROWS },
    });
    client
        .run(params, None)
        .await
        .context("starting an hc terminal")
}
