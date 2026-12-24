//! The part that runs as administrator: puts the effect into microphones and takes it out.
//!
//! What stood in the registry is written down before the first change, and files are there
//! before the registry names them and gone only after it has forgotten them. So wherever this
//! stops, the microphones work, and removing brings everything back.

use std::os::windows::ffi::OsStrExt;
use std::os::windows::io::FromRawHandle;
use std::path::{Path, PathBuf};
use std::time::Duration;

use kvak_dsp::link::{ENDPOINT_EFFECT, RAW_EFFECT, STREAM_EFFECT, VERSION, blank};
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

use super::probe::{Heard, Way, is_link, listen};
use super::registry::{Key, delete};
use super::{Failure, service};
use crate::virtual_mic::chain::{self, Change, Fx, Place, Value};

const MICROPHONES: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\MMDevices\Audio\Capture";
const CLASSES: &str = r"SOFTWARE\Classes\CLSID";
const EFFECTS: &str = r"SOFTWARE\Classes\AudioEngine\AudioProcessingObjects";
/// What stood in the registry before us, one key for each microphone.
const RECORDS: &str = r"SOFTWARE\kvak\Microphone";
const OURS: &str = r"SOFTWARE\kvak";
const DLL: &str = "kvak_apo.dll";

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
        Ok(path.join("Kvak Microphone"))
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
    /// The noise suppression of Windows in calls had to go.
    pub cleaner_lost: bool,
}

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
            cleaner_lost: key.number("CleanerLost") == Some(1),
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
        let key = Key::create(&path)?;
        key.set("Name", Some(&Value::text(&self.name)))?;
        key.set("Rights", Some(&Value::text(&self.rights)))?;
        key.set("Layout", Some(&Value::number(self.layout)))?;
        key.set("CleanerLost", Some(&Value::number(self.cleaner_lost as u32)))?;
        key.flush()
    }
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
struct Mic {
    id: String,
    device: String,
    link: PathBuf,
    plain: Option<Heard>,
    call: Option<Heard>,
    /// The effect with which Windows cleans calls, while we still hope to keep it.
    cleaner: Option<String>,
    fine: bool,
}

/// `names`: the microphones and what people call them.
pub fn install(names: &[(String, String)], dll: &[u8]) -> std::result::Result<(), Failure> {
    let folder = folder()?;
    std::fs::create_dir_all(&folder)?;
    put_dll(&folder, dll)?;
    register(&folder.join(DLL))?;
    let mut mics = Vec::new();
    for (id, _) in names {
        let link = link(&folder, id);
        put_link(&link)?;
        let device = format!("{{0.0.1.00000000}}.{id}");
        // With nothing of ours in the way yet, unless this is an update.
        let plain = listen(&device, &link, Way::Plain).ok().flatten();
        let call = listen(&device, &link, Way::Call).ok().flatten();
        mics.push(Mic { id: id.clone(), device, link, plain, call, cleaner: None, fine: false });
    }
    let result = join_all(&mut mics, names);
    // What did not work goes back, whatever the reason.
    let mut back = Ok(());
    let mut dirty = false;
    for mic in mics.iter().filter(|mic| result.is_err() || !mic.fine) {
        dirty = true;
        back = back.and(take_back(&mic.id));
        let _ = std::fs::remove_file(&mic.link);
    }
    if dirty {
        back = back.and(service::restart());
    }
    if recorded()?.is_empty() {
        clean_up(&folder)?;
    } else {
        drop_old_files(&folder);
    }
    back?;
    result?;
    if mics.iter().all(|mic| mic.fine) { Ok(()) } else { Err(Failure::NotLoaded) }
}

fn join_all(mics: &mut [Mic], names: &[(String, String)]) -> std::result::Result<(), Failure> {
    let cleaner = cleaner_of_windows()?;
    for (mic, (_, name)) in mics.iter_mut().zip(names) {
        let cleans = mic.call.as_ref().is_some_and(|heard| !heard.effects.is_empty());
        mic.cleaner = cleaner.clone().filter(|_| cleans);
        mic.cleaner = join(&mic.id, name, mic.cleaner.as_deref(), cleans)?;
    }
    service::restart()?;
    let mut again = false;
    for (mic, (_, name)) in mics.iter_mut().zip(names) {
        mic.fine = is_fine(mic)?;
        if mic.fine || mic.cleaner.is_none() {
            continue;
        }
        // Not together with the noise suppression of Windows, then. Calls matter more.
        join(&mic.id, name, None, true)?;
        again = true;
    }
    if again {
        service::restart()?;
        for mic in mics.iter_mut().filter(|mic| !mic.fine) {
            mic.cleaner = None;
            mic.fine = is_fine(mic)?;
        }
    }
    Ok(())
}

/// The effect is loaded, and the microphone gives sound if it did before.
fn is_fine(mic: &Mic) -> Result<bool> {
    let works = |way, before: &Option<Heard>| {
        let now = listen(&mic.device, &mic.link, way)?;
        // A closed microphone can be checked by nobody. The effect passes the voice in any case.
        Ok::<_, Error>(now.is_none_or(|now| {
            let was_alive = before.as_ref().is_some_and(|heard| heard.alive);
            let keeps =
                way != Way::Call || mic.cleaner.is_none() || before.as_ref().is_none_or(|b| now.keeps(b));
            now.reached && (now.alive || !was_alive) && keeps
        }))
    };
    Ok(works(Way::Plain, &mic.plain)? && works(Way::Call, &mic.call)?)
}

/// Gives back `cleaner` if there was room for it.
fn join(mic: &str, name: &str, cleaner: Option<&str>, cleans: bool) -> Result<Option<String>> {
    let old = Record::read(mic)?.unwrap_or_default();
    let key = Key::change(&effects_of(mic))?;
    let now = key.values()?;
    let base = chain::undo(&now, &old.changes);
    key.turn(&now, &base)?;
    let cleaner = cleaner.filter(|_| chain::has_room_for_cleaner(&base));
    let after = chain::install(&base, cleaner);
    let rights = || Key::read(&effects_of(mic))?.map_or(Ok(String::new()), |key| key.rights());
    let record = Record {
        name: name.into(),
        changes: chain::diff(&base, &after),
        rights: rights()?,
        layout: VERSION,
        cleaner_lost: cleans && cleaner.is_none() && !chain::has_calls(&base),
    };
    record.write(mic)?;
    key.turn(&base, &after)?;
    let stands = Key::read(&effects_of(mic))?.map_or(Ok(Fx::default()), |key| key.values())?;
    if !chain::diff(&after, &stands).is_empty() || rights()? != record.rights {
        return Err(ERROR_INVALID_DATA.into());
    }
    Ok(cleaner.map(str::to_owned))
}

/// Windows 11 has it as an ordinary effect that anybody can name.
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
        (STREAM_EFFECT, "Kvak Microphone, for a program"),
        (RAW_EFFECT, "Kvak Microphone, without processing"),
        (ENDPOINT_EFFECT, "Kvak Microphone, at the device"),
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
    let mut result = Ok(());
    for mic in &all {
        result = result.and(take_back(mic));
    }
    let result = result.and(service::restart());
    result?;
    for mic in &all {
        remove_file(&link(&folder, mic));
    }
    if recorded()?.is_empty() {
        clean_up(&folder)?;
    }
    Ok(())
}

/// The values become what they were. Takes effect with the next restart of the service.
fn take_back(mic: &str) -> Result<()> {
    let record = Record::read(mic)?.unwrap_or_default();
    if let Some(now) = effects(mic)? {
        let back = chain::undo(&now, &record.changes);
        if back != now {
            Key::change(&effects_of(mic))?.turn(&now, &back)?;
            if !chain::diff(&back, &effects(mic)?.unwrap_or_default()).is_empty() {
                return Err(ERROR_INVALID_DATA.into());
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
    let new = folder.join("kvak_apo.new");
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
