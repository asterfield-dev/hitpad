# The Virtual Microphone

Programs such as Discord take a voice from a microphone. To give them sounds as well, hitpad
needs a microphone of its own that it can play into. Each system gets one in its own way.
The code is in `crates/platform/src/virtual_mic`; the rest of the program sees one
interface with `detect`, `install`, `uninstall` and `listeners`.

| | macOS | Linux | Windows |
|:--|:--|:--|:--|
| What it is | `Hitpad.driver`, our own | two modules of PulseAudio or PipeWire | an effect in the real microphone, our own; else [VB-CABLE](https://vb-audio.com/Cable/) by VB-Audio |
| Who installs it | the person, with the password of an administrator | hitpad at every start | the person, as administrator; VB-CABLE with its own installer |
| Programs choose | Hitpad Microphone | Hitpad Microphone | the same microphone as always; else CABLE Output |
| hitpad plays into | `HitpadFeed_UID`, a hidden device | `hitpad_feed` | memory shared with the effect; else CABLE Input |
| When hitpad is closed | it stays, silent | it is gone | the microphone works as without us; CABLE Output is silent |

With a virtual microphone the voice reaches the others through hitpad. While hitpad is closed,
whoever listens to it hears silence. The effect on Windows is the other way round: the voice does
not pass through hitpad, only the sounds come from it.

## macOS

`crates/driver` is a plug-in of the audio server (AudioServerPlugIn), for macOS 11 and
later, Apple Silicon and Intel. It has two devices:

- **Hitpad Microphone** (`HitpadMicrophone_UID`), an input that programs see;
- **Hitpad Feed** (`HitpadFeed_UID`), an output that is hidden from the lists. hitpad finds it by
  its UID.

What is written into Feed is read from Microphone: 48 kHz, stereo, `f32`. Programs that
want another rate get it from the system. Each frame in the ring between them carries the
moment it belongs to, so a gap, a closed hitpad and an old lap of the ring all read as
silence.

The plug-in runs inside a process of the system, and a mistake in it breaks the sound of
every program. So:

- it has no dependencies, allocates no memory and has no code for a panic.
  `scripts/build-driver.sh` looks at the finished file and refuses it if `malloc`, `abort`
  or unwinding got in;
- it exports one symbol, `Hitpad_Create`;
- it reads no files and has no settings.

### Building and checking it

```sh
scripts/build-driver.sh           # dist/Hitpad.driver and dist/Hitpad.driver.sha256
scripts/build-driver.sh --check   # the same, then the harness
```

The harness (`crates/driver/harness/harness.c`) loads the bundle the way the audio server
does and acts as its host. It is written in C against the headers of the SDK, so that a
mistake in our own declarations cannot hide. **It installs nothing**, and it is the check
to run after any change in `crates/driver`.

### Installing it

The person presses **Install** in hitpad and enters the password of an administrator in the
dialog of the system. `crates/driver/install.sh` then runs as root:

1. The text of the script is built into the program, not read from disk.
2. It takes the files of the driver one by one from the app, copies them into a folder that
   only root can open, and compares the SHA-256 of each copy with the sums built into the
   program. A packaged hitpad installs only the driver it was built with.
3. It checks the signature of the copy and moves it to
   `/Library/Audio/Plug-Ins/HAL/Hitpad.driver`.
4. It restarts `coreaudiod`. The sound of all programs stops for about two seconds.

| Exit code | Meaning |
|:--|:--|
| 0 | done |
| 1 | no rights, or wrong arguments |
| 2 | the files could not be copied, or the signature is not valid; the driver of before stays |
| 3 | the driver is in place, but the audio server did not come back in 10 s: restart the computer |
| 4 | the files are not the ones of this build; the driver of before stays |

A build for development has no sums. It takes the driver from `HITPAD_DRIVER_DIR` or from
`dist/` and says in the terminal that it is not verified.

hitpad does not compare the version of the installed driver with its own. After a change in
the driver it has to be installed again.

### Removing it

**Settings → Devices → Uninstall**. Without hitpad:

```sh
sudo rm -rf /Library/Audio/Plug-Ins/HAL/Hitpad.driver
sudo killall coreaudiod
```

## Linux

At start hitpad loads two modules through `pactl`, and at exit it unloads them:

```text
module-null-sink      sink_name=hitpad_feed  norewinds=1
module-remap-source   source_name=hitpad_microphone  master=hitpad_feed.monitor
```

`norewinds` is for PulseAudio. Its null-sink makes sound for two seconds ahead while nobody plays
into it, and who begins to listen then would hear nothing for up to two seconds. With it that is
50 ms. A server too old to know the argument gets the module without it.

- It works with PulseAudio and with PipeWire through `pipewire-pulse`. `pactl` is in the
  package `pulseaudio-utils`, on Arch in `libpulse`.
- When the new device becomes the default one, hitpad puts the default of before back.
- When the sound server is restarted, the modules are gone, and hitpad loads them again.
- Two copies of hitpad share the modules. The last one to close unloads them.
- What a crash left behind is used or cleaned up at the next start. By hand:
  `pactl list short modules` and `pactl unload-module <number>`.

## Windows

Windows loads only kernel drivers signed by Microsoft. That takes a certificate for a company
and tests that hitpad cannot pay for, so there is no driver of ours. Instead hitpad adds its sounds
to the real microphone of the person, with an audio processing object (APO). That is an effect:
a DLL that the audio engine of Windows, `audiodg.exe`, loads for one microphone, as it does with
the noise suppression of a vendor. In Discord nothing has to be chosen.

`crates/apo` is the DLL, `crates/platform/src/virtual_mic/effect` puts it in place and takes it
out, `crates/dsp/src/link.rs` is the memory it shares with hitpad, and
`crates/engine/src/effect.rs` writes to it.

Where the effect does not work, VB-CABLE is left. It is a separate program: a button opens its
page, and the person downloads and installs it. hitpad finds the device by its name, "CABLE Input".
The installer of VB-CABLE is not in our packages, though its author
[allows that](https://vb-audio.com/Services/licensing.htm): it is closed, and it needs an
administrator and a restart either way. It is removed with its own installer, `VBCABLE_Setup`,
button **Remove Driver**.

What follows was measured on Windows 11 24H2 (build 26100) in a virtual machine, unless it says
otherwise.

### Our place among the effects

```text
microphone -> EFX -> MFX -> SFX -> program
             device  mode   stream
```

A microphone has three kinds of effects. EFX works once for the device, MFX once for each mode,
SFX once for each program. The modes that matter are *default*, *communications* (calls) and
*raw* (a program wants no processing).

A noise suppression removes everything that is not a voice, our sounds too. So ours has to come
after it, as close to the program as possible. In the registry a kind of effects is a list, and
**the first in the list is the last to work**. Ours goes first.

The DLL has three classes, one for each place:

| Class | Where | For |
|:--|:--|:--|
| stream | first in SFX | default streams and calls |
| raw | MFX for the raw mode | raw streams, where no vendor has an MFX. An SFX is never loaded for them |
| device | first in EFX | raw streams, where the MFX belongs to somebody else |

hitpad gives the sounds to the copy closest to the program and silence to the one at the device,
so nobody hears a sound twice.

**Effects of the vendor** stay and keep their order. A single effect (`,5` to `,7` of
`FxProperties`) would win over a list (`,13` to `,15`), so it moves into the list with us.
Effects in the places from before Windows 8.1 (`,1` and `,2`) are ignored by Windows as soon as
something new stands beside them, so they move too. If one effect of a list does not load, the
whole list is out, with ours in it. hitpad does not repair that, but it notices and takes its own
effect back.

**Calls.** On a microphone without effects for calls Windows 11 24H2 puts in its own noise
suppression, Voice Clarity. It leaves nothing of a sound added before it, and it goes away as
soon as anybody else has an effect for calls. hitpad tries in this order and keeps the first that
works:

1. Voice Clarity is named as the MFX for calls, and we stand after it. The voice is cleaned as
   before, the sounds are not touched.
2. Only our effect. The sounds are heard, but Windows no longer cleans the voice in calls, and
   the window has to say so.
3. Calls stay as they were. Whoever uses them hears the voice without the sounds.

Windows remembers the format of calls in two values among the `Properties` of the microphone. If
they stay while the effects change, calls do not open, or the audio engine crashes. So they are
deleted, and Windows finds them out again. Removing puts the old ones back if the effects are
the old ones too.

### Limits

- **Formats.** The effect works at the rate of the stream, 8 to 384 kHz, with `f32` or whole
  numbers. Two channels get the sound in stereo, one or many get both sides mixed. A format it
  does not know passes untouched.
- **Exclusive mode** passes all effects by. Such a program hears the voice without the sounds.
- **"Audio enhancements: Off"** in the settings of the microphone keeps our effect out as well.
  Windows sets it by itself after a few failures of any effect, counts them among the
  `Properties` of the microphone and sets it again at each of the next two hundred streams. hitpad
  shows that, and one press switches ours on again with a clean count. What was off before stays
  off.
- **An update** of Windows or of the sound driver may write these values anew, or give the
  microphone another number. hitpad compares with its record at every start and offers to put the
  effect back.
- **Several microphones** can have the effect at once. Each has a file of its own.
- **Bluetooth.** Headsets have the same chain in their call mode, with 8 to 32 kHz. hitpad no
  longer has to keep the microphone open itself. Nobody has tried it yet.
- **Arm64.** The audio engine there is made for Arm and does not load our x64 DLL. Until there is
  one for Arm64, VB-CABLE is what is left.
- **Windows 10** before 1803 has no lists of effects. VB-CABLE again.

### No signature

The DLL is not signed. Windows has a switch for that, `DisableProtectedAudioDG`, and other
programs of this kind set it. **hitpad does not.** On 24H2 the engine loads the DLL without it, also
after a restart of the computer. The switch belongs to the whole system: an engineer of
Microsoft [warned](https://www.freelists.org/post/wdmaudiodev/APO-filter-driver-virtual-audio-device-and-certification,1) that programs with PlayReady
DRM stop working with it. If another Windows refuses the DLL, hitpad takes it back and VB-CABLE is
left. The official way is a DLL signed in the Partner Center, with a certificate for a company.

### The memory between hitpad and the effect

`audiodg.exe` runs as LOCAL SERVICE in another session, and an ordinary program cannot make
memory that both see. So the two map the same file,
`%ProgramFiles%\Hitpad Microphone\{number of the microphone}.link`. The installer makes it with
rights for LOCAL SERVICE and for people at the computer. They can write into it, but not delete
it, lengthen it or change its rights.

For each stream there is a ring of stereo sound at the rate of that stream, one writer and one
reader. hitpad brings its 48 kHz to that rate and follows the clock of the microphone. The effect
writes back how loud the voice was before the sounds. hitpad ducks by that and does not open the
microphone.

A file has places for eight streams. The ninth passes the voice and gets the sounds as soon as
another one leaves. If the audio engine crashes, its places stay taken. So while hitpad plays, it
frees the place of a stream that has stood still for a second, and so does an installation. A
program that had its microphone on pause takes a new place when it goes on.

**The microphone works, whatever happens to hitpad.** While hitpad is closed, hangs, was killed
or is another version, and while the memory holds nonsense, each sample passes bit for bit. The
effect trusts nothing it reads: every index is cut to the size of the ring, the sum is limited,
what is not a number is silence. The worst that another program of this person can do through
the file is to play a sound into the microphone.

In `APOProcess` the rules of the audio thread hold: no memory, no locks, no waiting, no files, no
log, no panic. The file is mapped and its pages are locked before the stream starts.

### Building and checking it

```sh
scripts/build-apo.sh           # dist/hitpad_apo.dll
scripts/build-apo.sh --check   # the same, then the harness
```

It refuses a DLL with code for a panic inside. The harness (`crates/apo/examples/harness.rs`)
loads the file as the audio engine does and **installs nothing**. It runs on Windows and under
Wine: bit for bit without hitpad, sounds in all formats, a writer that vanishes, noise in the
memory, another version, no memory allocated, the time of a block.

`HITPAD_APO_DLL=<path> cargo build -p hitpad` puts the DLL into the program. A build for development
takes it from `dist`. Only this DLL can be installed, so nobody can swap it on the disk.

On a real Windows `scripts/check-apo.ps1` installs the effect, listens to the microphone in each
mode, removes it and compares the registry with what was there. A task of Windows puts everything
back even if the script is killed. Run it only where the person at the computer agreed: the sound
of all programs stops a few times.

### Installing it

The person presses **Turn on** and agrees to the question of Windows. hitpad starts itself once
more as administrator (`--microphone-effect install {number}`), and that copy:

1. listens to the microphone in all three modes, to know what worked before;
2. copies the DLL into `%ProgramFiles%\Hitpad Microphone` and registers its classes. A DLL in use is
   renamed, streams that play keep the old one;
3. writes what stood in the registry into `HKLM\SOFTWARE\hitpad\Microphone\{number}`, then puts
   the effect into `FxProperties` of the microphone. Windows Audio is stopped meanwhile, for it
   writes there too;
4. starts Windows Audio again. The sound of all programs stops for a second or two, and some have
   to open their microphone again;
5. listens again. If the effect did not load, or a mode that worked does not work any more,
   everything goes back and the person learns that it did not work.

Owner and rights of the keys of Windows are not changed.

### Removing it

**Settings → Devices → Turn off**, or uninstall hitpad. The uninstaller asks for an
administrator for this step. If that is refused the effect stays, and it only passes the voice.

Each value becomes what it was. What an update wrote after us stays, and only our entries go out
of it. "Audio enhancements: Off" goes only if it was not there before us, and the count of
failures is the one from before. The formats of calls are touched only if they came about with
our effect. By hand, as administrator:

```bat
hitpad.exe --microphone-effect remove
```

## Who is listening

`virtual_mic::listeners()` says which programs read the virtual microphone now. The first
page shows it, so that a person sees at once that Discord is set up. On macOS the names are
known from 14.2 on; before it, only that somebody listens.

`virtual_mic::watch()` tells when the first one begins and when the last one has left. The voice
goes through hitpad only in between, see [architecture.md](architecture.md#devices). In the tray
the microphone is closed: there is no orange dot in the menu bar of macOS, and a Bluetooth headset
keeps its good sound. While nobody listens nothing is polled, the systems report by themselves:

- **macOS.** Core Audio has `kAudioDevicePropertyDeviceIsRunningSomewhere` for each device and
  sends a notice when it changes. hitpad plays into Hitpad Feed, which is another device, so Hitpad
  Microphone runs only while somebody reads it. This needs nothing from the driver and works in
  every version of macOS.
- **Linux.** hitpad has a connection of its own to the sound server and gets a notice about each
  program that begins to record, pauses or ends (`virtual_mic/pulse.rs`). `pactl subscribe`
  would do the same as a second process with 2 MB of memory. Who records from the monitor of
  `hitpad_feed` counts too. A program that speaks JACK is not in the list of the server, so a
  microphone that runs while nobody is listed counts as well, without a name. When such a
  program leaves, PipeWire is silent: while the microphone is awake hitpad looks every 10 s.
  After a restart of the server nobody can tell until the modules are there again. That counts
  as "somebody listens", so the engine opens the devices, notices the loss, and hitpad loads the
  modules.
- **Windows with VB-CABLE.** Nobody is asked yet, and the voice goes through hitpad all the time.
  The effect has the voice in its microphone anyway and does not need this.

To look at it without hitpad: `cargo run -p hitpad-platform --example platform -- --listen`.
