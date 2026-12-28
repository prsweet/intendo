# Decisions and compromises

Why Intendo is built the way it is, and what each decision costs. How it works in detail is in
[architecture.md](./architecture.md). If you change one of these, change this page too, and say what
is different now.

| Decision | What we gave up |
| --- | --- |
| [Real CLIs in terminals](#real-clis-in-terminals) | One look for all of them, except in the chat with managers |
| [Herdr keeps the agents running](#herdr-keeps-the-agents-running) | Being independent of another project |
| [One place decides](#one-place-decides) | One process less |
| [Three levels, and managers never write](#three-levels-and-managers-never-write) | Tokens and speed for small jobs |
| [Nothing starts before you approve](#nothing-starts-before-you-approve) | Starting at once |
| [What must not happen is made impossible](#what-must-not-happen-is-made-impossible) | Freedom of the agents, and three CLIs in plans |
| [A folder for everybody who writes](#a-folder-for-everybody-who-writes) | Disk space |
| [Only you merge, after one more check](#only-you-merge-after-one-more-check) | Quick merges when the checks are slow |
| [Your files are in your home folder](#your-files-are-in-your-home-folder) | Sharing them through Git |
| [Agents in a plan start lean](#agents-in-a-plan-start-lean) | Your plugins and connectors there |
| [Agents never wait for each other](#agents-never-wait-for-each-other) | Messages that you don't see |
| [Nothing is written into your settings](#nothing-is-written-into-your-settings) | A long command line for each start |
| [Two modes](#two-modes) | An agent beside the code all the time |
| [Built on Zed, with names of our own](#built-on-zed-with-names-of-our-own) | Easy updates from Zed |
| [Alacritty's engine, drawn by the editor](#alacrittys-engine-drawn-by-the-editor) | Speed with huge output |

## The agents

### Real CLIs in terminals

Every agent is the real `claude`, `codex` or `agy` in a terminal. The other way would have been ACP, a protocol
through which an editor talks to an agent and draws the chat itself.

**Why.** It works with any CLI and has all of its features on the day they come out. Your own login and
subscription are used by the program they are meant for. As we read Anthropic's pages in December
2026, other apps may not offer Claude's subscription login without approval, while a person may sign in to the
real, unmodified CLI. Conversations are in the CLI's own history. And agents can go on without the app.

**What it costs.**
- You type into the CLI's box, and every CLI looks different.
- We find out what an agent does from its hooks and sometimes from its screen, so an update of a CLI can
  break something. Everything that differs between CLIs is therefore in one file for each.
- A message to an agent is typed into its terminal. That needs care, so that it never lands in a question or in
  something you are writing.

**A chat of our own, for managers only.** Decided on 27 December 2026. You talk with the project manager and the branch
managers in a chat that Intendo draws. The manager is still the real CLI in its terminal. It answers with our tool
`tell_user`, which is the same in every CLI, so nothing reads the CLI's files or its screen for it, and there is no ACP. What it
costs: a manager has to remember to use the tool. If it ends its turn without it, the chat says so and offers the
terminal. Nothing that is written in the chat counts as an approval.

**Tried and dropped.** The first Manager used ACP. Its conversations mostly did not show up in the CLI's
history, and it stopped with the window.

### Herdr keeps the agents running

The terminals live in Herdr, a separate program that ships inside the app.

**Why.** Closing or updating the app must not stop work. Herdr already does that well, and whoever uses it
anyway sees the same agents in both.

**What it costs.** A larger app, a version that we have to pin and update, and a second program that can fail.
It runs from a copy outside the app, so that an update never pulls it from under running agents.

### Three levels, and managers never write

Project manager, branch managers, employees. Employees can't start agents.

**Why.** One person can't follow twenty agents, but can follow three branches. Whoever plans keeps a clear head
if it does not also write, and a manager that may write soon does everything itself. Our first one did.

**What it costs.** Tokens. In the [demo](./demo.md#what-it-used) more than half went into managing. Anthropic
reports about 15 times the tokens of a chat for a system of many agents, and that coding splits up less well
than research.

**What we do about it.** A small job is one employee and a check, without a manager and without a review. The
plan shows what it will use, with and without branch managers.

### Nothing starts before you approve

**Why.** A plan that is wrong is cheap to change, and work that is wrong is not. It is also the moment to choose
models.

**What it costs.** You have to look, also at small things. So that you don't have to look all the time, a
branch manager may change the steps of its own branch without asking, within the number of agents that you
approved.

### Agents never wait for each other

An agent hands over work and its turn ends. What comes back is typed into its terminal once it is idle.

**Why.** So you can always talk to it. Before, an agent waited in a call, 50 seconds at most, then asked again
and again, and never heard of a job that took longer.

**What it costs.** You see these messages in the terminal, and an agent starts a new turn for each bundle of
them.

### Agents in a plan start lean

They get Intendo's tools and none of your own plugins, connectors or browser.

**Why.** Claude reads the descriptions of all tools with every request. Without them, the first request of
one who writes went from 35.9k to 20.4k tokens. They were also a way around the plan: in a trial, two branch
managers used other tools they found and never made a plan.

**What it costs.** An agent in a plan can't look into your issue tracker or your browser. An agent that you
start yourself can. `CLAUDE.md` and `AGENTS.md` of the project count for everybody.

### One way for every CLI

What an agent has to know or do goes through Intendo's own tools, which every CLI with MCP can use. Only what has
no common way is made for one CLI: how it is started, its models, and what keeps it from writing.

**Why.** Memory after a long conversation was first given back by a hook that only Claude Code has. Each CLI would
have needed a way of its own, built and kept up apart. Now the agent asks one tool, `my_work`.

**What it costs.** A hook tells the agent in any case. A tool has to be called, and that depends on the model. We
measure it with real ones, and write down where it fails.

## Rules and safety

### One place decides

A small program in the background, the hub, holds the plan and decides everything. The chart, the sidebar and
the agents' tools ask it.

**Why.** The first version guessed: from folder names, from timers, from who had started which terminal. Now
there is one truth, a plan goes on while the app is closed, and the rules can be tested without files, clocks or
real agents.

**What it costs.** One more process, and a protocol between it and the rest that has to stay compatible over
updates.

### What must not happen is made impossible

A manager can't change files because its CLI does not let it, not because we asked it nicely. Every call of a tool
is checked against the place of the agent in the tree. What an agent sees of a tool comes from the same types
that the hub checks, so the two can't differ.

**Why.** An instruction file tells an AI how to work, and can't force it. In a trial with the right
instructions but the wrong tools in reach, the instructions lost.

**What it costs.** Reviewers are sometimes refused harmless commands. OpenCode, Grok and pi can't be used in
plans until we know how to hold them.

### Only you merge, after one more check

Before a merge the checks run on the project and the branch together, in a folder that is thrown away.

**Why.** Two branches can both be right and still break the project together. The [demo](./demo.md#5-the-surprise)
shows one.

**What it costs.** A merge can take as long as your tests. So a check does not run again if the project has
nothing new, and you can stop it or merge without waiting.

### Nothing is written into your settings

Role, tools and permissions are given to a CLI when it starts, for that one time.

**Why.** Your own work with the CLI stays as it is, and there is nothing to set up or to clean up.

**What it costs.** A recipe for each CLI, which has to be tried again with its updates. Signing in and trusting a
folder stay yours: we never answer such a question for you.

## Files

### A folder for everybody who writes

Each branch and each employee who changes files has its own Git worktree. A step goes into the branch as one
commit, after its check and review.

**Why.** Several can write at once, a step that fails can be thrown away, and your project is never half done.

**What it costs.** Disk space, and a first build in each folder. So what your project has already built is
cloned into the folder of a new branch, where the disk can do that, and folders are removed as soon as they are
merged. A plan also needs a Git repository.

### Your files are in your home folder

Agents, their memory, teams and the folders of the branches are in `~/.intendo`, not in the project.

**Why.** Every branch is a copy of the project. A memory in the project would exist once in each copy, and they
would drift apart. It also keeps your repository clean.

**What it costs.** Your colleagues and your other computers don't get them. Copying them into the project could be
a button one day.

### Memory in three places

What agents learn about the project is kept for everybody. What you decide about a branch stays with the branch
until it is merged. Each saved agent has a small file of its own.

**Why.** One memory for each agent, which came first, hid from the others what one had learned. One for each
branch would forget it at the merge. The two files are plain text, so you can read and edit them.

**What it costs.**
- An agent has to choose the place, and can choose the wrong one.
- Only what an agent writes down is kept. It is told to do that with each decision of yours.
- Everybody who starts reads it all, so it is short: 100 lines for the project, 30 notes for a branch.

## The app

### Two modes

**Why.** Three were planned: AI, Editor, and an agent beside the code. The third was neither one nor the other,
and mostly a smaller copy of the first.

**What it costs.** To talk to an agent while you read code, you switch or open the panel.

### Built on Zed, with names of our own

Intendo is a modified Zed, by way of Suzuri. Everything of ours is called Intendo, in the code too, and what is
only for Zed as a company is gone, such as its calls, sign-in and offers.

**Why.** A fast editor takes years, and this one exists. A product that is half called something else confuses
people and agents.

**What it costs.**
- Merging Zed's updates takes a script that renames its code first (`script/rename-from-zed`).
- Voice calls and screen sharing are gone. So is the large library that they needed.
- The licence is the GPL, like Zed's.
- Old code of Zed's is still in there although we don't use it. Removing it would make every merge harder.

### Alacritty's engine, drawn by the editor

**Why.** We built Ghostty's engine in, measured both, and took it out again:

| On one Mac | Alacritty | Ghostty |
| --- | --- | --- |
| Reading plain text | 279 MiB/s | 2247 MiB/s |
| Preparing one picture | 21 µs | 32 to 73 µs |
| Searching the history | 8 ms | 24 ms |

An agent prints a few kilobytes in a second, so nobody would have felt the difference. Ghostty needed another
compiler (Zig) and about 4,700 more lines. The editor draws the terminals itself, so that menus, tiles and
text look and behave the same everywhere.

**What it costs.** Printing hundreds of megabytes is slower, and a full history takes more memory (24 MB instead
of 8 MB for each terminal, calculated, not measured).

## Tried and dropped

| What | Why it went |
| --- | --- |
| A Manager through ACP | See [above](#real-clis-in-terminals) |
| Agents that ask each other directly, as equals | Nobody was responsible, and nobody saw the whole |
| One flat list of steps | It did not match how work splits up: into branches, and then into steps |
| Agents working in the project's own folder | Two of them could change the same file at the same time |
| Skill files and entries in the CLIs' settings | Something to set up, and something left behind |
| Ghostty's engine | See [above](#alacrittys-engine-drawn-by-the-editor) |
