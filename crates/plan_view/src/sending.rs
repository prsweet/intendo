use agent_hub_client::Call;
use anyhow::Result;
use gpui::{App, Context, SharedString, Task};
use util::ResultExt as _;

/// What the user decided with one of several buttons, until there is an answer. `B`
/// says which button, so that the answer shows up where the click was.
#[derive(Default)]
pub(crate) enum Sending<B> {
    #[default]
    Idle,
    Sent(B),
    Failed(B, SharedString),
}

impl<B: Copy + PartialEq> Sending<B> {
    pub(crate) fn is_busy(&self) -> bool {
        matches!(self, Self::Sent(_))
    }

    pub(crate) fn is_sending(&self, button: B) -> bool {
        matches!(self, Self::Sent(sent) if *sent == button)
    }

    pub(crate) fn error(&self) -> Option<(B, SharedString)> {
        match self {
            Self::Failed(button, error) => Some((*button, error.clone())),
            Self::Idle | Self::Sent(_) => None,
        }
    }
}

/// Sends `call` and keeps `sending` of the view up to date, then tells the view. The
/// call goes on if the view is closed meanwhile, as the user has decided.
pub(crate) fn send<V: 'static, B: Copy + PartialEq + 'static, C: Call + Send + 'static>(
    view: &mut V,
    sending: impl Fn(&mut V) -> &mut Sending<B> + 'static,
    button: B,
    call: C,
    on_answer: impl FnOnce(&mut V, &mut Context<V>) + 'static,
    cx: &mut Context<V>,
) where
    C::Reply: Send,
{
    send_after(
        Task::ready(Ok(())),
        view,
        sending,
        button,
        call,
        on_answer,
        cx,
    );
}

/// Like [`send`], once `before` is done. If that fails, nothing is sent.
pub(crate) fn send_after<V, B, C>(
    before: Task<Result<()>>,
    view: &mut V,
    sending: impl Fn(&mut V) -> &mut Sending<B> + 'static,
    button: B,
    call: C,
    on_answer: impl FnOnce(&mut V, &mut Context<V>) + 'static,
    cx: &mut Context<V>,
) where
    V: 'static,
    B: Copy + PartialEq + 'static,
    C: Call + Send + 'static,
    C::Reply: Send,
{
    if sending(view).is_busy() {
        return;
    }
    *sending(view) = Sending::Sent(button);
    cx.notify();
    cx.spawn(async move |this, cx| {
        let reply = match before.await {
            Ok(()) => cx.update(|cx| reply_to(call, cx)).await.map(drop),
            Err(error) => Err(error),
        };
        let Some(this) = this.upgrade() else {
            reply.log_err();
            return;
        };
        this.update(cx, |this, cx| {
            *sending(this) = match reply {
                Ok(()) => Sending::Idle,
                Err(error) => Sending::Failed(button, format!("{error:#}").into()),
            };
            on_answer(this, cx);
            cx.notify();
        });
    })
    .detach();
}

fn reply_to<C: Call + Send + 'static>(call: C, cx: &mut App) -> Task<Result<C::Reply>>
where
    C::Reply: Send,
{
    #[cfg(test)]
    if let Some(hub) = cx.try_global::<test_hub::TestHub>() {
        return hub.reply_to(&call);
    }
    agent_hub_store::call(call, cx)
}

#[cfg(test)]
pub(crate) mod test_hub {
    use std::{cell::RefCell, rc::Rc};

    use anyhow::anyhow;
    use gpui::Global;
    use serde_json::Value;

    use super::*;

    type Answer = Rc<dyn Fn(&str) -> Result<Value>>;

    /// Stands in for the hub: remembers every call and answers it.
    #[derive(Clone)]
    pub(crate) struct TestHub {
        calls: Rc<RefCell<Vec<(&'static str, Value)>>>,
        answer: Rc<RefCell<Answer>>,
    }

    impl Global for TestHub {}

    impl TestHub {
        pub(crate) fn init(cx: &mut App) -> Self {
            let hub = Self {
                calls: Rc::default(),
                answer: Rc::new(RefCell::new(Rc::new(|_| Err(anyhow!("no answer is set"))))),
            };
            cx.set_global(hub.clone());
            hub
        }

        pub(crate) fn answer(&self, answer: impl Fn(&str) -> Result<Value> + 'static) {
            *self.answer.borrow_mut() = Rc::new(answer);
        }

        pub(crate) fn take_calls(&self) -> Vec<(&'static str, Value)> {
            self.calls.take()
        }

        pub(super) fn reply_to<C: Call>(&self, call: &C) -> Task<Result<C::Reply>> {
            let call = serde_json::to_value(call).unwrap();
            self.calls.borrow_mut().push((C::METHOD, call));
            let answer = self.answer.borrow().clone();
            let reply = answer(C::METHOD).map(|reply| serde_json::from_value(reply).unwrap());
            Task::ready(reply)
        }
    }
}
