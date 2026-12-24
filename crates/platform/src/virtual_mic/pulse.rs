// SPDX-License-Identifier: Apache-2.0
//! A connection to PulseAudio or pipewire-pulse for one question: who records from the virtual
//! microphone. It speaks the native protocol. `pactl subscribe` would tell the same, but as a
//! process beside hitpad for all its life, with 2 MB of its own.
//!
//! A message is a header of 20 bytes and a list of values, each with its type in the first byte.
//! The protocol is described only by the sources of PulseAudio: `pulsecore/protocol-native.c`,
//! `pulsecore/tagstruct.c`.

use super::pactl::{SINK, SOURCE};
use std::env;
use std::io::{self, ErrorKind, Read, Write};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::time::Duration;

/// What we ask to be spoken to in. From 19 on it is told whether a recording is paused, from 22
/// on there is more than we need.
const VERSION: u32 = 19;
const ERROR: u32 = 0;
const REPLY: u32 = 2;
const AUTH: u32 = 8;
const SET_CLIENT_NAME: u32 = 9;
const GET_SOURCE_INFO: u32 = 23;
const GET_SOURCE_OUTPUT_INFO_LIST: u32 = 32;
const SUBSCRIBE: u32 = 35;
const EVENT: u32 = 66;

const NO_SUCH_ENTITY: u32 = 5;
/// The state of a source from which somebody takes sound, and of one that is asleep.
const RUNNING: u32 = 0;
const SUSPENDED: u32 = 2;
/// "None" where an index is expected.
const NO_INDEX: u32 = u32::MAX;
/// Sources and those who record from them.
const EVENTS: u32 = 0x2 | 0x8;
const COOKIE: usize = 256;
/// A server that is well answers in a millisecond.
const PATIENCE: Duration = Duration::from_secs(2);
/// While the virtual microphone is awake PipeWire does not tell of the programs that it leaves
/// out of the list, so we look by ourselves.
const GLANCE: Duration = Duration::from_secs(10);

pub struct Server {
    socket: UnixStream,
    message: Vec<u8>,
    requests: u32,
    /// The number of the virtual microphone, as of the last look, and whether it was awake.
    microphone: u32,
    awake: bool,
    /// Somebody came or left since then.
    changed: bool,
}

struct Source {
    index: u32,
    /// Which one made it.
    module: u32,
    state: u32,
}

impl Server {
    pub fn connect() -> io::Result<Self> {
        let path = socket_path().ok_or(ErrorKind::NotFound)?;
        Self::greet(UnixStream::connect(path)?)
    }

    fn greet(socket: UnixStream) -> io::Result<Self> {
        socket.set_write_timeout(Some(PATIENCE))?;
        let mut server = Self {
            socket,
            message: Vec::new(),
            requests: 0,
            microphone: NO_INDEX,
            awake: false,
            changed: false,
        };
        let mut hello = number(VERSION);
        hello.push(b'x');
        hello.extend((COOKIE as u32).to_be_bytes());
        hello.extend(cookie());
        server.ask(AUTH, &hello)?;
        // A list of one property. The length of its value goes ahead of it, twice.
        let (name, length) = (b"hitpad\0", b"hitpad\0".len() as u32);
        let name = [&b"Ptapplication.name\0"[..], &number(length), b"x", &length.to_be_bytes(), name, b"N"];
        server.ask(SET_CLIENT_NAME, &name.concat())?;
        Ok(server)
    }

    /// From now on [`Server::wait`] works.
    pub fn subscribe(&mut self) -> io::Result<()> {
        self.ask(SUBSCRIBE, &number(EVENTS)).map(drop)
    }

    /// Sleeps until the answer of [`Server::readers`] may be another one.
    pub fn wait(&mut self) -> io::Result<()> {
        self.socket.set_read_timeout(self.awake.then_some(GLANCE))?;
        while !self.changed {
            match self.receive() {
                Err(error) if error.kind() == ErrorKind::WouldBlock => break,
                other => other?,
            };
        }
        self.changed = false;
        Ok(())
    }

    /// The names of those who hear what hitpad plays, as far as they are known. `None`: there is
    /// no virtual microphone.
    pub fn readers(&mut self) -> io::Result<Option<Vec<Option<String>>>> {
        let Some(microphone) = self.source(SOURCE)? else { return Ok(None) };
        (self.microphone, self.awake) = (microphone.index, microphone.state != SUSPENDED);
        // OBS can record what goes to an output, and it offers ours.
        let feed = self.source(&format!("{SINK}.monitor"))?.map_or(NO_INDEX, |feed| feed.index);
        self.ask(GET_SOURCE_OUTPUT_INFO_LIST, &[])?;
        let all = recordings(self.answer()).ok_or(ErrorKind::InvalidData)?;
        let ours = |r: &Recording| {
            // The microphone itself stands on the output of hitpad.
            r.source == microphone.index || r.source == feed && r.module != microphone.module
        };
        let me = std::process::id().to_string();
        let heard = all.iter().filter(|r| ours(r) && r.is_listener(&me));
        let mut heard: Vec<_> = heard.map(Recording::program).collect();
        // PipeWire does not list programs that speak JACK and whatever is linked by hand.
        if microphone.state == RUNNING && all.iter().all(|r| r.source != microphone.index) {
            heard.push(None);
        }
        Ok(Some(heard))
    }

    fn source(&mut self, name: &str) -> io::Result<Option<Source>> {
        let mut wanted = number(NO_INDEX);
        wanted.push(b't');
        wanted.extend(name.as_bytes());
        wanted.push(0);
        if !self.ask(GET_SOURCE_INFO, &wanted)? {
            return Ok(None);
        }
        // Index, name, description, format, channels, module, volume, whether it is muted, whose
        // monitor it is by number and name, latency, driver, flags, properties, latency that was
        // asked for, base volume, state and more.
        match Values(self.answer()).take::<17>() {
            Some([Value::Number(index), _, _, _, _, Value::Number(module), .., Value::Number(state)]) => {
                Ok(Some(Source { index, module, state }))
            }
            _ => Err(ErrorKind::InvalidData.into()),
        }
    }

    /// Sends a request and waits for the reply. False: there is no such thing.
    fn ask(&mut self, command: u32, arguments: &[u8]) -> io::Result<bool> {
        self.requests += 1;
        let mut message = Vec::with_capacity(HEADER + ANSWER + arguments.len());
        message.extend((ANSWER as u32 + arguments.len() as u32).to_be_bytes());
        // Not a piece of sound.
        message.extend(NO_INDEX.to_be_bytes());
        message.extend([0; 12]);
        message.extend(number(command));
        message.extend(number(self.requests));
        message.extend(arguments);
        self.socket.set_read_timeout(Some(PATIENCE))?;
        self.socket.write_all(&message)?;
        loop {
            match self.receive()? {
                (REPLY, tag) if tag == self.requests => return Ok(true),
                (ERROR, tag) if tag == self.requests => {
                    return match Values(self.answer()).next() {
                        Some(Value::Number(NO_SUCH_ENTITY)) => Ok(false),
                        _ => Err(ErrorKind::Other.into()),
                    };
                }
                _ => {}
            }
        }
    }

    /// The next message: what it is and to which request it belongs. `WouldBlock`: none has come
    /// in time.
    fn receive(&mut self) -> io::Result<(u32, u32)> {
        let mut header = [0; HEADER];
        let begun = self.socket.read(&mut header)?;
        if begun == 0 {
            return Err(ErrorKind::UnexpectedEof.into());
        }
        // Half a message is lost with its other half: that is another error.
        let torn = |_| io::Error::from(ErrorKind::InvalidData);
        self.socket.read_exact(&mut header[begun..]).map_err(torn)?;
        let length = u32::from_be_bytes([header[0], header[1], header[2], header[3]]);
        if length > LONGEST {
            return Err(ErrorKind::InvalidData.into());
        }
        self.message.resize(length as usize, 0);
        self.socket.read_exact(&mut self.message).map_err(torn)?;
        let mut values = Values(&self.message);
        let Some([Value::Number(command), Value::Number(tag)]) = values.take() else {
            return Err(ErrorKind::InvalidData.into());
        };
        if command == EVENT
            && let Some([Value::Number(event), Value::Number(index)]) = values.take()
        {
            let (what, change) = (event & 0xf, event & 0x30);
            // Another source only changes its volume or state.
            self.changed |= what == 3 || change != 0x10 || index == self.microphone;
        }
        Ok((command, tag))
    }

    /// What stands in a reply after its head.
    fn answer(&self) -> &[u8] {
        self.message.get(ANSWER..).unwrap_or_default()
    }
}

const HEADER: usize = 20;
/// The command and the number of the request.
const ANSWER: usize = 10;
/// Hundreds of programs that record do not need more.
const LONGEST: u32 = 1 << 24;

fn number(value: u32) -> Vec<u8> {
    let mut bytes = vec![b'L'];
    bytes.extend(value.to_be_bytes());
    bytes
}

/// The same places in which cpal looks: the voice goes to the server that it finds.
fn socket_path() -> Option<PathBuf> {
    if let Some(server) = env::var("PULSE_SERVER").ok().filter(|server| !server.is_empty()) {
        let path = server.strip_prefix("unix:").unwrap_or(&server);
        return path.starts_with('/').then(|| path.into());
    }
    match env::var_os("PULSE_RUNTIME_PATH") {
        Some(dir) => Some(PathBuf::from(dir).join("native")),
        None => Some(PathBuf::from(env::var_os("XDG_RUNTIME_DIR")?).join("pulse/native")),
    }
}

/// PipeWire does not look at it. PulseAudio mostly lets the same user in without it, but not
/// every time.
fn cookie() -> Vec<u8> {
    let given = env::var_os("PULSE_COOKIE").map(PathBuf::from);
    let config = env::var_os("XDG_CONFIG_HOME").map(|dir| PathBuf::from(dir).join("pulse/cookie"));
    let home = env::home_dir();
    let home = [".config/pulse/cookie", ".pulse-cookie"].map(|file| Some(home.as_ref()?.join(file)));
    let mut files = [given, config].into_iter().chain(home).flatten();
    let cookie = files.find_map(|file| std::fs::read(file).ok().filter(|cookie| cookie.len() == COOKIE));
    cookie.unwrap_or_else(|| vec![0; COOKIE])
}

// ---- Values ----

#[derive(Clone, Copy, Debug, PartialEq)]
enum Value<'a> {
    Number(u32),
    Flag(bool),
    Text(&'a [u8]),
    Properties(&'a [u8]),
    /// Of no use to us: a format, a volume, a time.
    Other,
}

/// What is left to read of a message.
struct Values<'a>(&'a [u8]);

impl<'a> Values<'a> {
    /// `None`: the message has ended, or this is something we do not know.
    fn next(&mut self) -> Option<Value<'a>> {
        Some(match self.bytes(1)?[0] {
            b'L' => Value::Number(self.number()?),
            b'1' => Value::Flag(true),
            b'0' => Value::Flag(false),
            b't' => Value::Text(self.text()?),
            b'N' => Value::Text(&[]),
            b'P' => {
                let all = self.0;
                while self.property()?.is_some() {}
                Value::Properties(all)
            }
            other => {
                let length = match other {
                    b'B' => 1,
                    b'V' => 4,
                    // The format of samples: its kind, the channels, the rate.
                    b'a' => 6,
                    b'U' | b'R' | b'r' | b'T' => 8,
                    b'm' => self.bytes(1)?[0] as usize,
                    b'v' => self.bytes(1)?[0] as usize * 4,
                    b'x' => self.number()? as usize,
                    _ => return None,
                };
                self.bytes(length)?;
                Value::Other
            }
        })
    }

    fn take<const N: usize>(&mut self) -> Option<[Value<'a>; N]> {
        let mut values = [Value::Other; N];
        for value in &mut values {
            *value = self.next()?;
        }
        Some(values)
    }

    fn bytes(&mut self, length: usize) -> Option<&'a [u8]> {
        let (taken, rest) = self.0.split_at_checked(length)?;
        self.0 = rest;
        Some(taken)
    }

    fn number(&mut self) -> Option<u32> {
        Some(u32::from_be_bytes(self.bytes(4)?.try_into().ok()?))
    }

    /// Up to a zero, and without it.
    fn text(&mut self) -> Option<&'a [u8]> {
        let length = self.0.iter().position(|&byte| byte == 0)?;
        let text = self.bytes(length)?;
        self.bytes(1)?;
        Some(text)
    }

    /// The next pair in a list of properties. `Some(None)`: the list has ended.
    fn property(&mut self) -> Option<Option<(&'a [u8], &'a [u8])>> {
        if self.bytes(1)? == b"N" {
            return Some(None);
        }
        let key = self.text()?;
        // The length comes twice: as a number and as a part of the bytes.
        self.bytes(1 + 4 + 1)?;
        let length = self.number()? as usize;
        Some(Some((key, self.bytes(length)?)))
    }
}

/// Somebody who records.
struct Recording<'a> {
    module: u32,
    source: u32,
    paused: bool,
    resampler: &'a [u8],
    properties: &'a [u8],
}

/// `None`: the server speaks in another way than we understand.
fn recordings(message: &[u8]) -> Option<Vec<Recording<'_>>> {
    let (mut values, mut all) = (Values(message), Vec::new());
    while !values.0.is_empty() {
        // Index, name, module, client, source, format, channels, two latencies, resampler, driver,
        // properties, whether it is paused.
        let [
            _,
            _,
            Value::Number(module),
            _,
            Value::Number(source),
            _,
            _,
            _,
            _,
            Value::Text(resampler),
            _,
            Value::Properties(properties),
            Value::Flag(paused),
        ] = values.take()?
        else {
            return None;
        };
        all.push(Recording { module, source, paused, resampler, properties });
    }
    Some(all)
}

impl Recording<'_> {
    fn property(&self, name: &str) -> Option<String> {
        let mut list = Values(self.properties);
        while let Some(Some((key, value))) = list.property() {
            if key == name.as_bytes() {
                let text = String::from_utf8_lossy(value.strip_suffix(b"\0").unwrap_or(value));
                return Some(text.into_owned()).filter(|text| !text.is_empty());
            }
        }
        None
    }

    fn is_listener(&self, me: &str) -> bool {
        // Level meters in the sound settings: they are open on every device.
        let is_meter =
            self.resampler == b"peaks" || self.property("media.name").as_deref() == Some("Peak detect");
        !self.paused && !is_meter && self.property("application.process.id").as_deref() != Some(me)
    }

    fn program(&self) -> Option<String> {
        let binary = self.property("application.process.binary");
        // Discord and Zoom call themselves "WEBRTC VoiceEngine" and "ZOOM VoiceEngine".
        match self.property("application.name") {
            Some(name) if !name.ends_with("VoiceEngine") || binary.is_none() => {
                Some(name.strip_suffix(" input").unwrap_or(&name).to_owned())
            }
            _ => binary,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(text: &str) -> Vec<u8> {
        [b"t".as_slice(), text.as_bytes(), b"\0"].concat()
    }

    fn recording(module: u32, source: u32, paused: bool, resampler: &str, list: &[(&str, &str)]) -> Vec<u8> {
        let mut all = [number(7), text("stream"), number(module), number(NO_INDEX), number(source)].concat();
        // `f32`, two channels, 48 kHz, left and right.
        all.extend(b"a\x05\x02\0\0\xbb\x80m\x02\x01\x02");
        all.extend([b'U', 0, 0, 0, 0, 0, 0, 0, 9].repeat(2));
        all.extend(text(resampler));
        all.extend(b"NP");
        for (key, value) in list {
            let length = value.len() as u32 + 1;
            all.extend(text(key));
            all.extend(number(length));
            all.push(b'x');
            all.extend(length.to_be_bytes());
            all.extend(value.as_bytes());
            all.push(0);
        }
        all.extend([b'N', if paused { b'1' } else { b'0' }]);
        all
    }

    #[test]
    fn who_records_and_under_what_name() {
        let discord = [
            ("application.name", "WEBRTC VoiceEngine"),
            ("application.process.binary", "Discord"),
            ("application.process.id", "10"),
        ];
        let list = [
            recording(NO_INDEX, 57, false, "copy", &discord),
            recording(NO_INDEX, 57, false, "copy", &[("application.name", "Google Chrome input")]),
            recording(3, 55, false, "", &[]),
            recording(NO_INDEX, 57, true, "copy", &[("application.name", "paused")]),
            recording(NO_INDEX, 57, false, "peaks", &[("application.name", "meter")]),
            recording(NO_INDEX, 57, false, "copy", &[("media.name", "Peak detect")]),
            recording(NO_INDEX, 57, false, "copy", &[("application.process.id", "42")]),
        ]
        .concat();
        let all = recordings(&list).unwrap();
        assert_eq!(all.iter().map(|r| r.source).collect::<Vec<_>>(), [57, 57, 55, 57, 57, 57, 57]);
        let heard: Vec<_> = all.iter().filter(|r| r.is_listener("42")).map(Recording::program).collect();
        assert_eq!(heard, [Some("Discord".into()), Some("Google Chrome".into()), None]);
        assert_eq!(all[2].module, 3);
    }

    /// A sound server with one source, `hitpad_microphone`, and one who records from it.
    fn serve(mut socket: UnixStream) {
        let message = |command: u32, tag: u32, rest: &[u8]| {
            let body = [&number(command), &number(tag), rest].concat();
            [&(body.len() as u32).to_be_bytes(), &[0xff; 4], &[0; 12][..], &body].concat()
        };
        let (mut header, mut asked) = ([0; HEADER], 0);
        while socket.read_exact(&mut header).is_ok() {
            let mut body = vec![0; u32::from_be_bytes(header[..4].try_into().unwrap()) as usize];
            socket.read_exact(&mut body).unwrap();
            let mut values = Values(&body);
            let Some([Value::Number(command), Value::Number(tag)]) = values.take() else { panic!() };
            let ours = body.windows(SOURCE.len()).any(|part| part == SOURCE.as_bytes());
            // Another source is louder now, then somebody records.
            let event = |what, index| message(EVENT, NO_INDEX, &[number(what), number(index)].concat());
            let events = [event(0x11, 56), event(3, 9)];
            let answer = match command {
                AUTH => {
                    assert_eq!(values.take(), Some([Value::Number(VERSION), Value::Other]));
                    message(REPLY, tag, &number(35))
                }
                SET_CLIENT_NAME => {
                    let Some([Value::Properties(list)]) = values.take() else { panic!() };
                    assert_eq!(
                        Values(list).property(),
                        Some(Some((&b"application.name"[..], &b"hitpad\0"[..])))
                    );
                    assert!(values.0.is_empty());
                    message(REPLY, tag, &number(1))
                }
                GET_SOURCE_INFO if ours => {
                    let head = [number(57), text(SOURCE), text("x")].concat();
                    let format = b"a\x05\x02\0\0\xbb\x80m\x02\x01\x02";
                    let volume = b"v\x01\0\0\0\x000";
                    let monitor = [&number(NO_INDEX), &b"N"[..], &[b'U', 0, 0, 0, 0, 0, 0, 0, 0]].concat();
                    let driver = [text("PipeWire"), number(0), b"PN".to_vec()].concat();
                    let rest = [&b"U\0\0\0\0\0\0\0\0V\0\0\0\0"[..], &number(RUNNING), &number(100)].concat();
                    let all = [&head, &format[..], &number(3), volume, &monitor, &driver, &rest];
                    message(REPLY, tag, &all.concat())
                }
                GET_SOURCE_INFO => message(ERROR, tag, &number(NO_SUCH_ENTITY)),
                GET_SOURCE_OUTPUT_INFO_LIST => {
                    asked += 1;
                    let obs = recording(NO_INDEX, 57, false, "", &[("application.name", "OBS")]);
                    // The second time it is gone, and the source still runs.
                    let all = if asked == 1 { obs } else { Vec::new() };
                    [&events.concat()[..], &message(REPLY, tag, &all)].concat()
                }
                _ => message(REPLY, tag, &[]),
            };
            socket.write_all(&answer).unwrap();
        }
    }

    #[test]
    fn asks_and_hears_of_changes() {
        let (ours, theirs) = UnixStream::pair().unwrap();
        let thread = std::thread::spawn(|| serve(theirs));
        let mut server = Server::greet(ours).unwrap();
        server.subscribe().unwrap();
        assert!(!server.changed);
        assert_eq!(server.readers().unwrap(), Some(vec![Some("OBS".into())]));
        // It came while we waited for an answer, and must not be lost.
        assert!(server.changed);
        server.wait().unwrap();
        assert!(!server.changed);
        assert_eq!(server.readers().unwrap(), Some(vec![None]), "somebody whom the server does not list");
        drop(server);
        thread.join().unwrap();
    }

    #[test]
    fn nonsense_is_not_an_answer() {
        let good = recording(NO_INDEX, 57, false, "copy", &[("application.name", "x")]);
        assert_eq!(recordings(&good).map(|all| all.len()), Some(1));
        assert_eq!(recordings(&[]).map(|all| all.len()), Some(0));
        for end in 1..good.len() {
            assert!(recordings(&good[..end]).is_none(), "{end}");
        }
        assert!(recordings(b"?").is_none() && recordings(&number(1).repeat(13)).is_none());
        // A length that leads out of the message.
        assert!(Values(b"x\xff\xff\xff\xff1").next().is_none());
    }
}
