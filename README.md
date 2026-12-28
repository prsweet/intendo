# Intendo

**Direct the agents. Own the code.**

Intendo is a code editor with a team of coding agents inside. You tell the project
manager what you want, approve its plan, and watch the work move. Your own Claude Code,
Codex or Antigravity subscription does it. When you want to read, change or debug the
code yourself, a full editor is one key away.

![A plan that waits for approval](./docs/intendo/pictures/plan.webp)

> [!NOTE]
> Intendo is early. macOS on Apple silicon is the only build that is tried out.

## What it does

- **A project manager** that plans and never writes code. It is your own Claude Code, Codex
  or Antigravity, in its real terminal.
- **Plans you approve.** Every job becomes a chart: the branches, who leads them, their
  steps, and who does each one on which model. Nothing starts before you say so.
- **A branch for each job.** A branch manager leads its employees. Everybody who changes
  files has a folder of their own, so nobody is in anybody's way and your project stays as
  it is until you merge.
- **Checks and reviews.** Work that fails goes back to whoever did it. Only what passed
  goes into the branch.
- **Agents you keep.** Save an agent with its instructions and it remembers what it learned
  about your project. Save a whole team and use it again.
- **Work that lasts.** Agents go on after you close the window.
- **Editor.** Write code, preview Markdown, Typst and LaTeX as you type,
  read PDFs and work with notebooks.

All you install besides Intendo is the CLI of an agent that you already use.

## Read more

- [Demo](./docs/intendo/demo.md): one real plan, from the first sentence to the merge.
- [How to use it](./docs/intendo/how-to-use.md): your first plan, shortcuts, files, and help when stuck.
- [Features](./docs/intendo/features.md), and the [plan](./docs/intendo/roadmap.md) with what doesn't work yet.
- [Decisions and compromises](./docs/intendo/decisions.md): why it is built this way.

## Build it

```sh
./script/bundle-mac -i   # builds Intendo.app and puts it in Applications
```

See [building Intendo on a Mac](./docs/intendo/building.md) for what that needs.
[CLAUDE.md](./CLAUDE.md) and [docs/intendo](./docs/intendo/README.md) explain the code.

## Credits

Intendo is a modified version of [Zed](https://github.com/zed-industries/zed) by Zed
Industries, Inc., by way of [Suzuri](https://github.com/harrywang/suzuri) by Harry Wang
and contributors, who made its writing features. It is not affiliated with, endorsed by,
or sponsored by either. "Zed" is a trademark of Zed Industries, Inc.

It also stands on [Herdr](https://github.com/herdrdev/herdr-core), which keeps the agents
running; [hayro](https://github.com/LaurenzV/hayro) by Laurenz Stampfl for PDFs;
[markdown-oxide](https://github.com/Feel-ix-343/markdown-oxide) by Felix Zeller for links
between notes; [Typst](https://github.com/typst/typst); and
[TinyTeX](https://github.com/rstudio/tinytex) by Yihui Xie. The PDF viewer is by
[David Turnbull](https://github.com/dsturnbull)
([zed#51040](https://github.com/zed-industries/zed/pull/51040)).

## Licence

Intendo, like Zed, is mostly GPL-3.0-or-later, with Apache-2.0 parts where marked. See
[LICENSE-GPL](./LICENSE-GPL) and [LICENSE-APACHE](./LICENSE-APACHE).
