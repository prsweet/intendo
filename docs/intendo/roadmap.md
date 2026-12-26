# Plan

As of 26 December 2026.

## Done

- Project manager, branch managers and employees, with a chart that you approve first.
- A folder for everybody who changes files, checks, reviews, one commit for each step.
- Any place in the plan on another agent, model or effort. Expected and real tokens, and your limits.
- Saved agents with a memory for each project, and saved teams.
- Run, Open terminal and Review changes for each branch.
- Agents that outlive the window, and Herdr inside the app.
- **Newest:** the checks run on your project and the branch together before a merge. Agents in a plan start
  without your own plugins, connectors and browser: the first request of one who writes went from 35.9k tokens
  to 20.4k.

## Next, in this order

Proposed, not promised. Each one is discussed before it is built.

1. **Memory that lasts.** An agent gets its task and memory again after its CLI has shortened a long
   conversation. A branch gets notes of its own, with your decisions and what was tried and dropped.
2. **Limits for a whole plan.** How many agents and tests run at once, a budget, and going on with
   another model when a subscription has reached its limit. Codex and Antigravity are tried in real
   plans here.
3. **Small and large jobs.** An even shorter way for small jobs, and managers below managers for very large
   ones.
4. **More tools for agents.** First, looking up code the way the editor does (where something is defined and
   used), instead of reading whole files.
5. **Tidying up the repository.** The points under "Before it is given to others", and code of Zed's that is
   not used.

## Known limits

- **Only macOS on Apple silicon is tried out.** Windows and Linux are not, and plans need Unix.
- **Only Claude Code has run whole plans inside the app.** Codex and Antigravity were tried outside it.
- **A plan needs a Git repository.**
- **A very long conversation can forget** what you decided in it, until step 1 above is done.
- **Nothing limits a whole plan.** Many branches at once can use up a subscription, and their tests can keep
  your Mac busy.
- **Limits are shown, not acted on.** If a subscription runs out, the work waits.
- **Reviewers are held tightly.** Some harmless commands, such as running the tests, are refused to them.

## Before it is given to others

- Sign the app with a certificate of its own. It still has the one of Suzuri.
- Make a first release, for which the updater and remote projects need an address.
- A GitHub sign-in app of its own, for the sync of folders.
- Read what each company allows for its agent inside another app, and ask where it is not clear.
- Tests that run on GitHub.

## Not now

Phone app, cloud machines, accounts, plans across projects, agents on a schedule, a chat box of our own for the
managers, and sharing agents and teams through the project.
