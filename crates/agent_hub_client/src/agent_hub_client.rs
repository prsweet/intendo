//! What the agents' hub and everybody who talks to it have in common.
//!
//! The hub is one background program that knows every agent and carries what
//! they ask each other. The tools inside each agent and the editor are its
//! clients; none of them keeps any of this itself.

mod agent;
mod budget;
mod cli;
mod client;
mod estimate;
mod history;
mod location;
mod plan;
mod project;
mod project_state;
mod protocol;
mod request;
mod role;
mod rules;
mod spent;
mod tool;
mod try_out;
mod user_chat;

pub use agent::*;
pub use budget::{Budget, SetBudget};
pub use cli::*;
pub use client::{HubClient, HubEvent, HubEvents, Rejected};
pub use estimate::{
    Again, Basis, Estimate, Known, NoChat, SameChat, Share, Typical, tokens_in_words,
};
pub use history::*;
pub use location::HubLocation;
pub use plan::*;
pub use project::Project;
pub use project_state::*;
pub use protocol::*;
pub use request::*;
pub use role::*;
pub use rules::Rules;
pub use spent::Spent;
pub use tool::*;
pub use try_out::*;
pub use user_chat::*;
