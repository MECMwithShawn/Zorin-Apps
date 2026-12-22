"""Lab kit setup, tested on small Hyper-V-format disks built here. Nothing touches the real VMs."""
import contextlib
import io
import json
import os
from pathlib import Path
import random
import struct
import subprocess
import sys
import tempfile
import unittest
from unittest import mock
import uuid

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / 'lab-kit'))
import labkit  # noqa: E402
import vhdx  # noqa: E402

MB = 1 << 20
SIZE = 8 * MB
CHUNK = 4096  # payload blocks per sector-bitmap block, for 1 MiB blocks and 512-byte sectors


def make(path, blocks, parent=None, data_id=None, clean=True, linkage=None):
    """Write a VHDX. blocks: {n: bytes | 'zero' | {sector: bytes}}. parent: the parent's path."""
    data_id = data_id or uuid.uuid4()
    items = [(vhdx.FILE_PARAMS, struct.pack('<II', MB, 2 if parent else 0)),
             (vhdx.VDISK_SIZE, struct.pack('<Q', SIZE)), (vhdx.LOGICAL_SECTOR, struct.pack('<I', 512))]
    if parent:
        pairs = {'parent_linkage': '{%s}' % (linkage or vhdx.Vhdx(parent).data_id),
                 'relative_path': '.\\' + os.path.basename(parent), 'absolute_win32_path': 'C:\\Lab\\' + os.path.basename(parent)}
        head, body, at = b'', b'', 20 + 12 * len(pairs)
        for k, v in pairs.items():
            k, v = k.encode('utf-16-le'), v.encode('utf-16-le')
            head += struct.pack('<IIHH', at, at + len(k), len(k), len(v))
            body, at = body + k + v, at + len(k) + len(v)
        items.append((vhdx.PARENT_LOCATOR, bytes(16) + struct.pack('<HH', 0, len(pairs)) + head + body))
    table, body = b'metadata' + struct.pack('<HH', 0, len(items)) + bytes(20), b''
    for guid, data in items:
        table += guid.bytes_le + struct.pack('<IIII', 64 * 1024 + len(body), len(data), 0, 0)
        body += data
    bat, data, bitmap = [0] * (CHUNK + 1), b'', bytearray(MB)
    for n, content in blocks.items():
        if content == 'zero':
            bat[n] = vhdx.ZERO
            continue
        bat[n] = (4 + len(data) // MB) << 20 | (vhdx.PARTIALLY_PRESENT if isinstance(content, dict) else vhdx.FULLY_PRESENT)
        if isinstance(content, dict):
            block = bytearray(b'\xee' * MB)  # stale bytes outside the bitmap must never be used
            for s, sector in content.items():
                block[s * 512:s * 512 + 512] = sector
                bit = n * 2048 + s
                bitmap[bit // 8] |= 1 << bit % 8
            content = bytes(block)
        data += content
    bat[CHUNK] = (4 + len(data) // MB) << 20 | vhdx.FULLY_PRESENT
    data += bytes(bitmap)
    header = b'head' + bytes(4) + struct.pack('<Q', 7) + uuid.uuid4().bytes_le + data_id.bytes_le + (
        bytes(16) if clean else uuid.uuid4().bytes_le)
    old = b'head' + bytes(4) + struct.pack('<Q', 6) + bytes(48)
    regions = b'regi' + bytes(4) + struct.pack('<II', 2, 0) + (
        vhdx.META_GUID.bytes_le + struct.pack('<QII', 2 * MB, MB, 1) + vhdx.BAT_GUID.bytes_le + struct.pack('<QII', 3 * MB, MB, 1))
    out = bytearray(4 * MB)
    for at, part in ((0, b'vhdxfile'), (64 * 1024, old), (128 * 1024, header), (192 * 1024, regions),
                     (2 * MB, table), (2 * MB + 64 * 1024, body), (3 * MB, struct.pack(f'<{len(bat)}Q', *bat))):
        out[at:at + len(part)] = part
    Path(path).write_bytes(bytes(out) + data)
    return str(path)


def block(seed):
    return random.Random(seed).randbytes(MB)


CP = '_57CBF023-7E60-4340-AC8A-F990540A669A.avhdx'
CP2 = '_1A82944E-E167-4296-AFA3-8F5251AB7CA6.avhdx'


class LabKit(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.dir = Path(tmp.name)
        self.src = self.dir / 'Win11 Lab'
        (self.src / 'HYD-CM1/Virtual Hard Disks').mkdir(parents=True)

    def lab(self):
        """Shaped like the real kit: shared parents, a chain across folders, mixed-case names."""
        s, cm = self.src, self.src / 'HYD-CM1/Virtual Hard Disks'
        base = make(s / 'ServerParent.vhdx', {0: block(1), 1: block(2), 2: block(3), 3: block(4)})
        mid = make(cm / 'HYD-CM1.VHDX', {1: block(5), 2: 'zero', 5: block(6)}, base)
        self.leaf = make(cm / ('HYD-CM1' + CP), {3: {0: b'A' * 512, 7: b'B' * 512, 2047: b'C' * 512}, 5: {9: b'D' * 512}}, mid)
        make(s / 'HYD-DC1.VHDX', {4: block(7)}, base)
        pc = make(s / 'WindowsParent.vhdx', {0: block(8)})
        make(s / 'HYD-CLIENT1.VHDx', {}, pc)
        three = bytearray(block(4))
        for sector, c in ((0, b'A'), (7, b'B'), (2047, b'C')):
            three[sector * 512:sector * 512 + 512] = c * 512
        five = bytearray(block(6))
        five[9 * 512:10 * 512] = b'D' * 512
        return block(1) + block(5) + bytes(MB) + bytes(three) + bytes(MB) + bytes(five) + bytes(2 * MB)

    def names(self, chains):
        return {vm: [d.name for d in c] for vm, c in chains.items()}

    def test_chains_are_found_without_knowing_the_checkpoint_ids(self):
        self.lab()
        chains, _ = labkit.find_chains(self.src)
        self.assertEqual(self.names(chains), {
            'HYD-DC1': ['ServerParent.vhdx', 'HYD-DC1.VHDX'],
            'HYD-CM1': ['ServerParent.vhdx', 'HYD-CM1.VHDX', 'HYD-CM1' + CP],
            'HYD-CLIENT1': ['WindowsParent.vhdx', 'HYD-CLIENT1.VHDx']})

    def test_a_merged_chain_has_exactly_the_right_bytes(self):
        want = self.lab()
        chain = labkit.find_chains(self.src)[0]['HYD-CM1']
        out = self.dir / 'out.raw'
        vhdx.flatten(out, chain)
        self.assertEqual(out.read_bytes(), want)
        self.assertGreaterEqual(vhdx.used_bytes(chain), 5 * MB)

    def test_the_reader_agrees_with_qemu_on_a_disk_qemu_made(self):
        raw = self.dir / 'in.raw'
        raw.write_bytes(block(20) + bytes(30 * MB) + block(21) + bytes(8 * MB))
        subprocess.run(['qemu-img', 'convert', '-O', 'vhdx', raw, self.dir / 'q.vhdx'], check=True)
        vhdx.flatten(self.dir / 'out.raw', [vhdx.Vhdx(self.dir / 'q.vhdx')])
        self.assertEqual((self.dir / 'out.raw').read_bytes(), raw.read_bytes())

    def test_two_possible_disks_are_settled_by_hyper_v_or_by_asking(self):
        self.lab()
        other = make(self.src / ('HYD-CM1' + CP2), {}, self.src / 'HYD-CM1/Virtual Hard Disks/HYD-CM1.VHDX')
        with self.assertRaisesRegex(labkit.Stop, 'more than one disk'):
            labkit.find_chains(self.src)
        for folder, name in (('Virtual Machines', 'HYD-CM1' + CP), ('Snapshots', 'HYD-CM1' + CP2)):
            (self.src / folder).mkdir()
            (self.src / folder / 'x.vmcx').write_bytes(b'\1' + ('C:\\Lab\\' + name).encode('utf-16-le'))
        chains, notes = labkit.find_chains(self.src)
        self.assertEqual(chains['HYD-CM1'][-1].name, 'HYD-CM1' + CP)
        self.assertTrue(any('Hyper-V had in use' in n for n in notes))
        chains, _ = labkit.find_chains(self.src, {'HYD-CM1': os.path.basename(other)})
        self.assertEqual(chains['HYD-CM1'][-1].name, 'HYD-CM1' + CP2)

    def test_unsafe_sources_are_refused(self):
        base = make(self.src / 'ServerParent.vhdx', {0: block(1)})
        make(self.src / 'HYD-DC1.VHDX', {}, base, linkage=uuid.uuid4())
        with self.assertRaisesRegex(labkit.Stop, 'changed after the checkpoint'):
            labkit.find_chains(self.src)
        os.unlink(base)
        with self.assertRaisesRegex(labkit.Stop, "isn't in this folder"):
            labkit.find_chains(self.src)
        dirty = make(self.src / 'HYD-DC1.VHDX', {0: block(1)}, clean=False)
        with self.assertRaisesRegex(vhdx.VhdxError, 'not closed cleanly'):
            vhdx.flatten(self.dir / 'o', [vhdx.Vhdx(dirty)])
        short = make(self.src / 'HYD-GW1.VHDX', {0: block(1)})
        os.truncate(short, 4 * MB + 1000)
        with self.assertRaisesRegex(vhdx.VhdxError, 'shorter'):
            vhdx.flatten(self.dir / 'o', [vhdx.Vhdx(short)])
        with self.assertRaisesRegex(labkit.Stop, 'No Hyper-V disks'):
            labkit.find_chains(self.dir / 'Win11 Lab/HYD-CM1')

    def run_setup(self, *extra, have=('HYD-DC1',)):
        calls = []

        def virsh(*args, check=True):
            calls.append(args)
            text = '\n'.join(have) if args[0] == 'list' else ''
            return subprocess.CompletedProcess(args, 1 if args[0] == 'net-info' and args[1] != labkit.NET else 0, text, '')

        def cd(lab):
            (lab / 'lab-fixup.iso').write_bytes(b'cd')
        out = io.StringIO()
        with mock.patch.multiple(labkit, virsh=virsh, problems=lambda: [], build_cd=cd, let_qemu_in=lambda lab: None,
                                 SETTINGS=self.dir / 'cfg/settings.json'), \
                mock.patch.object(sys, 'argv', ['x', *extra, '--lab', str(self.dir / 'my lab')]), contextlib.redirect_stdout(out):
            code = labkit.main()
        return code, out.getvalue(), calls

    def test_setup_creates_new_vms_and_leaves_existing_ones_alone(self):
        want = self.lab()
        before = {p: p.read_bytes() for p in self.src.rglob('*') if p.is_file()}
        (self.dir / 'cfg').mkdir()
        (self.dir / 'cfg/settings.json').write_text(json.dumps({'view': 'list', 'plan': {'HYD-CM1': ['server', 'Mine', 'x']}}))
        code, text, calls = self.run_setup('setup', str(self.src), '--yes')
        self.assertEqual(code, 0, text)
        self.assertIn('already on this computer', text)
        defined = [Path(c[1]).stem for c in calls if c[0] == 'define']
        self.assertEqual(defined, ['HYD-CM1', 'HYD-CLIENT1', 'HYD-Client5', 'HYD-Client6'])
        self.assertEqual([c[0] for c in calls if c[0].startswith('net-') and c[0] != 'net-info'], ['net-define', 'net-autostart', 'net-start'])
        self.assertFalse((self.dir / 'my lab/disks/HYD-DC1.qcow2').exists())
        subprocess.run(['qemu-img', 'convert', '-O', 'raw', self.dir / 'my lab/disks/HYD-CM1.qcow2', self.dir / 'back.raw'], check=True)
        self.assertEqual((self.dir / 'back.raw').read_bytes(), want)
        self.assertEqual(before, {p: p.read_bytes() for p in self.src.rglob('*') if p.is_file()})
        self.assertEqual([p.name for p in (self.dir / 'my lab/disks').iterdir() if p.suffix != '.qcow2'], [])
        saved = json.loads((self.dir / 'cfg/settings.json').read_text())
        self.assertEqual((saved['view'], saved['plan']['HYD-CM1'][1], saved['wait_for']), ('list', 'Mine', ['HYD-DC1']))
        self.assertEqual(saved['start_order'], ['HYD-DC1', 'HYD-CM1', 'HYD-CLIENT1'])
        if subprocess.run(['which', 'virt-xml-validate'], capture_output=True).returncode == 0:
            for f in (self.dir / 'my lab/xml').iterdir():
                p = subprocess.run(['virt-xml-validate', f], text=True, capture_output=True)
                self.assertEqual(p.returncode, 0, f'{f.name}: {p.stdout}{p.stderr}')

    def test_plan_changes_nothing(self):
        self.lab()
        code, text, calls = self.run_setup('plan', str(self.src), have=())
        self.assertEqual(code, 0, text)
        self.assertIn('Nothing was changed', text)
        self.assertFalse((self.dir / 'my lab').exists() or (self.dir / 'cfg').exists())
        self.assertEqual({c[0] for c in calls}, {'list'})


if __name__ == '__main__':
    unittest.main()
