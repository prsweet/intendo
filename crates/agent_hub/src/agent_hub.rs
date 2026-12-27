//! The program that knows every agent and carries what they ask each other.
//!
//! [`core`] holds all the rules and does nothing by itself: it is told what
//! happened and answers with what to do. [`hub`] does that, with [`herdr`] for
//! the agents' terminals, [`store`] to remember plans and requests across restarts and
//! [`server`] for the clients. What the core decides to have done in the folders of
//! a project is in [`folders`], and what an agent is started with in [`launch`].
//! [`files`], [`clis`] and [`overlaps`] each watch one more thing and report it.
//! [`run`] sets everything up.

// Herdr's socket, and with it all of this, is only there on Unix so far.
#![cfg(unix)]

mod checks;
mod clis;
mod core;
mod facts;
mod files;
mod folders;
mod git;
mod herdr;
mod hub;
mod launch;
mod overlaps;
mod program;
mod run;
mod server;
mod store;

pub use program::Program;
pub use run::{open_log, run};
