#!/usr/bin/env python3
"""Make every map folder of the game folder a world the client and server know.

  python tools/register_world.py [--client <game folder>] [--template 191]

The client and the server find a map through DB/World.tbl (id, asset path
`Map\\<name>`). A map the editor made (Map/ParaWorldTest/...) has no row there, so
nothing can enter it. For each folder under <game>/Map without a row a new row is
added as a copy of the template world (default 191, the unused retail map Test) and
written to <game>/DB/World.tbl; ws_mods.py packs it for the client and hands it to
the server. Rows that exist are never changed. Prints the id of every map.
"""
import os
import sys

if '--client' in sys.argv:
    os.environ['PARAWORLD_GAME'] = os.path.abspath(sys.argv[sys.argv.index('--client') + 1])
import make_world_map as m  # noqa: E402


def register(template=191):
    folder = os.path.join(m.GAME, 'Map')
    names = sorted(n for n in os.listdir(folder) if os.path.isdir(os.path.join(folder, n))) if os.path.isdir(folder) else []
    worlds = m.table('World')
    ids = {worlds.get(r, 1).lower(): worlds.get(r, 0) for r in worlds.rows}
    base = next((r for r in worlds.rows if worlds.get(r, 0) == template), None)
    added = []
    for name in names:
        asset = 'Map\\' + name
        if asset.lower() in ids:
            continue
        if not any(f.lower().endswith('.area') for f in os.listdir(os.path.join(folder, name))):
            continue
        if base is None:
            raise SystemExit('World %d (the template) is not in World.tbl' % template)
        values = [worlds.get(base, i) for i in range(1, len(worlds.fields))]
        values[0] = asset
        ids[asset.lower()] = worlds.put(values)
        added.append(name)
        print('registered world %d: %s' % (ids[asset.lower()], asset))
    if added:
        m.save(os.path.join(m.GAME, 'DB', 'World.tbl'), worlds.bytes())
        print('World.tbl changed, restart the world server and the game')
    return ids


if __name__ == '__main__':
    template = int(sys.argv[sys.argv.index('--template') + 1]) if '--template' in sys.argv else 191
    for asset, world in sorted(register(template).items()):
        if asset.startswith('map\\paraworld'):
            print('%s = world %d' % (asset, world))
