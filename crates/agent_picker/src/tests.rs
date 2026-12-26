use agent_hub_client::{Account, InstalledCli, Limit, Model, SavedAgent};
use gpui::{Entity, KeyBinding, TestAppContext, VisualTestContext};

use super::*;
use crate::options::{Aspect, Does, Entry};

fn model(id: &str, name: &str, efforts: &[&str]) -> Model {
    Model {
        id: id.into(),
        name: name.into(),
        efforts: efforts.iter().map(|effort| (*effort).into()).collect(),
        about: (id == "haiku").then(|| "Fastest".into()),
    }
}

fn limit(name: &str, used_percent: u8) -> Limit {
    Limit {
        name: name.into(),
        used_percent,
        resets_ms: None,
        only_models: Vec::new(),
    }
}

fn options() -> AgentOptions {
    let saved =
        |name: &str, cli: Option<&str>, model: Option<&str>, effort: Option<&str>| SavedAgent {
            name: name.into(),
            cli: cli.map(Into::into),
            model: model.map(Into::into),
            effort: effort.map(Into::into),
            purpose: Some(format!("Is a {name}")),
            for_all_projects: true,
        };
    AgentOptions {
        saved: vec![
            saved("script", None, None, None),
            saved("reviewer", Some("claude"), Some("opus"), Some("max")),
            saved("writer", Some("codex"), None, None),
        ],
        clis: vec![
            InstalledCli {
                id: "claude".into(),
                name: "Claude Code".into(),
                roles: Role::ALL.to_vec(),
                models: Some(vec![
                    model("opus", "Opus", &["low", "high", "max"]),
                    model("haiku", "Haiku", &["low", "high"]),
                ]),
                account: Some(Account {
                    plan: Some("Claude Pro".into()),
                    limits: vec![limit("5 hours", 23), limit("week", 40)],
                }),
            },
            InstalledCli {
                id: "codex".into(),
                name: "Codex".into(),
                roles: vec![Role::Writer],
                models: None,
                account: None,
            },
        ],
    }
}

fn saved(name: &str, model: Option<&str>, effort: Option<&str>) -> AgentChoice {
    AgentChoice::Saved {
        name: name.into(),
        model: model.map(Into::into),
        effort: effort.map(Into::into),
        why: None,
    }
}

fn question(role: Role, chosen: AgentChoice) -> Question {
    Question {
        role,
        chosen,
        options: Rc::new(options()),
        unsaved: Vec::new(),
        offers_saved: true,
        hands_over: None,
    }
}

fn choose(question: &mut Question, aspect: Aspect, label: &str) {
    let entries = question.entries(aspect, "");
    let entry = entries.iter().find(|entry| entry.label == label).unwrap();
    assert_eq!(entry.blocked, None);
    match &entry.does {
        Does::Choose(choice) => question.chosen = choice.clone(),
        Does::AskForModel => panic!("{label} asks for a model"),
    }
}

fn labels(entries: &[Entry]) -> Vec<&str> {
    entries.iter().map(|entry| entry.label.as_ref()).collect()
}

#[test]
fn it_reads_as_who_on_what() {
    let options = options();
    assert_eq!(
        options.runs_on(&saved("reviewer", None, None)),
        "Claude Code Opus · max"
    );
    assert_eq!(
        options.runs_on(&saved("reviewer", Some("haiku"), Some("low"))),
        "Claude Code Haiku · low"
    );
    assert_eq!(options.runs_on(&saved("writer", None, None)), "Codex");
    assert_eq!(options.runs_on(&saved("gone", None, None)), "");
    assert_eq!(
        options.runs_on_in_short(&saved("reviewer", None, None)),
        "Opus · max"
    );
    assert_eq!(
        options.runs_on_in_short(&saved("writer", None, None)),
        "Codex"
    );
}

#[test]
fn what_does_not_suit_the_role_comes_last_with_the_reason() {
    let question = question(Role::Reader, saved("reviewer", None, None));
    let entries = question.entries(Aspect::Agent, "");
    assert_eq!(
        labels(&entries),
        ["reviewer", "Claude Code", "script", "writer", "Codex"]
    );
    assert_eq!(
        entries[1].detail.as_deref(),
        Some("New agent · week, 40% used")
    );
    let blocked = |index: usize| entries[index].blocked.as_deref();
    assert_eq!(blocked(0), None);
    assert_eq!(
        blocked(2),
        Some("Runs a command of its own, so it can't be set up for this")
    );
    assert_eq!(blocked(3), Some("Codex can't be kept from changing files"));
}

#[test]
fn a_saved_agent_is_only_changed_where_it_differs() {
    let mut question = question(Role::Reviewer, saved("reviewer", None, None));
    choose(&mut question, Aspect::Effort, "low");
    assert_eq!(question.chosen, saved("reviewer", None, Some("low")));
    assert!(question.options.is_changed(&question.chosen));
    choose(&mut question, Aspect::Effort, "max");
    choose(&mut question, Aspect::Model, "Opus");
    assert_eq!(question.chosen, saved("reviewer", None, None));
    assert!(!question.options.is_changed(&question.chosen));
}

#[test]
fn an_effort_that_the_new_model_does_not_know_is_replaced() {
    let mut question = question(Role::Reviewer, saved("reviewer", None, None));
    let models = question.entries(Aspect::Model, "");
    assert_eq!(models[1].detail.as_deref(), Some("Fastest"));
    choose(&mut question, Aspect::Model, "Haiku");
    assert_eq!(
        question.chosen,
        saved("reviewer", Some("haiku"), Some("high"))
    );
    assert_eq!(
        labels(&question.entries(Aspect::Effort, "")),
        ["low", "high"]
    );
}

#[test]
fn an_agent_that_is_not_saved_yet_is_chosen_only_once() {
    let mut question = question(Role::Reviewer, saved("reviewer", None, None));
    choose(&mut question, Aspect::Agent, "Claude Code");
    let ticked = |question: &Question| -> Vec<String> {
        let entries = question.entries(Aspect::Agent, "").into_iter();
        let ticked = entries.filter(|entry| entry.is_chosen);
        ticked.map(|entry| entry.label.to_string()).collect()
    };
    assert_eq!(ticked(&question), ["Claude Code"]);

    let AgentChoice::New(chosen) = question.chosen.clone() else {
        panic!("it is a new one");
    };
    question.unsaved = vec![chosen];
    assert_eq!(ticked(&question), ["claude-reviewer"]);
}

#[test]
fn a_new_agent_gets_a_name_that_is_free() {
    let mut question = question(Role::Reviewer, saved("reviewer", None, None));
    choose(&mut question, Aspect::Agent, "Claude Code");
    assert_eq!(question.chosen.name(), "claude-reviewer");

    let mut options = options();
    options.saved[0].name = "claude-reviewer".into();
    question.options = Rc::new(options);
    choose(&mut question, Aspect::Agent, "Claude Code");
    assert_eq!(question.chosen.name(), "claude-reviewer-2");
}

#[test]
fn an_agent_that_is_being_described_keeps_its_description() {
    let described = NewAgent {
        name: "api-expert".into(),
        cli: "claude".into(),
        model: Some("opus".into()),
        effort: None,
        instructions: "Knows the API".into(),
        why: String::new(),
    };
    let mut question = Question {
        offers_saved: false,
        ..question(Role::Writer, AgentChoice::New(described.clone()))
    };
    assert_eq!(
        labels(&question.entries(Aspect::Agent, "")),
        ["Claude Code", "Codex"]
    );
    choose(&mut question, Aspect::Agent, "Codex");
    assert_eq!(
        question.chosen,
        AgentChoice::New(NewAgent {
            cli: "codex".into(),
            model: None,
            ..described
        })
    );
}

#[test]
fn a_model_that_is_not_listed_can_be_typed() {
    let mut question = question(Role::Writer, saved("writer", None, None));
    let entries = question.entries(Aspect::Model, "");
    assert_eq!(labels(&entries), ["Default", "Other…"]);
    choose_typed(&mut question, "gpt-6");
    assert_eq!(question.chosen, saved("writer", Some("gpt-6"), None));
    let entries = question.entries(Aspect::Model, "");
    assert_eq!(labels(&entries), ["Default", "gpt-6", "Other…"]);
    assert!(entries[1].is_chosen);
}

fn choose_typed(question: &mut Question, name: &str) {
    let entries = question.entries(Aspect::Model, name);
    let Does::Choose(choice) = &entries.last().unwrap().does else {
        panic!("typing {name} offers nothing");
    };
    question.chosen = choice.clone();
}

struct Host {
    chosen: AgentChoice,
    options: Rc<AgentOptions>,
    hands_over: bool,
}

impl Render for Host {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let this = cx.weak_entity();
        let on_choose = move |choice, _: &mut Window, cx: &mut App| {
            this.update(cx, |this, cx| {
                this.chosen = choice;
                cx.notify();
            })
            .unwrap();
        };
        let (chosen, options) = (self.chosen.clone(), self.options.clone());
        div().size_full().child(
            AgentPicker::new("picker", Role::Reviewer, chosen, options, on_choose)
                .hands_over(self.hands_over.then_some("The first one is ended.")),
        )
    }
}

fn open(options: AgentOptions, cx: &mut TestAppContext) -> (Entity<Host>, &mut VisualTestContext) {
    open_for(options, false, cx)
}

fn open_for(
    options: AgentOptions,
    hands_over: bool,
    cx: &mut TestAppContext,
) -> (Entity<Host>, &mut VisualTestContext) {
    cx.update(|cx| {
        let store = settings::SettingsStore::test(cx);
        cx.set_global(store);
        theme_settings::init(theme::LoadThemes::JustBase, cx);
        release_channel::init(semver::Version::new(0, 0, 0), cx);
        editor::init(cx);
        cx.bind_keys([
            KeyBinding::new("down", ::menu::SelectNext, None),
            KeyBinding::new("up", ::menu::SelectPrevious, None),
            KeyBinding::new("enter", ::menu::Confirm, None),
            KeyBinding::new("escape", ::menu::Cancel, None),
            KeyBinding::new("right", ::menu::SelectChild, Some("menu")),
            KeyBinding::new("left", ::menu::SelectParent, Some("menu")),
            KeyBinding::new("right", editor::actions::MoveRight, Some("Editor")),
            KeyBinding::new("left", editor::actions::MoveLeft, Some("Editor")),
        ]);
    });
    let (host, cx) = cx.add_window_view(|_, _| Host {
        chosen: saved("reviewer", None, None),
        options: Rc::new(options),
        hands_over,
    });
    cx.run_until_parked();
    cx.simulate_click(gpui::point(px(20.), px(8.)), gpui::Modifiers::none());
    for _ in 0..3 {
        cx.update(|window, cx| window.simulate_next_frame(cx));
        cx.run_until_parked();
    }
    (host, cx)
}

#[gpui::test]
fn everything_can_be_chosen_with_the_keyboard(cx: &mut TestAppContext) {
    let (host, cx) = open(options(), cx);
    let chosen = |cx: &mut VisualTestContext| host.read_with(cx, |host, _| host.chosen.clone());

    // The agent stays, then the other model, then its lower effort.
    cx.simulate_keystrokes("right down enter");
    assert_eq!(chosen(cx), saved("reviewer", Some("haiku"), Some("high")));
    cx.simulate_keystrokes("up enter");
    assert_eq!(chosen(cx), saved("reviewer", Some("haiku"), Some("low")));

    // That was the last thing to choose, so the menu is gone.
    cx.simulate_keystrokes("up enter");
    assert_eq!(chosen(cx), saved("reviewer", Some("haiku"), Some("low")));
}

#[gpui::test]
fn work_that_has_begun_is_handed_over_only_with_the_button(cx: &mut TestAppContext) {
    let (host, cx) = open_for(options(), true, cx);
    let chosen = |cx: &mut VisualTestContext| host.read_with(cx, |host, _| host.chosen.clone());
    let before = saved("reviewer", None, None);

    cx.simulate_keystrokes("right down enter up enter");
    assert_eq!(chosen(cx), before);
    // What comes in meanwhile does not take the choice back.
    host.update(cx, |_, cx| cx.notify());
    cx.run_until_parked();
    // It is not too late for another effort.
    cx.simulate_keystrokes("down enter");
    assert_eq!(chosen(cx), before);
    cx.simulate_keystrokes("enter");
    assert_eq!(chosen(cx), saved("reviewer", Some("haiku"), Some("high")));
}

#[gpui::test]
fn the_same_one_gets_nothing_handed_over(cx: &mut TestAppContext) {
    let (host, cx) = open_for(options(), true, cx);
    cx.simulate_keystrokes("enter enter enter enter");
    let chosen = host.read_with(cx, |host, _| host.chosen.clone());
    assert_eq!(chosen, saved("reviewer", None, None));
}

#[gpui::test]
fn with_many_models_typing_looks_for_one(cx: &mut TestAppContext) {
    let mut options = options();
    options.clis[0].models = Some(
        (0..300)
            .map(|number| model(&format!("m{number}"), &format!("Model {number}"), &[]))
            .collect(),
    );
    let (host, cx) = open(options, cx);
    // Only the list is longer than the menu, and it scrolls.
    let menu = cx.debug_bounds("agent-menu").unwrap();
    assert!(menu.size.height < px(480.), "{}", menu.size.height);
    let [column, search] =
        ["model-column", "model-search"].map(|name| cx.debug_bounds(name).unwrap());
    assert!(search.right() <= column.right(), "{search:?} {column:?}");

    cx.simulate_keystrokes("right");
    cx.simulate_input("model 217");
    cx.simulate_keystrokes("enter");
    let chosen = host.read_with(cx, |host, _| host.chosen.clone());
    assert_eq!(chosen, saved("reviewer", Some("m217"), None));
}

#[gpui::test]
fn models_that_come_later_show_up_in_the_open_menu(cx: &mut TestAppContext) {
    let mut without_models = options();
    without_models.clis[0].models = None;
    let (host, cx) = open(without_models, cx);
    host.update(cx, |host, cx| {
        host.options = Rc::new(options());
        cx.notify();
    });
    cx.run_until_parked();
    cx.simulate_keystrokes("right down enter");
    let chosen = host.read_with(cx, |host, _| host.chosen.clone());
    assert_eq!(chosen, saved("reviewer", Some("haiku"), Some("high")));
}
