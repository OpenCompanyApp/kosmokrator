//! Agents that work for other agents: each with its own conversation, and with
//! its own copy of the project when it changes files.

mod front_matter;
mod git;
mod recipes;
mod report;
mod restore;
mod roles;
mod slots;
mod swarm;
mod tools;
mod work;

pub use recipes::{Recipe, Recipes};
pub use roles::{Access, Role, Roles};
pub use swarm::{Factory, MemberInfo, Order, Spec, Swarm, SwarmOptions, clean_up};
