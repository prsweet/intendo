use agent_hub_client::{
    AnswerPermission, ChatMessage, LeadProject, MessageState, Need, Seat, Speaker, TellUser,
    WriteToManager,
};

use super::*;

const STATED: &str = "The user writes to you in Intendo:";

fn managed() -> (World, PlanId, String, Seat) {
    with_branch_manager(with_tell_user())
}

/// The manager's CLI does not hand over what is said.
fn with_tell_user() -> World {
    let mut world = World::with_manager_window();
    let project = Project::of(Path::new(ROOT));
    let files = world.core.files.get_mut(project.id()).expect("files");
    let lead = files
        .agents
        .iter_mut()
        .find(|agent| agent.name == "lead")
        .expect("lead");
    lead.program = agent_files::Program::Cli {
        id: "opencode".into(),
        model: None,
        effort: None,
    };
    world.core.clis.push(InstalledCli {
        id: "opencode".into(),
        name: "OpenCode".into(),
        roles: Role::ALL.to_vec(),
        ..InstalledCli::default()
    });
    world
}

pub(super) fn with_branch_manager(mut world: World) -> (World, PlanId, String, Seat) {
    let plan = world
        .propose(vec![branch("pr-1", true, vec![])])
        .expect("propose");
    world.approve(plan);
    let seat = Seat::BranchManager {
        plan,
        branch: BranchId("pr-1".into()),
    };
    let address = world.address_of("pr-1");
    (world, plan, address, seat)
}

fn led() -> World {
    let mut world = World::with_manager_window();
    lead(&mut world, USER_AGENT);
    world
}

fn lead(world: &mut World, address: &str) {
    world.core.tools_connected(address, world.now_ms);
    if !world.core.terminals.contains_key(address) {
        let record = record(&world.root, address, "idle");
        world.core.terminal_changed(record, world.now_ms);
    }
    let caller = Caller::Agent(address.into());
    let asks = world
        .core
        .lead_project(&caller, &LeadProject::default(), world.now_ms);
    if asks.expect("lead").is_none() {
        return;
    }
    let project = world.core.project_state(Path::new(&world.root));
    let agent = project.agent(address).expect("the chat");
    let AgentStatus::NeedsUser(Need::Permission(permission)) = &agent.status else {
        panic!("the user was not asked")
    };
    let id = permission.id;
    let yes = AnswerPermission { id, allow: true };
    world
        .core
        .answer_permission(yes, world.now_ms)
        .expect("the user says yes");
    // It ends the turn in which it asked.
    world.ends_its_turn(address);
}

impl World {
    pub(super) fn write(&mut self, with: &Seat, text: &str) -> Result<ChatMessage> {
        let id = format!("write-{}", self.core.last_message + 1);
        self.write_as(with, text, &id)
    }

    fn write_as(&mut self, with: &Seat, text: &str, id: &str) -> Result<ChatMessage> {
        let write = WriteToManager {
            directory: self.root.clone().into(),
            with: with.clone(),
            text: text.into(),
            id: id.into(),
        };
        let now_ms = self.now_ms;
        self.core.write_to_manager(write, now_ms)
    }

    fn says(&mut self, address: &str, text: &str) -> Result<()> {
        let caller = Caller::Agent(address.into());
        self.may::<TellUser>(&caller)?;
        let tell = TellUser { text: text.into() };
        self.core.tell_user(&caller, tell, self.now_ms)
    }

    /// Does what is asked now, and lets no time pass in which somebody could be reminded.
    pub(super) fn carry_out_now(&mut self) {
        for effect in self.core.take_effects(self.now_ms) {
            self.carry_out(effect);
        }
    }

    pub(super) fn is_at_work(&mut self, address: &str) {
        self.core.terminal_updated(address, self.now_ms, |it| {
            it.status = Some("working".into())
        });
    }

    pub(super) fn chat(&mut self, with: &Seat) -> Vec<(String, Option<MessageState>)> {
        let state = self.core.project_state(Path::new(&self.root));
        let chat = state.chat_with(with).map(|it| {
            let state = match it.from {
                Speaker::User { state, .. } => Some(state),
                Speaker::Manager { .. } => None,
            };
            (it.text.clone(), state)
        });
        chat.collect()
    }

    pub(super) fn times_typed(&self, address: &str, text: &str) -> usize {
        self.typed_to(address).matches(text).count()
    }
}

pub(super) fn user(text: &str, state: MessageState) -> (String, Option<MessageState>) {
    (text.into(), Some(state))
}

pub(super) fn manager(text: &str) -> (String, Option<MessageState>) {
    (text.into(), None)
}

#[test]
fn a_manager_gets_what_the_user_writes_and_answers_with_a_tool() {
    let (mut world, _, lead, branch) = managed();
    world.write(&branch, "Which colours?").expect("write");
    assert_eq!(
        world.chat(&branch),
        [user("Which colours?", MessageState::Waiting)]
    );
    world.carry_out_now();
    assert_eq!(
        world.chat(&branch),
        [user("Which colours?", MessageState::Given)]
    );
    world.says(&lead, "Blue and grey.").expect("answer");
    world.settle();
    assert_eq!(
        world.chat(&branch),
        [
            user("Which colours?", MessageState::Answered),
            manager("Blue and grey.")
        ]
    );
    assert_eq!(world.times_typed(&lead, "Which colours?"), 1);
    assert!(
        world
            .typed_to(&lead)
            .contains("Put your complete answer into `tell_user`")
    );
    assert!(!world.typed_to(&lead).contains("has no answer yet"));
    assert_eq!(world.chat(&Seat::ProjectManager), []);
}

#[test]
fn a_chat_that_the_user_brought_along_has_the_same_chat() {
    let mut world = led();
    world.write(&Seat::ProjectManager, "What is left?").unwrap();
    world.carry_out_now();
    world.says(USER_AGENT, "Two bugs.").expect("answer");
    world.settle();
    let chat = [
        user("What is left?", MessageState::Answered),
        manager("Two bugs."),
    ];
    assert_eq!(world.chat(&Seat::ProjectManager), chat);
}

#[test]
fn whoever_does_not_answer_is_reminded_once_and_then_the_user_is_told() {
    let (mut world, _, lead, branch) = managed();
    world.write(&branch, "Why two steps?").expect("write");
    world.settle();
    assert_eq!(world.times_typed(&lead, "Why two steps?"), 1);
    assert_eq!(world.times_typed(&lead, "The user has no answer yet"), 1);
    assert_eq!(
        world.chat(&branch),
        [user("Why two steps?", MessageState::NoAnswer)]
    );
    // Nobody knows whether this is about it, and the user sees both.
    world.says(&lead, "The first step is done.").expect("late");
    assert_eq!(
        world.chat(&branch),
        [
            user("Why two steps?", MessageState::NoAnswer),
            manager("The first step is done.")
        ]
    );
}

#[test]
fn a_plan_is_an_answer_and_a_yes_in_the_chat_approves_nothing() {
    let mut world = led();
    let with = Seat::ProjectManager;
    world.write(&with, "Make it faster").expect("write");
    world.carry_out_now();
    let plan = world
        .propose(vec![branch("pr-1", false, vec![writes("api", None)])])
        .expect("propose");
    let answered = user("Make it faster", MessageState::Answered);
    assert_eq!(world.chat(&with), std::slice::from_ref(&answered));

    world.write(&with, "Yes, do it").expect("write");
    world.settle();
    assert_eq!(world.core.plan(plan).unwrap().state, PlanState::Proposed);
    assert!(world.launches.is_empty());
}

#[test]
fn what_a_manager_changes_in_its_branch_is_an_answer_too() {
    let (mut world, plan, lead, branch) = managed();
    world.write(&branch, "Add a test").expect("write");
    world.carry_out_now();
    let change = ChangeBranch {
        why: String::new(),
        steps: vec![writes("api", None)],
    };
    world
        .core
        .change_branch(&Caller::Agent(lead), change, world.now_ms)
        .expect("plan");
    let answered = user("Add a test", MessageState::Answered);
    assert_eq!(world.chat(&branch), std::slice::from_ref(&answered));
    world.settle();

    // The same steps again change nothing, so they tell the user nothing.
    world.write(&branch, "And another one").expect("write");
    world.carry_out_now();
    let lead = world.address_of("pr-1");
    let same = ChangeBranch {
        why: String::new(),
        steps: vec![writes("api", None)],
    };
    let caller = Caller::Agent(lead);
    world
        .core
        .change_branch(&caller, same, world.now_ms)
        .expect("plan");
    let given = user("And another one", MessageState::Given);
    assert_eq!(world.chat(&branch)[1], given);

    world.finish("pr-1-api", "Done", None).expect("finish");
    world.write(&branch, "It is too slow").expect("write");
    world.carry_out_now();
    let back = DecideStep {
        revision: world.revision(plan, "pr-1"),
        plan,
        branch: BranchId("pr-1".into()),
        step: StepId("api".into()),
        decision: StepDecision::SendBack {
            note: "Too slow".into(),
        },
    };
    world
        .core
        .decide_step(&caller, back, world.now_ms)
        .expect("back");
    let answered = user("It is too slow", MessageState::Answered);
    assert_eq!(world.chat(&branch).last(), Some(&answered));
}

#[test]
fn what_is_written_during_a_turn_waits_and_comes_together() {
    let (mut world, _, lead, branch) = managed();
    world.is_at_work(&lead);
    world.write(&branch, "First").expect("write");
    world.write(&branch, "Second").expect("write");
    world.settle();
    let waiting = [
        user("First", MessageState::Waiting),
        user("Second", MessageState::Waiting),
    ];
    assert_eq!(world.chat(&branch), waiting);
    // What it says now was not said with these in mind.
    world.says(&lead, "I have looked at the files.").unwrap();
    assert_eq!(world.chat(&branch)[..2], waiting);

    let typed = world.typed.len();
    world.ends_its_turn(&lead);
    world.carry_out_now();
    assert_eq!(world.typed.len(), typed + 1);
    assert!(world.typed[typed].1.contains("First\n\nSecond"));
}

#[test]
fn a_message_that_may_have_arrived_is_not_typed_again_but_named_with_the_next() {
    for lost in [Sent::Unknown, Sent::Refused("cannot type".into())] {
        let (mut world, _, lead, branch) = managed();
        world.write(&branch, "Use Postgres").expect("write");
        world.core.take_effects(world.now_ms);
        world.core.sent(&lead, lost, world.now_ms);
        world.settle();
        world.replace_hub();
        assert_eq!(
            world.chat(&branch),
            [user("Use Postgres", MessageState::Uncertain)]
        );
        assert_eq!(world.times_typed(&lead, "Use Postgres"), 0);
        assert_eq!(world.times_typed(&lead, "The user has no answer yet"), 0);

        world.write(&branch, "And Redis").expect("write");
        world.carry_out_now();
        assert!(
            world
                .typed_to(&lead)
                .contains("(You may have this one already.)\nUse Postgres\n\nAnd Redis")
        );
        world.says(&lead, "Both are in.").expect("answer");
        assert_eq!(
            world.chat(&branch)[..2],
            [
                user("Use Postgres", MessageState::Answered),
                user("And Redis", MessageState::Answered)
            ]
        );
    }
}

#[test]
fn another_hub_goes_on_with_the_chat_and_types_nothing_twice() {
    let (mut world, _, lead, branch) = managed();
    world.write(&branch, "Which colours?").expect("write");
    world.carry_out_now();
    world.is_at_work(&lead);
    world.write(&branch, "And which font?").expect("write");
    world.replace_hub();
    assert_eq!(
        world.chat(&branch),
        [
            user("Which colours?", MessageState::Given),
            user("And which font?", MessageState::Waiting)
        ]
    );
    world.ends_its_turn(&lead);
    world.settle();
    assert_eq!(world.times_typed(&lead, "Which colours?"), 1);
    assert_eq!(world.times_typed(&lead, "And which font?"), 1);
}

#[test]
fn a_hub_that_ends_while_it_types_leaves_it_uncertain() {
    let (mut world, _, lead, branch) = managed();
    world.write(&branch, "Use Postgres").expect("write");
    let is_typed = |effect: &Effect| matches!(effect, Effect::Send { .. });
    assert!(world.core.take_effects(world.now_ms).iter().any(is_typed));
    world.replace_hub();
    let uncertain = user("Use Postgres", MessageState::Uncertain);
    assert_eq!(world.chat(&branch), [uncertain]);
    assert_eq!(world.times_typed(&lead, "Use Postgres"), 0);
}

#[test]
fn an_idle_chat_reports_a_model_limit_even_without_a_message_to_send() {
    let mut world = led();
    world
        .core
        .terminal_updated(USER_AGENT, world.now_ms, |record| {
            record.foreground = Some(Foreground {
                name: "opencode".into(),
                ..Foreground::default()
            });
            record.status = Some("working".into());
        });
    world.ends_its_turn(USER_AGENT);
    let effects = world.core.take_effects(world.now_ms);
    assert!(
        effects
            .iter()
            .any(|effect| matches!(effect, Effect::ReadScreen(address) if address == USER_AGENT))
    );
    let screen = "  Free limit reached                     esc\n  You've used today's free messages.\n  don't show again     dismiss    subscribe";
    world
        .core
        .screen_read(USER_AGENT, screen.into(), world.now_ms);
    assert_eq!(
        world.core.terminals[USER_AGENT].need,
        Some(Need::ModelLimit)
    );
    world.is_at_work(USER_AGENT);
    assert_eq!(world.core.terminals[USER_AGENT].need, None);
}

#[test]
fn a_model_limit_keeps_the_message_waiting_without_asking_a_question() {
    let (mut world, _, lead, branch) = managed();
    let before = world.need_of("pr-1");
    world.write(&branch, "Use Postgres").unwrap();
    world.core.take_effects(world.now_ms);
    world.core.sent(&lead, Sent::ModelLimit, world.now_ms);
    assert_eq!(world.need_of("pr-1"), Some(Need::ModelLimit));
    assert_eq!(
        world.chat(&branch),
        [user("Use Postgres", MessageState::Waiting)]
    );
    world.settle();
    assert_eq!(world.times_typed(&lead, "Use Postgres"), 1);
    assert_eq!(world.need_of("pr-1"), before);
}

#[test]
fn what_could_not_be_typed_yet_is_typed_later() {
    for not_yet in [Sent::NotNow, Sent::Question] {
        let (mut world, _, lead, branch) = managed();
        world.write(&branch, "Use Postgres").expect("write");
        world.core.take_effects(world.now_ms);
        world.core.sent(&lead, not_yet, world.now_ms);
        let waiting = user("Use Postgres", MessageState::Waiting);
        assert_eq!(world.chat(&branch), [waiting]);
        world.settle();
        assert_eq!(world.times_typed(&lead, "Use Postgres"), 1);
    }
}

#[test]
fn what_becomes_known_late_changes_nothing_for_whoever_has_it_now() {
    for late in [Sent::Unknown, Sent::NotNow, Sent::In { turn: 1 }] {
        let mut world = led();
        let with = Seat::ProjectManager;
        world.write(&with, "Which ones?").expect("write");
        // It is on its way to the first one when the second takes over.
        world.core.take_effects(world.now_ms);
        lead(&mut world, "second");
        world.carry_out_now();
        world.says("second", "Login.").expect("answer");
        world.core.sent(USER_AGENT, late, world.now_ms);
        world.settle();
        let chat = [
            user("Which ones?", MessageState::Answered),
            manager("Login."),
        ];
        assert_eq!(world.chat(&with), chat);
        assert_eq!(world.times_typed("second", "Which ones?"), 1);
    }
}

#[test]
fn whoever_gets_the_address_of_a_manager_later_is_somebody_else() {
    let mut world = led();
    let with = Seat::ProjectManager;
    world.write(&with, "Which ones?").expect("write");
    world.carry_out_now();
    world
        .core
        .terminal_ended(USER_AGENT, End::Lost, world.now_ms);
    let mut again = record(ROOT, USER_AGENT, "idle");
    again.created_ms = world.now_ms;
    world.core.terminal_changed(again, world.now_ms);
    lead(&mut world, USER_AGENT);
    world.carry_out_now();
    assert_eq!(world.times_typed(USER_AGENT, "Which ones?"), 2);
}

#[test]
fn a_word_in_between_is_not_the_answer_while_something_is_tried_out() {
    use super::trying::{RUNNER, claim, try_out, with_manager};
    let (mut world, caller) = with_manager(with_tell_user());
    let Caller::Agent(address) = caller.clone() else {
        panic!("a manager is an agent")
    };
    let with = Seat::ProjectManager;
    world.write(&with, "It adds nothing").expect("write");
    world.carry_out_now();
    try_out(&mut world, &caller, claim("It adds an item"));
    world.says(&address, "I am having it tried out.").unwrap();
    world.settle();
    let given = user("It adds nothing", MessageState::Given);
    assert_eq!(world.chat(&with)[0], given);
    assert_eq!(world.times_typed(&address, "no answer yet"), 0);

    world
        .finish(RUNNER, "It does not", Some(Verdict::NeedsChanges))
        .expect("finish");
    assert_eq!(world.times_typed(&address, "no answer yet"), 1);
    assert_eq!(
        world.chat(&with)[0],
        user("It adds nothing", MessageState::NoAnswer)
    );
    world.says(&address, "You are right.").expect("answer");
    // The user had been told already that nothing came.
    assert_eq!(world.chat(&with).len(), 3);
}

#[test]
fn a_manager_that_has_left_is_called_back_for_a_message() {
    let (mut world, _, lead, branch) = managed();
    let change = ChangeBranch {
        why: String::new(),
        steps: vec![writes("api", None)],
    };
    world
        .core
        .change_branch(&Caller::Agent(lead.clone()), change, world.now_ms)
        .expect("plan");
    world.settle();
    world.finish("pr-1-api", "Done", None).expect("finish");
    world.finish("pr-1", "It works", None).expect("finish");
    world
        .core
        .terminal_ended(&lead, End::Finished, world.now_ms);
    world.settle();
    assert_eq!(world.address_of("pr-1"), lead);
    world.write(&branch, "Is it fast?").expect("write");
    world.settle();
    let next = world.address_of("pr-1");
    assert_ne!(next, lead);
    assert_eq!(world.times_typed(&next, "Is it fast?"), 1);

    // This one leaves without an answer.
    world.write(&branch, "And on a phone?").expect("write");
    world.carry_out_now();
    assert_eq!(world.times_typed(&next, "And on a phone?"), 1);
    world
        .core
        .terminal_ended(&next, End::Finished, world.now_ms);
    world.settle();
    let last = world.address_of("pr-1");
    assert_ne!(last, next);
    assert_eq!(world.times_typed(&last, "And on a phone?"), 1);
}

#[test]
fn a_new_manager_gets_what_the_one_before_left_open() {
    let mut world = led();
    let with = Seat::ProjectManager;
    world.write(&with, "What is left?").expect("write");
    world.carry_out_now();
    world.says(USER_AGENT, "Two bugs.").expect("answer");
    world.write(&with, "Which ones?").expect("write");
    world.carry_out_now();
    assert_eq!(world.times_typed(USER_AGENT, "Which ones?"), 1);

    lead(&mut world, "second");
    world.carry_out_now();
    let typed = world.typed_to("second");
    assert!(typed.contains("User: What is left?\n\nManager: Two bugs."));
    let (_, new) = typed.split_once(STATED).expect("the open one");
    assert!(new.contains("Which ones?") && !new.contains("What is left?"));

    // It is not theirs any more.
    assert_refused(world.says(USER_AGENT, "These two."), "tell_user");
    world.says("second", "Login and search.").expect("answer");
    assert_eq!(
        world.chat(&with)[2..],
        [
            user("Which ones?", MessageState::Answered),
            manager("Login and search.")
        ]
    );
}

#[test]
fn a_branch_is_not_handed_in_over_what_the_user_just_wrote() {
    let (mut world, plan, lead, branch) = managed();
    let change = ChangeBranch {
        why: String::new(),
        steps: vec![writes("api", None)],
    };
    world
        .core
        .change_branch(&Caller::Agent(lead.clone()), change, world.now_ms)
        .expect("plan");
    world.settle();
    world.finish("pr-1-api", "Done", None).expect("finish");
    world.is_at_work(&lead);
    world.write(&branch, "Only for admins").expect("write");
    assert_refused(world.finish("pr-1", "It works", None), "Only for admins");
    assert_eq!(
        world.chat(&branch),
        [user("Only for admins", MessageState::Given)]
    );
    world.finish("pr-1", "Only for admins now", None).unwrap();
    assert_eq!(world.times_typed(&lead, "Only for admins"), 0);

    world.write(&branch, "Thanks").expect("write");
    world.merge(plan, "pr-1").expect("merge");
    world.settle();
    let chat = world.chat(&branch);
    assert!(
        chat.iter()
            .all(|(_, state)| *state != Some(MessageState::Given))
    );
    assert_refused(world.write(&branch, "One more"), "closed already");
}

#[test]
fn a_command_that_waits_hides_nothing_from_a_branch_that_is_handed_in() {
    let (mut world, _, lead, branch) = managed();
    let change = ChangeBranch {
        why: String::new(),
        steps: vec![writes("api", None)],
    };
    world
        .core
        .change_branch(&Caller::Agent(lead.clone()), change, world.now_ms)
        .expect("plan");
    world.settle();
    world.finish("pr-1-api", "Done", None).expect("finish");
    world.is_at_work(&lead);
    world.write(&branch, "/compact").expect("write");
    world.write(&branch, "Only for admins").expect("write");
    assert_refused(world.finish("pr-1", "It works", None), "Only for admins");
    let chat = [
        user("/compact", MessageState::Waiting),
        user("Only for admins", MessageState::Given),
    ];
    assert_eq!(world.chat(&branch), chat);
}

#[test]
fn a_message_that_is_sent_again_is_there_once() {
    let (mut world, _, lead, branch) = managed();
    let first = world.write_as(&branch, "Hello", "a").expect("write");
    world.settle();
    let again = world.write_as(&branch, "Hello", "a").expect("again");
    assert_eq!(first.id, again.id);
    world.settle();
    assert_eq!(world.times_typed(&lead, "Hello"), 1);
    let other = world.write_as(&branch, "Hello", "b").expect("another");
    assert_ne!(first.id, other.id);
}

#[test]
fn it_is_between_the_user_and_a_manager() {
    let mut world = World::with_manager_window();
    let plan = world
        .propose(vec![branch("pr-1", false, vec![writes("api", None)])])
        .expect("propose");
    world.approve(plan);
    let writer = world.address_of("pr-1-api");
    assert_refused(world.says(&writer, "Hello"), "is not for an employee");
    assert_refused(world.says(USER_AGENT, "Hello"), "outside of a plan");
    let branch = BranchId("pr-1".into());
    let seat = Seat::BranchManager { plan, branch };
    assert_refused(world.write(&seat, "Hello"), "nobody leads pr-1");
    assert_refused(world.write(&Seat::ProjectManager, "  "), "empty");
    let writer = Caller::Agent(writer);
    assert_refused(world.may::<WriteToManager>(&writer), "only the user");
}

#[test]
fn a_long_chat_keeps_its_end_and_what_still_waits() {
    let mut world = World::with_manager_window();
    let with = Seat::ProjectManager;
    world.write(&with, "Nobody leads yet").expect("write");
    lead(&mut world, USER_AGENT);
    world.is_at_work(USER_AGENT);
    for number in 0..310 {
        world.says(USER_AGENT, &format!("Number {number}")).unwrap();
    }
    let chat = world.chat(&with);
    assert_eq!(chat.len(), 301);
    assert_eq!(chat[0], user("Nobody leads yet", MessageState::Waiting));
    assert_eq!(chat[300], manager("Number 309"));
}
