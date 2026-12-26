# Architecture

```
 Agents' CLIs ─(MCP)─ intendo-agents ─┐        ┌─ Herdr (hc) ── agents in terminals
 Their hooks ──────── intendo-agents ─┼─ hub ──┼─ git worktrees in ~/.intendo
 Editor ────────────────── (socket) ──┘        └─ SQLite: plans, requests
```

**The hub decides, the rest shows and asks.** One hub runs per Herdr, started on demand by
`intendo-agents hub`. It outlives the editor, so a plan goes on while the app is closed. The tree is
stored there and nowhere else. The chart, the sidebar and the Swarm draw what it says. Nothing
is ever guessed from a folder, a name or who started which terminal.

**An update reaches those who already run.** A new hub takes the place of the old one, and the tools
of an agent become their new version as soon as no call is open (`agent_tools/src/input.rs`): the same
process and connection, as a CLI starts its tools only once.

| Part | Crate | Owns | Must not |
| --- | --- | --- | --- |
| Contract | `agent_hub_client` | Messages (`protocol.rs`), the tree (`plan.rs`), roles with their tools and instructions (`role.rs`, `roles/`) | Decide anything |
| Rules | `agent_hub`, `core` | Who may do what, delivery, running plans | Touch files, clock, processes, sockets |
| Doing | `agent_hub`, the rest | Carrying out the `Effect`s of `core` | Decide anything |
| Folders and git | `agent_worktrees` | Making, committing, joining and removing the folders of branches and steps | Know plans or agents |
| Files of the user | `agent_files` | `~/.intendo`: agents, memory, teams, notes | Know the hub |
| Starting | `agent_launch` | Everything that differs between CLIs, one file each: arguments, tools, hooks, models | Know plans |
| Tools | `agent_tools` | What an agent can call, and answering hooks | Keep state |
| Editor's link | `agent_hub_store` | One connection, one entity per project | Draw |
| Chart | `plan_view` | The chart, the board, and what can be done with a branch | Know the panel |
| Choosing an agent | `agent_picker` | Agent, model and effort, the same everywhere | Know plans |
| Herdr | `hc_client`, `hc_terminal` | The socket to Herdr, terminals, finding and starting it | Know plans |
| AI mode | `agent_ui/src/agent_panel/herdr/` | Manager and Swarm, wiring the above | Hold rules that the hub should hold |
| Sidebar | `sidebar/src/herdr_agents.rs` | One row for each manager, branch and own agent | |

## Who may do what

An agent's **seat** says where it is in the tree: project manager, branch manager of a branch,
employee of a step, or none if it is the user's own. The hub knows it from the terminal that a call
comes from and checks it on every call. The tools that an agent is offered follow from its `Role`,
so a wrong call is rare, and it is refused all the same.

A refusal says what is wrong and what is allowed, so that an AI can correct it.
`plan.decide`, `plan.choose_agent`, `manager.start`, `project.save_run` and `permission.answer` are the
editor's alone. This is what makes approval the user's.

## How a plan runs

**Proposed.** `plan.propose` is checked: ids, `after` without circles, a review names a step that
writes, every agent is saved or new, its CLI is installed and suited for the role, at most 12
branches and 20 steps in each. A newer proposal of the same agent replaces the older one.

**Approved.** New agents are saved, and are saved agents from then on. One that has several steps is
saved with the model and effort of the first, and the others keep theirs. The project manager is told
what the user approved differently. Then every branch starts whose `after` are all ready or merged.

**A branch starts** with a folder of its own, from its `Base`, or from the branch it builds on. If
it has a manager, that one is started there with the goal. If not, its steps run as they are.

What the user wants about who does the work ("let Codex write it") is the branch's `staffing`. Only
the branch's manager is told, because an employee would take it for its own task. So a branch without
a manager is refused if it has any.

**A step starts** when everything in its `after` is done and fewer than `limit` employees of the
branch are at work.

| | Works in | Started when |
| --- | --- | --- |
| Write | A folder of its own, made from the branch as it is then | The steps before it are done |
| Review | The folder of the step it reviews | That step is `InReview` |
| Read | The folder of the branch | The steps before it are done |

**A writer calls `finish`:**

1. Everything in its folder is committed to its own git branch.
2. If the branch has got new commits meanwhile, they are brought in. If both changed the same
   lines, the files keep both versions, marked, and the writer is asked to sort them out.
3. The check runs, if there is one (`Checking`).
4. The reviews start, if there are any (`InReview`).
5. If the branch moved during the review, 2 and 3 again.
6. The work goes into the branch as **one commit** with the title of the step (`Done`). The folder
   and its git branch are removed and the agent is ended.

So whatever is in the branch has passed its check together with everything else in it.

A check or review that finds something sends the step back to `Working`, with everything that was
found in one message, and `returned` goes up. The fourth time it is `Failed`. When the writer
finishes again, the same reviewers look again.

**The user chooses another agent** for a step or a branch that has not started
(`plan.choose_agent`). It counts from its next start, and a branch manager who changes its steps later
keeps to it.

**A change to a running plan** leaves alone what is the same, starts again what is different and ends who
is no longer needed. If the project manager leaves out the steps of a branch that has a manager, they stay:
they are that manager's. Another goal makes such a branch work again.

**A branch is ready** when its manager calls `finish`, which is refused before all steps are done.
Without a manager, when all steps are done. Its manager stays until the branch is merged or closed, so
the user can talk to it.

**The user merges** into the git branch that it came from, in their own project. That is a state of the
ready branch (`Merging`), not the answer to a call, since it can take long:

1. `Checking`: the checks of all its steps run on what the merge would result in, in a folder
   `worktrees/<branch>/.trial` that is thrown away afterwards. A check that passed on this very work
   does not run again if the project has nothing new. The user can stop it, or merge without waiting.
2. `Joining`: git merges, but only if the project is still at the commit that was tried. Otherwise it
   is tried again.
3. `Refused`: a check failed, both changed the same lines, or the user's own unsaved changes are in the
   way. Nothing in the project was changed. The user can send the branch back, try again, or merge in
   spite of a failed check. Whoever is sent the branch gets the reason and what the check printed, and
   the next writer gets the newest state of both.

After a merge the folder, the git branch and the manager
are gone; the branch keeps its report, its list of changed files and the commit of the merge, so the user can still read them. The plan is `Done` when all its branches are merged or closed.

## An old conversation in an agent

The user may open an old conversation in an agent, such as with `/resume` in a manager. What the role
may do still holds, because the CLI is held to that from outside. But Claude Code and Codex keep the
instructions that a conversation began with, so the role's have to be given again:

| CLI | How it is told |
| --- | --- |
| Claude Code | A hook that runs when a conversation is opened again prints the instructions |
| Codex | Our tools say in one sentence where the file with them is. It shows the model no more of that |
| Antigravity | Nothing to do: it reads the rules of our plugin every time |

## Messages to agents

An agent never waits in a call for others: its turn ends, so the user can talk to it at any time.
What happens meanwhile comes to it as a message, typed into its terminal once it is idle, several at
once if there are several. It says who it is from.

| To | About |
| --- | --- |
| Whoever proposed the plan | The user wants changes, with the note. A branch is ready or has failed. A branch manager asks something |
| Project manager, with the user's next message or its next call about the plan | What the user did since: merged, discarded or stopped a branch. Nothing is typed only for this |
| Branch manager | All steps are done, with their answers. A step has failed. An employee asks something. The user or the project manager sends the branch back |
| Employee | An answer to its question. What a check or a review found. Its step is sent back, with the note. Which files are in conflict |

If the one who should answer does not run, the question is the user's.

**An agent that stops without `finish`** is reminded once. If it stops again it **needs the user**. It
is not called failed: its work may well be there. The same holds for a branch manager that is idle
although it is its turn. One whose employees are at work is just idle.

**An agent that is not ready after 25 seconds** needs the user too, most likely to answer whether
its folder is trusted. **A program that ended** makes its step `Failed`.

**An agent that was lost**, because Herdr or the computer went down, is started again by the hub: the
same agent in the same folder, told that it takes over what is there. Herdr is not asked to bring it
back (`keep`), as it would come back without its role and tools, or as a bare shell. Only the project
manager is started again by the user.

What an agent has to be told is kept with the plan as a fact, such as "step `tests` has failed", and
put into words when it can be delivered. So nobody hears of something that is no longer true.

"Needs you" is never stored in the plan. It is the status of the agent, and `Branch::standing` works
out what is most urgent.

## Models, limits and tokens

The hub asks each installed CLI for its models with their efforts, and for what is left of the user's
limits (`agent_launch::models`). None of these questions uses tokens. The project manager gets the
answers with its tools, and the picker shows them. Whatever a CLI can't say is unknown, never made up.

After a turn the hub reads what an agent used from what its CLI wrote down, and keeps it with the plan
(`Plan::used`), one entry for each start. `Spent::tokens` makes one number of it, weighted as the
companies price them. From all plans it works out what is typical for a role on a model
(`Typical`), which `estimate.rs` expects a new plan to use. Without any plan yet it is a first guess,
and the chart says which of these it is.

## Terminals of the user's in a branch

**Run** and **Open terminal** start a terminal in the folder of a branch. Its labels in Herdr name the
branch and the command (`agent_hub_store::branch_terminals`), and nothing else keeps track of it, so
every window finds it, and the sidebar does not list it once more. The hub does not know it: it is no
agent. Before a branch is merged or discarded the editor ends them, after it asked the user.

## Files

```
~/.intendo/                         INTENDO_HOME moves it
  config.toml                       worktrees = "/another/place"
  agents/<name>/agent.md            for all projects
  teams/<name>.md
  projects/<project>/
    project.toml                    which folder it is, `setup`, a command for every new folder,
                                    and `run`, the command that starts the project
    manager.md                      how to plan in this project, by the user
    agents/<name>/agent.md          only for this project
    agents/<name>/memory.md         what it learned here
    teams/<name>.md
    worktrees/<branch>/branch       git branch intendo/<branch>
    worktrees/<branch>/<step>       git branch intendo/<branch>-<step>
    worktrees/<branch>/.trial       what a merge would result in, while it is checked
```

- A project is known by `intendo.project` in its git configuration. All its worktrees see it, it is
  not a file of the project, and it survives moving and renaming. Without git it is the path.
- An agent's standing instructions are, in this order: the rules of its role, its `agent.md`, its
  `memory.md` (200 lines at most), and for the project manager `manager.md`. They are given to the
  CLI as its system prompt or what it has for that, not typed as a message.
- A worktree is only removed when everything in it is committed, and a git branch only when its
  work is somewhere else. What a step leaves when it fails or is replaced is
  kept under `refs/intendo/kept/<branch>/<step>`, not in a git branch. What is never source, such as
  `__pycache__` or `node_modules`, is neither committed nor counted as long as git does not track it.
  Right after a check the folder is set back to the writer's commit; what appears in it later, which may
  be the user's edit, is kept under `refs/intendo/kept/<branch>/<step>` when the folder is removed.
- `.worktreeinclude` in the project, in the syntax of `.gitignore`, names what git ignores but every
  folder needs, such as `.env`. It is cloned where the disk can do that.
- What the project has built (`target`, `node_modules`, `.build`) is cloned into a new folder of a branch, if
  the disk can clone, so that nothing is built from the beginning.

## Starting an agent

`agent_launch::start` turns an `Assignment` into a command line, with one recipe for each CLI.

- Everything is for that session: nothing is written to the user's settings.
- Managers, reviewers and readers can't change files. That is enforced by the CLI's own permissions or
  sandbox, not asked of the model. A CLI that can't do it is not offered for the role. A list of allowed
  commands is not enough: `git diff --output` writes.
- Managers can't go around the plan: they have our tools and nothing that changes files or starts
  agents. What a CLI has built in and can't be turned off is fine if it does neither.
- Everybody in a plan has our tools and none of the user's own: no plugins, connectors or browser. Those
  would be a way around the plan, and Claude reads their descriptions with every request. Claude also
  gets a shorter list of skills, with all of their names, and a writer none of its own tools for
  publishing pages and asking the user. Measure what that saves in a terminal: with `-p` it leaves
  some of them out by itself.
- Claude has our tools in view from the start (`alwaysLoad`). It would otherwise look for them first,
  and often call them wrongly.
- Antigravity asks before it opens `.git`, also in its own folder. The file that is there in a worktree
  is allowed, and nothing more: a rule for the directory itself would keep git from writing in it.
- Antigravity has our tools only from its second turn on. So it gets a short first one, to say that it
  is ready, and the hub types the real message after it.
- What the CLI would stop and ask for goes through its hook to `intendo-agents hook`, to the hub, and
  to the user as a card with Allow and Deny. If nobody decides, the CLI asks by itself.

## Herdr inside

- The app ships Herdr's own signed release, pinned by version and checksum in the bundle
  scripts, with its licence notices.
- Order: a Herdr that already runs, then an installed `hc`, then the one inside. So people
  who use Herdr see the same agents in both.
- It runs from a copy in the data folder, never from the app bundle. An update of the app
  must not pull the program from under running agents.
