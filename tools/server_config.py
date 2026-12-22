#!/usr/bin/env python3
"""Where the private server lives, for every tool that hands data to it.

The editor works with two folders: the WildStar client (paraworld_game_folder.txt)
and the server. The server is described by `paraworld_server.json` in the
repository folder (or the environment variable PARAWORLD_SERVER for the folder):

    {"kind": "bezgelor", "folder": "D:/path/to/bezgelor"}

The kind is recognised by the folder; `kind` only counts where that fails. Supported:
  nexusforever  tables in <build>/tbl, terrain in <build>/map/<Map>.nfmap
  bezgelor      JSON tables and <Map>.bzt/.bzz in its data/terrain directories (bezgelor_sync.py);
                "data" and "terrain" in the config name them (default ~/.local/share/bezgelor)
"""
import glob
import json
import os

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
CONFIG = os.path.join(ROOT, 'paraworld_server.json')
# Without a choice: the Bezgelor beside the editor, else the NexusForever there.
DEFAULT = os.path.join(ROOT, 'bezgelor')
if not os.path.isdir(os.path.join(DEFAULT, 'apps', 'bezgelor_data')):
    DEFAULT = os.path.join(ROOT, 'NexusForever', 'Source', 'NexusForever.WorldServer')


def config():
    """The parsed paraworld_server.json ({} when there is none)."""
    try:
        with open(CONFIG, encoding='utf-8') as f:
            return json.load(f)
    except (OSError, ValueError):
        return {}


def load():
    """(kind, folder) of the configured server."""
    config_ = config()
    folder = find(os.path.abspath(os.environ.get('PARAWORLD_SERVER') or config_.get('folder') or DEFAULT))
    kind = detect(folder)
    return (config_.get('kind') or kind).lower() if kind == 'unknown' else kind, folder


def certain(folder):
    """The kind by what only this server has, or None."""
    for data in [os.path.join(folder, 'apps', 'bezgelor_data')] + glob.glob(
            os.path.join(glob.escape(folder), 'lib', 'bezgelor_data-*')):
        if os.path.isdir(os.path.join(data, 'priv', 'data')):
            return 'bezgelor'
    if any(os.path.isfile(os.path.join(folder, n)) for n in (
            'WorldServer.json', 'WorldServer.example.json', 'NexusForever.WorldServer.csproj',
            'NexusForever.WorldServer.exe', 'NexusForever.WorldServer.dll')):
        return 'nexusforever'
    return None


def detect(folder):
    if certain(folder):
        return certain(folder)
    if os.path.isfile(os.path.join(folder, 'mix.exs')) or os.path.isdir(os.path.join(folder, 'apps')):
        return 'bezgelor'
    if os.path.isdir(os.path.join(folder, 'bin')) or os.path.isdir(os.path.join(folder, 'tbl')):
        return 'nexusforever'
    return 'unknown'


def find(chosen):
    """The server folder meant by `chosen`: itself, one below it or one it lies in
    (same order as find_server in the editor)."""
    def inner(folder):
        return os.path.join(folder, 'Source', 'NexusForever.WorldServer')
    places = [inner(chosen), chosen]
    above = chosen
    for _ in range(5):
        if os.path.dirname(above) == above:
            break
        above = os.path.dirname(above)
        places.append(above)
    for place in places:
        if certain(place):
            return place
    try:
        below = sorted(e.path for e in os.scandir(chosen) if e.is_dir())
    except OSError:
        below = []
    for folder in below:
        for place in (inner(folder), folder):
            if certain(place):
                return place
    return chosen


def nexusforever_builds(folder):
    """Folders that hold a tbl and a map folder next to each other (the build output)."""
    places = [folder] + glob.glob(os.path.join(folder, 'bin', '*', '*'))
    return [p for p in places if os.path.isdir(os.path.join(p, 'tbl'))]


def tables():
    """Table folders of the server, or [] when this server kind is not supported."""
    kind, folder = load()
    return [os.path.join(b, 'tbl') for b in nexusforever_builds(folder)] if kind == 'nexusforever' else []


def maps():
    """The folder with the <Map>.nfmap files, or None."""
    kind, folder = load()
    if kind != 'nexusforever':
        return None
    builds = nexusforever_builds(folder)
    return os.path.join(builds[-1], 'map') if builds else None


def explain():
    kind, folder = load()
    if kind == 'nexusforever':
        return 'Server: NexusForever in %s' % folder
    if kind == 'bezgelor':
        return 'Server: Bezgelor in %s' % folder
    return 'Server: folder %s is not a known server (NexusForever or Bezgelor). Write paraworld_server.json.' % folder
