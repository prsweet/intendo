# Merging Zed, and fixing it

Read this before you merge Zed or carry a fix for one of its bugs. `/sync-upstream` walks through a merge.

## Upstream merges

Merge weekly. Zed lands roughly 15 commits a day, and conflict pain grows faster than
linearly with drift: reconciling three separate refactors of the same function at once is
far worse than three merges of one refactor each. Treat a month as the hard ceiling.

### Zed's tree gets our names first

We never merge Zed's commits straight in: nearly every file would conflict. The branch
`zed-renamed` holds Zed's tree after `script/rename-from-zed`, and that branch is what we
merge. Its last commit is the merge base, so a merge sees only what Zed changed.

Once per clone:

```sh
git remote add upstream https://github.com/zed-industries/zed.git
git fetch upstream
git config merge.ours.driver true                  # for README.md
```

Once, to make the branch, if it does not exist yet. Intendo's history starts with a commit of
its own, so git does not know which Zed it came from: that is `ea378e1a69fa` of 2026-12-19, by
way of Suzuri 0.9.0 (`be7fdda`). Start from there, and record it in `main` without changing
`main`'s files:

```sh
git branch zed-renamed ea378e1a69fad0984c8507b5dfa1f3e126348d6c
git worktree add ../intendo-renamed zed-renamed
cd ../intendo-renamed
"$OLDPWD/script/rename-from-zed" . > ../renamed.log
git add -A && git commit -m "Zed, renamed"
cd "$OLDPWD"
git merge -s ours --allow-unrelated-histories zed-renamed -m "Record the renamed Zed base"
git push origin zed-renamed
```

Every merge:

```sh
git fetch upstream
git checkout -b merge-upstream-YYYY-MM-DD          # never straight onto main
cd ../intendo-renamed
git merge -s ours --no-commit upstream/main        # Zed's commit becomes a parent
git read-tree --reset -u upstream/main             # and its tree replaces ours
"$OLDPWD/script/rename-from-zed" . > ../renamed.log
git add -A && git commit -m "Zed, renamed"
cd "$OLDPWD"
git merge zed-renamed
```

The script ends with `cargo fmt --all`. It refuses to run if a name of ours and a name of
Zed's would become the same one: rename ours first. In `../renamed.log` it lists every old
name that is left, with the number of places. Compare it with the list of the last merge. A
new entry is either somebody else's name, which stays, or something the script should change:
then add a rule, or a line to `KEEP` with its reason, on `main`, and make the commit on
`zed-renamed` again. Running the script a second time must change nothing, also on `main`.
A line of ours that has to keep one of Zed's names ends with an `INTENDO:` comment.

`AGENTS.md` is Zed's file (it replaced `.rules` in zed#66716). Our one change there is that
Zed's rule about a review banner in the README is gone (`7b71f9e3c5e`): if a merge brings it back,
drop it again. Zed deleted its `CLAUDE.md`, so every merge that touches it is a modify/delete
conflict: keep ours.

### Then check

The conflict-free case is the dangerous one — a 41-commit merge landed clean and still failed
to compile because `image_resolver` had gained an `&App` parameter. Dependency *removals*
drift the same way: an upstream dep-cleanup can delete a shared crate's dependency that
only fork code uses — also conflict-free, caught only by `cargo check`. Restore the dep
with a `INTENDO:` tag so the next merge keeps it. Order the checks so drift surfaces early:

1. `cargo check -p markdown_live_preview -p pdf_viewer -p typeset_preview -p languages` first
   — signature drift in `editor`/`markdown`/`gpui`/`workspace` surfaces in the fork's own
   crates and nowhere earlier.
2. `cargo check -p intendo -p editor -p project_panel` — the shared files the fork patches.
3. `cargo nextest run -p markdown_live_preview -p pdf_viewer -p typeset_preview` — the
   contract tests catch semantic drift a clean compile hides.
4. `cargo nextest run -p project_panel -p languages`.
5. `cargo nextest run -p intendo keymap` — a setting or action that the script renamed on one
   side only shows here.
6. Bundle and smoke-test the real app: live preview, a PDF, a Typst preview, the panel's
   refresh button. GUI behavior can also be verified without a human at the screen:
   `VisualTestAppContext` (see `crates/intendo/src/visual_test_runner.rs`) renders offscreen
   with real Metal and captures screenshots without Screen Recording permission.

### Tests the fork breaks permanently

A full `cargo nextest run --workspace` fails in the same places on every merge. None of
them mean the merge is broken, and all of them are the fork's own doing, so do not spend a
merge chasing them:

| Tests | Why |
| --- | --- |
| 11 save-prompt tests in `workspace` and `intendo`, plus `project_panel tests::undo::undo_create_dirty_file` | The fork's `autosave` default in `assets/settings/default.json`. Tests load the shipped defaults, so buffers save themselves and upstream's tests never see the prompt they wait for. Setting `"autosave": "off"` in that file makes all twelve pass. |
| `project_panel project_panel_tests::test_focus_follows_mouse_into_blank_area`, `intendo tests::test_open_paths_action` | The fork docks the project panel left (`project_panel.dock` in `assets/settings/default.json`). The first test hovers where the right dock would be, and the second asserts the right dock is open. Setting that default back to `"right"` makes both pass (the second also needs `"autosave": "off"`). |
| `client telemetry::tests::test_telemetry_flush_on_flush_interval`, `test_telemetry_flush_on_max_queue_size`, `test_report_remote_event_tags_origin` | The fork turns Zed's telemetry off (`telemetry.metrics` and `telemetry.diagnostics` in `assets/settings/default.json`), and these tests load the shipped defaults, so no event is ever queued. Setting `"metrics": true` there makes all three pass. |
| `intendo tests::test_action_namespaces` | The test pins the exact set of action namespaces, and the fork adds `agents`, `auto_sync`, `branch`, `citations`, `json_canvas`, `markdown_export`, `modes`, `note_graph`, `pdf_viewer` and `typeset_preview`. |
| `agent_settings tests::test_get_layout`, `test_set_layout_minimal_diff`, `git_ui git_panel::tests::test_toggle_without_repository`, `test_history_tab_pane_navigation_focuses_rendered_panel` | The fork's panel docks in `assets/settings/default.json` (project, outline, collaboration and git panel left, agent panel right). The first two expect the defaults to be Zed's agent layout, the other two a git panel on the right. With Zed's five values all four pass. |
| `git_ui git_panel::tests::test_branch_search_embedded_isolated_from_list_shortcuts` | The fork's git panel is as narrow as the others (`git_panel.default_width` in `assets/settings/default.json`), so its header needs two rows and the test clicks between them. With `360` it passes. |
| `language syntax_map::syntax_map_tests::test_markdown_injections_with_same_start_and_different_ends` | The fork drops the `latex` injection from `crates/grammars/src/markdown-inline/injections.scm` , because live preview renders math itself, and the test expects that injection's layer. |

Anything *else* that fails is worth investigating. Before blaming the merge, check whether
the fork has any delta on the files involved: `git diff $(git merge-base zed-renamed main) main -- <path>`.
A failure in a file with no fork delta is upstream's, and `undo_create_dirty_file` is the
cautionary tale — it was recorded here as "fails on clean upstream too", which was wrong
and sent a later session looking in the wrong place.

Conflicts recur in the same handful of registration points (`Cargo.toml` members and paths,
`crates/intendo/src/main.rs` init calls, `crates/intendo/src/intendo.rs` toolbar block,
`quick_action_bar/preview.rs`). `git rerere` is enabled, so a resolution once recorded
replays itself. `README.md` and `CONTRIBUTING.md` carry `merge=ours` in `.gitattributes` and
never conflict.

### GPUI is a git dependency

Since the 2026-12-19 merge, GPUI and the crates under it (`sum_tree`, `http_client`,
`refineable`, `scheduler` and others) come from
[zed-industries/gpui](https://github.com/zed-industries/gpui) at the revision pinned in
the root `Cargo.toml`; only `gpui_tokio` is still in `crates/`. The fork has no GPUI
delta, and adding one would mean keeping a fork of that repository as well, so put the
change in `editor` or a fork-owned crate instead. GPUI API drift now arrives as a
revision bump, with no file in the merge diff showing it.

## Contributing fixes upstream

Bugs found while working here are usually *upstream Zed* bugs in vendor files, not
Intendo bugs. Fixing them in the fork converts someone else's bug into a permanent merge
conflict surface; fixing them upstream means the patch returns as ordinary vendor code on
the next weekly merge, at zero fork delta. So fix them upstream — but do the work in this
repo, with its `upstream` remote, rather than a second clone. Add the PR remote (your own
fork of Zed) once:

```sh
git remote add zed-fork https://github.com/<your-account>/zed.git
```

Two guardrails matter, and both are easy to get wrong.

**1. Always branch from `upstream/main`, never from Intendo's `main`.** This is the single
way the workflow goes wrong: branching off `main` drags the fork's entire history into the
pull request.

```sh
git fetch upstream
git worktree add ../intendo-upstream <branch-name> upstream/main
```

**2. Use a separate worktree; never switch branches in place.** Intendo's target dir is
~63G and a feature worktree's is ~68G. Checking out an upstream branch in the main
checkout invalidates that incremental build, and checking back invalidates it again — two
near-full rebuilds per fix. A worktree gets its own target dir. Reuse **one** long-lived
upstream worktree across fixes, resetting it to a fresh `upstream/main` each time, rather
than spawning one per bug: the disk cost is per-worktree and it adds up fast.

**Carrying a fix locally.** An upstream PR can sit in review for weeks, so you may also
cherry-pick it onto Intendo's `main` to get the fix now. That is not free: the local copy
is a delta on a vendor file, and when upstream merges the same patch, the next weekly
merge collides with it. So carry only when waiting actually hurts — data loss, or an
error message so misleading it costs debugging time. Cosmetic fixes should just come back
through the merge.

When carrying one:

- Cherry-pick the upstream commit, then run `script/rename-from-zed` so that it has our names
  and nothing else differs: a later merge then recognizes it.
- Do **not** tag it `INTENDO:`. That marker means deliberate fork behavior and tells a
  future merge to *preserve* the hunk — the opposite of what you want. A carried fix is
  meant to be deleted the moment upstream's version lands.
- Add a row to the "Pending upstream" table below, with the PR link, so a later merge
  knows to drop the local copy instead of keeping it.
- If review reshapes the patch, the merge conflicts against your local copy — resolve by
  taking upstream's.

## External contributions

The vendor-hygiene rule applies to incoming PRs too: functional changes belong in
fork-owned crates. Ask contributors to drop commits that touch vendor files or offer
them upstream instead, recording anything worth keeping in the PR description.

### Pending upstream

Fixes carried locally while their pull request is in review, per the rule above. Drop
the local copy once a merge brings the patch back as vendor code, and clear the row.

| Fix | Files | PR |
| --- | --- | --- |
| Notebook save destroyed rich outputs (`display_data` images, HTML tables, JSON) and rewrote `execute_result` as `display_data`; cell source also gained a trailing newline, churning every cell | `crates/repl/src/notebook/cell.rs`, `crates/repl/src/outputs.rs` | [zed#63064](https://github.com/zed-industries/zed/pull/63064) |
| Kernel picker offered an `ipykernel` install for externally managed interpreters, where no installer can succeed, and the failure toast showed uv's trailing `hint:` instead of the reason | `crates/repl/src/kernels/mod.rs`, `crates/repl/src/repl_editor.rs`, `crates/repl/src/components/kernel_options.rs` | [zed#63086](https://github.com/zed-industries/zed/pull/63086) (closed by us to fit the three-PR cap; to resubmit) |
| Kernel picker showed a stale Python environment list: it was scanned once when the notebook opened, so a `.venv` created afterwards never appeared until the tab was reopened. The picker now rescans on open and updates in place. Since the 2026-12-08 merge the store observer lives inside upstream's lazily built picker ([zed#67825](https://github.com/zed-industries/zed/pull/67825)), so the local copy is no longer the PR's diff: rebuild a resubmission on #67825 | `crates/repl/src/components/kernel_options.rs`, `crates/repl/src/notebook/notebook_ui.rs`, `crates/intendo/src/intendo/quick_action_bar/repl_menu.rs` | [zed#64170](https://github.com/zed-industries/zed/pull/64170) (closed by us to fit the three-PR cap; to resubmit) |
| Kernel picker buried the project's own `.venv` among global interpreters (sorted by ipykernel presence, then name). Environments inside the worktree now sort first. The cherry-pick's test fixture gained `can_install_ipykernel` to compile against the #63086 carry; take upstream's version when either lands | `crates/repl/src/kernels/mod.rs`, `crates/repl/src/components/kernel_options.rs` | [zed#64187](https://github.com/zed-industries/zed/pull/64187) (closed by us to fit the three-PR cap; to resubmit) |
| Notebook and REPL image outputs (matplotlib charts) kept their pixel width, capped only by `repl.max_columns`, so a pane narrower than the image clipped it on the right instead of scaling it down. Carried here as the same diff, squash-merged | `crates/repl/src/outputs/image.rs` | [zed#64349](https://github.com/zed-industries/zed/pull/64349) |
| Running a notebook cell while its kernel was still starting failed with "the kernel is still starting" and the request was dropped, so the cell never ran even once the kernel came up. The notebook now queues the request behind the launch task, a second copy of what `Session::execute` already does. **The PR was closed** (per-contributor PR limit), and the copy is exactly the duplication the redesign below removes, so it stays fork-local until then | `crates/repl/src/notebook/notebook_ui.rs` | [zed#64274](https://github.com/zed-industries/zed/pull/64274) (closed) |
| Notebook kernels outlived their notebook: `start_kernel_tasks` held the session strongly from a detached task, so closing the tab could not drop the editor and the kernel's `Drop` never killed the process, and nothing killed it on quit either. **The PR was closed**: upstream wants kernel lifetime handled in one place rather than a second quit path bolted onto the notebook. The intended redesign moves the kernel lifecycle out of both `Session` and `NotebookEditor` into one UI-free entity that `ReplStore` tracks, to be proposed as a Zed Discussion before any code. When it lands, drop this row and #64274's and take upstream's files wholesale. The weak-handle half (`kernels/*.rs`) is design-neutral and can go upstream on its own | `crates/repl/src/kernels/mod.rs`, `native_kernel.rs`, `remote_kernels.rs`, `ssh_kernel.rs`, `wsl_kernel.rs`, `crates/repl/src/notebook/notebook_ui.rs` | [zed#64275](https://github.com/zed-industries/zed/pull/64275) (closed) |
