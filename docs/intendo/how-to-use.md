# How to use Intendo

## Install

You need a Mac with Apple silicon. You can write and run code without an agent.

There is no download yet, so build it:

```sh
./script/bundle-mac -i   # builds Intendo.app and puts it in Applications
```

[building.md](./building.md) says what that needs.

## Your first plan

For a plan, install and sign in to an agent such as Claude Code, Codex, OpenCode or Antigravity.
If you install one while Intendo is open, return to **Manager** to find it beside **Start**.
If it hasn't appeared yet, give it a minute and open **Manager** again.

1. **Open a project** with at least one Git commit. Branches start from committed work. If Git is missing,
   the folder has no repository or you need a first commit, the manager gets a hint with the command to run.
2. **Switch to AI**, top right, choose your project manager and press **Start**.
3. **Say what you want**, as you would to a colleague. For example:

   > Solve issues 1 and 2 in ISSUES.md, each on a branch of its own.

4. **Look at the chart.** Click the name in a box to change its agent, model or effort. An **ⓘ** beside it means
   that a saved agent runs on something else than you saved it with: point at it to read why. If the plan
   itself should be another one, press **Ask for changes**.
5. **Press Approve plan.** The line on top of the chart always says what happens now, and whether you have to
   do something.
6. **Open a branch** in the sidebar to watch its agents, or do something else. You will be told when
   something needs you.
7. **When a branch is ready**, read its changes, try it with **Run**, then check the name on **Merge into …**
   before pressing it. For a review that changes nothing, read what it found and press **Close branch**.

[demo.md](./demo.md) shows the same with pictures.

### Good to know

- The first time an agent works in a project, it may ask whether you trust the folder. That answer is
  yours, and Intendo tells you when an agent waits for it.
- A question gets an answer, not a plan.
- Do you and the project manager disagree about what your code does? Say what you saw, or "try it out". Somebody
  runs it in a copy of your project, and the answer comes into the same conversation. You find who does it in the
  sidebar, below the project manager.
- "Issue 1 is a small job" in your message saves tokens: a branch manager and a review are for work that
  is worth them.
- "Why do plans use so much here?" gets you the reason. Often it is a long `CLAUDE.md`, which each agent carries
  through all its work. The project manager can plan to move what only some need to pages of its own.
- "Somebody should try it out like a customer" adds a test to the plan. The project manager also adds one by
  itself where checks alone don't say much, such as for a command or a page.
- An agent that makes a program for the terminal can start it and see its screen and colours, before you do. It does so by
  itself. "Look at it with 80 columns too" in your request makes it try that size as well.
- What it saw last is on the page of the finished branch, with one picture for every version. Left and right switch between
  them, a click makes it large. **Comment on this** works there too, also on an earlier version.
- Ask "Why is this line here?" or "What did I decide about the footer?" The manager looks it up in the
  project's history. If nobody knows, it says so.
- You can say who should do it: "let Codex write it", "use Haiku for all of them".
- Is your computer too slow while a plan runs? Let fewer agents work at once, below the chart.

## Say what should be different

1. On the page of a branch, press **Open in editor**, or **Review changes** to see only what is new.
2. Select what you mean and press **Comment** above the file, or point at a line and press **+** beside it. With the
   keyboard: `cmd-alt-m`, or `ctrl-alt-m` on Linux and Windows. Write what should be different and press Enter.
3. To comment on what the program shows, press **Run**, then **Comment on this**, and drag over what you mean. The agent
   gets the text and a picture of it. If the code has changed since the program was started, that is said above it.
4. The list on the right says who gets what. **Show what they get** shows the exact words. Then press **Send**. What
   you sent stays in the list with how far it is, until it is done and you send something else.
5. The agent goes on in the chat that did the work, as it knows what it read and why. Press **Same chat** in that list
   for a new one, which is often cheaper and knows only the task, the last answer and the changes. Both say what they take.

You don't have to send small things: change the file yourself and save it. It becomes part of the branch, and the checks run again.
Save new files too. Files that Git ignores stay out.

## Where a merge goes

Read the name on **Merge into …**. If you start from a saved local Git branch by name, the merge
updates that branch. If your project has a different branch open, that is said below the button.

Stopping a plan leaves accepted changes in Git. To continue that work in your current branch, tell
the project manager to start a new plan from the saved commit ID and say where you want it merged.
Check the name on the button before merging.

## If a branch is not merged

Intendo tries the merge before it touches your project. If a check fails or both changed the same lines,
you see why, and you choose:

| Button | What it does |
| --- | --- |
| **Send back to sort it out** | Whoever wrote it gets the reason and what the check printed, and repairs it |
| **Try again** | Tries once more, for example after you changed something in the project |
| **Merge anyway** | Merges in spite of a failed check |

While the checks run, **Stop** leaves everything as it was, and **Merge without waiting** skips them.

## Where things are

| Place | What you find there |
| --- | --- |
| **Manager** | The project manager's terminal and the plan. **Show plan** brings the chart back |
| **Swarm** | A page for each branch: its agents, its manager on the right, and what you can do with it. The last page has your own agents |
| **Sidebar** | The project manager, what it has tried out, the branches and your own agents, each with how it stands |
| **…** at the top right | New agent, start an agent, save a branch as a team, planning notes, project memory, start another project manager, and everything you saved |

### Open points

Tell the manager or a connected chat, "Keep this question open for me to decide. Should the export
include prices?" It stays with the project even if you close the chat. If anybody can settle it, say so.

In the same chat or another one on the project, ask "What points are still open?" Answer by number,
for example "Close point 3. Include prices." The chat quotes your answer when it closes the point.

### Try the work overview

These four changes are still being tried and are off by default.
Choose **Intendo → Settings → Open Settings File** and add
`"terminal": { "agent_work_overview": true }`. If you already have a `"terminal"` section,
put `"agent_work_overview": true` inside it. Save the file to try it.

- **Waiting for you** at the bottom of AI mode shows who needs what, oldest first. Click the heading
  to fold the list. Allow or deny a request there, open an agent's terminal, or choose **View map**
  for a plan and **View changes** for a branch. For an open point, press **Done** to close it here.
  If the project manager is running, you can open its terminal from the same row and answer there.
- **While you were away** appears when you return after half an hour or more, if there is news.
  It shows results, new decisions and facts, and how many questions agents answered for each other.
  Click a result to open it or **Dismiss** to put the recap away. **3 things need you** opens the list.
- If you see **for June** beside an agent, June asked that agent to do the work.
- In a narrow window the plan goes below the terminal. If it takes the whole space, press
  **Project manager** to get back to the terminal.

## Shortcuts on the Mac

| Keys | |
| --- | --- |
| `ctrl-alt-1` | AI mode |
| `ctrl-alt-2` | Editor mode |
| `ctrl-alt-c` | Manager |
| `ctrl-alt-m` | Swarm |
| `cmd-alt-j` | Show or hide the sidebar |
| `cmd-shift-p` | Every command |

## Chats that you start yourself

A chat that you open in a terminal, in Claude Code, Codex, OpenCode, Antigravity or Grok, knows nothing of Intendo until you
connect it, once for each of them: menu **Intendo** → **Connect Your Agents…**, choose one, press Enter. That adds one
entry to its settings, and Enter once more takes it out. What you have there already stays as it is.

Every chat that you open after that knows what you have decided in a project, and can look up what was done and why, ask your
other agents, and propose a plan. When you decide something in it that holds from now on, it tells Intendo, and every other
agent knows it too. A chat that is open already has to be opened again. The first time it uses one of the tools it may ask you.

**An old chat as the project manager:** open a terminal in your project in Intendo, resume the chat there, and tell it: "Lead
this project." It gets the rules, the plans and the project memory, and goes on with what it knows from your conversation. If
another project manager is there, or Intendo can't be sure which terminal shows the chat, it
asks you first. Your chat stays open when somebody else takes over. It is told to
plan the work and leave the writing to others. If you want it to do some of the work itself, tell it so: what you say about
who does what counts more.

**Your own team:** tell the chat that leads who does what, such as: "t5 is the bug fixer." From then on you can say "send it to
the bug fixer", and that chat knows its part too. A chat in OpenCode or Codex knows it once it has answered a first request.
You can also rename it in the sidebar. `intendo-agents list` in any terminal shows who runs in which project, with these
names.

**A chat that you started somewhere else**, such as in your home folder, can lead or join too. Tell it which project you mean:
"Lead the project in ~/code/shop." Or tell the one that leads: "Take t5 in as the designer." Intendo asks you first. From
then on that chat has the history, the decisions and the requests of that project. The folder it runs in stays the same. Its
CLI has to be connected to Intendo. A chat in OpenCode or Codex has to have answered a request, or led, before another project can take it in.

## Agents, teams and notes of your own

**Save an agent:** **…** → **New agent…**. Give it a name, what it is for, what it runs on, and its
instructions. The project manager will use it where it fits.

**Save a team:** open the page of a branch that went well, then **…** → **Save as team…**.

**Tell the project manager how to plan here:** **…** → **Planning notes**. For example: "Always add a review
by Codex to changes in `billing/`."

**See what agents learned about the project:** **…** → **Project memory**. Edit or delete lines as you like. What you decided
yourself says so.
Comments in both files, `<!-- like this -->` on lines of their own, are for you: agents don't get them.
What you decide about one branch is kept with the branch: tell its manager.

Intendo keeps project decisions and facts in `~/.intendo/projects/<project>/memory.md`.
When Git is available, Intendo saves the history of that file alone on this computer in `.history`.
To see what changed, run `git --git-dir=.history --work-tree=. log -p -- memory.md` in the folder containing `memory.md`.

All of it is plain text in your home folder:

```
~/.intendo/
  agents/<name>/agent.md            an agent for all projects
  teams/<name>.md
  projects/<project>/
    project.toml                    `setup` for new folders, `run` for the button Run
    manager.md                      your planning notes
    memory.md                       what agents learned about the project
    agents/<name>/agent.md          an agent for this project only
    agents/<name>/memory.md         what it keeps in mind for itself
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

## Editing

Editor mode has three views on the left. **Open** shows the functions and types of the file you are in:
click one to go there. Below are the files that you pinned or haven't saved, and **All open files** opens
a list you can filter. **Project** is the folder, **Changes** is Git. If the column is closed, menu
**View** → **Open Files** brings it back.

Click the file name in the title to find a file, or the function name to find a symbol in this file.
The arrows take you back to where you were. In a split, the title follows the pane you type in.
Switching panes keeps the code and tabs in place.

Open **…** in the title for search, splits, **Selection** and **Editor controls**. The menu also
offers preview or **Run code** when available. Use the arrow keys and Enter to choose an action.
Escape returns you to the editor.

Tabs show file icons by default. Choose **…** → **Hide tabs** to list every open file in **Open**.
Each split keeps its path above the code so you can still tell the files apart. **Show tabs** brings
the tabs back. Both choices are saved in `tab_bar.show`.

## Writing

Open a Markdown file in Editor mode and write. The **Document** menu has headings, citations, the note
graph, export and sync. For citations Zotero has to run, with "Allow other applications on this
computer to communicate with Zotero" ticked in its advanced settings.

## When something is stuck

| What you see | What to do |
| --- | --- |
| An agent **needs you** | Open it. Most often it asks whether to trust the folder or to allow a command |
| "This was changed meanwhile" | Read the plan or branch again. Your click applied to the earlier version, so nothing was decided |
| "Not merged" because of your own changes | Commit them or put them aside, then **Try again** |
| A step **failed** | Its branch manager was told, or you were. Send the branch back with a note, hand the step over to another agent, or ask the project manager for another plan |
| A subscription is used up | Work goes on when the allowance is new. If the agent asks about a model's limit, open its terminal. You can also hand the step over to another agent |
| An agent is stuck, or not up to its step | Click the agent in the step's card, choose another one and press **Hand over**. The work so far stays |
| "Intendo was updated" in place of your agents | Press **Reopen Intendo**. The agents and plans go on meanwhile |
| "Your agents can't be reached" | The reason is below it. Intendo keeps trying by itself, or press **Try again** |
| The plan has used its tokens | What has begun is finished. Press **+** beside the tokens below the chart to let it go on |
| The project manager works on the wrong thing | Say so in its terminal, or **…** → **Start another project manager…** |
| You want everything to end | **Stop plan** below the chart. Closing the window does not stop any agent |
