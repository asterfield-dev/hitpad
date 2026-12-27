# Architecture

hitpad plays a sound into your headphones and, mixed with your voice, into a virtual
microphone that other programs listen to. What the code is judged by, in this order:
little memory, a sound that starts the moment a tile is pressed, a window that needs no
manual.

## Crates

| Crate | What it does | Depends on |
|:--|:--|:--|
| `hitpad-dsp` | loudness, resampler, ducker, limiter, queues, bridges between devices | nothing |
| `hitpad-library` | the model of a sound and of the settings, import of files, storage | `hitpad-dsp`, symphonia, opus-decoder, serde |
| `hitpad-engine` | devices, mixer, voices, reading from disk | `hitpad-dsp`; cpal on Windows and Linux, Core Audio on macOS |
| `hitpad-platform` | virtual microphone, hotkeys, start at login, single instance, commands, updates | the system; `hitpad-dsp` on Windows |
| `hitpad-driver` | the virtual microphone for macOS, a plug-in of the audio server | the system |
| `hitpad-apo` | the effect in the microphone on Windows, loaded by the audio engine | `hitpad-dsp` |
| `hitpad` in `crates/app` | the window in [Slint](https://slint.dev) and the controller that ties the rest together | all but `hitpad-driver` and `hitpad-apo` |

`hitpad-library`, `hitpad-engine` and `hitpad-platform` do not know about each other. Only
`crates/app` joins them: it takes a `Sound` of the library and hands a `Voice` to the
engine.

The public surface of each is in one place: `crates/engine/src/lib.rs`,
`crates/library/src/lib.rs` with `model.rs`, `crates/platform/src/lib.rs`.

## The way of the sound

```text
mp3, ogg, m4a, mp4 ... --import--> sounds/<id>.wav (48 kHz, 16 bit, 1 or 2 channels)

sounds/<id>.wav --hitpad-io--> queue of a voice --> bus
                                                   |
                 +---------------------------------+
                 |                                 |
                 v                                 v
        your volume ("Me")               ducking, volume ("Others")
                 |                                 |
                 |                microphone ----> +
                 v                                 v
              limiter                           limiter
                 |                                 |
                 v                                 v
            headphones                     virtual microphone
```

- **One format inside**: 48 kHz, `f32`, interleaved stereo. The rate and the format of
  other people's devices are never changed; a resampler adapts to them.
- **Two buses.** `Route::Everyone` goes both ways, `Route::OnlyMe` (listening in the
  editor) only to the headphones.
- **Your headphones** get the sounds without ducking, unless "Quiet them down in my
  headphones too" is on. "Hear the same as others" puts the exact mix of the others there,
  your voice included. The multiplication is in one function, `Mixer::combine`.
- **The microphone** also feeds the speech detector, before the switch that mutes it for
  the others.
- **The slider of a volume** goes from 0 to 1, and the gain is its square.

A file is never read whole. `hitpad-io` keeps a queue of 0.34 s for each voice and refills
it every 75 ms. The first 85 ms are read before the voice starts, so a sound begins in the
next callback of the device. Of sounds that start together all are read before the first one starts.
32 voices can sound at once.

## Threads

| Thread | What it does |
|:--|:--|
| main | the window and the controller (`crates/app/src/app.rs`) |
| `hitpad-io` | decides what a press does, reads files, frees what has finished playing |
| `hitpad-control` | opens and closes devices, retries, follows the default device |
| the callback of the leading device | runs the mixer |
| the callbacks of the other devices | move samples to and from the mixer through bridges |
| `hitpad-effect` | Windows: runs the mixer for the effect in the microphone while sounds play, by the clock of the computer. The rules of a callback hold for it |
| `hitpad-links` | beside it: finds programs that begin to listen and frees what those that left had |
| `hitpad-ears` | is told by the system when a program begins to listen to the virtual microphone, and passes that to `hitpad-control` |

`hitpad-io`, `hitpad-control` and `hitpad-ears` sleep when there is nothing to do.

### Rules of the audio thread

What runs in a callback of a device must not:

- allocate or free memory. What has finished playing travels to `hitpad-io` and is dropped
  there;
- take a lock or wait. Parameters come in and meters go out through atomics and lock-free
  queues;
- write to a log or a file;
- panic.

The driver has a stricter form of the same rules, see [driver.md](driver.md#macos).

## Devices

The mixer runs in the callback of one device, the leading one: the virtual microphone if
it is open, which keeps the delay of the voice lowest; else the headphones; else the
microphone, when only the meters are needed. The others are connected through
`hitpad_dsp::bridge`, which evens out the difference between their clocks.

What is open when is decided by one function, `plan` in `crates/engine/src/control.rs`:

- **The headphones** open for a sound and close 30 s after the last one.
- **While another program listens to the virtual microphone**, it and your microphone are
  open, and for 60 s after the last one has left: a game with push-to-talk may open it for
  every phrase. "Hear the same as others" keeps them open too. The system tells when somebody
  begins and leaves, see [driver.md](driver.md#who-is-listening). When it cannot tell, that
  counts as "somebody listens": silence for the others is worse than an open microphone.
- **While nobody listens**, or there is no virtual microphone, your microphone opens only when
  something needs it: ducking in your own headphones, "Match my voice", or a page with a
  meter. A Bluetooth headset with an open microphone switches to its call mode and spoils
  the sound, so it is not opened without a reason. In the tray nothing is open, and none of
  the audio threads runs.
- **A call that begins while a sound plays** goes on in the headphones. They lead until the
  virtual microphone asks for sound at a steady pace, then they take the sound from it. Their
  stream stays the same, see `Headphones` in `crates/engine/src/pump.rs`. What is left is a
  pause with soft edges in which the bridge fills, 15 to 20 ms with PipeWire.
- **The effect on Windows** does not carry the voice. It gets the sounds while they play, and
  this does not depend on who listens.
- A device that is gone is retried after 0.5, 1, 2 and then every 5 s. When the default
  device of the system changes, hitpad moves to the new one.
- **On Linux** the sound server does not end the stream of a device that is gone but moves it to
  another one. For a microphone that can be Hitpad Microphone, a loop in the call. So while
  something is open, hitpad asks once a second for the list of devices and closes a stream whose
  device is not in it.

## Loudness

On import the sound is measured by ITU-R BS.1770-4: integrated loudness in LUFS and the true
peak. The file stays as it is. The gain is counted at every start of the sound from the
target in the settings, −18 LUFS by default. It stays between −30 and +18 dB, and a quiet
sound with a high peak is raised only until the limiter has 3 dB of it to take off. A gain
set by hand in the editor is added on top.

## Ducking

The detector looks at the band of speech, 120 to 3400 Hz, every 5 ms. Its threshold stands
above the noise of the room and, when the sounds play through speakers, above their echo in
the microphone, so that hitpad does not duck its own sounds. The presets are 6, 12 and 24 dB,
in `crates/app/src/prefs.rs`.

## Storage

Everything is in one folder:

| System | Folder |
|:--|:--|
| macOS | `~/Library/Application Support/hitpad` |
| Windows | `%APPDATA%\hitpad` |
| Linux | `$XDG_DATA_HOME/hitpad`, usually `~/.local/share/hitpad` |

`HITPAD_HOME` names another one. On Windows and Linux a folder `hitpad-data` next to the
program makes it portable: the data stays there.

| File | What it holds |
|:--|:--|
| `library.json` | sounds, groups, their order |
| `settings.json` | settings |
| `sounds/<id>.wav`, `sounds/<id>.peaks` | the sound and its wave for the editor |
| `trash/` | sounds just deleted, for "Undo" |
| `tmp/` | files being imported |
| `update/` | a new version that waits to be installed, and `state.json`: when GitHub was asked and what came of it |
| `library.lock` | held while hitpad runs, so that two copies do not write to one library |

`crates/library/src/model.rs` is the source of truth for the fields. Every field has a
default, so a newer hitpad reads an older file. A file that cannot be read is kept beside as
a backup, and the list of sounds is put together again from `sounds/`.

## Commands and the single instance

The first copy of hitpad listens on a Unix socket that only you can open; on Windows it is
TCP on 127.0.0.1 with a random token, kept in a file next to the data. A second start hands its
command over and exits. The protocol is lines of JSON,
`crates/platform/src/instance/protocol.rs`.

What the commands are is in [commands.md](commands.md), how they are done in `crates/app/src/cli`:

- `client` asks: it finds the running hitpad or starts it in the tray, waits for it and prints the
  answer. `serve` answers. A request has a thread of its own, reads and measures files there, and
  goes to the main thread only for the state.
- `fields` is the table of the fields of a sound and of the settings. A field added to
  `model.rs` and not to this table fails a test.
- `watch` compares and sends only while somebody watches, and never waits for a reader.
- `shot` and `theme` fill a window that is never shown: Slint asks the system for a window on the
  next turn of its loop, and by then this one is gone.

## Updates

`crates/platform/src/update` knows how, `crates/app/src/update.rs` decides when.

1. Once a day hitpad asks GitHub for the newest version. It runs the `curl` of the system for that:
   there is no code for the network in the program, and in the tray none of it takes memory. With
   **Betas** off it hears of stable versions only, through the page that leads to the latest one;
   with it on it reads the list of releases and takes the newest of all. Until the person chooses,
   the switch is on in a pre-release and off in a stable version. A beta with it off waits for a
   stable version newer than itself and never goes back to an older one.
2. The file is downloaded slowly, so that a call on the same line does not suffer, and checked
   against the key in `assets/update.pub`. The name with the version in it is signed too, so an old
   file does not pass for a new one. Then it is unpacked beside the data.
3. It is installed as the last thing a closing hitpad does, when the devices, the socket and the lock
   are free. That happens when the person closes hitpad, presses **Update now**, or when hitpad rests
   in the tray: no window, no sound, no program listens to the microphone. In the last two cases it
   starts again.

On macOS the new program takes the place of the old one by a rename. On Windows the installer does it
with `/S`, on Linux the `install.sh` of the archive. A copy that did not come this way (portable, a
package, a build of one's own) only says that there is a new version. So does a program on macOS
that another team has signed, because macOS would ask for the microphone again.

A version that failed once is not tried again by itself: the window says why and leaves it to the
person. `hitpad quit` never installs anything, for installers send it. The virtual microphone is not
part of it: a new driver needs a password.

## The window

- `crates/app/ui` is Slint: `kit` holds the parts, `screens` puts screens together from
  them, `theme.slint` is the only file with colours. How it looks and why:
  [design.md](design.md).
- `crates/app/src/shell` knows what differs between the systems: the tray, the place of the
  mini panel, the title bar. The rest of the app sees only `shell/mod.rs`.
- The window is drawn in software through a changed copy of softbuffer:
  [`vendor/softbuffer/HITPAD.md`](../vendor/softbuffer/HITPAD.md). On macOS it
  halves the memory of the window and repaints only what changed.
- In the tray there is no window at all, so only the engine takes memory.
- Errors of the other crates come as an `enum`, and the window finds the words for them.
  Their `Display` is English and goes to the terminal.

## Dependencies

A new crate has to earn its place: first the standard library, then a hundred lines of our
own, then a crate with the features that are not needed turned off.
