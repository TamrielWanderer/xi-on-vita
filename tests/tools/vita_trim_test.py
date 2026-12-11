"""Tests tools/vita_trim.py on a small made-up game folder.

  python3 tests/tools/vita_trim_test.py [-v]
"""
import os
import struct
import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, os.path.join(os.path.dirname(os.path.dirname(
    os.path.dirname(os.path.abspath(__file__)))), 'tools'))
import build_switch  # noqa: E402  pylint: disable=wrong-import-position
import vita_trim  # noqa: E402  pylint: disable=wrong-import-position

IDS = 64


def block(name, kind, units=1):
    """A resource block's 16-byte header."""
    return name + struct.pack('<I', kind | units << 7) + bytes(8)


MODEL = block(b'head', 1, 2) + bytes(16) + block(b'tex ', 0x20) + bytes(16)
MENU = block(b'menu', 1, 2) + bytes(16) + block(b'menu', 0x20) + bytes(16)
TEXT = b'd_msg' + bytes(59)


def write(root, rel, data=b'x'):
    path = Path(root, rel)
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_bytes(data)


def write_tables(root, rom, files):
    """files: {file id: (folder number, file number)}."""
    present = bytearray(IDS)
    where = bytearray(2 * IDS)
    for file_id, (folder, name) in files.items():
        present[file_id] = rom
        struct.pack_into('<H', where, 2 * file_id, folder << 7 | name)
    tail = '' if rom == 1 else str(rom)
    sub = '' if rom == 1 else f'ROM{rom}/'
    write(root, f'{sub}VTABLE{tail}.DAT', bytes(present))
    write(root, f'{sub}FTABLE{tail}.DAT', bytes(where))


class TrimTest(unittest.TestCase):
    """Ids 1 to 9 are old, 10 is ROM4's last and 20 is ROM5's first."""

    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        g = self.game = Path(self.tmp.name, 'FINAL FANTASY XI')
        write_tables(g, 1, {1: (0, 1), 2: (0, 2), 30: (1, 0), 31: (1, 1),
                            32: (1, 2)})
        write_tables(g, 4, {10: (0, 0)})
        write_tables(g, 5, {3: (0, 3), 20: (0, 0)})
        write(g, 'ROM/0/1.DAT', MODEL)
        write(g, 'ROM/0/2.dat', TEXT)  # installs mix the case
        write(g, 'ROM/0/9.DAT', MODEL)  # no table lists it
        write(g, 'ROM/1/0.DAT', MODEL)
        write(g, 'ROM/1/1.DAT', MENU)
        write(g, 'ROM/1/2.DAT', TEXT)
        write(g, 'ROM4/0/0.DAT', MODEL)
        write(g, 'ROM5/0/0.DAT', MODEL)
        write(g, 'sound/win/se/se000/se000001.spw')
        write(g, 'sound5/win/music/data/music100.bgw')
        write(g, 'ToolsUS/FINAL FANTASY XI Config.exe')
        write(g, 'FFXiMain.dll')

    def left_out(self, level):
        trim = vita_trim.Trim(self.game, level)
        out = {}
        for p in self.game.rglob('*'):
            if p.is_file():
                rel = p.relative_to(self.game)
                why = trim.reason(rel)
                if why:
                    out[rel.as_posix()] = why
        return out

    def test_none_keeps_everything(self):
        self.assertEqual(self.left_out('none'), {})

    def test_safe(self):
        self.assertEqual(self.left_out('safe'), {
            'ROM/0/9.DAT': 'not in the file tables',
            'ToolsUS/FINAL FANTASY XI Config.exe': 'Windows config tools',
        })

    def test_toau_keeps_the_later_tables(self):
        out = self.left_out('toau')
        self.assertEqual(out['ROM5/0/0.DAT'], 'later expansions')
        self.assertEqual(out['sound5/win/music/data/music100.bgw'],
                         'later expansions')
        self.assertEqual(len(out), 4)

    def test_deep_leaves_menus_and_text(self):
        self.assertEqual(vita_trim.Trim(self.game, 'toau-deep').later, 20)
        out = self.left_out('toau-deep')
        self.assertEqual(out['ROM/1/0.DAT'], 'later models and effects')
        self.assertEqual(len(out), 5)

    def test_copy_leaves_them_out(self):
        dst = Path(self.tmp.name, 'card')
        trim = vita_trim.Trim(self.game, 'toau')
        build_switch.copy_tree(self.game, dst, skip=trim.skips)
        self.assertTrue((dst / 'ROM5/VTABLE5.DAT').is_file())
        self.assertFalse((dst / 'ROM5/0/0.DAT').exists())
        self.assertFalse((dst / 'ROM/0/9.DAT').exists())
        self.assertTrue((dst / 'ROM/1/0.DAT').is_file())


if __name__ == '__main__':
    unittest.main()
