use std::cell::RefCell;
use std::fs;
use std::io::{BufRead as _, BufReader, ErrorKind, Write as _};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::time::{Duration, SystemTime};

use agent_hub_client::{Call, ClientKind, DecidePlan, Hello, Welcome};
use anyhow::{Context as _, Result, ensure};
use serde_json::{Value, json};

use super::{Editor, LIMIT, ManagerWindow, World};
use crate::mcp_client::PROGRAM;

#[derive(Clone, Copy)]
pub enum Version<'a> {
    Six(&'a Path),
    Current,
}

impl World {
    pub fn installed(version: Version<'_>) -> Self {
        let mut world = Self::prepare(ManagerWindow::Off);
        world.install(version);
        world
    }

    pub fn install(&mut self, version: Version<'_>) {
        let (source, day) = match version {
            Version::Six(path) => (path, 20_000),
            Version::Current => (Path::new(PROGRAM), 20_001),
        };
        let program = self.flag("intendo-agents");
        let next = self.flag("next");
        fs::copy(source, &next).expect("copy the program");
        // A file that was just written could still be incomplete, so the helpers ignore it.
        let built = SystemTime::UNIX_EPOCH + Duration::from_secs(day * 86_400);
        fs::File::options()
            .write(true)
            .open(&next)
            .unwrap()
            .set_modified(built)
            .unwrap();
        self.client = None;
        self.events = None;
        fs::rename(next, &program).expect("replace only the test's copy");

        let socket = self.core.hub().socket();
        if let Some(mut previous) = self.hub.take() {
            let mut leaving = false;
            self.wait("the previous hub makes room", |_| {
                if let Some(status) = previous.try_wait().unwrap() {
                    assert!(status.success(), "previous hub ended with {status}");
                    return Some(());
                }
                // The hub notices its replacement when a new client introduces itself.
                if !leaving && let Some(editor) = Six::connect(&socket) {
                    match editor.hello() {
                        Ok(welcome) => leaving = welcome.restarting,
                        Err(error) => {
                            eprintln!("The previous program closed during hello: {error:#}")
                        }
                    }
                }
                None
            });
        }

        match version {
            Version::Current => self.start_current(&program),
            Version::Six(_) => {
                self.hub = Some(self.spawn_hub(&program));
                let editor = self.wait("version 6 accepts an editor", |world| {
                    let editor = Six::connect(&socket)?;
                    let welcome = editor.hello().unwrap_or_else(|error| {
                        panic!(
                            "version 6 could not open the project: {error:#}\n{}",
                            world.report()
                        )
                    });
                    assert_eq!(welcome.protocol, 6, "expected the version 6 program");
                    assert!(!welcome.restarting);
                    Some(editor)
                });
                self.client = Some(Editor::Six(editor));
                self.watch();
            }
        }
    }
}

// HubClient would ask version 6 to exit at hello. This editor takes a fresh snapshot
// on each wait, so notifications between the request and its reply can be skipped.
pub(super) struct Six(RefCell<BufReader<UnixStream>>);

impl Six {
    fn connect(socket: &Path) -> Option<Self> {
        let stream = match UnixStream::connect(socket) {
            Ok(stream) => stream,
            Err(error)
                if matches!(
                    error.kind(),
                    ErrorKind::NotFound | ErrorKind::ConnectionRefused
                ) =>
            {
                return None;
            }
            Err(error) => panic!("connecting to {}: {error}", socket.display()),
        };
        stream.set_read_timeout(Some(LIMIT)).unwrap();
        stream.set_write_timeout(Some(LIMIT)).unwrap();
        Some(Self(RefCell::new(BufReader::new(stream))))
    }

    fn hello(&self) -> Result<Welcome> {
        self.call(Hello {
            protocol: 6,
            client: ClientKind::Editor,
        })
    }

    pub(super) fn call<C: Call>(&self, call: C) -> Result<C::Reply> {
        let mut params = serde_json::to_value(call)?;
        if C::METHOD == DecidePlan::METHOD {
            params
                .as_object_mut()
                .context("reading the decision")?
                .remove("about");
        }
        let request = json!({"jsonrpc":"2.0", "method":C::METHOD, "params":params, "id":1});
        let mut stream = self.0.borrow_mut();
        writeln!(stream.get_mut(), "{request}")?;
        let mut line = String::new();
        loop {
            line.clear();
            ensure!(
                stream.read_line(&mut line)? > 0,
                "version 6 closed during {}",
                C::METHOD
            );
            let message: Value = serde_json::from_str(&line)?;
            if message["id"] == 1 {
                ensure!(
                    message.get("error").is_none(),
                    "{}: {}",
                    C::METHOD,
                    message["error"]
                );
                return serde_json::from_value(message["result"].clone())
                    .with_context(|| format!("reading {} from version 6", C::METHOD));
            }
        }
    }
}
