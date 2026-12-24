// SPDX-License-Identifier: Apache-2.0
//! What the crate sees on this machine. Changes nothing.
//!
//! --listen   then says who begins to listen to the virtual microphone and who leaves, until Ctrl+C

use std::time::Instant;

use hitpad_platform::{autostart, hotkeys, paths, system, virtual_mic};

fn main() {
    println!("data:         {}", paths::data_dir().display());
    println!("runtime:      {}", paths::runtime_dir().display());
    println!("microphone:   {:?}", virtual_mic::detect(None));
    println!("keys:         {:?}", hotkeys::support());
    println!("autostart:    {}", autostart::is_enabled());
    println!("languages:    {}", system::languages().join(", "));
    println!("memory (B):   {:?}", system::memory_bytes());
    if std::env::args().any(|arg| arg == "--listen") {
        let start = Instant::now();
        virtual_mic::watch(move |now| {
            let at = start.elapsed().as_secs_f32();
            println!("{at:8.3} s: listened to: {now:?}, {:?}", virtual_mic::listeners());
        });
        loop {
            std::thread::park();
        }
    }
}
