use std::path::{Path, PathBuf};

use agent_hub_client::{
    ChatMessage, MessageId, ProjectState, Seat, Speaker, WriteToManager, is_command,
};
use collections::HashMap;
use gpui::{App, AppContext as _, Context, Entity, EventEmitter, Global, SharedString, Task};
use util::ResultExt as _;
use uuid::Uuid;

// A window can close between sending and learning whether the message arrived.
#[derive(Default)]
struct Drafts(HashMap<(PathBuf, Seat), Entity<Draft>>);

impl Global for Drafts {}

pub(super) enum DeliveryEvent {
    Sending,
    Accepted,
    CommandSent,
    Failed,
}

impl EventEmitter<DeliveryEvent> for Draft {}

#[derive(Default)]
pub(super) struct Draft {
    pub text: String,
    delivery: Delivery,
    // The reply and the project watcher can reach us in either order.
    accepted: Vec<ChatMessage>,
}

#[derive(Default)]
enum Delivery {
    #[default]
    Idle,
    Sending {
        write: WriteToManager,
        after: Option<MessageId>,
        _task: Task<()>,
    },
    Failed {
        write: WriteToManager,
        reason: SharedString,
        next: String,
    },
}

impl Draft {
    pub fn open(directory: &Path, with: &Seat, cx: &mut App) -> Entity<Self> {
        let key = (directory.to_owned(), with.clone());
        if let Some(draft) = cx.default_global::<Drafts>().0.get(&key) {
            return draft.clone();
        }
        let draft = cx.new(|_| Self::default());
        cx.default_global::<Drafts>().0.insert(key, draft.clone());
        draft
    }

    pub fn edit(&mut self, text: String, cx: &mut Context<Self>) {
        if text != self.text {
            self.text = text;
            cx.notify();
        }
    }

    pub fn sending(&self) -> Option<&WriteToManager> {
        match &self.delivery {
            Delivery::Sending { write, .. } => Some(write),
            _ => None,
        }
    }

    pub fn failure(&self) -> Option<&SharedString> {
        match &self.delivery {
            Delivery::Failed { reason, .. } => Some(reason),
            _ => None,
        }
    }

    pub fn has_next(&self) -> bool {
        matches!(&self.delivery, Delivery::Failed { next, .. } if !next.is_empty())
    }

    pub fn discard_failed(&mut self, cx: &mut Context<Self>) {
        if self.has_next()
            && let Delivery::Failed { next, .. } = std::mem::take(&mut self.delivery)
        {
            self.text = next;
            cx.notify();
        }
    }

    pub fn messages<'a>(&'a self, state: &'a ProjectState, with: &'a Seat) -> Vec<&'a ChatMessage> {
        let mut messages = state
            .chat_with(with)
            .filter(|message| {
                // Only the reply ties the caller's id to the stored MessageId. Keep the
                // local row until then, even if a new user row arrived first.
                !matches!(&self.delivery, Delivery::Sending { after, .. }
                if matches!(message.from, Speaker::User { .. }) && Some(message.id) > *after)
            })
            .collect::<Vec<_>>();
        for accepted in &self.accepted {
            if let Err(index) = messages.binary_search_by_key(&accepted.id, |message| message.id) {
                messages.insert(index, accepted);
            }
        }
        messages
    }

    pub fn seen(&mut self, state: &ProjectState) {
        self.accepted.retain(|message| {
            state
                .chat
                .binary_search_by_key(&message.id, |saved| saved.id)
                .is_err()
        });
    }

    pub fn send(
        &mut self,
        directory: PathBuf,
        with: Seat,
        last: Option<MessageId>,
        choice: Option<SharedString>,
        cx: &mut Context<Self>,
    ) {
        if self.sending().is_some() || (choice.is_none() && self.text.trim().is_empty()) {
            return;
        }
        // A choice sends only its label, leaving any unrelated draft in the editor.
        let text = match choice {
            Some(label) => label.to_string(),
            None => std::mem::take(&mut self.text),
        };
        let id = match &self.delivery {
            Delivery::Failed { write, .. } if write.text == text => write.id.clone(),
            _ => Uuid::new_v4().to_string(),
        };
        if let Delivery::Failed { write, next, .. } = &mut self.delivery
            && (self.text.is_empty() || self.text == write.text)
        {
            self.text = std::mem::take(next);
        }
        let write = WriteToManager {
            directory,
            with,
            text,
            id,
        };
        let reply = agent_hub_store::call(write.clone(), cx);
        let task = cx.spawn(async move |this, cx| {
            let result = reply.await;
            this.update(cx, |this, cx| {
                let Delivery::Sending { write, .. } = std::mem::take(&mut this.delivery) else {
                    return;
                };
                let event = match result {
                    Ok(message) => {
                        this.accepted.push(message);
                        if is_command(&write.text) {
                            DeliveryEvent::CommandSent
                        } else {
                            DeliveryEvent::Accepted
                        }
                    }
                    Err(error) => {
                        // A retry must never also send what the user typed in the meantime.
                        let next = std::mem::replace(&mut this.text, write.text.clone());
                        this.delivery = Delivery::Failed {
                            write,
                            reason: format!("Couldn’t send. {error:#}").into(),
                            next,
                        };
                        DeliveryEvent::Failed
                    }
                };
                cx.emit(event);
                cx.notify();
            })
            .log_err();
        });
        self.delivery = Delivery::Sending {
            write,
            after: last,
            _task: task,
        };
        cx.emit(DeliveryEvent::Sending);
        cx.notify();
    }
}
