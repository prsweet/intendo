use client::INTENDO_URL_SCHEME;
use gpui::{AsyncApp, actions};

actions!(
    cli,
    [
        /// Registers the zed:// URL scheme handler.
        RegisterIntendoScheme
    ]
);

pub async fn register_intendo_scheme(cx: &AsyncApp) -> anyhow::Result<()> {
    cx.update(|cx| cx.register_url_scheme(INTENDO_URL_SCHEME))
        .await
}
