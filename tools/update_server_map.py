#!/usr/bin/env python3
"""Give the world server the terrain of the loose AREA files.

  python tools/update_server_map.py [--client <folder>] [--maps <folder>] [--dry-run]

The server reads heights and zones from <map>.nfmap (NexusForever MapGenerator,
format: NexusForever.IO.Map). Every tile that lies loose in <client>/Map/<map>/
replaces its grid there; all other grids stay. The first change keeps the file as
<map>.nfmap.orig and every later run starts from it, so removing a loose tile
brings the shipped terrain back. Files are only written when something differs.
"""
import glob
import os
import re
import shutil
import struct
import sys

import area_reader as area

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
CLIENT = os.path.join(ROOT, 'WildStarDebug')
import server_config
MAPS = server_config.maps() or os.path.join(ROOT, 'paraworld_no_server', 'map')
HEADER = struct.pack('<III', 0x504D464E, 4, 16042)  # 'NFMP', version, client build
ZONE, HEIGHT, BOUND = 0x01, 0x02, 0x10             # server cell flags, in block order
BLOCK_SIZE = {ZONE: 16, HEIGHT: 578, BOUND: 4096}


def read_map(data):
    """(asset name, {(first, second file number): grid bytes} in file order)."""
    if data[:12] != HEADER:
        raise SystemExit('Not a server map of this client build')
    length = data[12]  # .NET string; map names are far below 128 bytes
    pos = 13 + length
    name = data[13:pos].decode()
    count, = struct.unpack_from('<I', data, pos)
    pos += 4
    grids = {}
    for _ in range(count):
        start = pos
        x, y, cells = struct.unpack_from('<III', data, pos)
        pos += 12
        for _ in range(cells):
            flags, = struct.unpack_from('<I', data, pos + 8)
            if flags & ~(ZONE | HEIGHT | BOUND):
                raise SystemExit('Unknown server cell flags %#x' % flags)
            pos += 12 + sum(size for bit, size in BLOCK_SIZE.items() if flags & bit)
        grids[x, y] = data[start:pos]
    if pos != len(data):
        raise SystemExit('Server map has %d unread bytes' % (len(data) - pos))
    return name, grids


def write_map(name, grids):
    encoded = name.encode()
    return b''.join([HEADER, bytes([len(encoded)]), encoded, struct.pack('<I', len(grids)), *grids.values()])


def server_grid(tile, path):
    """The grid the MapGenerator would make of this AREA file."""
    with open(path, 'rb') as f:
        parsed = area.read_area(f.read())
    chunk = next(data for name, _, data, _ in parsed['chunks'] if name in ('CHNK', 'KNHC'))
    cells = []
    for index, _, cell in area.read_chnk(chunk, parsed['compressed']):
        if index < 0:
            continue
        blocks = area.split_cell(cell)[1]
        flags, body = 0, b''
        if 28 in blocks:
            flags |= ZONE
            body += blocks[28]
        if 0 in blocks:
            flags |= HEIGHT
            heights = struct.unpack('<361H', blocks[0])
            # 19x19 with a border row; the server keeps the inner 17x17.
            body += struct.pack('<289e', *((heights[y * 19 + x] & 0x7FFF) / 8 - 2048
                                           for y in range(1, 18) for x in range(1, 18)))
        if 16 in blocks:
            flags |= BOUND
            body += blocks[16]
        cells.append(struct.pack('<III', index % 16, index // 16, flags) + body)
    return struct.pack('<III', *tile, len(cells)) + b''.join(cells)


def loose_tiles(client, name):
    pattern = re.compile(re.escape(name) + r'\.([0-9a-f]{2})([0-9a-f]{2})\.area$', re.IGNORECASE)
    found = {}
    for path in sorted(glob.glob(os.path.join(client, 'Map', name, '*.area'))):
        match = pattern.match(os.path.basename(path))
        if match:
            found[int(match[1], 16), int(match[2], 16)] = path
    return found


def update(client, maps, name, dry_run):
    target = os.path.join(maps, name + '.nfmap')
    original = target + '.orig'
    tiles = loose_tiles(client, name)
    current = None
    if os.path.exists(target):
        with open(target, 'rb') as f:
            current = f.read()
    if current is None and not tiles:
        return
    base = current
    if os.path.exists(original):
        with open(original, 'rb') as f:
            base = f.read()
    asset, grids = read_map(base) if base else (name, {})
    for tile, path in tiles.items():
        grids[tile] = server_grid(tile, path)
    wanted = write_map(asset, grids)
    if wanted == current:
        return
    if not dry_run:
        os.makedirs(maps, exist_ok=True)
        if current is not None and not os.path.exists(original):
            shutil.copy2(target, original)
        with open(target + '.part', 'wb') as f:
            f.write(wanted)
        os.replace(target + '.part', target)
    print('%s server map %s: %d loose tile(s), restart the world server'
          % ('Would update' if dry_run else 'Updated', name, len(tiles)))


def main(args):
    client, maps, dry_run = CLIENT, MAPS, '--dry-run' in args
    if '--client' in args:
        client = args[args.index('--client') + 1]
    if '--maps' in args:
        maps = args[args.index('--maps') + 1]
    folder = os.path.join(client, 'Map')
    names = {n for n in os.listdir(folder) if os.path.isdir(os.path.join(folder, n))} if os.path.isdir(folder) else set()
    # Maps changed earlier whose loose tiles are all gone get their original back.
    names |= {os.path.basename(p)[:-len('.nfmap.orig')] for p in glob.glob(os.path.join(maps, '*.nfmap.orig'))}
    for name in sorted(names):
        update(client, maps, name, dry_run)


if __name__ == '__main__':
    main(sys.argv[1:])
