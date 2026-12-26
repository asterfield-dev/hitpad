# hitpad for agents and other programs

`hitpad` in a terminal does all that the window does. An AI agent can cut a file, give it a key,
tune the ducking and repaint the window without a mouse, and a program of your own can take the
place of the window. This is the contract: the commands, their output and the events.

## Rules

- **Local only.** Commands reach the running hitpad through a socket in a folder only you can read
  (on Windows a port on 127.0.0.1 with a token from such a folder). Nothing listens on the
  network, and only `update` goes there.
- **A command starts hitpad** in the tray when it is not running, and says so with
  `"started": true`. `status`, `stop` and `quit` do not start it.
- **No window opens** unless the command is about one: `open`, `show`, `mini`.
- **Nothing is lost.** `remove` moves a sound to the trash and answers with the command that
  brings it back. The trash is emptied when hitpad closes.
- **Out of reach**: installing or removing the virtual microphone. It asks for a password and
  stops the sound of the whole system, so only a person does that, in the window.
- **A command may be written by a stranger's text** that an agent has read. So files go the way
  of an ordinary import, `shot` writes only a PNG and only over a PNG, a theme is found by its
  name in the folder of themes, and a request is at most 1 MB.

## Commands

A `SOUND` is an id, a name or a part of one. A part that fits several sounds is `ambiguous`,
and the answer lists them: an agent does not play a guess. `play` and `stop` typed by a person
take the best fit.

| Command | What it does |
|:--|:--|
| `hitpad` | Open the window. `hitpad --hidden` stays in the tray and in the terminal |
| `hitpad status` | What runs, the devices, who listens to the virtual microphone, what plays |
| `hitpad doctor` | Check that others can hear you, and say what to do when they cannot |
| `hitpad list [WORDS]` | The sounds. `--group NAME`, `--favorites`, `--full` with every field |
| `hitpad sound SOUND` | One sound: every field with its value, meaning and limits |
| `hitpad play SOUND` | Play for everybody. `--me`: only in your headphones. `--wait`: until the end |
| `hitpad stop [SOUND]` | Stop one sound or all |
| `hitpad add FILE...` | Add sounds or folders of them without the window. `--set FIELD=VALUE`, `--group NAME` |
| `hitpad open FILE...` | Add sounds in the editor. The same as a drop on the window, and as a path right after `hitpad` |
| `hitpad set SOUND FIELD=VALUE...` | Change a sound: all these fields or none |
| `hitpad remove SOUND...`, `hitpad restore [ID...]` | Move to the trash and back, or list the trash |
| `hitpad group [list]`, `add`, `rename`, `remove` | Groups. The sounds of a removed group stay |
| `hitpad settings [KEY]` | Settings: value, default, limits, meaning |
| `hitpad settings KEY VALUE`, `hitpad settings reset KEY` | Change one |
| `hitpad devices` | Microphones and headphones |
| `hitpad theme [list]`, `use`, `new`, `check`, `reset`, `path`, `icons`, `parts` | How the window looks, see [themes.md](themes.md) |
| `hitpad shot FILE.png` | A picture of the window, without opening one. `--page NAME`, `--size WIDTHxHEIGHT`, `--theme NAME`, `--scale NUMBER` |
| `hitpad mic`, `hitpad duck` `[on\|off\|toggle]` | The microphone, the ducking |
| `hitpad show`, `hitpad mini`, `hitpad quit` | The window, the mini panel, close hitpad |
| `hitpad update` | Install the newest version: hitpad closes and starts again. `--check` only tells whether there is one |
| `hitpad watch` | Events, a line each, until it is stopped. `--levels` adds the meters |
| `hitpad skill install`, `show`, `path` | The skill for agents. `--dir FOLDER`, `--force` |
| `hitpad help [COMMAND]`, `hitpad version` | |

Every field and every setting is described in one table in the code,
`crates/app/src/cli/fields.rs`. `hitpad sound`, `hitpad settings`, the checks and the help are all
made from it, and a field of the model that is not there fails a test.

| What | Fields |
|:--|:--|
| A sound | `name`, `group`, `favorite`, `hotkey`, `start`, `end`, `fade_in`, `fade_out`, `mode`, `loop`, `solo`, `gain`, `normalize` |
| The settings | `mic`, `mic_on`, `mic_gain`, `headphones`, `headphones_volume`, `others_volume`, `normalize`, `target_lufs`, `duck`, `duck_depth`, `duck_sensitivity`, `duck_attack`, `duck_hold`, `duck_release`, `duck_headphones`, `stop_fade`, `new_mode`, `new_trim_silence`, `new_fade_in`, `new_fade_out`, `hotkeys`, `hotkey_stop_all`, `hotkey_mic`, `hotkey_show`, `hotkey_duck`, `hotkey_mini`, `theme`, `custom_theme`, `language`, `view`, `compact`, `reduce_motion`, `close_to_tray`, `updates`, `betas`, `mini_pinned`, `start_at_login`, `hear_mix` |

- Times are in seconds with a fraction (`start=0.35`), or `350ms`. `start` and `end` count from
  the beginning of the file, which itself stays whole.
- `gain` and the like are in decibels, the three volumes of the settings in percent, 100 is as it
  is.
- A key is written as in the window: `Ctrl+Shift+K`. `Mouse4` and `Mouse5` are the buttons at the side
  of the mouse. One that is in use in hitpad already is refused. `none` takes it away, and a sound out
  of its group too.
- `play --me` is a sound of its own: it plays beside the one others hear, whatever the `mode`,
  and stops nothing. Without it a second `play` does what `mode` says, as a key does.
- `add` answers with the id and the name of each new sound, `hitpad sound` has the rest.
- `play` answers `ok` when the sound has started. When nobody can hear it, `warnings` says why.
- The pages of `shot`: `main`, `editor`, `mini`, `setup`, and those of the settings: `devices`,
  `loudness`, `ducking`, `playback`, `hotkeys`, `look`, `app`, `news`.
- `update` answers with `version`, `newest` and `update`: `none`, `available`, `installing`, or
  `by_hand` for a copy that cannot replace itself. Then `page` is where the files are. It takes the
  sounds out of a call for a moment, so an agent asks the person first.
- A sound that is open in the editor is `busy` for `set` and `remove`: the editor would write it
  back as it was.

In the window only: finding the target of the loudness from the person's own voice, the first
setup with its starter sounds, the licenses.

## Output

- A person at a terminal reads short text. An agent, a pipe or a file gets JSON. The agents
  known by their variables are the same as in framy: `CLAUDECODE`, `CODEX_THREAD_ID`,
  `CODEX_SANDBOX`, `GEMINI_CLI`, `CURSOR_AGENT`, `CURSOR_EXTENSION_HOST_ROLE=agent-exec`,
  `AI_AGENT`. `HITPAD_OUTPUT=json` or `text` decides over that, `--json` and `--text` over both.
  Help, the version and the text of the skill are plain unless JSON is asked for.
- JSON is one object: `{"ok": true, "data": …}` or
  `{"ok": false, "error": {"code", "message", "hint", …}}`. The hint is the next command to run,
  when there is one. A wrong value comes with `field`, `allowed`, `min` and `max`.
- `watch` and `play --wait` print a line of JSON for each event. The last line of `play --wait`
  is the ordinary answer.
- Errors in text go to the standard error, JSON always to the standard output.
- Everything is in English, whatever the language of the window.
- On Windows `hitpad` in a terminal is `hitpad.com`, beside `hitpad.exe`: a terminal does not
  wait for a program with windows and does not see its exit code.

| Exit | Meaning | What an agent does |
|:--|:--|:--|
| 0 | Done | Go on |
| 1 | hitpad failed: `failed`, `unreadable` (a file), `not_saved` (the disk is full) | Tell the person |
| 2 | The command is wrong: `usage`, `not_found`, `ambiguous`, `bad_value` | Fix the command |
| 3 | A person must act: `no_virtual_mic`, `no_microphone_access` | Ask the person |
| 6 | hitpad did not start or did not answer: `not_running`, `busy` | Run the hint once |

## Events

The first line of `hitpad watch` is the whole state, so a program needs nothing else to begin:

```json
{"event": "state", "sounds": [], "groups": [], "settings": {}, "playing": [], "mic": true, "duck": true}
```

It has `devices` and `listeners` too. Then only what changed, in lines like these:

```json
{"event": "playing", "id": 7, "position": 0, "length": 1.8}
{"event": "stopped", "id": 7}
{"event": "listeners", "listeners": ["Discord"]}
```

- `playing` comes when a sound starts, pauses, goes on or jumps. Between them a program counts
  the time itself. `me`, `paused` and `loop` are there only when true. Several layers of one
  sound are told as one, the last.
- `stopped` has `"me": true` when it was the one only you hear.
- `sounds`, `groups`, `settings` and `devices` bring the new whole of what they are named after:
  put it over the old one. `settings` has `mic` and `duck` as well.
- `listeners` is looked at every five seconds and the devices every second, the rest comes at
  once.
- `levels`, with `--levels`, ten times a second: the microphone, the output for others and the
  headphones, the ducking, all in dB, and whether you speak.

A reader that falls behind gets a new `state` in place of the lines it missed. Eight programs can
watch at a time.

A window of your own is `hitpad --hidden`, `hitpad watch` for what to show and the commands for what
is pressed. To save a process for each press, write the same lines to the socket: its place is
in `hitpad status`, the form of a request in `crates/platform/src/instance/protocol.rs`.

## The skill

`skill/hitpad/SKILL.md` is built into the program. `hitpad skill install` writes it to
`~/.agents/skills/hitpad`, and to `~/.claude/skills/hitpad` where `~/.claude` exists. A file
hitpad did not write stays as it is without `--force`. **Connect** in the settings does the same, and
an update brings the files that are there to its version.

What it teaches above the commands:

- a person may be in a call: `play --me` unless they asked others to hear it;
- read `hitpad sound` and `hitpad settings` before a change, not memory;
- after a change of the look, take `hitpad shot` and look at it;
- volumes: the target of −18 LUFS does the work, `gain` is for taste.

Tests in `crates/app/src/cli/docs.rs` compare the skill, this page and the tables in the code, so
they cannot drift apart.
