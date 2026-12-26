//! Showing a program of Herdr in a [`Terminal`]: what it prints goes to the screen,
//! what is typed goes to it, and a lost connection is made again.

use std::path::PathBuf;
use std::sync::{Arc, Weak};
use std::time::Duration;

use anyhow::{Context as _, Result};
use futures::{
    FutureExt as _, StreamExt as _,
    channel::{mpsc::UnboundedReceiver, oneshot},
};
use gpui::{App, AsyncApp, BackgroundExecutor, Entity, WeakEntity};
use hc_client::{AttachOptions, Foreground, HcClient, HcStream, StreamEvent, TerminalRecord};
use parking_lot::Mutex;
use serde_json::json;
use terminal::{ExternalBackend, ExternalProcess, Terminal};
use util::ResultExt as _;

use crate::programs::{INITIAL_COLUMNS, INITIAL_ROWS, Program, find};
use crate::terminals::HcTerminals;

/// Output handed to the emulator in one go, so a flood leaves room for frames.
const MAX_OUTPUT_PER_UPDATE: usize = 256 * 1024;
const RECONNECT_DELAYS: [u64; 6] = [1, 2, 4, 8, 15, 30];

pub struct HcBackend {
    client: Mutex<HcClient>,
    stream: Mutex<Link>,
    address: String,
    key: String,
    history_lines: usize,
    size: Mutex<(u16, u16)>,
    /// Fires once the view has laid the terminal out.
    laid_out: Mutex<Option<oneshot::Sender<()>>>,
    when_laid_out: Mutex<Option<oneshot::Receiver<()>>>,
    foreground: Mutex<Option<ExternalProcess>>,
    executor: BackgroundExecutor,
}

enum Link {
    /// Not attached yet, or reconnecting: what was typed waits.
    Pending {
        input: Vec<u8>,
        focused: bool,
    },
    Attached(HcStream),
}

impl Default for Link {
    fn default() -> Self {
        Self::Pending {
            input: Vec::new(),
            focused: false,
        }
    }
}

impl ExternalBackend for HcBackend {
    fn write(&self, input: Vec<u8>) {
        match &mut *self.stream.lock() {
            Link::Attached(stream) => stream.write(input),
            Link::Pending { input: pending, .. } => pending.extend(input),
        }
    }

    fn write_automatic(&self, input: Vec<u8>) {
        // Without a stream there is no query this could be the answer to.
        if let Link::Attached(stream) = &*self.stream.lock() {
            stream.write_automatic(input);
        }
    }

    fn resize(&self, columns: u16, rows: u16) {
        *self.size.lock() = (columns, rows);
        if let Link::Attached(stream) = &*self.stream.lock() {
            stream.resize(columns, rows);
        }
        if let Some(laid_out) = self.laid_out.lock().take() {
            laid_out.send(()).ok();
        }
    }

    fn set_focused(&self, focused: bool) {
        match &mut *self.stream.lock() {
            Link::Attached(stream) => stream.focus(focused),
            Link::Pending {
                focused: pending, ..
            } => *pending = focused,
        }
    }

    fn foreground(&self) -> Option<ExternalProcess> {
        self.foreground.lock().clone()
    }

    fn kill(&self) {
        let client = self.client.lock().clone();
        let address = self.address.clone();
        self.executor
            .spawn(async move {
                client
                    .call("terminal.kill", json!({ "terminal": address }))
                    .await
                    .context("ending an hc terminal")
                    .log_err();
            })
            .detach();
    }
}

impl HcBackend {
    pub fn new(
        client: HcClient,
        record: TerminalRecord,
        key: String,
        history_lines: usize,
        executor: BackgroundExecutor,
    ) -> Self {
        let (laid_out, when_laid_out) = oneshot::channel();
        Self {
            client: Mutex::new(client),
            stream: Mutex::new(Link::default()),
            address: record.address,
            key,
            history_lines,
            size: Mutex::new((INITIAL_COLUMNS, INITIAL_ROWS)),
            laid_out: Mutex::new(Some(laid_out)),
            when_laid_out: Mutex::new(Some(when_laid_out)),
            foreground: Mutex::new(record.foreground.map(external_process)),
            executor,
        }
    }

    pub fn address(&self) -> &str {
        &self.address
    }

    /// Notes what runs in front now. Says whether that is news.
    pub fn set_foreground(&self, foreground: Option<Foreground>) -> bool {
        let process = foreground.map(external_process);
        std::mem::replace(&mut *self.foreground.lock(), process.clone()) != process
    }

    /// Attaches at the size the view has now, so what `hc` paints, scrollback
    /// included, is wrapped for it.
    async fn attach(&self, client: HcClient) -> Result<UnboundedReceiver<StreamEvent>> {
        let (cols, rows) = *self.size.lock();
        let options = AttachOptions {
            cols,
            rows,
            history: self.history_lines,
            resumed: false,
        };
        let (stream, output) = client
            .attach(&self.address, options)
            .await
            .with_context(|| format!("attaching to hc terminal {}", self.address))?;
        *self.client.lock() = client;
        let mut link = self.stream.lock();
        // The view may have changed while the reply was on its way.
        let size = *self.size.lock();
        if size != (cols, rows) {
            stream.resize(size.0, size.1);
        }
        if let Link::Pending { input, focused } = &mut *link {
            if *focused {
                stream.focus(true);
            }
            if !input.is_empty() {
                stream.write(std::mem::take(input));
            }
        }
        *link = Link::Attached(stream);
        Ok(output)
    }

    fn detach(&self) {
        *self.stream.lock() = Link::default();
    }
}

fn external_process(foreground: Foreground) -> ExternalProcess {
    ExternalProcess {
        name: foreground.name,
        argv: foreground.argv,
        cwd: PathBuf::from(foreground.cwd),
    }
}

impl Program {
    /// Shows the program in `terminal` until it exits or the terminal is dropped.
    pub fn show_in(self, terminal: &Entity<Terminal>, cx: &mut App) {
        let backend = self.backend;
        if let Some(terminals) = HcTerminals::try_global(cx) {
            terminals.update(cx, |terminals, cx| {
                terminals.shown_in(&backend, terminal, cx)
            });
        }
        let when_laid_out = backend.when_laid_out.lock().take();
        let terminal = terminal.downgrade();
        // Holding the backend across a wait would keep the stream attached after
        // the terminal closed, so the loop only borrows it.
        let backend = Arc::downgrade(&backend);
        cx.spawn(async move |cx| {
            if let Some(when_laid_out) = when_laid_out
                && when_laid_out.await.is_err()
            {
                // Closed without ever being shown.
                return;
            }
            let Some(mut output) = attach(&backend, &terminal, false, cx).await else {
                return;
            };
            loop {
                match pump(&mut output, &backend, &terminal, cx).await {
                    // Lost in a crash, and about to be recovered by `hc`.
                    PumpEnd::Exited(None) if is_still_listed(&backend, cx).await => {}
                    PumpEnd::Exited(exit_code) => {
                        terminal
                            .update(cx, |terminal, cx| terminal.external_exited(exit_code, cx))
                            .ok();
                        return;
                    }
                    PumpEnd::Released => return,
                    PumpEnd::Disconnected => {}
                }
                let Some(reattached) = attach(&backend, &terminal, true, cx).await else {
                    return;
                };
                output = reattached;
            }
        })
        .detach();
    }
}

async fn is_still_listed(backend: &Weak<HcBackend>, cx: &mut AsyncApp) -> bool {
    let Some(backend) = backend.upgrade() else {
        return false;
    };
    let Some(terminals) = cx.update(|cx| HcTerminals::try_global(cx)) else {
        return false;
    };
    let Ok(client) = HcTerminals::client(&terminals, cx).await else {
        return false;
    };
    find(&client, &backend.key)
        .await
        .log_err()
        .flatten()
        .is_some_and(|record| record.address == backend.address)
}

enum PumpEnd {
    Exited(Option<i32>),
    Disconnected,
    Released,
}

async fn pump(
    output: &mut UnboundedReceiver<StreamEvent>,
    backend: &Weak<HcBackend>,
    terminal: &WeakEntity<Terminal>,
    cx: &mut AsyncApp,
) -> PumpEnd {
    let mut end = None;
    while end.is_none() {
        let Some(first) = output.next().await else {
            return PumpEnd::Disconnected;
        };
        let mut bytes = Vec::new();
        let mut next = Some(first);
        while let Some(event) = next.take() {
            match event {
                StreamEvent::Output(chunk) => bytes.extend_from_slice(&chunk),
                // Only sent to observers, and this always attaches as a viewer.
                StreamEvent::Resized { .. } => {}
                StreamEvent::Closed { exit_code, .. } => end = Some(PumpEnd::Exited(exit_code)),
                StreamEvent::Disconnected => end = Some(PumpEnd::Disconnected),
            }
            if end.is_none() && bytes.len() < MAX_OUTPUT_PER_UPDATE {
                next = output.next().now_or_never().flatten();
            }
        }
        if !bytes.is_empty() {
            let shown = terminal.update(cx, |terminal, cx| {
                terminal.write_external_output(&bytes, cx);
            });
            let Some(backend) = backend.upgrade().filter(|_| shown.is_ok()) else {
                return PumpEnd::Released;
            };
            if let Link::Attached(stream) = &*backend.stream.lock() {
                stream.consumed(bytes.len());
            }
        }
        futures_yield().await;
    }
    end.unwrap_or(PumpEnd::Released)
}

/// Lets the main thread draw between chunks of a long output.
async fn futures_yield() {
    let mut yielded = false;
    futures::future::poll_fn(|cx| {
        if yielded {
            return std::task::Poll::Ready(());
        }
        yielded = true;
        cx.waker().wake_by_ref();
        std::task::Poll::Pending
    })
    .await
}

/// Attaches, retrying while `hc` is away (an update, a crash), since its programs
/// may outlive that. `None` once there is nothing left to show, or show it in.
async fn attach(
    backend: &Weak<HcBackend>,
    terminal: &WeakEntity<Terminal>,
    was_attached: bool,
    cx: &mut AsyncApp,
) -> Option<UnboundedReceiver<StreamEvent>> {
    if was_attached {
        backend.upgrade()?.detach();
        show_notice(terminal, "Lost the connection to hc. Reconnecting…", cx)?;
    }
    let mut delays = RECONNECT_DELAYS.into_iter();
    loop {
        match try_attach(&backend.upgrade()?, cx).await {
            Ok(Some(output)) => {
                if was_attached {
                    // The new stream repaints everything, history included.
                    terminal
                        .update(cx, |terminal, cx| {
                            terminal.write_external_output(b"\x1bc\x1b[3J", cx)
                        })
                        .ok()?;
                }
                return Some(output);
            }
            Ok(None) => {
                show_notice(terminal, "The program in this terminal has ended.", cx)?;
                return None;
            }
            Err(error) => log::warn!("could not attach to hc: {error:#}"),
        }
        let Some(seconds) = delays.next() else {
            show_notice(
                terminal,
                "hc did not answer. Reopen this terminal to try again.",
                cx,
            )?;
            return None;
        };
        cx.background_executor()
            .timer(Duration::from_secs(seconds))
            .await;
    }
}

/// `None` when `hc` answers but no longer has the program.
async fn try_attach(
    backend: &Arc<HcBackend>,
    cx: &mut AsyncApp,
) -> Result<Option<UnboundedReceiver<StreamEvent>>> {
    let terminals = cx
        .update(|cx| HcTerminals::try_global(cx))
        .context("hc terminals are not initialized")?;
    let client = HcTerminals::client(&terminals, cx).await?;
    match find(&client, &backend.key).await? {
        Some(record) if record.address == backend.address => backend.attach(client).await.map(Some),
        _ => Ok(None),
    }
}

fn show_notice(terminal: &WeakEntity<Terminal>, notice: &str, cx: &mut AsyncApp) -> Option<()> {
    let text = format!("\r\n\x1b[0;33m{notice}\x1b[0m\r\n");
    terminal
        .update(cx, |terminal, cx| {
            terminal.write_external_output(text.as_bytes(), cx)
        })
        .ok()
}
