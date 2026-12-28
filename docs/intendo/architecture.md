# Architecture

```
 Agents' CLIs ─(MCP)─ intendo-agents ─┐        ┌─ Herdr (hc) ── agents in terminals
 Their hooks ──────── intendo-agents ─┼─ hub ──┼─ git worktrees in ~/.intendo
 Editor ────────────────── (socket) ──┘        └─ SQLite: plans, requests, chats
```

**The hub decides, the rest shows and asks.** One hub runs per Herdr, started on demand by
`intendo-agents hub`. It outlives the editor, so a plan goes on while the app is closed. The tree is
stored there and nowhere else. The chart, the sidebar and the Swarm draw what it says. Nothing
is ever guessed from a folder, a name or who started which terminal.

**An update reaches those who already run.** A new hub takes the place of the old one, and the tools
of an agent become their new version as soon as no call is open (`agent_tools/src/input.rs`): the same
process and connection, as a CLI starts its tools only once. The editor can't do that. If the new hub speaks
another `PROTOCOL`, an open window has to be reopened. `agent_hub_store::problem` knows that, and everything that
shows agents asks it.

| Part | Crate | Owns | Must not |
| --- | --- | --- | --- |
| Contract | `agent_hub_client` | The calls (`protocol.rs`), what the hub says about a project (`project_state.rs`), the tree (`plan.rs`, `plan/`), roles with their instructions (`role.rs`, `roles/`), who has which tool (`tool.rs`) | Decide anything |
| Rules | `agent_hub`, `core` | Who may do what, delivery, running plans | Touch files, clock, processes, sockets |
| Doing | `agent_hub`, the rest | Carrying out the `Effect`s of `core` | Decide anything |
| Folders and git | `agent_worktrees` | Making, committing, joining and removing the folders of branches and steps | Know plans or agents |
| Files of the user | `agent_files` | `~/.intendo`: agents, memory, teams, notes | Know the hub |
| Starting | `agent_launch` | What has no common way in all CLIs, one file each: arguments, models, what keeps it from writing | Know plans |
| Tools | `agent_tools` | What an agent can call, answering hooks, and the program that an agent looks at | Keep anything that has to last |
| Editor's link | `agent_hub_store` | One connection, one entity per project | Draw |
| Chart | `plan_view` | The chart, the board, and what can be done with a branch | Know the panel |
| Going through a branch | `agent_review` | The folder of a branch as files: the bar above each, comments, the program that runs there | Decide who may be asked |
| Choosing an agent | `agent_picker` | Agent, model and effort, the same everywhere | Know plans |
| Connecting | `agent_connect` | The window in which the user connects a CLI. What is written where is decided by `intendo-agents connect` (`agent_tools/src/connect.rs`), which works without a window too | Write settings itself |
| Herdr | `hc_client`, `hc_terminal` | The socket to Herdr, terminals, finding and starting it | Know plans |
| AI mode | `agent_ui/src/agent_panel/herdr/` | Manager and Swarm, wiring the above | Hold rules that the hub should hold |
| Sidebar | `sidebar/src/herdr_agents.rs` | One row for each manager, branch and own agent | |

## Who may do what

An agent's **seat** says where it is in the tree: project manager, branch manager of a branch,
employee of a step, or none if it is the user's own. The hub knows it from the terminal that a call
comes from and checks it on every call. The tools that an agent is offered follow from its `Role`,
so a wrong call is rare, and it is refused all the same.

**Each tool is declared once**, and one that is declared only in part does not build:

- `Tool` in `agent_hub_client/src/tool.rs` has its name, the roles that have it and whether it only reads. The hub, the tool
  server and the permissions that a CLI is started with all go by that.
- `definition` in `agent_tools/src/tools/definitions.rs` ties it to its words and to an `Input`, by who asks (`Audience`). The
  schema, reading the call and doing it (`Input::run`) all come from that one type. What can have more wrong with it than
  its form is a `Draft`: only what it becomes once it is checked can be carried out.
- `calls!` in `agent_hub_client/src/protocol.rs` says beside each call who may make it: anybody, only the user, or every
  agent with a certain tool. `Hub::call` checks that before anything else. A call itself checks only what it is about, such
  as whether a branch is the caller's own.

A chat of the user's own can take the seat of the project manager with `lead_project`, at once if it is empty, and with the
user's answer in the window if it is not (`core/permissions.rs`). It is written down as adopted (`SavedHub::adopted`), and
`Core::end_terminal` never ends such a chat, whoever leads now. Its tools change while it runs, so what a CLI is told only
once, at the start, has those of a project manager in it too.

**Which terminal a chat is in** can't be read from `HC_TERMINAL_ID`. OpenCode and Codex run the tools of all chats in one
service in the background, which has the variables of the chat that was opened first and goes on when that one is closed. So a
chat of the user's own is in a terminal only if its tools run in the session of that terminal (`agent_tools/src/hub_link.rs`).
All others are assistants: they may look things up, ask and propose. What Intendo starts itself is believed, with a role or
without one (`OWN_TOOLS_VARIABLE`), as its tools are for that chat alone.

An assistant becomes known by its first answer (`core/chats.rs`). The number of a request that is typed into its terminal has
letters behind it, such as `7-k3f9` (`RequestNumber`). Everybody can look up the 7, but the letters stand in that terminal
alone, so the conversation that gives them back is the one there. From then on that terminal belongs to it: it has its name
and its part, and what it asked before gets its answer there. The letters are no secret, they only keep an agent from
answering for another one by mistake. If the user opens another chat in the terminal, the next answer shows that. An answer to
an older request shows nothing, as somebody else may be there by now. Only the user says which chat **leads**: they are asked
in the terminal that shows it, and no answer changes that.

The seat itself belongs to the terminal: whichever chat the user starts there later leads too, as the window shows that
terminal as the project manager.

**A terminal belongs to the program that started its tools first** (`agent_tools/src/terminal_owner.rs`), until that program
ends. A second AI that a chat runs in its own shell has the same variables and the same session, but another program started
its tools, so it is an assistant and can't answer or lead for the chat. All tools of the same program are the chat, as a CLI
starts new ones before it closes the old ones. If the owner can't be found out, everything goes on as if there were none.

**The name and the part of a chat of the user's own** (`core/names.rs`) are labels of its terminal in Herdr, so they stay
when the window is closed or the hub starts again. `Terminal::party()` prefers that name, and so does the sidebar, where
renaming a chat is the same call (`agent.name`). Only the user and whoever leads may give one, as it decides who gets a task
that is meant for somebody else. So a name is free only if nobody in the project has it and it is nobody's address.

**Where a chat belongs and where it runs are two things** (`core/membership.rs`). It runs in the folder that its CLI was
started in, often the home folder. It belongs to the project of that folder, unless the user has allowed it into another
one, which is a label of its terminal too. Rules, history, memory, requests and plans go by where it belongs
(`Terminal::project`, `Core::place_of`). By where it runs (`Terminal::runs_in`) go only the chats of a service, which are
recognised by the folder of their tools, and the look for files that two agents change. It may write nowhere else than before.
When it moves, the hub sends its tools the other project (`Change::Moved`). Nobody moves who has an open request or plan, or
leads. Who joins has to be known: otherwise it would be asked here and still work with what is known there. All of
that is checked when it is asked for, and again when the user has answered (`check_invitation`).

A refusal says what is wrong and what is allowed, so that an AI can correct it.
`plan.decide`, `plan.choose_agent`, `manager.start`, `project.save_run` and `permission.answer` are the
editor's alone. This is what makes approval the user's.

## How a plan runs

**Proposed.** `plan.propose` is checked: ids, `after` without circles, a review names a step that
writes, a test names the steps whose result it tries, every agent is saved or new, its CLI is installed
and suited for the role, at most 12 branches and 20 steps in each. A newer proposal of the same agent replaces the older one.

**Approved.** New agents are saved, and are saved agents from then on. One that has several steps is
saved with the model and effort of the first, and the others keep theirs. The project manager is told
what the user approved differently. Then every branch starts whose `after` are all ready or merged.

**A branch starts** with a folder of its own, from its `Base`, or from the branch it builds on. If
it has a manager, that one is started there with the goal. If not, its steps run as they are.

What the user wants about who does the work ("let Codex write it") is the branch's `staffing`. Only
the branch's manager is told, because an employee would take it for its own task. So a branch without
a manager is refused if it has any.

**A step starts** when everything in its `after` is done and fewer than `limit` employees of the
branch are at work, if the [limits of the plan](#limits-of-a-plan) allow it.

| | Works in | Started when |
| --- | --- | --- |
| Write | A folder of its own, made from the branch as it is then | The steps before it are done |
| Review | A copy of the folder of the step it reviews | That step is `InReview` |
| Test | A copy of the folder of the branch | The steps before it are done |
| Read | The folder of the branch | The steps before it are done |

**A writer calls `finish`:**

1. Everything in its folder is committed to its own git branch.
2. If the branch has got new commits meanwhile, they are brought in. If both changed the same
   lines, the files keep both versions, marked, and the writer is asked to sort them out.
3. The check runs, if there is one (`Checking`).
4. The reviews start, if there are any (`InReview`).
5. If the branch moved during the review, 2 and 3 again.
6. The work goes into the branch as **one commit** with the title of the step (`Done`). The agent is
   ended and its git branch removed. The next step of the branch goes on in the folder, with everything
   that was built there (`core/endings.rs`, `free_folder`). If none waits, the folder is removed.

So whatever is in the branch has passed its check together with everything else in it.

A check or review that finds something sends the step back to `Working`, with everything that was
found in one message, and `returned` goes up. The fourth time it is `Failed`. When the writer
finishes again, the same reviewers look again.

**Whoever judges gets a copy** (`agent_worktrees::copies`, `core/judging.rs`). A review or a test may run, write
and break anything in it, in every CLI, and nobody gets any of that. The copy is a commit of its own beside
the branch, with what the project has built. The first message shows what is new in it. When there is something
new to judge, the same folder is reset to it, and the agent is shown only what is new since its last look. The
copy goes when the step under review is accepted, or with the folder of the branch.

**What a test finds** is for the branch manager, who sends a step back or plans another one. Without a
manager it goes back to whoever wrote last, at most three times, and after that the branch is ready and
its report says what was found. A test is done again by itself when a step that it tried is done again, or
when it had found something and the branch got anything new. So another test by the same agent is refused until
then (`core/judging.rs`, `repeated_by`).

**Something is tried out** for the project manager (`project.try_out`, `core/try_out.rs`), outside of any plan:
whether one sentence is so in the project as it is now. The `Runner` gets a copy of the project with what is not
committed (`agent_worktrees::copy_project`), and answers yes, no or unclear. Inside the hub that is a plan with
one test, so the seat, the copy, the limits, what it used and going on after a restart are the same as for a
step. Nobody else sees a plan in it: the app gets it in `ProjectState::try_outs`. There is one at a time in a
project, and another one takes its place.

**The user chooses another agent** for a step or for the lead of a branch (`plan.choose_agent`), and a branch
manager who changes its steps later keeps to it. That is possible until the work is handed in, also when
whoever has it hangs at a question, waits for a limit or has failed. The next one starts once the one before
is gone, as two must not write in one folder. It gets the same folder and what the one before was told, just
as after a crash. The chart gives work that has begun away only with a button, as a choice alone would end
somebody.

**A change to a running plan** leaves alone what is the same, starts again what is different and ends who
is no longer needed. `Step::follow` decides which it is, for the chart and for the hub. The same work for
somebody else goes on. If the project manager leaves out the steps of a branch that has a manager, they stay:
they are that manager's. Another goal makes such a branch work again.

**A branch is ready** when its manager calls `finish`, which is refused before all steps are done.
Without a manager, when all steps are done. Its manager stays until the branch is merged or closed, so
the user can talk to it.

**A step that writes names its check**, or says with `no_check` that nothing can be run for it. The tool
refuses it otherwise: in a trial a manager forgot it, and a branch that broke the project was merged.

**A branch that can't be merged goes to whoever wrote it**, not to its manager: to the step whose check
failed on the project and the branch together, or to the one that wrote last if both changed the same
lines. Its folder gets what is new in the project first. The manager hears of it when that is done, sees
what was changed, and says whether it is right, so nobody reviews it again. Sent back for any other
reason, a branch goes to its manager, who plans what is missing.

**A comment goes straight to whoever wrote the code** (`plan.send_comments`, `core/comments.rs`), and the managers are
only told.

- Every try at a step is kept as an `Attempt`: its commit, its agent and its conversation. Who wrote a line is what
  `git blame` says, looked up in those commits. No line numbers are kept, as they are wrong after the next change.
- If that finds nobody, it is whoever changed the file, or else whoever wrote last. `AuthorReason` says which, so the
  user sees when it is a guess, and can choose somebody else. For a picture whose words nobody in the branch wrote, the
  user has to choose, unless only one agent has written anything there.
- Whoever did a step goes on with it in the same conversation, also where somebody new would take fewer tokens
  (`Plan::again`): only they know what they read and why they did it that way. Somebody new begins if that conversation is
  gone, belongs to another agent or CLI or is nearly full, or if the user chooses it for a comment. The user sees what both take.
- What a conversation used is counted from when the terminal was made, as it holds what earlier ones used too.
- Each time is a `Correction` with what was expected, what it used, how long it took, and how many comments the user had
  given to somebody else. That is all there is to measure by. There are no events.
- Work goes on after it was handed in when a comment came late, a check failed or a review wants changes. What was said
  about it before is kept (`Talk::said`), as others read nothing but the answer.
- What the user said and decided, and which check passed on which commit, stays with the plan for good (`core/past.rs`).
  Only what was typed in Intendo counts as said by the user. What the user typed into the terminal of an agent is not known
  to the hub: whoever plans quotes it with the plan (`user_asked`), and it is shown as a quote. A merge says that it was checked
  only if git merged exactly what the checks ran on. When a step gets another task, that is written down too, as what
  was said before is not about the new one.
- `history` answers from the plans (`core/history.rs`), and from git for a line or an exact text (`hub/history.rs`), which is read
  outside of the hub's own loop. A commit that a step has recorded is proof. The title of a step in a commit is only
  "possible". It gives no more than about 500 tokens, except for one job by its id. The facts of the project that share words
  with the job come first, as the reason for something is often no part of the job that did it.
- What the user edited in the folder is committed as theirs before anybody goes on (`keep_edits`), and the checks run
  again before a merge.

**The files of a branch** are a workspace like any other. `agent_review` finds the branch by the folder, so it doesn't
matter how that was opened. While agents work in the folder its files can be read and commented on, and not edited.

- Comments are kept by the editor until they are sent (`BranchComments`), and are still there after a restart. A comment
  finds its lines again by the lines around them, as a file has many that read the same. If those are gone too, it says
  that the code has changed.
- A comment keeps its id until its words change (`Comment::id`), so one that is sent again after a crash arrives once.
- What the user has begun in a branch and not sent or saved is known to every window (`UnfinishedWork`), as it can be
  merged from another one.

**A picture of a program** is drawn from the letters in its terminal (`agent_review::screen`) and not taken from the screen
of the user. It needs no permission, and has nothing in it but that program. It is in the folder that git has for the branch:
every agent may read there, it never becomes part of the branch, and git removes it with the branch.

**What is new in a branch** is told by `BranchPlace::started_from`. It moves along when the branch takes in
what the project got since, so that is not shown as the branch's own work.

**Where a merge goes.** With a local Git branch in `starts_from`, the work goes back to that branch,
even when the project has another one checked out. With a commit ID, tag, pull request or no base,
it goes to the branch checked out when the folder is made. If the work builds on open branches with
changes, it inherits the first one's destination instead. The hub tells the manager the resolved
`BranchPlace::into` when the branch is ready and when it is merged. `check_plan` also shows it.

**The user merges.** A merge can take time, so the ready branch records how far it is (`Merging`).

1. `Checking`: the checks of all its steps run on what the merge would result in, in a folder
   `worktrees/<branch>/.trial` that is thrown away afterwards. A check that passed on this very work
   does not run again if the project has nothing new. The user can stop it, or merge without waiting.
2. `Joining`: git merges, but only if the project is still at the commit that was tried. Otherwise it
   is tried again.
3. `Refused`: a check failed, both changed the same lines, or the user's own unsaved changes are in the
   way. Nothing in the project was changed. The user can send the branch back, try again, or merge in
   spite of a failed check. Whoever is sent the branch gets the reason and what the check printed, and
   the next writer gets the newest state of both.

**A branch that changes nothing is closed, not merged.** `Branch::only_looks` says so: none of its steps
writes. Merging or pushing it is refused, since what is in it is what it started from, such as somebody's
pull request. The user reads it and closes it (`BranchDecision::Close`, then `BranchState::Finished`). Its git
branch goes too, as nobody added anything to it. A step that writes makes it a branch like any other.
A later branch gets what was found in its first message (`first_words.rs`), and never the files
(`Plan::builds_on`): merging the repair would else merge the pull request as well.

After a merge the folder, the git branch and the manager are gone. The branch keeps its report, its
list of changed files, the destination and the merge commit. Older plans may lack the destination.
The plan is `Done` when all its branches are merged or closed.

**Stopping a plan** ends its open branches without merging them. For a dropped branch, `check_plan`
shows the last accepted commit of each step. A step interrupted during a correction can still have
an earlier accepted commit. Its unfinished edits are kept separately.

## What an agent knows

Nothing that counts is only in a conversation. A CLI that runs out of room sums it up, and the user can clear it
or open an old one in the same agent, such as with `/resume`. The hub keeps this:

| What | Where it is kept | Who is told |
| --- | --- | --- |
| Its rules: of its role, of the saved agent, and what it knew at the start | The folder of its start (`agent_launch::rules_path`) | That agent |
| The task or goal, and the last five messages | With the plan (`Talk`) | Whoever has that place in the plan |
| What holds on one branch: decisions of the user, and what does not work | With the plan (`Branch::notes`), at most 30. It goes with the branch | Everybody who starts on the branch, and whoever proposed the plan once the branch is ready |
| What holds for the project | `projects/<project>/memory.md` | Everybody who starts in the project, and every connected chat that calls `my_work` |
| What one saved agent keeps in mind | Its own `memory.md` | That agent |

**Two tools do all of it, the same in every CLI.** `remember` writes the last three; the agent says what the fact
is about, and takes back one that is not true any more with `instead_of`. Whoever is told facts is told that too,
as a fault that a tester notes is often repaired minutes later. On a branch only its manager takes one back, as
what the user decided is among them. If two facts differ, the later one counts. What the user decided says so, with the
day and their words, as nobody who comes later could tell it from what an agent found out. An agent can take its own
conclusion for a decision, so it has to give the words, and the user finds them in the project memory. `my_work` gives everything in the
table back, as it is now. A chat of the user's own has no rules and no task, and gets what is known about the project. What the user writes between `<!--` and `-->` in these files is left out
(`agent_files::notes`).

**A fact is told with what the code has lost since** (`agent_hub/src/facts.rs`), such as "Not in the code of the project's own
folder any more: `old_name` since 2026-12-26 (6f6681b)". Git says that, and no model: something that the fact quotes was there
within the last year and is not in the newest commit. A branch may still have it. Whether the fact is still true is for whoever reads it, who can take it back. It is looked up when a project
is opened, when somebody is told the facts and after every merge, in the background. So whoever asks at that very moment
is told what was found the last time.

An agent can't tell that its conversation was shortened. It can see whether its task is there. So the rules of
its role name the words that the task begins with, and say to call `my_work` if they are not in the
conversation. What our tool server says about itself (`instructions` in MCP) and the description of the tool say
it too, for a conversation without the rules. Claude goes by those alone. Codex shows them to its model, which
did not act on them (gpt-5.6-luna, 26 Dec 2026). No CLI has a hook or a file of its own for this.

What the role may do holds in any case, because the CLI is held to that from outside.

## Messages to agents

An agent never waits in a call for others: its turn ends, so the user can talk to it at any time.
What happens meanwhile comes to it as a message, typed into its terminal once it is idle, several at
once if there are several. It says who it is from, so that nobody takes what another agent wants for what the
user wants.

| To | About |
| --- | --- |
| Whoever proposed the plan | The user wants changes, with the note. A branch is ready, with its notes, the check that passed on it, who tried it out and what it changes as it is now, or has failed. A branch manager asks something |
| Project manager, with the user's next message or its next call about the plan | What the user did since: merged, closed, discarded or stopped a branch. Nothing is typed only for this |
| Branch manager | All steps are done, with their answers and what was changed. A step has failed. An employee asks something. The user or the project manager sends the branch back |
| Employee | An answer to its question. What a check or a review found. Its step is sent back, with the note. Which files are in conflict |

If the one who should answer does not run, the question is the user's.

**Changes come with the message** (`core/changed.rs`), because a manager that has to look them up needs two
to four requests more, and each of them carries its whole conversation. A branch manager gets up to 8,000
characters, the project manager 2,000, as the user reads that conversation too. Files that don't fit are
named. Nobody gets the same change twice.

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

## The chat of the user with a manager

The user can write to the manager of a project or of a branch in Intendo, and gets the answer there (`core/user_chat.rs`,
[`ChatMessage`](../../crates/agent_hub_client/src/user_chat.rs)). It is the same for every CLI, because nothing of a CLI is read
for it: what the user writes (`WriteToManager`) is typed like every other message to an agent, and the manager answers with the
tool `tell_user`. The words it writes into its own terminal are not shown in the chat.

- **The chat belongs to the seat**, not to the terminal or the conversation. A new manager is told what was said last and gets what
  the one before left open. `my_work` gives it back to one whose conversation was shortened. A manager that has left its branch is
  started again for a message.
- **Each message says what became of it** (`MessageState`), so an editor only has to draw it. Who is getting it is saved before it is
  typed. So one that may have arrived is never typed again by itself. It is named with the next one, or when the manager
  hands in its branch.
- **What a manager changes in a plan is an answer too**: a proposal, other steps, work that it sends back. Whoever ends their turn
  without an answer is reminded once. After that the message says that none came, and the user can look into the terminal.
- **A manager that waits for something has not answered yet**, whatever it says in between. The hub knows that from what is open: a
  try-out, a request, a question to its own manager. No model has to say so.
- **Nothing is approved here.** A "yes" is a message like any other. Plans, permissions and merges have their buttons.

`ProjectState::chat_with` has the messages, and `Change::Chat` each new or changed one. Employees have no such chat. The
hub gives it to the editor alone.

## Limits of a plan

`agent_hub_client/src/budget.rs` has the rules, so that the hub that holds work back and the chart that
says why go by the same ones.

| What | How it holds |
| --- | --- |
| `Budget::at_once`, 6 at first | So many agents of all branches together. A branch that has begun gets on first and keeps a place, so what was started is finished before something new begins |
| `Budget::tokens`, twice what is expected at first | Nothing new begins once they are used. A change that the user approves adds what it needs |
| The user's subscription | Nobody is started or written to on a CLI that says nothing is left. A limit of one model (`Limit::only_models`) holds only that one |
| Checks, 2 at a time in all projects | The others wait for their turn, which does not count as their time |

The user changes the budget with `plan.set_budget`, before the plan runs and while it does. Work that has
begun always goes on, also what a check or a review sends back.

**An agent that stops before it handed in its work** may have been stopped by a limit. Not every CLI calls
that an error, so the hub asks the CLI what is left before it does anything else. If that is nothing, the
agent waits (`AgentStatus::AtLimit`), hears "Go on where you stopped" when the limit is new, and its manager
hears nothing. Which CLI to ask is what Herdr sees in its terminal, and what the plan says before that. Otherwise it is
reminded, or its error goes to its manager, as below. While somebody waits, the hub asks again
every five minutes, because the user may have paid for more.

## Models, limits and tokens

The hub asks each installed CLI for its models with their efforts, and for what is left of the user's
limits (`agent_launch::models`). None of these questions uses tokens. The project manager gets the
answers with its tools, and the picker shows them. Whatever a CLI can't say is unknown, never made up.

What the user saved an agent with is the user's decision, and what a branch manager plans later is not approved by
anybody. So the tools refuse another model or effort for a saved agent without a reason (`why_not_its_own`,
`AgentChoice::Saved::why`), and the chart shows that. Whoever says for an agent something else than before has not
chosen another one (`AgentChoice::runs_like`).

After a turn the hub reads what an agent used from what its CLI wrote down, and keeps it with the plan
(`Plan::used`), one entry for each start. `Spent::tokens` makes one number of it, weighted as the
companies price them. From all plans it works out what is typical for a role on a model
(`Typical`), which `estimate.rs` expects a new plan to use. What was used in the same project counts first
(`TypicalByProject`), as agents use more in a large one. Without any plan yet it is a first guess, with the
weight of the project's rules (`Rules`: the heaviest of `AGENTS.md`, `CLAUDE.md` and `GEMINI.md` with what it includes),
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
    memory.md                       what agents learned about the project
    agents/<name>/agent.md          only for this project
    agents/<name>/memory.md         what it keeps in mind for itself here
    teams/<name>.md
    worktrees/<branch>/branch       git branch intendo/<branch>
    worktrees/<branch>/<step>       git branch intendo/<branch>-<step>
    worktrees/<branch>/<step>_copy  what a review or a test judges, on no git branch
    worktrees/<branch>/.trial       what a merge would result in, while it is checked
    worktrees/.builds               builds on their way into a new folder
    worktrees/.removed              folders that are being deleted
```

- A project is known by `intendo.project` in its git configuration. All its worktrees see it, it is
  not a file of the project, and it survives moving and renaming. Without git it is the path.
- An agent's standing instructions are, in this order: the rules of its role, its `agent.md`, the memory of
  the project and its own (100 lines of each at most), and for the project manager `manager.md`. They are given to the
  CLI as its system prompt or what it has for that, not typed as a message.
- A worktree is only removed when everything in it is committed, and a git branch only when its
  work is somewhere else. What a step leaves when it fails or is replaced is
  kept under `refs/intendo/kept/<branch>/<step>`, not in a git branch. What is never source, such as
  `__pycache__` or `node_modules`, is neither committed nor counted as long as git does not track it.
  Right after a check the folder is set back to the writer's commit; what appears in it later, which may
  be the user's edit, is kept under `refs/intendo/kept/<branch>/<step>` when the folder is removed.
- `.worktreeinclude` in the project, in the syntax of `.gitignore`, names what git ignores but every
  folder needs, such as `.env`. It is cloned where the disk can do that.
- What the project has built (`target`, `node_modules`, `.build`) is cloned into a new folder, if the disk can
  clone, so that nothing is built from the beginning. It is cloned in small parts and one copy at a time
  (`agent_worktrees/src/builds.rs`), as macOS lets nobody else write while it clones a large folder.

## Many branches at once

- **Who waits for whom** (`agent_worktrees/src/turns.rs`). A branch waits only for itself. A merge, and whatever
  takes a folder away, is alone, and git's settings are changed by one at a time. So a push or a slow
  hook of the user's holds up its own branch and no other.
- **New folders** are made two at a time, and new branches one after the other. The first agent begins after a
  few seconds and doesn't wait for the folders of all others.
- **A removed folder** is only moved to `.removed`, which takes no time, and deleted from there in the background.
- **Whether two branches change the same file** (`agent_hub/src/overlaps.rs`) is found out by looking into each folder
  once, not once for each pair. A folder where nobody began or stopped is looked at again after 20 seconds.

## Starting an agent

`agent_launch::start` turns an `Assignment` into a command line, with one recipe for each CLI.

- Everything is for that session: nothing is written to the user's settings.
- Managers and readers can't change files, and what reviewers, testers and runners change is thrown away with their
  copy. The first is enforced, not asked of the model (`Guard`): by the CLI's own permissions or sandbox if it
  has them, otherwise by a lock of Intendo's. A CLI that nothing holds is not offered for the role. A list of allowed
  commands is not enough: `git diff --output` writes.
- The lock (`agent_launch/src/lock.rs`) is the same for every CLI that needs it. macOS holds the program and
  everything it starts to it: nothing in the user's home folder can be written except the folder the agent works in, hidden folders,
  `Library` and `go`, where programs keep their own things. The project, Git's own files and the folders of other
  agents are always closed. There can't be a lock inside a lock, so a CLI with a sandbox keeps its own. The hub is never started from
  inside of one, as it would be locked too.
- **An agent sees what it made** with `look` (`agent_tools/src/look.rs`), as text and the colours in it. The program runs
  in the tool server beside the agent and not in Herdr or the hub: so it ends with the agent, and `finish` ends it before
  the work is checked. It has rules of its own in `lock.rs`, tighter than those of any CLI: it writes only in the
  agent's folder and in temporary ones, reaches only this computer, and can't start apps. A program may do no more than
  its agent, or the tool would be a way around the sandbox of the CLI. Inside of our own lock it is held to that one, as
  there can't be a second. Where there is no lock at all, there is no such tool.
  It clicks and points at words of the screen, and does several things in one call (`then`), because every call
  sends the whole conversation once more. Colours that never stand still are not waited for. The screen that is kept
  is the one from before the program was quit, or the crash.
- **What a writer or tester saw last goes along with `finish`** (`look/capture.rs`), without a word to the model. The hub
  keeps it in a file beside its database, and `Branch::screens` says whose it is, of which commit, and whether something that
  git would commit was changed after it. `agent_review/src/saved_screens.rs` draws them on the page of the branch, which
  gets that view through `BranchScreens`, as `agent_ui` doesn't know the editor.
- OpenCode runs with a server of its own (`--standalone`), as the shared one would be outside the lock. Intendo
  chooses the id of its conversation, and asks OpenCode by that id what was used.
- Managers can't go around the plan: they have our tools and nothing that changes files or starts
  agents. What a CLI has built in and can't be turned off is fine if it does neither.
- Everybody in a plan has our tools and none of the user's own: no plugins, connectors, hooks or browser. Those
  would be a way around the plan, and Claude reads their descriptions with every request. One gap is left:
  the user's hooks still run in Claude Code. It can only leave out all of the user's settings, and then their
  `CLAUDE.md`, their skills and maybe their login would be gone too (2.1.352).
- Whoever has a step does it alone. Helpers of its own would be in no chart, and on top of those who may
  work at once. A test asks every recipe for this.
- Claude's own tools are named for each role (`TO_READ`, `TO_READ_AND_RUN`, `TO_WORK`), and not those to
  leave out: an update brings new ones, and one of them alone was longer than all the others together. Its
  own skills are off, those of the user and the project stay. With that a writer begins with 11.8k tokens in
  place of 18.6k. Measure it in a terminal: with `-p` it leaves some of them out by itself.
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
