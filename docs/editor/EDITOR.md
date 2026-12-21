<div align="center">

<img src="ParaWorldEditor.png" alt="ParaWorld Editor" width="128">

# ParaWorld Editor

**A world editor for terrain, textures, props and zone content, built in Rust with Bevy.**
It reads and writes the real game files, so what you make is a normal set of files you can keep, share and move on.

![Rust](https://img.shields.io/badge/Rust-2024_edition-orange)
![Platform](https://img.shields.io/badge/platform-Windows-blue)
![Status](https://img.shields.io/badge/status-early_work_in_progress-yellow)
![License](https://img.shields.io/badge/license-AGPL--3.0--or--later-green)

</div>

> **Heads up:** ParaWorld Editor is young. Much of it is written with the help of AI and tested against the game
> files and automated tests, not by a big team of users. Back up your game folder and your maps before you edit them.

## What it is

ParaWorld Editor is meant to be a universal world editor with the tools modern terrain editors have.
Today it supports one game: **WildStar**. Its file formats (`.area`, `.m3`, `.i3`, sky, tables and more) were
reverse engineered, and the editor loads them directly.

The goals:

* **A vertical slice you can play.** Edit a map, press *Play*, and walk through your change.
* **Everything stays in files.** Nothing is locked inside the editor, so you can send maps to others or reuse them.
* **Every tool a terrain editor needs.** Sculpting, painting, props, water and zone content in one place.

## Features

**Terrain sculpting**
* Raise, smooth, flatten, plane, noise, clone, stamp, terrace, erode, rain, sharpen, pinch, smudge
* Path, ramp and river tools; holes; protection masks (by slope, height or texture)
* Combine modes (add, raise only, carve only, soft merge), slope limit and **Min / Max height limits**
* Falloff curves, custom brush tips, symmetry, stroke spacing, brush presets
* Selections, chunk copy and paste, height layers
* Brushes work across tile borders

**Painting**
* Texture painting with the real WorldLayer table, sizes per texture, auto texture by height and slope
* **Replace** one texture with another, **fill** cells with a texture, mark cells that are full (4 textures)
* Colour painting (burn, dodge, overlay, saturate and more)
* **Favourite texture and colour palettes** in sets, with `Alt + 1..9` keys
* Clutter (grass and small plants) presets

**Objects and world**
* Browse the model library with previews and your own **collections**
* Place, move, rotate and scale props with a gizmo; multi select; duplicate; snap to the ground
* Water bodies, creature spawns, zone and sky settings, zone music
* Zone contents: quests, events, lore and more are listed and shown in the world; places (`WorldLocation2`) can be set and moved

**Workflow**
* One undo history for all tools (`Ctrl+Z` / `Ctrl+Y`)
* Pen pressure for size and strength, where the tablet reports it
* A **Play** button that packs your changes, updates a local server and starts the game

## Requirements

| | |
|---|---|
| **System** | Windows 10 or 11, 64 bit |
| **Graphics** | A GPU with Vulkan or DirectX 12 support and current drivers |
| **Rust** | The stable toolchain, version 1.85 or newer (edition 2024). Installed with [rustup](https://rustup.rs) |
| **Build tools** | The "Desktop development with C++" part of the Visual Studio Build Tools (the MSVC linker) |
| **Memory** | 8 GB of RAM recommended; large zones stream many tiles |
| **Game files** | **Your own copy of the WildStar client.** No game data is part of this project |
| **Play button (optional)** | Python 3, a local NexusForever server setup and the WildStar client |

## Install and run

```powershell
git clone https://github.com/HockPacka/ParaWorldEdior.git
cd ParaWorldEdior
cargo run --release -p ParaWorldEditor
```

The first build takes a while because Bevy is large. Later builds are fast. Always use `--release` for real work:
a debug build of Bevy and the file readers is very slow.

On the first start, point the editor at your WildStar folder (**File > Choose Client Root**). The editor
finds `ClientData` itself and remembers the choice. Edits are saved into a separate
game folder (by default `WildStarDebug` next to the repository), so your client stays clean.

## Safety of your files

* The original client files are **only read**, never written, moved or converted.
* Changes are written as **loose files** in the game folder you choose, and the game prefers them over the packed originals.
* `Ctrl+S` saves tiles. Zone creation, zone music and places are written to the game folder at once.
* Before you test with a server, keep a copy of its tables; the tools keep `.original` copies of what they replace.

## Keyboard and mouse

| Key | What it does |
|---|---|
| `1` to `6` | Terrain, Paint, Water, Objects, NPCs, Zone |
| `F1` to `F5` | Terrain tool groups (press again for the next brush) |
| `+` / `-`, `Alt` + right drag | Brush size |
| `Shift` + wheel | Brush hardness (rotates a selected object in the Objects tab) |
| `Alt` + click | Pipette |
| `Alt` + `1`..`9` | Pick a palette entry |
| `Ctrl+Z` / `Ctrl+Y` | Undo / redo |
| `Ctrl+S` | Save |
| `W A S D`, `Q E`, right / middle drag | Move and turn the camera |
| `M` | Map |

The full list is in **Help > Keyboard Shortcuts**.

## Documentation

* [Area format and tools](README_AREA_FORMATS.md), [terrain sculpting](README_TERRAIN_SCULPT.md), [texture paint](README_TEXTURE_PAINT.md)
* [Models (M3, I3)](README_M3_I3.md), [prop viewer](README_PROP_VIEWER.md), [new area](README_NEW_AREA.md)
* [Client root setup](README_CLIENT_ROOT.md), [fast builds](README_FAST_BUILDS.md)
* [Render parity status](RENDER_PARITY_STATUS.md)

## Project layout

```text
src/                      the editor (Bevy and egui)
crates/wildstar_formats/  readers and writers for the game formats; no Bevy needed
assets/                   icons and shaders
```

## Tests

```powershell
cargo test --release -p ParaWorldEditor -p wildstar_formats
```

Some tests read real game data and are skipped unless you run them on purpose (`-- --ignored`).

## Contributing

Contributions are welcome. Please read [CONTRIBUTING.md](CONTRIBUTING.md) first. In short: fork the repository,
make your change on a branch, run the tests, and open a pull request. ParaWorld Editor is open source under the
AGPL v3 or later, so your contributions are under the same license.

Found a bug or have an idea? Open an [issue](https://github.com/HockPacka/ParaWorldEdior/issues). For security
problems, see [SECURITY.md](SECURITY.md).

## Acknowledgements

The WildStar file formats were worked out by reverse engineering, with the help of the community projects below.
Many thanks to their authors. Licenses are as stated by the projects; please check them before you reuse code.

| Project | Used as | License |
|---|---|---|
| [NexusVault](https://github.com/MarbleBag/NexusVault-Java) and [NexusVault-CLI](https://github.com/MarbleBag/NexusVault-CLI) by MarbleBag | Main format reference (binary templates for archive, `.area`, `.m3`, `.tbl`, `.tex`), archive browsing | AGPL v3 |
| [Halon](https://github.com/Narthorn/Halon) by Narthorn | Reference for the `.index` and `.archive` layout | GPL v3 |
| [Nexus.Archive](https://github.com/NexusForever/Nexus.Archive) | Reference for reading and writing archives | GPL v3 |
| [NexusForever](https://github.com/NexusForever/NexusForever) | Reference readers for `.area` and `.map`; the local test server of the Play button | AGPL v3 |
| [DtblReader](https://github.com/Jadd/DtblReader) by Jadd | Viewer for `.tbl` tables | MIT |
| [wildstar-api-docs](https://github.com/Hammster/wildstar-api-docs) by Hammster | Lua API documentation | see project |

Fields that the references do not cover were found by analysing the game client and
checked against the game data. For example, the `.m3` material layer is 0x128 bytes in the build we tested, not
the size in the NexusVault template.

The editor is built on [Bevy](https://bevyengine.org), [egui](https://github.com/emilk/egui) and
[bevy_egui](https://github.com/vladbat00/bevy_egui).

## Legal

ParaWorld Editor is an independent fan project. It is **not affiliated with, endorsed by or supported by**
NCSOFT, Carbine Studios or any game company. *WildStar* and all related names, game files and artwork belong to
their owners. This repository contains no game files, and you need your own legal copy of the game. The editor
only reads and changes files you already have.

## License

ParaWorld Editor is free software under the **GNU Affero General Public License, version 3 or later** (AGPL-3.0-or-later).
See [LICENSE.md](LICENSE.md).

* You may use it for any purpose, **including commercial work**.
* You may change it and share it, but you must **keep it open**: if you pass it on, you must offer the source
  code under the same license.
* The maps, mods and other files you make with the editor are yours; the license covers only the program.
