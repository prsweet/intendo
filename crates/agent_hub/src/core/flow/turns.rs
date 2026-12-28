//! The answers of managers whose CLI hands them over.

use agent_hub_client::{MessageState, ReportTurn, Seat, TurnEvent, TurnId};

use super::trying::{RUNNER, claim, try_out, with_manager};
use super::user_chat::{manager, user, with_branch_manager};
use super::*;

const WITH: Seat = Seat::ProjectManager;
const TOOL: &str = "tell_user";

fn led() -> (World, String) {
    let (world, caller) = with_manager(World::with_manager_window());
    let Caller::Agent(address) = caller else {
        panic!("a manager is an agent")
    };
    (world, address)
}

impl World {
    fn reports(&mut self, address: &str, turn: &str, event: TurnEvent) {
        let caller = Caller::Agent(address.into());
        let turn = TurnId(turn.into());
        let report = ReportTurn { turn, event };
        let reported = self.core.turn_reported(&caller, report, self.now_ms);
        reported.expect("a report");
    }

    fn begins(&mut self, address: &str, turn: &str, prompt: &str) {
        let prompt = prompt.into();
        self.reports(address, turn, TurnEvent::Began { prompt });
    }

    fn goes_on(&mut self, address: &str, turn: &str, message: &str, piece: u64, text: &str) {
        let event = TurnEvent::Writing {
            message: message.into(),
            piece,
            text: text.into(),
        };
        self.reports(address, turn, event);
    }

    /// Its CLI says that a turn has come to its end.
    fn is_done(&mut self, address: &str) {
        self.core
            .terminal_updated(address, self.now_ms, |it| it.status = Some("done".into()));
    }

    fn ends(&mut self, address: &str, turn: &str, said: &str) {
        let said = (!said.is_empty()).then(|| said.into());
        self.reports(address, turn, TurnEvent::Ended { prompt: None, said });
    }

    fn being_written(&mut self) -> Option<String> {
        let state = self.core.project_state(Path::new(&self.root));
        state.written_by(&WITH).map(str::to_owned)
    }

    fn last_typed(&self) -> String {
        self.typed.last().expect("something was typed").1.clone()
    }

    /// Without a second in which it would have been silent for too long.
    fn go_on_until_typed(&mut self, count: usize) {
        for _ in 0..50 {
            if self.typed.len() >= count {
                return;
            }
            self.core.advance(self.now_ms);
            self.carry_out_now();
        }
        panic!("nothing was typed");
    }
}

#[test]
fn only_managers_started_for_the_window_hand_over_their_answers() {
    let (ordinary, _) = with_manager(World::new());
    assert!(!ordinary.launches[0].1.hands_over());

    let mut trial = World::with_manager_window();
    trial.replace_hub();
    let (mut trial, manager) = with_manager(trial);
    assert!(trial.launches[0].1.hands_over());
    try_out(&mut trial, &manager, claim("It adds an item"));
    assert_eq!(trial.started(), [agent_files::PROJECT_MANAGER, RUNNER]);
    assert!(!trial.launches[1].1.hands_over());
}

#[test]
fn what_the_user_writes_goes_in_as_it_is_and_the_answer_is_what_was_said() {
    let (mut world, address) = led();
    world.write(&WITH, "Which colours?").expect("write");
    world.carry_out_now();
    assert_eq!(world.last_typed(), "Which colours?");
    world.begins(&address, "a", "Which colours?");
    assert_eq!(world.being_written(), None);
    world.goes_on(&address, "a", "1", 0, "I look.\n");
    world.goes_on(&address, "a", "2", 0, "Blue ");
    world.goes_on(&address, "a", "2", 0, "Blue ");
    world.goes_on(&address, "a", "2", 1, "and grey.");
    let written = world.being_written();
    assert_eq!(written.as_deref(), Some("I look.\n\nBlue and grey."));
    let other = Caller::Agent(USER_AGENT.into());
    let state = world.core.state_for(&other, Path::new(ROOT));
    assert_eq!((state.writing, state.chat), (vec![], vec![]));

    world.ends(&address, "a", "Blue and grey.");
    // The CLI does not wait for the last piece before it says that it has ended.
    world.goes_on(&address, "a", "2", 2, "\n");
    assert_eq!(world.being_written(), None);
    world.settle();
    let chat = [
        user("Which colours?", MessageState::Answered),
        manager("Blue and grey."),
    ];
    assert_eq!(world.chat(&WITH), chat);
    assert_eq!(world.times_typed(&address, TOOL), 0);
}

#[test]
fn it_is_known_before_whoever_types_says_that_it_is_typed() {
    let (mut world, address) = led();
    world.write(&WITH, "Which colours?").expect("write");
    let effects = world.core.take_effects(world.now_ms);
    world.begins(&address, "a", "Which colours?");
    world.ends(&address, "a", "Blue.");
    for effect in effects {
        world.carry_out(effect);
    }
    world.settle();
    let chat = [
        user("Which colours?", MessageState::Answered),
        manager("Blue."),
    ];
    assert_eq!(world.chat(&WITH), chat);
    assert_eq!(world.times_typed(&address, "Which colours?"), 1);
}

#[test]
fn a_cli_that_only_reports_the_end_answers_too() {
    let (mut world, address) = led();
    let ended = |said: &str| TurnEvent::Ended {
        prompt: Some("Which colours?".into()),
        said: Some(said.into()),
    };
    world.write(&WITH, "Which colours?").expect("write");
    world.carry_out_now();
    world.reports(&address, "a", ended("Blue."));
    let first = [
        user("Which colours?", MessageState::Answered),
        manager("Blue."),
    ];
    assert_eq!(world.chat(&WITH), first);

    // It says the end of the first one again while it is asked the same once more.
    world.write(&WITH, "Which colours?").expect("write");
    world.carry_out_now();
    world.reports(&address, "a", ended("Blue."));
    let given = user("Which colours?", MessageState::Given);
    assert_eq!(world.chat(&WITH)[2..], [given]);
    world.reports(&address, "b", ended("Still blue."));
    let second = [
        user("Which colours?", MessageState::Answered),
        manager("Still blue."),
    ];
    assert_eq!(world.chat(&WITH)[2..], second);

    // The next one can be typed before the end of this one is told.
    let typed = world.typed.len();
    world.write(&WITH, "Which colours?").expect("write");
    world.carry_out_now();
    world.write(&WITH, "And which font?").expect("write");
    world.go_on_until_typed(typed + 2);
    world.reports(&address, "c", ended("Blue again."));
    let third = [
        user("Which colours?", MessageState::Answered),
        user("And which font?", MessageState::Given),
        manager("Blue again."),
    ];
    assert_eq!(world.chat(&WITH)[4..], third);
}

#[test]
fn what_others_ask_a_manager_is_not_shown_to_the_user() {
    let (mut world, address) = led();
    world.write(&WITH, "Yes").expect("write");
    world.carry_out_now();
    world.begins(&address, "a", "Yes");
    world.ends(&address, "a", "Good.");
    let chat = world.chat(&WITH);
    for private in ["Yesterday's notes?", "Yes", "What is a cart? (Request 7)"] {
        world.begins(&address, private, private);
        world.goes_on(&address, private, "1", 0, "A list.");
        assert_eq!(world.being_written(), None);
        world.ends(&address, private, "A list.");
    }
    assert_eq!(world.chat(&WITH), chat);
}

#[test]
fn what_a_branch_manager_says_to_its_news_is_not_for_the_user() {
    let (mut world, _, address, branch) = with_branch_manager(World::with_manager_window());
    let change = ChangeBranch {
        why: String::new(),
        steps: vec![writes("api", None)],
    };
    let caller = Caller::Agent(address.clone());
    let changed = world.core.change_branch(&caller, change, world.now_ms);
    changed.expect("plan");
    world.settle();
    world.finish("pr-1-api", "Done", None).expect("finish");
    let news = world.last_typed();
    world.begins(&address, "a", &news);
    world.ends(&address, "a", "I read the change now.");
    assert_eq!(world.chat(&branch), []);

    world.write(&branch, "Is it fast?").expect("write");
    world.carry_out_now();
    let typed = world.last_typed();
    world.begins(&address, "b", &typed);
    world.ends(&address, "b", "Yes.");
    let chat = [user("Is it fast?", MessageState::Answered), manager("Yes.")];
    assert_eq!(world.chat(&branch), chat);
}

#[test]
fn a_command_goes_in_alone_and_nobody_waits_for_an_answer() {
    let (mut world, address) = led();
    world.is_at_work(&address);
    for text in ["Be short", "/compact", "And now?"] {
        world.write(&WITH, text).expect("write");
    }
    let typed = world.typed.len();
    world.ends_its_turn(&address);
    world.go_on_until_typed(typed + 3);
    let all = world.typed[typed..].iter().map(|(_, text)| text.as_str());
    assert_eq!(
        all.collect::<Vec<_>>(),
        ["Be short", "/compact", "And now?"]
    );

    world.begins(&address, "a", "And now? I typed /compact here.");
    world.ends(&address, "a", "Done.");
    world.settle();
    let given = user("/compact", MessageState::Given);
    assert_eq!(world.chat(&WITH)[1], given);
    assert_eq!(world.typed.len(), typed + 3);
}

#[test]
fn what_it_says_before_it_has_heard_from_others_is_not_the_answer() {
    for is_replaced in [false, true] {
        hears_from_others(is_replaced);
    }
}

fn hears_from_others(is_replaced: bool) {
    let (mut world, address) = led();
    world.write(&WITH, "It adds nothing").expect("write");
    world.carry_out_now();
    world.begins(&address, "a", "It adds nothing");
    let caller = Caller::Agent(address.clone());
    try_out(&mut world, &caller, claim("It adds an item"));
    world.ends(&address, "a", "I am having it tried out.");
    let chat = [
        user("It adds nothing", MessageState::Given),
        manager("I am having it tried out."),
    ];
    assert_eq!(world.chat(&WITH), chat);

    let runner = Caller::Agent(world.address_of(RUNNER));
    let finish = Finish {
        screen: None,
        answer: "It does not".into(),
        verdict: Some(Verdict::NeedsChanges),
    };
    let typed = world.typed.len();
    let finished = world.core.finish(&runner, finish, None, world.now_ms);
    finished.expect("finish");
    world.go_on_until_typed(typed + 1);
    let news = world.last_typed();
    world.begins(&address, "b", &news);
    if is_replaced {
        world.is_at_work(&address);
        world.replace_hub();
    }
    world.ends(&address, "b", "You are right.");
    let chat = world.chat(&WITH);
    assert_eq!(chat[0], user("It adds nothing", MessageState::Answered));
    assert_eq!(chat[2], manager("You are right."));
    assert_eq!(world.times_typed(&address, "no answer yet"), 0);
}

#[test]
fn what_comes_in_during_a_turn_for_somebody_else_is_answered_with_the_tool() {
    let (mut world, _, address, branch) = with_branch_manager(World::with_manager_window());
    let change = ChangeBranch {
        why: String::new(),
        steps: vec![writes("api", None)],
    };
    let caller = Caller::Agent(address.clone());
    let changed = world.core.change_branch(&caller, change, world.now_ms);
    changed.expect("plan");
    world.settle();
    world.finish("pr-1-api", "Done", None).expect("finish");
    world.is_at_work(&address);
    world.begins(&address, "a", "What is a cart? (Request 7)");
    world.write(&branch, "Is it fast?").expect("write");
    assert_refused(world.finish("pr-1", "It works", None), TOOL);
    world.ends(&address, "a", "A list.");
    let given = user("Is it fast?", MessageState::Given);
    assert_eq!(world.chat(&branch), [given]);
}

#[test]
fn a_question_that_is_not_there_yet_has_no_answer() {
    let (mut world, address) = led();
    world.begins(&address, "a", "What is a cart?");
    // Herdr still shows the previous stop, however long ago that was.
    world.settle();
    world.write(&WITH, "Which colours?").expect("write");
    world.carry_out_now();
    let tell = agent_hub_client::TellUser {
        text: "The tests pass.".into(),
    };
    let caller = Caller::Agent(address.clone());
    world.core.tell_user(&caller, tell, world.now_ms).unwrap();
    let chat = [
        user("Which colours?", MessageState::Given),
        manager("The tests pass."),
    ];
    assert_eq!(world.chat(&WITH), chat);

    world.ends(&address, "a", "A list.");
    world.begins(&address, "b", "Which colours?");
    world.ends(&address, "b", "Blue.");
    assert_eq!(
        world.chat(&WITH),
        [
            user("Which colours?", MessageState::Answered),
            manager("The tests pass."),
            manager("Blue."),
        ]
    );
}

#[test]
fn what_was_said_with_the_tool_is_not_there_twice() {
    let (mut world, address) = led();
    world.write(&WITH, "Which colours?").expect("write");
    world.carry_out_now();
    world.begins(&address, "a", "Which colours?");
    let tell = agent_hub_client::TellUser {
        text: "Blue.".into(),
    };
    let caller = Caller::Agent(address.clone());
    world.core.tell_user(&caller, tell, world.now_ms).unwrap();
    world.ends(&address, "a", "Blue.");
    let chat = [
        user("Which colours?", MessageState::Answered),
        manager("Blue."),
    ];
    assert_eq!(world.chat(&WITH), chat);
}

#[test]
fn whoever_goes_on_after_the_end_has_one_answer() {
    let (mut world, address) = led();
    world.write(&WITH, "Which colours?").expect("write");
    world.carry_out_now();
    world.begins(&address, "a", "Which colours?");
    world.ends(&address, "a", "Blue.");
    world.ends(&address, "a", "Blue and grey.");
    let chat = [
        user("Which colours?", MessageState::Answered),
        manager("Blue and grey."),
    ];
    assert_eq!(world.chat(&WITH), chat);
}

#[test]
fn whoever_is_stopped_is_not_told_to_answer() {
    let (mut world, address) = led();
    world.write(&WITH, "Which colours?").expect("write");
    world.carry_out_now();
    world.begins(&address, "a", "Which colours?");
    world.reports(&address, "a", TurnEvent::Stopped);
    world.ends(&address, "a", "Bl");
    // Some say nothing when they are stopped.
    world.write(&WITH, "And which font?").expect("write");
    world.carry_out_now();
    world.settle();
    let chat = [
        user("Which colours?", MessageState::Stopped),
        user("And which font?", MessageState::Stopped),
    ];
    assert_eq!(world.chat(&WITH), chat);
    assert_eq!(world.times_typed(&address, "no answer yet"), 0);
}

#[test]
fn a_cli_that_hands_over_nothing_after_all_is_asked_to_use_the_tool() {
    let (mut world, address) = led();
    world.write(&WITH, "Which colours?").expect("write");
    world.carry_out_now();
    world.is_done(&address);
    world.settle();
    assert_eq!(world.times_typed(&address, "no answer yet"), 1);
    assert_eq!(world.times_typed(&address, TOOL), 1);
    let unanswered = user("Which colours?", MessageState::NoAnswer);
    assert_eq!(world.chat(&WITH), [unanswered]);
}

#[test]
fn another_hub_still_knows_what_is_being_answered() {
    let (mut world, address) = led();
    world.write(&WITH, "Which colours?").expect("write");
    world.carry_out_now();
    world.begins(&address, "a", "Which colours?");
    world.is_at_work(&address);
    world.replace_hub();
    world.ends(&address, "a", "Blue.");
    let chat = [
        user("Which colours?", MessageState::Answered),
        manager("Blue."),
    ];
    assert_eq!(world.chat(&WITH), chat);
}
