# What Intendo can do

Intendo has two modes. In **AI** you direct a team of coding agents. In **Editor** you read, write
and debug the code yourself.

## AI mode

### A project manager that plans

- You talk to one project manager per project. It answers questions and makes plans. It can't change
  files, so it never starts to work behind your back.
- It is your own Claude Code, Codex or Antigravity in its real terminal, with your subscription.
- It picks the team by the job, by the models you really have, and by what is left of your limits,
  and it says why.

### A plan that you approve

![A plan that waits for approval](./pictures/plan.webp)

- Every job becomes a chart: the branches, who leads them, their steps, what has to come first, and who
  does each step on which model and effort.
- Nothing starts before you press **Approve plan**. **Ask for changes** gets you another plan.
- You can give any place to another agent, model or effort right in the chart, also later, as long as
  that step has not started.
- The chart says how many tokens the plan will probably use, and later what each agent did use. It
  also shows how much of your limits is used.
- Look at it as a chart that you can zoom and pinch, or as a board.

### Teams that work side by side

![Two agents of one branch at work, with their manager on the right](./pictures/side-by-side.webp)

- A **branch manager** leads each larger branch: it plans the steps, hands them out and checks what comes
  back. A small job is one employee and a check, without a manager.
- Everybody who changes files has a folder of their own. Nobody is in anybody's way, and your project
  stays as it is until you merge.
- Branches that don't depend on each other run at the same time.
- You can look into every agent's terminal and type into it. Usually you talk to the branch manager in the
  panel on the right.

### Work that is checked

- **A check for each step**, such as `cargo test`. Intendo runs it, not the agent.
- **A review** by a second agent that can't change files, where the plan has one.
- Work that fails goes back to whoever did it, with everything that was found, three times at most. Then a
  manager or you decide.
- **One more check before a merge**: the checks run on your project and the branch together, in a folder
  that is thrown away. If one fails, nothing is merged, and one click sends the branch back.
- Only you merge.

### Branches that you can try

- **Review changes** shows the whole branch or only one step, also after the merge.
- **Run** starts the project in the folder of the branch. **Open terminal** opens a terminal there.
- **Push**, **Send back** with a note, or **Discard branch**.
- A new folder starts with a copy of what your project has already built, so it doesn't build from the
  beginning.

### Agents and teams that you keep

- A saved agent has a name, a purpose, a model, an effort and instructions of its own.
- It remembers what it learned about your project, in a text file that you can edit.
- A branch that went well can be saved as a team and used again.
- The project manager uses your saved agents first, and proposes a new one only if none fits.

### Your own agents

- Start any agent yourself, next to the plan: Claude Code, Codex, Antigravity, OpenCode, Grok, pi and others,
  or any command, on this computer or another one over SSH.

### Work that lasts

- Agents go on after you close the window, and are there when you open it again.
- What waits for you comes to you: which agent, what it wants, and **Allow** or **Deny** right there.
- If the computer went down, agents of a plan are started again and take over what is there.

### Nothing to set up

- Intendo finds the agents you have installed and gives each one its tools, role, folder and permissions
  when it starts it. Nothing is written into their own settings.

## Editor mode

Everything of Zed's editor: language servers, debugger, Git, terminal, search, Vim mode, extensions and
remote projects. On top of that, for writing:

- **Markdown** that looks finished while you type, with tables, images, maths and diagrams.
- **Export** to PDF, Word, HTML, LaTeX and EPUB, through Pandoc.
- **Citations** from Zotero, kept in a file of the project.
- **Links between notes**, and a small graph of the notes around the one you are in.
- **Typst and LaTeX** with a live preview, a **PDF** viewer, and **Jupyter notebooks**.
- **JSON Canvas** files, to look at.
- **Sync** of a folder with GitHub by itself, if you turn it on for that folder.

## Which agents can do what

| | In a plan | As your own agent |
| --- | --- | --- |
| Claude Code | Yes, tried for real many times | Yes |
| Codex, Antigravity | Yes. Tried outside the app, not yet in a plan inside it | Yes |
| OpenCode, Grok, pi | No: Intendo can't yet keep them to what a role allows | Yes |

What doesn't work yet is in [roadmap.md](./roadmap.md#known-limits).
