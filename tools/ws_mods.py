#!/usr/bin/env python3
"""Loose files for a private copy of the WildStar client.

  python tools/ws_mods.py setup     copy WildStar/ to WildStarDebug/ (about 16 GB, once)
  python tools/ws_mods.py apply     pack the loose folders into the copy
  python tools/ws_mods.py restore   give the copy its original content back
  python tools/ws_mods.py status

"--client <folder>" works on another copy than WildStarDebug.

Language files (en-US.bin) go into <game>/ClientDataEN/. A changed
DB/WorldZone.tbl is also copied to the world server.

Put files into the game folder itself, under the same path the client uses:
<game>/Map/Eastern/Eastern.4743.area, <game>/Art/..., <game>/DB/...
Existing client files are replaced, unknown paths are added. Removing a file
and applying again brings the original back. The original folder WildStar/ is
only ever read.

Format: a PACK file holds blocks framed by two u64 sizes (16 byte aligned) and a
table of (offset, size). The archive's AARC block lists (block, sha1, size); new
data is appended there. The index holds one block per folder with its sub
folders and files sorted by name ignoring case; it is small and written anew.
Patch/Patch.index lists the SHA-1 of every index. The client compares them and
starts the patching launcher on a mismatch (seen 2026-12-14), so the entry of
the rewritten index is updated there.
"""
import contextlib
import glob
import hashlib
import json
import os
import shutil
import struct
import sys
import time

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
def _original():
    """The untouched client: PARAWORLD_ORIGINAL, else the folder named in paraworld_original_client.txt
    (the editor's setup writes it), else <repository>/WildStar."""
    if os.environ.get('PARAWORLD_ORIGINAL'):
        return os.path.abspath(os.environ['PARAWORLD_ORIGINAL'])
    try:
        with open(os.path.join(ROOT, 'paraworld_original_client.txt'), encoding='utf-8') as f:
            text = f.read().strip()
        if text:
            return os.path.abspath(text)
    except OSError:
        pass
    return os.path.join(ROOT, 'WildStar')


ORIGINAL = _original()
DEBUG = os.path.join(ROOT, 'WildStarDebug')
NAME = 'ClientData'
# Loose files under <game>/ClientDataEN/ go into the language archive.
LANGUAGE = 'ClientDataEN'
ARCHIVES = (NAME, LANGUAGE)
SERVER_TABLES = ('World.tbl', 'WorldZone.tbl', 'MapZone.tbl', 'MapZoneWorldJoin.tbl',
                 'MapZoneHexGroup.tbl', 'MapZoneHexGroupEntry.tbl',
                 # Places and what points at them (ParaWorld zone tool).
                 'WorldLocation2.tbl', 'Quest2.tbl', 'QuestHub.tbl', 'PublicEvent.tbl', 'Challenge.tbl',
                 'Datacube.tbl', 'PathMission.tbl', 'TaxiNode.tbl', 'CityDirection.tbl')
HEADER_SIZE = 568            # the first block's leading size follows
HEADER_COUNTS = 520          # filesize, unk, table offset, count, unk, root
FILE_ENTRY = '<II8sQQ20s4x'  # name, compression, time, size, packed size, sha1
FILE_SIZE = struct.calcsize(FILE_ENTRY)
# Folders of the game directory that belong to the client itself.
CLIENT_FOLDERS = {'patch', 'client64', 'client32', 'errors', 'bootstrap', 'launcher', 'logs', 'data', 'clientdataen'}
JUNK = ('.part', '.new.area', '.tmp', '.bak', '.layers', '.regions')  # .layers, .regions: ParaWorld only


class Pack:
    def __init__(self, path, writable=False):
        try:
            self.f = open(path, 'r+b' if writable else 'rb')
        except PermissionError:
            raise SystemExit('Close the game client first (%s is in use)' % os.path.basename(path))
        header = self.f.read(HEADER_SIZE)
        if header[:4] != b'KCAP':
            raise SystemExit('%s is not a PACK file' % path)
        self.header = header
        (self.size, _, self.table_at, self.count, _, self.root) = struct.unpack_from('<QQQIII', header, HEADER_COUNTS)

    def block(self, index):
        self.f.seek(self.table_at + index * 16)
        return struct.unpack('<QQ', self.f.read(16))

    def read(self, index):
        offset, size = self.block(index)
        self.f.seek(offset)
        return self.f.read(size)

    def table_capacity(self):
        self.f.seek(self.table_at - 8)
        return struct.unpack('<Q', self.f.read(8))[0] // 16


class Folder:
    def __init__(self, block, data=None):
        self.block, self.changed = block, data is None
        self.dirs, self.files = {}, {}  # lowercase name -> (name, block) / (name, 56 byte record)
        if data is None:
            return
        dirs, files = struct.unpack_from('<II', data)
        names = data[8 + dirs * 8 + files * FILE_SIZE:]

        def name(at):
            return names[at:names.index(b'\0', at)].decode('ascii')

        for i in range(dirs):
            at, child = struct.unpack_from('<II', data, 8 + i * 8)
            self.dirs[name(at).lower()] = (name(at), child)
        for i in range(files):
            start = 8 + dirs * 8 + i * FILE_SIZE
            record = data[start:start + FILE_SIZE]
            at = struct.unpack_from('<I', record)[0]
            self.files[name(at).lower()] = (name(at), record)

    def serialize(self):
        names = bytearray()

        def add(name):
            at = len(names)
            names.extend(name.encode('ascii') + b'\0')
            return at

        out = bytearray(struct.pack('<II', len(self.dirs), len(self.files)))
        for _, (name, child) in sorted(self.dirs.items()):
            out += struct.pack('<II', add(name), child)
        for _, (name, record) in sorted(self.files.items()):
            out += struct.pack('<I', add(name)) + record[4:]
        return bytes(out + names)


class Index:
    def __init__(self, path):
        pack = Pack(path)
        self.header = pack.header
        self.blocks = [pack.read(i) if pack.block(i)[1] else b'' for i in range(pack.count)]
        pack.f.close()
        magic, _, _, self.root_folder = struct.unpack_from('<4sIII', self.blocks[pack.root])
        if magic != b'XDIA':
            raise SystemExit('unexpected index root')
        self.folders = {}

    def folder(self, block):
        if block not in self.folders:
            self.folders[block] = Folder(block, self.blocks[block])
        return self.folders[block]

    def top_folders(self):
        return set(self.folder(self.root_folder).dirs)

    def put(self, parts, sha1, size):
        """Point the file at `parts` to new content. True if the path is new."""
        folder = self.folder(self.root_folder)
        for part in parts[:-1]:
            entry = folder.dirs.get(part.lower())
            if entry is None:
                entry = (part, len(self.blocks))
                self.blocks.append(b'')
                self.folders[entry[1]] = Folder(entry[1])
                folder.dirs[part.lower()] = entry
                folder.changed = True
            folder = self.folder(entry[1])
        old = folder.files.get(parts[-1].lower())
        name, record = old if old else (parts[-1], struct.pack(FILE_ENTRY, 0, 1, b'\0' * 8, 0, 0, b'\0' * 20))
        name_at, _, time, _, _, _ = struct.unpack(FILE_ENTRY, record)
        folder.files[name.lower()] = (name, struct.pack(FILE_ENTRY, name_at, 1, time, size, size, sha1))  # 1 = stored
        folder.changed = True
        return old is None

    def write(self, path):
        for folder in self.folders.values():
            if folder.changed:
                self.blocks[folder.block] = folder.serialize()

        def framed(data):
            guard = (len(data) + 15) // 16 * 16
            return struct.pack('<Q', guard) + data + b'\0' * (guard - len(data)) + struct.pack('<Q', guard)

        out = bytearray(self.header)
        table = bytearray()
        for data in self.blocks:
            if not data:
                table += struct.pack('<QQ', 0, 0)
                continue
            table += struct.pack('<QQ', len(out) + 8, len(data))
            out += framed(data)
        table_at = len(out) + 8
        out += framed(bytes(table))
        struct.pack_into('<Q', out, HEADER_COUNTS, len(out))
        struct.pack_into('<Q', out, HEADER_COUNTS + 16, table_at)
        struct.pack_into('<I', out, HEADER_COUNTS + 24, len(self.blocks))
        with open(path + '.new', 'wb') as f:
            f.write(out)
        os.replace(path + '.new', path)


def paths(folder):
    base = os.path.join(folder, 'Patch', NAME)
    return base + '.index', base + '.archive'


def manifest_path():
    return os.path.join(DEBUG, 'Patch', 'Patch.index')


def list_in_manifest(old_index, new_index):
    """Replace the size and SHA-1 of the written index in Patch.index."""
    with open(manifest_path(), 'rb') as f:
        data = bytearray(f.read())
    old = hashlib.sha1(old_index).digest()
    at = data.find(old)
    sizes = struct.pack('<QQ', len(old_index), len(old_index))
    if at < 16 or data.count(old) != 1 or data[at - 16:at] != sizes:
        raise SystemExit('Patch.index does not list this index, nothing to update')
    data[at - 16:at + 20] = struct.pack('<QQ', len(new_index), len(new_index)) + hashlib.sha1(new_index).digest()
    with open(manifest_path(), 'r+b') as f:
        f.write(data)


def state_path():
    return os.path.join(DEBUG, 'mods_state.json' if NAME == 'ClientData' else 'mods_state_%s.json' % NAME)


def check_private(path):
    """Refuse to write anything that shares its bytes with the original client."""
    original = os.path.join(ORIGINAL, os.path.relpath(path, DEBUG))
    links = os.stat(path).st_nlink
    same = os.path.exists(original) and os.path.samefile(path, original)
    if links > 1 or same:
        raise SystemExit('%s is linked to another file, not writing to it (%s; original client folder: %s)' % (
            path, 'it is the same file as the original' if same else '%d hard links' % links, ORIGINAL))


@contextlib.contextmanager
def kept_times():
    """The client hands over to the patching launcher when its archives look changed
    by date (seen 2026-12-14), so writing keeps the files' timestamps."""
    if not all(os.path.isfile(p) for p in paths(DEBUG)):
        raise SystemExit('No game folder at %s (run "setup")' % DEBUG)
    before = [(path, os.stat(path)) for path in paths(DEBUG) + (manifest_path(),)]
    try:
        yield
    finally:
        for path, stat in before:
            os.utime(path, ns=(stat.st_atime_ns, stat.st_mtime_ns))


def setup():
    if os.path.exists(DEBUG):
        raise SystemExit('%s already exists' % DEBUG)
    # copy2 makes independent files, even where the source is hard linked.
    shutil.copytree(ORIGINAL, DEBUG, ignore=shutil.ignore_patterns('Errors'))
    print('Copied the client to', DEBUG)


def restore_files(quiet):
    if not os.path.exists(state_path()):
        if not quiet:
            print('Nothing applied.')
        return
    with open(state_path()) as f:
        state = json.load(f)
    index_path, archive_path = paths(DEBUG)
    check_private(index_path)
    check_private(archive_path)
    archive = Pack(archive_path, writable=True)
    f = archive.f
    # Forget the appended blocks: tables, counts, then the data itself.
    f.seek(archive.table_at + state['count'] * 16)
    f.write(b'\0' * 16 * max(0, archive.count - state['count']))
    f.seek(HEADER_COUNTS)
    f.write(struct.pack('<Q', state['size']))
    f.seek(HEADER_COUNTS + 24)
    f.write(struct.pack('<I', state['count']))
    aarc_at, _ = archive.block(archive.root)
    _, _, blocks, table = struct.unpack_from('<4sIII', archive.read(archive.root))
    table_at, _ = archive.block(table)
    f.seek(table_at + state['blocks'] * 32)
    f.write(b'\0' * 32 * max(0, blocks - state['blocks']))
    f.seek(aarc_at + 8)
    f.write(struct.pack('<I', state['blocks']))
    f.truncate(state['file_length'])
    f.close()
    # Patch.index is shared by all archives, so only this archive's entry is put back.
    if os.path.exists(index_path + '.original'):
        with open(index_path, 'rb') as f:
            modded = f.read()
        with open(index_path + '.original', 'rb') as f:
            original = f.read()
        with open(manifest_path(), 'rb') as f:
            listed = hashlib.sha1(modded).digest() in f.read()
        if listed:
            list_in_manifest(modded, original)
        shutil.copyfile(index_path + '.original', index_path)
        os.remove(index_path + '.original')
    os.remove(state_path())
    if not quiet:
        print('Restored the original client content.')


def loose_files(index):
    """(path parts, full path) of every loose file meant for the current archive."""
    language = NAME == LANGUAGE
    base = os.path.join(DEBUG, LANGUAGE) if language else DEBUG
    if not os.path.isdir(base):
        return []
    top = index.top_folders()
    found = []

    def add(path):
        parts = os.path.relpath(path, base).split(os.sep)
        if path.lower().endswith(JUNK):
            return
        if all(p.isascii() for p in parts):
            found.append((parts, path))
        else:
            print('skipped (name is not ASCII):', path)

    for entry in sorted(os.listdir(base)):
        full = os.path.join(base, entry)
        if not os.path.isdir(full):
            if language:
                add(full)
            continue
        if not language:
            if entry.lower() in CLIENT_FOLDERS:
                continue
            if entry.lower() not in top:
                print('ignored folder (not a client folder):', entry)
                continue
        for folder, _, files in os.walk(full):
            for file in files:
                add(os.path.join(folder, file))
    return found



def client_copy(parts, data):
    """The client draws the compressed companions (blocks 13, 17, 18). Raw authoring blocks 2 and 3
    next to them make the game draw ground clutter wrongly (white ovals, wrong textures; seen
    2026-12-21 on ParaWorldTest), and no original tile has them. The packed copy of a tile
    therefore leaves them out; the loose file keeps them for the editor."""
    import struct
    import area_reader as A
    if not (len(parts) > 1 and parts[0].lower() == 'map' and parts[-1].lower().endswith('.area')):
        return data
    try:
        area = A.read_area(data)
        if area['compressed']:
            return data
        out = bytearray(data[:8])
        changed = False
        for name, size, chunk, pos in area['chunks']:
            ident = data[pos:pos + 4]
            if name == 'KNHC':
                rebuilt, last = bytearray(), 0
                for idx, flags, cell in A.read_chnk(chunk, False):
                    flags, blocks, subs = A.split_cell(cell)
                    if not (13 in blocks and 17 in blocks and 18 in blocks):
                        raise ValueError('no companions')
                    if 2 in blocks or 3 in blocks:
                        changed = True
                    blocks.pop(2, None)
                    blocks.pop(3, None)
                    flags &= ~((1 << 2) | (1 << 3))
                    cell = bytearray(struct.pack('<I', flags))
                    for k in sorted(blocks):
                        cell += blocks[k]
                    for cid, body in subs:
                        cell += cid.encode('latin-1') + struct.pack('<I', len(body)) + body
                    rebuilt += struct.pack('<I', ((idx - last) << 24) | len(cell)) + cell
                    last = idx + 1
                chunk = bytes(rebuilt)
            out += ident + struct.pack('<I', len(chunk)) + chunk
        return bytes(out) if changed else data
    except (ValueError, KeyError, struct.error):
        return data

def apply_files():
    index_path, archive_path = paths(DEBUG)
    check_private(index_path)
    check_private(archive_path)
    index = Index(index_path)
    mods = loose_files(index)
    if not mods:
        print('No loose files, the client is original.')
        return
    check_private(manifest_path())
    shutil.copyfile(index_path, index_path + '.original')
    archive = Pack(archive_path, writable=True)
    f = archive.f
    magic, _, blocks, table = struct.unpack_from('<4sIII', archive.read(archive.root))
    if magic != b'CRAA':
        raise SystemExit('unexpected archive root')
    aarc_at, _ = archive.block(archive.root)
    table_at, table_size = archive.block(table)
    f.seek(table_at)
    listed = f.read(blocks * 32)
    known = {listed[i * 32 + 4:i * 32 + 24] for i in range(blocks)}
    f.seek(0, os.SEEK_END)
    state = {'size': archive.size, 'count': archive.count, 'blocks': blocks, 'file_length': f.tell(), 'files': []}

    def save():
        with open(state_path() + '.tmp', 'w') as out:
            json.dump(state, out)
        os.replace(state_path() + '.tmp', state_path())

    save()  # before writing, so an interrupted run can be undone
    count, added = archive.count, 0
    capacity = archive.table_capacity()
    for parts, full in mods:
        with open(full, 'rb') as source:
            data = client_copy(parts, source.read())
        sha1 = hashlib.sha1(data).digest()
        if sha1 not in known:
            if count >= capacity or (blocks + 1) * 32 > table_size:
                raise SystemExit('The archive tables are full.')
            f.seek(0, os.SEEK_END)
            guard = (len(data) + 15) // 16 * 16
            f.write(struct.pack('<Q', guard))
            offset = f.tell()
            f.write(data + b'\0' * (guard - len(data)) + struct.pack('<Q', guard))
            end = f.tell()
            f.seek(archive.table_at + count * 16)
            f.write(struct.pack('<QQ', offset, len(data)))
            f.seek(table_at + blocks * 32)
            f.write(struct.pack('<I20sQ', count, sha1, len(data)))
            count += 1
            blocks += 1
            known.add(sha1)
            f.seek(HEADER_COUNTS)
            f.write(struct.pack('<Q', end))
            f.seek(HEADER_COUNTS + 24)
            f.write(struct.pack('<I', count))
            f.seek(aarc_at + 8)
            f.write(struct.pack('<I', blocks))
        new = index.put(parts, sha1, len(data))
        added += new
        state['files'].append('\\'.join(parts))
        print('added:' if new else 'replaced:', '\\'.join(parts))
    f.close()
    with open(index_path, 'rb') as before:
        old_index = before.read()
    index.write(index_path)
    with open(index_path, 'rb') as after:
        list_in_manifest(old_index, after.read())
    save()
    print('%d loose file(s) packed, %d of them new.' % (len(mods), added))


@contextlib.contextmanager
def alone(wait=300):
    """Only one program at a time may change the game folder: a save starts a sync in the
    background and Play starts another one right after it. The second waits for the first.
    The system drops the lock when its program ends, however it ends."""
    if not os.path.isdir(DEBUG):
        yield
        return
    with open(os.path.join(DEBUG, 'paraworld_sync.lock'), 'a+b') as f:
        until, told = time.monotonic() + wait, False
        while True:
            try:
                f.seek(0)
                if os.name == 'nt':
                    import msvcrt
                    msvcrt.locking(f.fileno(), msvcrt.LK_NBLCK, 1)
                else:
                    import fcntl
                    fcntl.flock(f, fcntl.LOCK_EX | fcntl.LOCK_NB)
                break
            except OSError:
                if time.monotonic() > until:
                    raise SystemExit('Another sync of this game folder does not end')
                if not told:
                    print('Waiting for the sync that is already running...', flush=True)
                    told = True
                time.sleep(0.2)
        try:
            yield
        finally:
            if os.name == 'nt':
                f.seek(0)
                msvcrt.locking(f.fileno(), msvcrt.LK_UNLCK, 1)


@contextlib.contextmanager
def archive_named(name):
    global NAME
    before, NAME = NAME, name
    try:
        yield
    finally:
        NAME = before


def server_tables(put):
    """The server reads some tables too: copy the changed ones, or give it its
    own back. The first copy keeps the server's file as <name>.original."""
    import server_config
    for folder in server_config.tables():
        for name in SERVER_TABLES:
            target = os.path.join(folder, name)
            backup = target + '.original'
            source = os.path.join(DEBUG, 'DB', name)
            if put and os.path.isfile(source) and os.path.isfile(target):
                if not os.path.exists(backup):
                    shutil.copyfile(target, backup)
                with open(source, 'rb') as a, open(target, 'rb') as b:
                    changed = a.read() != b.read()
                if changed:
                    shutil.copyfile(source, target)
                    print('server table updated, restart the world server:', name)
            elif os.path.exists(backup):
                shutil.copyfile(backup, target)
                os.remove(backup)
                print('server table restored, restart the world server:', name)


def restore_all(quiet):
    for name in reversed(ARCHIVES):
        with archive_named(name), kept_times():
            restore_files(quiet)


def restore():
    restore_all(quiet=False)
    server_tables(False)


def apply():
    restore_all(quiet=True)
    for name in ARCHIVES:
        with archive_named(name):
            if name == LANGUAGE and not os.path.isdir(os.path.join(DEBUG, LANGUAGE)):
                continue
            with kept_times():
                apply_files()
    server_tables(True)


def status():
    print('game folder:', DEBUG if os.path.isdir(DEBUG) else 'not set up')
    if os.path.exists(state_path()):
        with open(state_path()) as f:
            print('packed loose files:', len(json.load(f)['files']))
    else:
        print('packed loose files: none')


if __name__ == '__main__':
    commands = {'setup': setup, 'apply': apply, 'restore': restore, 'status': status}
    arguments = sys.argv[1:]
    if '--client' in arguments:
        at = arguments.index('--client')
        DEBUG = os.path.abspath(arguments[at + 1])
        del arguments[at:at + 2]
    if len(arguments) != 1 or arguments[0] not in commands:
        raise SystemExit(__doc__)
    if arguments[0] in ('apply', 'restore'):
        with alone():
            commands[arguments[0]]()
    else:
        commands[arguments[0]]()
