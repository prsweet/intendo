use agent_hub_client::Call;
use anyhow::Result;
use gpui::{Context, SharedString, Task};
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
            Ok(()) => cx
                .update(|cx| agent_hub_store::call(call, cx))
                .await
                .map(drop),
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
