use client::INTENDO_URL_SCHEME;
use gpui::{AsyncApp, actions};

actions!(
    cli,
    [
        /// Registers Intendo to open intendo:// links.
        RegisterIntendoScheme
    ]
);

pub async fn register_intendo_scheme(cx: &AsyncApp) -> anyhow::Result<()> {
    cx.update(|cx| cx.register_url_scheme(INTENDO_URL_SCHEME))
        .await
}
