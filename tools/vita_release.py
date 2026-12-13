#!/usr/bin/env python3
"""Packs the PS Vita release folder as a zip.

  python tools/vita_release.py [--vpk <xi-on-anything.vpk>] [--out <folder>]

The zip holds install-vita.bat, its script, the two settings files and
the install steps (docs/platforms/vita.md as README.md).

--vpk adds your own build of the app. That zip holds the game's
translated code: keep it to yourself.
"""

import argparse
import zipfile
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
VERSION = '0.1'
NAME = f'xi-on-vita-{VERSION}'

# Path in the repository, name in the zip.
FILES = [
    ('platforms/vita/install-vita.bat', 'install-vita.bat'),
    ('platforms/vita/install-vita.ps1', 'install-vita.ps1'),
    ('platforms/vita/vita.reg', 'vita.reg'),
    ('assets/ffxi.reg', 'ffxi.reg'),
    ('docs/platforms/vita.md', 'README.md'),
]
DOCS = 'https://github.com/TamrielWanderer/xi-on-vita/blob/main/'


def readme(text):
    """The guide with its links to the repository made absolute."""
    return (text.replace('](../../', f']({DOCS}')
            .replace('](vita-dev.md', f']({DOCS}docs/platforms/vita-dev.md')
            .replace('](README.md', f']({DOCS}docs/platforms/README.md'))


def main():
    p = argparse.ArgumentParser(
        description=__doc__, formatter_class=argparse.RawTextHelpFormatter)
    p.add_argument('--vpk', help='your build of the app, to add to the zip')
    p.add_argument('--out', default=str(ROOT / 'build/vita'))
    a = p.parse_args()
    out = Path(a.out)
    out.mkdir(parents=True, exist_ok=True)
    name = NAME + ('-private' if a.vpk else '')
    path = out / (name + '.zip')
    with zipfile.ZipFile(path, 'w', zipfile.ZIP_DEFLATED) as z:
        for src, dst in FILES:
            data = (ROOT / src).read_bytes()
            if dst == 'README.md':
                data = readme(data.decode('utf-8')).encode('utf-8')
            z.writestr(f'{NAME}/{dst}', data)
        if a.vpk:
            z.write(a.vpk, f'{NAME}/xi-on-anything.vpk')
    print('wrote', path)
    if a.vpk:
        print('It holds your build of the game. Do not share it.')


if __name__ == '__main__':
    main()
