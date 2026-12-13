"""Make the Windows toolchain archive the launcher downloads to build host64 (installer.rs).

  python tools/make_win_toolchain.py --llvm-mingw <unpacked llvm-mingw-*-ucrt-x86_64> --sdl3 <SDL3-<v> VC package>

A player's PC builds the client from their own game files (xi-on-anything's tools/build_mingw.py) with
what is in this archive, and nothing else installed:

  llvm-mingw/   clang and lld for x86_64 Windows (the other targets, lldb, clangd and the like left out)
  python/       the embeddable Python, with capstone and pefile (the recompiler's) in site-packages
  sdl3/         SDL3's VC development package: include/, lib/x64/ (lld links its import library)
  toolchain.json  what went in

All three may be redistributed (Apache 2.0 with LLVM exceptions, and the mingw-w64 and LLVM
runtime licences; the PSF licence; zlib). Writes build/win-toolchain/xi-win-toolchain-<id>.tar.gz and
its SHA-256: publish both, then set TOOLCHAIN in src-tauri/src/installer.rs to them.
"""
import argparse
import hashlib
import io
import json
import os
import shutil
import subprocess
import sys
import tarfile
import urllib.request
import zipfile

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
PYTHON = '3.13.16'
PY_TAG = '313'
PACKAGES = ['capstone==5.0.9', 'pefile==2024.8.26']
# llvm-mingw's other targets, and what only debugging or editing uses
DROP_TOP = ['aarch64-w64-mingw32', 'armv7-w64-mingw32', 'i686-w64-mingw32', 'python', 'share']
DROP_BIN_PREFIX = ('aarch64-', 'armv7-', 'i686-', 'arm64ec-', 'lldb', 'liblldb', 'libpython', 'clangd', 'clang-tidy',
                   'clang-format', 'clang-scan-deps', 'libclang_rt.asan', 'run-clang-tidy', 'git-clang-format',
                   'analyze-build', 'intercept-build', 'scan-build')
DROP_LIB = ['libear', 'libscanbuild']


def fetch(url):
    print('downloading', url)
    with urllib.request.urlopen(url) as r:
        return r.read()


def copy_llvm_mingw(src, dst):
    def ignore(d, names):
        rel = os.path.relpath(d, src)
        if rel == '.':
            return [n for n in names if n in DROP_TOP]
        if rel == 'bin':
            return [n for n in names if n.startswith(DROP_BIN_PREFIX)]
        if rel == 'lib':
            return [n for n in names if n in DROP_LIB]
        # compiler-rt for the other targets
        if os.path.basename(d) == 'windows' and 'clang' in rel:
            return [n for n in names if any(a in n for a in ('i386', 'i686', 'armv7', 'aarch64', 'arm64ec'))]
        return []
    shutil.copytree(src, dst, ignore=ignore)


def make_python(dst, cache):
    os.makedirs(dst)
    name = 'python-%s-embed-amd64.zip' % PYTHON
    path = os.path.join(cache, name)
    if not os.path.exists(path):
        with open(path, 'wb') as f:
            f.write(fetch('https://www.python.org/ftp/python/%s/%s' % (PYTHON, name)))
    zipfile.ZipFile(path).extractall(dst)
    site = os.path.join(dst, 'Lib', 'site-packages')
    os.makedirs(site)
    wheels = os.path.join(cache, 'wheels')
    subprocess.check_call([sys.executable, '-m', 'pip', 'download', '--quiet', '--only-binary=:all:', '--no-deps',
                           '--platform', 'win_amd64', '--python-version', PY_TAG, '--implementation', 'cp',
                           '-d', wheels] + PACKAGES)
    for w in sorted(os.listdir(wheels)):
        if w.endswith('.whl') and any(w.lower().startswith(p.split('==')[0] + '-') for p in PACKAGES):
            zipfile.ZipFile(os.path.join(wheels, w)).extractall(site)
    # the embeddable Python ignores PYTHONPATH and site-packages unless its ._pth names them
    pth = os.path.join(dst, 'python%s._pth' % PY_TAG)
    with open(pth) as f:
        lines = f.read().splitlines()
    lines = [l for l in lines if l.strip() != '#import site'] + ['Lib\\site-packages', 'import site']
    with open(pth, 'w') as f:
        f.write('\n'.join(lines) + '\n')


def copy_sdl3(src, dst):
    if not os.path.exists(os.path.join(src, 'include', 'SDL3', 'SDL.h')):
        raise SystemExit('no SDL3 VC development package at %s' % src)
    shutil.copytree(os.path.join(src, 'include'), os.path.join(dst, 'include'))
    os.makedirs(os.path.join(dst, 'lib'))
    shutil.copytree(os.path.join(src, 'lib', 'x64'), os.path.join(dst, 'lib', 'x64'))
    for f in os.listdir(src):
        if f.upper().startswith(('LICENSE', 'README')):
            shutil.copy(os.path.join(src, f), dst)


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument('--llvm-mingw', required=True)
    ap.add_argument('--sdl3', required=True)
    a = ap.parse_args()
    out = os.path.join(ROOT, 'build', 'win-toolchain')
    cache = os.path.join(out, 'cache')
    stage = os.path.join(out, 'stage')
    os.makedirs(cache, exist_ok=True)
    if os.path.exists(stage):
        shutil.rmtree(stage)
    os.makedirs(stage)
    llvm = os.path.basename(os.path.normpath(a.llvm_mingw))
    sdl = os.path.basename(os.path.normpath(a.sdl3))
    copy_llvm_mingw(a.llvm_mingw, os.path.join(stage, 'llvm-mingw'))
    make_python(os.path.join(stage, 'python'), cache)
    copy_sdl3(a.sdl3, os.path.join(stage, 'sdl3'))
    # the id names what went in, so a launcher that wants another toolchain downloads it
    ident = hashlib.sha256(('%s %s %s %s' % (llvm, PYTHON, ' '.join(PACKAGES), sdl)).encode()).hexdigest()[:12]
    with open(os.path.join(stage, 'toolchain.json'), 'w') as f:
        json.dump({'id': ident, 'llvm_mingw': llvm, 'python': PYTHON, 'packages': PACKAGES, 'sdl3': sdl}, f, indent=1)
    archive = os.path.join(out, 'xi-win-toolchain-%s.tar.gz' % ident)
    print('writing', archive)
    with tarfile.open(archive, 'w:gz', compresslevel=9) as t:
        for name in sorted(os.listdir(stage)):
            t.add(os.path.join(stage, name), arcname=name)
    h = hashlib.sha256()
    with open(archive, 'rb') as f:
        for chunk in iter(lambda: f.read(1 << 20), b''):
            h.update(chunk)
    print('%s  %s  (%d MB)' % (h.hexdigest(), os.path.basename(archive), os.path.getsize(archive) >> 20))


if __name__ == '__main__':
    main()
