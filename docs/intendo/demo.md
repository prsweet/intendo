# Demo: two issues, one surprise

One real run on 26 December 2026, with nothing staged but the surprise in step 5. The repair and the numbers
at the end are from a later run on the same day, after managing became cheaper. The project is a tiny shop in
Python with two open issues. The project manager is Claude Code, everybody else is Claude Haiku.

## 1. Start a project manager

![The start page](./pictures/start.webp)

## 2. Say what you want, get a plan

> Solve issues 1 and 2 in ISSUES.md, each on a branch of its own. Issue 1 is a small job. Issue 2 gets a
> branch manager and a review. Use Claude Haiku for all of them, that is enough here.

The plan is there after 21 seconds. Issue 1 gets one developer with a check. Issue 2 gets a branch manager,
who will plan the steps itself. Below are the reasons, the tokens it will probably use, and what is
left of the limits. Nothing has started.

![The plan](./pictures/plan.webp)

Every place can go to somebody else before you approve it:

![Choosing another agent, model or effort](./pictures/choose-an-agent.webp)

## 3. Approve, and watch

Branch 1 is ready after about 22 seconds. Branch 2 is in review meanwhile.

![The plan at work](./pictures/running.webp)

A branch that is ready says what was done, which files changed, and what you can do with it.

![A branch that is ready](./pictures/branch-ready.webp)

## 4. Read the changes

![The changes of branch 2](./pictures/changes.webp)

## 5. The surprise

While the agents worked, somebody committed a new rule to the project: every module has to be explained in the
README, and a test makes sure of it. Branch 2 adds a module and knows nothing of the rule. All its own checks
have passed.

**Merge into main** tries the two together first, and finds it. Nothing was merged, and the project is
as it was.

![Not merged, with the reason](./pictures/not-merged.webp)

## 6. Send it back

**Send back to sort it out** gives the reason to the developer who wrote it, together with what is new in the
project. The developer adds the missing line. Then the branch manager is shown what was changed, and hands
the branch in again.

Less than a minute later it is ready, and says what was wrong.

![Ready again](./pictures/ready-again.webp)

## 7. Merge

Both branches are merged, all 8 tests of the project pass, and the folders of the branches are gone.

![Done](./pictures/merged.webp)

## What it used

| Who | Tokens |
| --- | --- |
| Project manager | 48k |
| Branch 1, developer | 17k |
| Branch 2, manager | 45k |
| Branch 2, developer | 28k |
| Branch 2, reviewer | 30k |
| Branch 2, the repair | 19k |
| **Together** | **187k** |

The first run used 260k, and 153k of that went into managing. Now it is 94k, because managers are shown
what was changed, and no longer look it up. It is still half of the whole, for two very small issues. That is why
a small job gets no branch manager: branch 1 needed 17k in all. [decisions.md](./decisions.md) has more about
this.
