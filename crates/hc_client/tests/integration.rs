#![cfg(unix)]

use futures::StreamExt as _;
use hc_client::{AttachOptions, HcClient, StreamEvent};
use serde_json::json;
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

struct IsolatedCore {
    root: PathBuf,
    session: String,
    hc_bin: PathBuf,
}

impl IsolatedCore {
    fn start() -> Self {
        static COUNTER: AtomicU32 = AtomicU32::new(0);
        let sequence = COUNTER.fetch_add(1, Ordering::Relaxed);
        let pid = std::process::id();
        let root = PathBuf::from(format!("/var/tmp/hcs-{pid}-{sequence}"));
        let _ = std::fs::remove_dir_all(&root);
        for subdir in ["run", "state", "config"] {
            std::fs::create_dir_all(root.join(subdir)).unwrap();
        }
        let session = format!("t{sequence}");
        let hc_bin = find_hc_binary();
        let core = Self {
            root,
            session,
            hc_bin,
        };
        let output = core.run_hc(&["server", "start"]);
        assert!(
            output.status.success(),
            "failed to start isolated hc core: stdout={} stderr={}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        let deadline = Instant::now() + Duration::from_secs(10);
        while !core.socket_path().exists() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(
            core.socket_path().exists(),
            "isolated core socket did not appear"
        );
        core
    }

    fn socket_path(&self) -> PathBuf {
        self.root
            .join("run")
            .join("herdr-core")
            .join(format!("{}.sock", self.session))
    }

    // Tests must invoke the real `hc` binary in an isolated session.
    #[allow(clippy::disallowed_methods)]
    fn command(&self) -> Command {
        let mut command = Command::new(&self.hc_bin);
        for (key, _) in std::env::vars_os() {
            if key.to_string_lossy().starts_with("HC_") {
                command.env_remove(key);
            }
        }
        command
            .env("HOME", &self.root)
            .env("SHELL", "/bin/sh")
            .env("HC_SESSION", &self.session)
            .env("XDG_RUNTIME_DIR", self.root.join("run"))
            .env("XDG_STATE_HOME", self.root.join("state"))
            .env("XDG_CONFIG_HOME", self.root.join("config"))
            .stdin(Stdio::null());
        command
    }

    // Tests must invoke the real `hc` binary in an isolated session.
    #[allow(clippy::disallowed_methods)]
    fn run_hc(&self, args: &[&str]) -> Output {
        self.command().args(args).output().unwrap()
    }
}

impl Drop for IsolatedCore {
    fn drop(&mut self) {
        let _ = self.run_hc(&["server", "stop"]);
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn find_hc_binary() -> PathBuf {
    if let Some(path_var) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path_var) {
            let candidate = dir.join("hc");
            if candidate.is_file() {
                return candidate;
            }
        }
    }
    if let Some(home) = std::env::var_os("HOME") {
        let candidate = PathBuf::from(home).join(".local/bin/hc");
        if candidate.is_file() {
            return candidate;
        }
    }
    PathBuf::from("hc")
}

async fn next_event_timeout(
    receiver: &mut futures::channel::mpsc::UnboundedReceiver<StreamEvent>,
    deadline: Instant,
) -> Option<StreamEvent> {
    if Instant::now() >= deadline {
        return None;
    }
    let next = receiver.next();
    futures::pin_mut!(next);
    let mut spins = 0u32;
    loop {
        match futures::poll!(&mut next) {
            std::task::Poll::Ready(event) => return event,
            std::task::Poll::Pending => {
                if Instant::now() >= deadline {
                    return None;
                }
                spins += 1;
                let sleep_ms = if spins < 20 { 2 } else { 10 };
                std::thread::sleep(Duration::from_millis(sleep_ms));
            }
        }
    }
}

#[test]
#[ignore]
fn run_attach_type_and_read_echo() {
    let core = IsolatedCore::start();
    let client = HcClient::connect(&core.socket_path()).unwrap();

    futures::executor::block_on(async {
        let started = client
            .call(
                "terminal.run",
                json!({"argv": ["/bin/sh"], "cwd": "/var/tmp"}),
            )
            .await
            .unwrap();
        let address = started["address"].as_str().unwrap().to_owned();

        let (stream, mut events) = client
            .attach(
                &address,
                AttachOptions {
                    cols: 80,
                    rows: 24,
                    history: 0,
                    resumed: false,
                },
            )
            .await
            .unwrap();

        // Split the token in the command so PTY echo cannot satisfy the assertion.
        stream.write(b"printf '%s_%s\\n' INTENDO_HC ECHO_OK\r".to_vec());

        let mut captured = Vec::new();
        let deadline = Instant::now() + Duration::from_secs(10);
        while Instant::now() < deadline {
            let Some(event) = next_event_timeout(&mut events, deadline).await else {
                break;
            };
            match event {
                StreamEvent::Output(bytes) => {
                    let count = bytes.len();
                    captured.extend_from_slice(&bytes);
                    stream.consumed(count);
                    if captured
                        .windows(b"INTENDO_HC_ECHO_OK".len())
                        .any(|window| window == b"INTENDO_HC_ECHO_OK")
                    {
                        return;
                    }
                }
                other => panic!("unexpected stream event: {other:?}"),
            }
        }
        panic!(
            "did not observe echo output; got {:?}",
            String::from_utf8_lossy(&captured)
        );
    });
}

#[test]
#[ignore]
fn drop_reconnect_attach_with_history_keeps_pid_and_output() {
    let core = IsolatedCore::start();
    let marker = b"INTENDO_HISTORY_MARKER_42";

    let (address, original_pid) = futures::executor::block_on(async {
        let client = HcClient::connect(&core.socket_path()).unwrap();
        let started = client
            .call(
                "terminal.run",
                json!({"argv": ["/bin/sh"], "cwd": "/var/tmp"}),
            )
            .await
            .unwrap();
        let address = started["address"].as_str().unwrap().to_owned();
        let original_pid = started["pid"].as_u64().unwrap();

        let (stream, mut events) = client
            .attach(
                &address,
                AttachOptions {
                    cols: 80,
                    rows: 24,
                    history: 0,
                    resumed: false,
                },
            )
            .await
            .unwrap();

        stream.write(b"printf '%s_%s\\n' INTENDO_HISTORY MARKER_42\r".to_vec());
        // Push enough lines so the marker scrolls into history before reattaching.
        stream.write(
            b"i=0; while [ $i -lt 40 ]; do printf 'LINE_%d\\n' $i; i=$((i+1)); done\r".to_vec(),
        );

        let mut captured = Vec::new();
        let deadline = Instant::now() + Duration::from_secs(10);
        let mut saw_marker = false;
        let mut saw_last_line = false;
        while Instant::now() < deadline && !(saw_marker && saw_last_line) {
            let Some(event) = next_event_timeout(&mut events, deadline).await else {
                break;
            };
            if let StreamEvent::Output(bytes) = event {
                let count = bytes.len();
                captured.extend_from_slice(&bytes);
                stream.consumed(count);
                saw_marker |= captured
                    .windows(marker.len())
                    .any(|window| window == marker);
                saw_last_line |= captured
                    .windows(b"LINE_39".len())
                    .any(|window| window == b"LINE_39");
            }
        }
        assert!(saw_marker, "marker not seen before disconnect");
        assert!(saw_last_line, "scroll lines not seen before disconnect");

        drop(stream);
        drop(client);
        (address, original_pid)
    });

    let client = HcClient::connect(&core.socket_path()).unwrap();
    futures::executor::block_on(async {
        let info = client
            .call("terminal.get", json!({"terminal": &address}))
            .await
            .unwrap();
        assert_eq!(info["pid"].as_u64(), Some(original_pid));

        let (stream, mut events) = client
            .attach(
                &address,
                AttachOptions {
                    cols: 80,
                    rows: 24,
                    history: 1000,
                    resumed: false,
                },
            )
            .await
            .unwrap();

        let mut repaint = Vec::new();
        let deadline = Instant::now() + Duration::from_secs(10);
        while Instant::now() < deadline {
            let Some(event) = next_event_timeout(&mut events, deadline).await else {
                break;
            };
            if let StreamEvent::Output(bytes) = event {
                let count = bytes.len();
                repaint.extend_from_slice(&bytes);
                stream.consumed(count);
                if repaint.windows(marker.len()).any(|window| window == marker) {
                    return;
                }
            }
        }
        panic!(
            "history repaint missing marker; got {:?}",
            String::from_utf8_lossy(&repaint)
        );
    });
}

#[test]
#[ignore]
fn twenty_megabytes_output_with_consumed_does_not_stall() {
    let core = IsolatedCore::start();
    let client = HcClient::connect(&core.socket_path()).unwrap();
    let sentinel = b"INTENDO_END_20MB_MARKER";

    futures::executor::block_on(async {
        let started = client
            .call(
                "terminal.run",
                json!({"argv": ["/bin/sh"], "cwd": "/var/tmp"}),
            )
            .await
            .unwrap();
        let address = started["address"].as_str().unwrap().to_owned();

        let (stream, mut events) = client
            .attach(
                &address,
                AttachOptions {
                    cols: 120,
                    rows: 40,
                    history: 0,
                    resumed: false,
                },
            )
            .await
            .unwrap();

        // Split the sentinel in the command so PTY echo cannot satisfy the assertion.
        stream.write(
            b"yes 0123456789abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789abcdef | head -c 20971520; printf '\\n%s%s\\n' INTENDO_END_ 20MB_MARKER\r"
                .to_vec(),
        );

        let mut total_bytes: usize = 0;
        let mut saw_sentinel = false;
        let mut saw_repaint = false;
        let mut tail = Vec::new();
        let deadline = Instant::now() + Duration::from_secs(60);

        while Instant::now() < deadline {
            let Some(event) = next_event_timeout(&mut events, deadline).await else {
                break;
            };
            match event {
                StreamEvent::Output(bytes) => {
                    let count = bytes.len();
                    total_bytes += count;
                    // herdr-core starts every recovery repaint with CAN (0x18).
                    if total_bytes > count && bytes.contains(&0x18) {
                        saw_repaint = true;
                    }
                    tail.extend_from_slice(&bytes);
                    if tail
                        .windows(sentinel.len())
                        .any(|window| window == sentinel)
                    {
                        saw_sentinel = true;
                    }
                    if tail.len() > 256 {
                        let drain_len = tail.len() - 256;
                        tail.drain(..drain_len);
                    }
                    stream.consumed(count);
                    if saw_sentinel {
                        break;
                    }
                }
                StreamEvent::Closed { .. } => break,
                StreamEvent::Resized { .. } => {}
                StreamEvent::Disconnected => panic!("stream disconnected during 20 MB output"),
            }
        }

        assert!(
            saw_sentinel,
            "did not observe end sentinel (total_bytes={total_bytes}, saw_repaint={saw_repaint})"
        );
        assert!(
            total_bytes >= 20 * 1024 * 1024 || saw_repaint,
            "expected either all 20 MiB or a repaint; total_bytes={total_bytes}, saw_repaint={saw_repaint}"
        );

        let status = client.call("server.status", json!({})).await.unwrap();
        assert!(status.get("pid").is_some());
    });
}
