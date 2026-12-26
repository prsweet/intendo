//! What the agents' hub and everybody who talks to it have in common.
//!
//! The hub is one background program that knows every agent and carries what
//! they ask each other. The tools inside each agent and the editor are its
//! clients; none of them keeps any of this itself.

mod budget;
mod client;
mod estimate;
mod location;
mod plan;
mod project;
mod protocol;
mod role;
mod rules;
mod spent;
mod try_out;

pub use budget::{Budget, SetBudget};
pub use client::{HubClient, HubEvent, HubEvents, Rejected};
pub use estimate::{Basis, Estimate, Known, Share, Typical, tokens_in_words};
pub use location::HubLocation;
pub use plan::*;
pub use project::Project;
pub use protocol::*;
pub use role::*;
pub use rules::Rules;
pub use spent::Spent;
pub use try_out::*;
