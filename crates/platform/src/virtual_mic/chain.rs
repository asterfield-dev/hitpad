// SPDX-License-Identifier: Apache-2.0
//! Windows: how our effect joins the other effects of a microphone, and how it leaves them. Only
//! arithmetic with the values of `FxProperties`, so the tests run everywhere.
//!
//! Three kinds of effects stand between a microphone and a program: EFX at the device, MFX in
//! the middle, one for each mode, and SFX, one for each program. A kind has either a single
//! effect or a list, and the modes it works in. Where nobody says otherwise, this was measured
//! on Windows 11 24H2:
//!
//! - in the list of a microphone the first effect is the last to work, right before the program;
//! - a single effect wins over a list, so a neighbour has to move into the list with us;
//! - a kind without modes is not loaded;
//! - one effect in a list that does not load takes the whole list with it;
//! - a stream without processing ("raw") passes EFX and the MFX that is made for this mode;
//! - calls on a microphone without effects of its own for them get the noise suppression of
//!   Windows, an MFX. It leaves nothing of a sound added before it, and it goes away as soon as
//!   anybody else has an effect for calls. So whoever wants to stand after it has to name it;
//! - where nobody has an effect for calls, they are streams like all others;
//! - Windows remembers the format of calls, see `REMEMBERED`, and does not notice when another
//!   effect needs another one: calls then do not open at all, or the audio engine crashes;
//! - after a few failures of effects Windows itself sets [`OFF`], and does it again at each of the
//!   next two hundred streams, see `FAILURES`.

use hitpad_dsp::link::{ENDPOINT_EFFECT, RAW_EFFECT, STREAM_EFFECT};

const EFFECTS: &str = "{d04e05a6-594b-4fb6-a80d-01af5eed7d1d}";
const MODES: &str = "{d3993a3f-99c2-4402-b5ec-a92a0367664b}";
/// 1: the effects of this microphone are off. The person did it, or Windows after a failure.
pub const OFF: &str = "{1da5d803-d492-4edd-8c23-e0c0ffee7f0e},5";

const DEFAULT: &str = "{C18E2F7E-933D-4965-B7D1-1EEF228D2AF3}";
const RAW: &str = "{9E90EA20-B493-4FD1-A1A8-7E1361A956CF}";
const CALLS: &str = "{98951333-B9CD-48B1-A0A3-FF40682D73F7}";

/// Among the properties of a microphone: the format that calls have, and the one they had before
/// the noise suppression. When they are missing, Windows finds them out again.
#[cfg(windows)]
pub const REMEMBERED: [&str; 2] =
    ["{3d6e1656-2e50-4c4c-8d85-d0acae3c6c68},4", "{33b83365-ab41-4b3b-8f32-ab8d96168070},4"];

/// In the same place: how often effects of this microphone failed, whether Windows keeps them off
/// because of that, and for how many more streams. The last three appear after failures too, what
/// they count is not known.
#[cfg(windows)]
pub const FAILURES: [&str; 7] = [
    "{b3f8fa53-0004-438e-9003-51a46e139bfc},8",
    "{b3f8fa53-0004-438e-9003-51a46e139bfc},9",
    "{b3f8fa53-0004-438e-9003-51a46e139bfc},32",
    "{b3f8fa53-0004-438e-9003-51a46e139bfc},35",
    "{b3f8fa53-0004-438e-9003-51a46e139bfc},31",
    "{b3f8fa53-0004-438e-9003-51a46e139bfc},33",
    "{b3f8fa53-0004-438e-9003-51a46e139bfc},34",
];
/// So many of them, from the first, have to be zero for effects to be loaded.
#[cfg(windows)]
pub const MUST_BE_ZERO: usize = 4;

/// The values of [`REMEMBERED`].
pub type Formats = [Option<Value>; 2];

/// The formats of calls on both sides of an installation that made Windows forget them.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Remembered {
    pub before: Formats,
    /// What Windows found out with our effect in its places.
    pub after: Formats,
}

const REG_SZ: u32 = 1;
const REG_DWORD: u32 = 4;
const REG_MULTI_SZ: u32 = 7;

/// A value of the registry, byte for byte.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Value {
    pub kind: u32,
    pub bytes: Vec<u8>,
}

impl Value {
    pub fn text(text: &str) -> Self {
        Self { kind: REG_SZ, bytes: wide(text) }
    }

    pub fn number(number: u32) -> Self {
        Self { kind: REG_DWORD, bytes: number.to_le_bytes().into() }
    }

    pub fn list<S: AsRef<str>>(items: &[S]) -> Self {
        let mut bytes: Vec<u8> = items.iter().flat_map(|item| wide(item.as_ref())).collect();
        bytes.extend([0, 0]);
        Self { kind: REG_MULTI_SZ, bytes }
    }

    pub fn as_number(&self) -> Option<u32> {
        (self.kind == REG_DWORD).then(|| Some(u32::from_le_bytes(self.bytes.get(..4)?.try_into().ok()?)))?
    }

    /// The text or the list, without empty lines.
    pub fn strings(&self) -> Vec<String> {
        if !matches!(self.kind, REG_SZ | REG_MULTI_SZ) {
            return Vec::new();
        }
        let units: Vec<u16> = self.bytes.chunks_exact(2).map(|b| u16::from_le_bytes([b[0], b[1]])).collect();
        units.split(|&unit| unit == 0).filter(|s| !s.is_empty()).map(String::from_utf16_lossy).collect()
    }
}

fn wide(text: &str) -> Vec<u8> {
    text.encode_utf16().chain([0]).flat_map(u16::to_le_bytes).collect()
}

/// All values of `FxProperties` of one microphone, with their names as Windows spells them.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Fx(pub Vec<(String, Value)>);

impl Fx {
    pub fn get(&self, name: &str) -> Option<&Value> {
        self.0.iter().find(|(other, _)| other.eq_ignore_ascii_case(name)).map(|(_, value)| value)
    }

    fn set(&mut self, name: &str, value: Option<Value>) {
        let at = self.0.iter().position(|(other, _)| other.eq_ignore_ascii_case(name));
        match (at, value) {
            (Some(at), Some(value)) => self.0[at].1 = value,
            (Some(at), None) => _ = self.0.remove(at),
            (None, Some(value)) => self.0.push((name.into(), value)),
            (None, None) => {}
        }
    }

    fn strings(&self, name: &str) -> Vec<String> {
        self.get(name).map(Value::strings).unwrap_or_default()
    }
}

/// One value, before us and with us.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Change {
    pub name: String,
    pub before: Option<Value>,
    pub after: Option<Value>,
}

pub fn diff(before: &Fx, after: &Fx) -> Vec<Change> {
    let new = after.0.iter().filter(|(name, _)| before.get(name).is_none());
    before
        .0
        .iter()
        .chain(new)
        .map(|(name, _)| Change {
            name: name.clone(),
            before: before.get(name).cloned(),
            after: after.get(name).cloned(),
        })
        .filter(|change| change.before != change.after)
        .collect()
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Stream,
    Mode,
    Endpoint,
}

const KINDS: [Kind; 3] = [Kind::Stream, Kind::Mode, Kind::Endpoint];

impl Kind {
    fn single(self) -> String {
        format!("{EFFECTS},{}", 5 + self as u32)
    }

    fn list(self) -> String {
        format!("{EFFECTS},{}", 13 + self as u32)
    }

    fn modes(self) -> String {
        format!("{MODES},{}", 5 + self as u32)
    }

    /// What a driver from before Windows 8.1 has instead. It counts only while there is nothing
    /// new next to it.
    fn legacy(self) -> Option<String> {
        match self {
            Self::Stream => Some(format!("{EFFECTS},1")),
            Self::Mode => Some(format!("{EFFECTS},2")),
            Self::Endpoint => None,
        }
    }

    fn values(self) -> [String; 3] {
        [self.single(), self.list(), self.modes()]
    }
}

pub fn id(effect: u128) -> String {
    let hex = format!("{effect:032x}");
    format!("{{{}-{}-{}-{}-{}}}", &hex[..8], &hex[8..12], &hex[12..16], &hex[16..20], &hex[20..])
}

pub fn stream_effect() -> String {
    id(STREAM_EFFECT)
}

pub fn raw_effect() -> String {
    id(RAW_EFFECT)
}

pub fn endpoint_effect() -> String {
    id(ENDPOINT_EFFECT)
}

fn is_ours(effect: &str) -> bool {
    [STREAM_EFFECT, RAW_EFFECT, ENDPOINT_EFFECT].iter().any(|&ours| effect.eq_ignore_ascii_case(&id(ours)))
}

fn is_off(fx: &Fx) -> bool {
    fx.get(OFF).and_then(Value::as_number) == Some(1)
}

fn has(list: &[String], item: &str) -> bool {
    list.iter().any(|other| other.eq_ignore_ascii_case(item))
}

/// The effects of this kind that Windows loads.
fn loaded(fx: &Fx, kind: Kind) -> Vec<String> {
    let effects = |name: &str| -> Vec<String> {
        let mut all = fx.strings(name);
        all.retain(|effect| effect.bytes().any(|b| b.is_ascii_hexdigit() && b != b'0'));
        all
    };
    let own =
        |kind: Kind| Some(effects(&kind.single())).filter(|s| !s.is_empty()).unwrap_or(effects(&kind.list()));
    if is_off(fx) {
        Vec::new()
    } else if KINDS.iter().all(|&kind| own(kind).is_empty()) {
        kind.legacy().map(|name| effects(&name)).unwrap_or_default()
    } else if fx.strings(&kind.modes()).is_empty() {
        Vec::new()
    } else {
        own(kind)
    }
}

/// What becomes of calls. It is about the noise suppression of Windows; where the vendor has an
/// effect for them, we stand after that one in any case.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Calls {
    /// They are like other streams, or stay with the noise suppression, and without our sounds.
    Leave,
    /// This effect of Windows cleans them as before, and we stand after it.
    Keep(String),
    /// It goes, and our sounds are heard.
    Take,
}

/// What to try, the best first. `cleaner`: the noise suppression of Windows, if it has one.
/// `cleans`: it works on this microphone, with us or before us.
pub fn attempts(now: &Fx, cleaner: Option<&str>, cleans: bool) -> Vec<Calls> {
    match cleaner {
        Some(_) if has_calls(now) => vec![Calls::Leave],
        // It was off together with the other effects, and it must not wake up with ours.
        Some(_) if is_off(now) => vec![Calls::Take, Calls::Leave],
        // The modes belong to a whole list, so it does not fit into one with an effect for other
        // modes.
        Some(_) if cleans && !loaded(now, Kind::Mode).is_empty() => vec![Calls::Take, Calls::Leave],
        Some(cleaner) if cleans => vec![Calls::Keep(cleaner.into()), Calls::Take, Calls::Leave],
        _ => vec![Calls::Leave],
    }
}

/// Whether the vendor has an effect for calls. Then Windows leaves them to it.
fn has_calls(now: &Fx) -> bool {
    KINDS.iter().any(|&kind| !loaded(now, kind).is_empty() && has(&now.strings(&kind.modes()), CALLS))
}

/// The values with our effect in its places. `now` must be without it, see [`undo`].
pub fn install(now: &Fx, calls: &Calls) -> Fx {
    let mut fx = now.clone();
    let [sfx, mfx, efx] = KINDS.map(|kind| loaded(now, kind));
    // Modes of effects that are not loaded are left over from somebody.
    let modes = |kind: Kind, effects: &[String]| {
        let modes = now.strings(&kind.modes());
        if effects.is_empty() || modes.is_empty() { vec![DEFAULT.to_owned()] } else { modes }
    };
    let mut put = |kind: Kind, effects: Vec<String>, modes: Vec<String>| {
        let some = !effects.is_empty();
        fx.set(&kind.single(), None);
        fx.set(&kind.list(), some.then(|| Value::list(&effects)));
        fx.set(&kind.modes(), some.then(|| Value::list(&modes)));
    };
    let with = |ours: String, others: Vec<String>| [vec![ours], others].concat();

    // First in the list: after the noise suppression of the vendor, or it would take us for noise.
    let mut near = modes(Kind::Stream, &sfx);
    let covers_default = has(&near, DEFAULT);
    let own_calls = *calls != Calls::Leave || has_calls(now);
    if own_calls && !has(&near, CALLS) {
        near.push(CALLS.into());
    }
    put(Kind::Stream, with(stream_effect(), sfx), near);

    // An effect of somebody else in the middle must not begin to work on raw streams because of
    // us. Then the only way to them is at the device.
    let covers_raw = mfx.is_empty() && !matches!(calls, Calls::Keep(_));
    match calls {
        _ if covers_raw => put(Kind::Mode, vec![raw_effect()], vec![RAW.into()]),
        Calls::Keep(cleaner) if mfx.is_empty() => {
            put(Kind::Mode, vec![cleaner.clone()], vec![CALLS.into()]);
        }
        _ => {
            let mut modes = modes(Kind::Mode, &mfx);
            // A mode has to go through the whole chain, or its streams do not open.
            if own_calls && !has(&modes, CALLS) {
                modes.push(CALLS.into());
            }
            put(Kind::Mode, mfx, modes);
        }
    }
    let modes = modes(Kind::Endpoint, &efx);
    let far = !covers_default || !covers_raw;
    put(Kind::Endpoint, if far { with(endpoint_effect(), efx) } else { efx }, modes);

    // What was off is not in our lists. The value is always there, so that it is known later who
    // stands behind a 1.
    fx.set(OFF, Some(Value::number(0)));
    untouched_if_same(now, fx)
}

/// A kind that has the same effects and modes as before keeps its values as they were written.
fn untouched_if_same(now: &Fx, mut fx: Fx) -> Fx {
    if is_off(now) {
        return fx;
    }
    for kind in KINDS {
        let names = kind.values();
        let new_style = names[..2].iter().any(|name| now.get(name).is_some());
        let modes = |fx: &Fx| fx.strings(&names[2]);
        if new_style && loaded(now, kind) == loaded(&fx, kind) && modes(now) == modes(&fx) {
            for name in &names {
                fx.set(name, now.get(name).cloned());
            }
        }
    }
    fx
}

/// The values without our effect. What stands as we left it becomes what it was. What somebody
/// changed after us, an update of a driver for one, stays, and only our entries go.
pub fn undo(now: &Fx, record: &[Change]) -> Fx {
    let mut fx = now.clone();
    let is_as_left = |change: &Change| now.get(&change.name) == change.after.as_ref();
    for group in KINDS.map(Kind::values) {
        let changes: Vec<&Change> = record
            .iter()
            .filter(|change| group.iter().any(|name| name.eq_ignore_ascii_case(&change.name)))
            .collect();
        // All or nothing: the modes we wrote may already serve somebody else's effect.
        if changes.iter().all(|change| is_as_left(change)) {
            changes.iter().for_each(|change| fx.set(&change.name, change.before.clone()));
        }
    }
    if !record.is_empty() {
        // Also if it is 1 now: as a rule that was Windows, after a failure of ours. A 1 from
        // before us comes back. A record without this name means a 0, and nobody changed it.
        let before = record.iter().find(|change| change.name.eq_ignore_ascii_case(OFF));
        fx.set(OFF, before.map_or(Some(Value::number(0)), |change| change.before.clone()));
    }
    for (name, value) in fx.clone().0 {
        let all = value.strings();
        let others: Vec<&String> = all.iter().filter(|effect| !is_ours(effect)).collect();
        if others.len() < all.len() {
            fx.set(&name, (!others.is_empty()).then(|| Value::list(&others)));
        }
    }
    fx
}

/// What the formats of calls become when [`undo`] makes `back` of `now`. `None`: they stay, for
/// somebody else changed the effects since, and Windows found these out without us.
pub fn undo_formats(
    now: &Fx,
    back: &Fx,
    record: &[Change],
    remembered: &Remembered,
    formats: &Formats,
) -> Option<Formats> {
    if *formats == remembered.after {
        let as_before = record.iter().all(|change| back.get(&change.name) == change.before.as_ref());
        // The old ones fit only the old effects. Others need Windows to look again.
        Some(if as_before { remembered.before.clone() } else { Formats::default() })
    } else {
        // Found out later, but with our effect among the others. Without it calls would not open.
        (now != back).then(Formats::default)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Place {
    /// Our effect is not among the effects.
    Absent,
    /// Every place we took is still ours.
    Whole,
    /// Some of them are gone.
    Broken,
    /// All effects of this microphone are off, see [`OFF`].
    Off,
}

pub fn place(now: &Fx, record: &[Change]) -> Place {
    let names_us = |fx: &Fx, kind: Kind| loaded(fx, kind).iter().any(|effect| is_ours(effect));
    let mut then = now.clone();
    then.set(OFF, None);
    record.iter().for_each(|change| then.set(&change.name, change.after.clone()));
    let wanted = KINDS.map(|kind| names_us(&then, kind));
    if !wanted.contains(&true) {
        Place::Absent
    } else if is_off(now) {
        Place::Off
    } else if KINDS.map(|kind| names_us(now, kind)) == wanted {
        Place::Whole
    } else {
        Place::Broken
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NS: &str = "{11111111-aaaa-4bbb-8ccc-000000000001}";
    const AGC: &str = "{11111111-aaaa-4bbb-8ccc-000000000002}";
    const BEAM: &str = "{11111111-aaaa-4bbb-8ccc-000000000003}";

    fn fx(values: &[(String, Value)]) -> Fx {
        let mut fx = Fx(vec![("{b725f130-47ef-101a-a5f1-02608c9eebac},10".into(), Value::text("something"))]);
        values.iter().for_each(|(name, value)| fx.set(name, Some(value.clone())));
        fx
    }

    fn effects(fx: &Fx) -> [Vec<String>; 3] {
        KINDS.map(|kind| loaded(fx, kind))
    }

    fn modes(fx: &Fx) -> [Vec<String>; 3] {
        KINDS.map(|kind| fx.strings(&kind.modes()))
    }

    fn single(kind: Kind, effect: &str, modes: &[&str]) -> [(String, Value); 2] {
        [(kind.single(), Value::text(effect)), (kind.modes(), Value::list(modes))]
    }

    /// Whatever stood there comes back byte for byte.
    fn there_and_back(before: &Fx, calls: Calls) -> Fx {
        let after = install(before, &calls);
        let record = diff(before, &after);
        assert_eq!(place(&after, &record), Place::Whole);
        assert_eq!(place(before, &record), if is_off(before) { Place::Off } else { Place::Broken });
        assert_eq!(place(before, &[]), Place::Absent);
        let mut back = undo(&after, &record);
        let mut want = before.clone();
        back.0.sort_by(|a, b| a.0.cmp(&b.0));
        want.0.sort_by(|a, b| a.0.cmp(&b.0));
        assert_eq!(back, want);
        // Power went before the first value was written: there is nothing to take back.
        assert_eq!(undo(before, &record), *before);
        after
    }

    #[test]
    fn a_microphone_without_effects() {
        let after = there_and_back(&fx(&[]), Calls::Leave);
        assert_eq!(effects(&after), [vec![stream_effect()], vec![raw_effect()], vec![]]);
        assert_eq!(modes(&after), [vec![DEFAULT.to_owned()], vec![RAW.into()], vec![]]);
        assert_eq!(id(STREAM_EFFECT), "{e68283d4-eeef-4dd1-9057-f77e4a691814}");
    }

    #[test]
    fn calls_with_the_noise_suppression_of_windows() {
        let keep = Calls::Keep(NS.into());
        let clean = fx(&[]);
        assert_eq!(attempts(&clean, Some(NS), true), [keep.clone(), Calls::Take, Calls::Leave]);
        let after = there_and_back(&clean, keep);
        assert_eq!(effects(&after), [vec![stream_effect()], vec![NS.to_owned()], vec![endpoint_effect()]]);
        assert_eq!(modes(&after), [&[DEFAULT, CALLS][..], &[CALLS], &[DEFAULT]]);
        let after = there_and_back(&clean, Calls::Take);
        assert_eq!(effects(&after), [vec![stream_effect()], vec![raw_effect()], vec![]]);
        assert_eq!(modes(&after), [&[DEFAULT, CALLS][..], &[RAW], &[]]);

        // Not there, or not at work.
        assert_eq!(attempts(&clean, None, false), [Calls::Leave]);
        assert_eq!(attempts(&clean, Some(NS), false), [Calls::Leave]);
        // The vendor cleans calls.
        let vendor = fx(&single(Kind::Stream, AGC, &[DEFAULT, CALLS]));
        assert_eq!(attempts(&vendor, Some(NS), true), [Calls::Leave]);
        // Modes that nobody uses say nothing.
        let left = fx(&[(Kind::Stream.modes(), Value::list(&[CALLS]))]);
        assert_eq!(attempts(&left, Some(NS), true).len(), 3);
        // The vendor has an effect in the middle, but not for calls.
        let vendor = fx(&single(Kind::Mode, AGC, &[DEFAULT]));
        assert_eq!(attempts(&vendor, Some(NS), true), [Calls::Take, Calls::Leave]);
        let after = there_and_back(&vendor, Calls::Take);
        assert_eq!(effects(&after), [vec![stream_effect()], vec![AGC.to_owned()], vec![endpoint_effect()]]);
        assert_eq!(modes(&after), [&[DEFAULT, CALLS][..], &[DEFAULT, CALLS], &[DEFAULT]]);
        assert_eq!(modes(&there_and_back(&vendor, Calls::Leave))[0], [DEFAULT]);
        // Everything was off, so nothing cleaned.
        let off = fx(&[(OFF.to_owned(), Value::number(1))]);
        assert_eq!(attempts(&off, Some(NS), false), [Calls::Take, Calls::Leave]);
    }

    #[test]
    fn neighbours_stay_and_keep_their_order() {
        let mut values = single(Kind::Stream, AGC, &[DEFAULT, CALLS]).to_vec();
        values.extend(single(Kind::Mode, NS, &[DEFAULT, CALLS]));
        values.push((Kind::Endpoint.list(), Value::list(&[BEAM, AGC])));
        values.push((Kind::Endpoint.modes(), Value::list(&[DEFAULT, RAW])));
        let before = fx(&values);
        let after = there_and_back(&before, Calls::Leave);
        assert_eq!(effects(&after)[0], [&stream_effect(), AGC]);
        assert_eq!(effects(&after)[2], [&endpoint_effect(), BEAM, AGC]);
        assert_eq!(modes(&after), modes(&before));
        // Nothing of ours is there, so not a byte changes.
        for name in Kind::Mode.values() {
            assert_eq!(after.get(&name), before.get(&name));
        }
    }

    #[test]
    fn effects_of_an_old_driver_move_to_the_new_places() {
        let before = fx(&[
            (Kind::Stream.legacy().unwrap(), Value::text(AGC)),
            (Kind::Mode.legacy().unwrap(), Value::text(NS)),
        ]);
        assert_eq!(effects(&before), [vec![AGC.to_owned()], vec![NS.into()], vec![]]);
        let after = there_and_back(&before, Calls::Leave);
        assert_eq!(
            effects(&after),
            [vec![stream_effect(), AGC.into()], vec![NS.into()], vec![endpoint_effect()]]
        );
        assert_eq!(modes(&after), [DEFAULT, DEFAULT, DEFAULT].map(|mode| vec![mode.to_owned()]));
    }

    #[test]
    fn effects_that_were_off_stay_off() {
        let mut values = single(Kind::Stream, AGC, &[DEFAULT]).to_vec();
        values.extend(single(Kind::Mode, NS, &[DEFAULT]));
        values.extend(single(Kind::Endpoint, BEAM, &[DEFAULT]));
        values.push((OFF.to_owned(), Value::number(1)));
        let after = there_and_back(&fx(&values), Calls::Leave);
        assert_eq!(effects(&after), [vec![stream_effect()], vec![raw_effect()], vec![]]);
        assert!(!is_off(&after));
    }

    #[test]
    fn an_effect_only_for_calls_is_not_woken_up() {
        let before = fx(&single(Kind::Stream, AGC, &[CALLS]));
        let after = there_and_back(&before, Calls::Leave);
        assert_eq!(
            effects(&after),
            [vec![stream_effect(), AGC.into()], vec![raw_effect()], vec![endpoint_effect()]]
        );
        assert_eq!(modes(&after)[0], [CALLS]);
    }

    #[test]
    fn a_driver_update_after_us_is_respected() {
        let before = fx(&single(Kind::Stream, AGC, &[DEFAULT]));
        let after = install(&before, &Calls::Leave);
        let record = diff(&before, &after);

        // The update writes its single effect again. Ours is there, but not loaded.
        let mut updated = after.clone();
        updated.set(&Kind::Stream.single(), Some(Value::text(NS)));
        assert_eq!(place(&updated, &record), Place::Broken);
        let back = undo(&updated, &record);
        assert_eq!(effects(&back), [vec![NS.to_owned()], vec![], vec![]]);
        assert!(!back.0.iter().any(|(_, value)| value.strings().iter().any(|effect| is_ours(effect))));
        // And we can come back.
        assert_eq!(effects(&install(&back, &Calls::Leave))[0], [&stream_effect(), NS]);

        // The update throws everything out.
        let clean = fx(&[]);
        assert_eq!(place(&clean, &record), Place::Broken);
        assert_eq!(undo(&clean, &record), clean);

        // Windows switches all effects off after a failure of ours.
        for before in [fx(&[]), fx(&[(OFF.to_owned(), Value::number(0))]), before] {
            let mut off = install(&before, &Calls::Leave);
            let record = diff(&before, &off);
            off.set(OFF, Some(Value::number(1)));
            assert_eq!(place(&off, &record), Place::Off);
            let back = undo(&off, &record);
            assert_eq!(diff(&before, &back), []);
        }
    }

    #[test]
    fn only_our_formats_of_calls_go() {
        let format = |rate| [Some(Value::number(rate)), None];
        let remembered = Remembered { before: format(48_000), after: format(44_100) };
        let before = fx(&single(Kind::Mode, AGC, &[DEFAULT]));
        let ours = install(&before, &Calls::Take);
        let record = diff(&before, &ours);
        let undo_formats = |now: &Fx, formats: &Formats| {
            undo_formats(now, &undo(now, &record), &record, &remembered, formats)
        };
        assert_eq!(undo_formats(&ours, &remembered.after), Some(remembered.before.clone()));
        // Windows looked again while we were there, for the person chose another format.
        assert_eq!(undo_formats(&ours, &format(96_000)), Some(Formats::default()));

        // An update threw us out. If the formats are still the ones with us, they do not fit.
        let updated = fx(&single(Kind::Mode, NS, &[DEFAULT]));
        assert_eq!(undo_formats(&updated, &remembered.after), Some(Formats::default()));
        assert_eq!(undo_formats(&updated, &format(96_000)), None);
        // The update brought back exactly what was there.
        assert_eq!(undo_formats(&before, &remembered.after), Some(remembered.before.clone()));
        assert_eq!(undo_formats(&before, &remembered.before), None);
    }

    #[test]
    fn effects_that_the_person_had_off_are_off_again() {
        let before = fx(&[(OFF.to_owned(), Value::number(1))]);
        let mut now = install(&before, &Calls::Leave);
        let record = diff(&before, &now);
        assert!(!is_off(&now));
        assert!(is_off(&undo(&now, &record)));
        // Windows wrote it as well, after a failure.
        now.set(OFF, Some(Value::number(1)));
        assert!(is_off(&undo(&now, &record)));
        // Not one word from us about this microphone, so it is not our 1.
        assert!(is_off(&undo(&before, &[])));
    }

    #[test]
    fn without_a_record_our_entries_still_go() {
        let before = fx(&single(Kind::Stream, AGC, &[DEFAULT]));
        let back = undo(&install(&before, &Calls::Leave), &[]);
        assert_eq!(effects(&back), [vec![AGC.to_owned()], vec![], vec![]]);
        // Somebody wrote our identifier with capitals and as a single effect.
        let odd = fx(&single(Kind::Stream, &stream_effect().to_uppercase(), &[DEFAULT]));
        assert_eq!(effects(&undo(&odd, &[]))[0], [""; 0]);
    }

    #[test]
    fn nonsense_in_the_registry_is_not_an_effect() {
        for value in [
            Value::text(""),
            Value::text("{00000000-0000-0000-0000-000000000000}"),
            Value::number(7),
            Value { kind: REG_SZ, bytes: vec![65] },
            Value { kind: REG_MULTI_SZ, bytes: vec![] },
        ] {
            let before =
                fx(&[(Kind::Stream.single(), value), (Kind::Stream.modes(), Value::list(&[DEFAULT]))]);
            let after = there_and_back(&before, Calls::Leave);
            assert_eq!(effects(&after)[0], [stream_effect()]);
        }
    }
}
