# How to use Intendo

## Install

You need a Mac with Apple silicon, and at least one of these, installed and signed in: Claude Code
(`claude`), Codex (`codex`) or Antigravity (`agy`).

There is no download yet, so build it:

```sh
./script/bundle-mac -i   # builds Intendo.app and puts it in Applications
```

[building.md](./building.md) says what that needs. There is nothing to set up afterwards.

## Your first plan

1. **Open a project** that is a Git repository. Commit or put aside your own changes, so that a merge has
   nothing in its way.
2. **Switch to AI**, top right, and press **Start**. Next to it you choose which agent is your project
   manager.
3. **Say what you want**, as you would to a colleague. For example:

   > Solve issues 1 and 2 in ISSUES.md, each on a branch of its own.

4. **Look at the chart.** Click the name in a box to change its agent, model or effort. If the plan
   itself should be another one, press **Ask for changes**.
5. **Press Approve plan.** The line on top of the chart always says what happens now, and whether you have to
   do something.
6. **Open a branch** in the sidebar to watch its agents, or do something else. You will be told when
   something needs you.
7. **When a branch is ready**, read its changes, try it with **Run**, and press **Merge into main**.

[demo.md](./demo.md) shows the same with pictures.

### Good to know

- The first time an agent works in a project, it may ask whether you trust the folder. That answer is
  yours, and Intendo tells you when an agent waits for it.
- A question gets an answer, not a plan.
- "Issue 1 is a small job" in your message saves tokens: a branch manager and a review are for work that
  is worth them.
- You can say who should do it: "let Codex write it", "use Haiku for all of them".

## If a branch is not merged

Intendo tries the merge before it touches your project. If a check fails or both changed the same lines,
you see why, and you choose:

| Button | What it does |
| --- | --- |
| **Send back to sort it out** | The branch's agents get the reason and what the check printed, and repair it |
| **Try again** | Tries once more, for example after you changed something in the project |
| **Merge anyway** | Merges in spite of a failed check |

While the checks run, **Stop** leaves everything as it was, and **Merge without waiting** skips them.

## Where things are

| Place | What you find there |
| --- | --- |
| **Manager** | The project manager's terminal, and the chart beside it |
| **Swarm** | A page for each branch: its agents, its manager on the right, and what you can do with it. The last page has your own agents |
| **Sidebar** | The project manager, the branches and your own agents, each with how it stands |
| **…** at the top right | New agent, start an agent, save a branch as a team, planning notes, start another project manager, and everything you saved |

## Shortcuts on the Mac

| Keys | |
| --- | --- |
| `ctrl-alt-1` | AI mode |
| `ctrl-alt-2` | Editor mode |
| `ctrl-alt-c` | Manager |
| `ctrl-alt-m` | Swarm |
| `cmd-alt-j` | Show or hide the sidebar |
| `cmd-shift-p` | Every command |

## Agents, teams and notes of your own

**Save an agent:** **…** → **New agent…**. Give it a name, what it is for, what it runs on, and its
instructions. The project manager will use it where it fits.

**Save a team:** open the page of a branch that went well, then **…** → **Save as team…**.

**Tell the project manager how to plan here:** **…** → **Planning notes**. For example: "Always add a review
by Codex to changes in `billing/`."

All of it is plain text in your home folder:

```
~/.intendo/
  agents/<name>/agent.md            an agent for all projects
  teams/<name>.md
  projects/<project>/
    project.toml                    `setup` for new folders, `run` for the button Run
    manager.md                      your planning notes
    agents/<name>/agent.md          an agent for this project only
    agents/<name>/memory.md         what it learned here; edit or delete lines as you like
    teams/<name>.md
    worktrees/                      the folders of the branches, removed after the merge
```

An `agent.md` looks like this:

```markdown
---
name: reviewer
description: Looks for bugs and missing tests
cli: claude
model: opus
effort: high
---
You read the changed files and check them against what was asked. Say exactly what is wrong.
```

An agent reads its files when it starts, so a change counts from its next start.

**Files that Git ignores but every folder needs**, such as `.env`: name them in a file called
`.worktreeinclude` in your project, written like a `.gitignore`.

**Something every new folder needs first**, such as `npm ci`: put it in `project.toml` as `setup`.

**The folders on another disk:** `worktrees = "/another/place"` in `~/.intendo/config.toml`.

## Writing

Open a Markdown file in Editor mode and write. The **Document** menu has headings, citations, the note
graph, export and sync. For citations Zotero has to run, with "Allow other applications on this
computer to communicate with Zotero" ticked in its advanced settings.

## When something is stuck

| What you see | What to do |
| --- | --- |
| An agent **needs you** | Open it. Most often it asks whether to trust the folder or to allow a command |
| "Not merged" because of your own changes | Commit them or put them aside, then **Try again** |
| A step **failed** | Its branch manager was told, or you were. Send the branch back with a note, or ask the project manager for another plan |
| A subscription has reached its limit | The work waits. Choose another agent for the steps that have not started |
| The project manager works on the wrong thing | Say so in its terminal, or **…** → **Start another project manager…** |
| You want everything to end | **Stop plan** below the chart. Closing the window does not stop any agent |
