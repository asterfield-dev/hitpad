// SPDX-License-Identifier: Apache-2.0
//! The public API. It does nothing itself: it hands orders to two threads and reads
//! atomics.

use std::sync::atomic::Ordering::Relaxed;
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Mutex};
use std::thread::{Builder, JoinHandle};

use hitpad_dsp::ring::ring;

use crate::control::{self, Control};
use crate::deck::{self, Deck};
use crate::devices;
use crate::mixer::Mixer;
use crate::pump::Core;
use crate::shared::{Handoff, Shared};
use crate::{Devices, EngineConfig, MixParams, Press, Snapshot, Voice};

pub struct Engine {
    shared: Arc<Shared>,
    deck: Sender<deck::Msg>,
    control: Sender<control::Msg>,
    /// The last mix settings, so that the threads are not woken for nothing.
    mix: Mutex<MixParams>,
    threads: Vec<JoinHandle<()>>,
}

impl Engine {
    /// Does not fail: problems show up in `snapshot().health`.
    pub fn start(cfg: EngineConfig) -> Engine {
        let mix = cfg.mix;
        let shared = Arc::new(Shared::new(&mix));
        let (cmd_tx, cmd_rx) = ring(128);
        let (trash_tx, trash_rx) = ring(256);
        let (patch_tx, patch_rx) = ring(32);
        let mixer = Mixer::new(shared.clone(), cmd_rx, trash_tx);
        let core = Arc::new(Handoff::new(Core::new(shared.clone(), mixer, patch_rx)));

        let (deck_tx, deck_inbox) = channel();
        let (control_tx, control_inbox) = channel();
        let deck = Deck::new(shared.clone(), cmd_tx, trash_rx);
        let control =
            Control::new(cfg, shared.clone(), core.clone(), patch_tx, deck_tx.clone(), control_tx.clone());
        let threads = [
            Builder::new().name("hitpad-control".into()).spawn(move || control.run(control_inbox)),
            Builder::new().name("hitpad-io".into()).spawn(move || deck.run(deck_inbox, core)),
        ];
        Engine {
            shared,
            deck: deck_tx,
            control: control_tx,
            mix: Mutex::new(mix),
            threads: threads.into_iter().flatten().collect(),
        }
    }

    /// Rebuilds only what changed.
    pub fn configure(&self, cfg: EngineConfig) {
        self.set_mix(cfg.mix);
        let _ = self.control.send(control::Msg::Configure(Box::new(cfg)));
    }

    /// Cheap, fine on every move of a slider.
    pub fn set_mix(&self, mix: MixParams) {
        let mut old = self.mix.lock().unwrap_or_else(|e| e.into_inner());
        self.shared.mix.store(&mix);
        // Which devices to keep open depends on this.
        let duck_self = |m: &MixParams| m.duck_monitor && m.duck.enabled;
        if old.hear_mix != mix.hear_mix || duck_self(&old) != duck_self(&mix) {
            let _ = self.control.send(control::Msg::Poke);
        }
        *old = mix;
    }

    pub fn trigger(&self, voice: Voice, press: Press) {
        if press == Press::Down {
            let _ = self.control.send(control::Msg::Wake);
        }
        let _ = self.deck.send(deck::Msg::Press(Box::new(voice), press));
    }

    /// Starts several sounds in the same moment. One that plays already starts over.
    pub fn together(&self, voices: Vec<Voice>) {
        let _ = self.control.send(control::Msg::Wake);
        let _ = self.deck.send(deck::Msg::Together(voices));
    }

    /// Changes volume, fades, trim and looping of the voices with the same `id` and
    /// `route`.
    pub fn update(&self, voice: Voice) {
        let _ = self.deck.send(deck::Msg::Update(Box::new(voice)));
    }

    /// If the sound plays in several layers, seeks the last one.
    pub fn seek(&self, id: u32, frame: u64) {
        let _ = self.deck.send(deck::Msg::Seek(id, frame));
    }

    pub fn stop(&self, id: u32) {
        let _ = self.deck.send(deck::Msg::Stop(id));
    }

    pub fn stop_all(&self) {
        let _ = self.deck.send(deck::Msg::StopAll);
    }

    /// Keep the microphone open for the meters in the settings.
    pub fn probe(&self, on: bool) {
        let _ = self.control.send(control::Msg::Probe(on));
    }

    /// Measures the loudness of the voice while on, but for no more than 30 s. The result
    /// appears in `snapshot().voice_lufs` after turning it off.
    pub fn calibrate(&self, on: bool) {
        let _ = self.deck.send(deck::Msg::Calibrate(on));
        let _ = self.control.send(control::Msg::Calibrate(on));
    }

    /// Give this to whoever knows if another program listens to the virtual microphone. `None`:
    /// cannot tell, which counts as yes, and so does saying nothing. While nobody listens the
    /// virtual output is closed, and the microphone too unless something else needs it.
    /// [`VirtualOut::Microphones`](crate::VirtualOut::Microphones) does not depend on this.
    pub fn listened(&self) -> impl Fn(Option<bool>) + Send + 'static {
        let control = self.control.clone();
        move |now| _ = control.send(control::Msg::Listened(now))
    }

    /// Does not hold up the audio thread, fine to call on every frame of the window.
    pub fn snapshot(&self) -> Snapshot {
        self.shared.snapshot()
    }

    pub fn devices() -> Devices {
        devices::all()
    }

    /// How many times data ran short from the microphone and in the headphones. For debugging.
    #[doc(hidden)]
    pub fn gaps(&self) -> [u32; 2] {
        [0, 1].map(|i| self.shared.gaps[i].load(Relaxed))
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        let _ = self.control.send(control::Msg::Quit);
        let _ = self.deck.send(deck::Msg::Quit);
        for t in self.threads.drain(..) {
            let _ = t.join();
        }
    }
}
