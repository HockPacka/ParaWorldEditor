#!/usr/bin/env python3
"""The big world map (key M) for an own map.

  python tools/make_world_map.py <map folder name> <WorldZone id>
  e.g. python tools/make_world_map.py Test 6031

Draws UI/Maps/ParaWorld<map>/UI_CRB_Revealed.tex from the minimap tiles in
WildStarDebug/Map/<map> (bake those first) and registers it in DB/MapContinent,
MapZone, MapZoneWorldJoin and MapZoneHexGroup(Entry). The server needs them too:
ws_mods hands them over, restart the world server afterwards. Pack with tools/ws_mods.py apply.

The map is a grid of flat topped hexagons with 32 m radius: the centre of (a, b)
is x = 48a - 32768, z = 32*sqrt(3)*b - 32768, odd columns half a row lower. The
square picture covers the rectangle of the zone's hexagons (measured against
UI/Maps/EverstarGrove: 99.8 % overlap).
"""
import math
import os
import struct
import sys

import numpy as np

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
# The editor passes the game folder it bakes the minimap into.
GAME = os.environ.get('PARAWORLD_GAME') or os.path.join(ROOT, 'WildStarDebug')
import server_config
SERVER_TABLES = (server_config.tables() or [os.path.join(ROOT, 'paraworld_no_server', 'tbl')])[0]
HEADER = 96
STRING = 130
SIDE = 2048
STEP = 32 * math.sqrt(3)  # row height


class Table:
    def __init__(self, data):
        (_, _, self.size, count, fields_at, rows, total, self.rows_at,
         ids, lookup_at, _) = struct.unpack_from('<11Q', data, 8)
        self.head = data[:HEADER + self.rows_at]
        types = [struct.unpack_from('<IIQHHI', data, HEADER + fields_at + i * 24)[3] for i in range(count)]
        # Field offsets inside a row; text is an 8 byte offset aligned to 8.
        self.fields, at = [], 0
        for kind in types:
            if kind == STRING:
                at = (at + 7) // 8 * 8
            self.fields.append((at, kind))
            at += 8 if kind in (STRING, 20) else 4
        start = HEADER + self.rows_at
        self.rows = [bytearray(data[start + r * self.size:start + (r + 1) * self.size]) for r in range(rows)]
        self.strings = bytearray(data[start + rows * self.size:start + total])
        self.lookup = list(struct.unpack_from('<%di' % ids, data, HEADER + lookup_at))

    def get(self, row, field):
        at, kind = self.fields[field]
        if kind != STRING:
            return struct.unpack_from('<I', row, at)[0]
        start = struct.unpack_from('<Q', row, at)[0] - len(self.rows) * self.size
        end = start
        while self.strings[end:end + 2] not in (b'\0\0', b''):
            end += 2
        return bytes(self.strings[start:end]).decode('utf-16le')

    def put(self, values, find=None):
        """Write a row: the one `find` accepts, else a new one. Returns its id."""
        index = next((i for i, row in enumerate(self.rows) if find and find(self, row)), None)
        if index is None:
            index = len(self.rows)
            identifier = len(self.lookup)
            # Text lies behind the rows, so one more row moves all of it.
            for row in self.rows:
                for at, kind in self.fields:
                    if kind == STRING:
                        struct.pack_into('<Q', row, at, struct.unpack_from('<Q', row, at)[0] + self.size)
            self.rows.append(bytearray(self.size))
            self.lookup.append(index)
        else:
            identifier = self.get(self.rows[index], 0)
        row = self.rows[index]
        for field, value in enumerate([identifier] + list(values)):
            at, kind = self.fields[field]
            if kind == STRING:
                struct.pack_into('<Q', row, at, len(self.rows) * self.size + len(self.strings))
                self.strings += value.encode('utf-16le') + b'\0\0'
            else:
                struct.pack_into('<I', row, at, value)
        return identifier

    def drop(self, match):
        """Remove the rows `match` accepts (tables without text only)."""
        self.rows = [row for row in self.rows if not match(self, row)]
        self.lookup = [-1] * len(self.lookup)
        for index, row in enumerate(self.rows):
            self.lookup[self.get(row, 0)] = index
        while self.lookup and self.lookup[-1] < 0:
            self.lookup.pop()

    def bytes(self):
        body = b''.join(self.rows) + self.strings
        lookup_at = self.rows_at + (len(body) + 15) // 16 * 16
        head = bytearray(self.head)
        struct.pack_into('<Q', head, 48, len(self.rows))
        struct.pack_into('<Q', head, 56, len(body))
        struct.pack_into('<Q', head, 72, len(self.lookup))
        struct.pack_into('<Q', head, 80, lookup_at)
        out = bytes(head) + body
        out += b'\0' * (HEADER + lookup_at - len(out))
        out += struct.pack('<%di' % len(self.lookup), *self.lookup)
        return out + b'\0' * (-len(out) % 16)


def table(name):
    own = os.path.join(GAME, 'DB', name + '.tbl')
    places = [own, os.path.join(SERVER_TABLES, name + '.tbl'),
              os.path.join(os.environ.get('PARAWORLD_CLIENT_TABLES') or SERVER_TABLES, name + '.tbl')]
    with open(next((p for p in places if os.path.isfile(p)), places[1]), 'rb') as f:
        return Table(f.read())


def save(path, data):
    os.makedirs(os.path.dirname(path), exist_ok=True)
    with open(path + '.tmp', 'wb') as f:
        f.write(data)
    os.replace(path + '.tmp', path)
    print('wrote', path)


def expand(colour):
    return np.stack([(colour >> 11) * 255 // 31, ((colour >> 5) & 63) * 255 // 63,
                     (colour & 31) * 255 // 31], -1).astype(np.int32)


def decode_bc1(data, side):
    blocks = np.frombuffer(data, dtype=np.dtype([('a', '<u2'), ('b', '<u2'), ('bits', '<u4')]))
    a, b = expand(blocks['a'].astype(np.int32)), expand(blocks['b'].astype(np.int32))
    four = (blocks['a'] > blocks['b'])[:, None]
    palette = np.stack([a, b, np.where(four, (2 * a + b) // 3, (a + b) // 2),
                        np.where(four, (a + 2 * b) // 3, 0)], 1)
    index = (blocks['bits'][:, None] >> (2 * np.arange(16))) & 3
    pixels = palette[np.arange(len(blocks))[:, None], index]
    n = side // 4
    return pixels.reshape(n, n, 4, 4, 3).transpose(0, 2, 1, 3, 4).reshape(side, side, 3).astype(np.uint8)


def encode_bc1(image):
    """Range fit: the two ends of each block's colour box."""
    h = (image.shape[0] + 3) // 4 * 4
    image = np.pad(image, ((0, h - image.shape[0]), (0, h - image.shape[1]), (0, 0)), 'edge')
    n = h // 4
    blocks = image.reshape(n, 4, n, 4, 3).transpose(0, 2, 1, 3, 4).reshape(n * n, 16, 3).astype(np.int32)

    def pack(c):
        return ((c[:, 0] * 31 + 127) // 255 << 11) | ((c[:, 1] * 63 + 127) // 255 << 5) | ((c[:, 2] * 31 + 127) // 255)

    a, b = pack(blocks.max(1)), pack(blocks.min(1))  # a >= b
    ea, eb = expand(a), expand(b)
    palette = np.stack([ea, eb, (2 * ea + eb) // 3, (ea + 2 * eb) // 3], 1)
    distance = ((blocks[:, :, None, :] - palette[:, None, :, :]) ** 2).sum(-1)
    index = distance.argmin(-1).astype(np.uint64)
    index[a == b] = 0  # equal ends would switch to the three colour mode
    bits = (index << (2 * np.arange(16, dtype=np.uint64))).sum(1)
    out = np.empty(n * n, dtype=np.dtype([('a', '<u2'), ('b', '<u2'), ('bits', '<u4')]))
    out['a'], out['b'], out['bits'] = a, b, bits
    return out.tobytes()


def tex_file(image):
    mips = [image]
    while mips[-1].shape[0] > 1:
        m = mips[-1].astype(np.uint16)
        mips.append(((m[0::2, 0::2] + m[1::2, 0::2] + m[0::2, 1::2] + m[1::2, 1::2] + 2) // 4).astype(np.uint8))
    head = struct.pack('<4s7I', b'XFG\0', 3, image.shape[1], image.shape[0], 1, 1, len(mips), 13)
    return head + b'\0' * (112 - len(head)) + b''.join(encode_bc1(m) for m in reversed(mips))


def minimap_tiles(name):
    """{(z, x): 512 px picture} of the baked tiles."""
    folder = os.path.join(GAME, 'Map', name)
    tiles = {}
    for file in os.listdir(folder) if os.path.isdir(folder) else []:
        parts = file.split('.')
        if len(parts) != 3 or parts[2].lower() != 'tex':
            continue
        with open(os.path.join(folder, file), 'rb') as f:
            data = f.read()
        if len(data) == 174888:
            tiles[int(parts[1][:2], 16), int(parts[1][2:], 16)] = decode_bc1(data[-131072:], 512)
    return tiles


def picture(tiles):
    """The square map picture and the hexagon rectangle it shows."""
    zs, xs = [z for z, _ in tiles], [x for _, x in tiles]
    x0, x1 = (min(xs) - 64) * 512, (max(xs) - 63) * 512
    z0, z1 = (min(zs) - 64) * 512, (max(zs) - 63) * 512
    cols = (math.floor((x0 + 32768) / 48), math.ceil((x1 + 32768) / 48))
    rows = (math.floor((z0 + 32768) / STEP), math.ceil((z1 + 32768) / STEP))
    width = (cols[1] - cols[0]) * 48 + 64
    height = (rows[1] - rows[0] + 1) * STEP + STEP / 2
    side = max(width, height)
    left = 48 * cols[0] - 32768 - 32 - (side - width) / 2
    top = STEP * rows[0] - 32768 - STEP / 2 - (side - height) / 2

    at = (np.arange(SIDE) + 0.5) * side / SIDE
    out = np.zeros((SIDE, SIDE, 3), np.uint8)
    world_x, world_z = left + at, top + at
    for (z, x), image in tiles.items():
        px = np.floor(world_x - (x - 64) * 512).astype(int)
        pz = np.floor(world_z - (z - 64) * 512).astype(int)
        inx, inz = (px >= 0) & (px < 512), (pz >= 0) & (pz < 512)
        out[np.ix_(inz, inx)] = image[np.ix_(pz[inz], px[inx])]
    return out, cols, rows


def main():
    if len(sys.argv) != 3:
        raise SystemExit(__doc__)
    name, zone = sys.argv[1], int(sys.argv[2])
    tiles = minimap_tiles(name)
    if not tiles:
        raise SystemExit('No baked tiles in Map/%s. Bake the minimap first.' % name)
    zones = table('WorldZone')
    if not (0 <= zone < len(zones.lookup)) or zones.lookup[zone] < 0:
        raise SystemExit('WorldZone %d is not in the table' % zone)
    text = zones.get(zones.rows[zones.lookup[zone]], 1)
    worlds = table('World')
    asset = 'Map\\' + name
    world = next((worlds.get(r, 0) for r in worlds.rows if worlds.get(r, 1).lower() == asset.lower()), None)
    if world is None:
        raise SystemExit('World.tbl has no map %s' % asset)

    image, cols, rows = picture(tiles)
    folder = 'ParaWorld' + name
    save(os.path.join(GAME, 'UI', 'Maps', folder, 'UI_CRB_Revealed.tex'), tex_file(image))

    # MapContinent: text, assetPath, imagePath, 4 image numbers, 4 hex bounds, flags.
    continents = table('MapContinent')
    continent = continents.put([text, asset, '', 0, 0, 0, 0, 0, 0, 0, 0, 0],
                               lambda t, r: t.get(r, 2).lower() == asset.lower())
    # MapZone: text, continent, folder, 4 hex bounds, version, parent, zone, flags, 2 more.
    maps = table('MapZone')
    mapzone = maps.put([text, continent, folder, cols[0], rows[0], cols[1], rows[1], 1, 0, zone, 0, 0, 0],
                       lambda t, r: t.get(r, 3) == folder or (t.get(r, 1) == continent and t.get(r, 9) == zone))
    joins = table('MapZoneWorldJoin')
    joins.put([mapzone, world], lambda t, r: t.get(r, 1) == mapzone)
    # The picture only shows on discovered hexagons. The server discovers a
    # group when the player walks next to one of its entries, so one group with
    # every hexagon uncovers the whole map with the first steps.
    groups = table('MapZoneHexGroup')
    group = groups.put([mapzone], lambda t, r: t.get(r, 1) == mapzone)
    entries = table('MapZoneHexGroupEntry')
    entries.drop(lambda t, r: t.get(r, 1) == group)
    for b in range(rows[0], rows[1] + 1):
        for a in range(cols[0], cols[1] + 1):
            entries.put([group, a, b])
    for label, data in (('MapContinent', continents), ('MapZone', maps), ('MapZoneWorldJoin', joins),
                        ('MapZoneHexGroup', groups), ('MapZoneHexGroupEntry', entries)):
        save(os.path.join(GAME, 'DB', label + '.tbl'), data.bytes())
    print('map zone %d, continent %d, world %d, hexes x %d..%d y %d..%d' %
          (mapzone, continent, world, *cols, *rows))


if __name__ == '__main__':
    main()
