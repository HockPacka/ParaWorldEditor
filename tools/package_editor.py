#!/usr/bin/env python3
"""Make a folder a user can unpack anywhere: the editor, and the tools it calls.

  python tools/package_editor.py [--exe <ParaWorldEditor.exe>] [--out dist/ParaWorldEditor]

The editor finds its tools in a `tools` folder next to it (debug_client::repository), and keeps its
settings (game folder, server, your client) in files beside it, so the folder is the whole installation.
Needs on the user's machine: Python 3.8+ with numpy, and a WildStar client. NexusForever or Bezgelor is
chosen in the editor's settings.
"""
import argparse
import os
import shutil
import sys

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
TOOLS = ROOT + os.sep + 'tools'
PYTHON = ['area_reader', 'bezgelor_server', 'bezgelor_sync', 'check_sync', 'make_world_map', 'parat', 'paraworld_setup', 'register_world',
          'restart_server', 'server_config', 'server_sync', 'tbl_dump', 'update_server_map', 'validate_formats', 'ws_mods']
SCRIPTS = ['bezgelor_ask.exs', 'nexusforever_source.ps1', 'play.ps1', 'restart_world_server.ps1', 'send_game_chat.ps1', 'start_debug_client.ps1', 'start_debug_server.ps1']
FOLDERS = ['Halon']
# Licence and notice files, copied when the checkout has them (the public repository does).
LEGAL = ['LICENSE', 'COPYRIGHT', 'NOTICE.md', 'README.md']

FIRST = """ParaWorld Editor
================
1. Install Python 3.8 or newer (python.org) and run once:  python -m pip install numpy
2. Start ParaWorldEditor.exe. The settings open by themselves and list what is still missing:
   - your WildStar folder (read only)
   - a game copy, which the editor makes from it (about 16 GB, once)
   - your private server folder: NexusForever or Bezgelor
3. Edit terrain. Saving hands the map to the client and the server; restart the world server when the editor says so.
Bezgelor additionally needs its game data (one button, a few minutes) and Erlang, Elixir and PostgreSQL to run.

This is version 0.0.2 (Alpha). Not affiliated with NCSOFT or Carbine; no game data is included.
ParaWorld Editor is free software under the GNU Affero General Public License v3 or later (LICENSE).
Source code, documentation and bug reports: https://github.com/HockPacka/ParaWorldEditor
"""


def main():
    ap = argparse.ArgumentParser()
    # In the private checkout the editor lives in WildstarTools/ParaWorldEditor; in the public repository it is the root.
    editor = ROOT if os.path.isfile(os.path.join(ROOT, 'Cargo.toml')) else os.path.join(ROOT, 'WildstarTools', 'ParaWorldEditor')
    ap.add_argument('--exe', default=os.path.join(editor, 'target', 'release', 'ParaWorldEditor.exe'))
    ap.add_argument('--out', default=os.path.join(ROOT, 'dist', 'ParaWorldEditor'))
    args = ap.parse_args()
    if not os.path.isfile(args.exe):
        sys.exit('No editor build at %s (cargo build --release first, or pass --exe)' % args.exe)
    shutil.rmtree(args.out, ignore_errors=True)
    os.makedirs(os.path.join(args.out, 'tools'))
    shutil.copy2(args.exe, args.out)
    for name in PYTHON:
        shutil.copy2(os.path.join(TOOLS, name + '.py'), os.path.join(args.out, 'tools'))
    for name in SCRIPTS:
        shutil.copy2(os.path.join(TOOLS, name), os.path.join(args.out, 'tools'))
    # The editor looks for these in an assets folder next to the exe: shaders, painting masks, script recipes.
    for name in ('shaders', 'masks', 'recipes'):
        folder = os.path.join(editor, 'assets', name)
        if os.path.isdir(folder):
            shutil.copytree(folder, os.path.join(args.out, 'assets', name))
    for name in LEGAL:
        if os.path.isfile(os.path.join(editor, name)):
            shutil.copy2(os.path.join(editor, name), args.out)
    for name in FOLDERS:
        shutil.copytree(os.path.join(TOOLS, name), os.path.join(args.out, 'tools', name),
                        ignore=shutil.ignore_patterns('__pycache__', '*.pyc'))
    with open(os.path.join(args.out, 'README_FIRST.txt'), 'w', encoding='utf-8') as f:
        f.write(FIRST)
    print('Packaged into', args.out)


if __name__ == '__main__':
    main()
