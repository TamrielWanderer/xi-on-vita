"""Tests tools/vita_pack.py: the compressed copy of a made-up game folder.

Also builds tests/runtime/zfile_test.c, which reads the copies back
through the runtime's file layer. That part needs a C compiler.

  python3 tests/tools/vita_pack_test.py [-v]
"""
import os
import random
import shutil
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent.parent
sys.path.insert(0, str(ROOT / 'tools'))
import vita_pack  # noqa: E402  pylint: disable=wrong-import-position

RNG = random.Random(5)
TEXT = b'the quick brown fox ' * 20000
NOISE = RNG.randbytes(150000)


def write(root, rel, data):
    path = Path(root, rel)
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_bytes(data)


class PackTest(unittest.TestCase):
    """A game folder with DATs that shrink, one that does not, and a DLL."""

    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.game = Path(self.tmp.name, 'game')
        self.card = Path(self.tmp.name, 'card')
        write(self.game, 'ROM/0/1.DAT', TEXT)
        write(self.game, 'ROM2/3/4.dat', TEXT[:70000] + NOISE[:10])
        write(self.game, 'sound/win/music/data/music001.bgw', NOISE)
        write(self.game, 'sound3/win/se/se001/se001001.spw', TEXT[:5000])
        write(self.game, 'FFXiMain.dll', TEXT)
        write(self.game, 'VTABLE.DAT', TEXT)
        write(self.game, 'ROM/0/empty.DAT', b'')

    def packed(self, rel):
        return (self.card / rel).read_bytes()[:8] == vita_pack.MAGIC

    def test_round_trip(self):
        for data in (b'', b'x', TEXT, NOISE, TEXT + NOISE + TEXT):
            small = vita_pack.pack(data)
            self.assertEqual(vita_pack.unpack(small or data), data)
        self.assertLess(len(vita_pack.pack(TEXT)), len(TEXT) // 10)
        self.assertIsNone(vita_pack.pack(NOISE))

    def test_damage_is_found(self):
        small = bytearray(vita_pack.pack(TEXT + NOISE))
        small[-1] ^= 1
        with self.assertRaises(ValueError):
            vita_pack.unpack(bytes(small))

    def test_copy(self):
        n, size, written = vita_pack.copy_tree(self.game, self.card)
        self.assertEqual(n, 7)
        self.assertLess(written, size)
        self.assertTrue(self.packed('ROM/0/1.DAT'))
        self.assertTrue(self.packed('ROM2/3/4.dat'))
        self.assertTrue(self.packed('sound3/win/se/se001/se001001.spw'))
        self.assertFalse(self.packed('sound/win/music/data/music001.bgw'))
        self.assertFalse(self.packed('FFXiMain.dll'))
        self.assertFalse(self.packed('VTABLE.DAT'))
        self.assertEqual(vita_pack.verify(self.game, self.card), [])
        self.assertEqual(vita_pack.copy_tree(self.game, self.card)[0], 0)

    def test_changed_and_damaged_files(self):
        vita_pack.copy_tree(self.game, self.card)
        write(self.game, 'ROM/0/1.DAT', TEXT + b'more')
        self.assertEqual(vita_pack.copy_tree(self.game, self.card)[0], 1)
        out = self.card / 'ROM2/3/4.dat'
        st = out.stat()
        data = bytearray(out.read_bytes())
        data[-5] ^= 0x40
        out.write_bytes(data)
        os.utime(out, (st.st_atime, st.st_mtime))
        self.assertEqual(vita_pack.verify(self.game, self.card),
                         [Path('ROM2/3/4.dat')])

    def test_plain_copy_is_compressed_later(self):
        for p in self.game.rglob('*'):
            if p.is_file():
                rel = p.relative_to(self.game)
                write(self.card, rel, p.read_bytes())
                st = p.stat()
                os.utime(self.card / rel, (st.st_atime, st.st_mtime))
        n, _, _ = vita_pack.copy_tree(self.game, self.card)
        self.assertEqual(n, 3)
        self.assertTrue(self.packed('ROM/0/1.DAT'))
        self.assertEqual(vita_pack.verify(self.game, self.card), [])
        self.assertEqual(vita_pack.copy_tree(self.game, self.card)[0], 0)


class RuntimeTest(unittest.TestCase):
    """The runtime reads what the tool writes."""

    def test_runtime_reads_the_copies(self):
        cc = shutil.which('cc') or shutil.which('clang')
        if not cc:
            self.skipTest('no C compiler')
        words = [RNG.randbytes(RNG.randrange(1, 40)) for _ in range(300)]
        text = b''.join(RNG.choice(words) for _ in range(40000))
        runs = b''.join(bytes([RNG.randrange(4)]) * RNG.randrange(1, 600)
                        for _ in range(3000))
        cases = {
            'empty': b'',
            'one': b'x',
            'zeros': bytes(300000),
            'text': text,
            'block': text[:vita_pack.BLOCK],
            'two_blocks': text[:2 * vita_pack.BLOCK],
            'noise': NOISE,
            'mixed': text[:100000] + NOISE[:70000] + bytes(90000) + b'end',
            'runs': runs,
        }
        with tempfile.TemporaryDirectory() as tmp:
            exe = os.path.join(tmp, 'zfile_test')
            subprocess.check_call([
                cc, '-O2', '-D_GNU_SOURCE', '-I', str(ROOT / 'runtime'),
                '-I', str(ROOT / 'runtime/portable'), '-o', exe,
                str(ROOT / 'tests/runtime/zfile_test.c'),
                str(ROOT / 'runtime/portable/plat_posix.c'), '-lpthread'])
            args = []
            for name, data in cases.items():
                write(tmp, name, data)
                write(tmp, name + '.dat', vita_pack.pack(data) or data)
                args += [os.path.join(tmp, name),
                         os.path.join(tmp, name + '.dat')]
            damaged = bytearray(vita_pack.pack(text))
            for at in range(len(damaged) // 2, len(damaged) // 2 + 64):
                damaged[at] ^= 0x5a
            write(tmp, 'damaged.dat', damaged)
            subprocess.check_call(
                [exe] + args + [os.path.join(tmp, 'damaged.dat')])


if __name__ == '__main__':
    unittest.main()
