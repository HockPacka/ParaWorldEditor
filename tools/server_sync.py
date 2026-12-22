#!/usr/bin/env python3
"""Everything the editor saved, handed to the client files and the server.

  python tools/server_sync.py --client <game folder> [--no-pack]

1. new map folders become worlds (register_world.py, DB/World.tbl)
2. the terrain of loose tiles goes into the server's map file (update_server_map.py)
3. changed tables go to the server (ws_mods.py server_tables)
4. the loose files are packed into the client archive (ws_mods.py apply), unless
   the game is running (--no-pack): the archive is open then, it follows at the next Play.
Run by the editor after every save. Lines starting with "restart" tell what has to
be restarted to see the change.
"""
import os
import sys

import server_config

client = os.path.abspath(sys.argv[sys.argv.index('--client') + 1]) if '--client' in sys.argv else None
if client:
    os.environ['PARAWORLD_GAME'] = client
no_pack = '--no-pack' in sys.argv


def main():
    print(server_config.explain())
    kind, _ = server_config.load()
    import register_world
    import update_server_map
    import ws_mods
    if client:
        ws_mods.DEBUG = client
    with ws_mods.alone():
        sync(kind, register_world, update_server_map, ws_mods)
    print('Synced.')


def sync(kind, register_world, update_server_map, ws_mods):
    register_world.register()
    if kind == 'nexusforever':
        update_server_map.main(['--client', client or update_server_map.CLIENT])
        ws_mods.server_tables(True)
    elif kind == 'bezgelor':
        import bezgelor_sync
        bezgelor_sync.main(client or ws_mods.DEBUG)
    if no_pack:
        print('The game is running: client files are packed at the next Play.')
    else:
        ws_mods.apply()


if __name__ == '__main__':
    main()
