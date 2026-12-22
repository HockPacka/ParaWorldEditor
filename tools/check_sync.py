#!/usr/bin/env python3
"""Report whether the client files and the server agree on the maps made with the editor.

  python tools/check_sync.py [--client <game folder>] [--json|--tsv]

For every map folder in <game>/Map this checks: the world row in World.tbl (client copy and
server copy), the terrain in the server's <map>.nfmap (Bezgelor: <map>.bzt), whether the loose files are packed into
the client archive, whether the changed tables reached the server, and whether the running
world server started after the last change. Each line is "OK", "WARN" or "FAIL" plus a text.
Nothing is changed.
"""
import glob
import json
import os
import subprocess
import sys

client = os.path.abspath(sys.argv[sys.argv.index('--client') + 1]) if '--client' in sys.argv else None
if client:
    os.environ['PARAWORLD_GAME'] = client

import make_world_map as m  # noqa: E402
import server_config  # noqa: E402
import update_server_map as usm  # noqa: E402
import ws_mods  # noqa: E402

GAME = m.GAME
ws_mods.DEBUG = GAME
lines = []


def add(level, text, where=''):
    lines.append({'level': level, 'where': where, 'text': text})


def read(path):
    with open(path, 'rb') as f:
        return f.read()


def process_start(name):
    """Start time of a running process (seconds since the epoch), or None."""
    try:
        out = subprocess.run(
            ['powershell', '-NoProfile', '-Command',
             "(Get-Process %s -ErrorAction SilentlyContinue | Select-Object -First 1).StartTime"
             ".ToUniversalTime().ToString('o')" % name],
            capture_output=True, text=True, timeout=20).stdout.strip()
        if not out:
            return None
        import datetime
        return datetime.datetime.fromisoformat(out.rstrip('Z').split('.')[0]).replace(
            tzinfo=datetime.timezone.utc).timestamp()
    except Exception:
        return None


def world_rows(data):
    table = m.Table(data)
    return {table.get(r, 1).lower(): table.get(r, 0) for r in table.rows}


def main():
    kind, folder = server_config.load()
    add('OK' if kind in ('nexusforever', 'bezgelor') else 'WARN', server_config.explain(), 'Server')
    if not os.path.isfile(os.path.join(GAME, 'Patch', 'ClientData.archive')):
        add('FAIL', 'Game folder %s is not a client (Patch/ClientData.archive is missing).' % GAME, 'Client')
        return
    maps = os.path.join(GAME, 'Map')
    names = sorted(n for n in os.listdir(maps)
                   if os.path.isdir(os.path.join(maps, n))
                   and glob.glob(os.path.join(maps, n, '*.area'))) if os.path.isdir(maps) else []
    if not names:
        add('WARN', 'The game folder has no map of its own (Map/<name>/*.area).', 'Client')
    state = ws_mods.state_path()
    packed_at = os.path.getmtime(state) if os.path.isfile(state) else None
    packed = set()
    if packed_at:
        packed = {p.lower().replace('\\', '/') for p in json.load(open(state))['files']}

    client_world = os.path.join(GAME, 'DB', 'World.tbl')
    server_tables = server_config.tables()
    server_world = os.path.join(server_tables[0], 'World.tbl') if server_tables else None
    client_rows = world_rows(read(client_world)) if os.path.isfile(client_world) else {}
    server_rows = world_rows(read(server_world)) if server_world and os.path.isfile(server_world) else {}
    server_maps = server_config.maps()
    bezgelor = None
    if kind == 'bezgelor':
        import bezgelor_sync
        _, data, terrain = bezgelor_sync.folders()
        bezgelor = {'data': data, 'terrain': terrain, 'loose': bezgelor_sync.loose_areas(GAME)}
        missing = bezgelor_sync.missing_core(data)
        if missing:
            add('FAIL', 'The game data is missing in %s (%s): File > Settings > Prepare Bezgelor data.' % (
                data, ', '.join(missing)), 'Server')
        else:
            add('OK', 'Game data in %s' % data, 'Server')
        lacking = bezgelor_sync.missing_terrain(terrain)
        if lacking:
            add('WARN', 'No terrain for %d of the client\'s maps (%s ...): File > Settings > Prepare Bezgelor data.' % (
                len(lacking), ', '.join(lacking[:3])), 'Server')
        try:
            with open(os.path.join(data, 'World.json'), encoding='utf-8') as f:
                rows = json.load(f)
            rows = rows if isinstance(rows, list) else next(v for v in rows.values() if isinstance(v, list))
            server_rows = {r['assetPath'].lower(): r['ID'] for r in rows if r.get('assetPath')}
        except (OSError, ValueError, StopIteration):
            server_rows = {}
    newest_change = 0.0

    for name in names:
        asset = ('map\\' + name).lower()
        tiles = usm.loose_tiles(GAME, name)
        add('OK', '%d tile(s) in the game folder' % len(tiles), name)
        for tile, path in tiles.items():
            newest_change = max(newest_change, os.path.getmtime(path))
        # 1. world row, client side
        world = client_rows.get(asset)
        if world is None:
            add('FAIL', 'No row in the client World.tbl: the game cannot enter the map. Save in the editor '
                'or run tools/register_world.py.', name)
        else:
            add('OK', 'World %d in the client table' % world, name)
            if kind in ('nexusforever', 'bezgelor'):
                if server_rows.get(asset) == world:
                    add('OK', 'World %d is also in the server table' % world, name)
                else:
                    add('FAIL', 'The server table has no row for this map (or another id). Sync, then restart '
                        'the world server.', name)
        # 2. server terrain
        if kind == 'nexusforever' and server_maps:
            target = os.path.join(server_maps, name + '.nfmap')
            if not os.path.isfile(target):
                add('FAIL', 'No server map %s.nfmap: creatures and walking will not work.' % name, name)
            else:
                try:
                    _, grids = usm.read_map(read(target))
                except SystemExit as e:
                    add('FAIL', 'Server map unreadable: %s' % e, name)
                    grids = None
                if grids is not None:
                    missing = [t for t in tiles if t not in grids]
                    stale = [t for t, p in tiles.items() if t in grids and usm.server_grid(t, p) != grids[t]]
                    if missing:
                        add('FAIL', 'Server map lacks %d tile(s).' % len(missing), name)
                    elif stale:
                        add('FAIL', 'Server terrain differs from the editor in %d tile(s): sync.' % len(stale), name)
                    else:
                        add('OK', 'Server terrain matches all %d tile(s)' % len(tiles), name)
                newest_change = max(newest_change, os.path.getmtime(target))
        if bezgelor:
            if not os.path.isfile(os.path.join(bezgelor['terrain'], name + '.bzt')):
                add('FAIL', 'The server has no terrain for this map: sync.', name)
            elif bezgelor_sync.handed_over(bezgelor['terrain'], name) != bezgelor['loose'].get(name):
                add('FAIL', 'The server terrain is not from the saved tiles: sync.', name)
            else:
                add('OK', 'Server terrain matches all %d tile(s)' % len(tiles), name)
        # 3. client archive
        later = [os.path.basename(p) for p in tiles.values() if packed_at is None or os.path.getmtime(p) > packed_at]
        listed = any(p.startswith('map/' + name.lower() + '/') for p in packed)
        if not packed_at or (not listed and tiles):
            add('WARN', 'Not packed into the client archive yet. Play (or a save with the game closed) does it.', name)
        elif later:
            add('WARN', '%d tile(s) changed after the last packing: Play packs them (not possible while the '
                'game runs).' % len(later), name)
        else:
            add('OK', 'Packed into the client archive', name)

    # 4. tables
    if bezgelor:
        own = {t: bezgelor_sync.checksum(os.path.join(GAME, 'DB', t)) for t in ws_mods.SERVER_TABLES
               if os.path.isfile(os.path.join(GAME, 'DB', t))}
        if own and bezgelor_sync.tables_handed_over(bezgelor['data']) != own:
            add('FAIL', 'Changed tables did not reach the server: sync.', 'Tables')
        elif own:
            add('OK', 'The server has all %d changed tables' % len(own), 'Tables')
    for table in ws_mods.SERVER_TABLES:
        own = os.path.join(GAME, 'DB', table)
        if not os.path.isfile(own):
            continue
        newest_change = max(newest_change, os.path.getmtime(own))
        if kind != 'nexusforever' or not server_tables:
            continue
        copy = os.path.join(server_tables[0], table)
        if not os.path.isfile(copy) or read(copy) != read(own):
            add('FAIL', 'Changed table %s did not reach the server: sync.' % table, 'Tables')
        else:
            add('OK', '%s is the same on client and server' % table, 'Tables')
    if packed_at:
        late = [t for t in glob.glob(os.path.join(GAME, 'DB', '*.tbl')) if os.path.getmtime(t) > packed_at]
        if late:
            add('WARN', '%d table(s) in the game folder are newer than the last packing: %s' % (
                len(late), ', '.join(sorted(os.path.basename(t) for t in late)[:6])), 'Tables')

    # 5. running servers
    if kind == 'nexusforever':
        started = process_start('NexusForever.WorldServer')
        if started is None:
            add('WARN', 'The world server is not running (Play or Server > Restart starts it).', 'Server')
        elif newest_change > started + 2:
            add('WARN', 'The world server started before the latest change: restart it (Server menu).', 'Server')
        else:
            add('OK', 'The world server started after the latest change', 'Server')
    elif bezgelor:
        import bezgelor_server
        if not bezgelor_server.listening():
            add('WARN', 'Bezgelor is not running (Play or Server > Restart starts it).', 'Server')
        elif bezgelor_server.up_to_date():
            add('OK', 'Bezgelor has read the latest data', 'Server')
        elif bezgelor_server.ask('ping'):
            add('WARN', 'Bezgelor started before the latest change: Play restarts it.', 'Server')
        else:
            add('WARN', 'Bezgelor runs without the latest data. ' + bezgelor_server.BY_HAND, 'Server')


if __name__ == '__main__':
    main()
    if '--json' in sys.argv:
        print(json.dumps(lines))
    elif '--tsv' in sys.argv:  # for the editor: level, place, text
        for line in lines:
            print('\t'.join([line['level'], line['where'], line['text'].replace('\t', ' ')]))
    else:
        for line in lines:
            print('%-4s %-14s %s' % (line['level'], line['where'], line['text']))
        if any(l['level'] == 'FAIL' for l in lines):
            sys.exit(1)
