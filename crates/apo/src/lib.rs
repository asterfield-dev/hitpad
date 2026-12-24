//! The effect that adds the sounds of kvak to a microphone: an Audio Processing Object.
//!
//! Windows loads this DLL into the process that carries the sound of every program, and calls
//! it for each block of the microphone. So the first rule here is that the microphone goes
//! through untouched, whatever is wrong: no kvak, a kvak of another version, garbage in the
//! memory between them, a format we do not know. The second is that nothing here can bring
//! that process down: no panics, no waiting, and in the call for a block no system calls.
//!
//! `effect` is the part that knows sound and not Windows. The memory between the two sides is
//! in `kvak_dsp::link`.

#[cfg_attr(not(windows), allow(dead_code))]
mod effect;

#[cfg(windows)]
mod com;
#[cfg(windows)]
mod sys;
