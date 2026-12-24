// SPDX-License-Identifier: Apache-2.0
//! The sound library of hitpad: importing files and storing them on disk.

mod guard;
mod import;
pub mod model;
mod mp4;
mod opus;
mod peaks;
mod store;
mod wav;

pub use hitpad_dsp::loudness::Loudness;
pub use import::{ImportError, Prepared, find_sound, prepare};
pub use peaks::Peaks;
pub use store::{Library, Notice, OpenError, Trash};
pub use wav::measure;
