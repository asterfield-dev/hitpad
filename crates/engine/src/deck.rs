//! Поток `kvak-io`: решает, что делает нажатие, читает файлы и уничтожает
//! всё, что отработало в микшере.

use std::collections::VecDeque;
use std::io;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::time::Duration;

use kvak_dsp::ring::{Consumer, Producer, ring};
use kvak_dsp::{RATE, db_to_gain};

use crate::mixer::{CALIBRATE_SECONDS, Cmd, Trash};
use crate::pump::Core;
use crate::shared::{Handoff, Shared};
use crate::voice::{CUT, Feed, Tune};
use crate::wav::Wav;
use crate::{PlayMode, Press, Voice};

/// Очередь голоса: 0,34 с. Меньше опасно, больше незачем.
const QUEUE: usize = 16_384;
/// Сколько читается до запуска: 85 мс, остальное сразу после.
const FIRST: usize = 4096;
/// Как часто дочитывать, пока что-то играет.
const PERIOD: Duration = Duration::from_millis(75);
/// Столько пустых кругов подряд, и можно уснуть до следующего сообщения.
const QUIET_ROUNDS: u32 = 5;

pub enum Msg {
    Press(Box<Voice>, Press),
    Update(Box<Voice>),
    Seek(u32, u64),
    Stop(u32),
    StopAll,
    /// Играть некуда: убрать всё, что не на паузе.
    DropPlaying,
    Calibrate(bool),
    /// Микшер отдал что-то на уничтожение или встал: загляни.
    Nudge,
    Quit,
}

/// Рабочие буферы чтения, общие для всех голосов.
struct Buffers {
    bytes: Vec<u8>,
    pcm: Vec<i16>,
}

/// Файл и очередь, которую из него наполняют.
struct Reader {
    wav: Wav,
    start: u64,
    end: u64,
    looped: bool,
    at: u64,
    /// `None`: всё прочитано или диск подвёл.
    tx: Option<Producer<i16>>,
}

impl Reader {
    /// Открывает новую очередь с места `at`.
    fn feed(&mut self, at: u64) -> Box<Feed> {
        let (tx, rx) = ring(QUEUE * self.wav.channels);
        self.tx = Some(tx);
        self.at = at;
        Box::new(Feed {
            rx,
            channels: self.wav.channels,
            pos: at,
            start: self.start,
            end: self.end,
            looped: self.looped,
            first_pass: true,
        })
    }

    /// Дочитывает не больше `limit` кадров. Возвращает, сколько прочитал.
    fn fill(&mut self, mut limit: usize, buf: &mut Buffers) -> usize {
        let frame = self.wav.channels * 2;
        let mut total = 0;
        while let Some(tx) = &mut self.tx {
            let room = tx.free() / self.wav.channels;
            let n = room.min(limit).min(buf.bytes.len() / frame).min((self.end - self.at) as usize);
            if n > 0 {
                let block = &mut buf.bytes[..n * frame];
                if self.wav.read(self.at, block).is_err() {
                    self.tx = None;
                    break;
                }
                let pcm = &mut buf.pcm[..n * self.wav.channels];
                for (to, s) in pcm.iter_mut().zip(block.as_chunks::<2>().0) {
                    *to = i16::from_le_bytes(*s);
                }
                tx.push_slice(pcm);
                self.at += n as u64;
                limit -= n;
                total += n;
            }
            if self.at == self.end {
                if self.looped && self.start < self.end {
                    self.at = self.start;
                } else {
                    self.tx = None;
                }
            } else if n == 0 {
                break;
            }
            if limit == 0 || n == room {
                break;
            }
        }
        total
    }
}

struct Track {
    key: u32,
    voice: Voice,
    reader: Reader,
    paused: bool,
    stopping: bool,
}

impl Track {
    /// Прослушивание и тот же звук для собеседников живут отдельно: нажатие
    /// одного не трогает другое.
    fn same(&self, v: &Voice) -> bool {
        self.voice.id == v.id && self.voice.route == v.route
    }
}

pub struct Deck {
    shared: Arc<Shared>,
    tracks: Vec<Track>,
    cmds: Producer<Cmd>,
    /// Не поместилось в очередь команд. Порядок сохраняется.
    backlog: VecDeque<Cmd>,
    trash: Consumer<Trash>,
    next_key: u32,
    buf: Buffers,
}

impl Deck {
    pub fn new(shared: Arc<Shared>, cmds: Producer<Cmd>, trash: Consumer<Trash>) -> Self {
        let buf = Buffers { bytes: vec![0; FIRST * 4], pcm: vec![0; FIRST * 2] };
        Self { shared, tracks: Vec::new(), cmds, backlog: VecDeque::new(), trash, next_key: 0, buf }
    }

    // ---- Нажатия ----

    pub fn press(&mut self, v: Voice, press: Press) {
        // Сначала узнать, кто уже доиграл: иначе Toggle «остановит» тишину.
        self.collect();
        let live = self.tracks.iter().rposition(|t| t.same(&v) && !t.stopping);
        match (press, v.mode, live) {
            (Press::Up, PlayMode::Hold, Some(_)) => self.stop_where(None, |t| t.same(&v)),
            (Press::Up, ..) => {}
            (_, PlayMode::Toggle, Some(_)) => self.stop_where(None, |t| t.same(&v)),
            (_, PlayMode::Pause, Some(at)) => self.toggle_pause(at),
            (_, PlayMode::Hold, Some(at)) if self.tracks[at].paused => self.toggle_pause(at),
            // Автоповтор клавиатуры.
            (_, PlayMode::Hold, Some(_)) => {}
            (_, PlayMode::Restart, Some(_)) => self.start(v, true),
            _ => self.start(v, false),
        }
    }

    fn start(&mut self, voice: Voice, restart: bool) {
        let Ok((mut reader, tune)) = open(&voice) else { return };
        let feed = reader.feed(reader.start);
        reader.fill(FIRST, &mut self.buf);
        // Прежний затихает в том же блоке, в котором начинается новый.
        if restart {
            self.stop_where(Some(CUT), |t| t.same(&voice));
        }
        let key = self.next_key;
        self.next_key = key.wrapping_add(1);
        if voice.solo {
            self.stop_where(None, |_| true);
        }
        self.send(Cmd::Start { key, id: voice.id, feed, tune });
        self.tracks.push(Track { key, voice, reader, paused: false, stopping: false });
    }

    fn toggle_pause(&mut self, at: usize) {
        let t = &mut self.tracks[at];
        t.paused = !t.paused;
        let (key, solo) = (t.key, t.voice.solo);
        if t.paused {
            return self.send(Cmd::Pause(key));
        }
        if solo {
            self.stop_where(None, |t| t.key != key);
        }
        self.send(Cmd::Resume(key));
    }

    /// Останавливает звук и у себя, и у собеседников.
    pub fn stop(&mut self, id: u32) {
        self.stop_where(None, |t| t.voice.id == id);
    }

    pub fn stop_all(&mut self) {
        self.stop_where(None, |_| true);
    }

    fn stop_where(&mut self, fade: Option<u32>, pick: impl Fn(&Track) -> bool) {
        for at in 0..self.tracks.len() {
            let t = &mut self.tracks[at];
            if !t.stopping && pick(t) {
                t.stopping = true;
                let key = t.key;
                self.send(Cmd::Stop { key, fade });
            }
        }
    }

    // ---- Изменения на ходу ----

    pub fn update(&mut self, v: Voice) {
        self.collect();
        for at in 0..self.tracks.len() {
            let t = &mut self.tracks[at];
            if !t.same(&v) || t.stopping {
                continue;
            }
            let old = std::mem::replace(&mut t.voice, v.clone());
            let key = t.key;
            self.send(Cmd::Tune { key, tune: tune(&v) });
            if (old.start, old.end, old.looped) != (v.start, v.end, v.looped) {
                self.reshape(at, &v);
            }
        }
    }

    /// Новые границы или повтор: очередь начинается заново с текущего места.
    fn reshape(&mut self, at: usize, v: &Voice) {
        let t = &mut self.tracks[at];
        let now = self.shared.frame_of(t.key).unwrap_or(t.reader.start);
        (t.reader.start, t.reader.end) = bounds(v, t.reader.wav.frames);
        t.reader.looped = v.looped;
        let mut to = now.clamp(t.reader.start, t.reader.end);
        if to == t.reader.end && v.looped {
            to = t.reader.start;
        }
        self.jump(at, to, to == now);
    }

    pub fn seek(&mut self, id: u32, frame: u64) {
        self.collect();
        if let Some(at) = self.tracks.iter().rposition(|t| t.voice.id == id && !t.stopping) {
            let r = &self.tracks[at].reader;
            let last = if r.looped { r.end.saturating_sub(1).max(r.start) } else { r.end };
            let to = frame.clamp(r.start, last);
            self.jump(at, to, false);
        }
    }

    fn jump(&mut self, at: usize, to: u64, align: bool) {
        let t = &mut self.tracks[at];
        let feed = t.reader.feed(to);
        t.reader.fill(FIRST, &mut self.buf);
        let key = t.key;
        self.send(Cmd::Swap { key, feed, align });
    }

    pub fn calibrate(&mut self, on: bool) {
        if on {
            self.shared.voice_lufs.set(f32::NAN);
        }
        let meter = on.then(|| Box::new(kvak_dsp::loudness::Meter::new(1, CALIBRATE_SECONDS)));
        self.send(Cmd::Meter(meter));
    }

    // ---- Обслуживание ----

    fn send(&mut self, cmd: Cmd) {
        self.backlog.push_back(cmd);
        self.flush();
    }

    fn flush(&mut self) {
        while let Some(cmd) = self.backlog.pop_front() {
            if let Err(cmd) = self.cmds.push(cmd) {
                self.backlog.push_front(cmd);
                break;
            }
        }
    }

    /// Уничтожает отработавшее. Возвращает, нашлось ли что-нибудь.
    fn collect(&mut self) -> bool {
        let mut found = false;
        while let Some(item) = self.trash.pop() {
            found = true;
            match item {
                Trash::Voice { key, .. } => self.tracks.retain(|t| t.key != key),
                Trash::Meter(m) => {
                    let l = m.finish();
                    self.shared.voice_lufs.set(if l.is_silence() { f32::NAN } else { l.lufs });
                }
                Trash::Feed(_) | Trash::Mic(_) | Trash::Monitor(_) => {}
            }
        }
        found
    }

    /// Один круг: убрать, дослать, дочитать. Возвращает, было ли дело.
    pub fn service(&mut self) -> bool {
        let mut busy = self.collect();
        self.flush();
        for t in &mut self.tracks {
            busy |= t.reader.fill(usize::MAX, &mut self.buf) > 0;
        }
        busy || !self.backlog.is_empty() || self.tracks.iter().any(|t| !t.paused)
    }

    fn handle(&mut self, msg: Msg) {
        match msg {
            Msg::Press(v, p) => self.press(*v, p),
            Msg::Update(v) => self.update(*v),
            Msg::Seek(id, frame) => self.seek(id, frame),
            Msg::Stop(id) => self.stop(id),
            Msg::StopAll => self.stop_all(),
            Msg::DropPlaying => self.stop_where(Some(CUT), |t| !t.paused),
            Msg::Calibrate(on) => self.calibrate(on),
            Msg::Nudge | Msg::Quit => {}
        }
    }

    /// Тело потока.
    pub fn run(mut self, inbox: Receiver<Msg>, core: Arc<Handoff<Core>>) {
        let mut quiet = 0;
        loop {
            let msg = if quiet < QUIET_ROUNDS {
                inbox.recv_timeout(PERIOD)
            } else {
                inbox.recv().map_err(|_| RecvTimeoutError::Disconnected)
            };
            match msg {
                Ok(Msg::Quit) | Err(RecvTimeoutError::Disconnected) => return,
                Ok(msg) => {
                    quiet = 0;
                    self.handle(msg);
                }
                Err(RecvTimeoutError::Timeout) => quiet += 1,
            }
            if !self.shared.has_lead() {
                core.try_with(Core::idle);
            }
            if self.service() {
                quiet = 0;
            }
        }
    }
}

fn bounds(v: &Voice, frames: u64) -> (u64, u64) {
    let end = v.end.min(frames);
    (v.start.min(end), end)
}

fn tune(v: &Voice) -> Tune {
    let gain = if v.gain_db.is_finite() { db_to_gain(v.gain_db.clamp(-100.0, 40.0)) } else { 1.0 };
    Tune { gain, fade_in: v.fade_in, fade_out: v.fade_out, route: v.route }
}

fn open(v: &Voice) -> io::Result<(Reader, Tune)> {
    let wav = Wav::open(&v.path)?;
    let (start, end) = bounds(v, wav.frames);
    if start == end {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "nothing to play"));
    }
    Ok((Reader { wav, start, end, looped: v.looped, at: start, tx: None }, tune(v)))
}

const _: () = assert!(QUEUE > RATE as usize * 3 / 10);
