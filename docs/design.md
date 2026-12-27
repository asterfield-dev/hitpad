# Design

The window belongs to the Asterfield family: ranky, framy and maply are its nearest kin. The
main scene is a call or a game. A hand reaches for a sound and has one second. What does not
help to hit the right tile leaves the main screen.

## Look

- **One hue.** The field is the colour of the mark. Everything else is a step between the field
  and the ink. There is no second colour: no green for "on", no red for "delete".
- **Solid means now.** A block of ink with letters in the colour of the field marks what is
  chosen, on or playing. A screen has few of them. When a sound plays, its tile is the
  strongest thing on the screen.
- **Square cells, 2 px apart.** No radius, no shadow, no line round a cell. The gap is the
  field showing through. Groups of cells stand 12 px apart.
- **Two faces.** Sofia Sans Extra Condensed Bold for names of sounds, numbers and titles,
  Sofia Sans for the rest. `scripts/fonts.py` cuts both. They have no Vietnamese, Chinese,
  Japanese or Korean letters: in those languages every text is in the font of the system,
  so that no word mixes two fonts.
- **Icons** are filled, with straight edges on a 20 px grid, as in framy.
- **The system keeps what is its own**: the traffic lights, the corners of the window, file
  dialogs, the menu bar of macOS. Context menus are ours everywhere, `ui/style/menu.slint`: Slint
  would give them to the system, and `shell::select_backend` tells it not to. The one exception is
  the menu of the tray icon on Linux, which the desktop draws.
- Sentence case. Verbs on buttons: "Add", "Install". Only the labels of sections are in capitals.
- Text has a contrast of at least 4.5:1 on its ground, a target is at least 28 px high.

### Colours

`ui/theme.slint` is the only file with colours. The theme follows the system unless the person
picks one: Dark, Light, or Color, the field of the mark with white ink.

| Step | What it is | Dark | Light | Color |
|---|---|---|---|---|
| `field` | the window | #15133A | #DCDAF7 | #443CB0 |
| `deep` | a cell | #25254B | #C8C7E7 | #312B7F |
| `lift` | a cell under the pointer; the filled part of a volume; the key on a tile | #323359 | #B9B8DB | #3A3497 |
| `line` | a cell pressed; the unlit part of a meter | #414168 | #A8A8CD | #5C5EBF |
| `ink` | text, icons | #DCDAF7 | #1B1850 | #FFFFFF |
| `muted` | second lines, units, hints | #A8A8C9 | #434578 | #CCD0EF |
| `faint` | what is turned off | `muted` at 55% | | |
| `solid` | the block of what is chosen, on or playing | #B3AEEF | #443CB0 | #FFFFFF |
| `on-solid` | text on it | #15133A | #DCDAF7 | #443CB0 |
| `solid-over`, `solid-down` | a solid button under the pointer and pressed | #C7C3F3, #DCDAF7 | #352E93, #1B1850 | #DCDAF7, #CCD0EF |
| `veil` | over the window under a sheet | #0A0920, 72% | #1B1850, 40% | #1E1A56, 72% |

### Sizes

| | |
|---|---|
| Gap between cells / between groups / edge of the window | 2 / 12 / 12 px |
| Row of the header, buttons, fields | 36 px |
| Header of the window | 60 px; 56 on macOS, in line with the traffic lights |
| Cell of the bottom bar, row of the settings | 48 px |
| Tile | at least 160 × 84 px; compact 132 × 56; mini panel 62 high. They grow to fill whole rows |
| Name of a tile | 22 px display; compact 18 |
| Number | 24 px display |
| Title of a page | 28 px display |
| Text / second line / section | 14 / 12.5 / 11.5 px, sections in capitals, spaced by 8% |

## Motion

The rhythm is the one of the family's motion kit. There are four durations and four curves, and
no other number.

| | | |
|---|---|---|
| `xs` | 100 ms | a thing leaving, a colour, a hint |
| `s` | 170 ms | a small thing coming in |
| `m` | 220 ms | a block moving, a number rolling |
| `l` | 300 ms | a sheet, a panel, a whole form |

`ease` (.2,.8,.2,1) for coming in and moving, `out` (.32,0,.75,.45) for leaving,
`spring` (.28,1.12,.42,1) for a thing with weight, `tick` (.25,1.08,.46,1) for digits.

- **The block of a choice travels.** It lies over the option chosen and moves to the next one in
  `m`. Inside it is a copy of the options in the colour of the field, so a word changes colour
  exactly at the edge of the block. Tabs, groups, modes, themes and pages of the settings all
  choose this way.
- **A playing tile fills** from left to right with a solid block, and its text turns the same
  way. When the sound ends, the block comes to the very edge and then goes in `xs`. When somebody
  stops it, the block goes from where it was. The wave in the editor does the same.
- **A number rolls** digit by digit in `m`: percents, decibels, durations in the editor.
- **Cells rise** when a list appears or changes: 6 px up and from transparent in `s`, each 12 ms
  after the one before, none later than 72 ms.
- **A page of the settings** comes from below or from above, from where its name stands in the
  list, 14 px in `m`. **A sheet** rises
  16 px in `m`. **A toast** 12 px in `m`, and leaves in `s`. **A tip** 4 px in `xs`.
- **A list comes from under its field** like a curtain in `m`, and grows to the width of its longest
  name on the way: to the right, and to the left with what does not fit there. The rows stand in
  their places from the first frame. It goes back in `xs`. The chevron turns over in `s`.
- **The details of a row** come from under it the same way in `m` and push down what is below. They
  go back in `s`. The chevron turns over, as in a list.
- **The bars of a wave grow** from the middle line when the file is ready, one after another
  from left to right within `m`.
- **A refused press shakes** the cell: 4 px left, right and back in `s`.
- Under the pointer only colours change, in `xs`.
- Nothing moves by itself but meters, progress and the dots of the drop screen. An idle window
  draws no frames.
- "Less motion" makes every duration zero.

## Parts

All in `ui/kit`. Screens are put together from them and hold no colours or numbers of their own.

- **Cell**: a square of `deep`, `lift` under the pointer. The base of the rest.
- **Choice**: cells in a line or a column with the travelling block; an icon, a word, a count.
- **Button**: a cell with a word; `main` is solid, one per screen. **Icon button**: a square.
- **Level**: a volume as a cell. The left part up to the value is `lift` and stands on a 3 px
  line of ink, so nothing ever crosses the text; the name is on the left, the number on the
  right. While it is dragged the left part is solid and turns the text. Wheel, arrows, a double
  click for the usual value.
- **Slider** for the settings: the same cell, lower.
- **Toggle**: a square knob in a rectangle, 36 × 20; on is solid.
- **Meter**: bars of 4 px, 2 px apart.
- **Field**, **drop-down**, **hotkey**: cells with a text; the one in focus has a 2 px edge of ink.
  Under a hotkey that something else has too stands its name and a **link**, "Unbind the others".
- **Number**: a field for typing after a click, and a handle before it: a pull to the right or up and
  the wheel change it by a step. The wheel is for the number only when the pointer was moved onto it.
  One that a scrolling page has brought under the pointer lets the page go on.
- **Row** of the settings: a cell with a name, a second line and a control on the right. One that
  opens has an arrow: down while it is closed, up while it is open.
- **Notice**: a solid strip with one action. **Toast**: a solid cell at the bottom. It waits while the
  pointer is over it, and two seconds more.

## Main screen (900 × 600, at least 640 × 420)

- **Header**: groups with their counts ("All", "Favorites", own, "+"), search (Ctrl/Cmd+F;
  typing in the window searches at once), tiles or list, mini panel, settings, "Add".
  When groups do not fit they scroll, and the chosen one stays in sight.
- **Tiles** fill the width: the name on top in up to two lines, the duration below, the key in
  the lower right corner on `lift`, touching the edges of the tile. A low tile has the name and
  the key in one line and no duration. A press plays. A right click
  has "Play only to me", "Edit", "Add to favorites", "Move to group", "Show file", "Delete"; a
  deleted sound comes back with "Undo" in the toast. In the list a row is 44 px high and also
  shows the volume and the mode.
- **With Shift** a press does not play but chooses: the tile gets an edge and a check mark in
  solid. When Shift goes up, all that was chosen starts in the same moment. When the window loses
  the keyboard first, nothing plays.
- **To another place or group** a sound is carried by a handle, which comes into the upper right
  corner of the tile under the pointer. Only by the handle: anywhere else a press plays at once and
  cannot wait to see where the hand goes, and a mere click on the handle plays too. A bar of ink
  shows the gap it would go to, an edge the group. "Favorites" adds it there, "All" takes it out of
  the group shown. Esc gives it up. While a search is on there is no handle: found sounds have an
  order of their own.
- **A press on the key** of a tile asks for another one, right there. When something else has the
  new one too, a toast says so and offers "Unbind the others".
- **Bottom bar**: the microphone with its meter, the ducking with its depth, "Me", "Others",
  "Stop". "Stop" is solid while something plays and faint otherwise.
- **Empty**: a field of dots, "Drop a sound or a video here" and "Add".
- **Files over the window**: the dots cover the window, and rings run through them from the
  place where the files are held.
- **Notice** above the tiles until others can hear: "Others can't hear you through hitpad yet"
  and "Install".

## Editor

A sheet over the main screen, open at once while the file is still being prepared.

- **Wave**, the whole width, 140 px or what the window leaves: bars of 2 px, 1 px apart, cut
  parts faint. The part that was played is a solid block, the bars in it take the colour of the
  field. The handles of the start and the end are blocks of ink. Two handles above draw the
  fades. A click plays from there, and a handle let go plays what it changed. Below: "Play"
  (only you hear it; the space key, whatever was pressed last, but not while the name is typed),
  the time, "Remove silence" with what it did ("1.2 s of silence removed"), "Reset".
- **Left**: name, group, hotkey. **Right**: the volume from −24 to +12 dB, "Even out the
  volume" with "Was −9.3 LUFS, will be −18", the fades in ms, tied to the handles on the wave.
- **Under both**, the whole width: what a second press does, with one line on what the chosen
  mode means, then "Repeat in a loop" and "Stop other sounds".
- **Bottom**: "Cancel", "Add" (Enter). In a queue also "Skip" and "Add all with these settings",
  and "2 of 7" in the title. When a file cannot be read, "Choose another file" is the main one.

## Settings

A sheet over the whole window: pages on the left, one page on the right, no wider than 640 px.
A change works at once, there is no "Save". A changed value goes back with a double click.

1. **Devices**: the virtual microphone, the microphone with a meter and gain, headphones,
   "Hear the same as others". On Windows with VB-CABLE there is also "Sounds in your microphone",
   which does without it.
2. **Loudness**: "Even out the volume of sounds"; the level: Quieter −23, Normal −18, Louder
   −14, Custom; "Match my voice".
3. **Ducking**: Soft (−6 dB, 150/500/800 ms), Normal (−12, 80/350/500), Strong (−24,
   40/300/350), each a card with a picture of what it does. Under them the volume of the sounds
   and the voice with its threshold, live: a pen goes from left to right and wipes what is old.
   Fine tuning; "Lower them in my headphones too".
4. **Playback**, 5. **Hotkeys**, 6. **Look**, 7. **App**.

## The window that installs (macOS, Windows)

Shown when hitpad is started from the disk image or from the downloads, on Windows by its installer.
560 × 560 px, on Windows 24 less in height: the frame there has a line of its own for the buttons.
It is the mark of the program made large: four tiles in two rows and the bubble in place of the
fifth and the sixth. It is always in the violet of the mark, also in a dark system.

- **A tile plays** its sound and fills as in the main window. A ring runs from it over the dots
  behind and throws the tiles it meets up by some pixels.
- **The bubble installs.** It fills while the program is copied, then the four tiles play in turn,
  and hitpad starts from **Applications**. When a version is there already, the word on it is
  "Update".
- What went wrong is said under the tiles, and the bubble tries again.

On Windows the window calls its installer again without pages (`/S`), and that does the work. If it
cannot open, the installer shows plain pages. `scripts/install.sh` and `scripts/install.ps1` draw
the same mark in a terminal, with the word "Done" on the bubble at the end.

The image itself shows the same picture without words (`scripts/dmg.py`), for those who drag the
program to the folder.

## Header of the window

macOS: the system bar is hidden, our header goes to the top edge and the traffic lights stand in
its middle line. The empty part of the header moves the window, a double click does what the
system is set to do. In full screen the place of the lights closes up. The settings leave the
same place.

Windows and Linux: the frame of the system. Windows 11 paints it in the colour of the field.

## Mini panel

Opens with a click on the tray icon, a hotkey, `hitpad mini` or the button in the window. 320 px
wide, as high as it needs to be, up to 460. No frame and no line round it, above other windows: its
shadow parts it from what is under it. Only on Linux, where there may be no shadow, it has a line.

- **Header**: the group shown, a pin, the main window, a menu with the window, the settings and
  "Quit".
- **Tiles** in two columns, favorites first, with the same presses as in the window.
- **Bottom**: "Me" and "Others", then the microphone, the ducking with its depth and "Stop".
  Where a long word for "Stop" needs the room, the depth goes first and then the meter.

On macOS and Windows a right click on the tray icon opens the panel with its menu. Not pinned,
it stands by the icon and closes with a click outside or Esc. Pinned, it stays above
other windows, moves by its header and remembers its place. Where the icon gives no clicks
(some Linux panels), its menu has the first eight sounds, the microphone, the ducking and
"Stop". Where there is no tray at all, the cross minimises the window and does not hide it.

## First setup

One page, not a wizard. It opens at the first start and later from the settings. Everything is
already chosen; "Install" is the only press needed. Four cells with large numbers from 1 to 4;
a number turns into a solid check mark when the thing is done.

1. **Microphone**: a list and a meter, "Say something". Done when a voice is heard.
2. **Headphones**: a list and "Test".
3. **Virtual microphone**: "Install" on macOS, done from the start on Linux. On Windows it is
   "Sounds in your microphone" and "Turn on"; where that does not work, "Download VB-CABLE".
4. **Discord, a game or OBS**: "Pick the Hitpad Microphone there", or on Windows "Nothing to change
   there". Done when a program listens to it.

The language is in the header. Below are "Add six sounds to start with" and "Done", which always
works: any row can be skipped.
