#!/usr/bin/env python3
"""Hand the editor's changes to a Bezgelor server.

Bezgelor reads two kinds of files that NexusForever does not:
  * JSON tables made from the client's .tbl (World.json, WorldZone.json, ...), in its data
    directory (BezgelorData.DataDir: BEZGELOR_DATA_DIR, else ~/.local/share/bezgelor/data)
  * terrain heights and zones as <Map>.bzt / <Map>.bzz in its terrain directory
    (BEZGELOR_TERRAIN_DIR, else ~/.local/share/bezgelor/terrain)
Both are made from the same files the editor saves (<game>/DB/*.tbl, <game>/Map/<Map>/*.area), with
Bezgelor's own extractors (tools/tbl_extractor/extract_game_data.py, tools/terrain/extract_terrain.py):
this module only calls them, so the format stays whatever Bezgelor reads.

paraworld_server.json may name the two directories ("data", "terrain"); without them an extraction in
the server's own folder (bezgelor/data) is found too. bezgelor_server.py hands both to the server when it
starts it. The server reads its files at start: restart it after a change.
"""
import hashlib
import json
import os
import shutil
import subprocess
import sys
import tempfile

import server_config
import ws_mods

HOME = os.path.expanduser('~')


CORE = ('creatures.json', 'quests.json', 'Spell4Effects.json')


def missing_core(data):
    """The core tables (the same three the server checks) that are not in `data`."""
    return [n for n in CORE if not os.path.isfile(os.path.join(data, n))]


def share_folder():
    """Where Bezgelor looks by itself."""
    return os.path.join(os.environ.get('XDG_DATA_HOME') or os.path.join(HOME, '.local', 'share'), 'bezgelor')


def folders():
    """(bezgelor repository, data dir, terrain dir)."""
    config = server_config.config()
    _, repo = server_config.load()
    share = share_folder()
    data = config.get('data') or os.environ.get('BEZGELOR_DATA_DIR')
    beside = share
    if not data:
        # The extraction may also lie in the server's folder (bezgelor/data).
        beside = next((p for p in (share, repo) if not missing_core(os.path.join(p, 'data'))), share)
        data = os.path.join(beside, 'data')
    terrain = config.get('terrain') or os.environ.get('BEZGELOR_TERRAIN_DIR') or os.path.join(beside, 'terrain')
    return repo, os.path.abspath(data), os.path.abspath(terrain)


def run(script, *args, quiet=False):
    result = subprocess.run([sys.executable, '-I', script, *args], capture_output=True, text=True)
    for line in result.stdout.splitlines():
        if line.strip() and not quiet:
            print('  ' + line)
    if result.returncode:
        print('  failed:', (result.stderr or '').strip().splitlines()[-1:] or result.returncode)
    return result.returncode == 0


def retail_maps():
    """{lower case name: name} of the maps in the user's own, untouched client; None when it is not known."""
    path = os.path.join(ws_mods.ORIGINAL, 'Patch', 'ClientData.index')
    if not os.path.isfile(path):
        return None
    index = ws_mods.Index(path)
    maps = index.folder(index.root_folder).dirs.get('map')
    return {low: name for low, (name, _) in index.folder(maps[1]).dirs.items()} if maps else {}


TABLES = 'paraworld_tables.json'  # which editor tables the JSON files were made from


def checksum(path):
    with open(path, 'rb') as f:
        return hashlib.sha1(f.read()).hexdigest()


def tables_handed_over(data):
    try:
        with open(os.path.join(data, TABLES), encoding='utf-8') as f:
            return json.load(f)
    except (OSError, ValueError):
        return None


def newest(data, terrain_dir):
    """When the files the server reads at its start last changed (its own caches do not count)."""
    times = [0.0]
    for folder in (data, terrain_dir):
        if os.path.isdir(folder):
            with os.scandir(folder) as entries:
                times += [e.stat().st_mtime for e in entries if e.name.lower().endswith(('.json', '.bzt', '.bzz'))]
    return max(times)


def tables(repo, data, client):
    """The changed server tables as JSON in the data directory."""
    db = os.path.join(client, 'DB')
    loose = [n for n in ws_mods.SERVER_TABLES if os.path.isfile(os.path.join(db, n))]
    sums = {n: checksum(os.path.join(db, n)) for n in loose}
    if not loose or tables_handed_over(data) == sums:
        return False
    with tempfile.TemporaryDirectory() as work:
        # Bezgelor's extractor reads a folder of .tbl; only the tables the editor wrote are in it.
        for name in loose:
            shutil.copyfile(os.path.join(db, name), os.path.join(work, name))
        texts = os.path.join(data, 'texts.json')
        extractor = os.path.join(repo, 'tools', 'tbl_extractor', 'extract_game_data.py')
        os.makedirs(data, exist_ok=True)
        if not run(extractor, work, data, '--only', *loose, *(['--texts', texts] if os.path.isfile(texts) else [])):
            raise SystemExit('The changed tables did not reach the server.')
    with open(os.path.join(data, TABLES), 'w', encoding='utf-8') as f:
        json.dump(sums, f)
    print('restart the world server: Bezgelor tables updated in', data)
    return True


def loose_areas(client):
    """{map: {file: time}} of the tiles in the game folder."""
    maps = os.path.join(client, 'Map')
    found = {}
    for name in sorted(os.listdir(maps)) if os.path.isdir(maps) else []:
        folder = os.path.join(maps, name)
        files = [f for f in os.listdir(folder) if f.lower().endswith('.area')] if os.path.isdir(folder) else []
        if files:
            found[name] = {f: os.path.getmtime(os.path.join(folder, f)) for f in sorted(files)}
    return found


def marker(out, name):
    """Says that <Map>.bzt holds tiles of the editor, and which."""
    return os.path.join(out, name + '.paraworld')


def handed_over(out, name):
    try:
        with open(marker(out, name), encoding='utf-8') as f:
            return json.load(f)
    except (OSError, ValueError):
        return None


def convert(repo, out, name, areas):
    os.makedirs(out, exist_ok=True)
    return run(os.path.join(repo, 'tools', 'terrain', 'extract_terrain.py'), '--maps', name, '--areas', areas, '--out', out)


def convert_retail(repo, out, name, own=None):
    """A map of the client: all of its original tiles, with the edited ones (folder, names) on top."""
    with tempfile.TemporaryDirectory(prefix='paraworld-', dir=out) as work:
        if not run(os.path.join(repo, 'tools', 'archive', 'unpack.py'), 'extract',
                   os.path.join(ws_mods.ORIGINAL, 'Patch', 'ClientData.index'), 'Map/%s/*.area' % name, work, quiet=True):
            return False
        folder = os.path.join(work, 'Map', name)
        if own:
            there = {f.lower(): f for f in os.listdir(folder)}
            for file in own[1]:
                shutil.copyfile(os.path.join(own[0], file), os.path.join(folder, there.get(file.lower(), file)))
        return convert(repo, out, name, work)


def terrain(repo, out, client):
    """<Map>.bzt / .bzz for every map whose tiles in the game folder are not the ones the server has."""
    loose = loose_areas(client)
    retail = retail_maps()
    # Tiles taken away again: the map goes back to what is left of it.
    known = {n.lower() for n in loose}
    before = [f[:-len('.paraworld')] for f in os.listdir(out) if f.endswith('.paraworld')] if os.path.isdir(out) else []
    for name in before:
        if name.lower() not in known and retail and name.lower() in retail:
            loose[name] = {}
    changed = False
    for name, files in loose.items():
        target = os.path.join(out, name + '.bzt')
        if os.path.isfile(target) and handed_over(out, name) == files:
            continue
        folder = os.path.join(client, 'Map', name)
        if retail and name.lower() in retail:
            os.makedirs(out, exist_ok=True)
            ok = convert_retail(repo, out, retail[name.lower()], (folder, files))
        elif retail is None and not os.path.exists(marker(out, name)) and os.path.exists(target):
            print('  %s: a terrain file that is not ours exists, left alone' % name)
            continue
        else:
            ok = convert(repo, out, name, client)
        if not ok:
            raise SystemExit('The terrain of %s did not reach the server.' % name)
        with open(marker(out, name), 'w', encoding='utf-8') as f:
            json.dump(files, f)
        changed = True
    if changed:
        print('restart the world server: Bezgelor terrain updated in', out)
    return changed


def missing_terrain(out):
    """Maps of the client the server has no terrain file for."""
    return [name for low, name in sorted((retail_maps() or {}).items())
            if not os.path.isfile(os.path.join(out, name + '.bzz'))]  # written last


def original_terrain():
    """The terrain of all maps of the client, once (some minutes)."""
    from concurrent.futures import ThreadPoolExecutor
    repo, _, out = folders()
    os.makedirs(out, exist_ok=True)
    todo = missing_terrain(out)
    print('Terrain of %d maps ...' % len(todo), flush=True)
    with ThreadPoolExecutor(4) as pool:
        done = list(pool.map(lambda name: convert_retail(repo, out, name), todo))
    print('%d of %d maps done' % (sum(done), len(todo)))
    return all(done)


def main(client):
    repo, data, out = folders()
    if not os.path.isfile(os.path.join(repo, 'tools', 'terrain', 'extract_terrain.py')):
        print('Bezgelor folder %s has no tools/terrain/extract_terrain.py: not a Bezgelor checkout?' % repo)
        return
    print('Bezgelor data: %s\nBezgelor terrain: %s' % (data, out))
    tables(repo, data, client)
    terrain(repo, out, client)


if __name__ == '__main__':
    if '--original-terrain' in sys.argv:
        sys.exit(0 if original_terrain() else 1)
    main(os.path.abspath(sys.argv[sys.argv.index('--client') + 1]) if '--client' in sys.argv else ws_mods.DEBUG)
