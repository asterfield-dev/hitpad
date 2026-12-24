# Themes

The window can be repainted, reshaped and stripped to what you need with one file. A theme is
data: it holds no code, so a theme from a stranger can only be ugly.

```sh
hitpad theme new "Night shift"     # writes themes/night-shift.json and prints its place
hitpad theme use night-shift
hitpad theme check night-shift     # what is wrong and where, and texts that are hard to read
hitpad shot night.png --theme night-shift
```

While the window is open, a saved file repaints it within a second. A file with a mistake
changes nothing: the window keeps the look it had and says which line is wrong.

## The file

Everything is optional. What is not there comes from `base`.

```json
{
  "name": "Night shift",
  "base": "dark",
  "colors": { "field": "#101014", "ink": "#E8E8EE", "solid": "#FFB000" },
  "shape": { "gap": 4, "radius": 8 },
  "text": { "font": "Inter", "titles": "Inter" },
  "motion": 0.5,
  "icons": { "stop": "M4 4 H16 V16 H4 Z" },
  "hide": ["search", "meter"]
}
```

| Key | Values |
|:--|:--|
| `base` | `dark`, `light`, `color` |
| `colors` | `field`, `deep`, `lift`, `line`, `ink`, `muted`, `solid`, `on_solid`. What each is: [design.md](design.md#colours). With `field` and `ink` given, the steps between them are mixed from the two |
| `shape.gap` | Between cells, 0 to 8 px |
| `shape.group_gap` | Between groups of cells and at the edge of the window, 4 to 24 px |
| `shape.radius` | Corners of the cells, 0 to 24 px |
| `shape.tile_width`, `shape.tile_height` | The least size of a tile, from 96 × 44 px |
| `text.font`, `text.titles` | A font installed in the system. `null`: the one of hitpad |
| `text.scale` | 0.85 to 1.3 |
| `motion` | How long everything moves: 0 turns the motion off, 1 is the usual, 2 is twice as long |
| `icons` | A path of SVG on a grid of 20 × 20, filled. `hitpad theme icons` lists the names |
| `hide` | Parts of the window: `hitpad theme parts` lists them |

Hidden parts leave no hole. The settings always open with Ctrl/Cmd+comma and from the tray, so
a theme cannot lock you out.

## Further than a theme

- **Another shape of a button or a tile**: `crates/app/ui/kit` holds one file for each part, and
  a change there is a change everywhere. `cargo run -p hitpad --example shots` draws every screen
  to files.
- **Another window**: [commands.md](commands.md#events) has the events and the commands. hitpad then
  stays in the tray without a window of its own.
