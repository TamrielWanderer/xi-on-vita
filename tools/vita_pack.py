#!/usr/bin/env python3
"""Compresses the game's DATs and sound for a PS Vita memory card.

`build_vita.py setup --compress` copies the ROM and sound folders through
this. Each file is cut into 64 KB blocks and each block is deflated on its
own, with a checksum (runtime/portable/zfile.h reads them back). Nothing
is lost. A file that does not shrink is copied as it is.

  python tools/vita_pack.py pack <game folder> <folder to write>
        the whole game, compressed where it helps
  python tools/vita_pack.py verify <game folder> <written folder>
        read every written file back and compare it with the game's
"""

import argparse
import concurrent.futures
import os
import re
import shutil
import struct
import sys
import time
import zlib
from pathlib import Path

MAGIC = b'XIZFILE1'
BLOCK = 1 << 16
HEAD = 16

# A file is written compressed only if that saves this share of it.
WORTH = 0.97

PACKED_FOLDER = re.compile(r'(rom|sound)\d*', re.IGNORECASE)
PACKED_TYPE = ('.dat', '.bgw', '.spw')


def packs(rel):
    """Whether a file of the game, by its path in it, may be compressed.

    Only what the game reads through its file tables and sound loader. It
    writes none of these.
    """
    parts = Path(rel).parts
    return (len(parts) > 1 and PACKED_FOLDER.fullmatch(parts[0]) is not None
            and parts[-1].lower().endswith(PACKED_TYPE))


def pack(data):
    """The compressed file for data, or None if it is not worth it."""
    if len(data) > 0xffffffff:
        return None
    blocks = []
    for at in range(0, len(data), BLOCK):
        raw = data[at:at + BLOCK]
        z = zlib.compressobj(9, zlib.DEFLATED, -15)
        small = z.compress(raw) + z.flush()
        blocks.append(small if len(small) < len(raw) else raw)
    sums = [zlib.adler32(data[at:at + BLOCK])
            for at in range(0, len(data), BLOCK)]
    end = HEAD + 8 * len(blocks)
    ends = []
    for b in blocks:
        end += len(b)
        ends.append(end)
    if end > len(data) * WORTH:
        return None
    return b''.join([MAGIC, struct.pack('<II', len(data), BLOCK),
                     struct.pack(f'<{len(ends)}I', *ends),
                     struct.pack(f'<{len(sums)}I', *sums)] + blocks)


def unpack(data):
    """The original of a file pack() made. Other data comes back as is.

    Raises ValueError if a block is damaged.
    """
    if data[:8] != MAGIC:
        return data
    size, block = struct.unpack_from('<II', data, 8)
    count = -(-size // block)
    ends = struct.unpack_from(f'<{count}I', data, HEAD)
    sums = struct.unpack_from(f'<{count}I', data, HEAD + 4 * count)
    out = []
    start = HEAD + 8 * count
    for i, end in enumerate(ends):
        want = min(block, size - i * block)
        raw = data[start:end]
        if len(raw) != want:
            raw = zlib.decompress(raw, -15)
        if zlib.adler32(raw) != sums[i]:
            raise ValueError(f'block {i} is damaged')
        out.append(raw)
        start = end
    return b''.join(out)


def state(src_stat, out):
    """What out is to a source file: 'packed', 'plain' or None.

    None if it is missing or not that file's copy. FAT keeps times to 2
    seconds.
    """
    try:
        st = out.stat()
        with open(out, 'rb') as f:
            head = f.read(HEAD)
    except FileNotFoundError:
        return None
    packed = head[:8] == MAGIC
    size = struct.unpack_from('<I', head, 8)[0] if packed else st.st_size
    if abs(st.st_mtime - src_stat.st_mtime) >= 2 or size != src_stat.st_size:
        return None
    return 'packed' if packed else 'plain'


def copy_one(job):
    """Writes one file. Returns (files written, its size, the size written).

    have_plain: out is a plain copy already, from an earlier run. It is
    written again only if it shrinks.
    """
    src, out, st, may_pack, have_plain = job
    packed = pack(src.read_bytes()) if may_pack else None
    if packed is None and have_plain:
        return 0, 0, 0
    if packed is None:
        shutil.copyfile(src, out)
    else:
        out.write_bytes(packed)
    os.utime(out, (st.st_atime, st.st_mtime))
    return 1, st.st_size, st.st_size if packed is None else len(packed)


def copy_tree(src, dst, workers=None):
    """Copies src into dst, compressing what packs() allows.

    Only files that are missing, whose source changed, or that an earlier
    run copied plain are written, so a copy that stopped can be run again.
    Returns (files written, their size, the size written).
    """
    files = [p for p in src.rglob('*') if p.is_file()]
    todo = []
    made = set()
    for p in files:
        rel = p.relative_to(src)
        out = dst / rel
        st = p.stat()
        have = state(st, out)
        if have == 'packed' or (have and not packs(rel)):
            continue
        if out.parent not in made:
            out.parent.mkdir(parents=True, exist_ok=True)
            made.add(out.parent)
        todo.append((p, out, st, packs(rel), have == 'plain'))
    print(f'  {len(files)} files, {len(todo)} to look at', flush=True)
    workers = workers or min(8, os.cpu_count() or 4)
    n = size = written = 0
    t0 = time.time()
    with concurrent.futures.ThreadPoolExecutor(max_workers=workers) as ex:
        for seen, (wrote, full, small) in enumerate(
                ex.map(copy_one, todo), 1):
            n += wrote
            size += full
            written += small
            if seen % 2000 == 0:
                rate = size / 1e6 / max(time.time() - t0, 0.1)
                print(f'  {seen}/{len(todo)} files, {size / 1e9:.2f} GB as '
                      f'{written / 1e9:.2f} GB ({rate:.0f} MB/s)', flush=True)
    return n, size, written


def verify(src, dst):
    """Compares every file under dst with src's. Returns the bad paths."""
    bad = []
    n = 0
    for p in sorted(p for p in src.rglob('*') if p.is_file()):
        rel = p.relative_to(src)
        out = dst / rel
        try:
            same = unpack(out.read_bytes()) == p.read_bytes()
        except (OSError, ValueError, zlib.error, struct.error):
            same = False
        if not same:
            bad.append(rel)
            print('differs:', rel, flush=True)
        n += 1
        if n % 5000 == 0:
            print(f'  {n} files checked', flush=True)
    print(f'{n} files checked, {len(bad)} differ')
    return bad


def main():
    p = argparse.ArgumentParser(
        description=__doc__, formatter_class=argparse.RawTextHelpFormatter)
    p.add_argument('cmd', choices=('pack', 'verify'))
    p.add_argument('game', help='the FINAL FANTASY XI folder')
    p.add_argument('out', help='the folder on the card, or one to send')
    a = p.parse_args()
    game, out = Path(a.game), Path(a.out)
    if not game.is_dir():
        sys.exit(f'{game}: not a folder')
    if a.cmd == 'verify':
        sys.exit(1 if verify(game, out) else 0)
    n, size, written = copy_tree(game, out)
    print(f'{n} files written: {size / 1e9:.2f} GB as {written / 1e9:.2f} GB')


if __name__ == '__main__':
    main()
