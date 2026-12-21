#!/usr/bin/env python3
"""Where the private server lives, for every tool that hands data to it.

The editor works with two folders: the WildStar client (paraworld_game_folder.txt)
and the server. The server is described by `paraworld_server.json` in the
repository folder (or the environment variable PARAWORLD_SERVER for the folder):

    {"kind": "nexusforever", "folder": "D:/path/to/NexusForever/Source/NexusForever.WorldServer"}

`kind` is optional; it is guessed from the folder. Supported:
  nexusforever  tables in <build>/tbl, terrain in <build>/map/<Map>.nfmap
  bezgelor      JSON tables and <Map>.bzt/.bzz in its data/terrain directories (bezgelor_sync.py);
                "data" and "terrain" in the config name them (default ~/.local/share/bezgelor)
"""
import glob
import json
import os

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
CONFIG = os.path.join(ROOT, 'paraworld_server.json')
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
    folder = os.environ.get('PARAWORLD_SERVER') or config_.get('folder') or DEFAULT
    # The folder of the whole NexusForever checkout is as good as its world server folder.
    inner = os.path.join(folder, 'Source', 'NexusForever.WorldServer')
    if os.path.isdir(inner):
        folder = inner
    return (config_.get('kind') or detect(folder)).lower(), os.path.abspath(folder)


def detect(folder):
    if os.path.isfile(os.path.join(folder, 'mix.exs')) or os.path.isdir(os.path.join(folder, 'apps')):
        return 'bezgelor'
    if os.path.isdir(os.path.join(folder, 'bin')) or glob.glob(os.path.join(folder, 'NexusForever.WorldServer*')):
        return 'nexusforever'
    return 'unknown'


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
