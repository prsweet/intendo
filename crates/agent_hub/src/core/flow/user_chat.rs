use agent_hub_client::{
    AnswerPermission, ChatMessage, MessageState, Need, Seat, Speaker, TellUser, WriteToManager,
};

use super::*;

const STATED: &str = "The user writes to you in Intendo:";

fn managed() -> (World, PlanId, String, Seat) {
    let (world, plan) = super::sentences::approved(true, vec![]);
    let seat = Seat::BranchManager {
        plan,
        branch: BranchId("pr-1".into()),
    };
    let address = world.address_of("pr-1");
    (world, plan, address, seat)
}

fn led() -> World {
    let mut world = World::new();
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
    let asks = world.core.lead_project(&caller, None, world.now_ms);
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
        .answer_permission(&Caller::Editor, yes, world.now_ms)
        .expect("the user says yes");
    // It ends the turn in which it asked.
    world.ends_its_turn(address);
}

impl World {
    fn write(&mut self, with: &Seat, text: &str) -> Result<ChatMessage> {
        let id = format!("{text} at {}", self.now_ms);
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
        self.core.write_to_manager(&Caller::Editor, write, now_ms)
    }

    fn says(&mut self, address: &str, text: &str) -> Result<()> {
        let caller = Caller::Agent(address.into());
        let tell = TellUser { text: text.into() };
        self.core.tell_user(&caller, tell, self.now_ms)
    }

    /// Does what is asked now, and lets no time pass in which somebody could be reminded.
    fn carry_out_now(&mut self) {
        for effect in self.core.take_effects() {
            self.carry_out(effect);
        }
    }

    fn is_at_work(&mut self, address: &str) {
        self.core.terminal_updated(address, self.now_ms, |it| {
            it.status = Some("working".into())
        });
    }

    fn chat(&mut self, with: &Seat) -> Vec<(String, Option<MessageState>)> {
        let state = self.core.project_state(Path::new(&self.root));
        let chat = state.chat_with(with).map(|it| {
            let state = match it.from {
                Speaker::User { state } => Some(state),
                Speaker::Manager { .. } => None,
            };
            (it.text.clone(), state)
        });
        chat.collect()
    }

    fn times_typed(&self, address: &str, text: &str) -> usize {
        self.typed_to(address).matches(text).count()
    }
}

fn user(text: &str, state: MessageState) -> (String, Option<MessageState>) {
    (text.into(), Some(state))
}

fn manager(text: &str) -> (String, Option<MessageState>) {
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
    assert!(world.typed_to(&lead).contains("Answer with `tell_user`"));
    assert!(!world.typed_to(&lead).contains("has no answer"));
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
    assert_eq!(world.times_typed(&lead, "The user has no answer"), 1);
    assert_eq!(
        world.chat(&branch),
        [user("Why two steps?", MessageState::NoAnswer)]
    );
    world.says(&lead, "One needs the other.").expect("late");
    assert_eq!(
        world.chat(&branch),
        [
            user("Why two steps?", MessageState::Answered),
            manager("One needs the other.")
        ]
    );
}

#[test]
fn an_answer_is_not_for_what_was_left_open_before_the_last_one() {
    let mut world = led();
    let with = Seat::ProjectManager;
    world.write(&with, "Why?").expect("write");
    world.settle();
    let left = user("Why?", MessageState::NoAnswer);
    assert_eq!(world.chat(&with), std::slice::from_ref(&left));
    world.write(&with, "How?").expect("write");
    world.carry_out_now();
    world.says(USER_AGENT, "Like this.").expect("answer");
    world
        .says(USER_AGENT, "The branch is ready.")
        .expect("tell");
    assert_eq!(world.chat(&with)[0], left);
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
fn the_steps_of_a_branch_are_an_answer_too() {
    let (mut world, _, lead, branch) = managed();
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
    assert_eq!(
        world.chat(&branch),
        [user("Add a test", MessageState::Answered)]
    );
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
        world.core.take_effects();
        world.core.sent(&lead, lost, world.now_ms);
        world.settle();
        world.replace_hub();
        assert_eq!(
            world.chat(&branch),
            [user("Use Postgres", MessageState::Uncertain)]
        );
        assert_eq!(world.times_typed(&lead, "Use Postgres"), 0);
        assert_eq!(world.times_typed(&lead, "The user has no answer"), 0);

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
    let (mut world, plan) = super::sentences::approved(false, vec![writes("api", None)]);
    let writer = world.address_of("pr-1-api");
    assert_refused(world.says(&writer, "Hello"), "is not for an employee");
    assert_refused(world.says(USER_AGENT, "Hello"), "outside of a plan");
    let branch = BranchId("pr-1".into());
    let seat = Seat::BranchManager { plan, branch };
    assert_refused(world.write(&seat, "Hello"), "nobody leads pr-1");
    assert_refused(world.write(&Seat::ProjectManager, "  "), "empty");
    let write = WriteToManager {
        directory: ROOT.into(),
        with: Seat::ProjectManager,
        text: "I am the user".into(),
        id: String::new(),
    };
    let caller = Caller::Agent(writer);
    let written = world.core.write_to_manager(&caller, write, world.now_ms);
    assert_refused(written, "only the user");
}

#[test]
fn a_long_chat_keeps_its_end_and_what_still_waits() {
    let mut world = World::new();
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
