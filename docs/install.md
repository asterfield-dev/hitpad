# Installing and setting up

What [`README.md`](../README.md) leaves out: the files, what the system says about them, the virtual
microphone and what does not work.

## The files

The script takes the newest release from GitHub, compares it with its checksums and puts hitpad
into your own user folder, on macOS into **Applications**. It asks for no administrator rights.

Or take a file from the [releases](https://github.com/asterfield-dev/hitpad/releases):

| System | File | Needs |
|:--|:--|:--|
| macOS | `hitpad-<version>.dmg` | macOS 11 or later, Apple Silicon or Intel |
| Windows | `hitpad-<version>-windows-x64-setup.exe`, or `-portable.zip` to run without installing | Windows 10 or later, 64-bit |
| Linux | `hitpad-<version>-linux-x86_64.tar.gz`, unpack and run `./install.sh` | glibc 2.35 or later, PipeWire or PulseAudio, `pactl` |

On macOS open the image and double-click hitpad: its window puts the program into
**Applications** and starts it from there. Dragging it to the folder works too. The installer for
Windows opens the same window. On Windows and Linux hitpad goes into your own user folder and needs
no administrator rights.

The files are not signed with a paid certificate, so the system warns once about those that a
browser downloaded. On macOS allow the app in **System Settings → Privacy & Security → Open
Anyway**. On Windows press **More info → Run anyway**. For the same reason a new version on macOS
waits until you press **Update now**, and macOS may ask for the microphone again after it.

hitpad updates itself to releases. To try what is new earlier, turn on **Settings → App → Betas**,
or install a beta from its page: a beta then takes the next betas by itself, until you turn the
switch off.

## The command

A command starts hitpad in the tray when it is not running. All of them are in
[commands.md](commands.md).

| System | Where `hitpad` is |
|:--|:--|
| macOS | `/Applications/hitpad.app/Contents/MacOS/hitpad`; as `hitpad` after the script, if `~/.local/bin` is in `PATH` |
| Windows | `%LOCALAPPDATA%\Programs\hitpad\hitpad.exe` |
| Linux | `~/.local/bin/hitpad` |

## The virtual microphone

The first page of hitpad asks for your microphone and headphones and sets up the virtual
microphone, the device that other programs listen to. More about it is in [driver.md](driver.md).

| System | Virtual microphone | What you do |
|:--|:--|:--|
| macOS | a driver that comes with hitpad | press **Install** and enter your password; the sound of all programs stops for about two seconds |
| Windows | your own microphone, hitpad adds the sounds to it | press **Turn on** and agree to the question of Windows; the sound of all programs stops for a second or two |
| Linux | a device that hitpad adds to PipeWire or PulseAudio while it runs | nothing |

In OBS, a game or another call, choose the same microphone. Keep hitpad running: your voice
goes through it, so without it the others hear silence. On Windows only the sounds come from
hitpad, and your voice is there without it too.

Voice messages in Telegram for macOS do not follow the microphone chosen in its settings, that one is
for calls. They record the input of the system: for them choose **Hitpad Microphone** in **System
Settings → Sound → Input**, and your own microphone again when you close hitpad.

If Windows does not take the effect, hitpad offers [VB-CABLE](https://vb-audio.com/Cable/), a free
program by VB-Audio. Then the input device in Discord is **CABLE Output**.

## Hotkeys

No hotkeys are set at first. A sound gets one in its editor; the ones for stopping
everything, the microphone, the ducking, the window and the mini panel are in
**Settings → Hotkeys**. They work while another program is in front. Letters and digits
need Ctrl, Alt or ⌘ (Win); F1 to F24 and the numpad work alone.

The two buttons at the side of the mouse work too, alone or with Ctrl, Alt, Shift or ⌘ (Win): press
one while the field waits for a key. They are called Mouse 4 and Mouse 5. A key that is a hotkey
comes to hitpad alone, but a button also reaches the program under the pointer: a browser goes back
a page as it always does.

In the window, start typing to search and press Enter to play what was found. The arrows
move between tiles, F2 edits a sound, Delete removes it.

## Limits

- Wayland does not let a program listen for keys pressed in other windows. Bind the
  commands above to keys in the settings of your desktop.
- GNOME shows tray icons only with an extension, such as AppIndicator.
- On Windows a program that takes the microphone for itself alone (exclusive mode) gets your
  voice without the sounds. On Arm64 and on Windows 10 before 1803 hitpad needs VB-CABLE.
- AAC sound with more than two channels is not supported.
- A file can be up to three hours long.
