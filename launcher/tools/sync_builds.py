"""Refresh resources/host64-builds.json from an xi-on-anything checkout's meta/builds.json.

    python tools/sync_builds.py [../ffxi-pc/xi-on-anything]

The launcher embeds that table: which FFXiMain.dll builds host64 can run, and the version each one
is, so it knows what an install holds and whether an update left it playable.
"""
import json
import os
import sys

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))


def main():
    recomp = sys.argv[1] if len(sys.argv) > 1 else os.path.join(os.path.dirname(ROOT), 'ffxi-pc', 'xi-on-anything')
    meta = os.path.join(recomp, 'recomp', 'meta')
    if not os.path.isdir(meta):
        meta = os.path.join(recomp, 'meta')
    with open(os.path.join(meta, 'builds.json')) as f:
        builds = json.load(f)['builds']
    out = {
        'comment': 'FFXiMain.dll builds host64 can run, by SHA-256: a copy of xi-on-anything/meta/builds.json, '
                   'refreshed by tools/sync_builds.py. The version is also how the launcher knows what is installed.',
        'builds': [{'sha256': b['FFXiMain.dll']['sha256'], 'version': b['version'], 'date': date}
                   for date, b in sorted(builds.items())],
    }
    path = os.path.join(ROOT, 'resources', 'host64-builds.json')
    with open(path, 'w', newline='\n') as f:
        f.write(json.dumps(out, indent=2) + '\n')
    print('%d builds -> %s' % (len(out['builds']), path))


if __name__ == '__main__':
    main()
