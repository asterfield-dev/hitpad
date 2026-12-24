// SPDX-License-Identifier: Apache-2.0
//! The `hitpad-control` thread: which devices are open, who leads, what to do when a
//! device is gone.
//!
//! The rules of "what is open when" are all in [`plan`], the rest brings reality in
//! line with the plan. Opening can take seconds (Bluetooth, a permission prompt), so it
//! runs on a separate thread.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering::*};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender};
use std::time::{Duration, Instant};

use hitpad_dsp::RATE;
use hitpad_dsp::bridge::bridge;
use hitpad_dsp::ring::Producer;

use crate::deck;
use crate::devices::{self, Dir, Found, MicAccess, OpenError, OutFn, Stream, Trouble, Which};
use crate::effect;
use crate::pump::{Core, Headphones, MicPump, Patch, Pump};
use crate::shared::{Handoff, Lead, Shared};
use crate::{DeviceChoice, EngineConfig, Health, Link, Loss, VirtualOut};

/// How long to keep devices open after the last sound.
const LINGER: Duration = Duration::from_secs(30);
/// How long the voice still goes to the virtual microphone after the last listener has left. A
/// game with push-to-talk may open it anew for every phrase, and a Bluetooth headset would switch
/// its mode each time.
const LISTENER_LINGER: Duration = Duration::from_secs(60);
const TICK: Duration = Duration::from_secs(1);
/// How often to look whether an open virtual output has begun to ask for sound, and after how
/// many of its callbacks to believe it. PulseAudio asks once at the opening and then for tens of
/// milliseconds not at all.
const HAND_OVER: Duration = Duration::from_millis(5);
const STEADY: u32 = 3;
const RETRY: [Duration; 4] =
    [Duration::from_millis(500), Duration::from_secs(1), Duration::from_secs(2), Duration::from_secs(5)];
/// How long a voice waits for somewhere to play.
const GIVE_UP: Duration = Duration::from_secs(3);

pub enum Msg {
    Configure(Box<EngineConfig>),
    /// A sound was pressed: the devices are needed right now.
    Wake,
    /// Something the plan depends on has changed.
    Poke,
    Probe(bool),
    Calibrate(bool),
    /// See [`crate::Engine::listened`].
    Listened(Option<bool>),
    Opened(Role, u32, Result<Live, OpenError>),
    Trouble(Role, u32, Trouble),
    DevicesChanged,
    Quit,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    Virtual = 0,
    Monitor = 1,
    Mic = 2,
}
/// The order of opening: first what there is no sound without.
const ROLES: [Role; 3] = [Role::Virtual, Role::Monitor, Role::Mic];

/// Signs of life of a stream. The callback writes, `hitpad-control` looks once a second.
#[derive(Default)]
struct Vitals {
    beats: AtomicU32,
    /// Blocks that had anything other than exact zero.
    loud: AtomicU32,
}

/// An open device.
pub struct Live {
    /// `None` only in tests.
    _stream: Option<Open>,
    id: String,
    /// The system reports a change of the default device by itself.
    tells_default: bool,
    /// The system ends the stream when its device is gone.
    tells_loss: bool,
    /// A block in milliseconds: the reserve in the bridges depends on it.
    block_ms: f32,
    patch: Option<Patch>,
    vitals: Arc<Vitals>,
    seen: [u32; 2],
    /// How many seconds in a row there are no callbacks or no nonzero samples.
    stuck: u32,
    zeros: u32,
}

/// What stops when it is dropped.
enum Open {
    Device(#[allow(dead_code)] Stream),
    Effect(#[allow(dead_code)] effect::Stream),
}

/// Which device is needed and whether it will lead.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Job {
    which: Which,
    lead: bool,
}

enum State {
    Closed,
    Opening,
    Open(Live),
    Waiting(Instant),
}

struct Line {
    job: Option<Job>,
    state: State,
    /// The number of the attempt to open: answers to old attempts are not wanted.
    turn: u32,
    /// How many failures in a row.
    failures: usize,
    /// Why all is not well right now.
    trouble: Option<Link>,
}

impl Line {
    fn new() -> Self {
        Self { job: None, state: State::Closed, turn: 0, failures: 0, trouble: None }
    }

    fn live(&mut self) -> Option<&mut Live> {
        if let State::Open(live) = &mut self.state { Some(live) } else { None }
    }

    fn link(&self) -> Link {
        match (&self.job, &self.trouble, &self.state) {
            (None, ..) => Link::Off,
            (_, Some(trouble), _) => trouble.clone(),
            (_, _, State::Open(_)) => Link::Ok,
            _ => Link::Starting,
        }
    }
}

/// What the plan depends on.
struct Facts {
    /// Something plays or played recently, the settings are open or calibration runs.
    active: bool,
    /// The microphone is needed even without the others: calibration or the meters in
    /// the settings.
    listen: bool,
    /// Another program listens to the virtual microphone, did so a moment ago, or nobody can
    /// tell.
    listened: bool,
    /// The sounds are ducked in your own headphones too.
    duck_self: bool,
    hear_mix: bool,
    virtual_fails: bool,
    monitor_fails: bool,
}

/// Who leads and what must be open, in the order of [`ROLES`].
fn plan(cfg: &EngineConfig, f: &Facts) -> (Lead, [Option<Job>; 3]) {
    let effect = matches!(cfg.virtual_out, VirtualOut::Microphones(_));
    // The effect leaves the voice alone, so in silence there is nothing to play into it. The
    // virtual microphone needs the voice all the time, but only while somebody listens.
    let needed = if effect { f.active } else { f.listened || f.hear_mix };
    let virt = virtual_which(&cfg.virtual_out).filter(|_| needed);
    let has_virtual = virt.is_some() && !f.virtual_fails;
    // On the way of the voice to the others stand we, and not the effect.
    let carries_voice = has_virtual && !effect;
    // Your own voice in the headphones is needed in the silence between sounds too.
    let monitor = choice(&cfg.monitor).filter(|_| f.active || (carries_voice && f.hear_mix));
    // Do not touch the microphone without need: a Bluetooth headset would switch to its
    // call mode and spoil the sound.
    // For ducking the effect tells how loud the voice is, and its microphone stays closed.
    let duck_self = f.duck_self && f.active && !has_virtual;
    let mic = choice(&cfg.mic).filter(|_| f.listen || duck_self || carries_voice);
    let lead = if has_virtual && effect {
        Lead::Effect
    } else if has_virtual {
        Lead::Virtual
    } else if monitor.is_some() && !f.monitor_fails {
        Lead::Monitor
    } else if mic.is_some() {
        Lead::Mic
    } else {
        Lead::None
    };
    let job = |which: Option<Which>, role| which.map(|which| Job { which, lead: lead == role });
    // The virtual output is always ready to lead, even while something stands in for it.
    let virt = virt.map(|which| Job { which, lead: true });
    (lead, [virt, job(monitor, Lead::Monitor), job(mic, Lead::Mic)])
}

/// Who leads now. The headphones keep the lead until the virtual output runs: else the sound in
/// them would stop for that time.
fn hand_over(now: Lead, planned: Lead, runs: bool, monitor_stays: bool) -> Lead {
    let to_virtual = matches!(planned, Lead::Virtual | Lead::Effect);
    if now == Lead::Monitor && to_virtual && monitor_stays && !runs { now } else { planned }
}

fn choice(c: &DeviceChoice) -> Option<Which> {
    match c {
        DeviceChoice::Default => Some(Which::Default),
        DeviceChoice::Id(id) => Some(Which::Id(id.clone())),
        DeviceChoice::Off => None,
    }
}

fn virtual_which(v: &VirtualOut) -> Option<Which> {
    match v {
        VirtualOut::None => None,
        VirtualOut::CoreAudioUid(uid) => Some(Which::Id(format!("coreaudio:{uid}"))),
        VirtualOut::Device(name) => Some(Which::Name(name.clone())),
        VirtualOut::Microphones(files) if files.is_empty() => None,
        VirtualOut::Microphones(files) => Some(Which::Effect(files.clone())),
    }
}

pub struct Control {
    cfg: EngineConfig,
    shared: Arc<Shared>,
    core: Arc<Handoff<Core>>,
    patches: Producer<Patch>,
    deck: Sender<deck::Msg>,
    me: Sender<Msg>,
    lines: [Line; 3],
    lead: Lead,
    /// The virtual output is open, and the headphones still lead.
    hands_over: bool,
    default_id: fn(Dir, Option<&Which>) -> Option<String>,
    all_ids: fn() -> Vec<String>,
    probe: bool,
    calibrate: bool,
    /// `None`: nobody can tell, which counts as yes. Silence for the others in a call is worse
    /// than an open microphone.
    listened: Option<bool>,
    /// When the last listener left.
    left: Option<Instant>,
    last_sound: Option<Instant>,
    /// Since when there have been voices but nowhere to play them.
    mute_since: Option<Instant>,
    next_tick: Instant,
    ticks: u32,
}

impl Control {
    pub fn new(
        cfg: EngineConfig,
        shared: Arc<Shared>,
        core: Arc<Handoff<Core>>,
        patches: Producer<Patch>,
        deck: Sender<deck::Msg>,
        me: Sender<Msg>,
    ) -> Self {
        Self {
            cfg,
            shared,
            core,
            patches,
            deck,
            me,
            lines: ROLES.map(|_| Line::new()),
            lead: Lead::None,
            hands_over: false,
            default_id: devices::default_id,
            all_ids: devices::all_ids,
            probe: false,
            calibrate: false,
            listened: None,
            left: None,
            last_sound: None,
            mute_since: None,
            next_tick: Instant::now(),
            ticks: 0,
        }
    }

    /// The body of the thread.
    pub fn run(mut self, inbox: Receiver<Msg>) {
        let me = self.me.clone();
        let _watch = devices::watch_system(move || {
            let _ = me.send(Msg::DevicesChanged);
        });
        self.reconcile();
        loop {
            let msg = match self.deadline() {
                Some(at) => inbox.recv_timeout(at.saturating_duration_since(Instant::now())),
                None => inbox.recv().map_err(|_| RecvTimeoutError::Disconnected),
            };
            match msg {
                Ok(Msg::Quit) | Err(RecvTimeoutError::Disconnected) => break,
                Ok(msg) => self.handle(msg),
                Err(RecvTimeoutError::Timeout) => {}
            }
            if Instant::now() >= self.next_tick {
                self.next_tick = Instant::now() + TICK;
                self.tick();
            }
            self.reconcile();
        }
        ROLES.into_iter().for_each(|role| self.close(role));
    }

    /// When to wake up on our own. `None`: only on a message.
    fn deadline(&self) -> Option<Instant> {
        let awake = self.last_sound.is_some()
            || self.shared.sounding.load(Relaxed) > 0
            || self.lines.iter().any(|l| matches!(l.state, State::Open(_)));
        let retry =
            self.lines.iter().filter_map(|l| if let State::Waiting(t) = l.state { Some(t) } else { None });
        let soon = self.hands_over.then(|| Instant::now() + HAND_OVER);
        retry.chain(awake.then_some(self.next_tick)).chain(soon).min()
    }

    fn handle(&mut self, msg: Msg) {
        match msg {
            Msg::Configure(cfg) => self.cfg = *cfg,
            Msg::Wake => {
                self.last_sound = Some(Instant::now());
                self.hurry();
            }
            Msg::Probe(on) => self.probe = on,
            Msg::Calibrate(on) => self.calibrate = on,
            Msg::Listened(now) => {
                self.left = match (self.listened, now) {
                    (Some(true), Some(false)) => Some(Instant::now()),
                    // Said twice, it is still the same one who left.
                    (Some(false), Some(false)) => self.left,
                    // Nobody was heard of, so there is nobody to wait for.
                    _ => None,
                };
                self.listened = now;
                self.hurry();
            }
            Msg::Opened(role, turn, result) => self.opened(role, turn, result),
            Msg::Trouble(role, turn, what) => {
                if self.lines[role as usize].turn == turn {
                    self.close(role);
                    if let Trouble::Gone(why) = what {
                        self.failed(role, Link::Lost(why));
                    }
                }
            }
            Msg::DevicesChanged => {
                self.follow_defaults(true);
                self.hurry();
            }
            Msg::Poke | Msg::Quit => {}
        }
    }

    /// No point in waiting for the next attempt: something changed.
    fn hurry(&mut self) {
        for line in &mut self.lines {
            if let State::Waiting(at) = &mut line.state {
                *at = Instant::now();
            }
        }
    }

    // ---- Open and close ----

    fn reconcile(&mut self) {
        let (active, listened) = (self.is_active(), self.is_listened());
        let fails = |role: Role| self.lines[role as usize].failures > 0;
        let mix = self.shared.mix.load();
        let facts = Facts {
            active,
            listen: self.probe || self.calibrate,
            listened,
            duck_self: mix.duck_monitor && mix.duck.enabled,
            hear_mix: mix.hear_mix,
            virtual_fails: fails(Role::Virtual),
            monitor_fails: fails(Role::Monitor),
        };
        let (lead, jobs) = plan(&self.cfg, &facts);
        // Before anything closes: who leads next takes over from a stream that still runs.
        let beats = match &self.lines[Role::Virtual as usize].state {
            State::Open(live) => Some(live.vitals.beats.load(Relaxed)),
            _ => None,
        };
        let runs = beats.is_some_and(|beats| beats >= STEADY);
        let monitor_stays = jobs[Role::Monitor as usize].is_some();
        let now = hand_over(self.lead, lead, runs, monitor_stays);
        // An output that is still opening tells by itself when it is ready.
        self.hands_over = now != lead && beats.is_some();
        self.set_lead(now);
        for (role, job) in ROLES.into_iter().zip(jobs) {
            let line = &self.lines[role as usize];
            if line.job == job {
                continue;
            }
            // Only the role changed: the failures of the same device stand, or the pause
            // between attempts would never grow.
            let same = line.job.as_ref().zip(job.as_ref()).is_some_and(|(a, b)| a.which == b.which);
            // The headphones lead and follow with one stream, so the sound in them goes on.
            let stays = role == Role::Monitor || matches!(line.state, State::Waiting(_));
            if !(same && stays) {
                self.close(role);
            }
            let line = &mut self.lines[role as usize];
            line.job = job;
            if !same {
                (line.failures, line.trouble) = (0, None);
            }
        }
        for role in ROLES {
            let line = &self.lines[role as usize];
            let due = match line.state {
                State::Closed => true,
                State::Waiting(at) => at <= Instant::now(),
                _ => false,
            };
            if line.job.is_some() && due {
                self.open(role);
            }
        }
        self.gate_monitor();
        self.publish_health();
    }

    fn is_active(&mut self) -> bool {
        if self.shared.sounding.load(Relaxed) > 0 {
            self.last_sound = Some(Instant::now());
        }
        if self.last_sound.is_some_and(|t| t.elapsed() >= LINGER) {
            self.last_sound = None;
        }
        self.last_sound.is_some() || self.probe || self.calibrate
    }

    fn is_listened(&mut self) -> bool {
        if self.left.is_some_and(|t| t.elapsed() >= LISTENER_LINGER) {
            self.left = None;
        }
        self.listened != Some(false) || self.left.is_some()
    }

    fn set_lead(&mut self, lead: Lead) {
        if self.lead == lead {
            return;
        }
        self.lead = lead;
        self.shared.lead.store(lead as u8, Release);
        if lead == Lead::None {
            self.shared.quiet_levels();
            // Commands are now run by `hitpad-io`.
            let _ = self.deck.send(deck::Msg::Nudge);
        }
    }

    fn open(&mut self, role: Role) {
        let lead_block = self.lines[Role::Virtual as usize].live().map_or(10.7, |l| l.block_ms);
        let line = &mut self.lines[role as usize];
        let Some(job) = line.job.clone() else { return };
        line.turn += 1;
        line.state = State::Opening;
        let turn = line.turn;
        let opener = Opener {
            role,
            turn,
            job,
            lead_block,
            virt: virtual_which(&self.cfg.virtual_out),
            core: self.core.clone(),
            shared: self.shared.clone(),
            tx: self.me.clone(),
        };
        let spawned = std::thread::Builder::new().name("hitpad-open".into()).spawn(move || opener.run());
        if spawned.is_err() {
            self.failed(role, Link::Lost(Loss::Other("cannot start a thread".into())));
        }
    }

    fn opened(&mut self, role: Role, turn: u32, result: Result<Live, OpenError>) {
        if self.lines[role as usize].turn != turn {
            return; // Changed our mind while it was opening.
        }
        match result {
            Ok(mut live) => {
                if let Some(patch) = live.patch.take() {
                    self.patch(patch);
                }
                let line = &mut self.lines[role as usize];
                (line.failures, line.trouble) = (0, None);
                line.state = State::Open(live);
                self.next_tick = Instant::now() + TICK;
                // The default device may have changed while it was opening.
                self.follow_defaults(true);
            }
            Err(OpenError::Denied) => self.failed(role, Link::Denied),
            Err(OpenError::Lost(why)) => self.failed(role, Link::Lost(why)),
        }
    }

    fn failed(&mut self, role: Role, why: Link) {
        let line = &mut self.lines[role as usize];
        let pause = RETRY[line.failures.min(RETRY.len() - 1)];
        line.failures += 1;
        line.trouble = Some(why);
        line.state = State::Waiting(Instant::now() + pause);
    }

    fn close(&mut self, role: Role) {
        let line = &mut self.lines[role as usize];
        // Late messages of this stream are no longer wanted.
        line.turn += 1;
        let was_open = matches!(line.state, State::Open(_));
        // The stream stops here, and only then do the connections change.
        line.state = State::Closed;
        let led = line.job.as_ref().is_some_and(|j| j.lead);
        match role {
            Role::Mic if was_open && !led => self.patch(Patch::Mic(None)),
            Role::Monitor if was_open => self.patch(Patch::Monitor(None)),
            _ => {}
        }
    }

    fn patch(&mut self, patch: Patch) {
        let _ = self.patches.push(patch);
        if !self.shared.has_lead() {
            self.core.try_with(Core::idle);
        }
        let _ = self.deck.send(deck::Msg::Nudge);
    }

    /// New voices should wait for the headphones if those are about to open.
    /// Their callback will tell when they have.
    fn gate_monitor(&self) {
        let line = &self.lines[Role::Monitor as usize];
        if !matches!(line.state, State::Open(_)) {
            let hopeless = self.cfg.monitor == DeviceChoice::Off || line.failures > 0;
            self.shared.monitor_ready.store(hopeless, Relaxed);
        }
    }

    // ---- Once a second ----

    fn tick(&mut self) {
        self.ticks += 1;
        for role in ROLES {
            self.check(role);
        }
        let gone = self.gone();
        if gone.contains(&true) || self.ticks.is_multiple_of(3) {
            self.follow_defaults(false);
        }
        for role in ROLES {
            // What followed the default to another device is closed already.
            if gone[role as usize] && self.lines[role as usize].live().is_some() {
                self.close(role);
                self.failed(role, Link::Lost(Loss::Unplugged));
            }
        }
        self.drop_unheard();
    }

    /// Whose device is no longer there, though the stream runs. PulseAudio and PipeWire put such
    /// a stream onto another device and cpal does not tell. That can be our own virtual
    /// microphone: the others would hear a loop. Hence every second and not every third.
    fn gone(&self) -> [bool; 3] {
        let quiet = self.lines.each_ref().map(|line| match &line.state {
            State::Open(live) if !live.tells_loss => Some(live.id.as_str()),
            _ => None,
        });
        if quiet == [None; 3] {
            return [false; 3];
        }
        let ids = (self.all_ids)();
        quiet.map(|id| id.is_some_and(|id| devices::is_gone(id, &ids)))
    }

    fn check(&mut self, role: Role) {
        let Some(live) = self.lines[role as usize].live() else { return };
        let now = [live.vitals.beats.load(Relaxed), live.vitals.loud.load(Relaxed)];
        live.stuck = if now[0] == live.seen[0] { live.stuck + 1 } else { 0 };
        live.zeros = if now[1] == live.seen[1] { live.zeros + 1 } else { 0 };
        live.seen = now;
        let (stuck, zeros) = (live.stuck, live.zeros);
        // Happens after the computer sleeps: the stream is open but there are no callbacks.
        if stuck >= 3 {
            self.close(role);
            return self.failed(role, Link::Lost(Loss::NotResponding));
        }
        if role == Role::Mic {
            self.check_access(zeros);
        }
    }

    /// Without permission macOS gives exact zeros and reports no error.
    fn check_access(&mut self, zeros: u32) {
        let line = &mut self.lines[Role::Mic as usize];
        if zeros == 0 {
            line.trouble = None;
        } else if zeros == 2 || zeros.is_multiple_of(5) {
            let was = line.trouble.take();
            line.trouble = match devices::mic_access() {
                MicAccess::Denied => Some(Link::Denied),
                MicAccess::Unknown => Some(Link::Starting),
                MicAccess::Granted => None,
            };
            // Permission was given, but a stream opened before that may stay silent.
            if was.is_some() && line.trouble.is_none() {
                self.close(Role::Mic);
            }
        }
    }

    /// `all`: also check the streams that the system warns about by itself.
    fn follow_defaults(&mut self, all: bool) {
        let virt = virtual_which(&self.cfg.virtual_out);
        for (role, dir) in [(Role::Monitor, Dir::Out), (Role::Mic, Dir::In)] {
            let line = &mut self.lines[role as usize];
            if line.job.as_ref().is_some_and(|j| j.which == Which::Default)
                && let Some(live) = line.live()
                && (all || !live.tells_default)
                && (self.default_id)(dir, virt.as_ref()).is_some_and(|id| id != live.id)
            {
                self.close(role);
            }
        }
    }

    /// A sound with nowhere to play must not start out of the blue a minute later.
    fn drop_unheard(&mut self) {
        let out = match self.lead {
            Lead::Virtual | Lead::Effect => Some(Role::Virtual),
            Lead::Monitor => Some(Role::Monitor),
            _ => None,
        };
        let audible = out.is_some_and(|role| self.lines[role as usize].live().is_some());
        if audible || self.shared.sounding.load(Relaxed) == 0 {
            self.mute_since = None;
        } else if self.mute_since.get_or_insert_with(Instant::now).elapsed() >= GIVE_UP {
            let _ = self.deck.send(deck::Msg::DropPlaying);
        }
    }

    fn publish_health(&self) {
        let link = |role: Role| self.lines[role as usize].link();
        let health =
            Health { mic: link(Role::Mic), monitor: link(Role::Monitor), virtual_out: link(Role::Virtual) };
        *self.shared.health.lock().unwrap_or_else(|e| e.into_inner()) = health;
    }
}

/// All that is needed to open one device on its own thread.
struct Opener {
    role: Role,
    turn: u32,
    job: Job,
    lead_block: f32,
    virt: Option<Which>,
    core: Arc<Handoff<Core>>,
    shared: Arc<Shared>,
    tx: Sender<Msg>,
}

impl Opener {
    fn run(self) {
        let (tx, role, turn) = (self.tx.clone(), self.role, self.turn);
        let result = self.open();
        let _ = tx.send(Msg::Opened(role, turn, result));
    }

    fn open(self) -> Result<Live, OpenError> {
        if let Which::Effect(files) = &self.job.which {
            return self.open_effect(files);
        }
        let virt = self.virt.as_ref();
        let found = match self.role {
            Role::Virtual => devices::find_virtual(&self.job.which, devices::BLOCK)?,
            Role::Monitor => devices::find(Dir::Out, &self.job.which, devices::BLOCK, virt)?,
            Role::Mic => devices::find(Dir::In, &self.job.which, devices::BLOCK, virt)?,
        };
        let (id, tells_default, tells_loss) = (found.id.clone(), found.tells_default, found.tells_loss);
        let block_ms = found.block as f32 * 1000.0 / found.rate as f32;
        let vitals = Arc::new(Vitals::default());
        let (stream, patch) = match (self.role, self.job.lead) {
            (Role::Mic, true) => self.lead_mic(found, vitals.clone())?,
            (Role::Mic, false) => self.follow_mic(found, block_ms, vitals.clone())?,
            (Role::Monitor, _) => self.headphones(found, vitals.clone())?,
            (Role::Virtual, _) => self.lead_virtual(found, vitals.clone())?,
        };
        Ok(Live {
            _stream: Some(Open::Device(stream)),
            id,
            tells_default,
            tells_loss,
            block_ms,
            patch,
            vitals,
            seen: [0; 2],
            stuck: 0,
            zeros: 0,
        })
    }

    fn open_effect(&self, files: &[PathBuf]) -> Result<Live, OpenError> {
        let vitals = Arc::new(Vitals::default());
        let callback = self.leading(Lead::Effect, RATE, vitals.clone());
        let stream = effect::open(files, callback, effect::hear(self.core.clone()))?;
        Ok(Live {
            _stream: Some(Open::Effect(stream)),
            id: String::new(),
            tells_default: true,
            tells_loss: true,
            block_ms: effect::BLOCK as f32 * 1000.0 / RATE as f32,
            patch: None,
            vitals,
            seen: [0; 2],
            stuck: 0,
            zeros: 0,
        })
    }

    fn trouble(&self) -> impl Fn(Trouble) + Send + 'static {
        let (tx, role, turn) = (self.tx.clone(), self.role, self.turn);
        move |what| {
            let _ = tx.send(Msg::Trouble(role, turn, what));
        }
    }

    fn lead_virtual(&self, found: Found, vitals: Arc<Vitals>) -> Result<(Stream, Option<Patch>), OpenError> {
        let callback = self.leading(Lead::Virtual, found.rate, vitals);
        Ok((found.open_out(callback, self.trouble())?, None))
    }

    fn leading(&self, lead: Lead, rate: u32, vitals: Arc<Vitals>) -> OutFn {
        let mut pump = Pump::new(self.core.clone(), self.shared.clone(), lead, rate);
        Box::new(move |out, later| {
            vitals.beats.fetch_add(1, Relaxed);
            pump.fill(out, later);
        })
    }

    fn headphones(&self, found: Found, vitals: Arc<Vitals>) -> Result<(Stream, Option<Patch>), OpenError> {
        let (tx, rx) = bridge(2, RATE, found.rate, reserve(self.lead_block));
        let mut headphones = Headphones::new(self.core.clone(), self.shared.clone(), rx, found.rate);
        let callback = move |out: &mut [f32], later: usize| {
            vitals.beats.fetch_add(1, Relaxed);
            headphones.fill(out, later);
        };
        let stream = found.open_out(Box::new(callback), self.trouble())?;
        Ok((stream, Some(Patch::Monitor(Some(Box::new(tx))))))
    }

    fn follow_mic(
        &self,
        found: Found,
        block_ms: f32,
        vitals: Arc<Vitals>,
    ) -> Result<(Stream, Option<Patch>), OpenError> {
        let (mut tx, rx) = bridge(1, found.rate, RATE, reserve(block_ms));
        let callback = move |mono: &[f32]| {
            vitals.hear(mono);
            tx.push(mono);
        };
        let stream = found.open_in(Box::new(callback), self.trouble())?;
        Ok((stream, Some(Patch::Mic(Some(Box::new(rx))))))
    }

    fn lead_mic(&self, found: Found, vitals: Arc<Vitals>) -> Result<(Stream, Option<Patch>), OpenError> {
        let mut pump = MicPump::new(self.core.clone(), self.shared.clone(), found.rate);
        let callback = move |mono: &[f32]| {
            vitals.hear(mono);
            pump.feed(mono);
        };
        Ok((found.open_in(Box::new(callback), self.trouble())?, None))
    }
}

impl Vitals {
    fn hear(&self, mono: &[f32]) {
        self.beats.fetch_add(1, Relaxed);
        if mono.iter().any(|&x| x != 0.0) {
            self.loud.fetch_add(1, Relaxed);
        }
    }
}

/// The reserve of a bridge: a whole block of the writer and a little for scheduler jitter.
fn reserve(block_ms: f32) -> f32 {
    block_ms * 1.25 + 2.0
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc::channel;

    use hitpad_dsp::ring::ring;

    use super::*;
    use crate::MixParams;
    use crate::mixer::Mixer;

    fn jobs(cfg: &EngineConfig, f: Facts) -> (Lead, [Option<bool>; 3]) {
        let (lead, jobs) = plan(cfg, &f);
        (lead, jobs.map(|j| j.map(|j| j.lead)))
    }

    fn config(virtual_out: VirtualOut) -> EngineConfig {
        EngineConfig {
            mic: DeviceChoice::Default,
            monitor: DeviceChoice::Default,
            virtual_out,
            mix: MixParams::default(),
        }
    }

    const IDLE: Facts = Facts {
        active: false,
        listen: false,
        listened: true,
        duck_self: false,
        hear_mix: false,
        virtual_fails: false,
        monitor_fails: false,
    };

    /// The control thread without the thread itself and without open devices.
    fn control(cfg: EngineConfig) -> Control {
        let shared = Arc::new(Shared::new(&cfg.mix));
        let (_, cmds) = ring(8);
        let (trash, _) = ring(8);
        let (patches, patch_rx) = ring(8);
        let mixer = Mixer::new(shared.clone(), cmds, trash);
        let core = Arc::new(Handoff::new(Core::new(shared.clone(), mixer, patch_rx)));
        Control::new(cfg, shared, core, patches, channel().0, channel().0)
    }

    fn live(id: &str, tells_default: bool) -> Live {
        Live {
            _stream: None,
            id: id.into(),
            tells_default,
            tells_loss: true,
            block_ms: 5.0,
            patch: None,
            vitals: Arc::default(),
            seen: [0; 2],
            stuck: 0,
            zeros: 0,
        }
    }

    fn opening(c: &mut Control, role: Role) {
        c.lines[role as usize].job = Some(Job { which: Which::Default, lead: true });
        c.lines[role as usize].state = State::Opening;
    }

    #[test]
    fn default_changed_while_opening() {
        let mut c = control(config(VirtualOut::None));
        c.default_id = |_, _| Some("new".into());
        for (id, stays) in [("old", false), ("new", true)] {
            opening(&mut c, Role::Monitor);
            let turn = c.lines[Role::Monitor as usize].turn;
            c.opened(Role::Monitor, turn, Ok(live(id, true)));
            assert_eq!(c.lines[Role::Monitor as usize].live().is_some(), stays, "{id}");
        }
    }

    #[test]
    fn silent_change_of_default_is_noticed() {
        for (tells_default, stays) in [(false, false), (true, true)] {
            let mut c = control(config(VirtualOut::None));
            opening(&mut c, Role::Monitor);
            c.lines[Role::Monitor as usize].state = State::Open(live("old", tells_default));
            c.default_id = |_, _| Some("new".into());
            // Callbacks arrive, the stream has not hung.
            for _ in 0..3 {
                c.lines[Role::Monitor as usize].live().unwrap().vitals.beats.fetch_add(1, Relaxed);
                c.tick();
            }
            assert_eq!(c.lines[Role::Monitor as usize].live().is_some(), stays);
        }
    }

    #[test]
    fn change_of_lead_keeps_the_pause_between_attempts() {
        let absent = DeviceChoice::Id("no such one".into());
        let mut c = control(EngineConfig {
            mic: DeviceChoice::Off,
            monitor: absent.clone(),
            ..config(VirtualOut::None)
        });
        c.last_sound = Some(Instant::now());
        c.lines[Role::Monitor as usize].job = Some(Job { which: choice(&absent).unwrap(), lead: true });
        c.failed(Role::Monitor, Link::Lost(Loss::NotFound));
        c.failed(Role::Monitor, Link::Lost(Loss::NotFound));
        c.reconcile();
        let line = &c.lines[Role::Monitor as usize];
        assert_eq!(line.job.as_ref().map(|j| j.lead), Some(false));
        assert!(line.failures == 2 && matches!(line.state, State::Waiting(_)), "attempts started over");
        assert_eq!(line.link(), Link::Lost(Loss::NotFound));
    }

    #[test]
    fn without_virtual_everything_sleeps_in_silence() {
        let cfg = config(VirtualOut::None);
        assert_eq!(jobs(&cfg, IDLE), (Lead::None, [None; 3]));
        let playing = Facts { active: true, ..IDLE };
        assert_eq!(jobs(&cfg, playing), (Lead::Monitor, [None, Some(true), None]));
        let listening = Facts { active: true, duck_self: true, ..IDLE };
        assert_eq!(jobs(&cfg, listening), (Lead::Monitor, [None, Some(true), Some(false)]));
        assert_eq!(jobs(&cfg, Facts { duck_self: true, ..IDLE }).0, Lead::None);
        // "Hear the mix" by itself keeps no device open.
        assert_eq!(jobs(&cfg, Facts { hear_mix: true, ..IDLE }).0, Lead::None);
    }

    #[test]
    fn virtual_leads_and_monitor_comes_and_goes() {
        let cfg = config(VirtualOut::Device("x".into()));
        assert_eq!(jobs(&cfg, IDLE), (Lead::Virtual, [Some(true), None, Some(false)]));
        let playing = Facts { active: true, ..IDLE };
        assert_eq!(jobs(&cfg, playing), (Lead::Virtual, [Some(true), Some(false), Some(false)]));
        let hearing = Facts { hear_mix: true, ..IDLE };
        assert_eq!(jobs(&cfg, hearing).1[1], Some(false));
    }

    #[test]
    fn nobody_listens_and_it_is_as_without_virtual() {
        let cfg = config(VirtualOut::Device("x".into()));
        let nobody = Facts { listened: false, ..IDLE };
        assert_eq!(jobs(&cfg, nobody), (Lead::None, [None; 3]));
        let playing = Facts { active: true, listened: false, ..IDLE };
        assert_eq!(jobs(&cfg, playing), (Lead::Monitor, [None, Some(true), None]));
        let ducking = Facts { active: true, listened: false, duck_self: true, ..IDLE };
        assert_eq!(jobs(&cfg, ducking), (Lead::Monitor, [None, Some(true), Some(false)]));
        let probing = Facts { active: true, listened: false, listen: true, ..IDLE };
        assert_eq!(jobs(&cfg, probing).1, [None, Some(true), Some(false)]);
        // "Hear the same as others" needs the whole way of the voice.
        let hearing = Facts { listened: false, hear_mix: true, ..IDLE };
        assert_eq!(jobs(&cfg, hearing), (Lead::Virtual, [Some(true), Some(false), Some(false)]));
    }

    #[test]
    fn who_has_left_may_come_back() {
        let mut c = control(config(VirtualOut::None));
        assert!(c.is_listened(), "nobody has said anything yet");
        c.handle(Msg::Listened(Some(false)));
        assert!(!c.is_listened(), "there was nobody to wait for");
        c.handle(Msg::Listened(Some(true)));
        c.handle(Msg::Listened(Some(false)));
        assert!(c.is_listened());
        // Said twice, it is still the same one who left.
        let left = c.left;
        c.handle(Msg::Listened(Some(false)));
        assert_eq!(c.left, left);
        c.left = Instant::now().checked_sub(LISTENER_LINGER);
        assert!(!c.is_listened() && c.left.is_none());
        c.handle(Msg::Listened(None));
        assert!(c.is_listened(), "nobody can tell");
    }

    #[test]
    fn call_begins_while_a_sound_plays() {
        let mut c = control(EngineConfig {
            mic: DeviceChoice::Off,
            ..config(VirtualOut::Device("no such one".into()))
        });
        c.default_id = |_, _| Some("phones".into());
        c.last_sound = Some(Instant::now());
        c.handle(Msg::Listened(Some(false)));
        opening(&mut c, Role::Monitor);
        c.lines[Role::Monitor as usize].state = State::Open(live("phones", true));
        let turn = c.lines[Role::Monitor as usize].turn;
        c.reconcile();
        assert_eq!((c.lead, c.lines[Role::Virtual as usize].link()), (Lead::Monitor, Link::Off));

        c.handle(Msg::Listened(Some(true)));
        c.reconcile();
        assert_eq!(c.lead, Lead::Monitor, "the sound goes on until the virtual output is open");
        let virtual_turn = c.lines[Role::Virtual as usize].turn;
        c.opened(Role::Virtual, virtual_turn, Ok(live("feed", true)));
        c.reconcile();
        let wait = c.deadline().unwrap().saturating_duration_since(Instant::now());
        assert!(c.lead == Lead::Monitor && wait <= HAND_OVER, "open, but it does not ask for sound yet");
        c.lines[Role::Virtual as usize].live().unwrap().vitals.beats.store(STEADY, Relaxed);
        c.reconcile();
        let wait = c.deadline().unwrap().saturating_duration_since(Instant::now());
        assert!(c.lead == Lead::Virtual && wait > HAND_OVER);

        c.handle(Msg::Listened(Some(false)));
        c.left = None;
        c.reconcile();
        assert_eq!((c.lead, c.lines[Role::Virtual as usize].link()), (Lead::Monitor, Link::Off));
        let phones = &c.lines[Role::Monitor as usize];
        assert!(matches!(phones.state, State::Open(_)) && phones.turn == turn, "opened anew");
    }

    /// Linux: the stream runs, but on a device that nobody chose.
    #[test]
    fn stream_on_a_wrong_device_is_closed() {
        let at =
            |which: Which, ids: fn() -> Vec<String>, default: fn(Dir, Option<&Which>) -> Option<String>| {
                let mut c = control(config(VirtualOut::None));
                (c.all_ids, c.default_id) = (ids, default);
                let line = &mut c.lines[Role::Mic as usize];
                line.job = Some(Job { which, lead: false });
                line.state = State::Open(Live { tells_loss: false, ..live("pulseaudio:mic", false) });
                c.tick();
                let line = &c.lines[Role::Mic as usize];
                (line.link(), matches!(line.state, State::Waiting(_)))
            };
        let chosen = || Which::Id("pulseaudio:mic".into());
        let there = || vec!["pulseaudio:hitpad_microphone".into(), "pulseaudio:mic".into()];
        let gone = || vec!["pulseaudio:hitpad_microphone".into()];
        let lost = (Link::Lost(Loss::Unplugged), true);
        assert_eq!(at(chosen(), there, |_, _| None), (Link::Ok, false));
        assert_eq!(at(chosen(), gone, |_, _| None), lost);
        assert_eq!(at(Which::Default, gone, |_, _| None), lost);
        // There is another default: closed without a pause, to be opened there.
        assert_eq!(at(Which::Default, gone, |_, _| Some("pulseaudio:usb".into())), (Link::Starting, false));
        // The server is silent: the stream itself will tell.
        assert_eq!(at(chosen(), Vec::new, |_, _| None), (Link::Ok, false));
    }

    #[test]
    fn someone_else_leads_when_a_device_is_lost() {
        let cfg = config(VirtualOut::Device("x".into()));
        let lost = Facts { active: true, listen: true, virtual_fails: true, ..IDLE };
        assert_eq!(jobs(&cfg, lost), (Lead::Monitor, [Some(true), Some(true), Some(false)]));
        let both = Facts { active: true, listen: true, virtual_fails: true, monitor_fails: true, ..IDLE };
        assert_eq!(jobs(&cfg, both), (Lead::Mic, [Some(true), Some(false), Some(true)]));
        let muted = EngineConfig { mic: DeviceChoice::Off, monitor: DeviceChoice::Off, ..cfg };
        assert_eq!(jobs(&muted, both_lost()).0, Lead::None);
        fn both_lost() -> Facts {
            Facts { active: true, listen: true, virtual_fails: true, monitor_fails: true, ..IDLE }
        }
    }

    #[test]
    fn effect_needs_nothing_in_silence_and_never_the_microphone() {
        let cfg = config(VirtualOut::Microphones(vec!["x".into()]));
        assert_eq!(jobs(&cfg, Facts { hear_mix: true, ..IDLE }), (Lead::None, [None; 3]));
        let playing = Facts { active: true, duck_self: true, ..IDLE };
        assert_eq!(jobs(&cfg, playing), (Lead::Effect, [Some(true), Some(false), None]));
        // The meters in the settings work when nobody listens, too.
        let probing = Facts { active: true, listen: true, ..IDLE };
        assert_eq!(jobs(&cfg, probing).1[2], Some(false));
        let lost = Facts { active: true, duck_self: true, virtual_fails: true, ..IDLE };
        assert_eq!(jobs(&cfg, lost), (Lead::Monitor, [Some(true), Some(true), Some(false)]));
        let none = config(VirtualOut::Microphones(Vec::new()));
        assert_eq!(jobs(&none, Facts { active: true, ..IDLE }).0, Lead::Monitor);
    }
}
