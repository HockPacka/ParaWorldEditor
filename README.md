<div align="center">

<img src="ParaWorldEditor.png" alt="ParaWorld Editor" width="128">

# ParaWorld Editor

**A world editor for WildStar: sculpt terrain, paint textures, place props and creatures, edit zones, and play the result.**
Built in Rust with Bevy. It reads and writes the real game files, so your work is an ordinary set of files you can keep, share and move on.

![Rust](https://img.shields.io/badge/Rust-2024_edition-orange)
![Platform](https://img.shields.io/badge/platform-Windows-blue)
![Version](https://img.shields.io/badge/version-0.0.2_alpha-yellow)
![License](https://img.shields.io/badge/license-AGPL--3.0--or--later-green)

</div>

> **Not affiliated with NCSOFT or Carbine. No game data is included: you need your own WildStar client.** See [NOTICE.md](NOTICE.md).
>
> **Version 0.0.2 (Alpha).** Expect missing features and rough edges.
>
> **Heads up:** this program was written **entirely with AI** (see [About this project](#about-this-project)). It is checked against real
> game files and automated tests, not by a large group of users. Back up your game folder and your maps before you edit them.

## Contents

1. [What it is](#what-it-is)
2. [What it supports](#what-it-supports)
3. [Requirements](#requirements)
4. [Quick start](#quick-start)
5. [First start and setup](#first-start-and-setup)
6. [Daily workflow: edit, save, play](#daily-workflow-edit-save-play)
7. [Servers: NexusForever and Bezgelor](#servers-nexusforever-and-bezgelor)
8. [Keyboard and mouse](#keyboard-and-mouse)
9. [How your files are protected](#how-your-files-are-protected)
10. [Command line, environment variables, screenshots](#command-line-environment-variables-screenshots)
11. [Project layout](#project-layout)
12. [Known limits](#known-limits)
13. [Troubleshooting](#troubleshooting)
14. [Documentation index](#documentation-index)
15. [About this project](#about-this-project)
16. [Contributing, including with an AI assistant](#contributing-including-with-an-ai-assistant)
17. [License and acknowledgements](#license-and-acknowledgements)

## What it is

ParaWorld Editor is a map editor for the MMORPG **WildStar**. The game's file formats (`.area` terrain tiles, `.m3` models,
`.i3` structures, `.dgn` dungeon kits, sky files, `.tex` textures, `.tbl` tables and the `.index` / `.archive` packs) were reverse
engineered, and the editor loads them directly. There is no conversion step and no helper database.

The goals:

* **A vertical slice you can play.** Edit a map, press *Play*, and walk through your change in the real client.
* **Everything stays in files.** Nothing is locked inside the editor. Maps are normal game files.
* **The tools a modern terrain editor has**, in one program: sculpting, painting, props, water, creatures, zones and sky.

The editor is for WildStar today. Its readers live in a separate crate (`crates/wildstar_formats`) that does not depend on the
engine, so they can be used by other tools too.

## What it supports

### Game formats

| Format | What it is | Read | Write |
|---|---|:---:|:---:|
| `.index` / `.archive` | The client's packed archives | yes | no (the original is never written) |
| `.area` | Terrain tile: heights, texture layers, colours, clutter, props, water, zones | yes (plain and compressed) | yes, byte-identical for untouched parts |
| `.tbl` | Game tables (`WorldLayer`, `World`, `WorldZone`, `WorldClutter` and more) | yes | yes, single rows |
| `.m3` | Models: meshes, materials, skinning, animation | yes | no |
| `.i3` / `.dgn` | Structures and dungeon kits with their dressing | yes | no |
| `.tex` | Textures (including WildStar's own JPEG variants) | yes | no |
| `.sky` | Sky, fog, ambient light, clouds, sky models | yes | no |
| `.ParaT` | Our own terrain tile format for maps outside WildStar, with your own textures (new, still changing) | yes | yes |

The format descriptions we worked out are in [docs/](docs/): [area](docs/area_format.md), [i3 and dgn](docs/i3_dgn_format.md),
[m3](docs/m3_format_spec.md) with its [materials](docs/m3_materials.md), [animation](docs/m3_animation_format.md),
[emitters](docs/m3_emitters.md), [metadata](docs/m3_metadata.md) and [rare blocks](docs/m3_rare_blocks.md), and [sky](docs/sky_format.md).

### Editing

**Terrain sculpting**
* Raise, smooth, flatten, plane, noise, clone, stamp, terrace, erode, rain, sharpen, pinch, smudge
* Water erosion, ridges, rock strata and rivers that follow the ground downhill
* Pull single points or whole areas of the ground with a soft falloff; change the last stroke afterwards
* Path, ramp and river tools; holes; protection masks (by slope, height or texture)
* Combine modes (add, raise only, carve only, soft merge), slope limit and minimum / maximum height limits
* Falloff curves, custom brush tips, symmetry, stroke spacing, brush presets
* Selections, chunk copy and paste with textures, objects, water, zones and sky, height layers for one tile or the whole zone
* **Slice tool:** copy or cut a piece of ground (`Ctrl+C` / `Ctrl+X`), press `Ctrl+V` and it follows the mouse as a preview with textures, water and objects. Turn, lift and resize it with the wheel or with handles, with a soft seam to the ground around it. Works across maps
* Library for pieces with folders, search and favourites
* **Original maps:** see any map of your client from above, find a region by name, drag a frame and take that ground in hand while your own map stays open
* **Styles:** measure which textures and ground colours a region shows at which slope and height, paint your own ground like it, and compare both side by side with numbers
* **Landform brush:** draw a hill, ridge, cliff, path or river bed in one stroke. It shapes the ground and lays textures, ground colour, small plants and objects where they belong. Every part can be switched off, profiles can be saved, or learnt from a piece of ground
* Brushes work across tile borders; new empty tiles can be made (`docs/editor/README_NEW_AREA.md`)

**Painting**
* Texture painting with the real `WorldLayer` table, per-texture sizes, auto texture by height and slope
* Replace one texture with another, fill cells with a texture, mark cells that already hold four textures
* Colour painting with burn, dodge, overlay, saturate and more. `Ctrl` takes colour away again, `Shift` smooths
* Favourite texture and colour palettes in sets, with `Alt + 1..9` keys
* Clutter (grass, small plants, stones) painted per texture or by hand; the editor warns when the four presets of a texture differ

**Objects and world**
* A model library with previews and your own collections
* Place, move, rotate and scale props with a gizmo; multi select; duplicate; snap to the ground
* Water bodies and zone music
* NPCs: pick a creature, click the ground, saved at once for NexusForever or Bezgelor
* Zones and sub-zones: paint their borders on the terrain, assign sky and sound kit, edit places (`WorldLocation2`), regions and the minimap
* Zone contents (quests, events, lore and more) are listed and shown in the world

**Workflow**
* File menu for new maps, opening maps and tiles, and settings
* **Scripts and recipes:** an AI client can build a mountain or a meadow from one script: heights, textures, colour and objects in one undo step, with previews before anything changes. Nine recipes and 78 painting masks are included
* **Map check:** holes, gaps between tiles, spikes, floating or buried objects and water hanging in the air
* **AI clients** can work in the open zone through a built-in MCP server (off by default, see [Using the editor from an AI client](#using-the-editor-from-an-ai-client-mcp))
* One undo history for all tools (`Ctrl+Z` / `Ctrl+Y`) and autosave of tiles
* Pen pressure for size and strength, where the tablet reports it
* **Play** packs your changes, updates your private server and starts the client; **Teleport** moves a running game to the spot you look at

### What you see

The editor draws the world close to how the client does it: the blended terrain layers with the game's normal maps, colour maps and
clutter fields, skinned and animated models, water, a sky dome with clouds, sky models and fog, ambient light from the sky's
spherical harmonics, and bloom. It is a faithful approximation, not a copy of the engine: see [Known limits](#known-limits).

## Requirements

| | |
|---|---|
| **System** | Windows 10 or 11, 64 bit (the only supported platform) |
| **Graphics** | A GPU with Vulkan or DirectX 12 and current drivers |
| **Memory and disk** | 8 GB of RAM recommended. The game copy the editor makes needs about 16 GB of disk space |
| **Game files** | Your own WildStar client (build 16042). No game data is part of this project |
| **To build** | Rust stable, 1.95 or newer (tested with 1.99) through [rustup](https://rustup.rs), and the Visual Studio Build Tools with "Desktop development with C++" |
| **For Save, Play and the server tools** | Python 3.8 or newer and `python -m pip install numpy` |
| **For Play (optional)** | A private server: [NexusForever](https://github.com/NexusForever/NexusForever) (.NET 10) or [Bezgelor](https://github.com/jrimmer/bezgelor) (Erlang, Elixir, PostgreSQL in Docker, and Git for Windows) |

The editor opens and edits tiles without a server. Server and client are only needed to play your map.

## Quick start

```powershell
git clone https://github.com/HockPacka/ParaWorldEditor.git
cd ParaWorldEditor
cargo run --release
```

The first build takes several minutes because Bevy is large; later builds are quick. Use `--release` for real work. To open one tile
straight away:

```powershell
cargo run --release -- --area "C:\path\to\Map\Name\Name.3747.area"
```

Other useful commands: `cargo build --release` (the exe is `target\release\ParaWorldEditor.exe`), `cargo test` (more than 200 tests,
no game files needed), `cargo check` (fast error check). Every step, including the helper tools, is in
[docs/TOOLS_AND_BUILD.md](docs/TOOLS_AND_BUILD.md).

To hand the editor to people who do not build it, run `python tools/package_editor.py` after a release build; it writes a folder
with the exe, the tools and a first-start note.

## First start and setup

On the first start the settings open by themselves with a checklist of what is still missing:

1. **Your WildStar folder.** Choose it once. The editor finds `ClientData` (and `ClientDataEN`) by itself, reads its models, textures and tables from there, and makes the game copy from it. This folder is only read.
2. **A game copy.** The editor makes a copy of the client (about 16 GB, once; `python tools/ws_mods.py setup` does the same). Everything
   you save goes into this copy, never into your original client. By default it is called `WildStarDebug`.
3. **Your private server folder:** NexusForever or Bezgelor (for Play and NPCs). The editor recognises which one it is.

The choices are remembered in small `paraworld_*.txt` and `paraworld_server.json` files next to the tools. They hold your paths and
are ignored by git.

## Daily workflow: edit, save, play

1. Open a tile or a map and edit with the tools. Keys `1` to `6` switch between Terrain, Paint, Water, Objects, NPCs and Zone.
2. **Save** (`Ctrl+S`). The editor writes loose files into the game copy and runs `tools/server_sync.py`: new maps become worlds
   (a row in `World.tbl`), the terrain goes to the server's map file, changed tables go to the server, and the loose files are packed into
   the client archive. A line in the status bar tells you if the world server has to be restarted.
3. **Restart server** (Server menu) if it said so (the server reads tables and terrain once at start).
4. **Play** starts the servers and the client; inside a running game, **Teleport** types the teleport command for the spot you are looking at.
5. Compare the game with the editor, fix, repeat.

Packing into the archive is not possible while the game runs (the archive is open); the loose files are picked up at the next Play.

### Placing NPCs

Choose your server with **File > Settings... > Choose server folder...**, open a map and use the **NPCs** tab (`5`). Neither server has
to be built or changed for this, and every change is saved at once. Restart the server (Play does it for Bezgelor) to see it in game.

* **NexusForever**: the world database has to be running and filled. The editor reads the login from `WorldServer.json` in the server
  folder or its `bin` folder; without that file you enter it in the NPCs tab. The first change of a session saves a backup to `db_backups`.
* **Bezgelor**: your changes go into its data folder as `paraworld_npcs.json` and a merged `creature_spawns.json`. To undo everything,
  remove both; if there is a `creature_spawns.before_paraworld.json`, rename it back to `creature_spawns.json`.

### Using the editor from an AI client (MCP)

The editor has a built-in [Model Context Protocol](https://modelcontextprotocol.io) server, so an AI client can look at
the open zone and work in it. It is **off** until you switch it on in the **AI** menu, which also copies the setup for
your client. For Claude Code:

```powershell
claude mcp add --transport http paraworld http://127.0.0.1:4517/mcp
```

The client can open zones, move the camera, take screenshots, read and shape the ground, paint textures, place objects
and NPCs, change the sky, undo and save. Terrain, painting and objects are normal undo steps and are only kept when saved. NPC changes
reach the server at once and have no undo.

To plan and check its work the client can draw the map from above (heights, slopes, real colours or textures, with coordinates),
look at pictures of models before placing them, test how steep a way is, and search the map for floating, buried or doubled objects,
holes, spikes and gaps between tiles.

For landforms it can raise ridges and dig valleys with side branches, let water erosion run over the ground, form terraces, rock
layers, canyons and coasts, press roads and river beds with an even slope into the ground, find the way water would take, and open
holes. Changes can be limited to slopes, heights, a texture, ridges or hollows, kept in layers over the whole zone, and kept away
from protected ground.

It can fill a hollow with a lake or dig a basin for one, and dig rivers whose water always runs downhill and joins the lakes at
its ends. Water never runs over a rim, and existing lakes and rivers can be listed, given another look or removed. Water is part of undo.

It can plant forests, rocks and bushes by rules (slope, height, texture, groves, distance to water and roads), set fences, lamps
and avenues along a line, tint objects as it places them, move, turn and scale objects together, set them down again after the ground was reshaped, and keep
camps or ruins as named groups to place them elsewhere.

For texturing the client can look at textures as pictures, read what lies on the ground, texture land by height and slope,
lay textures from a grid, paint or erase with a brush or on an area (limited by slope and height, with irregular edges),
swap one texture for another, tint the ground colour and lay colours from a grid. It can copy a piece of ground with heights, textures, colour and objects,
keep it while another map is opened, and place it there turned, mirrored or stretched. Clutter can be allowed or forbidden per area.

Paint can follow the ground: hollows, ridges, the way water takes, the foot of slopes, and what erosion took away or left. Roads get
worn edges, lakes and rivers a bed and shores, and one call shades the ground colour by its form. The client can also look up which
clutter a texture grows and change it; that applies to every map with this texture and is not part of undo.

To finish a map it can make a new one (which becomes a world of client and server by itself), create regions and sub regions with
their own name and music and lay them on the ground, give a region or place its own sky that fades into the next or is mixed with another, place creatures
in groups, and draw the minimap and the large map. Only laying regions is part of undo; new maps, names, music and creatures are
written at once.

Only programs on your own computer can connect, and web pages are refused. There is no password: while the server is on,
every program you run can use it.

## Servers: NexusForever and Bezgelor

Both are separate open source projects you install yourself; they are not part of this repository.

| | NexusForever | Bezgelor |
|---|---|---|
| Status in the editor | Tested in the game with terrain and tables | Tested with a running server: login and walking on an own map work |
| What the sync does | Writes terrain into the server's `.nfmap`, hands over changed tables | Writes `.bzt` / `.bzz` terrain and extracts changed tables with Bezgelor's own extractor |
| NPCs | In the server's MySQL or MariaDB world database; the login is read from the server's own config file | In Bezgelor's data folder; no database login needed |
| Restart | Only the world server | The whole Erlang VM (auth, realm and world). Play starts it, or restarts it when its data is older than yours |

The editor never changes server code or settings. When you edit an original map, its other tiles stay as they are. The editor only
stops a Bezgelor it started itself. Setup help for Bezgelor (in German):
[docs/bezgelor_einrichten.md](docs/bezgelor_einrichten.md). To check that client files and server agree, run `python tools/check_sync.py`.

## Keyboard and mouse

| Key | What it does |
|---|---|
| `1` to `6` | Terrain, Paint, Water, Objects, NPCs, Zone |
| `F1` to `F5` | Terrain tool groups (press again for the next brush) |
| `+` / `-`, `Alt` + right drag | Brush size |
| `Shift` + wheel | Brush hardness (rotates a selected object in the Objects tab) |
| `Alt` + click | Pipette (picks a texture or colour) |
| `Alt` + `1`..`9` | Pick a palette entry |
| `Ctrl` / `Shift` while colour painting | Take the colour away / smooth |
| `Ctrl+Z` / `Ctrl+Y` | Undo / redo |
| `Ctrl+C` / `Ctrl+X` / `Ctrl+V` | Slice tool: copy / cut / paste ground |
| Wheel, `Shift`+wheel, `Alt`+wheel, `R` | Piece in hand: turn, lift, resize, turn by 90° |
| Click, `Enter` | Piece in hand: put it down to adjust, place it (double-click places at once) |
| `Ctrl+S` | Save |
| `Ctrl+N` / `Ctrl+O` / `Ctrl+Shift+O` | New map / open map / open file |
| `W A S D`, `Q E`, right / middle drag | Move and turn the camera |
| `M` | Map |

The complete list is in **Help > Keyboard Shortcuts**.

## How your files are protected

* The original client is **only read**: never written, moved or converted.
* Changes are written as **loose files** in the game copy, and the packer adds them to the copy's archive. `python tools/ws_mods.py restore`
  gives the copy its original content back.
* Tile saves are written with `create_new` and `sync_all`, the result is parsed again, and untouched cells and chunks stay byte-identical.
* Tools that replace a server file keep an `.original` copy of it.
* Still: back up your maps and your server tables before you try something new.

## Command line, environment variables, screenshots

```text
ParaWorldEditor [--area <file.area>]
```

Screenshot mode renders one picture and exits, which is how many visual changes were checked:

```powershell
$env:PARAWORLD_SHOT = 'out.png'
$env:PARAWORLD_SHOT_AFTER = '60'                  # seconds after the tile loaded; clutter and models need 60 or more
$env:PARAWORLD_SHOT_FOCUS = '1000,40,2000'        # where to look (x,y,z)
$env:PARAWORLD_SHOT_ORBIT = '30,0.8,0.5'          # distance, yaw, pitch
.\target\release\ParaWorldEditor.exe --area "C:\path\to\Name.3747.area"
```

`FOCUS` and `ORBIT` are both required. Further switches: `PARAWORLD_CLUTTER_LOG=1`, `PARAWORLD_CLUTTER_NOGROUND=1`, `PARAWORLD_NO_RAMPS=1`,
`PARAWORLD_AIDS=slope,data,grid`, `PARAWORLD_GAME` (game folder) and `PARAWORLD_SERVER` (server folder). List them all with
`grep -rho "PARAWORLD_[A-Z_0-9]*" src | sort -u`.

## Project layout

```text
src/                       the editor (Bevy and egui): UI, tools, rendering, shaders (.wesl)
crates/wildstar_formats/   readers and writers for the game formats; no Bevy; examples and small command line tools
assets/                    icons and shaders
tools/                     Python and PowerShell helpers: server sync, game copy, tables, packaging
docs/                      format descriptions, build and tool guide, Bezgelor setup, feature notes (docs/editor)
```

## Known limits

* **Windows only.** The helper tools and Play use Windows programs.
* **Rendering is close, not identical.** Known open points: the exact tint of clutter against the game, a few sky fields, tile seams on
  some maps, and the world map picture. Details are in [AGENTS.md](AGENTS.md).
* **Models are read only.** The editor places existing models; it does not edit or export them.
* **NPCs placed for Bezgelor** are read correctly by the server's own loader, but have not been looked at in the game yet.
* **`.ParaT` is new.** The format may still change; keep the original of anything you convert.
* Some zone and creature content depends on what your server implements; the editor only writes the game data.
* The user interface is in English. Some older notes in `docs/editor/` are in German.

## Troubleshooting

| Problem | What to do |
|---|---|
| `cargo build` fails to write the exe | The editor is still running and locks its exe. Close it, or build into another folder: `$env:CARGO_TARGET_DIR='target/dev2'; cargo build` |
| The build is extremely slow or the editor crawls | Use `--release`. A debug build of Bevy and the file readers is very slow |
| "archive is in use" when saving | The game is running. Close it and save again, or let the next Play pack the files |
| The game shows the old map | Packing failed or the world server was not restarted. Run `python tools/check_sync.py` |
| No screenshot is produced | Set `PARAWORLD_SHOT_FOCUS` and `PARAWORLD_SHOT_ORBIT` as well, and give clutter 60 seconds or more |
| Clutter looks different from the game | Make the four clutter presets of the texture equal (the Clutter panel offers a button for it) |
| Bezgelor says "Cipher not supported in this libcrypto version" at login | Start it with Play. The game's login needs RC4, which Erlang for Windows does not bring; the editor takes the module from Git for Windows |
| The creature list in the NPCs tab is empty | The tab names the reason. Fix it and press *Reload* |
| A tool prints "missing numpy" | `python -m pip install numpy` |

## Documentation index

* [docs/TOOLS_AND_BUILD.md](docs/TOOLS_AND_BUILD.md): install, build, run, test, every helper tool, the usual loop, pitfalls
* [AGENTS.md](AGENTS.md) and [CLAUDE.md](CLAUDE.md): guide for AI assistants (rules, code map, data flow, open problems)
* [docs/](docs/): the file format descriptions listed above, and [docs/bezgelor_einrichten.md](docs/bezgelor_einrichten.md)
* [docs/editor/](docs/editor/): notes per feature (terrain sculpting, texture paint, zones, clutter, models, render options, new area, fast builds)
* [CONTRIBUTING.md](CONTRIBUTING.md), [SECURITY.md](SECURITY.md), [NOTICE.md](NOTICE.md), [COPYRIGHT](COPYRIGHT), [LICENSE](LICENSE)

## About this project

**All of the editor's code and documentation was written by AI** (Claude, working in the Claude Code app; only the bundled Halon library in `tools/` is third-party),
directed step by step by one person. Every change was built, run and compared with the real game; the AI did not simply emit code and
leave it.

The person behind it is not a software developer. Their field is **3D modelling and world design**, and they build these tools
because the workflow they need did not exist: a way to shape terrain, paint it, dress it with models and see it in the real game
quickly, without leaving the file formats behind. That is why the editor is built around the maker's own work (sculpting, painting,
placing, playing) rather than around engine internals.

What this means for you:

* The code works for the workflows it was made for, but it has seen fewer eyes than a typical project. Expect rough edges and read
  the [known limits](#known-limits).
* Reviews and bug reports are especially welcome, from developers as well as from artists and designers who use it.
* Contributing with an AI assistant is encouraged and explicitly supported: [AGENTS.md](AGENTS.md) is written for it.
* Tell us when something behaves differently from the game. The goal is a faithful tool, and the game is the reference.

## Contributing, including with an AI assistant

Contributions are welcome. Fork, make your change on a branch, run `cargo test`, and open a pull request; details in
[CONTRIBUTING.md](CONTRIBUTING.md). Found a bug or have an idea? Open an [issue](https://github.com/HockPacka/ParaWorldEditor/issues).
For security problems see [SECURITY.md](SECURITY.md).

If you improve the editor with an AI assistant, point it at [AGENTS.md](AGENTS.md) first. It holds the hard rules (no game data and no
decompiled code in the repository, do not change the servers, never write into the original client, do not kill processes you did
not start), the build and screenshot commands, a map of the code and the open problems.

## License and acknowledgements

ParaWorld Editor is free software under the **GNU Affero General Public License, version 3 or later**. You may use it, also commercially,
but changed versions you distribute or run as a service must stay open under the same license. See [LICENSE](LICENSE) and [COPYRIGHT](COPYRIGHT).

The WildStar file formats were worked out by reverse engineering, with the help of community projects. Many thanks to their authors:

| Project | Used as | License |
|---|---|---|
| [NexusVault](https://github.com/MarbleBag/NexusVault-Java) and [NexusVault-CLI](https://github.com/MarbleBag/NexusVault-CLI) by MarbleBag | Main format reference (binary templates for archive, `.area`, `.m3`, `.tbl`, `.tex`) | AGPL v3 |
| [Halon](https://github.com/Narthorn/Halon) by Narthorn | Reference for the `.index` and `.archive` layout; the tools use it to read and write archives | GPL v3 |
| [Nexus.Archive](https://github.com/NexusForever/Nexus.Archive) | Reference for reading and writing archives | GPL v3 |
| [NexusForever](https://github.com/NexusForever/NexusForever) | Reference readers for `.area` and `.map`; the local test server of the Play button | AGPL v3 |
| [DtblReader](https://github.com/Jadd/DtblReader) by Jadd | Viewer for `.tbl` tables | MIT |
| [wildstar-api-docs](https://github.com/Hammster/wildstar-api-docs) by Hammster | Lua API documentation | see project |

Fields that these references do not cover were found by analysing the game client and checked against the game data. See
[NOTICE.md](NOTICE.md) for what is and is not part of this repository.
