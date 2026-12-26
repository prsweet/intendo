//! Finding out whether something is so by trying it, in the middle of a conversation.

use serde::{Deserialize, Serialize};

use crate::{AgentChoice, PlanId};

/// From the project manager: has somebody try whether `claim` is so in the project as it
/// is now, in a copy that is thrown away. Nobody has to approve it, as all that comes of
/// it is an answer, which the project manager gets as a message.
///
/// There is one at a time in a project. Another one takes its place.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TryOut {
    /// A sentence that is true or not.
    pub claim: String,
    /// What whoever tries it has to know besides.
    pub how: String,
    pub who: AgentChoice,
}

/// A [`TryOut`] that has no answer yet.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpenTryOut {
    /// Names it in the [`Seat`](crate::Seat) of whoever tries it. It is no plan that the
    /// user sees.
    pub id: PlanId,
    pub claim: String,
}
