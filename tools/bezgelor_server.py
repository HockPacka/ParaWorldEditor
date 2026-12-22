#!/usr/bin/env python3
"""Start and stop a Bezgelor server for the editor. Nothing in its folder is changed.

  python tools/bezgelor_server.py start | stop | restart | ready | status

`ready` is what Play calls: starts the server, or restarts it when it has not read the latest data yet.

The editor starts it in a console window of its own and tells it by environment variables where the
game data and the terrain are (bezgelor_sync.folders), so nothing has to be set up in the server.
Its database is started too when it does not answer (docker compose, Bezgelor's own file).

One Erlang program runs auth (6600), realm (23115), world (24000) and the website (4000). The editor
gives it a node name that is only reachable from this computer, so that `stop` can ask it to end
cleanly: that saves the players. A server started by hand has no such name; it is never killed, the
user is told how to end it.
"""
import os
import shutil
import socket
import subprocess
import sys
import time

import bezgelor_sync
import server_config

HERE = os.path.dirname(os.path.abspath(__file__))
WORLD_PORT = 24000
NODE = 'paraworld_bezgelor@127.0.0.1'
WINDOWS = os.name == 'nt'
LOCAL_ONLY = '-kernel inet_dist_use_interface {127,0,0,1}'
BY_HAND = ('This Bezgelor was not started by the editor, so the editor does not stop it. End it once yourself: '
           'type  System.stop()  in its window and press Enter. After that Play starts it with the right data.')


def listening(port=WORLD_PORT):
    try:
        with socket.create_connection(('127.0.0.1', port), timeout=1):
            return True
    except OSError:
        return False


def wait(condition, seconds):
    deadline = time.monotonic() + seconds
    while time.monotonic() < deadline:
        if condition():
            return True
        time.sleep(1)
    return False


def program(name, *places):
    found = shutil.which(name)
    if found:
        return found
    return next((p for p in map(os.path.expandvars, places) if os.path.isfile(p)), None)


def elixir_command(name):
    """How to call `iex` or `elixir`: through mise when it is there (Bezgelor names its versions in mise.toml)."""
    mise = program('mise', r'%USERPROFILE%\.local\bin\mise.exe', r'%LOCALAPPDATA%\Microsoft\WinGet\Links\mise.exe')
    if mise:
        return [mise, 'x', '--', name]
    plain = program(name, r'%LOCALAPPDATA%\mise\shims' + '\\' + name + '.exe')
    if not plain:
        raise SystemExit('Elixir was not found: install Erlang and Elixir as in the README of Bezgelor.')
    return [plain]


def database_port(folder):
    try:
        with open(os.path.join(folder, '.env'), encoding='utf-8') as f:
            for line in f:
                key, _, value = line.partition('=')
                if key.strip() == 'POSTGRES_PORT' and value.strip().isdigit():
                    return int(value)
    except OSError:
        pass
    return int(os.environ.get('POSTGRES_PORT') or 5433)


def database(folder):
    port = database_port(folder)
    if listening(port):
        return
    docker = program('docker', r'%LOCALAPPDATA%\Programs\DockerDesktop\resources\bin\docker.exe',
                     r'%ProgramFiles%\Docker\Docker\resources\bin\docker.exe')
    if not docker:
        raise SystemExit('The database of Bezgelor does not answer on port %d and Docker was not found.' % port)
    print('Starting the database ...', flush=True)
    if subprocess.run([docker, 'compose', 'up', '-d', 'postgres'], cwd=folder).returncode:
        raise SystemExit('The database did not start. Is Docker Desktop running?')
    if not wait(lambda: listening(port), 90):
        raise SystemExit('The database does not answer on port %d.' % port)
    time.sleep(3)  # the port opens a moment before it takes logins


def has_rc4(folder, env):
    try:
        said = subprocess.run(elixir_command('elixir') + [os.path.join(HERE, 'bezgelor_ask.exs'), 'rc4'], cwd=folder, env=env,
                              capture_output=True, text=True, encoding='utf-8', errors='replace', timeout=60).stdout
    except subprocess.TimeoutExpired:
        return False
    return 'rc4: ok' in said


def with_rc4(folder, env):
    """The login of the game needs the old RC4 cipher. OpenSSL keeps it in a module of its own (legacy.dll),
    which Erlang for Windows does not bring along; Git for Windows does. Only the environment is changed."""
    if not WINDOWS or has_rc4(folder, env):
        return env
    git = shutil.which('git')
    roots = [os.path.dirname(os.path.dirname(git))] if git else []
    roots += [os.path.expandvars(p) for p in (r'%ProgramFiles%\Git', r'%LOCALAPPDATA%\Programs\Git')]
    places = [(os.path.join(root, part, 'lib', 'ossl-modules'), os.path.join(root, part, 'bin'))
              for root in roots for part in ('ucrt64', 'mingw64')]
    openssl = os.path.expandvars(r'%ProgramFiles%\OpenSSL-Win64\bin')
    for modules, libraries in places + [(openssl, openssl)]:
        if not os.path.isfile(os.path.join(modules, 'legacy.dll')):
            continue
        # At the end of the path: the module finds its library, nothing else is replaced.
        tried = dict(env, OPENSSL_MODULES=modules, PATH=env.get('PATH', '') + os.pathsep + libraries)
        if has_rc4(folder, tried):
            return tried
    raise SystemExit('Nobody could log in: Erlang has no RC4 cipher here. Install Git for Windows (git-scm.com), '
                     'it brings the missing OpenSSL module, then press Play again.')


def environment(folder, data, terrain):
    env = dict(os.environ)
    env['BEZGELOR_DATA_DIR'] = data
    env['BEZGELOR_TERRAIN_DIR'] = terrain
    return with_rc4(folder, env)


def start():
    folder, data, terrain = bezgelor_sync.folders()
    if listening():
        print('Bezgelor is already running')
        return
    missing = bezgelor_sync.missing_core(data)
    if missing:
        raise SystemExit('The game data of Bezgelor is missing in %s (%s). Editor: File > Settings > '
                         'Prepare Bezgelor data.' % (data, ', '.join(missing)))
    database(folder)
    env = environment(folder, data, terrain)
    command = elixir_command('iex') + ['--name', NODE, '--erl', LOCAL_ONLY, '-S', 'mix', 'phx.server']
    print('Starting Bezgelor (data: %s) ...' % data, flush=True)
    options = {'creationflags': subprocess.CREATE_NEW_CONSOLE} if WINDOWS else {
        'start_new_session': True, 'stdin': subprocess.DEVNULL, 'stdout': subprocess.DEVNULL, 'stderr': subprocess.DEVNULL}
    if not WINDOWS:
        command = elixir_command('elixir') + ['--name', NODE, '--erl', LOCAL_ONLY, '--no-halt', '-S', 'mix', 'phx.server']
    server = subprocess.Popen(command, cwd=folder, env=env, **options)
    # The first start after an update compiles for some minutes.
    if not wait(lambda: listening() or server.poll() is not None, 900):
        raise SystemExit('Bezgelor did not listen on port %d within 15 minutes, see its window.' % WORLD_PORT)
    if not listening():
        raise SystemExit('Bezgelor ended while starting (exit %s), see %s.' % (
            server.returncode, os.path.join(folder, 'logs', 'dev.log.1')))
    print('Bezgelor is running')


def ask(what):
    """`stop` or `ping` to the node the editor started; False when there is none."""
    folder, _, _ = bezgelor_sync.folders()
    command = elixir_command('elixir') + ['--name', 'paraworld_ask_%d@127.0.0.1' % os.getpid(), '--erl', LOCAL_ONLY,
                                          os.path.join(HERE, 'bezgelor_ask.exs'), NODE, what]
    return subprocess.run(command, cwd=folder, capture_output=True, timeout=60).returncode == 0


def stop():
    if not listening():
        print('Bezgelor is not running')
        return
    if not ask('stop'):
        raise SystemExit(BY_HAND)
    print('Stopping Bezgelor (saves the players) ...', flush=True)
    # The port closes before the last saves are written: wait for the program itself.
    if not wait(lambda: not listening() and not ask('ping'), 180):
        raise SystemExit('Bezgelor did not end within 3 minutes.')
    print('Bezgelor stopped')


def started_at():
    """When the program behind the world port was started (seconds since the epoch), or None."""
    if WINDOWS:
        command = ['powershell', '-NoProfile', '-Command',
                   '$c = Get-NetTCPConnection -State Listen -LocalPort %d -ErrorAction SilentlyContinue | Select-Object -First 1; '
                   'if ($c) { [DateTimeOffset]::new((Get-Process -Id $c.OwningProcess).StartTime).ToUnixTimeSeconds() }' % WORLD_PORT]
    else:
        command = ['sh', '-c', 'p=$(lsof -tiTCP:%d -sTCP:LISTEN | head -1); [ -n "$p" ] && '
                   'echo $(( $(date +%%s) - $(ps -o etimes= -p "$p") ))' % WORLD_PORT]
    try:
        return float(subprocess.run(command, capture_output=True, text=True, timeout=30).stdout.strip())
    except (OSError, ValueError, subprocess.TimeoutExpired):
        return None


def up_to_date():
    """Whether the running server has read the present data."""
    _, data, terrain = bezgelor_sync.folders()
    started = started_at()
    if started is None or started < bezgelor_sync.newest(data, terrain):
        return False
    # A server started by hand only finds the data in its usual place.
    usual = os.environ.get('BEZGELOR_DATA_DIR') or os.path.join(bezgelor_sync.share_folder(), 'data')
    return os.path.normcase(os.path.abspath(data)) == os.path.normcase(os.path.abspath(usual)) or ask('ping')


def ready():
    if listening() and not up_to_date():
        print('Bezgelor has not read the latest data yet, restarting it ...', flush=True)
        stop()
    start()


def status():
    if not listening():
        print('not running')
    else:
        print('running, started by the editor' if ask('ping') else 'running, started by hand')


if __name__ == '__main__':
    kind, _ = server_config.load()
    if kind != 'bezgelor':
        raise SystemExit('The chosen server is not Bezgelor.')
    action = sys.argv[1] if len(sys.argv) > 1 else 'status'
    if action == 'restart':
        stop()
        start()
    elif action in ('start', 'stop', 'ready', 'status'):
        {'start': start, 'ready': ready, 'stop': stop, 'status': status}[action]()
    else:
        raise SystemExit(__doc__)
