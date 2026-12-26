# CLAUDE.md

For whoever changes this repository. The Rust conventions and what to know about GPUI are in
`AGENTS.md`, which is Zed's file. They apply here too:

@AGENTS.md

Don't edit `AGENTS.md`. Every agent that works here carries this page and that one from its
first request to its last, so this page has only what everybody needs. The rest is on pages
of its own.

## What this repository is

Intendo is a code editor with a team of coding agents inside. It is a **fork of
[Zed](https://github.com/zed-industries/zed)** that merges Zed's `main`. Almost everything in
`crates/` is Zed's. Ours are mainly `crates/agent_*` (except Zed's `agent`, `agent_servers`,
`agent_settings`, `agent_skills` and `agent_ui`), `hc_client`, `hc_terminal`, `plan_view`,
`crates/agent_ui/src/agent_panel/herdr/`, `crates/sidebar/src/herdr_agents/`,
`markdown_live_preview`, `typeset_preview`, `pdf_viewer` and `intendo_*`.

## Read before you change

| What you change | Page |
| --- | --- |
| Anything of the AI side: agents, plans, the chart, the sidebar | [docs/intendo](./docs/intendo/README.md): what it should do, which part owns what, how it looks, how the code is written |
| A file that is Zed's | [maintaining/fork.md](./docs/intendo/maintaining/fork.md) |
| Live preview, notebooks, the Document menu | [maintaining/writing.md](./docs/intendo/maintaining/writing.md) |
| A setting, a release, crash recovery, where files are kept | [maintaining/shipping.md](./docs/intendo/maintaining/shipping.md) |
| Merging Zed, a bug that is Zed's, tests that always fail here | [maintaining/merging-zed.md](./docs/intendo/maintaining/merging-zed.md) |

## Rules that hold everywhere

- Everything of ours is called Intendo, in the code too. "Zed" stays only where it means Zed or
  where somebody else reads the name. `script/rename-from-zed` lists each such place with its
  reason (`KEEP`, `KEEP_IN`, `KEEP_FILES`): don't rename one by hand.
- Every line in a file of Zed's is a conflict in a later merge. Put the change into a crate of
  ours if you can, keep it in one block if you can't, and mark it with `// INTENDO:` and the
  reason. A run of lines in one of Zed's lists goes between `INTENDO: begin` and `INTENDO: end`.
- GPUI is not in this repository, and we don't change it.
- Our own pages belong into `docs/intendo`. The script drops everything else in `docs/`.

## Commands

```sh
./script/check-crates agent_hub plan_view  # format, clippy and tests of what you changed
./script/check-crates --agents             # all of ours that needs no window, about a minute

cargo run                                  # debug build (slow; fine for iteration)
cargo run --profile release-fast           # the profile used day to day
cargo run ~/path/to/other/project          # open a different folder (see note below)

./script/clippy                            # NOT cargo clippy; adds --release --all-targets
                                           # --all-features --deny warnings, plus cargo-shear,
                                           # typos, and buf lint when installed locally. The
                                           # chain stops at the first tool missing, so without
                                           # cargo-shear neither typos nor buf runs
./script/clippy -p intendo -p typeset_preview  # same flags, only those crates (no --workspace)
cargo fmt --all -- --check

cargo nextest run --workspace --no-fail-fast --no-tests=warn   # everything, also Zed's
cargo nextest run -p markdown_live_preview                     # one crate
cargo nextest run -p markdown_live_preview test_per_token_reveal   # one test (substring filter)
cargo nextest run -E 'test(test_table_structure_extraction)'       # one test (expression filter)
```

`cargo nextest` is strongly preferred over `cargo test` here — `.config/nextest.toml`
sets a 60s slow-timeout that terminates hung tests, serializes `db` tests, and grants
300s to specific known-slow tests. Plain `cargo test --workspace` also tends to fail on
macOS with `Too many open files (os error 24)`.

GitHub checks what is ours (`.github/workflows/intendo-tests.yml`), and nothing of Zed's. Other checks:
`./script/prettier`, `./script/check-todos`, `./script/check-keymaps`.
Visual regression tests: `cargo run -p intendo --bin intendo-visual-test-runner --features visual-tests`
(prefix with `UPDATE_BASELINE=1` to re-record).

Gotcha: running Intendo from `cargo run` and then opening *this* repo inside it leaks Cargo's
env vars into the inner rust-analyzer, causing it to fight the outer build for the target
dir. Open a different folder when dogfooding.
