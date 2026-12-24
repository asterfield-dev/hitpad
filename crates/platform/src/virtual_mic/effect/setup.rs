// SPDX-License-Identifier: Apache-2.0
//! The part that runs as administrator: puts the effect into microphones and takes it out.
//!
//! What stood in the registry is written down before the first change, and files are there
//! before the registry names them and gone only after it has forgotten them. So wherever this
//! stops, the microphones work, and removing brings everything back.

use std::os::windows::ffi::OsStrExt;
use std::os::windows::io::FromRawHandle;
use std::path::{Path, PathBuf};
use std::time::Duration;

use hitpad_dsp::link::{ENDPOINT_EFFECT, RAW_EFFECT, STREAM_EFFECT, VERSION, blank};
use windows::Win32::Foundation::{ERROR_ALREADY_EXISTS, ERROR_INVALID_DATA, GENERIC_WRITE, HLOCAL};
use windows::Win32::Security::Authorization::{
    ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
};
use windows::Win32::Security::{PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES};
use windows::Win32::Storage::FileSystem::{
    CREATE_NEW, CreateFileW, FILE_ATTRIBUTE_NORMAL, FILE_SHARE_NONE, MOVEFILE_DELAY_UNTIL_REBOOT, MoveFileExW,
};
use windows::Win32::UI::Shell::{FOLDERID_ProgramFiles, KF_FLAG_DEFAULT, SHGetKnownFolderPath};
use windows::core::{Error, HRESULT, HSTRING, Owned, PCWSTR, Result, w};

use super::probe::{Heard, Way, free_slots, is_link, listen};
use super::registry::{Key, delete};
use super::{Failure, service};
use crate::virtual_mic::chain::{
    self, Calls, Change, FAILURES, Formats, Fx, MUST_BE_ZERO, Place, REMEMBERED, Remembered, Value,
};

const MICROPHONES: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\MMDevices\Audio\Capture";
const CLASSES: &str = r"SOFTWARE\Classes\CLSID";
const EFFECTS: &str = r"SOFTWARE\Classes\AudioEngine\AudioProcessingObjects";
/// What stood in the registry before us, one key for each microphone.
const RECORDS: &str = r"SOFTWARE\hitpad\Microphone";
const OURS: &str = r"SOFTWARE\hitpad";
const DLL: &str = "hitpad_apo.dll";

/// Who may read and write the memory: the audio engine, which runs as LOCAL SERVICE and on some
/// systems in a sandbox, and people at the computer. To delete the file or to change its rights
/// takes an administrator.
const RIGHTS: PCWSTR = w!(
    "D:P(A;;FA;;;SY)(A;;FA;;;BA)(A;;0x120083;;;LS)(A;;0x120083;;;IU)(A;;0x120083;;;AC)(A;;0x120083;;;S-1-15-2-2)(A;;0x120083;;;S-1-5-80-2676549577-1911656217-2625096541-4178041876-1366760775)"
);

pub fn folder() -> Result<PathBuf> {
    // SAFETY: the text is copied, then freed.
    unsafe {
        let raw = SHGetKnownFolderPath(&FOLDERID_ProgramFiles, KF_FLAG_DEFAULT, None)?;
        let path = PathBuf::from(HSTRING::from_wide(raw.as_wide()).to_os_string());
        windows::Win32::System::Com::CoTaskMemFree(Some(raw.0.cast()));
        Ok(path.join("Hitpad Microphone"))
    }
}

pub fn link(folder: &Path, mic: &str) -> PathBuf {
    folder.join(format!("{mic}.link"))
}

/// What is known about our effect on a microphone.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Record {
    pub name: String,
    pub changes: Vec<Change>,
    /// Owner and rights of the key with the effects, as they were. We do not change them, this
    /// is to be able to show it.
    pub rights: String,
    /// The version of the memory the installed DLL knows.
    pub layout: u32,
    /// The formats of calls, if we made Windows forget them.
    formats: Option<Remembered>,
    /// What Windows had counted before, see [`FAILURES`]. Ours begins with a clean sheet, and its
    /// failures go with it.
    failures: Failures,
    /// Windows cleaned the voice in calls here before us.
    cleans: bool,
    /// It does not any more.
    pub cleaner_lost: bool,
    /// Our sounds do not get everywhere, see [`super::Microphone::partly`].
    pub partly: bool,
}

type Failures = [Option<Value>; FAILURES.len()];

impl Record {
    pub fn read(mic: &str) -> Result<Option<Self>> {
        let path = format!(r"{RECORDS}\{mic}");
        let Some(key) = Key::read(&path)? else { return Ok(None) };
        let side =
            |name| Key::read(&format!(r"{path}\{name}"))?.map_or(Ok(Fx::default()), |key| key.values());
        let (before, after) = (side("Before")?, side("After")?);
        // Names that stand only on one side are what we added or took away.
        Ok(Some(Self {
            name: key.text("Name").unwrap_or_default(),
            changes: chain::diff(&before, &after),
            rights: key.text("Rights").unwrap_or_default(),
            layout: key.number("Layout").unwrap_or(0),
            formats: match Key::read(&format!(r"{path}\CallsBefore"))? {
                Some(before) => Some(Remembered {
                    before: before.some(&REMEMBERED)?,
                    after: Key::read(&format!(r"{path}\CallsAfter"))?
                        .map_or(Ok(Formats::default()), |after| after.some(&REMEMBERED))?,
                }),
                None => None,
            },
            failures: Key::read(&format!(r"{path}\Failures"))?
                .map_or(Ok(Failures::default()), |key| key.some(&FAILURES))?,
            cleans: key.number("Cleans") == Some(1),
            cleaner_lost: key.number("CleanerLost") == Some(1),
            partly: key.number("Partly") == Some(1),
        }))
    }

    /// Goes to the disk before anybody relies on it.
    fn write(&self, mic: &str) -> Result<()> {
        let path = format!(r"{RECORDS}\{mic}");
        delete(&path)?;
        for (side, take) in
            [("Before", (|c| &c.before) as fn(&Change) -> &Option<Value>), ("After", |c| &c.after)]
        {
            let key = Key::create(&format!(r"{path}\{side}"))?;
            for change in &self.changes {
                key.set(&change.name, take(change).as_ref())?;
            }
            key.flush()?;
        }
        if let Some(formats) = &self.formats {
            Key::create(&format!(r"{path}\CallsBefore"))?.set_some(&REMEMBERED, &formats.before)?;
            Key::create(&format!(r"{path}\CallsAfter"))?.set_some(&REMEMBERED, &formats.after)?;
        }
        Key::create(&format!(r"{path}\Failures"))?.set_some(&FAILURES, &self.failures)?;
        let key = Key::create(&path)?;
        key.set("Name", Some(&Value::text(&self.name)))?;
        key.set("Rights", Some(&Value::text(&self.rights)))?;
        for (name, number) in [
            ("Layout", self.layout),
            ("Cleans", self.cleans as u32),
            ("CleanerLost", self.cleaner_lost as u32),
            ("Partly", self.partly as u32),
        ] {
            key.set(name, Some(&Value::number(number)))?;
        }
        key.flush()
    }
}

/// The formats of calls and the failures of effects, as Windows has them for this microphone now.
fn kept_by_windows(mic: &str) -> Result<(Formats, Failures)> {
    let Some(key) = Key::read(&properties_of(mic))? else { return Ok(Default::default()) };
    Ok((key.some(&REMEMBERED)?, key.some(&FAILURES)?))
}

/// Microphones we have a record of, whether they are still there or not.
pub fn recorded() -> Result<Vec<String>> {
    let mut mics = Key::read(RECORDS)?.map_or(Ok(Vec::new()), |key| key.keys())?;
    mics.retain(|mic| is_guid(mic));
    Ok(mics)
}

/// The names come from the command line and go into paths.
pub fn is_guid(text: &str) -> bool {
    let inner = text.strip_prefix('{').and_then(|text| text.strip_suffix('}'));
    inner.is_some_and(|text| {
        text.len() == 36
            && text.bytes().enumerate().all(|(i, b)| match i {
                8 | 13 | 18 | 23 => b == b'-',
                _ => b.is_ascii_hexdigit(),
            })
    })
}

fn effects_of(mic: &str) -> String {
    format!(r"{MICROPHONES}\{mic}\FxProperties")
}

fn properties_of(mic: &str) -> String {
    format!(r"{MICROPHONES}\{mic}\Properties")
}

/// `None`: Windows does not know this microphone any more.
fn effects(mic: &str) -> Result<Option<Fx>> {
    if Key::read(&format!(r"{MICROPHONES}\{mic}"))?.is_none() {
        return Ok(None);
    }
    Key::read(&effects_of(mic))?.map_or(Ok(Fx::default()), |key| key.values()).map(Some)
}

pub fn place(mic: &str, record: &Record) -> Result<Place> {
    Ok(effects(mic)?.map_or(Place::Broken, |now| chain::place(&now, &record.changes)))
}

/// Whether Windows can find the DLL and the memory of this microphone.
pub fn has_files(folder: &Path, mic: &str) -> bool {
    let dll = folder.join(DLL);
    let registered = |effect: u128| {
        let key = Key::read(&format!(r"{CLASSES}\{}\InprocServer32", chain::id(effect))).ok().flatten();
        key.and_then(|key| key.text("")).is_some_and(|path| Path::new(&path) == dll)
    };
    link(folder, mic).is_file()
        && dll.is_file()
        && [STREAM_EFFECT, RAW_EFFECT, ENDPOINT_EFFECT].into_iter().all(registered)
}

// ---- Install ----

/// One microphone on its way.
struct Mic<'a> {
    id: &'a str,
    name: &'a str,
    device: String,
    link: PathBuf,
    /// What was heard before, in the order of [`WAYS`].
    before: [Option<Heard>; 3],
    /// The effects without ours, the switch for all of them included.
    base: Fx,
    /// The formats of calls that fit `base`.
    formats: Formats,
    failures: Failures,
    cleans: bool,
    /// What is left to try. The first one stands in the registry.
    attempts: Vec<Calls>,
    fine: bool,
}

const WAYS: [Way; 3] = [Way::Plain, Way::Call, Way::Raw];

/// `names`: the microphones and what people call them.
pub fn install(names: &[(String, String)], dll: &[u8]) -> std::result::Result<(), Failure> {
    let folder = folder()?;
    std::fs::create_dir_all(&folder)?;
    put_dll(&folder, dll)?;
    register(&folder.join(DLL))?;
    let cleaner = cleaner_of_windows()?;
    let mut mics = Vec::new();
    for (id, name) in names {
        put_link(&link(&folder, id))?;
        mics.push(Mic::look(&folder, id, name, cleaner.as_deref())?);
    }
    let result = join_all(&mut mics);
    // What did not work goes back, whatever the reason.
    let mut back = Ok(());
    let failed: Vec<&Mic> = mics.iter().filter(|mic| result.is_err() || !mic.fine).collect();
    if !failed.is_empty() {
        back = service::pause(|stopped| {
            // One that fails must not keep the others.
            failed.iter().map(|mic| mic.give_up()).fold(stopped, Result::and)
        });
        failed.iter().for_each(|mic| remove_file(&mic.link));
    }
    if recorded()?.is_empty() {
        clean_up(&folder)?;
    } else {
        drop_old_files(&folder);
    }
    back?;
    result?;
    if failed.is_empty() { Ok(()) } else { Err(Failure::NotLoaded) }
}

/// Tries until every microphone works or there is nothing left to try.
fn join_all(mics: &mut [Mic]) -> Result<()> {
    loop {
        service::pause(|stopped| {
            stopped?;
            mics.iter().filter(|mic| !mic.fine && !mic.attempts.is_empty()).try_for_each(Mic::join)
        })?;
        for mic in mics.iter_mut().filter(|mic| !mic.fine && !mic.attempts.is_empty()) {
            mic.check()?;
        }
        if mics.iter().all(|mic| mic.fine || mic.attempts.is_empty()) {
            return Ok(());
        }
    }
}

impl<'a> Mic<'a> {
    fn look(folder: &Path, id: &'a str, name: &'a str, cleaner: Option<&str>) -> Result<Self> {
        let (link, device) = (link(folder, id), format!("{{0.0.1.00000000}}.{id}"));
        let before = WAYS.map(|way| listen(&device, &link, way).ok().flatten());
        let (formats, failures) = kept_by_windows(id)?;
        let old = Record::read(id)?.unwrap_or(Record { failures, ..Default::default() });
        let now = effects(id)?.unwrap_or_default();
        let base = chain::undo(&now, &old.changes);
        // Whoever hides the noise suppression now is an older installation of ours.
        let cleans = old.cleans
            || before[1]
                .as_ref()
                .is_some_and(|heard| heard.effects.as_ref().is_some_and(|list| !list.is_empty()));
        let formats = old
            .formats
            .and_then(|old_formats| chain::undo_formats(&now, &base, &old.changes, &old_formats, &formats))
            .unwrap_or(formats);
        let attempts = chain::attempts(&base, cleaner, cleans);
        let failures = old.failures;
        Ok(Self { id, name, device, link, before, base, formats, failures, cleans, attempts, fine: false })
    }

    /// Writes the first of the attempts into the registry.
    fn join(&self) -> Result<()> {
        let calls = &self.attempts[0];
        self.give_up()?;
        let after = chain::install(&self.base, calls);
        let key = Key::change(&effects_of(self.id))?;
        let rights = self.rights()?;
        self.record(calls, &after, &rights)?;
        key.turn(&key.values()?, &after)?;
        let properties = Key::change(&properties_of(self.id))?;
        if *calls != Calls::Leave {
            properties.set_some(&REMEMBERED, &Formats::default())?;
        }
        let mut none = self.failures.clone();
        none.iter_mut().take(MUST_BE_ZERO).flatten().for_each(|count| *count = Value::number(0));
        properties.set_some(&FAILURES, &none)?;
        // The attempt before this one may have crashed the audio engine, or an older DLL did.
        free_slots(&self.link);
        if !chain::diff(&after, &key.values()?).is_empty() || self.rights()? != rights {
            return Err(ERROR_INVALID_DATA.into());
        }
        Ok(())
    }

    fn record(&self, calls: &Calls, after: &Fx, rights: &str) -> Result<()> {
        let formats = Remembered { before: self.formats.clone(), after: Formats::default() };
        let record = Record {
            name: self.name.into(),
            changes: chain::diff(&self.base, after),
            rights: rights.into(),
            layout: VERSION,
            formats: (*calls != Calls::Leave).then_some(formats),
            failures: self.failures.clone(),
            cleans: self.cleans,
            cleaner_lost: self.cleans && *calls == Calls::Take,
            partly: false,
        };
        record.write(self.id)
    }

    /// What is known only after listening. The rest of the record stays where it is.
    fn complete_record(&self, calls: &Calls, partly: bool) -> Result<()> {
        let path = format!(r"{RECORDS}\{}", self.id);
        if *calls != Calls::Leave {
            let (formats, _) = kept_by_windows(self.id)?;
            Key::create(&format!(r"{path}\CallsAfter"))?.set_some(&REMEMBERED, &formats)?;
        }
        let key = Key::create(&path)?;
        key.set("Partly", Some(&Value::number(partly as u32)))?;
        key.flush()
    }

    fn rights(&self) -> Result<String> {
        Key::read(&effects_of(self.id))?.map_or(Ok(String::new()), |key| key.rights())
    }

    /// Listens as the programs of the person do. The effect has to be in every way, and no way
    /// may get worse. If the last attempt does not get everywhere, it still is worth keeping.
    fn check(&mut self) -> Result<()> {
        let heard = WAYS.map(|way| listen(&self.device, &self.link, way));
        let calls = self.attempts.remove(0);
        let last = self.attempts.is_empty();
        let mut partly = false;
        for ((heard, before), way) in heard.iter().zip(&self.before).zip(WAYS) {
            let was_alive = before.as_ref().is_some_and(|heard| heard.alive);
            let Ok(now) = heard else {
                if way == Way::Plain {
                    // All attempts are the same here, so the DLL itself is to blame.
                    self.attempts.clear();
                }
                if was_alive || way == Way::Plain {
                    return Ok(());
                }
                continue;
            };
            // Nobody can look at a closed microphone. The effect passes the voice in any case.
            let Some(now) = now else { continue };
            let keeps =
                !matches!(calls, Calls::Keep(_)) || before.as_ref().is_none_or(|before| now.keeps(before));
            if (was_alive && !now.alive) || !keeps || (!now.reached && (way == Way::Plain || !last)) {
                return Ok(());
            }
            partly |= !now.reached;
        }
        self.complete_record(&calls, partly)?;
        self.fine = true;
        Ok(())
    }

    /// Everything as it was, to the byte. The service must not run meanwhile, or it counts on.
    fn give_up(&self) -> Result<()> {
        let key = Key::change(&effects_of(self.id))?;
        key.turn(&key.values()?, &self.base)?;
        let properties = Key::change(&properties_of(self.id))?;
        if Record::read(self.id)?.is_some_and(|record| record.formats.is_some()) {
            properties.set_some(&REMEMBERED, &self.formats)?;
        }
        properties.set_some(&FAILURES, &self.failures)?;
        if !chain::diff(&self.base, &key.values()?).is_empty() {
            return Err(ERROR_INVALID_DATA.into());
        }
        delete(&format!(r"{RECORDS}\{}", self.id))
    }
}

/// The noise suppression of Windows 11 24H2 is an ordinary effect that anybody can name.
fn cleaner_of_windows() -> Result<Option<String>> {
    for effect in Key::read(EFFECTS)?.map_or(Ok(Vec::new()), |key| key.keys())? {
        let server = Key::read(&format!(r"{CLASSES}\{effect}\InprocServer32"))?.and_then(|key| key.text(""));
        if server.is_some_and(|path| path.to_ascii_lowercase().ends_with(r"\voiceclarityapo.dll")) {
            return Ok(Some(effect));
        }
    }
    Ok(None)
}

fn register(dll: &Path) -> Result<()> {
    for (effect, name) in [
        (STREAM_EFFECT, "Hitpad Microphone, for a program"),
        (RAW_EFFECT, "Hitpad Microphone, without processing"),
        (ENDPOINT_EFFECT, "Hitpad Microphone, at the device"),
    ] {
        let id = chain::id(effect);
        let key = Key::create(&format!(r"{CLASSES}\{id}\InprocServer32"))?;
        key.set("", Some(&Value::text(&dll.to_string_lossy())))?;
        key.set("ThreadingModel", Some(&Value::text("Both")))?;
        let key = Key::create(&format!(r"{EFFECTS}\{id}"))?;
        for (value, text) in [
            ("FriendlyName", name),
            ("Copyright", "Apache-2.0"),
            // IAudioProcessingObject.
            ("APOInterface0", "{FD7F2B29-24D0-4B5C-B177-592C39F9CA10}"),
        ] {
            key.set(value, Some(&Value::text(text)))?;
        }
        for (value, number) in [
            ("MajorVersion", 1),
            ("MinorVersion", 0),
            // The same rate, frames and sample size on both sides.
            ("Flags", 14),
            ("MinInputConnections", 1),
            ("MaxInputConnections", 1),
            ("MinOutputConnections", 1),
            ("MaxOutputConnections", 1),
            ("MaxInstances", u32::MAX),
            ("NumAPOInterfaces", 1),
        ] {
            key.set(value, Some(&Value::number(number)))?;
        }
    }
    Ok(())
}

// ---- Remove ----

/// Without `mics` it goes from all of them, and nothing of ours is left.
pub fn remove(mics: &[String]) -> std::result::Result<(), Failure> {
    let folder = folder()?;
    let mut all = recorded()?;
    if mics.is_empty() {
        // Without a record too: somebody may have cleaned the registry.
        let known = Key::read(MICROPHONES)?.map_or(Ok(Vec::new()), |key| key.keys())?;
        all.extend(known.into_iter().filter(|mic| is_guid(mic)));
    } else {
        all = mics.to_vec();
    }
    all.sort();
    all.dedup();
    // One that fails must not keep the others.
    service::pause(|stopped| all.iter().map(|mic| take_back(mic)).fold(stopped, Result::and))?;
    for mic in &all {
        remove_file(&link(&folder, mic));
    }
    if recorded()?.is_empty() {
        clean_up(&folder)?;
    }
    Ok(())
}

/// The values become what they were. The service must not run meanwhile.
fn take_back(mic: &str) -> Result<()> {
    let record = Record::read(mic)?;
    let changes = record.as_ref().map_or(&[][..], |record| &record.changes);
    if let Some(now) = effects(mic)? {
        let was = chain::undo(&now, changes);
        if was != now {
            Key::change(&effects_of(mic))?.turn(&now, &was)?;
            if !chain::diff(&was, &effects(mic)?.unwrap_or_default()).is_empty() {
                return Err(ERROR_INVALID_DATA.into());
            }
        }
        if let Some(record) = &record {
            let (formats, failures) = kept_by_windows(mic)?;
            let formats = record
                .formats
                .as_ref()
                .and_then(|remembered| chain::undo_formats(&now, &was, changes, remembered, &formats));
            if formats.is_some() || failures != record.failures {
                let properties = Key::change(&properties_of(mic))?;
                formats.map_or(Ok(()), |formats| properties.set_some(&REMEMBERED, &formats))?;
                properties.set_some(&FAILURES, &record.failures)?;
            }
        }
    }
    delete(&format!(r"{RECORDS}\{mic}"))
}

/// No microphone names the DLL any more.
fn clean_up(folder: &Path) -> Result<()> {
    for effect in [STREAM_EFFECT, RAW_EFFECT, ENDPOINT_EFFECT].map(chain::id) {
        delete(&format!(r"{EFFECTS}\{effect}"))?;
        delete(&format!(r"{CLASSES}\{effect}"))?;
    }
    delete(RECORDS)?;
    if let Some(key) = Key::read(OURS)?
        && key.keys()?.is_empty()
        && key.values()?.0.is_empty()
    {
        delete(OURS)?;
    }
    remove_file(&folder.join(DLL));
    drop_old_files(folder);
    if std::fs::remove_dir(folder).is_err() {
        at_next_start(folder);
    }
    Ok(())
}

// ---- Files ----

/// A DLL that is in use cannot be written over, but it can be renamed. Streams that play now
/// keep the old one.
fn put_dll(folder: &Path, dll: &[u8]) -> Result<()> {
    let path = folder.join(DLL);
    if std::fs::read(&path).is_ok_and(|old| old == dll) {
        return Ok(());
    }
    let new = folder.join("hitpad_apo.new");
    std::fs::write(&new, dll)?;
    move_aside(&path)?;
    Ok(std::fs::rename(&new, &path)?)
}

fn move_aside(path: &Path) -> Result<()> {
    if !path.exists() {
        return Ok(());
    }
    for number in 0..100 {
        let old = path.with_extension(format!("old{number}"));
        if !old.exists() {
            return Ok(std::fs::rename(path, old)?);
        }
    }
    Err(ERROR_ALREADY_EXISTS.into())
}

fn put_link(path: &Path) -> Result<()> {
    if is_link(path) {
        return Ok(());
    }
    move_aside(path)?;
    let mut descriptor = PSECURITY_DESCRIPTOR::default();
    // SAFETY: Windows allocates the descriptor, `Owned` frees it after the file is made. The
    // handle goes to an owner at once.
    let mut file = unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(RIGHTS, SDDL_REVISION_1, &mut descriptor, None)?;
        let _descriptor = Owned::new(HLOCAL(descriptor.0));
        let rights = SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: descriptor.0,
            bInheritHandle: false.into(),
        };
        let name = HSTRING::from(path.as_os_str());
        let access = GENERIC_WRITE.0;
        let file = CreateFileW(
            &name,
            access,
            FILE_SHARE_NONE,
            Some(&rights),
            CREATE_NEW,
            FILE_ATTRIBUTE_NORMAL,
            None,
        )?;
        std::fs::File::from_raw_handle(file.0)
    };
    std::io::Write::write_all(&mut file, &blank())?;
    Ok(())
}

/// The audio engine lets go of a file a moment after the restart.
fn remove_file(path: &Path) {
    for _ in 0..20 {
        if !path.exists() || std::fs::remove_file(path).is_ok() {
            return;
        }
        std::thread::sleep(Duration::from_millis(250));
    }
    at_next_start(path);
}

fn drop_old_files(folder: &Path) {
    let Ok(files) = std::fs::read_dir(folder) else { return };
    for path in files.flatten().map(|file| file.path()) {
        let old =
            path.extension().is_some_and(|ext| ext == "new" || ext.to_string_lossy().starts_with("old"));
        if old {
            remove_file(&path);
        }
    }
}

fn at_next_start(path: &Path) {
    let path: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
    // SAFETY: the path ends with a zero and lives through the call.
    let _ = unsafe { MoveFileExW(PCWSTR(path.as_ptr()), None, MOVEFILE_DELAY_UNTIL_REBOOT) };
}

impl From<std::io::Error> for Failure {
    fn from(error: std::io::Error) -> Self {
        Self::System(error.into())
    }
}

impl From<Error> for Failure {
    fn from(error: Error) -> Self {
        Self::System(error)
    }
}

impl Failure {
    /// For the way through the exit code of a process. The codes of Windows are negative.
    pub fn code(&self) -> i32 {
        match self {
            Self::Cancelled => 1,
            Self::NoPayload => 2,
            Self::Unsupported => 3,
            Self::NoMicrophone => 4,
            Self::NotLoaded => 5,
            Self::System(error) => error.code().0,
        }
    }

    pub fn from_code(code: i32) -> std::result::Result<(), Self> {
        Err(match code {
            0 => return Ok(()),
            1 => Self::Cancelled,
            2 => Self::NoPayload,
            3 => Self::Unsupported,
            4 => Self::NoMicrophone,
            5 => Self::NotLoaded,
            other => Self::System(Error::from_hresult(HRESULT(other))),
        })
    }
}
