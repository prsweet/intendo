# Product

**Direct the agents. Own the code.**

Intendo is for people who let agents write code and still read, change and debug it
themselves. They bring one thing: the command line agent that they already pay for.
Claude Code, Codex, Antigravity and OpenCode can work in plans; Grok, pi and others run as agents of the user's own
until Intendo can give them its tools. Everything else is inside.

## Nothing to set up

Intendo finds the command line agents that are installed and gives each one its tools, role,
instructions, folder and permissions when it starts it. The user never edits a settings file,
connects a tool server, copies a command or prepares a folder, and nothing is left in their
own settings. The one thing that stays theirs is signing in to their agent and answering its
question whether to trust a project: the app says so when that is what an agent waits for.

## Two modes

- **AI** — you steer.
- **Editor** — you code. Nothing of the agents is in the way.

## The tree

```
Project manager            one per project, plans everything
├── Branch manager         one per branch or pull request, plans that branch
│   ├── employee           does one step
│   └── employee
├── Branch manager
│   └── employee
└── employee               a small job needs no branch manager
```

- **Managers plan, they never write code.** That is not a request to them: they can't.
- **Nothing starts before the user approved the plan**, which is shown as a chart. In it the
  user can give any place to another agent, on another model or effort. Later too: whoever comes next
  goes on with the work that is there.
- **A small job is one employee and a check.** A branch manager and a review have to be worth what
  they use: everybody more reads the project once more.
- A branch manager may change its own branch without asking, with as many employees at once as
  the user approved. A change to the plan itself is approved again.
  A new question to a running chat always needs the user's approval in the chart.
- Employees can't start agents. Three levels and no more.
- Every one of them is the real command line agent in a terminal that the user can look at and
  type into.
- **Only the user merges.**

## What happens

1. The user tells the project manager what they want.
2. A question gets an answer. If reading can't settle what the code does, or the user says that it
   behaves otherwise, the project manager has it tried out: a runner does it in a copy of the project
   that is thrown away, and the answer comes into the same conversation. That needs no approval, as
   nothing comes of it but an answer. Everything else gets a **plan**, however small it is: a chart of
   branches, who leads them, their steps, and what has to come first.
   The manager picks the team by the job, by the models that the installed CLIs really have,
   and by what is left of the user's limits, and says why. The plan says how many tokens it will
   use, with and without branch managers.
3. The user changes who does what right in the chart, and approves or cancels. "Ask for changes"
   is for a plan that should be another one.
4. Branches that don't depend on each other run at the same time. Everybody who changes files
   does it in a folder of their own, so nobody is in anybody's way, and the user's project
   stays as it is. The user limits how many agents work at once and how many tokens the plan may
   use. If a subscription is used up, the work on it waits for it.
5. Work has to pass its check, such as `cargo test`, and its review. If it does not, it goes
   back to whoever did it, three times at most. After that a manager or the user decides.
6. Whatever passed goes into the branch, one commit for each step.
7. A branch that is done is **ready**: the user reads the changes, runs it, merges, pushes or
   sends it back with a note.
8. Before a merge reaches the user's project, the checks run on what it would result in. If one
   fails there, nothing is merged, and the user sends the branch back or merges anyway.

While it goes on, the chart says in a sentence what happens now and whether the user has to do
something, and shows what each agent has used.

**Trying a branch.** **Run** starts the project in the folder of the branch, and **Open terminal**
opens an empty terminal there, both on the page of the branch. What starts the project is asked once,
with a guess from the project's files. A new folder comes with a copy of what the project has built, so
that nothing is built from the beginning.

**Reading what changed.** All of a branch, also after it is merged, or only what one step changed.

**Going through a branch.** **Open in editor** shows its files, with what the branch changed marked. Once nobody works in
it any more, the user can edit them like their own.

**Commenting.** On lines, or on a part of what the running program shows. Each comment goes to the agent that wrote it,
and the list says who that is, whether that is a guess, whether they still know their work, and about how many tokens it
takes. The user can give it to somebody else, and read exactly what each agent will get. All are sent together. The
managers are told, and don't have to do anything.

## Where to look

- **Manager.** The project manager's terminal, and the chart beside it.
- **Swarm.** One page for each branch: its employees side by side, and on the right a small panel
  with the branch manager to talk to, and what to do with the branch. A last page has the
  user's own agents, which are in no plan.
- **Sidebar.** The project manager, the branches and the user's own agents, each with how it
  stands. A branch shows whatever is most urgent in it.

Whatever needs the user comes to them, wherever they are in AI mode: which agent, what it
wants, and a way to answer. A command that an agent wants to run is allowed or denied right
there.

## Saved agents

A saved agent has a name, a purpose, a command line agent, a model, an effort and its
instructions, and it remembers things about a project. The project manager uses the saved ones
first and proposes a new one only if none fits. Once approved, that one is saved too. A branch
that went well can be saved as a **team**: its manager and steps, to be used again.

All of this is plain text that the user can read and edit, in `~/.intendo`, and not in the project.

## Rules

- **Nobody installs Herdr**, Node or anything else for this. If it is needed, it ships
  inside.
- None of the user's settings of any command line agent are changed. What an agent needs is
  given to it for that one session. The one exception is a chat that the user started without
  Intendo: once the user presses **Connect** for a command line agent, Intendo adds one entry for
  its tools there, and nothing else. One click removes it.
- Agents outlive the window. Closing the app never stops work; stopping an agent is always
  a choice of its own.
- Work that is not saved is never deleted.
- What an agent says is information. Only the user gives permission.

## Not now

Phone app, cloud machines, accounts, plans across projects, agents on a schedule, a chat box of
our own for the managers, copying agents and teams into the project to share them.
