#!/usr/bin/env python3
"""Reference reader/writer for .ParaT terrain tiles and the way to and from .area.

  python tools/parat.py import <in.area> <out.parat>
  python tools/parat.py export <in.parat> <out.area>
  python tools/parat.py newmap <folder>                       a map folder of your own
  python tools/parat.py addmaterial <folder> <albedo.png> [normal.png] [metres]
  python tools/parat.py setmaterial <folder> <id> <metres> <height scale> <height offset> <roughness> <surface>
  python tools/parat.py demo   <out.parat> [x z]              a generated tile of our own, for testing
  python tools/parat.py check  <file.area | folder> [limit]    round trip .area -> .parat -> .area, byte compare

Editable after import: heights, holes, material ids, zones, zone flags, clutter selectors, sky ids/weights.
Weights and colour are decoded too; writing CHANGED ones back to .area is not implemented yet.
Everything else (props, water, unknown blocks) travels unchanged in WSRW.
"""
import json
import os
import re
import shutil
import struct
import sys
import zlib

import numpy as np

from area_reader import CELL_BLOCK_SIZE, read_area, read_chnk, split_cell

MAGIC = b'PART'
MAJOR, MINOR = 0, 1
REQUIRED = 1                      # block flag: a reader that does not know this block must refuse the file
RAW, ZLIB = 0, 2                  # block compression
HEAD = struct.Struct('<4sHHiiI')  # magic, major, minor, tile x, tile z, block count
ENTRY = struct.Struct('<4sHHQIIB3x')  # id, version, flags, offset, size, raw size, compression
KNOWN = {b'META', b'CELL', b'HGHT', b'HOLE', b'LAYR', b'WGHT', b'COLR', b'FLAG', b'CLUT', b'ZONE', b'ENVI', b'WSRW'}

# .area cell flag bit -> (.ParaT block, dtype, shape per cell). Stored byte for byte.
PLAIN = {1: (b'LAYR', '<u4', (4,)), 16: (b'FLAG', 'u1', (64, 64)), 27: (b'CLUT', 'u1', (64, 64)),
         28: (b'ZONE', '<u4', (4,)), 6: (b'ENVI', '<u4', (2, 2, 4))}
ENV_WEIGHT_BIT = 7                # second half of ENVI: uint8 weights, stored as block 'ENVW'
KNOWN.add(b'ENVW')


# ---------------------------------------------------------------- container

def write_parat(path, blocks, tile=(0, 0)):
    """blocks: {id: (payload, flags)}"""
    entries, data = [], []
    offset = HEAD.size + ENTRY.size * len(blocks)
    for bid, (payload, flags) in blocks.items():
        packed = zlib.compress(payload, 6)
        codec = ZLIB
        if len(packed) >= len(payload):
            packed, codec = payload, RAW
        entries.append(ENTRY.pack(bid, 1, flags, offset, len(packed), len(payload), codec))
        data.append(packed)
        offset += len(packed)
    with open(path, 'wb') as f:
        f.write(HEAD.pack(MAGIC, MAJOR, MINOR, tile[0], tile[1], len(blocks)))
        f.write(b''.join(entries))
        f.write(b''.join(data))


def read_parat(path):
    """returns (tile, {id: (payload, flags)}); unknown optional blocks are kept so they survive a rewrite"""
    b = open(path, 'rb').read()
    magic, major, _minor, x, z, count = HEAD.unpack_from(b, 0)
    if magic != MAGIC:
        raise ValueError('not a .ParaT file')
    if major > MAJOR:
        raise ValueError('.ParaT version %d is newer than this reader' % major)
    blocks = {}
    for i in range(count):
        bid, _ver, flags, offset, size, rawsize, codec = ENTRY.unpack_from(b, HEAD.size + ENTRY.size * i)
        payload = b[offset:offset + size]
        if len(payload) != size or codec not in (RAW, ZLIB):
            raise ValueError('block %r is damaged' % bid)
        if codec == ZLIB:
            payload = zlib.decompress(payload)
        if len(payload) != rawsize:
            raise ValueError('block %r has the wrong size' % bid)
        if bid not in KNOWN and flags & REQUIRED:
            raise ValueError('unknown required block %r' % bid)
        blocks[bid] = (payload, flags)
    return (x, z), blocks


def pack_raster(cells, arrays):
    """u16 count, count cell indices, then one array per cell"""
    return struct.pack('<H', len(cells)) + bytes(cells) + b''.join(a.tobytes() for a in arrays)


def unpack_raster(payload, dtype, shape):
    n, = struct.unpack_from('<H', payload, 0)
    cells = list(payload[2:2 + n])
    a = np.frombuffer(payload, dtype, offset=2 + n).reshape((n,) + shape)
    return {c: a[i] for i, c in enumerate(cells)}


# ---------------------------------------------------------------- BC decode (17x17 blocks -> 65x65 texels)

def _bc_colour(blocks, punch_through):
    """blocks (289, 8) uint8 -> (68, 68, 4) uint8"""
    c = blocks[:, :4].copy().view('<u2').astype(np.int32)        # (289, 2)
    bits = blocks[:, 4:].copy().view('<u4')[:, 0]
    rgb = np.stack([(c >> 11) * 255 // 31, ((c >> 5) & 63) * 255 // 63, (c & 31) * 255 // 31], -1)  # (289, 2, 3)
    a, z = rgb[:, 0], rgb[:, 1]
    four = (c[:, 0] > c[:, 1]) | (not punch_through)
    pal = np.zeros((289, 4, 4), np.int32)
    pal[:, 0, :3], pal[:, 1, :3] = a, z
    pal[:, 2, :3] = np.where(four[:, None], (2 * a + z) // 3, (a + z) // 2)
    pal[:, 3, :3] = np.where(four[:, None], (a + 2 * z) // 3, 0)
    pal[:, :, 3] = 255
    pal[~four, 3, 3] = 0
    idx = (bits[:, None] >> (2 * np.arange(16))) & 3
    px = pal[np.arange(289)[:, None], idx]                       # (289, 16, 4)
    return px.reshape(17, 17, 4, 4, 4).transpose(0, 2, 1, 3, 4).reshape(68, 68, 4).astype(np.uint8)


def decode_colour(block13):
    """BC2 -> (65, 65, 4)"""
    b = np.frombuffer(block13, np.uint8).reshape(289, 16)
    out = _bc_colour(b[:, 8:], False)
    alpha = b[:, :8].copy().view('<u8')[:, 0]
    a = ((alpha[:, None] >> (4 * np.arange(16, dtype=np.uint64))) & np.uint64(15)).astype(np.uint8) * 17
    out[:, :, 3] = a.reshape(17, 17, 4, 4).transpose(0, 2, 1, 3).reshape(68, 68)
    return out[:65, :65].copy()


def decode_weights(block17, block18):
    """the client's formula: base + signed correction, fourth layer = remainder -> (65, 65, 4) uint8"""
    base = _bc_colour(np.frombuffer(block17, np.uint8).reshape(289, 8), True)[:65, :65] / 255.0
    rgb = base[:, :, :3]
    if block18 is not None:
        fix = _bc_colour(np.frombuffer(block18, np.uint8).reshape(289, 8), True)[:65, :65, :3] / 255.0
        rgb = rgb + fix * np.array([31 / 15, 63 / 31, 31 / 15]) - 1.0
    w = np.concatenate([rgb, 1.0 - rgb.sum(-1, keepdims=True)], -1)
    w = np.clip(w, 0, 1) * base[:, :, 3:]
    return (w * 255 + 0.5).astype(np.uint8)


# ---------------------------------------------------------------- .area -> .ParaT

def tile_of(path):
    m = re.search(r'\.([0-9a-fA-F]{2})([0-9a-fA-F]{2})\.area$', path)
    return (int(m.group(2), 16), int(m.group(1), 16)) if m else (0, 0)


def import_area(src, dst):
    b = open(src, 'rb').read()
    area = read_area(b)
    if area['compressed']:
        raise ValueError('compressed _Low tiles are not supported yet')
    rasters = {}

    def add(bid, cell, array):
        rasters.setdefault(bid, ([], []))[0].append(cell)
        rasters[bid][1].append(array)

    meta = {'source': 'area', 'magic': b[:8].hex(), 'chunks': [], 'profile': 'wildstar'}
    raw = bytearray()

    def keep(data):
        meta_entry = [len(raw), len(data)]
        raw.extend(data)
        return meta_entry

    cell_table = []
    for name, _size, data, _pos in area['chunks']:
        if name != 'KNHC':
            meta['chunks'].append([name, keep(data)])
            continue
        meta['chunks'].append([name, None])
        for idx, flags, cell in read_chnk(data):
            _f, blocks, subs = split_cell(cell)
            entry = {'i': idx, 'f': flags, 'raw': {}, 'sub': [[c, keep(d)] for c, d in subs]}
            for bit, blob in blocks.items():
                if bit == 0:
                    h = np.frombuffer(blob, '<u2')
                    add(b'HGHT', idx, ((h & 0x7FFF).astype('<f4') / 8 - 2048).astype('<f4'))
                    add(b'HOLE', idx, (h >> 15).astype('u1'))
                elif bit in PLAIN:
                    bid, dtype, shape = PLAIN[bit]
                    add(bid, idx, np.frombuffer(blob, dtype).reshape(shape))
                elif bit == ENV_WEIGHT_BIT:
                    add(b'ENVW', idx, np.frombuffer(blob, 'u1'))
                else:
                    entry['raw'][bit] = keep(blob)
            if 17 in blocks:
                add(b'WGHT', idx, decode_weights(blocks[17], blocks.get(18)))
            if 13 in blocks:
                add(b'COLR', idx, decode_colour(blocks[13]))
            cell_table.append(entry)

    blocks = {b'META': (json.dumps(meta, separators=(',', ':')).encode(), REQUIRED),
              b'CELL': (json.dumps(cell_table, separators=(',', ':')).encode(), REQUIRED)}
    for bid, (cells, arrays) in rasters.items():
        blocks[bid] = (pack_raster(cells, arrays), 0)
    blocks[b'WSRW'] = (bytes(raw), REQUIRED)
    write_parat(dst, blocks, tile_of(src))


# ---------------------------------------------------------------- .ParaT -> .area

def export_area(src, dst):
    _tile, blocks = read_parat(src)
    meta = json.loads(blocks[b'META'][0])
    if meta.get('source') != 'area':
        raise ValueError('only tiles imported from .area can be written back so far')
    raw = blocks[b'WSRW'][0]

    def kept(ref):
        return raw[ref[0]:ref[0] + ref[1]]

    def raster(bid, dtype, shape):
        return unpack_raster(blocks[bid][0], dtype, shape) if bid in blocks else {}

    heights = raster(b'HGHT', '<f4', (361,))
    holes = raster(b'HOLE', 'u1', (361,))
    plain = {bit: raster(*spec) for bit, spec in PLAIN.items()}
    env_w = raster(b'ENVW', 'u1', (CELL_BLOCK_SIZE[ENV_WEIGHT_BIT],))
    weights = raster(b'WGHT', 'u1', (65, 65, 4))
    colours = raster(b'COLR', 'u1', (65, 65, 4))

    chunk_cells = bytearray()
    last = 0
    for entry in json.loads(blocks[b'CELL'][0]):
        idx, flags = entry['i'], entry['f']
        originals = {int(k): kept(v) for k, v in entry['raw'].items()}
        if 17 in originals and not np.array_equal(weights[idx], decode_weights(originals[17], originals.get(18))):
            raise ValueError('cell %d: changed texture weights cannot be written to .area yet' % idx)
        if 13 in originals and not np.array_equal(colours[idx], decode_colour(originals[13])):
            raise ValueError('cell %d: changed colours cannot be written to .area yet' % idx)
        cell = bytearray(struct.pack('<I', flags))
        for bit in range(32):
            if not flags & (1 << bit):
                continue
            if bit == 0:
                v = np.clip(np.rint((heights[idx].astype(np.float64) + 2048) * 8), 0, 0x7FFF).astype('<u2')
                out = (v | (holes[idx].astype('<u2') << 15)).astype('<u2').tobytes()
            elif bit in PLAIN:
                out = plain[bit][idx].tobytes()
            elif bit == ENV_WEIGHT_BIT:
                out = env_w[idx].tobytes()
            else:
                out = originals[bit]
            if len(out) != CELL_BLOCK_SIZE[bit]:
                raise ValueError('cell %d: block %d has the wrong size' % (idx, bit))
            cell += out
        for cid, ref in entry['sub']:
            data = kept(ref)
            cell += cid.encode('latin-1') + struct.pack('<I', len(data)) + data
        chunk_cells += struct.pack('<I', ((idx - last) << 24) | len(cell)) + cell
        last = idx + 1

    out = bytearray(bytes.fromhex(meta['magic']))
    for name, ref in meta['chunks']:
        data = bytes(chunk_cells) if ref is None else kept(ref)
        out += name.encode('latin-1') + struct.pack('<I', len(data)) + data
    with open(dst, 'wb') as f:
        f.write(out)


# ---------------------------------------------------------------- a tile of our own (no game data)

def demo(dst, tile=(0, 0)):
    """Hills, a flat valley and four materials, generated from formulas; for testing importers."""
    materials = {'1': {'name': 'grass', 'color': '#5c7433'}, '2': {'name': 'rock', 'color': '#73695f'},
                 '3': {'name': 'dirt', 'color': '#8c6e43'}, '4': {'name': 'snow', 'color': '#d9dbe6'}}
    cells = list(range(256))
    heights, layers, weights, colours = [], [], [], []

    def height(x, z):
        hills = 22 * np.sin(x / 71.0) * np.cos(z / 93.0) + 9 * np.sin((x + z) / 37.0)
        ridge = 45 * np.exp(-((x - 380.0) ** 2 + (z - 150.0) ** 2) / 90.0 ** 2)
        return (40 + hills + ridge).astype('<f4')

    def smooth(a, b, v):
        t = np.clip((v - a) / (b - a), 0, 1)
        return t * t * (3 - 2 * t)

    for c in cells:
        x0, z0 = tile[0] * 512 + (c % 16) * 32.0, tile[1] * 512 + (c // 16) * 32.0
        steps = (np.arange(19) - 1) * 2.0
        heights.append(height(x0 + steps[None, :], z0 + steps[:, None]).reshape(361))
        fine = np.arange(65) * 0.5
        x, z = x0 + fine[None, :], z0 + fine[:, None]
        h = height(x, z)
        slope = np.hypot(height(x + 1, z) - h, height(x, z + 1) - h)
        snow = smooth(62, 72, h)
        rock = smooth(0.35, 0.6, slope) * (1 - snow)
        dirt = np.exp(-((z - 256 - 60 * np.sin(x / 80.0)) / 7.0) ** 2) * (1 - snow) * (1 - rock)
        w = np.stack([1 - snow - rock - dirt, rock, dirt, snow], -1)
        weights.append((np.clip(w, 0, 1) * 255 + 0.5).astype('u1'))
        layers.append(np.array([1, 2, 3, 4], '<u4'))
        shade = 225 + 25 * np.sin(x / 19.0) * np.sin(z / 23.0)
        colours.append(np.stack([shade, shade, shade, np.full_like(shade, 255)], -1).astype('u1'))

    meta = {'source': 'parat', 'magic': '', 'chunks': [], 'profile': 'parat', 'materials': materials}
    blocks = {b'META': (json.dumps(meta).encode(), REQUIRED),
              b'HGHT': (pack_raster(cells, heights), 0), b'LAYR': (pack_raster(cells, layers), 0),
              b'WGHT': (pack_raster(cells, weights), 0), b'COLR': (pack_raster(cells, colours), 0)}
    write_parat(dst, blocks, tile)


def open_work(src):
    """The working .area the editor edits, beside the .parat. Returns its path."""
    src = os.path.abspath(src)
    tile, blocks = read_parat(src)
    if json.loads(blocks[b'META'][0]).get('source') != 'area':
        raise ValueError('this tile was not made from a WildStar AREA; the editor cannot open it yet')
    name = os.path.splitext(os.path.basename(src))[0]
    folder = os.path.join(os.path.dirname(src), '.parat-work', name)
    os.makedirs(folder, exist_ok=True)
    area = os.path.join(folder, '%s.%02x%02x.area' % (name, tile[1], tile[0]))
    export_area(src, area)
    with open(area + '.paratlink', 'w', encoding='utf-8') as f:
        f.write(src)
    return area


def update(area, dst):
    """Write a saved .area into a .parat, keeping blocks only the .parat knows about."""
    extra = {}
    if os.path.isfile(dst):
        extra = {k: v for k, v in read_parat(dst)[1].items() if k not in KNOWN}
        if not os.path.exists(dst + '.bak'):
            shutil.copyfile(dst, dst + '.bak')
    tmp = dst + '.tmp'
    import_area(area, tmp)
    if extra:
        tile, blocks = read_parat(tmp)
        blocks.update(extra)
        write_parat(tmp, blocks, tile)
    os.replace(tmp, dst)


# ---------------------------------------------------------------- map folders (own projects)

MANIFEST = 'map.parat.json'


def read_manifest(folder):
    with open(os.path.join(folder, MANIFEST), encoding='utf-8') as f:
        return json.load(f)


def write_manifest(folder, manifest):
    path = os.path.join(folder, MANIFEST)
    with open(path + '.tmp', 'w', encoding='utf-8') as f:
        json.dump(manifest, f, indent=1, ensure_ascii=False)
    os.replace(path + '.tmp', path)


def new_map(folder):
    """A self contained map folder: manifest, tiles, textures, clutter and props."""
    if os.path.exists(os.path.join(folder, MANIFEST)):
        raise ValueError('%s already is a map folder' % folder)
    for sub in ('tiles', 'Textures', 'Clutter', 'Props'):
        os.makedirs(os.path.join(folder, sub), exist_ok=True)
    write_manifest(folder, {'name': os.path.basename(os.path.abspath(folder)), 'version': 1, 'materials': {}})
    ignore = os.path.join(folder, '.gitignore')
    if not os.path.exists(ignore):
        with open(ignore, 'w', encoding='utf-8') as f:
            f.write('.parat-work/\n*.bak\n*.tmp\n')


# How files in Textures/ belong together: <Name>_<kind>.png
KINDS = {'albedo': ('albedo', 'basecolor', 'color', 'colour', 'diffuse'), 'normal': ('normal', 'nrm'),
         'height': ('height', 'displacement', 'disp'), 'roughness_map': ('roughness', 'rough')}


def material_id(manifest, name):
    """Far above WorldLayer ids, and different between maps so that texture caches cannot mix them up."""
    number = 1000000 + zlib.crc32(('%s/%s' % (manifest['name'], name)).encode()) % 100000000
    while str(number) in manifest['materials']:
        number += 1
    return str(number)


def scan_textures(folder):
    """List every <Name>_albedo.png in Textures/ that is not a material yet, with the files that go with it."""
    manifest = read_manifest(folder)
    found = {}
    for directory, _dirs, files in os.walk(os.path.join(folder, 'Textures')):
        for file in sorted(files):
            m = re.match(r'(.+?)[_ -]([a-z]+)\.png$', file, re.I)
            kind = m and next((k for k, words in KINDS.items() if m.group(2).lower() in words), None)
            if kind:
                relative = os.path.relpath(os.path.join(directory, file), folder).replace(os.sep, '/')
                found.setdefault((directory, m.group(1).lower()), {'name': m.group(1)})[kind] = relative
    changed = False
    listed = {m.get('albedo', '').lower(): m for m in manifest['materials'].values()}
    for files in found.values():
        if 'albedo' not in files:
            continue
        entry = listed.get(files['albedo'].lower())
        if entry is None:
            name, n = files['name'], 2
            while any(m['name'] == name for m in manifest['materials'].values()):
                name, n = '%s_%d' % (files['name'], n), n + 1
            surface = next((s for s in SURFACES if s and s in name.lower()), '')
            entry = {'name': name, 'albedo': files['albedo'], 'metres': 4.0, 'height_scale': 1.0,
                     'height_offset': 0.0, 'roughness': 1.0 if 'normal' in files else 0.8, 'surface': surface}
            manifest['materials'][material_id(manifest, name)] = entry
            changed = True
        for kind in ('normal', 'height', 'roughness_map'):
            if kind in files and not entry.get(kind):
                entry[kind] = files[kind]
                changed = True
    if changed:
        write_manifest(folder, manifest)


def add_material(folder, albedo, normal=None, metres=4.0, name=None):
    """Copy the images into Textures/ and list them. Returns the material id."""
    manifest = read_manifest(folder)
    for key, m in manifest['materials'].items():
        listed = os.path.join(folder, m.get('albedo', ''))
        if os.path.isfile(listed) and os.path.samefile(listed, albedo):
            return int(key)  # already a material, for example found by the scan
    name = name or re.sub(r'[_ -]?(albedo|colou?r|diffuse|basecolor)$', '', os.path.splitext(os.path.basename(albedo))[0],
                          flags=re.I) or 'material'
    base, n = name, 2
    while any(m['name'] == name for m in manifest['materials'].values()):
        name, n = '%s_%d' % (base, n), n + 1

    def keep(source, suffix):
        if not source.lower().endswith('.png'):
            raise ValueError('textures must be .png files')
        relative = 'Textures/%s_%s.png' % (name, suffix)
        target = os.path.join(folder, relative)
        if not (os.path.exists(target) and os.path.samefile(source, target)):
            shutil.copyfile(source, target)
        return relative

    entry = {'name': name, 'albedo': keep(albedo, 'albedo'), 'metres': float(metres),
             'height_scale': 1.0, 'height_offset': 0.0, 'roughness': 1.0 if normal else 0.8, 'surface': ''}
    if normal:
        entry['normal'] = keep(normal, 'normal')
    number = material_id(manifest, name)
    manifest['materials'][number] = entry
    write_manifest(folder, manifest)
    return int(number)


def material_lines(folder):
    """id, albedo, normal, metres, height scale, height offset, name, roughness, surface, height map,
    roughness map - tab separated, for the editor"""
    scan_textures(folder)
    for key, m in read_manifest(folder)['materials'].items():
        full = lambda rel: os.path.abspath(os.path.join(folder, rel)) if rel else ''
        yield '\t'.join([key, full(m.get('albedo')), full(m.get('normal')), str(m.get('metres', 4.0)),
                         str(m.get('height_scale', 1.0)), str(m.get('height_offset', 0.0)), m.get('name', key),
                         str(m.get('roughness', 0.8)), m.get('surface', ''), full(m.get('height')),
                         full(m.get('roughness_map'))])


SURFACES = ('', 'cloth', 'grass', 'ice', 'metal', 'mud', 'sand', 'snow', 'stone', 'water', 'wood')


def set_material(folder, number, metres, height_scale, height_offset, roughness, surface):
    manifest = read_manifest(folder)
    if surface not in SURFACES:
        raise ValueError('unknown surface %r' % surface)
    values = {'metres': (float(metres), 0.1, 512.0), 'height_scale': (float(height_scale), 0.0, 8.0),
              'height_offset': (float(height_offset), -4.0, 4.0), 'roughness': (float(roughness), 0.0, 1.0)}
    entry = manifest['materials'][str(number)]
    for key, (value, low, high) in values.items():
        if not low <= value <= high:
            raise ValueError('%s must be between %g and %g' % (key, low, high))
        entry[key] = round(value, 4)
    entry['surface'] = surface
    write_manifest(folder, manifest)


def check(path, limit=0):
    import tempfile
    files = [path] if os.path.isfile(path) else sorted(
        os.path.join(d, f) for d, _s, fs in os.walk(path) for f in fs
        if f.lower().endswith('.area') and '_low' not in f.lower())
    if limit:
        files = files[::max(1, len(files) // limit)][:limit]
    same = bad = size_a = size_p = 0
    with tempfile.TemporaryDirectory() as tmp:
        for f in files:
            p, a = os.path.join(tmp, 't.parat'), os.path.join(tmp, 't.area')
            try:
                import_area(f, p)
                export_area(p, a)
                original = open(f, 'rb').read()
                if open(a, 'rb').read() != original:
                    raise ValueError('bytes differ')
                same += 1
                size_a += len(original)
                size_p += os.path.getsize(p)
            except Exception as ex:  # noqa: BLE001
                bad += 1
                print('FAIL', f, ex)
    print('%d identical, %d failed; %.1f MB .area -> %.1f MB .parat' % (same, bad, size_a / 1e6, size_p / 1e6))
    return bad


if __name__ == '__main__':
    args = sys.argv[1:]
    if len(args) == 3 and args[0] == 'import':
        import_area(args[1], args[2])
    elif len(args) == 3 and args[0] == 'export':
        export_area(args[1], args[2])
    elif len(args) == 2 and args[0] == 'newmap':
        try:
            new_map(args[1])
        except (OSError, ValueError) as ex:
            sys.exit(str(ex))
    elif len(args) in (3, 4, 5) and args[0] == 'addmaterial':
        try:
            print(add_material(args[1], args[2], args[3] if len(args) > 3 and args[3] else None,
                               float(args[4]) if len(args) > 4 else 4.0))
        except (OSError, ValueError, KeyError) as ex:
            sys.exit(str(ex))
    elif len(args) == 8 and args[0] == 'setmaterial':
        try:
            set_material(*args[1:])
        except (OSError, ValueError, KeyError) as ex:
            sys.exit(str(ex))
    elif len(args) == 2 and args[0] == 'materials':
        try:
            for line in material_lines(args[1]):
                print(line)
        except (OSError, ValueError, KeyError) as ex:
            sys.exit(str(ex))
    elif len(args) == 2 and args[0] == 'open':
        try:
            print(open_work(args[1]))
        except (OSError, ValueError) as ex:
            sys.exit(str(ex))
    elif len(args) == 3 and args[0] == 'update':
        try:
            update(args[1], args[2])
        except (OSError, ValueError) as ex:
            sys.exit(str(ex))
    elif len(args) in (2, 4) and args[0] == 'demo':
        demo(args[1], (int(args[2]), int(args[3])) if len(args) == 4 else (0, 0))
    elif len(args) in (2, 3) and args[0] == 'check':
        sys.exit(1 if check(args[1], int(args[2]) if len(args) == 3 else 0) else 0)
    else:
        sys.exit(__doc__)
