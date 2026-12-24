// SPDX-License-Identifier: Apache-2.0
//! Plays a WAV through real devices and prints snapshots of the state.
//!
//!     cargo run -p hitpad-engine --example play -- file.wav [flags]
//!
//! --volume 0.03      the "Me" slider
//! --seconds 3        how long to play
//! --virtual NAME     the virtual output: the UID on macOS, the name elsewhere
//! --virtual X.link   Windows: the microphone that has our effect, see crates/platform/examples/microphone.rs
//! --no-mic           do not open the microphone
//! --monitor ID|off   headphones (the system default if not given)
//! --probe            only the microphone and the meters, no sound
//! --wait 1           how long to wait before the start
//! --again            play a second time while the devices are open

use std::time::{Duration, Instant};

use hitpad_engine::*;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let flag = |name: &str| args.iter().any(|a| a == name);
    let value = |name: &str| args.iter().position(|a| a == name).and_then(|i| args.get(i + 1)).cloned();
    let number = |name: &str, or: f32| value(name).and_then(|v| v.parse().ok()).unwrap_or(or);

    let devices = Engine::devices();
    for (title, list) in [("Inputs", &devices.inputs), ("Outputs", &devices.outputs)] {
        println!("{title}:");
        for d in list {
            println!("  {} {}  [{}]", if d.is_default { "*" } else { " " }, d.name, d.id);
        }
    }

    let volume = number("--volume", 0.03);
    let engine = Engine::start(EngineConfig {
        mic: if flag("--no-mic") { DeviceChoice::Off } else { DeviceChoice::Default },
        monitor: match value("--monitor").as_deref() {
            None => DeviceChoice::Default,
            Some("off") => DeviceChoice::Off,
            Some(id) => DeviceChoice::Id(id.into()),
        },
        virtual_out: match value("--virtual") {
            None => VirtualOut::None,
            Some(uid) if cfg!(target_os = "macos") => VirtualOut::CoreAudioUid(uid),
            Some(file) if file.ends_with(".link") => VirtualOut::Microphones(vec![file.into()]),
            Some(name) => VirtualOut::Device(name),
        },
        mix: MixParams { monitor_volume: volume, out_volume: volume, mic_on: false, ..MixParams::default() },
    });
    engine.probe(flag("--probe"));
    watch(&engine, number("--wait", 0.0));

    if !flag("--probe") {
        let voice = Voice {
            id: 1,
            path: args.first().expect("give a WAV").into(),
            start: 0,
            end: u64::MAX,
            fade_in: 240,
            fade_out: 1440,
            gain_db: 0.0,
            mode: PlayMode::Restart,
            looped: true,
            solo: false,
            route: Route::Everyone,
        };
        println!("start: first sample in the mixer after {:?}", press(&engine, &voice));
        if flag("--again") {
            watch(&engine, 0.5);
            engine.stop_all();
            watch(&engine, 0.2);
            println!("again: after {:?}", press(&engine, &voice));
        }
    }
    watch(&engine, number("--seconds", 1.5));
    engine.stop_all();
    watch(&engine, 0.2);
    let t = Instant::now();
    drop(engine);
    println!("closed in {:?}", t.elapsed());
}

fn press(engine: &Engine, voice: &Voice) -> Option<Duration> {
    let t = Instant::now();
    engine.trigger(voice.clone(), Press::Down);
    while t.elapsed() < Duration::from_secs(4) {
        if engine.snapshot().voices.iter().any(|v| v.frame > 0) {
            return Some(t.elapsed());
        }
        std::thread::sleep(Duration::from_micros(50));
    }
    None
}

fn watch(engine: &Engine, seconds: f32) {
    let end = Instant::now() + Duration::from_secs_f32(seconds);
    while Instant::now() < end {
        let s = engine.snapshot();
        let voices: Vec<_> = s.voices.iter().map(|v| (v.id, v.frame)).collect();
        println!(
            "mic {:6.1} (threshold {:5.1}{}) | me {:6.1} | them {:6.1} | ducking {:5.1} | {voices:?} | gaps {:?} | {:?}",
            s.mic_db,
            s.threshold_db,
            if s.speaking { ", speaking" } else { "" },
            s.monitor_db,
            s.out_db,
            s.duck_db,
            engine.gaps(),
            s.health,
        );
        std::thread::sleep(Duration::from_millis(250));
    }
}
