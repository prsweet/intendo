use std::path::Path;

use agent_hub_client::{Call, Chat, Project, Reply};
use anyhow::Result;

use super::{Answer, ClientId, Hub, Input};
use crate::core::{Caller, project_place};

pub(crate) struct Checked {
    client: ClientId,
    call: u64,
    caller: Caller,
    chat: Option<Chat>,
    reply: Reply,
}

impl Hub {
    pub(super) fn check_places(
        &self,
        client: ClientId,
        call: u64,
        caller: Caller,
        chat: Option<Chat>,
        mut reply: Reply,
    ) -> Result<Answer> {
        let who = self.core.caller_of_chat(caller.clone(), chat.clone());
        self.core.may_call(&who, Reply::CALLERS)?;
        let (directory, project) = self.core.reply_folder(&who, &reply.id)?;
        let inputs = self.inputs.clone();
        smol::spawn(async move {
            let checked = smol::unblock(move || {
                reply.places = places_in(&directory, &project, &reply.places);
                Checked {
                    client,
                    call,
                    caller,
                    chat,
                    reply,
                }
            })
            .await;
            if inputs
                .send(Input::PlacesChecked(Box::new(checked)))
                .is_err()
            {
                log::debug!("the hub ended while checking files in an answer");
            }
        })
        .detach();
        Ok(Answer::Later)
    }

    pub(super) fn finish_reply(&mut self, checked: Checked, now_ms: u64) {
        // The terminal may have gone, or another reply arrived, while the files were read.
        let result = self.give_reply(checked.caller, checked.chat, checked.reply, now_ms);
        self.finish_call(checked.client, checked.call, result);
    }

    pub(super) fn give_reply(
        &mut self,
        caller: Caller,
        chat: Option<Chat>,
        reply: Reply,
        now_ms: u64,
    ) -> Result<Answer> {
        // Recognising a service saves its chat and moves earlier requests. Until the
        // files are checked a replacement hub must be able to take the whole call.
        if let Some(chat) = &chat {
            self.core.recognise(&caller, chat, &reply.id);
        }
        let caller = self.core.caller_of_chat(caller, chat);
        self.core.may_call(&caller, Reply::CALLERS)?;
        if let Ok((_, project)) = self.core.place_of(&caller, None) {
            self.follow_files(project.root());
        }
        let request = self.core.reply(&caller, reply, now_ms)?;
        Ok(Answer::Now(serde_json::to_value(request)?))
    }
}

fn places_in(directory: &Path, project: &str, places: &[String]) -> Vec<String> {
    let here = Project::of(directory);
    if here.id() != project {
        return Vec::new();
    }
    let root = here.root();
    places
        .iter()
        .filter_map(|place| {
            let place = project_place(root, place)?;
            let file = place
                .split_once(':')
                .map_or(place.as_str(), |(file, _)| file);
            let path = root.join(file).canonicalize().ok()?;
            (path.starts_with(root) && path.is_file()).then_some(place)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_reply_keeps_only_files_in_the_project() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().join("app");
        std::fs::create_dir_all(root.join("src")).unwrap();
        std::fs::write(root.join("src/main.rs"), "fn main() {}").unwrap();
        let outside = directory.path().join("private");
        std::fs::write(&outside, "private").unwrap();
        std::os::unix::fs::symlink(&outside, root.join("link")).unwrap();
        let places = [
            "src/main.rs:12".into(),
            "../private".into(),
            outside.display().to_string(),
            "src".into(),
            "no such file".into(),
            "src/main.rs:0".into(),
            "link".into(),
        ];
        assert_eq!(
            places_in(&root, Project::of(&root).id(), &places),
            ["src/main.rs:12"]
        );
        assert!(places_in(&root, "another", &places).is_empty());
    }
}
