#!/usr/bin/env python3
"""First-run setup of the ParaWorldEditor: what is ready, and the long jobs behind the buttons.

  python tools/paraworld_setup.py check            one line per step: STATE <tab> id <tab> title <tab> detail
  python tools/paraworld_setup.py copy              copy the original client into the game folder (about 16 GB, once)
  python tools/paraworld_setup.py bezgelor-data    extract the client tables for a Bezgelor server (a few minutes)

STATE is OK (done), TODO (the user has to do or start it) or WARN (works, but look at it).
Folders: the original client is named in paraworld_original_client.txt (or PARAWORLD_ORIGINAL), the game
folder in paraworld_game_folder.txt (default <repository>/WildStarDebug), the server in paraworld_server.json.
"""
import os
import shutil
import subprocess
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
import server_config  # noqa: E402
import ws_mods  # noqa: E402

ROOT = server_config.ROOT
GAME_SETTING = os.path.join(ROOT, 'paraworld_game_folder.txt')


def is_client(folder):
    return bool(folder) and os.path.isfile(os.path.join(folder, 'Patch', 'ClientData.archive'))


def game_folder():
    try:
        with open(GAME_SETTING, encoding='utf-8') as f:
            chosen = f.read().strip()
        if is_client(chosen):
            return chosen
    except OSError:
        pass
    return os.path.join(ROOT, 'WildStarDebug')


def line(state, key, title, detail):
    print('\t'.join((state, key, title, detail.replace('\t', ' ').replace('\n', ' '))))


def check():
    original = ws_mods.ORIGINAL
    game = game_folder()
    have_original = is_client(original)
    line('OK' if sys.version_info >= (3, 8) else 'TODO', 'python', 'Python', sys.version.split()[0] + ' (' + sys.executable + ')')
    try:
        import numpy  # noqa: F401  (make_world_map, the minimap and world registration)
        line('OK', 'numpy', 'Python package numpy', numpy.__version__)
    except ImportError:
        line('TODO', 'numpy', 'Python package numpy', 'Missing: open a terminal and run   python -m pip install numpy   then press Check again.')
    same = have_original and os.path.normcase(os.path.abspath(original)) == os.path.normcase(os.path.abspath(game))
    if same:
        line('WARN', 'original', 'Your WildStar client',
             'This is the game copy itself (%s), not your own client. Saving would refuse to write into it. '
             'Choose the folder of your own WildStar installation instead.' % original)
    else:
        line('OK' if have_original else 'TODO', 'original', 'Your WildStar client',
             original if have_original else 'Choose the folder of your own WildStar installation (it holds Patch\\ClientData.archive). It is only read.')
    if is_client(game):
        line('OK', 'game', 'Game copy (the editor saves here)', game)
    elif have_original:
        free = shutil.disk_usage(os.path.dirname(game) or '.').free // 2**30
        line('TODO', 'game', 'Game copy (the editor saves here)',
             'Not made yet: copies your client to %s (about 16 GB, %d GB free). Your own client stays untouched.' % (game, free))
    else:
        line('TODO', 'game', 'Game copy (the editor saves here)', 'Needs your WildStar client first.')
    kind, folder = server_config.load()
    if not os.path.isdir(folder):
        line('TODO', 'server', 'Private server', 'Choose the folder of your NexusForever or Bezgelor server.')
    elif kind == 'nexusforever':
        builds = server_config.nexusforever_builds(folder)
        line('OK' if builds else 'WARN', 'server', 'Private server (NexusForever)',
             folder if builds else folder + ' has no build output (tbl folder): build the server once.')
    elif kind == 'bezgelor':
        line('OK', 'server', 'Private server (Bezgelor)', folder)
        repo, data, terrain = bezgelor_dirs(folder)
        import bezgelor_sync
        core = bezgelor_sync.missing_core(data)
        maps = bezgelor_sync.missing_terrain(terrain) if have_original else []
        if not core and not maps:
            line('OK', 'bezgelor-data', 'Bezgelor game data', data)
        else:
            what = ['the tables (%s)' % ', '.join(core)] if core else []
            what += ['the terrain of %d maps' % len(maps)] if maps else []
            line('TODO', 'bezgelor-data', 'Bezgelor game data',
                 'Missing: %s. Taken from your client, a few minutes. Goes to %s' % (' and '.join(what), os.path.dirname(data)))
    else:
        line('TODO', 'server', 'Private server', '%s is neither NexusForever nor Bezgelor.' % folder)


def bezgelor_dirs(folder):
    import bezgelor_sync
    return bezgelor_sync.folders()


def copy():
    original, game = ws_mods.ORIGINAL, game_folder()
    if not is_client(original):
        raise SystemExit('No original client: %s' % original)
    ws_mods.DEBUG = game
    print('Copying %s -> %s (about 16 GB) ...' % (original, game), flush=True)
    ws_mods.setup()
    with open(GAME_SETTING, 'w', encoding='utf-8') as f:
        f.write(game)
    print('Done.')


def bezgelor_data():
    kind, folder = server_config.load()
    if kind != 'bezgelor':
        raise SystemExit('The configured server is not Bezgelor.')
    original = ws_mods.ORIGINAL
    if not is_client(original):
        raise SystemExit('No original client: %s' % original)
    import bezgelor_sync
    _, data, _ = bezgelor_dirs(folder)
    script = os.path.join(folder, 'tools', 'extract', 'extract_all.py')
    if not os.path.isfile(script):
        raise SystemExit('Not a Bezgelor checkout (no tools/extract/extract_all.py): %s' % folder)
    if bezgelor_sync.missing_core(data):
        os.makedirs(data, exist_ok=True)
        print('Extracting the tables of %s into %s ...' % (original, data), flush=True)
        result = subprocess.run([sys.executable, '-I', script, '--client-dir', os.path.join(original, 'Patch'), '--out', data], cwd=folder)
        if result.returncode:
            raise SystemExit('The extraction failed (exit %d).' % result.returncode)
    if not bezgelor_sync.original_terrain():
        raise SystemExit('The terrain of some maps failed.')
    print('Done.')


if __name__ == '__main__':
    command = sys.argv[1] if len(sys.argv) > 1 else 'check'
    {'check': check, 'copy': copy, 'bezgelor-data': bezgelor_data}[command]()
