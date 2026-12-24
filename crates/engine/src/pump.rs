// SPDX-License-Identifier: Apache-2.0
//! Ties the mixer to the callbacks of the devices: who leads, where the microphone
//! comes from, where the copy for the headphones goes.

use std::sync::Arc;
use std::sync::atomic::Ordering::{Acquire, Relaxed};

use hitpad_dsp::RATE;
use hitpad_dsp::bridge::{BridgeRx, BridgeTx};
use hitpad_dsp::resample::{Quality, Resampler};
use hitpad_dsp::ring::Consumer;
use hitpad_dsp::smooth::{Smooth, Tail};

use crate::mixer::{Mixer, Trash, discard};
use crate::shared::{Handoff, Lead, Shared};

/// The largest piece the leading device asks for at once.
const PULL: usize = 1024;

/// What changed in the connections. Comes from `hitpad-control`.
pub enum Patch {
    Mic(Option<Box<BridgeRx>>),
    Monitor(Option<Box<BridgeTx>>),
}

pub struct Core {
    shared: Arc<Shared>,
    mixer: Mixer,
    patches: Consumer<Patch>,
    mic_rx: Option<Box<BridgeRx>>,
    monitor_tx: Option<Box<BridgeTx>>,
    /// The microphone the last loudness came from.
    told_by: u64,
    mic: [f32; PULL],
    monitor: [f32; PULL * 2],
}

impl Core {
    pub fn new(shared: Arc<Shared>, mixer: Mixer, patches: Consumer<Patch>) -> Self {
        Self {
            shared,
            mixer,
            patches,
            mic_rx: None,
            monitor_tx: None,
            told_by: 0,
            mic: [0.0; PULL],
            monitor: [0.0; PULL * 2],
        }
    }

    /// There is no sound, but the commands must still be run: the window waits for them.
    pub fn idle(&mut self) {
        self.apply_patches();
        self.mixer.idle();
    }

    /// The loudness of a voice from the effect. `mic`: any number that stays with a microphone.
    pub fn hear_level(&mut self, mic: u64, power: f32) {
        if self.told_by != mic {
            self.told_by = mic;
            self.mixer.new_mic();
        }
        self.mixer.hear_level(power);
    }

    fn apply_patches(&mut self) {
        while let Some(patch) = self.patches.pop() {
            let old = match patch {
                Patch::Mic(rx) => {
                    self.mixer.new_mic();
                    std::mem::replace(&mut self.mic_rx, rx).map(Trash::Mic)
                }
                Patch::Monitor(tx) => std::mem::replace(&mut self.monitor_tx, tx).map(Trash::Monitor),
            };
            if let Some(old) = old {
                discard(&mut self.mixer.trash, old);
            }
        }
    }

    /// Stereo 48 kHz for the leading output, at most [`PULL`] frames. `later`: how many
    /// more the same callback will ask for.
    fn render(&mut self, lead: Lead, out: &mut [f32], later: usize) {
        self.apply_patches();
        self.mixer.apart = lead == Lead::Effect;
        let n = out.len() / 2;
        // While the bridge saves up its reserve, it is as if there were no microphone: the
        // speech detector must not get to know a silence that was not in the room.
        let mic = self.mic_rx.as_mut().and_then(|rx| {
            let full = rx.pull(&mut self.mic[..n], later);
            self.shared.gaps[0].store(rx.underruns(), Relaxed);
            (full || self.mic[..n].iter().any(|&x| x != 0.0)).then_some(&self.mic[..n])
        });
        if lead == Lead::Monitor {
            return self.mixer.render(n, mic, Some(out), None);
        }
        let Some(tx) = &mut self.monitor_tx else {
            return self.mixer.render(n, mic, None, Some(out));
        };
        self.mixer.render(n, mic, Some(&mut self.monitor[..n * 2]), Some(out));
        tx.push(&self.monitor[..n * 2]);
    }
}

/// The source for the leading output: the mixer converted to the rate of the device.
pub struct Pump {
    core: Arc<Handoff<Core>>,
    shared: Arc<Shared>,
    lead: Lead,
    res: Option<Resampler>,
    /// Frames at 48 kHz per frame of the device.
    step: f64,
    buf: Vec<f32>,
    at: usize,
    len: usize,
}

impl Pump {
    pub fn new(core: Arc<Handoff<Core>>, shared: Arc<Shared>, lead: Lead, rate: u32) -> Self {
        let res = (rate != RATE).then(|| Resampler::new(2, RATE, rate, Quality::Live));
        let buf = vec![0.0; if res.is_some() { PULL * 2 } else { 0 }];
        Self { core, shared, lead, res, step: RATE as f64 / rate as f64, buf, at: 0, len: 0 }
    }

    /// Forgets what is left from the last time it led.
    fn reset(&mut self) {
        (self.at, self.len) = (0, 0);
        if let Some(res) = &mut self.res {
            res.reset();
        }
    }

    /// Fills stereo at the rate of the device. `later`: how many frames of the same
    /// callback are still ahead.
    pub fn fill(&mut self, out: &mut [f32], later: usize) {
        let Some(res) = &mut self.res else {
            let mut left = out.len() / 2 + later;
            for part in out.chunks_mut(PULL * 2) {
                left -= part.len() / 2;
                pull(&self.core, &self.shared, self.lead, part, left);
            }
            return;
        };
        let want = out.len() / 2;
        let mut made = 0;
        while made < want {
            if self.at == self.len {
                let need = ((want - made) as f64 * self.step) as usize + 1;
                self.len = need.min(PULL) * 2;
                self.at = 0;
                let left = need - self.len / 2 + (later as f64 * self.step) as usize;
                pull(&self.core, &self.shared, self.lead, &mut self.buf[..self.len], left);
            }
            let (used, n) = res.process(&self.buf[self.at..self.len], &mut out[made * 2..]);
            self.at += used * 2;
            made += n;
        }
    }
}

/// The headphones. While they lead they run the mixer, else they take from the bridge what the
/// leader has made. One stream does both, so a sound goes on in them when a call begins or ends.
pub struct Headphones {
    pump: Pump,
    rx: BridgeRx,
    leads: bool,
    /// Where the lead changed the sound breaks off: the end is faded out and the new one in.
    tail: Tail,
    rise: Smooth,
}

impl Headphones {
    pub fn new(core: Arc<Handoff<Core>>, shared: Arc<Shared>, rx: BridgeRx, rate: u32) -> Self {
        let leads = shared.lead.load(Acquire) == Lead::Monitor as u8;
        let pump = Pump::new(core, shared, Lead::Monitor, rate);
        Self { pump, rx, leads, tail: Tail::default(), rise: Smooth::new(1.0, 5.0) }
    }

    pub fn fill(&mut self, out: &mut [f32], later: usize) {
        let leads = self.pump.shared.lead.load(Acquire) == Lead::Monitor as u8;
        if leads != self.leads {
            self.leads = leads;
            self.tail.cut();
            if leads {
                self.pump.reset();
                self.rise.snap(0.0);
                self.rise.set(1.0);
            }
        }
        if leads {
            // What the leader of before has left would be played as soon as another one leads.
            self.rx.clear();
            self.pump.fill(out, later);
            if !self.rise.is_settled() {
                for frame in out.as_chunks_mut::<2>().0 {
                    let gain = self.rise.tick();
                    frame.iter_mut().for_each(|v| *v *= gain);
                }
            }
        } else if self.rx.pull(out, later) {
            self.pump.shared.monitor_ready.store(true, Relaxed);
        }
        self.pump.shared.gaps[1].store(self.rx.underruns(), Relaxed);
        self.tail.add(out, 2);
        if let Some(last) = out.as_chunks::<2>().0.last() {
            self.tail.keep(last);
        }
    }
}

fn pull(core: &Handoff<Core>, shared: &Shared, lead: Lead, out: &mut [f32], later: usize) {
    // When the leader changes, the old callback may fire once more: it stays silent,
    // otherwise voices would run twice as fast.
    let mine = shared.lead.load(Acquire) == lead as u8;
    if !mine || core.try_with(|c| c.render(lead, out, later)).is_none() {
        out.fill(0.0);
    }
}

/// The microphone as the leader: nothing to output to, only the meters live.
pub struct MicPump {
    core: Arc<Handoff<Core>>,
    shared: Arc<Shared>,
    res: Resampler,
    buf: [f32; PULL],
}

impl MicPump {
    pub fn new(core: Arc<Handoff<Core>>, shared: Arc<Shared>, rate: u32) -> Self {
        Self { core, shared, res: Resampler::new(1, rate, RATE, Quality::Live), buf: [0.0; PULL] }
    }

    pub fn feed(&mut self, mut mono: &[f32]) {
        while !mono.is_empty() {
            let (used, made) = self.res.process(mono, &mut self.buf);
            mono = &mono[used..];
            if self.shared.lead.load(Acquire) == Lead::Mic as u8 {
                self.core.try_with(|c| {
                    c.apply_patches();
                    c.mixer.render(made, Some(&self.buf[..made]), None, None);
                });
            }
            if used == 0 && made == 0 {
                break;
            }
        }
    }
}
