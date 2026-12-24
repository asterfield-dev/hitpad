# The Virtual Microphone

Programs such as Discord take a voice from a microphone. To give them sounds as well, kvak
needs a microphone of its own that it can play into. Each system gets one in its own way.
The code is in `crates/platform/src/virtual_mic`; the rest of the program sees one
interface with `detect`, `install`, `uninstall` and `listeners`.

| | macOS | Linux | Windows |
|:--|:--|:--|:--|
| What it is | `Kvak.driver`, our own | two modules of PulseAudio or PipeWire | [VB-CABLE](https://vb-audio.com/Cable/) by VB-Audio |
| Who installs it | the person, with the password of an administrator | kvak at every start | the person, with VB-Audio's installer |
| Others choose | Kvak Microphone | Kvak Microphone | CABLE Output |
| kvak plays into | `KvakFeed_UID`, a hidden device | `kvak_feed` | CABLE Input |
| It stays when kvak is closed | yes, silent | no | yes, silent |

On every system the voice reaches the others through kvak. While kvak is closed, whoever
listens to the virtual microphone hears silence.

## macOS

`crates/driver` is a plug-in of the audio server (AudioServerPlugIn), for macOS 11 and
later, Apple Silicon and Intel. It has two devices:

- **Kvak Microphone** (`KvakMicrophone_UID`), an input that programs see;
- **Kvak Feed** (`KvakFeed_UID`), an output that is hidden from the lists. kvak finds it by
  its UID.

What is written into Feed is read from Microphone: 48 kHz, stereo, `f32`. Programs that
want another rate get it from the system. Each frame in the ring between them carries the
moment it belongs to, so a gap, a closed kvak and an old lap of the ring all read as
silence.

The plug-in runs inside a process of the system, and a mistake in it breaks the sound of
every program. So:

- it has no dependencies, allocates no memory and has no code for a panic.
  `scripts/build-driver.sh` looks at the finished file and refuses it if `malloc`, `abort`
  or unwinding got in;
- it exports one symbol, `Kvak_Create`;
- it reads no files and has no settings.

### Building and checking it

```sh
scripts/build-driver.sh           # dist/Kvak.driver and dist/Kvak.driver.sha256
scripts/build-driver.sh --check   # the same, then the harness
```

The harness (`crates/driver/harness/harness.c`) loads the bundle the way the audio server
does and acts as its host. It is written in C against the headers of the SDK, so that a
mistake in our own declarations cannot hide. **It installs nothing**, and it is the check
to run after any change in `crates/driver`.

### Installing it

The person presses **Install** in kvak and enters the password of an administrator in the
dialog of the system. `crates/driver/install.sh` then runs as root:

1. The text of the script is built into the program, not read from disk.
2. It takes the files of the driver one by one from the app, copies them into a folder that
   only root can open, and compares the SHA-256 of each copy with the sums built into the
   program. A packaged kvak installs only the driver it was built with.
3. It checks the signature of the copy and moves it to
   `/Library/Audio/Plug-Ins/HAL/Kvak.driver`.
4. It restarts `coreaudiod`. The sound of all programs stops for about two seconds.

| Exit code | Meaning |
|:--|:--|
| 0 | done |
| 1 | no rights, or wrong arguments |
| 2 | the files could not be copied, or the signature is not valid; the driver of before stays |
| 3 | the driver is in place, but the audio server did not come back in 10 s: restart the computer |
| 4 | the files are not the ones of this build; the driver of before stays |

A build for development has no sums. It takes the driver from `KVAK_DRIVER_DIR` or from
`dist/` and says in the terminal that it is not verified.

kvak does not compare the version of the installed driver with its own. After a change in
the driver it has to be installed again.

### Removing it

**Settings → Devices → Uninstall**. Without kvak:

```sh
sudo rm -rf /Library/Audio/Plug-Ins/HAL/Kvak.driver
sudo killall coreaudiod
```

## Linux

At start kvak loads two modules through `pactl`, and at exit it unloads them:

```text
module-null-sink      sink_name=kvak_feed
module-remap-source   source_name=kvak_microphone  master=kvak_feed.monitor
```

- It works with PulseAudio and with PipeWire through `pipewire-pulse`. `pactl` is in the
  package `pulseaudio-utils`, on Arch in `libpulse`.
- When the new device becomes the default one, kvak puts the default of before back.
- When the sound server is restarted, the modules are gone, and kvak loads them again.
- Two copies of kvak share the modules. The last one to close unloads them.
- What a crash left behind is used or cleaned up at the next start. By hand:
  `pactl list short modules` and `pactl unload-module <number>`.

## Windows

Windows loads only drivers signed by Microsoft, and kvak has none. VB-CABLE is a separate
program: kvak opens its page, and the person downloads and installs it. kvak finds the
device by its name, "CABLE Input". The installer of VB-CABLE is not in our packages, though its
author [allows that](https://vb-audio.com/Services/licensing.htm): it is closed, and it needs an
administrator and a restart either way.

It is removed with its own installer, `VBCABLE_Setup`, button **Remove Driver**.

## Who is listening

`virtual_mic::listeners()` says which programs read the virtual microphone now. The first
page shows it, so that a person sees at once that Discord is set up. On macOS the names are
known from 14.2 on; before it, only that somebody listens.
