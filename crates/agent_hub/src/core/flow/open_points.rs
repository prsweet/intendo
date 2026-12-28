use agent_hub_client::{
    AnswerPermission, LeadProject, OpenPoints, PointAuthor, PointState, UserPoints, Waiting,
    WaitingItem, WaitsFor,
};

use super::*;

fn add(text: &str, waits_for: WaitsFor) -> OpenPoints {
    OpenPoints::Add {
        text: text.into(),
        waits_for,
    }
}

fn close(id: PointId, result: &str) -> OpenPoints {
    OpenPoints::Close {
        id,
        result: result.into(),
        users_words: None,
    }
}

fn editor(action: OpenPoints) -> UserPoints {
    UserPoints {
        directory: ROOT.into(),
        action,
    }
}

#[test]
fn a_new_leader_inherits_the_question_and_keeps_the_first_authors_name() {
    let (mut world, manager) = trying::with_manager(World::new());
    let chat = Caller::Agent(USER_AGENT.into());
    world.may::<OpenPoints>(&manager).unwrap();
    let question = add("What about the old Mac?", WaitsFor::Anybody);
    let point = world.core.open_points(&manager, question, 1).unwrap();
    let work = |world: &World, who| world.core.recall(who, world.now_ms).unwrap().join("\n");
    assert!(work(&world, &manager).contains("old Mac?"));
    assert!(!work(&world, &chat).contains("old Mac?"));
    let request = world
        .core
        .lead_project(&chat, &LeadProject::default(), world.now_ms);
    assert!(request.unwrap().is_some());
    let state = world.core.project_state(Path::new(ROOT));
    let AgentStatus::NeedsUser(Need::Permission(permission)) =
        &state.agent(USER_AGENT).unwrap().status
    else {
        panic!("the takeover needs approval")
    };
    let allow = AnswerPermission {
        id: permission.id,
        allow: true,
    };
    world.core.answer_permission(allow, world.now_ms).unwrap();
    world.settle();
    assert!(work(&world, &chat).contains("old Mac?"));
    let result = world
        .core
        .open_points(&chat, close(point[0].id, "It works"), world.now_ms)
        .unwrap();
    assert_eq!(result[0].added_by, point[0].added_by);
    assert!(!work(&world, &chat).contains("Open points"));
}

#[test]
fn a_user_point_without_a_quote_can_only_be_closed_in_the_editor() {
    let (mut world, _, address, _) = user_chat::with_branch_manager(World::new());
    world.is_at_work(&address);
    let manager = Caller::Agent(address);
    let chat = Caller::Agent(USER_AGENT.into());
    world.may::<OpenPoints>(&manager).unwrap();
    world.may::<OpenPoints>(&chat).unwrap();
    assert!(world.may::<UserPoints>(&manager).is_err());
    assert!(world.may::<UserPoints>(&chat).is_err());
    world.may::<UserPoints>(&Caller::Editor).unwrap();
    let question = add("Ready?", WaitsFor::User);
    let first = world.core.open_points(&manager, question, 11).unwrap();
    let other = add("Try it?", WaitsFor::Anybody);
    world.core.open_points(&chat, other, 12).unwrap();
    world.replace_hub();
    let directory = Path::new(ROOT);
    let state = world.core.state_for(&Caller::Editor, directory);
    assert_eq!(state.points[0], first[0]);
    assert!(world.core.state_for(&chat, directory).points.is_empty());
    assert_eq!(
        state.waiting(),
        [Waiting {
            since_ms: Some(11),
            what: WaitingItem::Point(&first[0])
        }]
    );
    let finish = close(first[0].id, "Yes");
    assert!(world.core.open_points(&chat, finish.clone(), 13).is_err());
    assert!(
        world
            .core
            .open_points(&manager, finish.clone(), 14)
            .is_err()
    );
    let answer = world.core.user_points(editor(finish.clone()), 15).unwrap();
    assert_eq!(
        answer[0].state,
        PointState::Done {
            by: PointAuthor::User,
            at_ms: 15,
            result: "Yes".into(),
            users_words: None,
        }
    );
    assert!(world.core.user_points(editor(finish), 16).is_err());
    let after = world.core.project_state(directory);
    assert!(after.waiting().is_empty());
    assert_eq!(after.plans, state.plans);
    assert_eq!(after.points[0], answer[0]);
    let more = world
        .core
        .user_points(editor(add("Ready?", WaitsFor::User)), 17)
        .unwrap();
    assert_eq!(more[0].id, PointId(3));
    assert_eq!(more[0].added_by, PointAuthor::User);
}

#[test]
fn a_chat_keeps_the_users_words_for_either_kind_of_point() {
    let mut world = World::new();
    let chat = Caller::Agent(USER_AGENT.into());
    for who in [WaitsFor::User, WaitsFor::Anybody] {
        let added = world
            .core
            .open_points(&chat, add("Which colour?", who), 1)
            .unwrap();
        let answer = |words: &str| OpenPoints::Close {
            id: added[0].id,
            result: "Blue".into(),
            users_words: Some(words.into()),
        };
        if who == WaitsFor::User {
            for missing in ["", "  ", "none", " NoNe "] {
                let error = world
                    .core
                    .open_points(&chat, answer(missing), 2)
                    .unwrap_err();
                assert!(error.to_string().contains("users_words"));
            }
        }
        let closed = world
            .core
            .open_points(&chat, answer("  Keep it blue.  "), 3)
            .unwrap();
        assert!(matches!(&closed[0].state, PointState::Done {
            by: PointAuthor::Chat(_), users_words: Some(words), ..
        } if words == "Keep it blue."));
        assert!(
            closed[0]
                .in_words()
                .contains("Blue\nThe user said “Keep it blue.”")
        );
        assert!(
            world
                .core
                .project_state(Path::new(ROOT))
                .waiting()
                .is_empty()
        );
    }
}

#[test]
fn a_repeat_even_at_the_limit_keeps_the_original_words_author_and_recipient() {
    let mut world = World::new();
    let chat = Caller::Agent(USER_AGENT.into());
    let first = world
        .core
        .user_points(editor(add("Try it?", WaitsFor::User)), 1)
        .unwrap();
    for number in 2..=20 {
        let add = add(&format!("Point {number}"), WaitsFor::Anybody);
        world.core.open_points(&chat, add, number).unwrap();
    }
    let again = add("  TRY  it? ", WaitsFor::Anybody);
    assert_eq!(world.core.open_points(&chat, again, 21).unwrap(), first);
    let more = add("Also this?", WaitsFor::User);
    let problem = world.core.open_points(&chat, more.clone(), 22).unwrap_err();
    assert!(problem.to_string().contains("Close some first"));
    world
        .core
        .open_points(&chat, close(PointId(2), "Done"), 23)
        .unwrap();
    let added = world.core.open_points(&chat, more, 24).unwrap();
    assert_eq!(added[0].id, PointId(21));
}

#[test]
fn a_question_and_its_result_each_take_one_short_line() {
    let mut world = World::new();
    let core = &mut world.core;
    let chat = Caller::Agent(USER_AGENT.into());
    let valid = "字".repeat(240);
    let point = core
        .open_points(&chat, add(&valid, WaitsFor::Anybody), 1)
        .unwrap();
    let too_long = format!("{valid}字");
    for invalid in ["  ", "line\nbreak", &too_long] {
        assert!(
            core.open_points(&chat, add(invalid, WaitsFor::Anybody), 2)
                .is_err()
        );
        assert!(
            core.open_points(&chat, close(point[0].id, invalid), 3)
                .is_err()
        );
    }
    assert_eq!(core.open_points(&chat, OpenPoints::List, 4).unwrap(), point);
}
