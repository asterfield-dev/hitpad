//! kvak from a terminal, for people, agents and other programs. The contract is
//! docs/agents.md; what may be typed is in `kvak_platform::instance`.
//!
//! [`client`] and what it needs ask, the rest answers in the running kvak.

pub mod client;
mod fields;
pub mod serve;
mod shot;
mod skill;
mod text;
mod themes;
pub mod watch;

#[cfg(test)]
mod docs;
