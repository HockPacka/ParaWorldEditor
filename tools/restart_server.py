#!/usr/bin/env python3
"""Restart the private server so it reads the tables and terrain the editor handed over.

  python tools/restart_server.py

NexusForever: tools/restart_world_server.ps1 (only the world server; auth and sts keep running).
Bezgelor: its scripts stop.sh and start-bg.sh (one Erlang VM runs auth, realm and world, so all of it
restarts; a clean stop saves the players first). They are shell scripts: they need `bash` (Git Bash or
WSL) on the path. Another way to restart it goes into paraworld_server.json:

    {"kind": "bezgelor", "folder": "...", "restart": "wsl -e bash -c 'cd /mnt/d/x/bezgelor && ./scripts/stop.sh && ./scripts/start-bg.sh'"}

The command runs in the server folder. The script returns when the world port (24000) answers.
"""
import os
import shutil
import socket
import subprocess
import sys
import time

import server_config

HERE = os.path.dirname(os.path.abspath(__file__))
WORLD_PORT = 24000


def listening(port=WORLD_PORT):
    try:
        with socket.create_connection(('127.0.0.1', port), timeout=1):
            return True
    except OSError:
        return False


def wait_for_world(seconds=300):
    deadline = time.time() + seconds
    while time.time() < deadline:
        if listening():
            return True
        time.sleep(2)
    return False


def bezgelor(folder):
    custom = server_config.config().get('restart')
    if custom:
        steps = [custom]
        shell = True
    else:
        bash = shutil.which('bash')
        if not bash:
            raise SystemExit('Restart Bezgelor by hand: its scripts need bash (Git Bash or WSL). '
                             'Or write a "restart" command into paraworld_server.json.')
        steps = [[bash, 'scripts/stop.sh'], [bash, 'scripts/start-bg.sh']]
        shell = False
    for step in steps:
        print('Running:', step if shell else ' '.join(step), flush=True)
        if subprocess.run(step, cwd=folder, shell=shell).returncode:
            raise SystemExit('The restart command failed: %s' % (step if shell else ' '.join(step)))
    print('Waiting for the world server on port %d ...' % WORLD_PORT, flush=True)
    if not wait_for_world():
        raise SystemExit('Bezgelor did not listen on port %d within 5 minutes.' % WORLD_PORT)
    print('World server restarted')


def main():
    kind, folder = server_config.load()
    if kind == 'bezgelor':
        bezgelor(folder)
    elif kind == 'nexusforever':
        result = subprocess.run(['powershell.exe', '-NoProfile', '-ExecutionPolicy', 'Bypass', '-File',
                                 os.path.join(HERE, 'restart_world_server.ps1')])
        if result.returncode:
            raise SystemExit('World server restart failed')
    else:
        raise SystemExit('No known server (NexusForever or Bezgelor) is set.')


if __name__ == '__main__':
    main()
