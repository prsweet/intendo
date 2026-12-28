# What Intendo can do

Intendo has two modes. In **AI** you direct a team of coding agents. In **Editor** you read, write
and debug the code yourself.

## AI mode

### A project manager that plans

- You talk to one project manager per project. It answers questions and makes plans. It can't change
  files, so it never starts to work behind your back.
- **It has things tried out.** When you say the code behaves otherwise than it thinks, it doesn't argue from
  reading: a runner starts your project as it is at that moment, also what you have not committed, in a copy that
  is thrown away. You get a yes or no in the same conversation, with what was run and what came. In our
  trials that took about 15 seconds on a small model. Click its row in the sidebar to watch it; when it is done
  you are back with the project manager.
- It is your own Claude Code, Codex or Antigravity in its real terminal, with your subscription.
- It picks the team by the job, by the models you really have, and by what is left of your limits,
  and it says why.

### A plan that you approve

![A plan that waits for approval](./pictures/plan.webp)

- Every job becomes a chart: the branches, who leads them, their steps, what has to come first, and who
  does each step on which model and effort.
- Nothing starts before you press **Approve plan**. **Ask for changes** gets you another plan.
- You can give any place to another agent, model or effort right in the chart. Also a step that has begun,
  for example when its agent is stuck: press **Hand over**, and the next one goes on in the same folder.
- The chart says how many tokens the plan will probably use, and later what each agent did use. It
  also shows how much of your limits is used. If your project's `CLAUDE.md`, `AGENTS.md` or `GEMINI.md` is so
  long that it makes every agent expensive, it says that too.
- **Limits for the whole plan**, below the chart: how many agents work at once, and after how many tokens
  nothing new starts. Change them at any time, also while the plan runs.
- If a subscription is used up, the work on it waits and goes on by itself when it is new. The chart says
  what a branch waits for, and you can give it to another agent instead.
- Look at it as a chart that you can zoom and pinch, or as a board.

### Teams that work side by side

![Two agents of one branch at work, with their manager on the right](./pictures/side-by-side.webp)

- A **branch manager** leads each larger branch: it plans the steps, hands them out and checks what comes
  back. A small job is one employee and a check, without a manager.
- A step can use an answer you already have or ask a running chat for advice. You see the question
  before you approve the plan. The chat answers in words and the employee does the work.
- Everybody who changes files has a folder of their own. Nobody is in anybody's way, and your project
  stays as it is until you merge.
- Branches that don't depend on each other run at the same time.
- Everybody who works is in the chart. Nobody in a plan starts helpers of its own that you don't see.
- You can look into every agent's terminal and type into it. Usually you talk to the branch manager in the
  panel on the right.

### Work that is checked

- **A check for each step**, such as `cargo test`. Intendo runs it, not the agent. A manager can't forget it.
- **A review** by a second agent, where the plan has one. It reads the changes and runs what it wants, in a
  copy that is thrown away.
- **A test** by an agent that uses the result the way you would, also in a copy. It finds what all checks miss:
  in a trial, that the first example in the README did not work. The manager hears of it, and asks you if it
  is about more than the branch.
- Work that fails goes back to whoever did it, with everything that was found, three times at most. Then a
  manager or you decide.
- **One more check before a merge**: the checks run on your project and the branch together, in a folder
  that is thrown away. If one fails, nothing is merged, and one click sends it back to whoever wrote it.
- Only you merge.

### Branches that you can try

- **Review changes** shows the whole branch or only one step, also after the merge.
- **Open in editor** opens its files, with the changes marked. You can edit them.
- **Comment on a line**, or on a part of what the running program shows. Your comments go straight to the agent that wrote
  it, all at once, and you see before what that will take.
- **Run** starts the project in the folder of the branch. **Open terminal** opens a terminal there.
- **Push**, **Send back** with a note, or **Discard branch**.
- A branch that was only to read, review or test something offers no merge: you read what it found, send it back with a
  question, or close it. A pull request that you had reviewed is never merged by that. A branch planned after it
  is told what was found, so one can review and the next can repair.
- A new folder starts with a copy of what your project has already built, so it doesn't build from the
  beginning. The next step goes on in the folder of the one before it, with everything that is built there.

### Agents and teams that you keep

- A saved agent has a name, a purpose, a model, an effort and instructions of its own. A manager who wants it on
  another model or effort for a step has to say why. Such a step has an **ⓘ** beside its agent.
- What agents learn about your project is kept for all of them, in a text file that you can edit.
- What you decide about a branch stays with that branch, and everybody who starts on it is told.
- A long conversation that gets shortened loses none of that. Intendo keeps it, and the agent asks for it, in
  every CLI in the same way.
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
remote projects. Around it, Intendo's own window:

- **Open** on the left shows the outline of the current file, then your pinned and unsaved files.
  The outline gives names and line numbers for functions, types, fields, file-level variables and headings.
  It keeps nested functions and leaves out local variables.
  If you hide the row of tabs, all open files are there, each with its own outline.
- **The title** shows the folder, file and current function. Its **…** menu acts on the pane you
  are using. In a split you can switch panes without shifting the code. Tabs show file icons by
  default. With tabs hidden, each split keeps its own path.

And for writing:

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
| Codex | Yes. A whole plan was done with it, managed by Codex too | Yes |
| Antigravity | Yes, once you have trusted the project in it. Not yet tried in a whole one | Yes |
| OpenCode | Yes, on macOS. A whole plan was done with a free model | Yes |
| Grok, pi and others | Not yet: Intendo can't give them its tools for one start | Yes |

What doesn't work yet is in [roadmap.md](./roadmap.md#known-limits).
