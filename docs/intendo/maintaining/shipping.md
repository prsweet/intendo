# Settings, releases and folders

What a build that others use needs.

## Adding a setting

The chain is spread across crates and the compiler only catches part of it:

1. `crates/settings_content/src/settings_content.rs` — the `*SettingsContent` struct and its
   field on `SettingsContent`.
2. A `Settings` impl in the consuming crate (e.g. `MarkdownLivePreviewSettings`), reading
   from that content with defaults applied.
3. `crates/settings/src/vscode_import.rs` — constructs the content struct exhaustively, so a
   missing field is a compile error here.
4. `assets/settings/default.json` — the default value plus its user-facing comment.
5. `crates/settings_ui/src/page_data.rs` if it should appear in the settings UI.

## Cutting a release

**There is no release yet**: `RELEASE_REPOSITORY` in `intendo_update` is `None`, so the app
asks for no updates. Set it, and the app's own repository, before the first one.

Intendo ships on the **dev** release channel, which is what makes
`[package.metadata.bundle]` — the block carrying Intendo's branding — the one
`script/bundle-mac` selects, and what tells the updater to use `intendo_update`. Do not
switch the channel casually: the other channels' metadata and release server are Zed's.

To release:

1. Bump `INTENDO_VERSION` in `crates/intendo_update/src/intendo_update.rs`.
2. Tag `intendo-v<that same version>` and push the tag.

The two must agree: `INTENDO_VERSION` is what a running build compares against the
newest GitHub release, so a tag ahead of the constant ships a build that never
learns it is out of date. The `check-version` job in
`.github/workflows/intendo-release.yml` fails the release early rather than letting
that happen. The same constant is the version that `--version`, Finder and the Windows
installer show.

**Intendo's version is not the `version` in `crates/intendo/Cargo.toml`.** That one is
upstream Zed's own, which upstream bumps on its own cadence and every merge brings along —
it tracks the Zed base this fork is built on. `INTENDO_VERSION` lives in a fork-owned file
precisely so no merge can move it.

**Remote development still uses an earlier server.** A shipped build copies the server that
`REMOTE_SERVER_RELEASE` names onto an SSH host; its files are called
`zed-remote-server-<os>-<arch>`, it reads `.zed/` there, not `.intendo/`, and the client
keeps the names it knows (`ZED_GENERATE_MINIDUMPS`, two protocol fields, the DAP proxy
marker). The workflow already publishes `intendo-remote-server-<os>-<arch>`. With the first
release, point `remote_server_download_url` at it with that name, and remove those entries
from `script/rename-from-zed`. Client and server must come from the same commit, so never
replace a release's assets by hand. The `INTENDO:` hunks in `ensure_server_binary` (SSH,
Docker, WSL) and `AutoUpdater::get_release_asset` treat `dev` like a release; a locally
bundled build asks for a release that may not exist, so try remoting from a debug build,
which compiles the server from source.

**In-app updates**, once there is a release: `auto_update` downloads, installs and restarts.
On the dev channel it takes its running version from `INTENDO_VERSION`, resolves the
`intendo` asset through `intendo_update::latest_app_release` (the DMG, installer `.exe` or
tarball of the newest `intendo-v*` release) and opens that release's page as the release
notes. `ReleaseChannel::poll_for_updates` is false for dev and has to be turned on again,
only for builds with `INTENDO_BUNDLE` set, so that a `cargo run` build never copies a release
over its target dir. The DMG mounts at an explicit `-mountpoint` because `bundle-mac` names
the volume Intendo, and the Linux tarball's folder is `intendo.app`. The macOS install rsyncs
over the running bundle with no rollback; the DMGs are Developer ID signed and notarized.

**Single instance.** Upstream skips the single-instance check on the Dev channel, so a
shipped Intendo on Windows and Linux would open a second process for every file opened from
the desktop. The `INTENDO:` hunk in `crates/intendo/src/main.rs` runs it when
`INTENDO_BUNDLE` is set, except on macOS, where Launch Services already routes opens and a
test bundle must be able to run beside the installed app. The Windows installer's Dev
`$appMutex` in `script/bundle-windows.ps1` is the runtime name,
`Intendo-Editor-Dev-Instance-Mutex`. Upstream's names for the other channels do not match
their runtime names, so do not copy theirs back in a merge.

## The icon of the app

`crates/intendo/resources/AppIcon.icon` is the original. Open it with Apple's Icon Composer. After a change:

1. Compile it to `AppIcon.car`, with the command in `script/bundle-mac`. macOS 26 and later draw the icon from that.
2. Export the macOS picture in 1024 pt @2x. Scale it to 824 pixels in the middle of an empty 1024 pixel picture: that is
   `app-icon-intendo@2x.png`. Make `app-icon-intendo.png` (512) and `windows/app-icon-intendo.ico` (16, 32, 48, 256) the same way.

Don't leave exports in `assets/images`: everything in there becomes part of the program.

## Crash recovery

The dev channel installs no crash handler (`should_install_crash_handler` is false), so
upstream's fallback prints a panic to stderr and exits. A Dock launch has no stderr, and
session restore then reopens whatever caused the panic, which is how one bad file turned
into an app that quit a fraction of a second after every launch. `intendo_recovery`
replaces that fallback. It remembers the latest pane activation in memory. Only the panic
hook writes it to `intendo-recovery.json` in the data directory, then logs the panic and
backtrace in `Intendo.log` (`~/Library/Logs/Intendo/` on macOS). The next launch consumes the
record. A panic within 30 seconds of that activation blames the file. On the next launch a
blamed file opens with live preview off (strike one); after two consecutive crashing
launches it is left out of session restore (strike two). A launch that ends without a panic
clears all strikes. The suspect is recorded from a `Pane` observer, which subscribes ahead
of the workspace's own pane handler; that order is load-bearing, because the status bar
reads the newly active editor's display map inside that handler, which is exactly where
a layout panic fires. To reproduce a Dock-style crash and see the log line, run a
source build with `INTENDO_RELEASE_CHANNEL=nightly` beside the installed app.

## Own folders

`paths::APP_NAME` is "Intendo", so settings live in `~/.config/intendo`, data in
`~/Library/Application Support/Intendo` (XDG `intendo` on Linux,
`%APPDATA%`/`%LOCALAPPDATA%\Intendo` on Windows), and the log in
`~/Library/Logs/Intendo/Intendo.log`. Agents, memory, teams and notes are in `~/.intendo`
(`agent_files`). A project's settings, tasks and debug files are in `.intendo/`; `.zed/` is
not read, but an agent may not write either without asking
(`paths::protected_settings_folder_names`). On SSH hosts the folder is `~/.intendo_server`.

Zed's folders are never modified. Its settings come in through the welcome page's **Zed**
import button (`intendo_migration`).

Shipped builds (dev channel with `INTENDO_BUNDLE`) replace the dev-only plain-text
`development_credentials` provider with the keychain, moving the file's entries in at
startup. Keychain items are named `intendo:<url>` so they never collide with Zed's, which
also spares macOS permission prompts. A `cargo run` build keeps the file provider.

Intendo registers the `intendo://` URL scheme, not `zed://`, so links on the web keep
opening Zed (`crates/intendo/Cargo.toml` bundle metadata, `script/bundle-linux`,
`intendo.iss` via `bundle-windows.ps1`, and `cli: register intendo scheme`). `OpenListener`
rewrites an incoming `intendo://` to `zed://`, so every upstream handler applies unchanged.
A `zed://` link clicked in a note stays in Intendo, but other in-app links that go through
`cx.open_url` (terminal, plain markdown) reach whichever app owns `zed://`.
