use std::{future, sync::Arc, time::Duration};

use fs::FakeFs;
use gpui::TestAppContext;
use http_client::{AsyncBody, FakeHttpClient, HttpClient, Response};
use project::{AgentRegistryStore, RegistryAgent};
use serde_json::json;

use crate::init_test;

// INTENDO: begin. Refresh tests must request the list just as the registry page does.
use gpui::UpdateGlobal as _;
use settings::{Settings as _, SettingsStore};
use std::sync::atomic::{AtomicUsize, Ordering};

fn registry(ids: &[&str]) -> Vec<u8> {
    let agents = ids
        .iter()
        .map(|id| {
            json!({
                "id": id, "name": id, "version": "1", "description": "",
                "distribution": { "npx": { "package": id } }
            })
        })
        .collect::<Vec<_>>();
    serde_json::to_vec(&json!({"version": "1", "agents": agents})).unwrap()
}

async fn save_registry(fs: &FakeFs, ids: &[&str]) {
    fs.insert_tree(
        paths::external_agents_dir(),
        json!({
            "registry": {"registry.json": String::from_utf8(registry(ids)).unwrap()}
        }),
    )
    .await;
}

fn configure_agent(cx: &mut TestAppContext) {
    cx.update(|cx| {
        SettingsStore::update_global(cx, |store, cx| {
            store
                .set_user_settings(r#"{"agent_servers":{"wanted":{"type":"registry"}}}"#, cx)
                .unwrap();
        })
    });
}

fn counting_client(index: Vec<u8>) -> (Arc<dyn HttpClient>, Arc<AtomicUsize>) {
    let count = Arc::new(AtomicUsize::new(0));
    let client = FakeHttpClient::create({
        let count = count.clone();
        move |request| {
            count.fetch_add(1, Ordering::SeqCst);
            let body = match request.uri().path() {
                "/registry/v1/latest/registry.json" => index.clone(),
                path => panic!("unexpected request to {path}"),
            };
            async move {
                Ok(Response::builder()
                    .status(200)
                    .body(AsyncBody::from(body))?)
            }
        }
    });
    (client, count)
}

#[gpui::test]
async fn registry_start_reads_only_the_saved_list(cx: &mut TestAppContext) {
    init_test(cx);
    let fs = FakeFs::new(cx.executor());
    save_registry(&fs, &["saved"]).await;
    let (client, count) = counting_client(registry(&["new"]));
    let store = cx.update(|cx| AgentRegistryStore::init_global(cx, fs, client));
    cx.run_until_parked();
    assert_eq!(count.load(Ordering::SeqCst), 0);
    store.read_with(cx, |store, _| {
        assert!(store.agent(&"saved".into()).is_some())
    });
}

#[gpui::test]
fn registry_waits_for_a_page_when_nothing_is_saved(cx: &mut TestAppContext) {
    init_test(cx);
    let fs = FakeFs::new(cx.executor());
    let (client, count) = counting_client(registry(&["new"]));
    let store = cx.update(|cx| AgentRegistryStore::init_global(cx, fs, client));
    cx.run_until_parked();
    assert_eq!(count.load(Ordering::SeqCst), 0);
    store.update(cx, |store, cx| store.refresh(cx));
    cx.run_until_parked();
    assert_eq!(count.load(Ordering::SeqCst), 1);
    store.read_with(cx, |store, _| assert!(store.agent(&"new".into()).is_some()));
}

#[gpui::test]
async fn registry_uses_a_configured_agent_from_disk(cx: &mut TestAppContext) {
    init_test(cx);
    configure_agent(cx);
    let fs = FakeFs::new(cx.executor());
    save_registry(&fs, &["wanted"]).await;
    let (client, count) = counting_client(registry(&[]));
    cx.update(|cx| AgentRegistryStore::init_global(cx, fs.clone(), client));
    let project = project::Project::test(fs, [], cx).await;
    cx.run_until_parked();
    assert_eq!(count.load(Ordering::SeqCst), 0);
    project.read_with(cx, |project, cx| {
        let servers = project.agent_server_store().read(cx);
        assert!(servers.external_agents().any(|id| id.as_ref() == "wanted"));
    });
}

#[gpui::test]
async fn registry_fetches_a_missing_configured_agent(cx: &mut TestAppContext) {
    init_test(cx);
    configure_agent(cx);
    let fs = FakeFs::new(cx.executor());
    save_registry(&fs, &["other"]).await;
    let (client, count) = counting_client(registry(&["wanted"]));
    let store = cx.update(|cx| AgentRegistryStore::init_global(cx, fs, client));
    cx.run_until_parked();
    assert_eq!(count.load(Ordering::SeqCst), 1);
    store.read_with(cx, |store, _| {
        assert!(store.agent(&"wanted".into()).is_some())
    });
}

#[gpui::test(iterations = 20)]
async fn registry_a_late_cache_read_cannot_replace_an_empty_refresh(cx: &mut TestAppContext) {
    init_test(cx);
    let fs = FakeFs::new(cx.executor());
    save_registry(&fs, &["old"]).await;
    let (client, count) = counting_client(registry(&[]));
    let store = cx.update(|cx| AgentRegistryStore::init_global(cx, fs, client));
    store.update(cx, |store, cx| store.refresh(cx));
    cx.run_until_parked();
    assert_eq!(count.load(Ordering::SeqCst), 1);
    store.read_with(cx, |store, _| {
        assert_eq!(store.fetch_error(), None);
        assert!(store.agents().is_empty());
    });
}

#[gpui::test]
async fn registry_keeps_saved_entries_when_a_page_opens_offline(cx: &mut TestAppContext) {
    init_test(cx);
    let fs = FakeFs::new(cx.executor());
    save_registry(&fs, &["saved"]).await;
    let store = cx
        .update(|cx| AgentRegistryStore::init_global(cx, fs, FakeHttpClient::with_404_response()));
    store.update(cx, |store, cx| store.refresh(cx));
    cx.run_until_parked();
    store.read_with(cx, |store, _| {
        assert!(store.fetch_error().is_some());
        assert!(store.agent(&"saved".into()).is_some());
    });
}

#[gpui::test]
fn registry_stays_off_when_ai_is_disabled(cx: &mut TestAppContext) {
    init_test(cx);
    configure_agent(cx);
    cx.update(|cx| {
        project::DisableAiSettings::override_global(
            project::DisableAiSettings { disable_ai: true },
            cx,
        );
    });
    let fs = FakeFs::new(cx.executor());
    let (client, count) = counting_client(registry(&["wanted"]));
    let store = cx.update(|cx| AgentRegistryStore::init_global(cx, fs, client));
    store.update(cx, |store, cx| store.refresh(cx));
    cx.run_until_parked();
    assert_eq!(count.load(Ordering::SeqCst), 0);
}

#[gpui::test]
async fn registry_refresh_times_out_when_fetch_never_completes(cx: &mut TestAppContext) {
    init_test(cx);

    let fs = FakeFs::new(cx.executor());
    let http_client =
        FakeHttpClient::create(|_| future::pending::<anyhow::Result<Response<AsyncBody>>>())
            as Arc<dyn HttpClient>;

    let registry_store =
        cx.update(|cx| AgentRegistryStore::init_global(cx, fs.clone(), http_client));
    registry_store.update(cx, |store, cx| store.refresh(cx));
    cx.run_until_parked();

    cx.executor().advance_clock(Duration::from_secs(31));
    cx.run_until_parked();

    registry_store.update(cx, |store, _| {
        assert!(!store.is_fetching());
        assert!(
            store
                .fetch_error()
                .is_some_and(|error| error.contains("timed out after 30s")),
            "expected registry fetch timeout error, got {:?}",
            store.fetch_error()
        );
    });
}

#[gpui::test]
async fn registry_refresh_does_not_block_sequentially_on_hung_icon_downloads(
    cx: &mut TestAppContext,
) {
    init_test(cx);

    let fs = FakeFs::new(cx.executor());
    let http_client = FakeHttpClient::create(|request| async move {
        if request.uri().to_string().contains("registry.json") {
            Ok(Response::builder()
                .status(200)
                .body(AsyncBody::from(
                    serde_json::to_string(&json!({
                        "version": "1",
                        "agents": [
                            {
                                "id": "slow-icon-a",
                                "name": "Slow Icon A",
                                "version": "1.0.0",
                                "description": "An agent with a slow icon.",
                                "icon": "https://example.test/slow-icon-a.svg",
                                "distribution": {
                                    "npx": {
                                        "package": "slow-icon-a"
                                    }
                                }
                            },
                            {
                                "id": "slow-icon-b",
                                "name": "Slow Icon B",
                                "version": "1.0.0",
                                "description": "Another agent with a slow icon.",
                                "icon": "https://example.test/slow-icon-b.svg",
                                "distribution": {
                                    "npx": {
                                        "package": "slow-icon-b"
                                    }
                                }
                            },
                            {
                                "id": "slow-icon-c",
                                "name": "Slow Icon C",
                                "version": "1.0.0",
                                "description": "A third agent with a slow icon.",
                                "icon": "https://example.test/slow-icon-c.svg",
                                "distribution": {
                                    "npx": {
                                        "package": "slow-icon-c"
                                    }
                                }
                            }
                        ]
                    }))
                    .unwrap(),
                ))
                .unwrap())
        } else {
            future::pending::<anyhow::Result<Response<AsyncBody>>>().await
        }
    }) as Arc<dyn HttpClient>;

    let registry_store =
        cx.update(|cx| AgentRegistryStore::init_global(cx, fs.clone(), http_client));
    registry_store.update(cx, |store, cx| store.refresh(cx));
    cx.run_until_parked();

    cx.executor().advance_clock(Duration::from_secs(11));
    cx.run_until_parked();

    registry_store.update(cx, |store, _| {
        assert!(!store.is_fetching());
        assert_eq!(store.agents().len(), 3);
        assert_eq!(store.agents()[0].id().as_ref(), "slow-icon-a");
        assert_eq!(store.agents()[1].id().as_ref(), "slow-icon-b");
        assert_eq!(store.agents()[2].id().as_ref(), "slow-icon-c");
        assert_eq!(store.fetch_error(), None);
    });
}

#[gpui::test]
async fn registry_refresh_preserves_optional_binary_checksums(cx: &mut TestAppContext) {
    init_test(cx);

    let checksum = "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";
    let fs = FakeFs::new(cx.executor());
    let http_client = FakeHttpClient::create(move |_| async move {
        let body = serde_json::to_vec(&json!({
            "version": "1",
            "agents": [{
                "id": "binary-agent",
                "name": "Binary Agent",
                "version": "1.0.0",
                "description": "A binary agent.",
                "distribution": {
                    "binary": {
                        "darwin-aarch64": {
                            "archive": "https://example.test/agent.zip",
                            "sha256": checksum,
                            "cmd": "./agent"
                        },
                        "linux-x86_64": {
                            "archive": "https://example.test/agent.zip",
                            "cmd": "./agent"
                        }
                    }
                }
            }]
        }))?;
        Ok(Response::builder()
            .status(200)
            .body(AsyncBody::from(body))?)
    }) as Arc<dyn HttpClient>;

    let registry_store =
        cx.update(|cx| AgentRegistryStore::init_global(cx, fs.clone(), http_client));
    registry_store.update(cx, |store, cx| store.refresh(cx));
    cx.run_until_parked();

    registry_store.read_with(cx, |store, _| {
        let Some(RegistryAgent::Binary(agent)) = store.agents().first() else {
            panic!("expected a binary registry agent");
        };

        assert_eq!(
            agent
                .targets
                .get("darwin-aarch64")
                .and_then(|target| target.sha256.as_deref()),
            Some(checksum)
        );
        assert!(
            agent
                .targets
                .get("linux-x86_64")
                .is_some_and(|target| target.sha256.is_none())
        );
        assert_eq!(store.fetch_error(), None);
    });
}
// INTENDO: end
