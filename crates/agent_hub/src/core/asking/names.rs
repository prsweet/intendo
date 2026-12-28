//! The names and the parts that the user gives to their own chats.

use std::collections::BTreeMap;

use agent_hub_client::{Callers, LeadProject, NameAgent, Party, RunningIn, Tool};

use super::*;

impl World {
    fn name(&mut self, by: &Caller, agent: &str, name: &str, part: &str) -> Result<Party> {
        let now_ms = self.now_ms;
        self.core
            .may_call(by, Callers::Has(Tool::NameAgent))
            .and_then(|()| {
                let call = NameAgent {
                    agent: agent.into(),
                    name: name.into(),
                    part: Some(part.into()),
                    leaves: false,
                };
                self.core.name_agent(by, &call, now_ms)
            })
            .map(|named| {
                assert!(!named.waits_for_user);
                named.party
            })
    }

    fn labelled(&mut self) -> Vec<(String, BTreeMap<String, String>)> {
        let effects = self.core.take_effects(self.now_ms).into_iter();
        let labels = effects.filter_map(|effect| match effect {
            Effect::Label { address, labels } => Some((address, labels)),
            _ => None,
        });
        labels.collect()
    }

    pub(super) fn my_work(&self, address: &str) -> String {
        let now_ms = self.now_ms;
        let work = self.core.recall(&World::agent(address), now_ms);
        work.unwrap().join("\n")
    }
}

/// Three chats that Herdr knows by their address only, the first of which leads.
fn team() -> World {
    let mut world = World::new(&[("t1", ""), ("t2", ""), ("t3", "")]);
    let asked = world
        .core
        .lead_project(&World::agent("t1"), &LeadProject::default(), world.now_ms)
        .unwrap();
    assert_eq!(asked, None);
    world.core.take_effects(world.now_ms);
    world
}

#[test]
fn whoever_leads_gives_a_chat_the_name_that_the_user_said() {
    let mut world = team();
    let lead = World::agent("t1");
    let named = world.name(&lead, "t2", " bug  fixer ", "Fixes what others find.");
    assert_eq!(named.unwrap().name, "bug fixer");
    let labels = [
        ("intendo.name".to_owned(), "bug fixer".to_owned()),
        (
            "intendo.part".to_owned(),
            "Fixes what others find".to_owned(),
        ),
    ];
    assert_eq!(world.labelled(), [("t2".to_owned(), labels.into())]);

    let id = world.ask("t3", "Bug Fixer", "Fix it").unwrap();
    assert_eq!(world.core.request(id).unwrap().to.name, "bug fixer");
    let work = world.my_work("t2");
    assert!(
        work.starts_with(
            "You are called bug fixer here. Your part: Fixes what others find. t1 leads the \
             project."
        ),
        "{work}"
    );
    assert!(!work.contains("ask by name"), "{work}");
    let work = world.my_work("t1");
    let team = "ask by name:\n- bug fixer: Fixes what others find";
    assert!(work.ends_with(team), "{work}");
    let [project] = world.core.running().try_into().unwrap();
    let RunningIn { root, agents } = project;
    assert_eq!(root, Path::new(PROJECT));
    let purposes = agents.iter().map(|agent| agent.purpose.as_deref());
    let purposes = purposes.collect::<Vec<_>>();
    assert_eq!(purposes, [None, Some("Fixes what others find"), None]);

    world.name(&lead, "bug fixer", "", "").unwrap();
    assert_eq!(world.my_work("t1"), "");
    assert!(world.ask("t3", "bug fixer", "Fix it").is_err());
    assert!(world.ask("t3", "t2", "Fix it").is_ok());
}

#[test]
fn a_name_means_one_chat_and_only_the_user_or_whoever_leads_gives_it() {
    let mut world = team();
    let lead = World::agent("t1");
    world.save_agent("maker", "");
    world.name(&lead, "t2", "bug fixer", "").unwrap();
    for taken in ["bug fixer", "Bug Fixer", "t2", "maker"] {
        let refused = world.name(&lead, "t3", taken, "").unwrap_err();
        assert!(refused.to_string().contains("already"), "{refused}");
    }
    assert!(world.name(&lead, "t3", &"long ".repeat(20), "").is_err());
    assert!(world.name(&lead, "nobody", "tester", "").is_err());
    assert!(world.name(&World::agent("t3"), "t3", "tester", "").is_err());
    assert_eq!(world.labelled().len(), 1);

    // The same name again, with another part.
    world.name(&lead, "t2", "bug fixer", "Tests too").unwrap();
    world.name(&Caller::Editor, "t3", "tester", "").unwrap();
    assert_eq!(world.labelled().len(), 2);
}
