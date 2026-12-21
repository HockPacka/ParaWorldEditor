# ParaWorld Editor

A world editor for WildStar: sculpt terrain, paint texture layers, place objects, creatures and clutter,
and play the result on your own private server (NexusForever, Bezgelor support is experimental).
Saving hands the map to the game copy and to the server automatically.

**Not affiliated with NCSOFT or Carbine. No game data is included: you need your own WildStar client.**
See [NOTICE.md](NOTICE.md).

## Use

1. Install Python 3.8 or newer and run once: `python -m pip install numpy`.
2. Build the editor (Rust, see [docs/editor/EDITOR.md](docs/editor/EDITOR.md)) or take a release zip.
3. Start it. The settings open and show what is missing: your WildStar folder, a game copy
   (the editor makes it, about 16 GB), your private server folder.
4. Edit terrain. Press Save; restart the world server when the editor says so; press Play.

`tools/package_editor.py` makes the folder you can hand to other people (editor and its tools).
Bezgelor: [docs/bezgelor_einrichten.md](docs/bezgelor_einrichten.md) (German).

## Contributing

License: see [LICENSE](LICENSE) and [COPYRIGHT](COPYRIGHT). Copyleft: free to use, also commercially;
changed versions you distribute must stay open under the same license. Contributions are welcome,
see [CONTRIBUTING.md](CONTRIBUTING.md).
