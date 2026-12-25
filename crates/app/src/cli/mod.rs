// SPDX-License-Identifier: Apache-2.0
//! hitpad from a terminal, for people, agents and other programs. The contract is
//! docs/commands.md; what may be typed is in `hitpad_platform::instance`.
//!
//! [`client`] and what it needs ask, the rest answers in the running hitpad.

pub mod client;
mod fields;
pub mod serve;
mod shot;
pub mod skill;
mod text;
mod themes;
pub mod watch;

#[cfg(test)]
mod docs;
