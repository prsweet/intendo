# Intendo, page by page

New here? Read the [demo](./demo.md) first, then [how to use it](./how-to-use.md).

## Using it

| Page | Read it for |
| --- | --- |
| [features.md](./features.md) | Everything the app can do |
| [how-to-use.md](./how-to-use.md) | Installing it, your first plan, shortcuts, files, and what to do when something is stuck |
| [demo.md](./demo.md) | One real plan from the first sentence to the merge, in pictures |
| [roadmap.md](./roadmap.md) | What is done, what comes next, and what doesn't work yet |
| [decisions.md](./decisions.md) | Why it is built this way, and what was given up for it |

## Changing it

Read these before changing the AI side of the app. They are short on purpose. If the
code and a page disagree, one of them is a bug: fix it in the same change.

| Page | What it settles |
| --- | --- |
| [product.md](./product.md) | What the app does and how it should feel |
| [architecture.md](./architecture.md) | Which part owns what, and how a plan runs |
| [design.md](./design.md) | How a screen is laid out, coloured and worded |
| [code-style.md](./code-style.md) | How the code is written, tested and reviewed |
| [building.md](./building.md) | What a build needs, and what to do when it fails |

What each agent is told about its role is in `crates/agent_hub_client/src/roles/`.

## Keeping up with Zed

The editor that this is built into is Zed's. These pages are long; read the one you need.

| Page | Read it before |
| --- | --- |
| [fork.md](./maintaining/fork.md) | You change a file that is Zed's |
| [merging-zed.md](./maintaining/merging-zed.md) | You merge Zed, or find a bug that is Zed's |
| [writing.md](./maintaining/writing.md) | You change live preview, notebooks or the Document menu |
| [shipping.md](./maintaining/shipping.md) | You add a setting, make a release, or change where files are kept |

`CLAUDE.md` and `AGENTS.md` at the top of the repository are with every agent that works here,
in each of its requests. Keep them short, and put what only some need on a page.
