# Tools and build steps

Everything you need to build, run, test and debug ParaWorld Editor, and what each helper in `tools/` does.
People and AI assistants alike should start here. Windows is the supported platform.

## 1. What to install

| Needed for | Install |
|---|---|
| Building the editor | Rust stable, 1.95 or newer (tested with 1.99) through [rustup](https://rustup.rs), and the *Visual Studio Build Tools* with the workload "Desktop development with C++" (the MSVC linker). |
| The helper tools | Python 3.8 or newer, then once: `python -m pip install numpy` |
| Cloning | Git |
| A GPU | One that Bevy/wgpu can use (DirectX 12 or Vulkan). |
| Playing your map | Your own legal WildStar client, plus a private server: NexusForever (.NET 10) or Bezgelor (Erlang, Elixir, PostgreSQL). See `bezgelor_einrichten.md` (German) for Bezgelor. |

## 2. Rust: build and run, step by step

```text
git clone https://github.com/HockPacka/ParaWorldEditor.git
cd ParaWorldEditor
cargo build                      # first build takes several minutes (Bevy is big); later builds are incremental
cargo run                        # starts the editor with an empty view
cargo run -- --area <file.area>  # starts it with one tile loaded
cargo build --release            # optimised build: target\release\ParaWorldEditor.exe
cargo test                       # more than 200 tests run without any game files; those that need a client are #[ignore]d
cargo check                      # fastest way to see compile errors
```

* `cargo fast` is an alias for `cargo run`, `cargo fast-check` for `cargo check` (`.cargo/config.toml`).
* The `dev` profile is optimised on purpose (Bevy, wgpu and the file readers are unusably slow at opt-level 0). Do not lower it.
* Do not enable Bevy's `dynamic_linking` feature; it needs a crate version that is not on crates.io.
* **The running editor locks its executable.** To build while an editor window is open, use another target folder:
  `CARGO_TARGET_DIR=target/dev2 cargo build` (PowerShell: `$env:CARGO_TARGET_DIR='target/dev2'; cargo build`).
* The project is a workspace: `src/` is the editor, `crates/wildstar_formats` the file readers and writers (no Bevy).
  `cargo test -p wildstar_formats` tests only the readers.
* Examples (small command line programs for the readers, in `crates/wildstar_formats/examples/`):
  `dump_model -- <file.m3|file.i3>` (structure of a model), `clutter_colors -- <file.m3>` (vertex colour statistics),
  `tint_stats -- <file.area>` (terrain colour map statistics), `validate_resources --release -- <client root> [step]`
  (loads real client files with the readers and resolves their references; `step` tests every n-th file). Run as
  `cargo run -p wildstar_formats --example <name> -- <arguments>`.

### First start

The editor opens its settings and shows a checklist of what is missing: your original WildStar folder (read only), a game copy that
the editor makes from it (about 16 GB, once), and your private server folder (NexusForever or Bezgelor). The editor finds the helper
tools by looking upward from its executable for `tools/ws_mods.py`, so run it from a checkout or from a folder made by
`tools/package_editor.py`. Settings live next to the tools: `paraworld_game_folder.txt`, `paraworld_original_client.txt`,
`paraworld_server.json`.

### Screenshot mode (look at what you changed without clicking)

```text
PARAWORLD_SHOT=out.png PARAWORLD_SHOT_AFTER=60 PARAWORLD_SHOT_FOCUS=x,y,z PARAWORLD_SHOT_ORBIT=dist,yaw,pitch \
  ParaWorldEditor --area <file.area>
```

PowerShell: `$env:PARAWORLD_SHOT='out.png'; ...; .\target\release\ParaWorldEditor.exe --area ...`.
`FOCUS` and `ORBIT` are both required, otherwise no picture is made. `AFTER` is in seconds after the tile has loaded; clutter and models
need 60 s or more. The program saves one PNG and exits. Use another `CARGO_TARGET_DIR` build if the editor is open.

### Debug and test switches

`PARAWORLD_CLUTTER_LOG=1` (per cell: which clutter model was placed how often, model sizes), `PARAWORLD_CLUTTER_NOGROUND=1` (clutter
without the ground colour), `PARAWORLD_NO_RAMPS=1`, `PARAWORLD_DISABLE_CLOUDS`, `PARAWORLD_NO_DRESSING`, `PARAWORLD_AIDS=slope,data,grid`
(overlays on for screenshots), `PARAWORLD_TOOL=<n>` (dock tab to open), `PARAWORLD_GAME` (game folder), `PARAWORLD_SERVER` (server folder),
`PARAWORLD_SKY_CAPTURE*` and `PARAWORLD_AREA_CAPTURE*` (sky and tile captures). The full list:
`grep -rho "PARAWORLD_[A-Z_0-9]*" src | sort -u`.

## 3. The helper tools (`tools/`)

All are run as `python tools/<name>.py ...` from the repository root. The editor calls most of them itself (Save, Play, Teleport,
setup checklist); you rarely need them by hand, but they are the way to check or repair things.

| Tool | What it does |
|---|---|
| `server_sync.py --client <game folder> [--no-pack]` | Everything after a save: registers new maps as worlds, hands the terrain and changed tables to the server, packs the loose files into the client archive. Cannot pack while the game runs (the archive is open): use `--no-pack` or close the game. |
| `ws_mods.py setup \| apply \| restore \| status` | The game copy: `setup` copies the original client (about 16 GB, once), `apply` packs the loose files (maps, tables, art) into the copy's archive, `restore` gives the copy its original content back. The original folder is only ever read. |
| `register_world.py [--client <game folder>] [--template 191]` | Gives every map folder under `<game>/Map` a world row in `DB/World.tbl`, so the client and the server can enter it. Existing rows are never changed. |
| `update_server_map.py` | Writes the terrain of loose `.area` tiles into the NexusForever map file (called by `server_sync.py`). |
| `bezgelor_sync.py [--client <game folder>]` | The same job for Bezgelor: extracts the changed tables with Bezgelor's own extractor and writes `<Map>.bzt/.bzz` terrain. On a retail map the original tiles stay and your edited ones are laid over them. |
| `bezgelor_server.py start \| stop \| restart \| ready \| status` | Starts and stops Bezgelor with its database. `ready` (what Play uses) starts it, or restarts it when its data is older than yours. It never stops a server you started by hand. |
| `parat.py` | Converts between `.area` and `.ParaT` tiles; the editor calls it. |
| `restart_server.py` | Restarts the private server so it reads the new data. NexusForever: only the world server. Bezgelor: through `bezgelor_server.py`. |
| `check_sync.py [--client <game folder>] [--json\|--tsv]` | Read-only report: do client files, server files and the running world server agree? Each line is OK, WARN or FAIL. |
| `paraworld_setup.py check \| copy \| bezgelor-data` | The setup checklist behind the editor's settings: what is ready, the 16 GB game copy, extracting Bezgelor's data. |
| `server_config.py` | Reads `paraworld_server.json` (server kind and folder); used by the other tools. |
| `make_world_map.py <map name> <zone id>` | Builds the world map picture for a zone. |
| `area_reader.py <file.area> [...]` | Reference reader for `.area` tiles (prints the cell and block layout). The truth the Rust reader is compared with. |
| `tbl_dump.py <output folder> [name part ...]` | Dumps `.tbl` game tables to CSV. **Careful:** the first argument is the output folder, not an option; `-h` would create a folder called `-h`, and without names it dumps all 384 tables. |
| `validate_formats.py` | Checks the documented formats against every file of a client (slow; writes a report). |
| `package_editor.py [--exe <file>] [--out <folder>]` | Builds a folder (default `dist/ParaWorldEditor`) with the release exe, the tools and a first-start note, for people who do not build the editor. |
| `play.ps1`, `start_debug_client.ps1`, `start_debug_server.ps1`, `restart_world_server.ps1`, `send_game_chat.ps1` | What the editor's Play and Teleport buttons run: start servers and client, restart the world server, type a chat line into the running client. |
| `Halon/` | A small archive library (GPL v3, by Narthorn) used by the tools to read and write the client's `.index` and `.archive` files. |

## 4. The usual loop

1. Edit in the editor, press **Save**. The editor writes loose files into the game copy and runs `server_sync.py`.
2. If the status line says the world server must restart, press **Restart server** (or run `python tools/restart_server.py`).
3. Press **Play**, or **Teleport** inside a running game, and look at the result.
4. Compare with the editor (same place, same camera). Fix. Repeat.

## 5. Pitfalls we already paid for

* "ClientDataEN.archive is in use": the game is still running. Close it, then run `server_sync.py` again.
* The editor in the way of `cargo build` (locked exe): use `CARGO_TARGET_DIR=target/dev2`.
* The client copy must not contain the raw weight and colour blocks of a tile (blocks 2 and 3): `ws_mods.py` leaves them out when packing;
  with them the game draws the ground plants wrongly. The loose file in the game folder keeps them for the editor.
* Never let a texture have different clutter entries (see `AGENTS.md`): use four equal ones.
* Screenshot mode without `PARAWORLD_SHOT_FOCUS` and `PARAWORLD_SHOT_ORBIT` makes no picture.
* Do not commit `target/`, game files, or `paraworld_*.txt` / `paraworld_server.json` (they hold your paths).
