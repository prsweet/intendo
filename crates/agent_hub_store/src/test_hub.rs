use std::{cell::RefCell, rc::Rc};

use agent_hub_client::Call;
use anyhow::{Context as _, Result, anyhow};
use gpui::{App, Global, Task};
use serde_json::Value;

type Answer = Rc<dyn Fn(&str) -> Result<Value>>;

/// Stands in for the hub: remembers every call and answers it.
#[derive(Clone)]
pub struct TestHub {
    calls: Rc<RefCell<Vec<(&'static str, Value)>>>,
    answer: Rc<RefCell<Answer>>,
}

impl Global for TestHub {}

impl TestHub {
    pub fn init(cx: &mut App) -> Self {
        let hub = Self {
            calls: Rc::default(),
            answer: Rc::new(RefCell::new(Rc::new(|_| Err(anyhow!("no answer is set"))))),
        };
        cx.set_global(hub.clone());
        hub
    }

    pub fn answer(&self, answer: impl Fn(&str) -> Result<Value> + 'static) {
        *self.answer.borrow_mut() = Rc::new(answer);
    }

    pub fn take_calls(&self) -> Vec<(&'static str, Value)> {
        self.calls.take()
    }

    pub(crate) fn reply_to<C: Call>(&self, call: &C) -> Task<Result<C::Reply>> {
        let reply = serde_json::to_value(call).map_err(Into::into);
        let reply = reply.and_then(|call| {
            self.calls.borrow_mut().push((C::METHOD, call));
            let answer = self.answer.borrow().clone();
            serde_json::from_value(answer(C::METHOD)?).context("reading the answer of the test")
        });
        Task::ready(reply)
    }
}
