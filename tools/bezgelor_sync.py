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

paraworld_server.json may name the two directories ("data", "terrain"). The server reads its files
at start: restart it after a change.
"""
import os
import shutil
import subprocess
import sys
import tempfile

import server_config
import ws_mods

HOME = os.path.expanduser('~')


def folders():
    """(bezgelor repository, data dir, terrain dir)."""
    config = server_config.config()
    _, repo = server_config.load()
    share = os.path.join(os.environ.get('XDG_DATA_HOME') or os.path.join(HOME, '.local', 'share'), 'bezgelor')
    data = config.get('data') or os.environ.get('BEZGELOR_DATA_DIR') or os.path.join(share, 'data')
    terrain = config.get('terrain') or os.environ.get('BEZGELOR_TERRAIN_DIR') or os.path.join(share, 'terrain')
    return repo, os.path.abspath(data), os.path.abspath(terrain)


def newer(source, target):
    return not os.path.exists(target) or os.path.getmtime(source) > os.path.getmtime(target)


def run(script, *args):
    result = subprocess.run([sys.executable, '-I', script, *args], capture_output=True, text=True)
    for line in result.stdout.splitlines():
        if line.strip():
            print('  ' + line)
    if result.returncode:
        print('  failed:', (result.stderr or '').strip().splitlines()[-1:] or result.returncode)
    return result.returncode == 0


RETAIL = 'World.retail.json'


def snapshot_retail(data):
    """The first sync keeps the extracted (retail) World.json: later runs tell the maps of the client
    from the maps the editor made by it."""
    source, copy = os.path.join(data, 'World.json'), os.path.join(data, RETAIL)
    if os.path.isfile(source) and not os.path.isfile(copy):
        shutil.copyfile(source, copy)


def retail_maps(data):
    """Lower case names of the retail maps, or None when the extraction was not seen before our first sync."""
    import json
    try:
        with open(os.path.join(data, RETAIL), encoding='utf-8') as f:
            worlds = json.load(f)
    except (OSError, ValueError):
        return None
    rows = worlds if isinstance(worlds, list) else next((v for v in worlds.values() if isinstance(v, list)), [])
    return {str(r.get('assetPath', '')).replace('\\', '/').split('/')[-1].lower() for r in rows}


def tables(repo, data, client):
    """The changed server tables as JSON in the data directory."""
    snapshot_retail(data)
    db = os.path.join(client, 'DB')
    loose = [n for n in ws_mods.SERVER_TABLES if os.path.isfile(os.path.join(db, n))]
    if not loose:
        return False
    changed = False
    with tempfile.TemporaryDirectory() as work:
        # Bezgelor's extractor reads a folder of .tbl; only the tables the editor wrote are in it.
        for name in loose:
            shutil.copyfile(os.path.join(db, name), os.path.join(work, name))
        texts = os.path.join(data, 'texts.json')
        extractor = os.path.join(repo, 'tools', 'tbl_extractor', 'extract_game_data.py')
        os.makedirs(data, exist_ok=True)
        before = {n: os.path.getmtime(os.path.join(data, n)) if os.path.exists(os.path.join(data, n)) else 0
                  for n in os.listdir(data)}
        if run(extractor, work, data, '--only', *loose, *(['--texts', texts] if os.path.isfile(texts) else [])):
            after = {n: os.path.getmtime(os.path.join(data, n)) for n in os.listdir(data)}
            changed = any(after[n] != before.get(n) for n in after)
    if changed:
        print('restart the world server: Bezgelor tables updated in', data)
    return changed


def terrain(repo, out, client, data):
    """<Map>.bzt / .bzz for every map folder of the game whose areas are newer than the file."""
    maps = os.path.join(client, 'Map')
    if not os.path.isdir(maps):
        return False
    todo = []
    retail = retail_maps(data)
    # A retail map's file (from the full client) is never overwritten by the few loose tiles of the
    # game folder: only maps without a file, or whose file we wrote (marker <Map>.paraworld).
    for name in sorted(os.listdir(maps)):
        folder = os.path.join(maps, name)
        areas = [os.path.join(folder, f) for f in os.listdir(folder) if f.lower().endswith('.area')] if os.path.isdir(folder) else []
        target = os.path.join(out, name + '.bzt')
        if retail is not None and name.lower() in retail:
            continue  # a map of the client: its terrain comes from the extraction, not from loose tiles
        if not areas or not any(newer(a, target) for a in areas):
            continue
        if os.path.exists(target) and not os.path.exists(os.path.join(out, name + '.paraworld')):
            print('  %s: a terrain file that is not ours exists, left alone' % name)
            continue
        todo.append(name)
    if not todo:
        return False
    os.makedirs(out, exist_ok=True)
    ok = run(os.path.join(repo, 'tools', 'terrain', 'extract_terrain.py'),
             '--maps', ','.join(todo), '--areas', client, '--out', out)
    if ok:
        for name in todo:  # marks the files as ours: only these are rewritten by later runs
            open(os.path.join(out, name + '.paraworld'), 'w').close()
        print('restart the world server: Bezgelor terrain updated in', out)
    return ok


def main(client):
    repo, data, out = folders()
    if not os.path.isfile(os.path.join(repo, 'tools', 'terrain', 'extract_terrain.py')):
        print('Bezgelor folder %s has no tools/terrain/extract_terrain.py: not a Bezgelor checkout?' % repo)
        return
    print('Bezgelor data: %s\nBezgelor terrain: %s' % (data, out))
    tables(repo, data, client)
    terrain(repo, out, client, data)


if __name__ == '__main__':
    main(os.path.abspath(sys.argv[sys.argv.index('--client') + 1]) if '--client' in sys.argv else ws_mods.DEBUG)
