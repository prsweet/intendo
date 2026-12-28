use std::mem::{Discriminant, discriminant};

use futures::channel::oneshot;

use super::*;

impl Hub {
    pub(super) fn disconnect_waits(&mut self, client: ClientId, now_ms: u64) {
        let mut broken = Vec::new();
        self.waits.retain(|wait| {
            if wait.client == client && wait.until_ms.is_some() {
                if wait.shown == Shown::ToAsker {
                    broken.push(wait.request);
                }
                return false;
            }
            true
        });
        for id in broken {
            self.last_wait_ended(id, now_ms);
        }
    }

    pub(super) fn asker_waits(&self, id: RequestId) -> bool {
        self.waits
            .iter()
            .any(|wait| wait.request == id && wait.shown == Shown::ToAsker)
    }

    fn last_wait_ended(&mut self, id: RequestId, now_ms: u64) {
        if !self.asker_waits(id) {
            self.core.wait_broke(id, now_ms);
        }
    }

    pub(super) fn answer_waits(&mut self) {
        let now_ms = now_ms();
        let (over, waits) = std::mem::take(&mut self.waits)
            .into_iter()
            .partition::<Vec<_>, _>(|wait| {
                wait.until_ms.is_some_and(|until| {
                    self.status == Status::Leaving
                        || now_ms >= until
                        || !self
                            .core
                            .request(wait.request)
                            .is_some_and(|request| request.outcome.is_open())
                })
            });
        self.waits = waits;
        for mut wait in over {
            let id = wait.request;
            let Some(request) = self.core.shown_request(id, wait.shown) else {
                self.reply(
                    wait.client,
                    wait.call,
                    Err(anyhow::anyhow!("request {id} was forgotten")),
                );
                continue;
            };
            let outcome = discriminant(&request.outcome);
            let open = request.outcome.is_open();
            let note = if open {
                self.core.note(&request, now_ms)
            } else {
                String::new()
            };
            let progress = serde_json::to_value(RequestProgress { request, note })
                .map_err(anyhow::Error::from);
            if wait.shown != Shown::ToAsker || open || progress.is_err() {
                if wait.shown == Shown::ToAsker {
                    self.last_wait_ended(id, now_ms);
                }
                self.reply(wait.client, wait.call, progress);
                continue;
            }

            // Queueing a line succeeds even when the reader has already gone away.
            let (written, receipt) = oneshot::channel();
            let (client, call) = (wait.client, wait.call);
            let Some(recipient) = self.clients.get(&client) else {
                self.last_wait_ended(id, now_ms);
                continue;
            };
            wait.until_ms = None;
            self.waits.push(wait);
            recipient.outbox.reply(call, progress, Some(written));
            let inputs = self.inputs.clone();
            smol::spawn(async move {
                let sent = receipt.await.ok().map(|()| outcome);
                if inputs.send(Input::WaitWritten(client, call, sent)).is_err() {
                    log::debug!("the hub ended while an answer was being written");
                }
            })
            .detach();
        }
    }

    pub(super) fn wait_written(
        &mut self,
        client: ClientId,
        call: u64,
        sent: Option<Discriminant<Outcome>>,
        now_ms: u64,
    ) {
        let Some(index) = self
            .waits
            .iter()
            .position(|wait| wait.client == client && wait.call == call)
        else {
            return;
        };
        let id = self.waits.swap_remove(index).request;
        // A real answer can replace the screen while it is being written.
        if self
            .core
            .request(id)
            .is_some_and(|request| sent == Some(discriminant(&request.outcome)))
        {
            self.core.looked_at(id);
        } else {
            self.last_wait_ended(id, now_ms);
        }
    }
}
