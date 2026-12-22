#!/usr/bin/env python3
"""Read Hyper-V VHDX/AVHDX disks and flatten a checkpoint chain into a sparse raw image.

QEMU can't open differencing disks, so each chain is merged here first. Only allocated blocks
are read, so empty space costs nothing. Every layer is applied on top of the previous one:
fully-present blocks are copied, partially-present blocks are copied sector by sector using the
layer's sector bitmap, and zero/unmapped blocks punch a hole in the output.
"""
import ctypes
import ntpath
import os
import struct
import uuid

MB = 1 << 20
BAT_GUID = uuid.UUID('2DC27766-F623-4200-9D64-115E9BFD4A08')
META_GUID = uuid.UUID('8B7CA206-4790-4B9A-B8FE-575F050F886E')
FILE_PARAMS = uuid.UUID('CAA16737-FA36-4D43-B3B6-33F0AA44E76B')
VDISK_SIZE = uuid.UUID('2FA54224-CD1B-4876-B211-5DBED83BF4B8')
LOGICAL_SECTOR = uuid.UUID('8141BF1D-A96F-4709-BA47-F233A8FAAB5F')
PARENT_LOCATOR = uuid.UUID('A8D35F2D-B30B-454D-ABF7-D3D84834AB0C')

NOT_PRESENT, UNDEFINED, ZERO, UNMAPPED, FULLY_PRESENT, PARTIALLY_PRESENT = 0, 1, 2, 3, 6, 7


class VhdxError(Exception):
    pass


def punch(fd, off, length):
    libc = ctypes.CDLL(None, use_errno=True)
    libc.fallocate.argtypes = [ctypes.c_int, ctypes.c_int, ctypes.c_long, ctypes.c_long]
    if libc.fallocate(fd, 0x01 | 0x02, off, length) != 0:  # KEEP_SIZE | PUNCH_HOLE
        raise OSError(ctypes.get_errno(), 'fallocate punch hole failed')


class Vhdx:
    def __init__(self, path):
        self.path = str(path)
        self.name = os.path.basename(self.path)
        self.f = open(path, 'rb')
        try:
            self.parse()
        except (struct.error, KeyError, IndexError, ValueError) as e:
            raise VhdxError(f'{self.name}: damaged or incomplete VHDX ({e or type(e).__name__})') from e

    def parse(self):
        if self.read(0, 8) != b'vhdxfile':
            raise VhdxError(f'{self.name}: not a VHDX disk')
        heads = []
        for off in (64 * 1024, 128 * 1024):
            h = self.read(off, 4096)
            if h[:4] == b'head':
                heads.append((struct.unpack_from('<Q', h, 8)[0], h))
        if not heads:
            raise VhdxError(f'{self.name}: no valid header')
        _, head = max(heads)
        self.data_id = uuid.UUID(bytes_le=head[32:48])  # a child names its parent by this id
        self.clean = uuid.UUID(bytes_le=head[48:64]).int == 0
        regi = self.read(192 * 1024, 64 * 1024)
        if regi[:4] != b'regi':
            raise VhdxError(f'{self.name}: no region table')
        count, = struct.unpack_from('<I', regi, 8)
        regions = {}
        for i in range(count):
            e = regi[16 + 32 * i:48 + 32 * i]
            regions[uuid.UUID(bytes_le=e[:16])] = struct.unpack_from('<QI', e, 16)

        moff, _ = regions[META_GUID]
        mt = self.read(moff, 64 * 1024)
        if mt[:8] != b'metadata':
            raise VhdxError(f'{self.name}: no metadata table')
        n, = struct.unpack_from('<H', mt, 10)
        items = {}
        for i in range(n):
            e = mt[32 + 32 * i:64 + 32 * i]
            ioff, ilen = struct.unpack_from('<II', e, 16)
            items[uuid.UUID(bytes_le=e[:16])] = self.read(moff + ioff, ilen)
        self.block_size, flags = struct.unpack_from('<II', items[FILE_PARAMS])
        self.has_parent = bool(flags & 2)
        self.size, = struct.unpack_from('<Q', items[VDISK_SIZE])
        self.sector, = struct.unpack_from('<I', items[LOGICAL_SECTOR])
        self.chunk_ratio = (1 << 23) * self.sector // self.block_size
        self.parent = self.locator(items[PARENT_LOCATOR]) if self.has_parent else {}

        boff, blen = regions[BAT_GUID]
        self.bat = struct.unpack_from(f'<{blen // 8}Q', self.read(boff, blen))
        self.blocks = -(-self.size // self.block_size)

    @staticmethod
    def locator(item):
        out = {}
        for i in range(struct.unpack_from('<H', item, 18)[0]):
            koff, voff, klen, vlen = struct.unpack_from('<IIHH', item, 20 + 12 * i)
            out[item[koff:koff + klen].decode('utf-16-le')] = item[voff:voff + vlen].decode('utf-16-le')
        return out

    @property
    def parent_name(self):
        """File name of the parent disk, or '' when this disk has none."""
        for key in ('relative_path', 'absolute_win32_path', 'volume_path'):
            if self.parent.get(key):
                return ntpath.basename(self.parent[key])
        return ''

    @property
    def parent_ids(self):
        """The ids the parent may have. A parent with none of them changed after this disk was made."""
        ids = set()
        for key in ('parent_linkage', 'parent_linkage2'):
            try:
                ids.add(uuid.UUID(self.parent.get(key, '')))
            except ValueError:
                pass
        return ids

    def read(self, off, n):
        self.f.seek(off)
        return self.f.read(n)

    def entry(self, idx):
        e = self.bat[idx]
        return e & 7, (e >> 20) * MB

    def payload(self, block):
        return self.entry(block + block // self.chunk_ratio)

    def bitmap(self, block):
        chunk = block // self.chunk_ratio
        state, off = self.entry(chunk * (self.chunk_ratio + 1) + self.chunk_ratio)
        if state != FULLY_PRESENT:
            return None
        sectors_per_block = self.block_size // self.sector
        start = (block % self.chunk_ratio) * sectors_per_block // 8
        return self.read(off + start, sectors_per_block // 8)


def runs(bitmap):
    """Yield (first_sector, count) runs of set bits (LSB-first within each byte)."""
    bits = int.from_bytes(bitmap, 'little')
    i, total = 0, len(bitmap) * 8
    while i < total:
        if bits >> i & 1:
            j = i
            while j < total and bits >> j & 1:
                j += 1
            yield i, j - i
            i = j
        else:
            i += 1


def used_bytes(layers):
    """Upper bound for the merged disk's data: every MiB range that any layer stores."""
    used = set()
    for layer in layers:
        step = max(1, layer.block_size // MB)
        for b in range(layer.blocks):
            if layer.payload(b)[0] in (FULLY_PRESENT, PARTIALLY_PRESENT):
                used.update(range(b * step, (b + 1) * step))
    return min(len(used) * MB, layers[-1].size)


def flatten(out, layers):
    """Merge layers (base first, current disk last) into the sparse raw file `out`."""
    size = layers[-1].size
    if any(layer.size != size for layer in layers):
        raise VhdxError(f'{layers[-1].name}: the disks in its chain have different sizes')
    if layers[0].has_parent:
        raise VhdxError(f'{layers[0].name}: its parent disk is missing')
    for layer in layers:
        if not layer.clean:
            raise VhdxError(f'{layer.name}: not closed cleanly. Shut the VM down in Hyper-V, shut Windows '
                            'down fully (not hibernate or Fast Startup), then try again')
    fd = os.open(out, os.O_WRONLY | os.O_CREAT | os.O_TRUNC, 0o600)
    try:
        os.ftruncate(fd, size)
        for depth, layer in enumerate(layers):
            for b in range(layer.blocks):
                state, off = layer.payload(b)
                pos = b * layer.block_size
                length = min(layer.block_size, size - pos)
                if state == FULLY_PRESENT:
                    write(fd, layer, off, length, pos)
                elif state in (ZERO, UNMAPPED) and depth:
                    punch(fd, pos, length)
                elif state == PARTIALLY_PRESENT:
                    bitmap = layer.bitmap(b)
                    if bitmap is None:
                        raise VhdxError(f'{layer.name}: block {b} has no sector bitmap')
                    for first, count in runs(bitmap):
                        write(fd, layer, off + first * layer.sector, count * layer.sector, pos + first * layer.sector)
    finally:
        os.close(fd)


def write(fd, layer, off, length, pos):
    data = layer.read(off, length)
    if len(data) != length:
        raise VhdxError(f'{layer.name}: the file is shorter than it should be (incomplete copy?)')
    view = memoryview(data)
    while view:
        n = os.pwrite(fd, view, pos)
        view, pos = view[n:], pos + n
