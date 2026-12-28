use std::cell::RefCell;
use std::fmt::Write as _;
use std::rc::Rc;

use agent_hub_client::{AgentChoice, BranchScreen, TerminalScreen};

use super::*;

impl Shown {
    pub(super) fn screens(
        &mut self,
        folder: &BranchFolder,
        root: &Path,
        cx: &mut VisualTestAppContext,
    ) -> Result<()> {
        let views = Rc::new(RefCell::new(Vec::new()));
        let _observe = cx.update({
            let views = views.clone();
            move |cx| {
                cx.observe_new(move |_: &mut agent_review::SavedScreens, _, cx| {
                    views.borrow_mut().push(cx.weak_entity());
                })
            }
        });
        let mut state = folder.project(root)?;
        let branch = state
            .plans
            .first_mut()
            .and_then(|plan| plan.branches.first_mut())
            .context("there is no branch")?;
        let worktree = branch
            .place
            .as_ref()
            .context("the branch has no folder")?
            .folder
            .clone();
        let step = branch.steps.first_mut().context("there is no writer")?;
        let commit = step
            .commit()
            .context("the writer has no commit")?
            .to_owned();
        step.draft.who = AgentChoice::saved("Mia");
        let saved = |number: usize, outdated: bool| -> Result<BranchScreen> {
            let ends = if outdated { "over" } else { "expired" };
            let ansi = format!(
                concat!(
                    "\x1b[2;4H\x1b[1mShop   \x1b[0mSessions",
                    "\x1b[4;4H\x1b[2mCustomer                  Last visit            Time left\x1b[0m",
                    "\x1b[6;4HAda Lovelace              Today                 \x1b[38;2;42;165;107m30 days\x1b[0m",
                    "\x1b[8;4HGrace Hopper              28 days ago           \x1b[38;2;207;137;50m2 days\x1b[0m",
                    "\x1b[10;4HLinus Pauling             32 days ago           \x1b[38;2;219;89;87m{}\x1b[0m",
                    "\x1b[13;4H\x1b[48;2;38;110;181;38;2;255;255;255m Renew \x1b[0m   [ Details ]   [ Close ]",
                    "\x1b[16;4H\x1b[2m3 sessions    2 active    1 expired\x1b[0m"
                ),
                ends
            );
            let screen = TerminalScreen {
                command: if outdated { "shop list" } else { "shop status" }.into(),
                columns: 80,
                rows: 18,
                ansi,
                changes: Default::default(),
            };
            let file = root.with_file_name(format!("screen-{number}.json"));
            std::fs::write(&file, serde_json::to_vec(&screen)?)?;
            Ok(BranchScreen {
                file,
                step: step.draft.id.clone(),
                who: Some(step.draft.who.name().to_owned()),
                commit: step.commit().map(str::to_owned),
                done_ms: number as u64 + 10,
                changes: if outdated {
                    agent_hub_client::ScreenChanges {
                        paths: vec!["README.md".into(), "test_cases.py".into()],
                        total: 2,
                        unknown: false,
                    }
                } else {
                    Default::default()
                },
                joined: outdated,
            })
        };
        let first = saved(1, false)?;
        let earlier = saved(2, true)?;
        let mut latest = saved(3, false)?;
        step.draft.who = AgentChoice::saved("Lea");
        let other = branch
            .steps
            .iter_mut()
            .skip(1)
            .find(|step| step.can_be_corrected() && step.commit().is_some())
            .context("there is no second writer")?;
        other.draft.who = AgentChoice::saved("Theo");
        latest.step = other.draft.id.clone();
        latest.who = Some(other.draft.who.name().to_owned());
        latest.commit = other.commit().map(str::to_owned);
        let more = vec![earlier, latest.clone(), first];
        branch.screens.push(latest.clone());
        self.set(state.clone(), cx)?;
        self.show_branch_of(Example::Ready, cx)?;
        self.picture("screen", cx)?;
        for (name, example) in [("screen_colours", colours()), ("screen_120x40", wide()?)] {
            let file = root.with_file_name(format!("{name}.json"));
            std::fs::write(&file, serde_json::to_vec(&example)?)?;
            let saved = BranchScreen {
                file,
                ..latest.clone()
            };
            set_screens(&mut state, vec![saved])?;
            self.set(state.clone(), cx)?;
            self.picture(name, cx)?;
        }
        set_screens(&mut state, more)?;
        self.set(state, cx)?;
        let area = cx
            .read(|cx| {
                views
                    .borrow()
                    .iter()
                    .filter_map(|view| view.upgrade())
                    .find_map(|view| view.read(cx).test_bounds())
            })
            .context("the branch has no visible screen")?;
        cx.simulate_click(
            self.app.window.into(),
            area.center(),
            gpui::Modifiers::none(),
        );
        settle(cx);
        self.app.press("escape", cx);
        self.app.press("enter", cx);
        self.picture("screen_large", cx)?;
        self.app.press("escape", cx);
        let view = cx
            .read(|cx| {
                views
                    .borrow()
                    .iter()
                    .filter_map(|it| it.upgrade())
                    .find(|it| it.read(cx).test_bounds().is_some())
            })
            .context("the branch screen is gone")?;
        let shown = |cx: &VisualTestAppContext| cx.read(|cx| view.read(cx).test_frame(cx));
        let switch = |key: &'static str, cx: &mut VisualTestAppContext| -> Result<()> {
            let before = shown(cx).context("no picture before switching")?;
            let key = gpui::Keystroke::parse(key)?;
            let start = std::time::Instant::now();
            cx.dispatch_keystroke(self.app.window.into(), key);
            let immediate = shown(cx);
            cx.run_until_parked();
            let after = shown(cx).context("no picture after switching")?;
            let (id, painted) = cx
                .read(|cx| view.read(cx).test_painted())
                .context("screen not painted")?;
            anyhow::ensure!(id == after.0, "the visible picture was still the old one");
            println!(
                "Switch {} to {} painted in {:?}, idle in {:?}",
                before.3,
                after.3,
                painted.duration_since(start),
                start.elapsed()
            );
            anyhow::ensure!(
                immediate.as_ref() == Some(&before),
                "the picture or words jumped from {before:?} to {immediate:?} before the new frame was ready"
            );
            anyhow::ensure!(
                before.0 != after.0
                    && before.1 != after.1
                    && before.2 != after.2
                    && before.3 != after.3,
                "incomplete switch from {before:?} to {after:?}"
            );
            Ok(())
        };
        switch("left", cx)?;
        self.picture("screen_earlier", cx)?;
        switch("right", cx)?;
        self.picture("screen_latest", cx)?;
        let window = self.app.window.into();
        cx.dispatch_keystroke(window, gpui::Keystroke::parse("left")?);
        cx.dispatch_keystroke(window, gpui::Keystroke::parse("left")?);
        settle(cx);
        anyhow::ensure!(
            shown(cx).is_some_and(|frame| frame.3 == 1),
            "two quick lefts should reach the first screen"
        );
        cx.dispatch_keystroke(window, gpui::Keystroke::parse("right")?);
        self.app.press("c", cx);
        anyhow::ensure!(
            shown(cx).is_some_and(|frame| frame.3 == 1),
            "a comment should hold the screen the user saw"
        );
        let at = |column: f32, row: f32| {
            area.origin
                + gpui::point(
                    area.size.width * (column / 80.),
                    area.size.height * (row / 18.),
                )
        };
        let (button, modifiers) = (gpui::MouseButton::Left, gpui::Modifiers::none());
        cx.simulate_mouse_down(window, at(3.2, 7.1), button, modifiers);
        cx.simulate_mouse_move(window, at(56.2, 7.8), button, modifiers);
        cx.simulate_mouse_up(window, at(56.2, 7.8), button, modifiers);
        settle(cx);
        cx.simulate_input(window, "Keep this row as it was.");
        settle(cx);
        self.picture("screen_mark", cx)?;
        self.app.press("enter", cx);
        self.picture("screen_comment", cx)?;
        let letter = cx
            .read(|cx| {
                views
                    .borrow()
                    .iter()
                    .filter_map(|view| view.upgrade())
                    .find_map(|view| view.read(cx).test_letter(cx))
            })
            .context("the screen comment was lost")?;
        for part in [
            "Keep this row as it was.",
            "Grace Hopper",
            ".png",
            &format!("at commit {commit}, not now"),
        ] {
            anyhow::ensure!(letter.contains(part), "missing {part} in {letter}");
        }
        let review = gpui::point(area.right() - px(55.), area.top() - px(20.));
        cx.simulate_click(window, review, modifiers);
        settle(cx);
        self.picture("screen_review", cx)?;
        let in_branch = self.app.window.read_with(cx, |root, cx| {
            let workspace = root.workspace().read(cx);
            workspace
                .project()
                .read(cx)
                .visible_worktrees(cx)
                .any(|tree| tree.read(cx).abs_path().as_ref() == worktree.as_path())
        })?;
        anyhow::ensure!(in_branch, "the screen comment did not open for review");
        Ok(())
    }
}

fn set_screens(state: &mut ProjectState, screens: Vec<BranchScreen>) -> Result<()> {
    state
        .plans
        .first_mut()
        .and_then(|plan| plan.branches.first_mut())
        .context("there is no branch")?
        .screens = screens;
    Ok(())
}

fn colours() -> TerminalScreen {
    TerminalScreen {
        command: "shop status --colour".into(), columns: 80, rows: 18, changes: Default::default(),
        ansi: concat!(
            "\x1b[2;4HShop   Sessions",
            "\x1b[5;4H\x1b[38;5;15mBright white       Ada Lovelace                      30 days\x1b[0m",
            "\x1b[8;4H\x1b[38;5;4mBlue               Grace Hopper                       2 days\x1b[0m",
            "\x1b[11;4H\x1b[38;5;3mYellow             Linus Pauling                     expired\x1b[0m",
            "\x1b[14;4H\x1b[38;5;7;48;5;4m White on blue      Renew the selected session                \x1b[0m"
        ).into(),
    }
}

fn wide() -> Result<TerminalScreen> {
    let mut ansi = String::from(concat!(
        "\x1b[2;4H\x1b[1mShop   Sessions\x1b[2;95HAll stores    32 customers\x1b[0m",
        "\x1b[4;4H\x1b[2mOrder      Customer                     Store              Last visit      Time left       Status          Renewals\x1b[0m"
    ));
    let customers = [
        "Ada Lovelace",
        "Grace Hopper",
        "Linus Pauling",
        "Dorothy Vaughan",
        "Alan Turing",
        "Katherine Johnson",
    ];
    let stores = ["London", "New York", "Singapore", "Paris", "Chicago"];
    for (row, (name, store)) in (6..38).zip(customers.iter().cycle().zip(stores.iter().cycle())) {
        let days = (row * 7) % 35;
        let left = (30_i32 - days).max(0);
        let (colour, status) = if left == 0 {
            (1, "expired")
        } else if left <= 5 {
            (3, "ending")
        } else {
            (2, "active")
        };
        write!(
            ansi,
            "\x1b[{row};4H#{:<10}{name:<29}{store:<19}{days:>2} days ago      {left:>2} days       \x1b[38;5;{colour}m{status:<16}\x1b[0m{}",
            2600 + row,
            row % 5
        )?;
    }
    ansi.push_str("\x1b[39;4H\x1b[38;5;7;48;5;4m Renew \x1b[0m   [ Details ]   [ Close ]\x1b[39;101H32 of 32 sessions");
    Ok(TerminalScreen {
        command: "shop status --all".into(),
        columns: 120,
        rows: 40,
        ansi,
        changes: Default::default(),
    })
}
