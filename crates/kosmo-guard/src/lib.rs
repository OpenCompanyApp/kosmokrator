//! Decides what KosmoKrator's agent may do.
//!
//! The [`Guard`] judges every action before it happens; the [`Sandbox`] makes
//! the operating system enforce the limits on commands, whose text can never say
//! everything they do. Without a sandbox, commands need approval.

mod danger;
mod guard;
mod paths;
mod read_only;
mod sandbox;
mod shell;

pub use guard::{ExternalRule, ExternalRules, Guard, GuardOptions, Permission, Rules};
pub use sandbox::{Policy, Sandbox, run_helper};
