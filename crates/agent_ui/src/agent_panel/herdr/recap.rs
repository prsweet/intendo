use std::cell::RefCell;

use agent_hub_client::{ProjectRecap, Recap, RecapEvent, RecapMemory, RecapOutcome, now_ms};
use chrono::Local;
use gpui::{EntityId, Global, canvas};

use super::*;

const HALF_HOUR: u64 = 30 * 60 * 1_000;

#[derive(Default)]
struct Away {
    last_input: Option<u64>,
    left_at: Option<u64>,
    unseen: Option<u64>,
}

impl Away {
    fn left(&mut self, now: u64) -> u64 {
        let last = self.last_input.unwrap_or(now).min(now);
        let since = *self.left_at.get_or_insert(last);
        self.unseen.unwrap_or(since)
    }

    fn input(&mut self, now: u64) -> Option<u64> {
        if self.left_at.is_some() {
            return None;
        }
        let previous = self.last_input.replace(now)?;
        self.since(previous, now)
    }

    fn returned(&mut self, now: u64) -> Option<u64> {
        let left = self.left_at.take()?;
        let since = self.since(left, now)?;
        // The first key after waking must not repeat the recap just requested.
        self.last_input = None;
        Some(since)
    }

    fn since(&mut self, left: u64, now: u64) -> Option<u64> {
        if now.saturating_sub(left) < HALF_HOUR {
            return None;
        }
        Some(*self.unseen.get_or_insert(left))
    }

    fn seen(&mut self, through: u64) -> u64 {
        self.unseen = None;
        through
    }
}

#[derive(Default)]
struct Projects(HashMap<String, Entity<Absence>>);
impl Global for Projects {}

struct Absence {
    key: String,
    root: PathBuf,
    active: HashSet<EntityId>,
    away: Rc<RefCell<Away>>,
    shown: Option<Summary>,
    reading: Option<Task<()>>,
    saving: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

struct Summary {
    since: u64,
    through: u64,
    result: Result<Recap, ()>,
    missing: HashSet<usize>,
}

impl Absence {
    fn for_project(id: String, root: PathBuf, cx: &mut App) -> Entity<Self> {
        if let Some(project) = cx.default_global::<Projects>().0.get(&id) {
            return project.clone();
        }
        let project = cx.new(|cx: &mut Context<Self>| {
            let key = format!("intendo.recap.{id}");
            let mut away = Away::default();
            if let Some(time) = KeyValueStore::global(cx).read_kvp(&key).log_err().flatten() {
                away.left_at = time.parse().log_err();
            }
            let project = cx.weak_entity();
            let sleep = cx.on_system_sleep(move |cx| {
                project.update(cx, |this, cx| this.leave(cx)).log_err();
            });
            let project = cx.weak_entity();
            let wake = cx.on_system_wake(move |cx| {
                project.update(cx, |this, cx| this.resume(cx)).log_err();
            });
            let quit = cx.on_app_quit(|this, cx| {
                this.leave(cx);
                this.active.clear();
                let saving = this.saving.take();
                async move {
                    if let Some(saving) = saving {
                        saving.await;
                    }
                }
            });
            Self {
                key,
                root,
                away: Rc::new(RefCell::new(away)),
                active: HashSet::default(),
                shown: None,
                reading: None,
                saving: None,
                _subscriptions: vec![sleep, wake, quit],
            }
        });
        cx.default_global::<Projects>()
            .0
            .insert(id, project.clone());
        project
    }

    fn save(&mut self, time: u64, cx: &App) {
        let key = self.key.clone();
        let store = KeyValueStore::global(cx);
        // A slow write on blur must not undo a dismissal or the final write on quit.
        let previous = self.saving.take();
        self.saving = Some(cx.background_spawn(async move {
            if let Some(previous) = previous {
                previous.await;
            }
            store.write_kvp(key, time.to_string()).await.log_err();
        }));
    }

    fn activate(&mut self, id: EntityId, cx: &mut Context<Self>) {
        if self.active.insert(id) && self.active.len() == 1 {
            self.resume(cx);
        }
    }

    fn deactivate(&mut self, id: EntityId, cx: &mut Context<Self>) {
        if self.active.contains(&id) && self.active.len() == 1 {
            self.leave(cx);
        }
        self.active.remove(&id);
    }

    fn leave(&mut self, cx: &mut Context<Self>) {
        if !self.active.is_empty() && self.away.borrow().left_at.is_none() {
            let since = self.away.borrow_mut().left(now_ms());
            self.save(since, cx);
        }
    }

    fn resume(&mut self, cx: &mut Context<Self>) {
        if self.active.is_empty() {
            return;
        }
        let since = self.away.borrow_mut().returned(now_ms());
        if let Some(since) = since {
            self.read(since, cx);
        }
    }

    // A normal keystroke or mouse move need not even borrow a GPUI entity.
    fn on_input(project: &Entity<Self>, cx: &App) -> impl Fn(&mut App) + Clone + use<> {
        let away = project.read(cx).away.clone();
        let project = project.clone();
        move |cx| {
            let since = away.borrow_mut().input(now_ms());
            if let Some(since) = since {
                project.update(cx, |project, cx| project.read(since, cx));
            }
        }
    }

    fn read(&mut self, since: u64, cx: &mut Context<Self>) {
        // Use the start of the read so changes arriving during it cannot fall in a gap.
        let through = now_ms();
        let request = ProjectRecap {
            directory: self.root.clone(),
            since_ms: since,
        };
        let reply = agent_hub_store::call(request, cx);
        self.reading = Some(cx.spawn(async move |this, cx| {
            let result = reply.await.log_err().ok_or(());
            this.update(cx, |this, cx| {
                this.shown = Some(Summary {
                    since,
                    through,
                    result,
                    missing: HashSet::default(),
                });
                this.reading = None;
                cx.notify();
            })
            .log_err();
        }));
        cx.notify();
    }

    fn dismiss(&mut self, cx: &mut Context<Self>) {
        if let Some(summary) = self.shown.take() {
            self.reading = None;
            if summary.result.is_ok() {
                let time = self.away.borrow_mut().seen(summary.through);
                self.save(time, cx);
            }
            cx.notify();
        }
    }
}

struct Watch {
    project: Entity<Absence>,
    scope: FocusHandle,
    wide: bool,
    expanded: bool,
    _subscriptions: Vec<Subscription>,
}

impl Watch {
    fn new(id: String, root: PathBuf, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let project = Absence::for_project(id, root, cx);
        let input = Absence::on_input(&project, cx);
        let owner = cx.entity_id();
        let scope = cx.focus_handle().tab_stop(false);
        let subscriptions = vec![
            cx.observe(&project, |watch, project, cx| {
                if project.read(cx).shown.is_none() {
                    watch.expanded = false;
                }
                cx.notify();
            }),
            cx.observe_window_activation(window, move |this, window, cx| {
                this.project.update(cx, |project, cx| {
                    if window.is_window_active() {
                        project.activate(owner, cx);
                    } else {
                        project.deactivate(owner, cx);
                    }
                });
            }),
            cx.on_release(move |this, cx| {
                this.project
                    .update(cx, |project, cx| project.deactivate(owner, cx));
            }),
            cx.intercept_keystrokes({
                let scope = scope.clone();
                let project = project.clone();
                let handle = window.window_handle();
                move |event, window, cx| {
                    if window.window_handle() != handle {
                        return;
                    }
                    input(cx);
                    if event.keystroke.key == "escape"
                        && event.keystroke.modifiers == gpui::Modifiers::default()
                        && scope.contains_focused(window, cx)
                        && project.read(cx).shown.is_some()
                    {
                        project.update(cx, Absence::dismiss);
                        cx.stop_propagation();
                    }
                }
            }),
        ];
        if window.is_window_active() {
            project.update(cx, |project, cx| project.activate(owner, cx));
        }
        Self {
            project,
            scope,
            wide: false,
            expanded: false,
            _subscriptions: subscriptions,
        }
    }
}

fn observe_mouse<E: gpui::MouseEvent>(window: &mut Window, input: impl Fn(&mut App) + 'static) {
    window.on_mouse_event(move |_: &E, phase, window, cx| {
        if phase.capture() && window.is_window_active() {
            input(cx);
        }
    });
}

impl AgentPanel {
    pub(super) fn with_recap(&self, main: AnyElement, cx: &Context<Self>) -> AnyElement {
        let Some(state) = self.herdr.project_state(cx) else {
            return main;
        };
        WithRecap {
            main,
            panel: cx.weak_entity(),
            project: state.project.clone(),
            root: state.root.clone(),
            waiting: state.waiting().len(),
        }
        .into_any_element()
    }
}

#[derive(IntoElement)]
struct WithRecap {
    main: AnyElement,
    panel: WeakEntity<AgentPanel>,
    project: String,
    root: PathBuf,
    waiting: usize,
}

impl RenderOnce for WithRecap {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let key = SharedString::from(format!("recap-{}", self.project));
        let watch = window.use_keyed_state(key, cx, |window, cx| {
            Watch::new(self.project, self.root, window, cx)
        });
        let state = watch.read(cx);
        let project = &state.project;
        let main = div().min_w_0().min_h_0().flex_1().child(self.main);
        let wide = state.wide;
        let measure = watch.downgrade();
        let input = Absence::on_input(project, cx);
        let layout = div().relative().flex().size_full().child(
            canvas(
                move |bounds, window, cx| {
                    let beside = bounds.size.width >= px(900.);
                    if wide != beside {
                        window.defer(cx, move |_, cx| {
                            if let Some(watch) = measure.upgrade() {
                                watch.update(cx, |state, cx| {
                                    state.wide = beside;
                                    cx.notify();
                                });
                            }
                        });
                    }
                },
                move |_, _, window, _| {
                    observe_mouse::<gpui::MouseMoveEvent>(window, input.clone());
                    observe_mouse::<gpui::MouseDownEvent>(window, input.clone());
                    observe_mouse::<gpui::MouseUpEvent>(window, input.clone());
                    observe_mouse::<gpui::ScrollEvent>(window, input);
                },
            )
            .absolute()
            .size_full(),
        );
        let Some(summary) = &project.read(cx).shown else {
            return layout.child(main);
        };
        if self.waiting == 0
            && summary
                .result
                .as_ref()
                .is_ok_and(|recap| recap == &Recap::default())
        {
            let project = project.clone();
            let through = summary.through;
            cx.defer(move |cx| {
                if project
                    .read(cx)
                    .shown
                    .as_ref()
                    .is_some_and(|current| current.through == through)
                {
                    project.update(cx, Absence::dismiss);
                }
            });
            return layout.child(main);
        }
        let dismiss = Button::new("dismiss-recap", "Dismiss")
            .tab_index(0_isize)
            .label_size(LabelSize::Small)
            .on_click({
                let project = project.clone();
                move |_, _, cx| project.update(cx, Absence::dismiss)
            });
        let dismiss = div()
            .debug_selector(|| "dismiss-recap".into())
            .child(dismiss);
        let mut header = h_flex().w_full().flex_none().px_1().py_0p5().gap_1();
        let mut card = v_flex()
            .track_focus(&state.scope)
            .debug_selector(|| "recap".into())
            .flex_none()
            .min_w_0()
            .border_color(cx.theme().colors().border)
            .bg(cx.theme().colors().panel_background);
        let Ok(recap) = &summary.result else {
            let since = summary.since;
            let retry = Button::new("retry-recap", "Try again")
                .tab_index(0_isize)
                .label_size(LabelSize::Small)
                .disabled(project.read(cx).reading.is_some())
                .on_click({
                    let project = project.clone();
                    move |_, _, cx| project.update(cx, |project, cx| project.read(since, cx))
                });
            header = header
                .child(
                    div().flex_1().min_w_0().child(
                        Label::new("Couldn’t read the recap.")
                            .size(LabelSize::Small)
                            .truncate(),
                    ),
                )
                .child(retry)
                .child(dismiss);
            return layout
                .flex_col()
                .child(card.border_b_1().child(header))
                .child(main);
        };
        let title = "While you were away";
        let period = interval(summary.since, summary.through);
        let heading = if wide {
            Label::new(title)
                .size(LabelSize::Small)
                .weight(gpui::FontWeight::SEMIBOLD)
                .into_any_element()
        } else {
            let icon = if state.expanded {
                IconName::ChevronDown
            } else {
                IconName::ChevronRight
            };
            Button::new("expand-recap", format!("{title} · {period}"))
                .tab_index(0_isize)
                .aria_expanded(state.expanded)
                .truncate(true)
                .label_size(LabelSize::Small)
                .start_icon(Icon::new(icon).size(IconSize::Small))
                .on_click({
                    let watch = watch.clone();
                    move |_, _, cx| {
                        watch.update(cx, |watch, cx| {
                            watch.expanded = !watch.expanded;
                            cx.notify();
                        })
                    }
                })
                .into_any_element()
        };
        header = header
            .child(div().flex_1().min_w_0().child(heading))
            .child(dismiss);
        card = card.child(header);
        if wide || state.expanded {
            let items = summary.items(recap, self.waiting, self.panel, project);
            card = card.child(
                v_flex()
                    .id("recap-items")
                    .min_h_0()
                    .overflow_y_scroll()
                    .gap_1p5()
                    .px_2()
                    .pb_2()
                    .child(
                        Label::new(period)
                            .size(LabelSize::Small)
                            .color(Color::Muted),
                    )
                    .children(items),
            );
        }
        if wide {
            layout
                .child(main)
                .child(card.w(px(316.)).h_full().border_l_1())
        } else {
            layout
                .flex_col()
                .child(card.max_h(gpui::relative(0.4)).border_b_1())
                .child(main)
        }
    }
}

fn interval(since: u64, through: u64) -> String {
    let local = |time| {
        DateTime::<Utc>::from_timestamp_millis(time as i64).map(|time| time.with_timezone(&Local))
    };
    let (Some(start), Some(end)) = (local(since), local(through)) else {
        return String::new();
    };
    let format = if start.date_naive() == end.date_naive() {
        "%H:%M"
    } else {
        "%b %-d, %H:%M"
    };
    format!("{}–{}", start.format(format), end.format(format))
}

fn outcome(event: &RecapEvent) -> (String, Option<BranchId>) {
    let (verb, branch) = match &event.outcome {
        RecapOutcome::BranchFinished(id) => ("Finished", Some(id.clone())),
        RecapOutcome::BranchMerged(id) => ("Merged", Some(id.clone())),
        RecapOutcome::BranchDropped(id) => ("Dropped", Some(id.clone())),
        RecapOutcome::PlanFinished => ("Finished plan", None),
        RecapOutcome::PlanDropped => ("Dropped plan", None),
    };
    (format!("{verb} · {}", event.title), branch)
}

fn answers(count: u64) -> String {
    match count {
        1 => "Agents answered 1 question.".into(),
        _ => format!("Agents answered {count} questions."),
    }
}

fn needs_you(count: usize) -> String {
    match count {
        1 => "1 thing needs you".into(),
        _ => format!("{count} things need you"),
    }
}

impl Summary {
    fn items(
        &self,
        recap: &Recap,
        waiting: usize,
        panel: WeakEntity<AgentPanel>,
        project: &Entity<Absence>,
    ) -> Vec<AnyElement> {
        let mut items = Vec::new();
        let text = |line: String| Label::new(line).size(LabelSize::Small).into_any_element();
        for (index, event) in recap.outcomes.iter().enumerate() {
            let (label, branch) = outcome(event);
            let plan = event.plan;
            let panel = panel.clone();
            let project = project.clone();
            items.push(
                Button::new(("recap-outcome", index), label.clone())
                    .tab_index(0_isize)
                    .truncate(true)
                    .label_size(LabelSize::Small)
                    .tooltip(Tooltip::text(label))
                    .on_click(move |_, window, cx| {
                        let opened = panel
                            .update(cx, |panel, cx| {
                                if let Some(branch) = &branch
                                    && panel.branch(plan, branch, cx).is_none()
                                {
                                    return false;
                                }
                                panel.open_plan(plan, branch.clone(), window, cx)
                            })
                            .log_err()
                            .unwrap_or(false);
                        project.update(cx, |project, cx| {
                            if opened {
                                project.dismiss(cx);
                            } else if let Some(summary) = &mut project.shown {
                                summary.missing.insert(index);
                                cx.notify();
                            }
                        });
                    })
                    .into_any_element(),
            );
            if self.missing.contains(&index) {
                items.push(text("No longer available.".into()));
            }
        }
        if recap.more_outcomes > 0 {
            items.push(text(format!("{} more", recap.more_outcomes)));
        }
        for (title, lines) in memory(&recap.memory) {
            if !lines.is_empty() {
                items.push(
                    Label::new(title)
                        .size(LabelSize::Small)
                        .color(Color::Muted)
                        .into_any_element(),
                );
                items.extend(lines.into_iter().map(|line| text(line.to_owned())));
            }
        }
        if recap.more_memory > 0 {
            items.push(text(format!("{} more", recap.more_memory)));
        }
        if recap.answers > 0 {
            items.push(text(answers(recap.answers)));
        }
        if waiting > 0 {
            let project = project.clone();
            items.push(
                Button::new("recap-waiting", needs_you(waiting))
                    .tab_index(0_isize)
                    .color(Color::Warning)
                    .label_size(LabelSize::Small)
                    .on_click(move |_, window, cx| {
                        if panel
                            .update(cx, |panel, cx| panel.show_waiting(window, cx))
                            .log_err()
                            .is_some()
                        {
                            project.update(cx, Absence::dismiss);
                        }
                    })
                    .into_any_element(),
            );
        }
        items
    }
}

fn memory(entries: &[RecapMemory]) -> [(&'static str, Vec<&str>); 2] {
    let mut decisions = Vec::new();
    let mut facts = Vec::new();
    for entry in entries {
        match entry {
            RecapMemory::Decision { text, .. } => decisions.push(text.as_str()),
            RecapMemory::Fact { text } => facts.push(text.as_str()),
        }
    }
    [("Decided", decisions), ("New facts", facts)]
}

#[cfg(test)]
mod tests {
    use agent_hub_client::{Agent, Call, Seat};
    use agent_hub_store::test_hub::TestHub;
    use gpui::{TestAppContext, VisualTestContext};

    use super::*;
    use crate::agent_panel::herdr::test_project::{TestPanel, project_with_branches};

    #[test]
    fn only_a_long_absence_starts_a_recap_and_the_first_unseen_time_survives() {
        let mut away = Away::default();
        assert_eq!(away.returned(0), None);
        away.left(1);
        assert_eq!(away.returned(HALF_HOUR), None);
        away.left(HALF_HOUR);
        assert_eq!(away.left(HALF_HOUR + 5), HALF_HOUR);
        assert_eq!(away.returned(2 * HALF_HOUR), Some(HALF_HOUR));
        assert_eq!(away.left(3 * HALF_HOUR), HALF_HOUR);
        assert_eq!(away.returned(5 * HALF_HOUR), Some(HALF_HOUR));
        assert_eq!(away.seen(5 * HALF_HOUR), 5 * HALF_HOUR);
        assert_eq!(away.left(6 * HALF_HOUR), 6 * HALF_HOUR);
        assert_eq!(away.returned(7 * HALF_HOUR), Some(6 * HALF_HOUR));
    }

    #[test]
    fn typing_every_ten_minutes_for_two_hours_never_starts_a_recap() {
        let mut away = Away::default();
        for minute in (0..=120).step_by(10) {
            assert_eq!(away.input(minute * 60_000), None);
        }
        assert_eq!(away.left(125 * 60_000), 120 * 60_000);
    }

    #[test]
    fn inactivity_and_sleep_share_one_absence_from_the_last_input() {
        let mut away = Away::default();
        assert_eq!(away.input(1), None);
        assert_eq!(away.left(HALF_HOUR + 1), 1);
        assert_eq!(away.returned(2 * HALF_HOUR), Some(1));
        assert_eq!(away.input(2 * HALF_HOUR + 1), None);
        assert_eq!(away.returned(2 * HALF_HOUR + 2), None);
    }

    #[test]
    fn a_brief_window_switch_does_not_restart_the_idle_clock() {
        let mut away = Away::default();
        assert_eq!(away.input(1), None);
        assert_eq!(away.left(100), 1);
        assert_eq!(away.returned(200), None);
        assert_eq!(away.input(HALF_HOUR + 1), Some(1));
    }

    #[test]
    fn entries_keep_their_words_and_point_to_the_right_work() {
        let branch = BranchId("api".into());
        for (kind, expected, target) in [
            (RecapOutcome::PlanFinished, "Finished plan", None),
            (RecapOutcome::PlanDropped, "Dropped plan", None),
            (
                RecapOutcome::BranchMerged(branch.clone()),
                "Merged",
                Some(&branch),
            ),
            (
                RecapOutcome::BranchFinished(branch.clone()),
                "Finished",
                Some(&branch),
            ),
            (
                RecapOutcome::BranchDropped(branch.clone()),
                "Dropped",
                Some(&branch),
            ),
        ] {
            let event = RecapEvent {
                plan: PlanId(4),
                title: "Guest form".into(),
                at_ms: 4,
                outcome: kind,
            };
            assert_eq!(
                outcome(&event),
                (format!("{expected} · Guest form"), target.cloned())
            );
        }
        let entries = [
            RecapMemory::Fact {
                text: "Tests need Redis".into(),
            },
            RecapMemory::Decision {
                text: "Keep links private".into(),
                words: "yes".into(),
                day: "2026-12-28".into(),
            },
        ];
        assert_eq!(
            memory(&entries),
            [
                ("Decided", vec!["Keep links private"]),
                ("New facts", vec!["Tests need Redis"])
            ]
        );
        assert_eq!(answers(1), "Agents answered 1 question.");
        assert_eq!(answers(2), "Agents answered 2 questions.");
        assert_eq!(needs_you(1), "1 thing needs you");
        assert_eq!(needs_you(3), "3 things need you");
    }

    async fn open(cx: &mut TestAppContext) -> (TestPanel, TestHub, VisualTestContext) {
        let (test, mut cx) = TestPanel::open(cx).await;
        let hub = cx.update(|window, cx| {
            let mut settings = TerminalSettings::get_global(cx).clone();
            settings.agent_work_overview = true;
            TerminalSettings::override_global(settings, cx);
            window.activate_window();
            TestHub::init(cx)
        });
        hub.answer(|_| {
            Ok(serde_json::to_value(Recap {
                answers: 2,
                ..Recap::default()
            })?)
        });
        test.set(project_with_branches(&[]), &mut cx);
        (test, hub, cx)
    }

    fn return_after(minutes: u64, cx: &mut VisualTestContext) -> u64 {
        cx.deactivate_window();
        let left = now_ms() - minutes * 60_000;
        cx.update(|window, cx| {
            let project = cx.global::<Projects>().0["project"].clone();
            project.update(cx, |project, _| {
                let mut away = project.away.borrow_mut();
                assert!(away.left_at.is_some());
                away.left_at = Some(left);
            });
            window.activate_window();
        });
        cx.run_until_parked();
        left
    }

    fn requests(hub: &TestHub) -> Vec<u64> {
        hub.take_calls()
            .into_iter()
            .filter(|(method, _)| *method == ProjectRecap::METHOD)
            .map(|(_, value)| value["since_ms"].as_u64().unwrap())
            .collect()
    }

    #[gpui::test]
    async fn returning_after_31_minutes_shows_a_recap_but_29_does_not(cx: &mut TestAppContext) {
        let (_, hub, mut cx) = open(cx).await;
        return_after(29, &mut cx);
        assert!(requests(&hub).is_empty());
        assert!(cx.debug_bounds("recap").is_none());
        let left = return_after(31, &mut cx);
        assert_eq!(requests(&hub), [left]);
        assert!(cx.debug_bounds("recap").is_some());
    }

    #[gpui::test]
    async fn dismissing_advances_the_whole_recap_before_leaving_again(cx: &mut TestAppContext) {
        let (_, hub, mut cx) = open(cx).await;
        let first = return_after(90, &mut cx);
        return_after(60, &mut cx);
        assert_eq!(requests(&hub), [first, first]);
        let dismiss = cx.debug_bounds("dismiss-recap").unwrap().center();
        cx.simulate_click(dismiss, gpui::Modifiers::default());
        cx.run_until_parked();
        assert!(cx.debug_bounds("recap").is_none());
        let next = return_after(31, &mut cx);
        assert_eq!(requests(&hub), [next]);
    }

    #[gpui::test]
    async fn a_key_after_31_minutes_of_silence_needs_no_blur(cx: &mut TestAppContext) {
        let (_, hub, mut cx) = open(cx).await;
        let last = now_ms() - 31 * 60_000;
        cx.update(|window, cx| {
            assert!(window.is_window_active());
            let project = cx.global::<Projects>().0["project"].read(cx);
            project.away.borrow_mut().last_input = Some(last);
        });
        cx.simulate_keystrokes("f8 f8");
        assert_eq!(requests(&hub), [last]);
        assert!(cx.debug_bounds("recap").is_some());
    }

    #[gpui::test]
    async fn mouse_motion_outside_the_panel_counts_as_input(cx: &mut TestAppContext) {
        let (_, hub, mut cx) = open(cx).await;
        let last = now_ms() - 31 * 60_000;
        cx.update(|_, cx| {
            let project = cx.global::<Projects>().0["project"].read(cx);
            project.away.borrow_mut().last_input = Some(last);
        });
        cx.simulate_mouse_move(gpui::point(px(1.), px(1.)), None, gpui::Modifiers::none());
        cx.run_until_parked();
        assert_eq!(requests(&hub), [last]);
    }

    #[gpui::test]
    async fn escape_in_the_terminal_reaches_the_agent_and_keeps_the_recap(cx: &mut TestAppContext) {
        let (test, _, mut cx) = open(cx).await;
        let mut state = project_with_branches(&[]);
        state.agents.push(Agent {
            address: "t1".into(),
            seat: Some(Seat::ProjectManager),
            ..Agent::default()
        });
        test.set(state, &mut cx);
        let view = test.panel.update_in(&mut cx, |panel, window, cx| {
            let id = panel.show_test_agent("t1", "Ready", window, cx).unwrap();
            panel.show_manager(window, cx);
            panel.terminals[&id].view.clone()
        });
        cx.run_until_parked();
        return_after(31, &mut cx);
        let terminal = cx.update(|window, cx| {
            window.focus(&view.focus_handle(cx), cx);
            view.read(cx).terminal().clone()
        });
        terminal.update(&mut cx, |terminal, _| terminal.take_input_log());
        cx.simulate_keystrokes("escape");
        let input = terminal.update(&mut cx, |terminal, _| terminal.take_input_log());
        assert_eq!(input, [vec![0x1b]]);
        assert!(cx.debug_bounds("recap").is_some());
    }

    #[gpui::test]
    async fn escape_in_the_card_dismisses_the_recap(cx: &mut TestAppContext) {
        let card = Rc::new(Cell::new(None));
        let _subscription = cx.update(|cx| {
            let card = card.clone();
            cx.observe_new::<Watch>(move |watch, _, _| card.set(Some(watch.scope.clone())))
        });
        let (_, _, mut cx) = open(cx).await;
        return_after(31, &mut cx);
        assert!(cx.debug_bounds("recap").is_some());
        cx.update(|window, cx| window.focus(&card.take().unwrap(), cx));
        cx.simulate_keystrokes("escape");
        assert!(cx.debug_bounds("recap").is_none());
    }
}
