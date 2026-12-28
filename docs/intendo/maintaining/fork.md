# What is ours in Zed's code

Read this before you change a file that is Zed's, and when you want to know what a part of the editor has to do with us.

## Names

Everything of ours is called Intendo, in the code too: the program is `intendo`, the
app's crate is `crates/intendo`, actions are `intendo::…`. `script/rename-from-zed` makes Zed's
names into ours; see [Upstream merges](./merging-zed.md#upstream-merges). "Zed" stays only where it means Zed or where somebody
else reads the name, and the script lists each such place with its reason (`KEEP`, `KEEP_IN`,
`KEEP_FILES`). Don't rename one of them by hand.

The same script leaves out what is only for Zed as a company (`DROPPED`), so no merge brings it back: its
workflows, manual and legal texts, the server of its collaboration, how it trains and compares models, and
how it makes and deploys releases. Together that was more than 110,000 lines and 168 packages of others. The app needs none
of it, also not for its tests. If a merge needs something from there after all, take it out of `DROPPED`.

Two things outside this repository are not Intendo's yet, and have to be before it is given to
others: the GitHub sign-in app of `intendo_sync` (`CLIENT_ID` in `github.rs`), and the release
that the remote server is downloaded from (`REMOTE_SERVER_RELEASE` in `intendo_update`).

## What we changed

The fork's own changes are small and additive:

| Area | Files |
| --- | --- |
| Live preview (the feature) | `crates/markdown_live_preview/` |
| Mermaid's `layered` layout, the stand-in for ELK, whose EPL-2.0 port a GPL build cannot ship . `test_mermaid_layered_layout_is_available` fails if a merge drops it | `crates/mermaid_render/Cargo.toml` (one feature) |
| LaTeX math rendering for live preview | `crates/math_render/` |
| PDF viewer (adopted from zed#51040) | `crates/pdf_viewer/` |
| Live Typst/LaTeX preview | `crates/typeset_preview/` |
| Read-only JSON Canvas viewer (`.canvas`; agents write the file, the view follows it) | `crates/json_canvas/`, `crates/intendo/src/main.rs` (`init` after `editor::init`, so it wins over the text editor) |
| Local graph: the notes linked to and from the active note, in a split that follows it (Document → Show Local Graph). Links are read from disk and resolved with live preview's `WikilinkTarget`, so a wikilink is drawn to the note that clicking it opens (markdown-link paths are matched as written, without the filesystem's case folding) | `crates/note_graph/`, `crates/markdown_live_preview/src/markdown_live_preview.rs` (`WikilinkTarget`), `crates/intendo/src/main.rs` (`init`) |
| Concealment + highlight hooks live preview needs | `crates/editor/src/display_map.rs`, `display_map/fold_map.rs`, `fold.rs`, `crates/editor/src/selections_collection.rs` |
| Native per-line typography and visual row geometry | `crates/editor/src/display_map.rs`, `crates/editor/src/display_map/wrap_map.rs`, `crates/editor/src/editor.rs`, `crates/editor/src/element.rs`, `crates/editor/src/element/header.rs` (sticky scroll keeps base typography), `crates/editor/src/scroll.rs`, `crates/editor/src/scroll/autoscroll.rs`, `crates/terminal_view/src/terminal_element.rs` |
| Inline code in its own font (`markdown_preview.code_font_family`) within a line of prose: the ranges under `HighlightKey::Font(family)` are drawn in that family, and soft wrap measures them in it. It lives in the editor because GPUI's `HighlightStyle` cannot name a font and GPUI is a separate repository (see [GPUI is a git dependency](./merging-zed.md#gpui-is-a-git-dependency)). `test_inline_code_is_drawn_and_wrapped_in_the_code_font` fails if a merge drops either half | `crates/editor/src/display_map.rs` (`HighlightKey::Font`, `chunk_text_style`, `refresh_wrap_font_highlight`), `display_map/custom_highlights.rs`, `display_map/fold_map.rs` and `display_map/wrap_map.rs`, `crates/editor/src/editor.rs`, `crates/editor/src/element.rs`, `crates/language/src/buffer.rs` (`Chunk::font_family`) |
| Native heading search reveal and Vim integration regressions | `crates/editor/src/editor.rs` (`selection_is_from_search`), `crates/vim/src/test.rs`, `crates/vim/src/test/native_markdown.rs`, `crates/vim/Cargo.toml` (test-only live-preview dependency) |
| Optional plain block quote geometry | `crates/markdown/src/markdown.rs` (style overrides preserve shared renderer defaults) |
| Editable preview navigation | `crates/editor/src/editor.rs` (`RowMotion`, `Addon::blocks_to_reveal_before`; the logic lives in the addon), `crates/vim/src/motion.rs`, `crates/vim/src/vim.rs` (Vim motions bypass editor actions) |
| Open Thread in Claude Code: hands a Claude Agent thread to `claude --resume <session-id>` in a terminal tab, with install guidance when the CLI is missing | `crates/agent_ui/src/intendo_open_in_claude_code.rs`, `crates/agent_ui/src/agent_panel.rs` (menu entry), `crates/agent_ui/src/agent_ui.rs` (module) |
| Markdown attachments: drag-and-drop and clipboard paste | `crates/editor/src/items.rs` |
| Project panel header (file/sort/refresh/collapse) and typeset preview menu entry | `crates/project_panel/src/project_panel.rs` |
| Built-in markdown-oxide language server | `crates/languages/src/markdown_oxide.rs`, `crates/languages/src/lib.rs` |
| Preview button for `.typ`/`.tex` | `crates/intendo/src/intendo/quick_action_bar/preview.rs` |
| Document menu (formatting, citations, export; see [Document menu](./writing.md#document-menu)) and File → Export; new Intendo items go in the fork-owned file, not `app_menus.rs` | `crates/intendo/src/intendo/app_menus/document_menu.rs`, `crates/intendo/src/intendo/app_menus.rs` (three tagged hunks) |
| Jupyter notebooks enabled by default (temporary; see [Jupyter notebooks](./writing.md#jupyter-notebooks-temporary-fork-delta)) | `crates/feature_flags/src/flags.rs`, `crates/repl/src/notebook/notebook_ui.rs`, `crates/repl/src/repl_editor.rs` |
| Notebook undo and redo for moving, inserting and deleting cells (see [Jupyter notebooks](./writing.md#jupyter-notebooks-temporary-fork-delta)) | `crates/repl/src/notebook/notebook_ui/cell_history.rs`, `crates/repl/src/notebook/notebook_ui.rs` (one tagged line in each of the five cell operations, the capture listeners in `render`, the field), `disk_sync.rs` (history cleared on reload), `assets/keymaps/default-*.json` (command-mode bindings) |
| Notebook markdown cells rendered by live preview, so they show math and the rest of what a note shows (see [Jupyter notebooks](./writing.md#jupyter-notebooks-temporary-fork-delta)) | `crates/repl/src/notebook/cell.rs`, `crates/repl/Cargo.toml`, `crates/markdown_live_preview/src/markdown_live_preview.rs` (`reveal_source_only_while_focused`) |
| Notebook cell list scrollbar, following the editor's `scrollbar.show` (see [Jupyter notebooks](./writing.md#jupyter-notebooks-temporary-fork-delta)) | `crates/repl/src/notebook/notebook_ui.rs` (`cell_list`, and `measure_all` in `new`) |
| In-app updates from GitHub releases, off until there is a release (see [Cutting a release](./shipping.md#cutting-a-release)) | `crates/intendo_update/`, `crates/auto_update/src/auto_update.rs` (`init`, `get_release_asset`, `release_notes_url`, the macOS and Linux installers), `crates/auto_update_ui/src/auto_update_ui.rs` (app name), `crates/release_channel/src/lib.rs` (`poll_for_updates`) |
| Files changed on disk while open: autosave looks at the file before writing, a notification offers Reload from Disk or Overwrite when there are unsaved edits, and notebooks follow their file (upstream's never noticed a change, and were dirty from the moment they opened, so closing one overwrote it) | `crates/intendo_disk_changes/`, `crates/editor/src/items.rs` (`save`), `crates/repl/src/notebook/notebook_ui/disk_sync.rs`, `crates/repl/src/notebook/notebook_ui.rs` (tagged hunks), `crates/repl/src/notebook/cell.rs` (`CodeCell::new`), `crates/repl/Cargo.toml` |
| Closing a file checks the disk and keeps edits made during a save. Save As asks before replacing another tab's edits and closes that tab only on success. Discarding a pinned draft removes one pin. | `crates/workspace/src/pane.rs`, `pane/saving.rs`, `pane/tests/closing.rs`, `crates/editor/src/items.rs` (shared disk check), `crates/project/src/buffer_store.rs` (Save As), `crates/fs/src/fs.rs` (pause a test write) |
| Editor mode's left column (Open, Project, Changes) and the title that says which file and symbol the caret is in. The column is a panel like any other, so the dock keeps its width and place. While the title shows the path and buttons of the focused pane, that pane's own toolbar leaves them out; the other splits keep theirs | `crates/intendo_editor_mode/`, `crates/intendo_modes/` (`TitleBarCenter`), `crates/title_bar/src/title_bar.rs` (one block in `render`), `crates/workspace/src/dock.rs` (`header`, `was_restored`), `pane.rs` (pinning a tab in the background), `toolbar.rs` (`set_items_in_title`), `crates/intendo/src/intendo.rs` (three calls), `quick_action_bar.rs` with `preview.rs` and `repl_menu.rs` (tab stops, and actions that go to the editor and not to what has the focus) |
| Connect Your Agents: gives the CLIs of the user Intendo's tools | `crates/agent_connect/`, `crates/intendo/src/main.rs` (`init`), `crates/intendo/src/intendo/app_menus.rs` (menu entry) |
| Open Recent File: the files opened lately in any window, with Clear Recent Files in the palette (adapted from Zeo). Its list is a database domain of its own, since Zed's `recent_navigation_history` is per workspace | `crates/intendo_recent_files/`, `crates/intendo/src/main.rs` (`init`), `crates/intendo/src/intendo/app_menus.rs` (menu entries) |
| Crash recovery: panic logging and quarantining the file blamed for a launch crash (see [Crash recovery](./shipping.md#crash-recovery)) | `crates/intendo_recovery/`, `crates/intendo/src/main.rs` (panic hook, init), `crates/editor/src/items.rs` (skip on restore), `crates/markdown_live_preview/src/markdown_live_preview.rs` (`register_editor`) |
| Auto sync with a git remote, SoloMD-style: commit, pull (merge) and push a few seconds after changes, pull every 5 minutes; opted into per repository with `intendo.autosync` in its `.git/config` (Document → Sync). Turn On always targets the opened folder; a plain folder is connected through GitHub's device flow (an OAuth app that is not Intendo's yet, client id in `github.rs`, no secret), which creates the private repository. Timings are the `auto_sync` settings (`sync_delay_seconds`, `pull_interval_minutes`), shown on the settings window's Intendo page, which is where a fork setting that needs UI goes | `crates/intendo_sync/` (`intendo_sync.rs`, `connect.rs`, `github.rs`), `crates/intendo/src/main.rs` (`init`), `crates/intendo/src/intendo/app_menus/document_menu.rs`, `crates/settings_ui/src/intendo_page.rs`, `crates/settings_ui/src/settings_ui.rs` and `page_data.rs` (one tagged line each) |
| Own config and data folders, separate from Zed's (`APP_NAME = "Intendo"`): Import from Zed, keychain credentials in shipped builds (see [Own folders](./shipping.md#own-folders)) | `crates/intendo_migration/`, `crates/paths/src/paths.rs` (`APP_NAME`), `crates/intendo/src/main.rs` (assert removed, one call), `crates/onboarding/src/basics_page.rs` and `Cargo.toml` (Zed import button) |
| Remote server provisioning on the dev channel (SSH/Docker/WSL remotes; see [Cutting a release](./shipping.md#cutting-a-release)) | `crates/auto_update/src/auto_update.rs` (`get_release_asset`), `crates/remote/src/transport/ssh.rs`, `docker.rs`, `wsl.rs` (`ensure_server_binary`) |
| Issue chooser (Bug, Crash, Feature request; labels, since a user-owned repo has no issue types). Zed's own are left out by `script/rename-from-zed` | `.github/ISSUE_TEMPLATE/config.yml`, `.github/ISSUE_TEMPLATE/intendo_*.yml` |
| Settings plumbing, including Zed's telemetry turned off by default (Intendo collects none of its own) | `crates/settings_content/`, `assets/settings/default.json` |
| AI mode: agents in Herdr (`hc`) terminals that outlive the window, led by a project manager whose plan the user approves. What owns what is in [architecture.md](../architecture.md). The `persistent_agents` setting turns it off; the hub and its tools exist on Unix only, as does the Herdr client. The tests in `crates/hc_terminal/tests/` need `hc` and are ignored: run them with `--ignored` | Ours: `crates/agent_*` except Zed's `agent`, `agent_servers`, `agent_settings`, `agent_skills` and `agent_ui`; `crates/hc_client/`, `crates/hc_terminal/`, `crates/plan_view/`, `crates/intendo_modes/`, `crates/agent_ui/src/agent_panel/herdr.rs` and `herdr/`, `crates/sidebar/src/herdr_agents.rs` and `herdr_agents/`, `crates/terminal/src/external.rs`, `crates/intendo/src/agent_visual_tests.rs`, `script/lib/herdr-core.sh`. Hunks in Zed's: `crates/agent_ui/src/agent_panel.rs`, `crates/agent_ui/src/conversation_view.rs`, `crates/project/src/terminals.rs`, `crates/sidebar/src/sidebar.rs`, `crates/title_bar/src/title_bar.rs`, `crates/editor/src/git.rs` and `editor.rs` (`ReviewHandler`: comments on lines go to `agent_review` and not into the editor's own list), `crates/project/src/git_store.rs` (`show_since`: change marks since the commit that a branch began at), `assets/keymaps/default-*.json` (`branch::CommentOnLines`), `crates/intendo/src/main.rs` (`init`), `script/bundle-mac` and `bundle-linux` (`intendo-agents` and Herdr ship beside the editor) |
| Scrolling left and right reaches programs that take mouse input, as buttons 66 and 67; Zed only reports up and down. `test_sideways_scrolling_is_reported` fails if a merge drops it | `crates/terminal/src/terminal.rs` (`scroll_sideways`), `crates/terminal/src/mappings/mouse.rs` (`sideways_scroll_report`) |
| Nothing sells or announces Zed's products: no sign-in button, plan or trial prompts, hosted models on offer, or announcement (Delta's is deleted, with its toast and illustration in `ui`). A merge that brings a new one back resolves by dropping it | `crates/title_bar/`, `crates/onboarding/`, `crates/language_models/`, `crates/edit_prediction/`, `crates/edit_prediction_ui/`, `crates/agent_ui/`, `assets/settings/default.json` |
| Branding, CLI name, release infrastructure | `crates/intendo/Cargo.toml` (bundle metadata), `crates/intendo/resources/app-icon-intendo*`, `crates/intendo/resources/windows/app-icon-intendo.ico`, `assets/images/intendo_logo.svg`, `crates/install_cli/src/install_cli_binary.rs`, `script/bundle-mac`, `script/bundle-windows.ps1`, `script/bundle-linux`, `.github/workflows/intendo-release.yml` |

`git diff --stat $(git merge-base zed-renamed main) main` is the authoritative list of what we
changed (`zed-renamed` is set up under [Upstream merges](./merging-zed.md#upstream-merges)).
When editing anything outside that set, assume you are modifying upstream code and keep
the diff minimal — every line added to a shared Zed file is a future merge conflict.

## Keeping the vendor surface small

When live preview needs the editor to behave differently, reach for these in order, and
stop at the first that works:

1. **Intercept from the addon.** `Editor::register_action` is upstream's own public API, and
   a listener registered through it runs *before* the editor's built-in handler; calling
   `cx.propagate()` passes the action on. Live preview already does this for `Paste`,
   `Backspace`, `Delete`, `Newline`, and the vertical motions (`MoveUp`, `MoveDown`,
   `SelectUp`, `SelectDown`). Zero vendor lines. `test_quote_arrow_navigation_uses_source_rows`
   fails if that ordering ever changes upstream.
2. **A hook, not the logic.** If no action exists to intercept (Vim's motions bypass editor
   actions entirely), add the smallest generic hook to the vendor file, a trait method with a
   default body plus a thin dispatcher, and keep the reasoning in the fork-owned crate.
   `RowMotion` / `Addon::blocks_to_reveal_before` in `editor.rs` is the model: the addon
   decides which blocks to reveal, the editor only removes them.
3. **Logic in a vendor file** only when neither works, in one contiguous block.

Prefer one contiguous `INTENDO: begin` ... `INTENDO: end` block over call sites sprinkled
through a function Zed edits often: every separate hunk is a separate conflict.

## `INTENDO:` markers

A `INTENDO:` comment marks a deliberate fork change in one of Zed's files and says why, so
that whoever resolves an upstream merge conflict there (Claude does these merges) knows the
lines are intentional and what they are for.

- A marker on its own covers **the next line or the next whole item** (a function, a struct,
  a match arm in braces). That is unambiguous and needs no end marker.
- When the change is **a run of lines inside a larger list that Zed owns** (dependencies in a
  `Cargo.toml`, the settings sections list, struct fields, struct-literal fields), bracket it:
  `// INTENDO: begin. <why>` ... `// INTENDO: end`. Without the end, nothing says where the
  fork's part stops and Zed's resumes.
- Do not tag a fix carried from an upstream PR; see [Contributing fixes upstream](./merging-zed.md#contributing-fixes-upstream).
- Markers are an aid, not the record. Many older hunks carry none, and adding one to every
  hunk would itself be conflict surface. The exact fork delta for any file is always
  `git diff $(git merge-base zed-renamed main) main -- <path>`; use it whenever a conflict
  region has no marker to explain it.
