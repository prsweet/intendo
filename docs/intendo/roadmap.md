# Plan

As of 27 December 2026.

## Done

- Project manager, branch managers and employees, with a chart that you approve first.
- A folder for everybody who changes files, checks, reviews, one commit for each step.
- Any place in the plan on another agent, model or effort. Expected and real tokens, and your limits.
- Saved agents with a memory for each project, and saved teams.
- Run, Open terminal and Review changes for each branch.
- Agents that outlive the window, and Herdr inside the app.
- The checks run on your project and the branch together before a merge. Agents in a plan start without your own
  plugins, connectors and browser: the first request of one who writes went from 35.9k tokens to 20.4k.
- Memory that lasts. Intendo keeps the task of an agent, your decisions and what was learned, and the agent asks
  for them when its conversation was shortened or cleared, in every CLI in the same way. A branch has notes of
  its own, and the project manager is told what you decided with a branch manager.
- Limits for a whole plan. How many agents work at once, how many tokens it may use, two checks at a time, and
  waiting for a subscription that is used up.
- Managing costs about 40% less. Managers are shown what was changed instead of looking it up, a branch
  that can't be merged goes straight to whoever wrote it, and agents in the same role share what they begin
  with. Every step that writes has to name its check.
- Reviewers can run everything, and there are testers. Each works in a copy that is thrown away. A
  tester uses the result the way you would, and what it finds goes to the managers, or straight back to
  whoever wrote it.
- When you and the project manager disagree about what the code does, it has somebody run it, in a copy
  of your project, and answers with what happened.
- Intendo says when the rules of your project (`CLAUDE.md`, `AGENTS.md`, `GEMINI.md`) are so long that they
  make every agent expensive, and the project manager can plan to shorten them. In our own project they went from
  23.7k tokens to 5.9k. What a plan will use is now expected from what agents used in the same project.
- Many branches at once. A step goes on in the folder of the one before it, with everything that is
  built there. With twelve branches in a large project all next steps begin after 2.5 seconds instead of 18, and
  looking for files that two branches change takes 0.6 seconds instead of 34.
- A smaller repository. What only Zed's company needs is gone, about 111,000 lines, and later merges
  don't bring it back. Tests on GitHub are written. An agent that waits for your limit says so, and doesn't look
  like a failure any more.
- OpenCode in plans, with all of its models, also the free ones. Intendo puts a lock of its own around agents
  whose CLI has none, so that a manager can't change your files and nobody writes outside their folder. The lock is the
  same for every CLI, so the next ones need only a way to get Intendo's tools.
- Work that has begun can go to another agent, when the first one hangs at a question, waits for a limit or
  has failed. Nothing is lost by it: the next one goes on in the same folder. The same when a manager only changes who
  does a step, which began it from the start before.
- A window that an update has left behind says so, with a button that reopens Intendo. Before, its agents
  and plans were just gone from the screen, though they went on. If agents can't be reached for another reason,
  that is said too.
- What a test found is tested once after it was repaired, and not twice. An agent can take back what it
  remembered when that is not true any more. The project manager sees a branch as it is when it is ready, and who
  tried it out, in place of every step from the first one on. The chart makes room for new steps while the
  pointer is on **Approve plan**. The project memory and the planning notes say what belongs into them.
- A saved agent keeps the model and effort that you saved it with. A manager who wants others for a
  step has to say why, and you can read that in the chart.
- A branch that changes nothing, such as the review of a pull request, is **Ready to read** and has a
  button to close it. Before, it offered to merge, which would have merged that pull request. When the plan
  whose branch you look at is over, you are back at the project manager and not on an empty page.
- An agent in a plan gets only the tools for its step. One who writes begins with 11.8k tokens, and
  not with 18.6k, and has more room for the skills that are yours. Nobody in a plan starts helpers that you don't
  see in the chart.
- You go through a branch in the editor, change it yourself and comment on it. Comments are collected and sent
  together, each to the agent that wrote those lines, and no manager is paid for it. A comment can also be about the
  running program, with a picture of it. The agent goes on in the chat that did the work, unless that is nearly full or
  you choose a new one, which gets the comments, the lines, that change and your decisions. What you change is a commit of its own, and the checks run on it.
- Agents see the terminal programs that they make: `look` runs one, clicks, types, and shows the screen and
  its colours, the same in every CLI. The page of a branch keeps the last screen of every version that was handed in, with
  who made it and which files were changed after it, and you can comment on any of them.
- **Newest:** A comment always goes on in the chat that did the work, also when its terminal was closed long ago.
  Tried with Haiku: two comments on finished work took 6 and 7 seconds in the same chat, and the agent still knew which
  files it had read before the first one.
- **Newest:** A branch that is merged while it is open in the editor closes, and you are back with the manager. Before,
  the folder that was being deleted stood in the sidebar as one more project.
- **Newest:** The base of your own chat with the project manager and the branch managers. You write to them in Intendo, and
  they answer with a tool (`tell_user`), so it is the same for every CLI and no terminal is read for it. Intendo knows of
  each message whether it waits, has been given, was answered or got no answer. Tried with Haiku: 11 of 11 messages were
  answered, and "sounds good, go ahead" approved nothing. The screen is part of the new design of the AI window.
- **Newest:** The tools are declared in one place each: who has a tool, what it takes and what it does. One table says who
  may make which call, so that nothing is allowed or refused by accident.
- **Newest:** Your own chats can have a name and a part, such as "bug fixer". Whoever leads the project writes down what you
  said (`name_agent`), and every agent can ask that chat by its name. It stays when the window is closed. A chat that forgot
  what it asked of others, or what waits for it, is told by `my_work`, and whoever leads can read every answer.
  `intendo-agents list` shows who runs in which project. Renaming a chat in the sidebar does the same.
- **Newest:** A chat that was started in another folder, such as your home folder, can lead or join a project once you allow
  it. Before, Intendo took the four chats that work on it for members of two projects, which could not ask each other.
- **Newest:** The AI window has a new design. A branch that is done has a page of its own: what was done, the files with their
  lines, and every step to open, with its answer, your comments and its commit. The buttons stay in view below it. The project
  manager can stay beside the branch that you look at. A plan that waits for you is in the sidebar with its branches.
- **Newest:** What you sent as comments is still listed after Intendo was closed, until the branch is.
- **Newest:** A helper that a chat starts in its own shell, such as `claude -p`, no longer counts as that chat. Fetching a pull
  request doesn't hold up other branches any more.
- **Newest:** Your own chats in Codex and OpenCode are known by their name as soon as they have answered one request, without
  a question to you. Before, all chats of such a CLI were one and the same for Intendo when they asked something. An old chat
  that comes to a new project is asked to pass on what you decided there.
- **Newest:** If an agent in OpenCode or Antigravity can't go on because its model's limit is used up, Intendo says so. It
  used to say that the agent asks something.

## What a real job takes

Measured on 27 December 2026 with Opus 5.6 on medium, in a project of 27,000 lines of Rust, on a job that the user had done
before: icons on every test case and a new footer. All numbers are tokens weighted by price.

| | Tokens | Time |
| --- | --- | --- |
| The job, done by one agent and checked | 1,405k | 10 min |
| A comment about the colours of the icons | 213k | 2 min |
| A comment that moves the footer | 444k | 4 min |

The goals were 900k and 100k, and neither is reached. Comments save the project manager and the waiting, and not the
work itself: the same corrections took 113k and 442k when they went through the project manager, whose own share comes on
top of that. Almost half of the job is carrying what was read before through 25 requests. So what helps is fewer requests, and nothing said twice:

- `look` does several things in one call. Before, the agent wrote a terminal program of its own for that.
- An agent that goes on is not told its task and its own answers again, and hears of a failed check without the tests
  that passed.
- The cost that you were told before you send comments was 40% of the real one. It depends on the size of the step now.

## Tried and not built

- **Telling agents to read less.** 437,421 tokens until the first change with those sentences, and 437,499 without.
- **More of `look`.** Ten runs in pairs, with and without it, are prepared and not started. Until somebody wants to know,
  it stays as it is.

## Next: any AI that comes to a project knows it already

Decided by the user on 27 December 2026: without this, Intendo is Zed with agents next to it. An AI in any CLI can find out
what happened in the project, and Intendo can show why it believes that. One part at a time, and each is done when the user has
used it.

1. **Connect and history**, as one piece, since a door to an empty room is of little use.
   - *Connect:* every chat in every CLI, also an old one, can get Intendo's tools and lead the project. One entry in the settings
     of that CLI, only after the user has pressed **Connect**, and removed with one click. A chat that the user brought along
     is never closed when somebody else takes the lead. Two chats can ask each other and get the whole answer. The window is
     built, and connecting was tried with the real Claude Code, Codex, OpenCode, Antigravity and Grok in an empty home folder:
     what was in their settings stayed, and our entry was gone after disconnecting.
   - *History:* one tool for every AI, and "Why this line?" in the editor. Which job, what the user wanted, what the agent said,
     which check passed on which commit. It comes from git and from the plans, without a model, and says so when something is
     not known. It goes by what is in the code, as work of a plan that was cancelled can be there too.
   - The tool `history` is built, the screen is not. On one real project of ten plans, for forty lines drawn at random and compared
     with git by a script: 20 times the right job, 5 times only a possible one by its title, 15 times "unknown", never a wrong one.
     Sixteen questions about what was done and why were answered too, but by whoever wrote them. That was 77% less to read
     than what git prints, and 28% less than for somebody who knows when to stop.
   - Of the 30,000 lines of that project, 2,600 are surely of a step and 4,500 possibly. The rest is from before Intendo, or the
     plan did not keep the commit. From now on every commit is kept, with the words of the user and which check passed on it.
2. **Facts that Intendo knows by itself:** the checks that work, what the user decided, what each part of the project is. They are
   renewed when a chat connects, a step begins, a check has passed or a branch is merged. That agents had remembered only ten
   facts in ten plans says how little is collected, and not that it is worth nothing.
   - *Built:* what the user decided, kept with the day and their words and told to every chat. And the commands that finished
     work was checked with. In ten plans of a real project 18 checks were almost all different, but one command was in 15.
   - *Before it,* six new chats were asked who had decided how a text is written. All of them found the text, one of the six
     found out that it was the user, and they needed 4 to 10 calls. The same question is asked again with it.
   - *Built too:* a fact is told with what it quotes and the code has lost since, so that nobody follows it blindly. Of three facts
     that agents had kept in a real project, one was wrong by then, and exactly that one got such a line. Our own pages, taken
     as 290 facts with 340 quotes, got none.
   - What each part of the project is, was the third of them. It fell away with the index below.
3. **An index, given at the start of a step** as a short page about the code that it needs. *Measured first, and not built:*
   in the project that it was measured on, it would not have saved one request.
   - Eight finished steps and eleven plans of a project with 74 files. The pages were made by rules from the commit that the
     step began with, and only then compared with what the agent had really read.
   - The writers made 1 to 5 requests before the first edit, 22 together. Eight of these only searched, but for lines, values
     and how something is used, which no page of files has. The plan had named 2 to 13 files to them. Before the eleven plans
     no request only searched.
   - What costs is reading large files whole. In the largest step that was 250,000 characters before the first edit.
   - All eleven plans are from one long chat that knew the project. So it says little about a chat that is new, and nothing about
     a project with thousands of files. If one of them turns out to search a lot, the same is measured there first.

The first part was tried with a real chat: connected, asked to lead, a plan, the work of another agent, merged. With OpenCode
as it normally runs, behind a service of its own, it got as far as the approved plan, as its free messages were used up.

The screens of the first part, and the chat with the managers, wait for the new design of the AI window. Before that chat is
used with every CLI, thirty messages each are tried with Codex and OpenCode. At least 27 have to be answered, none may be
lost, and no sentence in it may ever count as an approval.

## Later

- **Events, and routines that users can set.** Taken out of the parts above once several of them need the same, not built
  ahead of them.
- **Any CLI in real plans.** OpenCode and Codex are done. Antigravity in a whole plan, then Copilot, which takes
  tools for one start, and Grok if it does too.
- **Small and large jobs.** An even shorter way for small jobs, and managers below managers for very large ones.
- **Tidying up the repository.** The points under "Before it is given to others", and what the app still
  carries of Zed's shared editing and calls.

## Known limits

- **Only macOS on Apple silicon is tried out.** Windows and Linux are not, and plans need Unix. For Linux it is
  only checked that our parts without a window compile.
- **Only Claude Code and Codex have run whole plans inside the app.** OpenCode has done one without the window, and a part
  of one inside it.
- **Antigravity asks in every folder of a plan if you don't trust the project itself.** Open Antigravity in the project
  once and say yes there: then all folders that Intendo makes from it count as trusted too. Until then its agent waits
  for you, or you hand its step over to another agent.
- **The lock for agents without a sandbox needs macOS.** Elsewhere OpenCode is not offered for plans. Inside of the lock, programs
  that bring a sandbox themselves don't start, for example the builds of Swift packages.
- **OpenCode doesn't say what is left of your limits**, only that one is used up. The app then says so, but it can't go on by
  itself when there is something left again.
- **A plan needs a Git repository.**
- **An old conversation in Codex.** If you open one from before in an agent of a plan, Codex doesn't get the rules
  of that agent, and may not ask for them. What it may do is held to all the same. How Antigravity takes it is
  not tried.
- **A plan can use somewhat more than its tokens.** They are counted when an agent stops, and what has begun is
  finished.
- **Your CLI may cost money beyond your subscription**, if you allowed that there. Intendo starts nobody then,
  but whoever is at work goes on as their CLI does.
- **Nobody changes to another model by themselves.** If you don't want to wait for a subscription, you or the
  project manager hand the work over to another agent.
- **What a comment is expected to use is a careful guess.** The five that can be compared took a half to a tenth of it.
- **Tests that an agent runs itself are not counted**, only the checks that Intendo runs.
- **Testers and runners work with commands.** They can start a program or fetch a page, and can't click in a window or a browser.

## Before it is given to others

- Sign the app with a certificate of its own. It still has the one of Suzuri.
- Make a first release, for which the updater and remote projects need an address.
- A GitHub sign-in app of its own, for the sync of folders.
- Read what each company allows for its agent inside another app, and ask where it is not clear.
- See the tests run on GitHub. They are written (`.github/workflows/intendo-tests.yml`) and start with the
  first push.

## Not now

Phone app, cloud machines, accounts, plans across projects, agents on a schedule, and sharing agents and teams through the project.
