#!/usr/bin/env python3
"""Chooses which of the game's files go on a PS Vita memory card.

The whole game is about 15 GB. `build_vita.py setup --trim <level>` copies
less of it:

  none       everything (the default)
  safe       leaves out files the game never opens: DATs that no file
             table lists, and the Windows config tools
  toau       also leaves out ROM5 to ROM9 and sound5 to sound9 (Wings of
             the Goddess and later). Their file tables stay.
  toau-deep  also leaves out the models, animations and effects in ROM
             that were added after Treasures of Aht Urhgan. Untested.

The server must keep players out of what is left out (LandSandBoat:
RESTRICT_CONTENT and the ENABLE_ settings in settings/main.lua).

  python tools/vita_trim.py "<FINAL FANTASY XI folder>" --level toau
        what the level keeps and leaves out, by size
  python tools/vita_trim.py "<FINAL FANTASY XI folder>" --level toau
        --log host64.log
        the files the game failed to open that the level left out
"""

import argparse
import re
import struct
import sys
from pathlib import Path

LEVELS = ('none', 'safe', 'toau', 'toau-deep')

# The last ROM and sound folder Treasures of Aht Urhgan uses.
LAST_ROM = 4

TOOLS = ('tools', 'toolsus', 'toolseu')

# The kind of a resource DAT's first block of data: particle effects,
# their schedules, textures, skeletons, meshes and animations.
MODEL_KINDS = (0x05, 0x07, 0x20, 0x29, 0x2a, 0x2b)

OPEN_FAILED = re.compile(r'open failed \([^)]*\): (.*)')


def rom_number(name):
    """The number of a ROM or sound folder, or 0 if name is not one."""
    m = re.fullmatch(r'(?:rom|sound)(\d*)', name.lower())
    if not m:
        return 0
    return int(m.group(1) or 1)


def find(folder, name):
    """A child of folder by name, in any case, or None."""
    for p in folder.iterdir() if folder.is_dir() else ():
        if p.name.lower() == name.lower():
            return p
    return None


def read_tables(game):
    """The game's file tables.

    Each ROM folder has a VTABLE (a byte per file id, the ROM number if
    the file is there) and an FTABLE (its folder and file numbers).
    Returns {ROM number: {relative path in lower case: lowest file id}}.
    A ROM folder with no tables is not in it.
    """
    tables = {}
    for folder in [game] + [p for p in game.iterdir() if p.is_dir()]:
        n = 1 if folder == game else rom_number(folder.name)
        if n == 0 or (n == 1 and folder != game):
            continue
        tail = '' if n == 1 else str(n)
        vtable = find(folder, f'VTABLE{tail}.DAT')
        ftable = find(folder, f'FTABLE{tail}.DAT')
        if not vtable or not ftable:
            continue
        present = vtable.read_bytes()
        where = ftable.read_bytes()
        paths = {}
        for file_id in range(min(len(present), len(where) // 2)):
            if not present[file_id]:
                continue
            w = struct.unpack_from('<H', where, 2 * file_id)[0]
            paths.setdefault(f'rom{tail}/{w >> 7}/{w & 127}.dat', file_id)
        tables[n] = paths
    return tables


def first_later_id(tables):
    """The first file id added after Treasures of Aht Urhgan.

    File ids were given out in order. ROM5's ids start again above the
    last of ROM4's. Returns None when either table is missing.
    """
    if LAST_ROM not in tables or LAST_ROM + 1 not in tables:
        return None
    last = max(tables[LAST_ROM].values())
    later = [i for i in tables[LAST_ROM + 1].values() if i > last]
    return min(later) if later else None


def is_model(head):
    """Whether a DAT starts like a model, an animation or an effect.

    head is the file's first 64 bytes.

    A resource DAT is a list of blocks, each with a 16-byte header: a
    name, then its kind in 7 bits and its size in 16-byte units. The
    first block only opens the file. Menus, text and data tables are
    laid out differently or start with another kind.
    """
    if len(head) < 8 or head[:4] == b'menu':
        return False
    word = struct.unpack_from('<I', head, 4)[0]
    if word & 0x7f != 1:
        return False
    second = ((word >> 7) & 0x7ffff) * 16
    if second < 16 or second + 8 > len(head):
        return False
    return head[second + 4] & 0x7f in MODEL_KINDS


class Trim:
    """Decides, file by file, what a level leaves out."""

    def __init__(self, game, level):
        if level not in LEVELS:
            raise ValueError(f'{level}: not a trim level')
        self.game = Path(game)
        self.level = LEVELS.index(level)
        self.tables = read_tables(self.game) if self.level else {}
        self.later = first_later_id(self.tables)

    def reason(self, rel):
        """Why the level leaves out a file, or None if it keeps it.

        rel is the file's path inside the game folder.
        """
        if not self.level:
            return None
        parts = [p.lower() for p in Path(rel).parts]
        top = parts[0]
        if len(parts) > 1 and top in TOOLS:
            return 'Windows config tools'
        n = rom_number(top)
        if n == 0 or len(parts) < 3:
            return None
        if self.level >= 2 and n > LAST_ROM:
            return 'later expansions'
        if not top.startswith('rom') or n not in self.tables:
            return None
        file_id = self.tables[n].get('/'.join(parts))
        if file_id is None:
            return 'not in the file tables'
        if (self.level >= 3 and n == 1 and self.later is not None and
                file_id >= self.later and is_model(self.head(rel))):
            return 'later models and effects'
        return None

    def head(self, rel):
        """A file's first 64 bytes."""
        with open(self.game / rel, 'rb') as f:
            return f.read(64)

    def skips(self, rel):
        """Whether the level leaves out a file. For copy_tree."""
        return self.reason(rel) is not None


def report(trim):
    """Prints what the level keeps and leaves out. Returns the paths out."""
    kept = [0, 0]
    out = {}
    paths = set()
    for p in trim.game.rglob('*'):
        if not p.is_file():
            continue
        rel = p.relative_to(trim.game)
        size = p.stat().st_size
        why = trim.reason(rel)
        if why is None:
            kept[0] += 1
            kept[1] += size
            continue
        paths.add(rel.as_posix().lower())
        n = out.setdefault(why, [0, 0])
        n[0] += 1
        n[1] += size
    print(f'kept: {kept[0]} files, {kept[1] / 1e9:.2f} GB')
    for why, (files, size) in sorted(out.items()):
        print(f'left out, {why}: {files} files, {size / 1e9:.2f} GB')
    return paths


def log_misses(log, paths):
    """Prints the left-out files that a console log says failed to open."""
    found = set()
    for line in Path(log).read_text(
            encoding='utf-8', errors='replace').splitlines():
        m = OPEN_FAILED.search(line)
        if not m:
            continue
        path = re.sub(r'[\\/]+', '/', m.group(1).strip()).lower()
        for rel in paths:
            if path.endswith('/' + rel):
                found.add(rel)
    for rel in sorted(found):
        print('the game wanted', rel)
    print(f'{len(found)} left-out files failed to open')


def main():
    p = argparse.ArgumentParser(
        description=__doc__, formatter_class=argparse.RawTextHelpFormatter)
    p.add_argument('game', help='the FINAL FANTASY XI folder')
    p.add_argument('--level', choices=LEVELS, default='toau')
    p.add_argument('--log', help='a host64.log from the console')
    a = p.parse_args()
    game = Path(a.game)
    if not game.is_dir():
        sys.exit(f'{game}: not a folder')
    paths = report(Trim(game, a.level))
    if a.log:
        log_misses(a.log, paths)


if __name__ == '__main__':
    main()
