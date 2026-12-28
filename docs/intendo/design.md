# Design

The agents are the noisy part. The app around them is calm.

## Layout

- **One thing leads each view.** In Manager it is the project manager's own terminal. When a plan
  opens beside it, drag the edge to resize it or double click to put it back.
- **Two views, one switch.** `Manager | Swarm` sits at the top left of the panel, always in the same
  place. In Swarm the branches follow it as tabs, and "Your agents" is the last.
- **A branch's page** has its employees side by side, filled in by itself as they start and end, and
  its manager in a panel on the right, 360 px wide and resizable. Above that manager is how the
  branch stands and what can be done with it.
- **The user's own terminals of a branch** are tiles on its page, beside the employees. They stay when
  everybody is done, and are closed only by the user, or after a question when the branch is merged.
- **Never an empty terminal.** A page without an agent says why, and offers the one thing to do next.
- **What needs the user** goes at the bottom of the panel in every view. Say who needs what and
  give a way to answer. The oldest first, three at most and then "2 more".
- **The sidebar says what is going on**: who, and under it in the agent's own words what it does.
  Branches, not every single agent.
- It works at 900 px wide. By default a chart that won't fit beside the terminal takes its place.
- **The files of a branch** have a bar above them: back to the project, whose files these are, how the branch stands,
  and what can be done with it. In a narrow window the sidebar gives way to the code, and then the file tree.
- **Comments have a number**, the same at the line and in the list. While there are some that were not sent, sending them is
  the filled button, and merging is not.

### Trying the work overview

Until the user approves a new layout, keep the usual one, keys and all. Read
`terminal.agent_work_overview` once where AI mode puts the panel together. It is off by default.
Both layouts keep the same terminal.

- **Waiting for you** replaces the cards. The list folds, keeps the focus in the terminal while it
  changes and opens the branch for a decision. A merge belongs on the branch's page.
- **While you were away** sits beside the terminal or folds above it. Showing it never takes the focus.
- **For June** means June asked for this work. Take the name from the open request, as the same
  agent can work for somebody else next.
- In a narrow window put the map below the terminal if at least ten lines of the terminal remain.
  Otherwise give the map the whole space.

## The chart

- From left to right: the project manager, the branches, their steps. A line for every "comes first".
- **One sentence above it says what goes on**, for somebody who does not know the chart: "reviewer is
  reviewing writer's changes. Nothing for you to do yet." What needs the user comes first.
- Cards are numbered as they are read, "Branch 1" and "2 Review", so that a sentence can name them.
- A branch is a card with its title, who leads it and what it waits for. A branch whose manager has yet
  to plan says so. What is not needed to follow the plan, such as how many work at once, is in the details.
- A step shows its title, who does it on which model, and how it stands. The whole task and the answer
  open on a click, and so does what only this step changed.
- Whoever has not started can be changed right on the card, model and effort too.
- Below the chart are the limits of the whole plan, before it is approved and while it runs. A branch that
  one of them holds back says so on its card, never "About to start".
- At the top right of a card are its tokens: "~52k" is expected, "58k" was used.
- A new agent is marked "New", with the reason. A step that the branch's manager added after the plan was
  approved is marked "Added later", with the reason.
- Two fingers zoom it, around what is between them.
- A change to a running plan is shown on the same chart: what is added, what is different, what goes.
- The same data can be read as a board: Waiting, Working, Needs you, Review, Done.

## Colour

Only theme colours. Most things are text and muted text. The states are those of
`agent_hub_client::Standing`, and they look the same wherever they are shown.

| Meaning | Use |
| --- | --- |
| Needs you | `Color::Warning`, the only thing that may be loud |
| Failed | `Color::Error` |
| Ready | `Color::Success` |
| Working, checking, in review | `Color::Accent`, for the icon only |
| Done | `Color::Success`, for the icon only |
| Found a problem | `Color::Warning`, for the icon only |
| Waiting, dropped | `Color::Muted` |
| Selected | A neutral background (`element_selected`) with normal text. **Never accent text on an accent background**: themes make those the same colour |

One filled primary button per view.

## Words

- Sentence case, no exclamation marks, no "please", no "successfully".
- Buttons say what happens: "Approve plan", "Send back", "Merge into main".
- An error says what happened and what to do next.
- Say "project manager", "branch", "branch manager", "employee", "step", "plan", "agent", "team". Never
  "thread", "session", "MCP", "hc", "hub" or "worktree" to the user. A worktree is "its own folder".
- The states: Waiting, Working, Checking, In review, Needs you, Failed, Ready, Found a
  problem (only a test or a review), Done, Closed.

## Behaviour

- Everything can be done with the keyboard, focus is always visible, and Escape goes back.
- No motion except the spinner of something that works.
- Nothing jumps: an update never moves what the user is about to click.
- Whatever takes a moment says so where it was clicked, and what went wrong is said there too.
- Use the components in `crates/ui`. Draw your own only when there is none.
- Check it in a dark and a light theme, with long names, with nothing and with 20 of it.
