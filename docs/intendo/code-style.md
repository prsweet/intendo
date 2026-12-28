# Code style

`AGENTS.md` holds for everything. This is what it means here, so that work by different
agents reads as if one person wrote it.

## Shape

- **One owner for each fact.** Never store what can be worked out from something else. Never
  keep a copy that has to be kept in step.
- **Rules apart from doing.** Decisions go in plain functions and types without files, clock,
  processes or UI, so they are tested without any. `agent_hub/src/core.rs` is the model.
- **Make wrong states impossible.** An enum with data, not a struct with flags and `Option`s
  that must agree. No `bool` parameters that a reader has to look up.
- **One way for every CLI.** What an agent has to know or do goes through our tools (`agent_tools`) or the
  hub, so that it works the same in any CLI that knows MCP. A file in `agent_launch/src/cli` holds only what
  has no common way: the command line, the models, and what keeps the CLI from writing. Never a second way in
  one CLI for what our tools can do.
- **The smallest thing that does the job.** No setting, trait, builder or layer for a second
  use that does not exist. Delete what a change makes unused.
- **A real fix, or none.** No sleeps, retries, string matching or special cases to get around
  something you don't understand. Find out why.
- Around 500 lines a file. Split by what it is about, not by kind. No `utils`, no `mod.rs`.
- Zed's files get as little as possible: one call into a file of ours, marked `// INTENDO:`
  with the reason.

## Writing

- Whole words. A name says what it is, not its type. Booleans read as a claim: `is_open`.
- Functions do one thing at one level. Return early instead of nesting.
- **Comments say why**, and only if a good reader would wonder. Never what the next line does,
  never what changed or who asked. Public items get a line of `///` if the name leaves a
  question. Plain sentences.
- `use` at the top. No `super::super`. No glob imports, except `ui::prelude::*`, `super::*` in
  tests and where the file already does.

## Errors

- No `unwrap`, `expect` or indexing that can fail, outside tests. No `let _ =`.
- `?` with `.context("reading the plan")`: what was being done, in lower case. An error that a
  user sees has to make sense to them. `.log_err()` only if there is nobody to tell.
- A lost reply can follow a successful change. `HubLink::call` repeats only calls known to be safe
  twice. Asking for the same answer later is safe. Asking an agent the same question again gives it
  two jobs, so tell the caller how to look up the first.

## GPUI

- Never block the main thread: files, processes and sockets go in `cx.background_spawn`.
- Keep a `Task` in a field if it must stop with its owner. Detach only with
  `detach_and_log_err`.
- `render` only reads. Call `cx.notify()` where something changed, and only if it did.
- A click is about what was drawn. Capture the proposal or change number, branch revision or old
  budget with the button. The hub checks it. Looking it up on click could approve a later change.
- Weak handles in anything that outlives a view.

## Tests

- Test what it promises, through its public side. A name is a claim:
  `a_step_waits_for_those_before_it`.
- Every rule and every fixed bug has one. Time, order and failure are where bugs are.
- No sleeping. GPUI timers and `run_until_parked` in UI tests.
- **Never touch the user's things**: own temporary folder, own Herdr (`HC_SESSION`, own state
  folder), own `INTENDO_AGENTS_DIR` and own `INTENDO_HOME`.

## Before you say it is done

```sh
./script/check-crates <crate>...
```

It runs the formatter, clippy with warnings as errors, and the tests, and prints only what
matters. `./script/check-crates -t <test> <crate>` runs single tests.

- If you removed or renamed an action, also `cargo test -p intendo --bin intendo keymap`. Shortcuts name
  actions as text in `assets/keymaps`, and the app does not open if one of them is gone.
- Only your own crates: the machine is shared, and a build of everything takes many minutes.
- Read your own diff once as a stranger. Take out what is not needed.
- Report what you did, what you ran with its result, and what is not done or not certain.

## Try it

Tests don't show whether it is good to use. Whoever changes AI mode does what the user would do, in the
real app with real agents, before saying that it works. It needs no window and no screen, and it keeps away
from your own agents and files:

```sh
./script/try-agents <a throwaway repository> <a folder for its files>
```

Then it obeys what it reads, one line at a time: `click 240 90`, `type Add a page for orders`,
`key enter`, `wait 5`, `picture plan`. Look at every picture.

`VISUAL_TEST_ONLY=agents` makes the visual test runner take pictures of AI mode with made-up plans and no
agents, to see how it looks in every state.
