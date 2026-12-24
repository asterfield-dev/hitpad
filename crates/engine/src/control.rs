//! Поток `kvak-control`: какие устройства открыты, кто ведёт, что делать,
//! когда устройство пропало.
//!
//! Правила «когда что открыто» целиком лежат в [`plan`], остальное приводит
//! действительность к плану. Открытие может длиться секунды (Bluetooth,
//! запрос разрешения), поэтому идёт в отдельном потоке.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering::*};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender};
use std::time::{Duration, Instant};

use kvak_dsp::RATE;
use kvak_dsp::bridge::bridge;
use kvak_dsp::ring::Producer;

use crate::deck;
use crate::devices::{self, Dir, Found, MicAccess, OpenError, OutFn, Stream, Trouble, Which};
use crate::effect;
use crate::pump::{Core, MicPump, Patch, Pump};
use crate::shared::{Handoff, Lead, Shared};
use crate::{DeviceChoice, EngineConfig, Health, Link, Loss, VirtualOut};

/// Сколько держать устройства открытыми после последнего звука.
const LINGER: Duration = Duration::from_secs(30);
const TICK: Duration = Duration::from_secs(1);
const RETRY: [Duration; 4] =
    [Duration::from_millis(500), Duration::from_secs(1), Duration::from_secs(2), Duration::from_secs(5)];
/// Столько голос ждёт, пока найдётся, куда играть.
const GIVE_UP: Duration = Duration::from_secs(3);

pub enum Msg {
    Configure(Box<EngineConfig>),
    /// Нажали на звук: устройства понадобятся прямо сейчас.
    Wake,
    /// Поменялось что-то, от чего зависит план.
    Poke,
    Probe(bool),
    Calibrate(bool),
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
/// В этом порядке открываем: сначала то, без чего звука нет.
const ROLES: [Role; 3] = [Role::Virtual, Role::Monitor, Role::Mic];

/// Признаки жизни потока. Пишет колбэк, раз в секунду смотрит `kvak-control`.
#[derive(Default)]
struct Vitals {
    beats: AtomicU32,
    /// Блоки, в которых было хоть что-то, кроме ровного нуля.
    loud: AtomicU32,
}

/// Открытое устройство.
pub struct Live {
    /// `None` только в тестах.
    _stream: Option<Open>,
    id: String,
    /// О смене устройства по умолчанию система скажет сама.
    tells_default: bool,
    /// Блок в миллисекундах: от него зависит запас в мостах.
    block_ms: f32,
    patch: Option<Patch>,
    vitals: Arc<Vitals>,
    seen: [u32; 2],
    /// Сколько секунд подряд нет колбэков или нет ненулевых отсчётов.
    stuck: u32,
    zeros: u32,
}

/// What stops when it is dropped.
enum Open {
    Device(#[allow(dead_code)] Stream),
    Effect(#[allow(dead_code)] effect::Stream),
}

/// Какое устройство нужно и будет ли оно вести.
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
    /// Номер попытки открыть: ответы на старые попытки не нужны.
    turn: u32,
    /// Сколько неудач подряд.
    failures: usize,
    /// Почему сейчас не всё хорошо.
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

/// От чего зависит план.
struct Facts {
    /// Звучит, звучало недавно, открыты настройки или идёт калибровка.
    active: bool,
    /// Микрофон нужен и без собеседников: калибровка или индикаторы в
    /// настройках.
    listen: bool,
    /// Звуки приглушаются и в своих наушниках.
    duck_self: bool,
    hear_mix: bool,
    virtual_fails: bool,
    monitor_fails: bool,
}

/// Кто ведёт и что должно быть открыто, в порядке [`ROLES`].
fn plan(cfg: &EngineConfig, f: &Facts) -> (Lead, [Option<Job>; 3]) {
    let effect = matches!(cfg.virtual_out, VirtualOut::Microphones(_));
    // The effect leaves the voice alone, so in silence there is nothing to play into it.
    let virt = virtual_which(&cfg.virtual_out).filter(|_| !effect || f.active);
    let has_virtual = virt.is_some() && !f.virtual_fails;
    // On the way of the voice to the others stand we, and not the effect.
    let carries_voice = has_virtual && !effect;
    // Свой голос в наушниках нужен и в тишине между звуками.
    let monitor = choice(&cfg.monitor).filter(|_| f.active || (carries_voice && f.hear_mix));
    // Лишний раз микрофон не трогаем: Bluetooth-гарнитура перешла бы в режим
    // разговора и испортила звук.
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
    // Виртуальный выход всегда готов вести, даже пока его заменяют.
    let virt = virt.map(|which| Job { which, lead: true });
    (lead, [virt, job(monitor, Lead::Monitor), job(mic, Lead::Mic)])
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
    default_id: fn(Dir, Option<&Which>) -> Option<String>,
    probe: bool,
    calibrate: bool,
    last_sound: Option<Instant>,
    /// С какого момента голоса есть, а играть некуда.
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
            default_id: devices::default_id,
            probe: false,
            calibrate: false,
            last_sound: None,
            mute_since: None,
            next_tick: Instant::now(),
            ticks: 0,
        }
    }

    /// Тело потока.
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

    /// Когда проснуться самим. `None`: только по сообщению.
    fn deadline(&self) -> Option<Instant> {
        let awake = self.last_sound.is_some()
            || self.shared.sounding.load(Relaxed) > 0
            || self.lines.iter().any(|l| matches!(l.state, State::Open(_)));
        let retry =
            self.lines.iter().filter_map(|l| if let State::Waiting(t) = l.state { Some(t) } else { None });
        retry.chain(awake.then_some(self.next_tick)).min()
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

    /// Ждать следующей попытки незачем: что-то изменилось.
    fn hurry(&mut self) {
        for line in &mut self.lines {
            if let State::Waiting(at) = &mut line.state {
                *at = Instant::now();
            }
        }
    }

    // ---- Открыть и закрыть ----

    fn reconcile(&mut self) {
        let active = self.is_active();
        let fails = |role: Role| self.lines[role as usize].failures > 0;
        let mix = self.shared.mix.load();
        let facts = Facts {
            active,
            listen: self.probe || self.calibrate,
            duck_self: mix.duck_monitor && mix.duck.enabled,
            hear_mix: mix.hear_mix,
            virtual_fails: fails(Role::Virtual),
            monitor_fails: fails(Role::Monitor),
        };
        let (lead, jobs) = plan(&self.cfg, &facts);
        for (role, job) in ROLES.into_iter().zip(jobs) {
            let line = &self.lines[role as usize];
            if line.job == job {
                continue;
            }
            // Сменилась только роль: неудачи того же устройства в силе, иначе
            // пауза между попытками никогда не вырастет.
            let same = line.job.as_ref().zip(job.as_ref()).is_some_and(|(a, b)| a.which == b.which);
            if !(same && matches!(line.state, State::Waiting(_))) {
                self.close(role);
            }
            let line = &mut self.lines[role as usize];
            line.job = job;
            if !same {
                (line.failures, line.trouble) = (0, None);
            }
        }
        self.set_lead(lead);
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

    fn set_lead(&mut self, lead: Lead) {
        if self.lead == lead {
            return;
        }
        self.lead = lead;
        self.shared.lead.store(lead as u8, Release);
        if lead == Lead::None {
            self.shared.quiet_levels();
            // Команды теперь выполняет `kvak-io`.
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
        let spawned = std::thread::Builder::new().name("kvak-open".into()).spawn(move || opener.run());
        if spawned.is_err() {
            self.failed(role, Link::Lost(Loss::Other("cannot start a thread".into())));
        }
    }

    fn opened(&mut self, role: Role, turn: u32, result: Result<Live, OpenError>) {
        if self.lines[role as usize].turn != turn {
            return; // Пока открывали, передумали.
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
                // Пока открывали, устройство по умолчанию могло смениться.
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
        // Запоздалые сообщения этого потока больше не нужны.
        line.turn += 1;
        let was_open = matches!(line.state, State::Open(_));
        // Здесь поток останавливается, и только потом меняются соединения.
        line.state = State::Closed;
        if was_open && line.job.as_ref().is_some_and(|j| !j.lead) {
            match role {
                Role::Mic => self.patch(Patch::Mic(None)),
                Role::Monitor => self.patch(Patch::Monitor(None)),
                Role::Virtual => {}
            }
        }
    }

    fn patch(&mut self, patch: Patch) {
        let _ = self.patches.push(patch);
        if !self.shared.has_lead() {
            self.core.try_with(Core::idle);
        }
        let _ = self.deck.send(deck::Msg::Nudge);
    }

    /// Новым голосам стоит подождать наушников, если те вот-вот откроются.
    /// Когда откроются, об этом скажет их колбэк.
    fn gate_monitor(&self) {
        let line = &self.lines[Role::Monitor as usize];
        if !matches!(line.state, State::Open(_)) {
            let hopeless = self.cfg.monitor == DeviceChoice::Off || line.failures > 0;
            self.shared.monitor_ready.store(hopeless, Relaxed);
        }
    }

    // ---- Раз в секунду ----

    fn tick(&mut self) {
        self.ticks += 1;
        for role in ROLES {
            self.check(role);
        }
        if self.ticks.is_multiple_of(3) {
            self.follow_defaults(false);
        }
        self.drop_unheard();
    }

    fn check(&mut self, role: Role) {
        let Some(live) = self.lines[role as usize].live() else { return };
        let now = [live.vitals.beats.load(Relaxed), live.vitals.loud.load(Relaxed)];
        live.stuck = if now[0] == live.seen[0] { live.stuck + 1 } else { 0 };
        live.zeros = if now[1] == live.seen[1] { live.zeros + 1 } else { 0 };
        live.seen = now;
        let (stuck, zeros) = (live.stuck, live.zeros);
        // Бывает после сна компьютера: поток открыт, а колбэков нет.
        if stuck >= 3 {
            self.close(role);
            return self.failed(role, Link::Lost(Loss::NotResponding));
        }
        if role == Role::Mic {
            self.check_access(zeros);
        }
    }

    /// Без разрешения macOS отдаёт ровные нули и не сообщает об ошибке.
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
            // Разрешение дали, но открытый до этого поток может так и молчать.
            if was.is_some() && line.trouble.is_none() {
                self.close(Role::Mic);
            }
        }
    }

    /// `all`: проверить и те потоки, о которых система предупреждает сама.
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

    /// Звук, который некуда играть, не должен внезапно заиграть через минуту.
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

/// Всё, что нужно, чтобы открыть одно устройство в своём потоке.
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
        let (id, tells_default) = (found.id.clone(), found.tells_default);
        let block_ms = found.block as f32 * 1000.0 / found.rate as f32;
        let vitals = Arc::new(Vitals::default());
        let (stream, patch) = match (self.role, self.job.lead) {
            (Role::Mic, true) => self.lead_mic(found, vitals.clone())?,
            (Role::Mic, false) => self.follow_mic(found, block_ms, vitals.clone())?,
            (Role::Monitor, false) => self.follow_monitor(found, vitals.clone())?,
            _ => self.lead_output(found, vitals.clone())?,
        };
        Ok(Live {
            _stream: Some(Open::Device(stream)),
            id,
            tells_default,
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

    fn lead_output(&self, found: Found, vitals: Arc<Vitals>) -> Result<(Stream, Option<Patch>), OpenError> {
        let lead = if self.role == Role::Virtual { Lead::Virtual } else { Lead::Monitor };
        let callback = self.leading(lead, found.rate, vitals);
        Ok((found.open_out(callback, self.trouble())?, None))
    }

    fn leading(&self, lead: Lead, rate: u32, vitals: Arc<Vitals>) -> OutFn {
        let mut pump = Pump::new(self.core.clone(), self.shared.clone(), lead, rate);
        Box::new(move |out, later| {
            vitals.beats.fetch_add(1, Relaxed);
            pump.fill(out, later);
        })
    }

    fn follow_monitor(
        &self,
        found: Found,
        vitals: Arc<Vitals>,
    ) -> Result<(Stream, Option<Patch>), OpenError> {
        let (tx, mut rx) = bridge(2, RATE, found.rate, reserve(self.lead_block));
        let shared = self.shared.clone();
        let callback = move |out: &mut [f32], later: usize| {
            vitals.beats.fetch_add(1, Relaxed);
            if rx.pull(out, later) {
                shared.monitor_ready.store(true, Relaxed);
            }
            shared.gaps[1].store(rx.underruns(), Relaxed);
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

/// Запас моста: блок писателя целиком и немного на дрожание планировщика.
fn reserve(block_ms: f32) -> f32 {
    block_ms * 1.25 + 2.0
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc::channel;

    use kvak_dsp::ring::ring;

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
        duck_self: false,
        hear_mix: false,
        virtual_fails: false,
        monitor_fails: false,
    };

    /// Поток управления без самого потока и без открытых устройств.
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
        c.default_id = |_, _| Some("новое".into());
        for (id, stays) in [("старое", false), ("новое", true)] {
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
            c.lines[Role::Monitor as usize].state = State::Open(live("старое", tells_default));
            c.default_id = |_, _| Some("новое".into());
            // Колбэки идут, поток не завис.
            for _ in 0..3 {
                c.lines[Role::Monitor as usize].live().unwrap().vitals.beats.fetch_add(1, Relaxed);
                c.tick();
            }
            assert_eq!(c.lines[Role::Monitor as usize].live().is_some(), stays);
        }
    }

    #[test]
    fn change_of_lead_keeps_the_pause_between_attempts() {
        let absent = DeviceChoice::Id("нет такого".into());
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
        assert!(line.failures == 2 && matches!(line.state, State::Waiting(_)), "попытки начались заново");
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
        // «Слышать микс» само по себе устройства не держит.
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
