//! Chats that were started in another folder than that of the project they are for.

use std::path::PathBuf;

use agent_hub_client::{
    Agent, AgentStatus, AnswerPermission, Chat, LeadProject, NameAgent, Named, OpenPoints,
    Permission, WaitsFor,
};
use tempfile::TempDir;

use super::*;

/// `t1` and `t2` were started in the home folder, `t3` in the project and `t4` in another one.
struct Folders {
    world: World,
    directory: TempDir,
}

impl Folders {
    fn new() -> Self {
        let directory = tempfile::tempdir().unwrap();
        let mut world = World::new(&[("t1", ""), ("t2", ""), ("t3", ""), ("t4", "")]);
        for (address, folder) in [("t1", "."), ("t2", "."), ("t3", "app"), ("t4", "shop")] {
            let folder = directory.path().join(folder);
            std::fs::create_dir_all(&folder).unwrap();
            world.update(address, |record| record.cwd = folder.display().to_string());
        }
        world.core.take_effects(world.now_ms);
        Self { world, directory }
    }

    fn folder(&self, name: &str) -> PathBuf {
        self.directory.path().join(name).canonicalize().unwrap()
    }

    fn who_is_in(&mut self, name: &str) -> Vec<Agent> {
        let folder = self.folder(name);
        self.world.core.project_state(&folder).agents
    }

    fn addresses_in(&mut self, name: &str) -> Vec<String> {
        let agents = self.who_is_in(name).into_iter();
        agents.map(|agent| agent.address).collect()
    }

    fn lead(&mut self, address: &str, folder: Option<&str>) -> Result<Option<String>> {
        let call = LeadProject {
            terminal: None,
            folder: folder.map(Into::into),
        };
        let now_ms = self.world.now_ms;
        self.world
            .core
            .lead_project(&World::agent(address), &call, now_ms)
    }

    fn name(&mut self, by: &str, agent: &str, name: &str, leaves: bool) -> Result<Named> {
        let call = NameAgent {
            agent: agent.into(),
            name: name.into(),
            part: None,
            leaves,
        };
        let now_ms = self.world.now_ms;
        self.world.core.name_agent(&World::agent(by), &call, now_ms)
    }

    fn card(&self, address: &str) -> Option<Permission> {
        match self.world.core.terminals[address].need.clone() {
            Some(Need::Permission(permission)) => Some(permission),
            _ => None,
        }
    }

    fn answer(&mut self, address: &str, allow: bool) -> Result<()> {
        let id = self.card(address).expect("a question").id;
        let answer = AnswerPermission { id, allow };
        self.world.core.answer_permission(answer, self.world.now_ms)
    }

    /// As we work on Intendo ourselves.
    fn led_from_home() -> Self {
        let mut folders = Self::new();
        assert!(folders.lead("t1", Some("app")).unwrap().is_some());
        folders.answer("t1", true).unwrap();
        folders
    }
}

#[test]
fn a_chat_does_not_move_to_a_project_that_is_being_removed() {
    let mut world = World::new(&[("t1", "writer")]);
    let caller = World::agent("t1");
    let original = world.core.place_of(&caller, None).unwrap();
    for folder in [
        "/worktrees/.removed/83080-1",
        "/custom/app/.removed/42-0/src",
    ] {
        world.update("t1", |record| {
            record.foreground.as_mut().unwrap().cwd = folder.into();
        });
        assert!(world.core.place_of(&caller, None).is_err());
        assert!(world.core.running().is_empty());
        assert!(world.core.workers().is_empty());
        assert!(
            world
                .core
                .place_of(&Caller::Editor, Some(Path::new(folder)))
                .is_err()
        );
    }
    world.update("t1", |record| {
        record.foreground.as_mut().unwrap().cwd.clear()
    });
    assert_eq!(world.core.place_of(&caller, None).unwrap(), original);
    assert!(
        world
            .core
            .place_of(&Caller::Editor, Some(Path::new("/project/.removed/src")))
            .is_ok()
    );
}

#[test]
fn a_chat_from_the_home_folder_leads_a_project_once_the_user_allows_it() {
    let mut folders = Folders::new();
    assert!(folders.lead("t1", Some("nowhere")).is_err());
    assert!(folders.lead("t1", Some("app")).unwrap().is_some());
    let card = folders.card("t1").unwrap();
    assert!(card.detail.contains("/app then"), "{card:?}");
    // The question is shown there too, but nobody there can ask it anything yet.
    assert_eq!(folders.addresses_in("app"), ["t1", "t3"]);
    assert!(folders.world.ask("t3", "t1", "Who are you?").is_err());
    folders.answer("t1", false).unwrap();
    assert_eq!(folders.addresses_in("app"), ["t3"]);

    let mut folders = Folders::led_from_home();
    let agents = folders.who_is_in("app");
    let [leader, other] = agents.as_slice() else {
        panic!("{agents:?}")
    };
    assert_eq!(leader.seat, Some(agent_hub_client::Seat::ProjectManager));
    assert!(leader.is_elsewhere && !other.is_elsewhere);
    assert_eq!(leader.directory, folders.directory.path());
    // It asks and is asked as one of them, and looks things up where it belongs.
    let id = folders.world.ask("t1", "t3", "Build it").unwrap();
    assert_eq!(folders.world.core.request(id).unwrap().from.name, "t1");
    folders.world.typed();
    folders.world.works("t3");
    folders.world.reply("t3", id, "Built").unwrap();
    folders.world.ask("t3", "t1", "What next?").unwrap();
    let lead = World::agent("t1");
    let (place, project) = folders.world.core.place_of(&lead, None).unwrap();
    assert_eq!(place, folders.folder("app"));
    assert_eq!(project.root(), folders.folder("app"));
    let now_ms = folders.world.now_ms;
    let work = folders.world.core.recall(&lead, now_ms).unwrap().join("\n");
    assert!(work.contains("though you run in"), "{work}");
    // What it changes is still looked for in its own folder.
    let workers = folders.world.core.workers();
    let leader = workers.iter().find(|it| it.party.name == "t1").unwrap();
    let home = folders.world.core.project_state(folders.directory.path());
    assert_eq!(leader.project, home.project);
}

#[test]
fn the_leader_sees_the_oldest_points_of_the_project_it_joined() {
    let mut folders = Folders::led_from_home();
    let leader = World::agent("t1");
    let member = World::agent("t3");
    let core = &mut folders.world.core;
    let work = |core: &Core, who| core.recall(who, 100).unwrap().join("\n");
    assert!(!work(core, &leader).contains("Open points"));
    for (time, question) in [
        (40, "Fourth?"),
        (10, "First?"),
        (20, "Second?"),
        (20, "Third?"),
    ] {
        let add = OpenPoints::Add {
            text: question.into(),
            waits_for: WaitsFor::Anybody,
        };
        core.open_points(&member, add, time).unwrap();
    }
    let points = core.open_points(&leader, OpenPoints::List, 50).unwrap();
    assert_eq!(points.len(), 4);
    let summary = work(core, &leader);
    assert!(summary.contains(
        "Open points\n2 · Anybody · First?\n3 · Anybody · Second?\n4 · Anybody · Third?\n1 more."
    ));
    assert!(!summary.contains("Fourth?"));
    assert!(!work(core, &member).contains("Open points"));
    for outside in ["t2", "t4"] {
        let caller = World::agent(outside);
        assert!(
            core.open_points(&caller, OpenPoints::List, 50)
                .unwrap()
                .is_empty()
        );
        let close = OpenPoints::Close {
            id: points[0].id,
            result: "Agreed".into(),
            users_words: None,
        };
        assert!(core.open_points(&caller, close, 60).is_err());
    }
    let close = OpenPoints::Close {
        id: points[0].id,
        result: "Agreed".into(),
        users_words: None,
    };
    core.open_points(&leader, close, 70).unwrap();
    let summary = work(core, &leader);
    assert!(!summary.contains("First?"));
    assert!(summary.contains("Fourth?"));
}

#[test]
fn whoever_leads_asks_the_user_before_a_chat_of_another_project_joins() {
    let mut folders = Folders::led_from_home();
    assert!(
        !folders
            .name("t1", "t3", "bug fixer", false)
            .unwrap()
            .waits_for_user
    );
    assert!(folders.card("t1").is_none());

    assert!(folders.name("t1", "t2", "bug fixer", false).is_err());
    assert!(
        folders
            .name("t1", "t2", "designer", false)
            .unwrap()
            .waits_for_user
    );
    let card = folders.card("t1").unwrap();
    assert!(card.detail.contains("in t2 join as designer?"), "{card:?}");
    assert!(folders.world.ask("t1", "designer", "Draw it").is_err());
    folders.answer("t1", true).unwrap();
    folders.world.ask("t1", "designer", "Draw it").unwrap();
    assert_eq!(folders.addresses_in("app"), ["t1", "t2", "t3"]);

    folders.name("t1", "t4", "seller", false).unwrap();
    folders.answer("t1", false).unwrap();
    assert_eq!(folders.addresses_in("shop"), ["t4"]);
    let heard = folders.world.core.hear_user(&World::agent("t1")).unwrap();
    assert_eq!(
        heard,
        [
            "The user let t2 join the project. It is called designer.",
            "The user did not let t4 join the project."
        ]
    );
}

#[test]
fn each_invitation_has_five_minutes_from_when_the_user_can_see_it() {
    let mut folders = Folders::led_from_home();
    folders.name("t1", "t2", "designer", false).unwrap();
    let first = folders.card("t1").unwrap().id;
    folders.world.pass(1_000);
    folders.name("t1", "t4", "seller", false).unwrap();
    assert_eq!(folders.card("t1").unwrap().id, first);

    folders.world.pass(299_000);
    let second = folders.card("t1").unwrap();
    assert_ne!(second.id, first);
    assert!(second.detail.contains("seller"));
    let id = second.id;
    folders.world.pass(299_999);
    assert_eq!(folders.card("t1").unwrap().id, id);
    folders.world.pass(1);
    assert!(folders.card("t1").is_none());
}

#[test]
fn nobody_leaves_while_somebody_waits_for_them() {
    let mut folders = Folders::led_from_home();
    folders.name("t1", "t2", "designer", false).unwrap();
    folders.answer("t1", true).unwrap();
    let id = folders.world.ask("t1", "designer", "Draw it").unwrap();
    let refused = folders.name("t1", "designer", "", true).unwrap_err();
    assert!(refused.to_string().contains("request 1"), "{refused}");
    assert!(folders.lead("t1", Some("shop")).is_err());
    folders.world.typed();
    folders.world.works("t2");
    folders.world.reply("t2", id, "Drawn").unwrap();

    // A name that is taken away is not a goodbye, but a goodbye takes the name away.
    folders.name("t1", "designer", "", false).unwrap();
    assert_eq!(folders.addresses_in("app"), ["t1", "t2", "t3"]);
    folders.name("t1", "t2", "", true).unwrap();
    assert_eq!(folders.addresses_in("app"), ["t1", "t3"]);
    assert!(folders.name("t1", "t1", "", true).is_err());
    folders.name("t1", "t2", "designer", false).unwrap();
    folders.answer("t1", true).unwrap();
    folders.name("t1", "designer", "", true).unwrap();
    assert_eq!(folders.world.core.terminals["t2"].party().name, "t2");
}

#[test]
fn whoever_can_not_come_is_not_invited() {
    let mut folders = Folders::led_from_home();
    folders.lead("t4", None).unwrap();
    let refused = folders.name("t1", "t4", "seller", false).unwrap_err();
    assert!(refused.to_string().contains("leads another project"));

    // Its tools can't say which of their chats is in that terminal.
    let now_ms = folders.world.now_ms;
    folders.world.core.tools_disconnected("t2", now_ms);
    let refused = folders.name("t1", "t2", "designer", false).unwrap_err();
    assert!(refused.to_string().contains("no tools"), "{refused}");
    assert!(folders.card("t1").is_none());
}

#[test]
fn a_name_that_was_free_when_it_was_asked_for_can_be_taken_meanwhile() {
    let mut folders = Folders::led_from_home();
    folders.name("t1", "t2", "designer", false).unwrap();
    folders.name("t1", "t3", "designer", false).unwrap();
    let refused = folders.answer("t1", true).unwrap_err();
    assert!(refused.to_string().contains("already"), "{refused}");
    assert_eq!(folders.addresses_in("app"), ["t1", "t3"]);

    // An address means that terminal, whatever others are called.
    assert!(folders.name("t1", "t3", "t2", false).is_err());
    folders
        .world
        .update("t3", |record| record.name = Some("t2".into()));
    let asked = folders.name("t1", "t2", "tester", false).unwrap();
    assert!(asked.waits_for_user);
}

#[test]
fn whoever_asks_again_means_the_last_one() {
    let mut folders = Folders::new();
    folders.lead("t1", Some("app")).unwrap();
    folders.lead("t1", Some("shop")).unwrap();
    assert_eq!(folders.addresses_in("app"), ["t3"]);
    assert_eq!(folders.addresses_in("shop"), ["t1", "t4"]);
    let card = folders.card("t1").unwrap();
    assert!(card.detail.contains("/shop then"), "{card:?}");
    folders.answer("t1", true).unwrap();
    assert!(folders.card("t1").is_none());
    assert_eq!(folders.addresses_in("shop"), ["t1", "t4"]);
}

#[test]
fn nobody_joins_while_herdr_is_away() {
    let mut folders = Folders::led_from_home();
    folders.name("t1", "t2", "designer", false).unwrap();
    folders.world.core.herdr_disconnected();
    assert!(folders.answer("t1", true).is_err());
}

#[test]
fn a_question_about_a_chat_that_changed_since_is_asked_again() {
    let mut folders = Folders::led_from_home();
    folders.name("t1", "t2", "designer", false).unwrap();
    folders.world.update("t2", |record| record.created_ms += 1);
    assert!(folders.answer("t1", true).is_err());
    assert_eq!(folders.addresses_in("app"), ["t1", "t3"]);

    let agents = folders.who_is_in("app");
    let leader = agents.iter().find(|agent| agent.address == "t1").unwrap();
    assert_ne!(leader.status, AgentStatus::NeedsUser(Need::Screen));
    // The project was deleted, so its chats go back to their folders.
    std::fs::remove_dir(folders.folder("app")).unwrap();
    folders.world.update("t1", |record| record.turn = Some(9));
    let home = folders.directory.path().to_owned();
    let home = folders.world.core.project_state(&home).agents;
    assert!(home.iter().any(|agent| agent.address == "t1"));
}

#[test]
fn a_chat_behind_a_service_is_still_known_after_it_joined() {
    let mut folders = Folders::new();
    let home = folders.directory.path().to_owned();
    let mut record = claude("t5", "");
    record.cwd = home.display().to_string();
    let now_ms = folders.world.now_ms;
    folders.world.core.terminal_changed(record, now_ms);
    let chat = Chat {
        program: "service".into(),
        conversation: Some("one".into()),
    };
    let from_service = Caller::Assistant {
        name: "claude".into(),
        directory: home,
        chat: None,
    };
    let core = &mut folders.world.core;
    let caller = core.caller_of_chat(from_service.clone(), Some(chat.clone()));
    let call = LeadProject {
        terminal: None,
        folder: Some("app".into()),
    };
    assert!(core.lead_project(&caller, &call, now_ms).unwrap().is_some());
    let ask = Ask {
        agent: "t1".into(),
        task: "Look".into(),
    };
    let asked = core.ask(&caller, ask, now_ms).unwrap().id;
    let detail = folders.card("t5").unwrap().detail;
    assert!(detail.starts_with("Allow the chat shown in t5"), "{detail}");
    folders
        .world
        .core
        .title_changed("t5", "Another".into(), now_ms);
    let detail = folders.card("t5").unwrap().detail;
    assert!(detail.contains("shows “Another” now"), "{detail}");
    assert!(detail.contains("/app then"), "{detail}");
    folders.answer("t5", true).unwrap();

    let core = &mut folders.world.core;
    let caller = core.caller_of_chat(from_service, Some(chat));
    assert_eq!(caller, World::agent("t5"));
    assert!(core.adopted_manager(&caller));
    // What it asked before anybody knew where it is, it can still read.
    assert!(core.request_of(&caller, asked).is_ok());
    let (_, project) = core.place_of(&caller, None).unwrap();
    assert_eq!(project.root(), folders.folder("app"));
}
