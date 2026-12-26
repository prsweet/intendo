use super::bundled::{MACOS_BUNDLE_DIR, MACOS_BUNDLE_EXE};
use super::*;
use std::io::{BufRead as _, BufReader, Write as _};
use std::os::unix::net::UnixListener;

use tempfile::TempDir;

/// Below /var/tmp, as the path of a socket must be short.
fn temp_dir() -> TempDir {
    tempfile::Builder::new()
        .prefix("hcs-")
        .tempdir_in("/var/tmp")
        .unwrap()
}

fn write_executable(path: &Path, body: &str) {
    use std::os::unix::fs::PermissionsExt as _;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).unwrap();
    }
    std::fs::write(path, body).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

#[test]
fn discover_bundled_recognizes_packaged_layouts_and_skips_dev_builds() {
    let dir = temp_dir();

    let dev_exe = dir.path().join("target/debug/intendo");
    write_executable(&dev_exe, "#!/bin/sh\n");
    assert!(bundled::discover_from(&dev_exe).is_none());

    let linux_exe = dir.path().join("intendo.app/libexec/intendo-editor");
    let linux_herdr = dir.path().join("intendo.app/libexec/herdr/herdr-core");
    write_executable(&linux_exe, "#!/bin/sh\n");
    write_executable(&linux_herdr, "#!/bin/sh\n");
    std::fs::write(
        dir.path().join("intendo.app/libexec/herdr/VERSION"),
        "0.1.23\n",
    )
    .unwrap();
    let found = bundled::discover_from(&linux_exe).expect("linux bundled layout");
    assert_eq!(found.version, "0.1.23");
    assert_eq!(found.kind, BundledKind::Binary);
    assert_eq!(found.source, linux_herdr);

    std::fs::write(
        dir.path().join("intendo.app/libexec/herdr/VERSION"),
        "../bad\n",
    )
    .unwrap();
    assert!(bundled::discover_from(&linux_exe).is_none());

    #[cfg(target_os = "macos")]
    {
        let mac_exe = dir.path().join("Intendo.app/Contents/MacOS/intendo");
        let mac_bundle_exe = dir
            .path()
            .join("Intendo.app/Contents/Helpers/Herdr Core.app/Contents/MacOS/herdr-core");
        write_executable(&mac_exe, "#!/bin/sh\n");
        write_executable(&mac_bundle_exe, "#!/bin/sh\n");
        let resources = dir.path().join("Intendo.app/Contents/Resources/herdr");
        std::fs::create_dir_all(&resources).unwrap();
        std::fs::write(resources.join("VERSION"), "0.1.23\n").unwrap();
        let found = bundled::discover_from(&mac_exe).expect("macOS bundled layout");
        assert_eq!(found.version, "0.1.23");
        assert_eq!(found.kind, BundledKind::MacOsBundle);
        assert_eq!(
            found.source,
            dir.path()
                .join("Intendo.app/Contents/Helpers/Herdr Core.app")
        );
    }
}

#[test]
fn installed_lookup_prefers_herdr_core_and_skips_non_executable_files() {
    let dir = temp_dir();
    let first = dir.path().join("first");
    let second = dir.path().join("second");
    std::fs::create_dir_all(&first).unwrap();
    std::fs::create_dir_all(&second).unwrap();

    std::fs::write(first.join("herdr-core"), "not executable").unwrap();
    let hc_in_first = first.join("hc");
    write_executable(&hc_in_first, "#!/bin/sh\n");
    assert_eq!(
        find_installed_program(&[first.clone(), second.clone()]),
        Some(hc_in_first)
    );

    let core_in_second = second.join("herdr-core");
    write_executable(&core_in_second, "#!/bin/sh\n");
    assert_eq!(
        find_installed_program(&[first, second]),
        Some(core_in_second)
    );
}

#[test]
fn staging_is_all_or_nothing_and_copies_notices() {
    let dir = temp_dir();
    let data_dir = dir.path().join("data");
    let source_dir = dir.path().join("source");
    let source_exe = source_dir.join("herdr-core");
    write_executable(&source_exe, "#!/bin/sh\necho bundled\n");
    std::fs::write(source_dir.join("LICENSE"), "MIT").unwrap();
    std::fs::write(source_dir.join("THIRD-PARTY-NOTICES"), "notices").unwrap();

    let bundled = BundledHerdr {
        version: "0.1.23".to_owned(),
        source: source_exe,
        notices_dir: Some(source_dir.clone()),
        kind: BundledKind::Binary,
    };
    let staged = futures::executor::block_on(bundled::stage(&bundled, &data_dir)).unwrap();
    assert_eq!(staged, data_dir.join("herdr/0.1.23/herdr-core"));
    assert_eq!(
        std::fs::read_to_string(data_dir.join("herdr/0.1.23/LICENSE")).unwrap(),
        "MIT"
    );
    assert_eq!(
        std::fs::read_to_string(data_dir.join("herdr/0.1.23/THIRD-PARTY-NOTICES")).unwrap(),
        "notices"
    );

    // Once staged, missing source is ignored because the complete copy is reused.
    let missing = BundledHerdr {
        version: "0.1.23".to_owned(),
        source: source_dir.join("gone"),
        notices_dir: None,
        kind: BundledKind::Binary,
    };
    assert_eq!(
        futures::executor::block_on(bundled::stage(&missing, &data_dir)).unwrap(),
        staged
    );

    // A failed copy leaves neither the target version folder nor any staging folder.
    let broken = BundledHerdr {
        version: "0.1.24".to_owned(),
        source: source_dir.join("gone"),
        notices_dir: None,
        kind: BundledKind::Binary,
    };
    assert!(futures::executor::block_on(bundled::stage(&broken, &data_dir)).is_err());
    assert!(!data_dir.join("herdr/0.1.24").exists());
    let entries = std::fs::read_dir(data_dir.join("herdr"))
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect::<Vec<_>>();
    assert_eq!(entries, vec!["0.1.23"]);

    let traversal = BundledHerdr {
        version: "../oops".to_owned(),
        source: source_dir.join("gone"),
        notices_dir: None,
        kind: BundledKind::Binary,
    };
    assert!(futures::executor::block_on(bundled::stage(&traversal, &data_dir)).is_err());
}

#[cfg(target_os = "macos")]
#[test]
fn staging_macos_bundle_preserves_signature() {
    let dir = temp_dir();
    let app = dir.path().join("Herdr Core.app");
    let executable = app.join(MACOS_BUNDLE_EXE);
    std::fs::create_dir_all(executable.parent().unwrap()).unwrap();
    std::fs::copy("/usr/bin/true", &executable).unwrap();
    std::fs::write(
        app.join("Contents/Info.plist"),
        r#"<?xml version="1.0" encoding="UTF-8"?><plist version="1.0"><dict><key>CFBundleIdentifier</key><string>dev.herdr.core</string><key>CFBundleExecutable</key><string>herdr-core</string><key>CFBundlePackageType</key><string>APPL</string><key>CFBundleShortVersionString</key><string>0.1.23</string></dict></plist>"#,
    )
    .unwrap();
    let sign = futures::executor::block_on(
        util::command::new_command("/usr/bin/codesign")
            .args(["--force", "--sign", "-"])
            .arg(&app)
            .output(),
    )
    .unwrap();
    assert!(
        sign.status.success(),
        "{}",
        String::from_utf8_lossy(&sign.stderr)
    );
    let before = futures::executor::block_on(
        util::command::new_command("/usr/bin/codesign")
            .args(["-dv", "--verbose=4"])
            .arg(&app)
            .output(),
    )
    .unwrap();
    let before_hash = String::from_utf8_lossy(&before.stderr)
        .lines()
        .find(|line| line.starts_with("CDHash="))
        .unwrap()
        .to_owned();

    let data_dir = dir.path().join("data");
    let bundled = BundledHerdr {
        version: "0.1.23".to_owned(),
        source: app,
        notices_dir: None,
        kind: BundledKind::MacOsBundle,
    };
    let staged_exe = futures::executor::block_on(bundled::stage(&bundled, &data_dir)).unwrap();
    let staged_app = data_dir.join("herdr/0.1.23").join(MACOS_BUNDLE_DIR);
    assert_eq!(staged_exe, staged_app.join(MACOS_BUNDLE_EXE));

    let verify = futures::executor::block_on(
        util::command::new_command("/usr/bin/codesign")
            .args(["--verify", "--deep", "--strict"])
            .arg(&staged_app)
            .output(),
    )
    .unwrap();
    assert!(
        verify.status.success(),
        "{}",
        String::from_utf8_lossy(&verify.stderr)
    );
    let after = futures::executor::block_on(
        util::command::new_command("/usr/bin/codesign")
            .args(["-dv", "--verbose=4"])
            .arg(&staged_app)
            .output(),
    )
    .unwrap();
    let after_hash = String::from_utf8_lossy(&after.stderr)
        .lines()
        .find(|line| line.starts_with("CDHash="))
        .unwrap()
        .to_owned();
    assert_eq!(before_hash, after_hash);
}

#[test]
fn start_prefers_installed_then_bundled_and_fails_in_dev_build() {
    let dir = temp_dir();
    let log_file = dir.path().join("starts.log");
    let installed_dir = dir.path().join("installed");
    let installed_hc = installed_dir.join("hc");
    write_executable(
        &installed_hc,
        &format!(
            "#!/bin/sh\necho \"installed:$0:$*:$HC_SOCKET\" >> '{}'\n",
            log_file.display()
        ),
    );
    let bundled_dir = dir.path().join("bundled");
    let bundled_exe = bundled_dir.join("herdr-core");
    write_executable(
        &bundled_exe,
        &format!(
            "#!/bin/sh\necho \"bundled:$0:$*:$HC_SOCKET\" >> '{}'\n",
            log_file.display()
        ),
    );
    let bundled = BundledHerdr {
        version: "0.1.23".to_owned(),
        source: bundled_exe,
        notices_dir: Some(bundled_dir),
        kind: BundledKind::Binary,
    };
    let data_dir = dir.path().join("data");
    let socket = dir.path().join("hc.sock");

    let sources_with_both = ServerSources {
        data_dir: data_dir.clone(),
        bundled: Some(bundled.clone()),
        search_dirs: vec![installed_dir],
        explicit_socket: true,
    };
    futures::executor::block_on(start_server(sources_with_both, Some(socket.clone()))).unwrap();

    let sources_bundled_only = ServerSources {
        data_dir: data_dir.clone(),
        bundled: Some(bundled),
        search_dirs: vec![dir.path().join("empty")],
        explicit_socket: true,
    };
    futures::executor::block_on(start_server(sources_bundled_only, Some(socket.clone()))).unwrap();

    let log = std::fs::read_to_string(&log_file).unwrap();
    let lines = log.lines().collect::<Vec<_>>();
    assert_eq!(lines.len(), 2);
    assert_eq!(
        lines[0],
        format!(
            "installed:{}:server start:{}",
            installed_hc.display(),
            socket.display()
        )
    );
    assert_eq!(
        lines[1],
        format!(
            "bundled:{}:server start:{}",
            data_dir.join("herdr/0.1.23/herdr-core").display(),
            socket.display()
        )
    );

    let dev_sources = ServerSources {
        data_dir,
        bundled: None,
        search_dirs: vec![dir.path().join("empty")],
        explicit_socket: true,
    };
    assert!(futures::executor::block_on(start_server(dev_sources, Some(socket))).is_err());
}

#[test]
fn compatibility_check_reports_missing_capabilities_and_upgrade_eligibility() {
    let dir = temp_dir();
    let listener = UnixListener::bind(dir.path().join("old.sock")).unwrap();
    let server = std::thread::spawn(move || {
        let (stream, _) = listener.accept().unwrap();
        let mut writer = stream.try_clone().unwrap();
        let mut reader = BufReader::new(stream);
        let mut line = String::new();
        reader.read_line(&mut line).unwrap();
        writeln!(
            writer,
            r#"{{"jsonrpc":"2.0","id":0,"result":{{"framed":true,"version":"0.1.2","features":["framed","attach","events"],"methods":["hello","terminal.run","terminal.list","terminal.attach","events.subscribe","terminal.send","terminal.read","terminal.kill","terminal.label","terminal.interrupt","terminal.put","server.restart"]}}}}"#
        )
        .unwrap();
    });

    let client = HcClient::connect(&dir.path().join("old.sock")).unwrap();
    let bundled = BundledHerdr {
        version: "0.1.23".to_owned(),
        source: PathBuf::from("/unused"),
        notices_dir: None,
        kind: BundledKind::Binary,
    };
    let outdated = check_compatibility(&client, Some(&bundled)).expect("must detect old server");
    assert_eq!(outdated.installed_version.as_deref(), Some("0.1.2"));
    assert_eq!(outdated.bundled_version.as_deref(), Some("0.1.23"));
    assert_eq!(outdated.missing, vec!["status", "terminal.keep"]);
    assert!(outdated.can_upgrade);

    let dev_outdated = check_compatibility(&client, None).expect("dev build still warns");
    assert!(!dev_outdated.can_upgrade);

    drop(client);
    server.join().unwrap();
}

#[test]
fn switch_to_bundled_restarts_old_server_and_starts_staged_copy() {
    let dir = temp_dir();
    let socket = dir.path().join("hc.sock");
    let log_file = dir.path().join("events.log");
    let listener = UnixListener::bind(&socket).unwrap();
    let server_log = log_file.clone();
    let server = std::thread::spawn(move || {
        let (stream, _) = listener.accept().unwrap();
        let mut writer = stream.try_clone().unwrap();
        let mut reader = BufReader::new(stream);
        let mut line = String::new();
        reader.read_line(&mut line).unwrap();
        let request: serde_json::Value = serde_json::from_str(&line).unwrap();
        assert_eq!(request["method"], "server.restart");
        let mut file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&server_log)
            .unwrap();
        writeln!(file, "restarted").unwrap();
        writeln!(
            writer,
            r#"{{"jsonrpc":"2.0","id":1,"result":{{"stopped":true}}}}"#
        )
        .unwrap();
    });

    let bundled_dir = dir.path().join("bundled");
    let bundled_exe = bundled_dir.join("herdr-core");
    write_executable(
        &bundled_exe,
        &format!(
            "#!/bin/sh\necho \"started:$0:$*\" >> '{}'\n",
            log_file.display()
        ),
    );
    let data_dir = dir.path().join("data");
    let sources = ServerSources {
        data_dir: data_dir.clone(),
        bundled: Some(BundledHerdr {
            version: "0.1.23".to_owned(),
            source: bundled_exe,
            notices_dir: Some(bundled_dir),
            kind: BundledKind::Binary,
        }),
        search_dirs: Vec::new(),
        explicit_socket: true,
    };

    futures::executor::block_on(switch_to_bundled_server(sources, socket)).unwrap();
    server.join().unwrap();

    let log = std::fs::read_to_string(&log_file).unwrap();
    assert_eq!(
        log.lines().collect::<Vec<_>>(),
        vec![
            "restarted",
            &format!(
                "started:{}:server start",
                data_dir.join("herdr/0.1.23/herdr-core").display()
            )
        ]
    );
}
