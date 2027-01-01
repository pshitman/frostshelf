# Scene files

A scene is a text file in `%APPDATA%\FrostShelf\scenes\`, ending in `.scene`. Each line is one layer,
drawn top to bottom as `name key=value ...`. `#` starts a comment. Colours are hex without `#`.
The picture is 320 x 180. A running scene reloads as soon as its file is saved, so an editor only
has to write this file.

| Layer | Keys | Behaviour |
|---|---|---|
| `sky` | | Colours follow the real time of day |
| `stars`, `fireflies` | `count` | Night only |
| `shooting` | | A shooting star now and then, at night |
| `sun`, `moon` | | Cross the sky with the clock |
| `clouds`, `birds` | `count` | Drift; birds by day |
| `hills` | `color y height shift snow` | `snow=1` caps the peaks |
| `trees` | `count color y` | Sway in the wind |
| `city` | `y height color` | Windows switch on and off |
| `water` | `y color` | Mirrors what is above it |
| `rain`, `snow` | `count` | Constant |
| `arena` | | Stone arena with torches and banners |
| `hero` | `kind x y` | Taunting hero: `fox`, `frog`, `golem`, or `auto` (changes every 12 s) |
| `weather` | `count` | Changes between clear, rain and snow every 5 minutes |
