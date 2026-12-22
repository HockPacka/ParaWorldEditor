# Guide for AI assistants and the people who use them

This file is for coding assistants (Claude Code, Codex, Copilot, Cursor, ...) and for the people who ask them to improve
ParaWorld Editor. Read it before you change anything. `CLAUDE.md` points here.

## What this is

ParaWorld Editor is a world editor for WildStar maps, written in Rust with Bevy 0.20 and egui (`bevy_egui`). It reads and
writes the game's own files (`.area` tiles, `.m3` / `.i3` models, `.tex`, `.tbl` tables, sky files). A map made with it is a
set of normal files. Saving copies them into a game folder and to a private server (NexusForever or Bezgelor), so you can press
*Play* and walk through your change. The project is licensed AGPL-3.0-or-later; see `LICENSE` and `CONTRIBUTING.md`.

## Hard rules (read these first)

1. **No game data in this repository.** No maps, textures, models, tables, archives, audio, screenshots taken from the game.
   Test data is built in code (see the fixtures in `src/terrain_paint.rs` and `src/clutter_native.rs`).
2. **No decompiled code.** Describe formats in your own words (field tables, bit meanings, measured examples). Do not paste
   disassembly, decompiler output, function names or addresses from the game executable, and do not add comments that quote them.
3. **Do not change the servers.** NexusForever and Bezgelor are separate projects. This editor only hands them files and data. Do
   not patch their handlers or core systems; work with data, tools and the editor.
4. **Never write into the user's original client.** The editor works on a copy (default `WildStarDebug`). Writes go to loose
   files in that copy; `tools/ws_mods.py` packs them into the copy's archive. Keep it that way.
5. **Never kill the user's processes** (editor, game, world server) or restart the server without being asked.
6. Keep the **UI text in English**, short and plain. Say what a button does in the hover text.
7. Back up before a destructive experiment, and say what you did. Do not push or publish unless the user asks.

## Build, test, run

The full steps (installing Rust, every helper tool, the usual loop, pitfalls) are in [docs/TOOLS_AND_BUILD.md](docs/TOOLS_AND_BUILD.md). The short version:

```text
cargo build                       # first build is long (Bevy); dev profile is optimised on purpose
cargo test                        # more than 200 unit tests run without any game files; the #[ignore]d ones need a client
cargo run -- --area <file.area>   # open one tile
```

If the editor is running (it locks `target/debug`), build into another folder: `CARGO_TARGET_DIR=target/dev2 cargo build`.
Python tools in `tools/` need Python 3.8+ and `numpy`.

Screenshot mode (no clicking needed; it saves one PNG and exits):

```text
PARAWORLD_SHOT=out.png PARAWORLD_SHOT_AFTER=60 PARAWORLD_SHOT_FOCUS=x,y,z PARAWORLD_SHOT_ORBIT=dist,yaw,pitch \
  ParaWorldEditor --area <file.area>
```

`FOCUS` and `ORBIT` are both needed. `AFTER` is seconds after the tile has loaded; clutter and models need 60 s or more.
Other switches: `PARAWORLD_CLUTTER_LOG=1` (per cell: which model was placed how often, model sizes), `PARAWORLD_CLUTTER_NOGROUND=1`
(clutter without ground colour), `PARAWORLD_NO_RAMPS=1` (terrain without the colour ramp), `PARAWORLD_DISABLE_CLOUDS`,
`PARAWORLD_NO_DRESSING`. Look at your screenshots before you say a visual change works.

## Where things are

| Place | What lives there |
|---|---|
| `crates/wildstar_formats/` | File readers and writers: `area` (and `area/*_write.rs` for height data, colour, textures, clutter, water, props, zones), `m3`, `i3`, `dgn`, `tex`, `tbl` and `table_write`, `sky`, `archive`, `assets` (index of the client files). No Bevy here. |
| `src/main.rs` | App set-up, the main egui layout and the tool docks. Large; prefer new modules to growing it. |
| `src/terrain*.rs`, `terrain_paint.rs`, `terrain_edit.rs`, `terrain_splat.*` | Ground mesh, height editing, texture and colour painting, the layer blend shader. |
| `src/clutter*.rs` | Grass and small plants: placement (`clutter_field.rs` is the live path, `clutter_native.rs` the catalog and table edits), selector painting (`clutter_paint.rs`), wind, rebuild. |
| `src/sky*.rs`, `water*`, `world_color.*` | Sky dome, clouds, fog, water, post processing. |
| `src/prop*.rs`, `npc*.rs`, `zone_*.rs`, `collections.rs` | Objects, creatures, zone content and collections. |
| `src/world_db.rs`, `bezgelor_npcs.rs` | Where NPCs are stored: the NexusForever world database, or Bezgelor's data folder. |
| `src/shaping.rs`, `erosion.rs`, `ridge.rs`, `river_course.rs`, `points.rs`, `zone_layers.rs`, `patch.rs` | Sculpting: shaping tools, water erosion, ridges, rivers, pulling points, height layers of a zone, copied ground. |
| `src/mcp.rs`, `mcp_tools*` | The built-in MCP server and its tools. Local connections only, off by default. |
| `src/parat.rs`, `own_materials.rs`, `material_ui.rs` | `.ParaT` tiles and maps with their own textures (`tools/parat.py` converts). |
| `src/streaming.rs`, `cross_tile.rs` | Loading many tiles; brushes that cross tile borders. |
| `src/area_save.rs`, `area_ops.rs`, `autosave.rs`, `history.rs` | Saving, autosave, undo. |
| `src/play.rs`, `debug_client.rs`, `setup.rs`, `client_data.rs` | Game folder, server folder, set-up checklist, Play button. They call the Python tools. |
| `tools/` | `server_sync.py` (save, register the world, update the server, pack into the client), `ws_mods.py`, `register_world.py`, `bezgelor_sync.py`, `bezgelor_server.py`, `parat.py`, `paraworld_setup.py`, `package_editor.py`, `area_reader.py` (reference reader), `tbl_dump.py`. |
| `docs/` | File format notes in our own words: `area_format.md`, `m3_*.md`, `i3_dgn_format.md`, `sky_*.md`; `bezgelor_einrichten.md` (German). `docs/editor/` has one note per editor feature. |

## How the data fits together (short)

* A **tile** is 512 m x 512 m and has 16 x 16 **cells** of 32 m. Each cell holds numbered **blocks** (height, texture weights,
  colour, clutter selectors, flags). Block sizes and meanings are in `docs/area_format.md`. Saving rewrites only the blocks that
  changed and keeps unknown data byte for byte.
* A **WorldLayer** (texture) row has four clutter preset ids; a **WorldClutter** row has up to six models, a density and a scale
  range. The editor writes changed tables as loose files into the game copy.
* **Clutter selection.** The editor reproduces the client's rule (random positions, layer by blend weight, selector bits choose the
  preset, density test). Measured fact: when the four presets of one texture differ, the client's choice cannot be predicted from
  the data. So the editor writes **four equal presets** per texture ("Set all four presets" in the Clutter tab) and warns when a
  texture has different ones. Do not undo this without a new measurement in the game.

## Open problems you can work on

* Clutter colour: the editor multiplies the plant by the ground tint; the game's plants look more brown-red or violet. Needs a
  calibrated comparison (same place, same plant, editor and game).
* Sky: some fields are not mapped yet (`docs/sky_field_semantics.md`).
* Tile seams and the world map overview.
* A Rust port of the Python tools, so the editor needs no Python.
* More languages for the UI.

## How to work well here

* Ask for a **comparison picture** (editor and game, same place) before you "fix" how something looks. Changes to rendering without
  a reference tend to make it worse.
* Add a unit test with a **built-in fixture** for every behaviour you change in file handling or painting. Round-trip tests
  (read, edit, write, read) catch most format mistakes.
* Keep new settings in the existing files next to the editor (`paraworld_*.txt`, `paraworld_server.json`); do not add a new place.
* When a measurement settles a question, write it into `docs/` in your own words (what was tried, what was seen).
* Small, focused commits. The commit message says what changed and why.
