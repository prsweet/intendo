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
- **Newest:** An agent in a plan gets only the tools for its step. One who writes begins with 11.8k tokens, and
  not with 18.6k, and has more room for the skills that are yours. Nobody in a plan starts helpers that you don't
  see in the chart.

## Next, in this order

Decided on 27 December 2026 after measuring a real branch: one writer and four corrections of how the
result looked. All numbers are tokens weighted by price. The work took 1.38M, the corrections 1.41M, because each went
through the project manager to a new agent that read the project again. The first agent read 505,000
characters before its first change, and none of the five ever saw what it had made.

One goal at a time. Each has a picture or a trial before it is built, and it is done when the user has used it.

1. **Go through a branch, edit it, comment on it.** A branch opens in the editor, with its changes marked.
   Comments are collected and sent together, each to the agent that wrote those lines, without a manager in
   between. The project manager is only told. A comment can also be about the running program, with a picture of it.
   - Who wrote a line is what git says about the commit of its step. Line numbers are not stored, as they are wrong
     after the next change. If git can't say, the last one to change the file gets it, and the user can choose another.
     For a picture, the words in it are looked for in what the branch changed. If they aren't there, the user chooses.
   - Missing for that: every commit of a step that came back, not only the last, and which conversation it was.
   - Who goes on is chosen by what it costs: the same conversation while that is small, otherwise a new agent
     with the comments, the lines, that change and the user's decisions. The whole task only if the goal is another one.
   - The user edits once the branch is ready. That is a commit of its own, and the checks run again. Today an edit
     that is not committed is left out of the merge without a word.
   - *Done when* a small correction takes less than 100k.
2. **Agents that see what they made.** An agent runs the program and gets its screen as text, or as a picture
   where the look matters. *Done when* an agent finds a fault in the look before the user does.
3. **A map of the code**, as a tool of ours for every CLI: a function, who calls it and its tests, within a size
   that the agent names. Tried by hand first, on the branch that was measured: the same task with and without a map, and
   again only if the results are close. *Done when* that task takes less than 900k and all tests pass.
4. **Memory that notices when it is wrong.** A fact about the code names the files that it is from, and is checked
   again when they change. A decision of the user stays until the user decides otherwise. *Done when* the fact that
   was wrong in the measured project would have been found.
5. **An open door.** Every chat in every CLI can get Intendo's tools once the user has said yes, and becomes the project
   manager with `lead_project`. Then the rule that no settings of a CLI are changed is another one: one entry, only
   after a yes, removed with one click.

## Later

- **What happens, as events**, and routines that start by them. Taken out of the five above once several of them need the
  same, not built ahead of them.
- **Any CLI in real plans.** OpenCode and Codex are done. Antigravity in a whole plan, then Copilot, which takes
  tools for one start, and Grok if it does too.
- **Small and large jobs.** An even shorter way for small jobs, and managers below managers for very large ones.
- **Tidying up the repository.** The points under "Before it is given to others", and what the app still
  carries of Zed's shared editing and calls.

## Known limits

- **Only macOS on Apple silicon is tried out.** Windows and Linux are not, and plans need Unix. For Linux it is
  only checked that our parts without a window compile.
- **Only Claude Code has run whole plans inside the app.** Codex and OpenCode have each done one without the window, and
  OpenCode a part of one inside it.
- **Antigravity asks in every folder of a plan if you don't trust the project itself.** Open Antigravity in the project
  once and say yes there: then all folders that Intendo makes from it count as trusted too. Until then its agent waits
  for you, or you hand its step over to another agent.
- **The lock for agents without a sandbox needs macOS.** Elsewhere OpenCode is not offered for plans. Inside of the lock, programs
  that bring a sandbox themselves don't start, for example the builds of Swift packages.
- **OpenCode doesn't say what is left of your limits.** If one is used up it opens a dialog. The app then says that the
  agent asks something, and you decide there.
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

Phone app, cloud machines, accounts, plans across projects, agents on a schedule, a chat box of our own for the
managers, and sharing agents and teams through the project.
