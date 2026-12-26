use agent_hub_client::Standing;
use ui::{CommonAnimationExt as _, prelude::*};

/// How a branch or a step stands, in one word.
pub fn standing_label(standing: Standing) -> &'static str {
    match standing {
        Standing::NeedsYou => "Needs you",
        Standing::Failed => "Failed",
        Standing::Ready => "Ready",
        Standing::InReview => "In review",
        Standing::Checking => "Checking",
        Standing::Working => "Working",
        Standing::Waiting => "Waiting",
        Standing::Found => "Found a problem",
        Standing::Done => "Done",
        Standing::Dropped => "Closed",
    }
}

/// For the words beside a [`StandingIcon`], which are calmer than the icon.
pub fn standing_label_color(standing: Standing) -> Color {
    match standing {
        Standing::NeedsYou | Standing::Failed | Standing::Ready => icon_color(standing),
        _ => Color::Muted,
    }
}

fn icon_color(standing: Standing) -> Color {
    match standing {
        Standing::NeedsYou | Standing::Found => Color::Warning,
        Standing::Failed => Color::Error,
        Standing::Ready | Standing::Done => Color::Success,
        Standing::InReview | Standing::Checking | Standing::Working => Color::Accent,
        Standing::Waiting | Standing::Dropped => Color::Muted,
    }
}

/// The icon and colour of a [`Standing`], the same wherever one is shown.
#[derive(IntoElement)]
pub struct StandingIcon {
    standing: Standing,
    size: IconSize,
}

impl StandingIcon {
    pub fn new(standing: Standing) -> Self {
        Self {
            standing,
            size: IconSize::Small,
        }
    }

    pub fn size(mut self, size: IconSize) -> Self {
        self.size = size;
        self
    }
}

impl RenderOnce for StandingIcon {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let name = match self.standing {
            Standing::NeedsYou => IconName::Warning,
            Standing::Failed => IconName::XCircle,
            Standing::Ready => IconName::TodoComplete,
            Standing::InReview => IconName::Eye,
            Standing::Checking | Standing::Working => IconName::LoadCircle,
            Standing::Waiting => IconName::Clock,
            Standing::Found => IconName::Debug,
            Standing::Done => IconName::Check,
            Standing::Dropped => IconName::Close,
        };
        let icon = Icon::new(name)
            .size(self.size)
            .color(icon_color(self.standing));
        let is_busy = matches!(self.standing, Standing::Checking | Standing::Working);
        if is_busy && !cx.reduce_motion() {
            icon.with_rotate_animation(2).into_any_element()
        } else {
            icon.into_any_element()
        }
    }
}
