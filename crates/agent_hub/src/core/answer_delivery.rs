use agent_hub_client::RequestId;
use serde::{Deserialize, Serialize};

use super::Core;

const RECONNECT_MS: u64 = 30_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(from = "SavedDelivery", into = "SavedDelivery")]
pub enum Delivery {
    None,
    /// No deadline while the caller is waiting. A new hub gives it a fresh deadline.
    Waiting {
        until_ms: Option<u64>,
    },
    Later,
    /// It may already be on the screen. The asker can look it up by number.
    Unconfirmed,
}

// The database finds all outstanding answers through answer_later, including older records.
#[derive(Serialize, Deserialize)]
struct SavedDelivery {
    answer_later: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    waiting: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    unconfirmed: bool,
}

impl From<Delivery> for SavedDelivery {
    fn from(delivery: Delivery) -> Self {
        Self {
            answer_later: delivery != Delivery::None,
            waiting: matches!(delivery, Delivery::Waiting { .. }),
            unconfirmed: delivery == Delivery::Unconfirmed,
        }
    }
}

impl From<SavedDelivery> for Delivery {
    fn from(saved: SavedDelivery) -> Self {
        if saved.unconfirmed {
            Self::Unconfirmed
        } else if saved.waiting {
            Self::Waiting { until_ms: None }
        } else if saved.answer_later {
            Self::Later
        } else {
            Self::None
        }
    }
}

impl Core {
    pub(crate) fn resume_waits(&mut self, now_ms: u64) {
        let requests = self.requests.keys().copied().collect::<Vec<_>>();
        for id in requests {
            self.wait_broke(id, now_ms);
        }
    }

    /// The first wait follows Ask in a separate call. Progress reports leave the same gap.
    pub(crate) fn wait_broke(&mut self, id: RequestId, now_ms: u64) {
        let Some(saved) = self.requests.get_mut(&id) else {
            return;
        };
        if saved.request.from.address.is_none() {
            if matches!(saved.delivery, Delivery::Waiting { .. }) {
                if saved.request.outcome.is_open() {
                    saved.delivery = Delivery::None;
                } else {
                    self.update_request(id, |saved| saved.delivery = Delivery::None);
                }
            }
            return;
        }
        let deadline = now_ms.saturating_add(RECONNECT_MS);
        // All open requests are restored anyway. Only the answer needs to save
        // that a wait was still outstanding, never the deadline or each progress report.
        match saved.delivery {
            Delivery::None if saved.request.outcome.is_open() => {}
            Delivery::Waiting { .. } => {}
            _ => return,
        }
        saved.delivery = Delivery::Waiting {
            until_ms: Some(deadline),
        };
        if self.is_connected {
            self.wake_at(deadline);
        }
    }

    pub(crate) fn wait_started(&mut self, id: RequestId) {
        let Some(saved) = self.requests.get_mut(&id) else {
            return;
        };
        match &mut saved.delivery {
            Delivery::Waiting { until_ms } => *until_ms = None,
            // A service may first be linked to its terminal while the call is open.
            Delivery::None if saved.request.outcome.is_open() => {
                saved.delivery = Delivery::Waiting { until_ms: None };
            }
            Delivery::Later => {
                self.cancel_queued_answer(id);
                self.update_request(id, |saved| {
                    saved.delivery = Delivery::Waiting { until_ms: None }
                });
            }
            Delivery::None | Delivery::Unconfirmed => {}
        }
    }

    pub(super) fn end_broken_waits(&mut self, now_ms: u64) {
        let mut expired = Vec::new();
        let mut next = None;
        for (id, saved) in &self.requests {
            let Delivery::Waiting {
                until_ms: Some(until),
            } = saved.delivery
            else {
                continue;
            };
            if now_ms >= until {
                expired.push(*id);
            } else {
                next = Some(next.map_or(until, |time: u64| time.min(until)));
            }
        }
        if let Some(next) = next {
            self.wake_at(next);
        }
        for id in expired {
            self.update_request(id, |saved| saved.delivery = Delivery::Later);
            if self
                .request(id)
                .is_some_and(|request| !request.outcome.is_open())
            {
                self.tell_asker(id);
            }
        }
    }

    pub(super) fn unconfirmed_answers(&self, address: &str) -> Vec<String> {
        let Some(terminal) = self.terminals.get(address) else {
            return Vec::new();
        };
        self.requests
            .values()
            .filter(|saved| saved.delivery == Delivery::Unconfirmed && saved.asked_by(terminal))
            .map(|saved| {
                let id = saved.request.id;
                format!(
                    "Request {id} to {} has an answer. Call check_request with id {id} to see it.",
                    saved.request.to.name
                )
            })
            .collect()
    }
}
