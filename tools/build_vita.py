#!/usr/bin/env python3
"""Builds XI on Anything for the PS Vita (homebrew, VitaSDK).

  python tools/build_vita.py toolchain-check
        what the build needs from VitaSDK, found or missing
  python tools/build_vita.py probe
        the console probe (platforms/vita/tests/vita_probe.c) as
        build/vita/xi-probe.vpk: memory budgets, the guest window through
        kubridge, threads, files, the network, the shader compiler. No game
        code in it. XI_VITA_KUBRIDGE=0 builds it without kubridge.
  python tools/build_vita.py plat-test
        the platform layer's self-test
        (platforms/vita/tests/vita_plat_test.c) as build/vita/xi-plat-test.vpk
  python tools/build_vita.py window-test
        the blocks the guest window is built from
        (platforms/vita/tests/vita_window_test.c) as xi-window-test.vpk
  python tools/build_vita.py gen [--no-translate]
        translate the game and compile the translation for the Vita, then
        print its code size. Needs a prepared game (tools/prepare.py).
  python tools/build_vita.py host [--no-translate] [--copy <folder>]
        the game as build/vita/xi-on-anything.vpk. Needs the port's sources
        (docs/platforms/vita-dev.md lists them); says which are missing.
        XI_VITA_GFX=null links gfx_null.c, to bring the rest up first.
  python tools/build_vita.py host-check [--build <label>]
        compile the host with graphics off and no game code, for CI
  python tools/build_vita.py setup --dir <ux0 root> [--game "<FINAL FANTASY XI folder>"]
        [--compress] [--verify] [--server <name or IP>] [--arg ...]
        copy the game to <ux0 root>/data/xi-on-anything/SquareEnix (only
        files that changed), the settings files, and write run.args. <ux0 root> is the memory card mounted
        over USB (VitaShell, SELECT) or a folder to send later. --compress
        writes the DATs and sound compressed (vita_pack.py): about 8.5 GB
        in place of 15. --verify reads the copy back and compares it.
  python tools/build_vita.py deploy --ip <console IP> [file.vpk]
        send a .vpk to ux0:/ over VitaShell's FTP server (SELECT, port 1337).
        Install it from VitaShell.
  python tools/build_vita.py logs --ip <console IP>
        print the logs the apps left on the card (probe.log, host64.log)

Needs VitaSDK (vita_toolchain.py says where it looks). Outputs go to
build/vita (XI_VITA_BUILD_DIR). The game's code is never in this repository.
A .vpk with the game in it is built from your FFXiMain.dll on your machine
and is never shared (docs/platforms/README.md).
"""

import argparse
import concurrent.futures
import ftplib
import hashlib
import io
import json
import os
import shlex
import shutil
import subprocess
import sys
from pathlib import Path

import vita_pack
import vita_toolchain as tc
from vita_toolchain import OUT, ROOT

# On the memory card: run.args, the game, the logs.
APP_DIR = 'data/xi-on-anything'
TITLE = 'XI on Vita'
TITLE_ID = os.environ.get('XI_VITA_TITLE_ID', 'XIOA00001')
PROBE_ID = 'XIOA00002'
PLAT_TEST_ID = 'XIOA00003'
WINDOW_TEST_ID = 'XIOA00004'
FTP_PORT = 1337
# The Vita's own translation, apart from the other ports'.
GEN_ALL, GEN_FFXI = 'generated/vita-all', 'generated/vita-ffxi'

# Thumb-2 halves the translation's size. XI_VITA_ARM=1 builds ARM code.
ARCH = ['-march=armv7-a', '-mtune=cortex-a9', '-mfpu=neon', '-mfloat-abi=hard',
        '-marm' if os.environ.get('XI_VITA_ARM') == '1' else '-mthumb']
# VitaSDK's GCC 15.2 drops stores to a block it has just allocated when its
# points-to pass is on. The D3D worker's first batch came out all zeros.
NO_PTA = ['-fno-tree-pta']

# The Wii's translation cuts (recomp/wii_cuts.py): less work at each call,
# return and x87 result. XI_VITA_CUTS=0 translates without them.
CUTS = os.environ.get('XI_VITA_CUTS', '1') != '0'
CUT_SWITCHES = ('XI_RECOMP_FLAGS', 'XI_RECOMP_REGS', 'XI_RECOMP_X87',
                'XI_RECOMP_FRCW', 'XI_RECOMP_FTOL', 'XI_X87_SLOTS')

# Extended memory: 365 MiB of main memory instead of 256.
ATTRIBUTE2 = 12
# An unsafe homebrew's authority id, as vita.cmake's UNSAFE: the game reads
# ur0:data (the shader compiler) and uses kubridge.
AUTH_ID = os.environ.get('XI_VITA_AUTH_ID', '0x2808000000000000')

KUBRIDGE = os.environ.get('XI_VITA_KUBRIDGE', '1') != '0'

# The Sony modules a program links (their import stubs).
SCE_LIBS = [
    'SceLibKernel_stub', 'SceKernelThreadMgr_stub', 'SceSysmem_stub',
    'SceProcessmgr_stub', 'SceIofilemgr_stub', 'SceSysmodule_stub',
    'SceNet_stub', 'SceNetCtl_stub', 'SceCtrl_stub', 'SceTouch_stub',
    'SceDisplay_stub', 'ScePower_stub', 'SceRtc_stub', 'SceAppMgr_stub',
]
# The game's, beyond those.
HOST_SCE_LIBS = [
    'SceGxm_stub', 'SceAudio_stub', 'SceAppUtil_stub',
    'SceCommonDialog_stub', 'SceIme_stub', 'SceShaccCg_stub',
]
# The port's own sources, by milestone (docs/platforms/vita-dev.md).
PORT_SOURCES = [
    'platforms/vita/vita_main.c',
    'platforms/vita/plat_vita.c',
    'platforms/vita/emutls_vita.c',
    'platforms/vita/tls_vita.c',
    'platforms/vita/vita_ime.c',
]
GXM_SOURCES = [
    'runtime/portable/gfx/gfx_gxm.c',
    'runtime/portable/gfx/gfx_cg.c',
]


def flags():
    return ARCH + NO_PTA + [
        '-O2',
        '-g',
        '-ffunction-sections',
        '-fno-strict-aliasing',
        # sqrt and friends inline, as the desktop builds have them.
        '-fno-math-errno',
        '-D__vita__',
        '-DRT_GUEST_WINDOW',
        '-DFFXI_VITA',
        '-I' + str(ROOT / 'runtime'),
        '-I' + str(ROOT / 'runtime/portable'),
        '-I' + str(ROOT / 'generated'),
        '-I' + str(ROOT / 'third_party/stb'),
        '-I' + str(ROOT / 'platforms/vita'),
    ] + (['-DXI_WII_TRANSLATION'] if CUTS else [])


def run(args, **kw):
    args = [str(a) for a in args]
    line = ' '.join(args)
    print('> ' + (line if len(line) < 200 else line[:200] + ' ...'),
          flush=True)
    kw.setdefault('cwd', ROOT)
    subprocess.run(args, check=True, env=tc.env(), **kw)


def compile_one(job):
    src, obj, extra = job
    s = ROOT / src
    obj.parent.mkdir(parents=True, exist_ok=True)
    cxx = s.suffix == '.cpp'
    compiler = tc.tool('g++' if cxx else 'gcc')
    f = flags() + list(extra) + (['-std=gnu++17', '-fno-rtti'] if cxx
                                 else ['-std=gnu11'])
    key = hashlib.sha256(
        s.read_bytes() + json.dumps([compiler, f]).encode()).hexdigest()
    stamp, deps = obj.with_suffix('.stamp'), obj.with_suffix('.d')
    stale = (not stamp.exists() or stamp.read_text() != key
             or not obj.exists() or deps_newer(obj, deps))
    if stale:
        cmd = [compiler] + f + ['-MMD', '-MF', str(deps), '-c', str(s),
                                '-o', str(obj)]
        r = subprocess.run(cmd, cwd=ROOT, text=True, capture_output=True,
                           env=tc.env(), check=False)
        if r.returncode:
            return src, r.stdout + r.stderr
        stamp.write_text(key)
    return str(obj), None


def deps_newer(obj, deps):
    """Whether a file in the depfile is newer than the object."""
    try:
        made = obj.stat().st_mtime
        words = deps.read_text().replace('\\\n', ' ').split()
    except OSError:
        return True
    for w in words[1:]:
        try:
            if os.stat(ROOT / w).st_mtime > made:
                return True
        except OSError:
            return True
    return False


def compile_many(srcs, group, extra=(), workers=None):
    jobs = [(s, OUT / 'obj' / group / (s.replace('/', '_') + '.o'), extra)
            for s in srcs]
    print(f'{group}: {len(jobs)} files', flush=True)
    errors = []
    with concurrent.futures.ThreadPoolExecutor(
            max_workers=workers or os.cpu_count() or 4) as ex:
        for name, err in ex.map(compile_one, jobs):
            if err:
                errors.append((name, err))
    if errors:
        for name, err in errors:
            print(name + '\n' + err[-6000:], file=sys.stderr)
        raise SystemExit(1)
    return [j[1] for j in jobs]


def version():
    return json.loads((ROOT / 'runtime.json').read_text())['version']


def app_ver():
    """runtime.json's version as the SFO's NN.NN."""
    parts = (version().split('.') + ['0', '0'])[:3]
    return '%02d.%02d' % (int(parts[1]) % 100, int(parts[2]) % 100)


# --- packaging ---------------------------------------------------------
TEMPLATE_XML = '''<?xml version="1.0" encoding="utf-8"?>
<livearea style="a1" format-ver="01.00" content-rev="1">
  <livearea-background>
    <image>bg.png</image>
  </livearea-background>
  <gate>
    <startup-image>startup.png</startup-image>
  </gate>
</livearea>
'''


def livearea(name):
    """The LiveArea's files under build/vita/<name>-sce_sys.

    The Vita refuses a package whose images are not 8-bit paletted PNGs of
    the exact sizes, so they are made here from assets/icon.png. Returns
    [(file, its path in the package)].
    """
    try:
        from PIL import Image
    except ImportError as e:
        raise SystemExit('the package images need Pillow: '
                         'python3 -m pip install pillow') from e
    base = OUT / (name + '-sce_sys')
    (base / 'livearea/contents').mkdir(parents=True, exist_ok=True)
    icon = Image.open(ROOT / 'assets/icon.png').convert('RGBA')

    def card(size, scale):
        """The icon centred on black, as a paletted image."""
        im = Image.new('RGB', size, (0, 0, 0))
        side = int(min(size) * scale)
        small = icon.resize((side, side), Image.LANCZOS)
        im.paste(small, ((size[0] - side) // 2, (size[1] - side) // 2),
                 small)
        return im.quantize(256)

    out = [
        (base / 'icon0.png', 'sce_sys/icon0.png', card((128, 128), 1.0)),
        (base / 'livearea/contents/bg.png',
         'sce_sys/livearea/contents/bg.png', card((840, 500), 0.6)),
        (base / 'livearea/contents/startup.png',
         'sce_sys/livearea/contents/startup.png', card((280, 158), 0.9)),
    ]
    for path, _, im in out:
        im.save(path, optimize=True)
    xml = base / 'livearea/contents/template.xml'
    xml.write_text(TEMPLATE_XML)
    return [(p, d) for p, d, _ in out] + [
        (xml, 'sce_sys/livearea/contents/template.xml')]


def link_vpk(objs, name, libs, title, title_id, extra_files=()):
    """objs into build/vita/<name>.elf, then eboot.bin and <name>.vpk."""
    elf, velf = OUT / (name + '.elf'), OUT / (name + '.velf')
    eboot, sfo = OUT / (name + '.eboot.bin'), OUT / (name + '.sfo')
    vpk = OUT / (name + '.vpk')
    rsp = OUT / (name + '.rsp')
    rsp.write_text('\n'.join('"' + str(o).replace('\\', '/') + '"'
                             for o in objs) + '\n')

    def link(extra):
        # -q keeps the relocations vita-elf-create reads.
        run([tc.tool('g++'), '-g'] + ARCH
            + ['-Wl,-q', '-Wl,--gc-sections',
               '-Wl,-Map,' + str(OUT / (name + '.map')), '@' + str(rsp)]
            + extra
            + ['-Wl,--start-group'] + libs + ['-Wl,--end-group', '-o', elf])

    link([])
    try:
        run([tc.sdk_tool('vita-elf-create'), elf, velf])
    except subprocess.CalledProcessError:
        # vita-elf-create puts its module data after the code, before the
        # data's page. When the code ends too near that page there is no
        # room, so some padding moves the code's end.
        print('no room after the code for the module data: '
              'linking again with padding', flush=True)
        pad = OUT / (name + '.pad.S')
        pad.write_text('\t.section .text.xi_pad,"ax",%progbits\n'
                       '\t.global xi_pad\nxi_pad:\n\t.space 16384\n')
        pad_o = OUT / (name + '.pad.o')
        run([tc.tool('gcc')] + ARCH + ['-c', pad, '-o', pad_o])
        link([pad_o, '-Wl,--undefined=xi_pad'])
        run([tc.sdk_tool('vita-elf-create'), elf, velf])
    run([tc.sdk_tool('vita-make-fself'), '-c', '-a', AUTH_ID, velf, eboot])
    run([tc.sdk_tool('vita-mksfoex'), '-s', 'TITLE_ID=' + title_id,
         '-s', 'APP_VER=' + app_ver(), '-d', f'ATTRIBUTE2={ATTRIBUTE2}',
         title, sfo])
    cmd = [tc.sdk_tool('vita-pack-vpk'), '-s', sfo, '-b', eboot]
    for path, dest in list(livearea(name)) + list(extra_files):
        cmd += ['-a', f'{path}={dest}']
    run(cmd + [vpk])
    print('built', vpk, f'({vpk.stat().st_size / 1e6:.1f} MB)')
    return vpk


def sce(libs):
    return ['-l' + n for n in libs]


# --- targets -----------------------------------------------------------
CHECKS = [
    # (what, how to get it, files that show it)
    ('the compiler', 'install VitaSDK', ['bin/arm-vita-eabi-gcc']),
    ('the packaging tools', 'install VitaSDK',
     ['bin/vita-elf-create', 'bin/vita-make-fself', 'bin/vita-mksfoex',
      'bin/vita-pack-vpk']),
    ('kubridge (the guest window)',
     'vdpm install kubridge, or build github.com/bythos14/kubridge',
     ['arm-vita-eabi/lib/libkubridge_stub.a',
      'arm-vita-eabi/include/kubridge.h']),
    ('SceShaccCg (the shader compiler\'s stub)', 'part of VitaSDK',
     ['arm-vita-eabi/lib/libSceShaccCg_stub.a']),
    ('pthreads', 'part of VitaSDK', ['arm-vita-eabi/include/pthread.h']),
]


def toolchain_check(_a):
    tc.require()
    print('VitaSDK:', tc.SDK)
    r = subprocess.run([tc.tool('gcc'), '--version'], text=True,
                       capture_output=True, check=False)
    print(' ', r.stdout.splitlines()[0] if r.stdout else 'gcc does not run')
    missing = 0
    for what, how, files in CHECKS:
        gone = [f for f in files
                if not (tc.SDK / f).exists()
                and not (tc.SDK / (f + tc.EXE)).exists()]
        print(('  ok       ' if not gone else '  MISSING  ') + what
              + ('' if not gone else f': {", ".join(gone)} ({how})'))
        missing += bool(gone)
    try:
        import PIL  # noqa: F401  pylint: disable=unused-import
        print('  ok       Pillow (the package images)')
    except ImportError:
        print('  MISSING  Pillow: python3 -m pip install pillow')
        missing += 1
    if missing:
        raise SystemExit(f'{missing} missing')
    print('all found')


def probe(_a):
    """The console probe: build/vita/xi-probe.vpk. No game code in it."""
    tc.require()
    OUT.mkdir(parents=True, exist_ok=True)
    extra = [] if KUBRIDGE else ['-DXI_NO_KUBRIDGE']
    objs = compile_many(['platforms/vita/tests/vita_probe.c'], 'probe', extra)
    libs = (['-lkubridge_stub'] if KUBRIDGE else []) + sce(SCE_LIBS) + [
        '-lpthread', '-lm']
    return link_vpk(objs, 'xi-probe', libs, TITLE + ' probe', PROBE_ID)


PLAT_TEST = [
    'runtime/portable/plat_posix.c',
    'runtime/portable/gwin.c',
    'platforms/vita/plat_vita.c',
    'platforms/vita/emutls_vita.c',
    'platforms/vita/tests/vita_plat_test.c',
]


def plat_test(_a):
    """The platform layer's self-test: build/vita/xi-plat-test.vpk."""
    tc.require()
    OUT.mkdir(parents=True, exist_ok=True)
    objs = compile_many(PLAT_TEST, 'plat-test')
    libs = ['-lkubridge_stub'] + sce(SCE_LIBS) + ['-lpthread', '-lm']
    return link_vpk(objs, 'xi-plat-test', libs, TITLE + ' platform test',
                    PLAT_TEST_ID)


def window_test(_a):
    """The guest window's memory blocks: xi-window-test.vpk."""
    tc.require()
    OUT.mkdir(parents=True, exist_ok=True)
    objs = compile_many(['platforms/vita/tests/vita_window_test.c'],
                        'window-test')
    libs = ['-lkubridge_stub'] + sce(SCE_LIBS) + ['-lm']
    return link_vpk(objs, 'xi-window-test', libs, TITLE + ' window test',
                    WINDOW_TEST_ID)


def desktop_tools():
    """build.py, build_posix.py and thirdparty.py with VitaSDK's compilers.

    thirdparty.py reads its compilers when it is imported, so the
    environment is set first.
    """
    os.environ['XI_CC'] = Path(tc.tool('gcc')).as_posix()
    os.environ['XI_CXX'] = Path(tc.tool('g++')).as_posix()
    os.environ['XI_AR'] = Path(tc.tool('ar')).as_posix()
    os.environ['XI_TP_DIR'] = str(OUT / 'third_party')
    os.environ['XI_TP_CFLAGS'] = ' '.join(
        # thirdparty.py adds -fPIE on Linux. vita-elf-create rejects the
        # relocations that makes.
        ARCH + NO_PTA + ['-ffunction-sections', '-fno-PIE']
        + [shlex.quote(f) for f in MBEDTLS_CONFIG])
    import build
    import build_posix
    import thirdparty
    return build, build_posix, thirdparty


MBEDTLS_CONFIG = [
    '-I' + (ROOT / 'platforms' / 'vita').as_posix(),
    '-DTF_PSA_CRYPTO_USER_CONFIG_FILE=<mbedtls_config.h>',
    '-DMBEDTLS_USER_CONFIG_FILE=<mbedtls_config.h>',
]


def fast_paths():
    """Turns on the native replacements for the game's hottest functions.

    Posing, matrix math, _ftol, lighting and the menus, as the Linux build
    has them, and the PS2 client's limits (host/ps2vita.inc).
    """
    os.environ.setdefault('XI_TRANSLATE_PORTABLE_WII', '1')
    os.environ.setdefault('XI_TRANSLATE_PORTABLE_PS2', '1')
    os.environ.setdefault('XI_RECOMP_X87CMP', '1')
    if CUTS:
        for name in CUT_SWITCHES:
            os.environ.setdefault(name, '1')


def check_cuts():
    """Stops when the translation on disk is not the kind this build wants."""
    table = ROOT / GEN_ALL / 'table.c'
    text = table.read_text(encoding='utf-8') if table.exists() else ''
    if ('rt_rdata_check' in text) != CUTS:
        how = 'without' if CUTS else 'with'
        raise SystemExit(
            f'the translation on disk was made {how} the cuts '
            '(XI_VITA_CUTS): run again without --no-translate')


def check_wraps(build):
    """Stops when the translation on disk lacks a wrap build.h will name."""
    funcs = ROOT / GEN_ALL / 'funcs.h'
    text = funcs.read_text(encoding='utf-8') if funcs.exists() else ''
    missing = [k for k in build.section('wraps')
               if f'rt_wrap_{k};' not in text]
    missing += [k for k in build.section('hooks')
                if f'rt_hook_{k};' not in text]
    if missing:
        raise SystemExit(
            'the translation on disk is older than this build script '
            f'({len(missing)} wraps or hooks missing, such as {missing[0]}): '
            'run again without --no-translate')


def translation(a, build, bp):
    """Translates (unless --no-translate) and compiles the game's code."""
    if build.BUILD is None:
        raise SystemExit('prepare the game first: python tools/prepare.py '
                         '--game "<FINAL FANTASY XI folder>"')
    print(f'game build {build.BUILD["build"]}', flush=True)
    fast_paths()
    if a.no_translate:
        check_wraps(build)
        check_cuts()
    if not a.no_translate:
        os.environ.setdefault('XI_TRANSLATE_FAST', '1')
        build.write_build_h()
        build.recomp(GEN_ALL, ['--all'])
        bp.run([sys.executable, 'recomp/recomp.py', '--meta',
                build.FFXI_META, '--image', bp.GEN_FFXI_IMAGE, '--retail',
                build.FFXI_RETAIL, '--module', 'ffxi', '--out', GEN_FFXI,
                '--all'])
    build.write_build_h()
    gen_all = bp.generated(GEN_ALL.split('/')[1])
    gen_ffxi = bp.generated(GEN_FFXI.split('/')[1])
    # GCC at -O2 takes gigabytes for one generated file.
    jobs = int(os.environ.get('XI_VITA_JOBS', '6'))
    # RT_FAST_INDIRECT: the game's virtual calls look up their target
    # inline (guest.h), as on the desktop.
    warn = ['-w', '-DRT_LOCAL_BASE', '-DRT_FAST_INDIRECT']
    # 1: each function names itself for the sampler (FFXI_VITA_SAMPLE).
    # 2 also notes each function's caller. Both slow the game.
    fnprof = os.environ.get('XI_VITA_FNPROF', '0')
    if fnprof in ('1', '2'):
        warn.append('-DRT_FN_PROFILE')
    if fnprof == '2':
        warn.append('-DRT_FN_CALLERS')
    objs = compile_many(gen_all, 'all', ['-I' + str(ROOT / GEN_ALL)] + warn,
                        jobs)
    objs += compile_many(gen_ffxi, 'ffxi',
                         ['-I' + str(ROOT / GEN_FFXI)] + warn, jobs)
    return objs


def code_size(objs):
    """The objects' .text and data in bytes, by `size`."""
    text = data = 0
    for i in range(0, len(objs), 200):
        r = subprocess.run([tc.tool('size')] + [str(o) for o in
                                                 objs[i:i + 200]],
                           text=True, capture_output=True, check=True)
        for line in r.stdout.splitlines()[1:]:
            w = line.split()
            text += int(w[0])
            data += int(w[1]) + int(w[2])
    return text, data


def gen(a):
    """The translation alone, compiled for the Vita, and its size."""
    tc.require()
    OUT.mkdir(parents=True, exist_ok=True)
    build, bp, _ = desktop_tools()
    objs = translation(a, build, bp)
    text, data = code_size(objs)
    print(f'translation: {len(objs)} objects, code {text / 1e6:.1f} MB, '
          f'data {data / 1e6:.1f} MB')
    return objs


def sdl_libs():
    """VitaSDK's SDL3 and the libraries its sdl3.pc names."""
    pc = tc.SDK / 'arm-vita-eabi/lib/pkgconfig/sdl3.pc'
    libs = ['-lSDL3']
    if pc.exists():
        for line in pc.read_text().splitlines():
            if line.startswith(('Libs:', 'Libs.private:')):
                libs += [w for w in line.split(':', 1)[1].split()
                         if w.startswith('-l') and w not in libs]
    return libs


def host_objects(bp, thirdparty, gfx, null_gfx):
    """Compiles the host and the port's own sources. SDL3 is VitaSDK's."""
    thirdparty.build('mbedtls')
    tls = thirdparty.flags('mbedtls') + MBEDTLS_CONFIG
    hosts = [s for s in bp.HOST_SOURCES
             if s not in bp.GFX_SOURCES and s != 'host/discord.c']
    ours = (bp.PORTABLE + hosts + gfx + PORT_SOURCES[1:]
            + ['host/addons_none.c', 'host/gxworld.c',
               'runtime/portable/gfx/gfx_queue.c'])
    queue = ['-DGFX_QUEUE'] + ([] if null_gfx else ['-DGFX_GXM'])
    objs = compile_many(ours, 'host', tls + queue + ['-Dmain=xi_host_main'])
    return objs + compile_many(PORT_SOURCES[:1], 'entry')


def defined(objs, name):
    """The global symbols the objects whose path has name define."""
    out = set()
    for o in objs:
        if name not in str(o):
            continue
        r = subprocess.run([tc.tool('nm'), '-g', '--defined-only', str(o)],
                           text=True, capture_output=True, check=True)
        out |= {line.split()[-1] for line in r.stdout.splitlines() if line}
    return out


def host_check(a):
    """Compiles the host for the Vita with graphics off and no game code.

    For CI. build.h is written from recomp/meta/builds.json for the build
    named, or the newest, so no game file is read.
    """
    tc.require()
    OUT.mkdir(parents=True, exist_ok=True)
    chosen = ROOT / 'generated' / 'build.json'
    if not chosen.exists():
        sys.path.insert(0, str(ROOT / 'tools'))
        import buildinfo
        label = a.build or sorted(buildinfo.known())[-1]
        chosen.parent.mkdir(exist_ok=True)
        chosen.write_text(json.dumps({'build': label, 'game': ''}))
        print('build.h for game build', label)
    build, bp, thirdparty = desktop_tools()
    os.environ.setdefault('XI_TRANSLATE_PORTABLE_WII', '1')
    os.environ.setdefault('XI_TRANSLATE_PORTABLE_PS2', '1')
    build.write_build_h()
    objs = host_objects(bp, thirdparty, ['runtime/portable/gfx/gfx_null.c'],
                        True)
    gxm = compile_many(GXM_SOURCES + ['runtime/portable/gfx/gfx_queue.c'],
                       'gxm-check', ['-DGFX_QUEUE', '-DGFX_GXM'])
    missing = defined(objs[:-1], 'gfx_null.c') - defined(gxm, '')
    if missing:
        raise SystemExit('gfx_gxm.c lacks what gfx_null.c defines: '
                         + ' '.join(sorted(missing)))
    objs += gxm
    print(f'host-check: {len(objs)} objects compiled')
    print('SDL libraries:', ' '.join(sdl_libs()))


def host(a):
    """The game: build/vita/xi-on-anything.vpk."""
    tc.require()
    null_gfx = os.environ.get('XI_VITA_GFX') == 'null'
    gfx = (['runtime/portable/gfx/gfx_null.c'] if null_gfx else GXM_SOURCES)
    need = PORT_SOURCES + gfx + ['platforms/vita/mbedtls_config.h']
    gone = [s for s in need if not (ROOT / s).exists()]
    if gone:
        raise SystemExit('the port is not written yet. Missing:\n  '
                         + '\n  '.join(gone)
                         + '\n(docs/platforms/vita-dev.md, Milestones)')
    OUT.mkdir(parents=True, exist_ok=True)
    build, bp, thirdparty = desktop_tools()
    # build.h before the host is compiled: it reads the wraps from it.
    fast_paths()
    if build.BUILD is not None:
        build.write_build_h()
    objs = host_objects(bp, thirdparty, gfx, null_gfx)
    objs += translation(a, build, bp)
    libs = ([thirdparty.archive('mbedtls')]
            + (['-lkubridge_stub'] if KUBRIDGE else [])
            + sdl_libs()
            + sce(SCE_LIBS + HOST_SCE_LIBS) + ['-lpthread', '-lm'])
    vpk = link_vpk(objs, 'xi-on-anything', libs, TITLE, TITLE_ID)
    import buildinfo
    buildinfo.stamp(str(OUT / 'runtime.json'))
    if a.copy:
        dest = Path(a.copy) / vpk.name
        shutil.copyfile(vpk, dest)
        print('copied to', dest)
    return vpk


# --- the memory card ---------------------------------------------------
def run_args(a):
    lines = []
    if a.server:
        lines += ['--server', a.server]
    for extra in a.arg or []:
        lines += shlex.split(extra)
    return lines


def setup(a):
    root = Path(a.dir)
    if not root.is_dir():
        raise SystemExit(f'{root}: not a folder (the card is not mounted?)')
    app = root / APP_DIR
    app.mkdir(parents=True, exist_ok=True)
    if a.game:
        game = Path(a.game)
        if not (game / 'FFXiMain.dll').exists():
            raise SystemExit(f'{game}: no FFXiMain.dll in it')
        # The layout the game expects: SquareEnix/FINAL FANTASY XI, with
        # the viewer's folder beside it. build_switch.py's copy skips
        # files whose size and time match.
        import build_switch
        viewer = game.parent / 'PlayOnlineViewer'
        for folder in [game] + ([viewer] if viewer.is_dir() else []):
            dest = app / 'SquareEnix' / folder.name
            print('copying', folder, 'to', dest, flush=True)
            if a.compress and folder == game:
                n, size, written = vita_pack.copy_tree(folder, dest)
                print(f'  {n} files copied ({size / 1e9:.2f} GB as '
                      f'{written / 1e9:.2f} GB)')
            else:
                n, size = build_switch.copy_tree(folder, dest)
                print(f'  {n} files copied ({size / 1e9:.2f} GB)')
            bad = vita_pack.verify(folder, dest) if a.verify else []
            for rel in bad:
                (dest / rel).unlink(missing_ok=True)
            if bad:
                raise SystemExit(f'{dest}: {len(bad)} damaged files '
                                 'deleted. Run setup again to write them.')
    shutil.copyfile(ROOT / 'assets' / 'ffxi.reg', app / 'ffxi.reg')
    shutil.copyfile(ROOT / 'platforms/vita/vita.reg', app / 'vita.reg')
    new = run_args(a)
    args = app / 'run.args'
    if new or not args.exists():
        old = args.read_text().splitlines() if args.exists() else []
        import build_switch
        args.write_text('\n'.join(build_switch.merge_args(old, new)) + '\n')
        print('wrote', args)


def ftp(ip):
    f = ftplib.FTP()
    f.connect(ip, FTP_PORT, timeout=20)
    f.login()
    return f


def deploy(a):
    vpk = Path(a.file) if a.file else OUT / 'xi-on-anything.vpk'
    if not vpk.exists():
        raise SystemExit(f'{vpk}: not built')
    with ftp(a.ip) as f, open(vpk, 'rb') as src:
        f.storbinary('STOR ux0:/' + vpk.name, src, blocksize=1 << 16)
    print(f'sent {vpk.name} to ux0:/ (install it from VitaShell)')


def logs(a):
    with ftp(a.ip) as f:
        for name in ('probe.log', 'host64.log'):
            buf = io.BytesIO()
            try:
                f.retrbinary(f'RETR ux0:/{APP_DIR}/{name}', buf.write)
            except ftplib.error_perm:
                continue
            print(f'--- {name} ---')
            print(buf.getvalue().decode('utf-8', 'replace'))


def main():
    p = argparse.ArgumentParser(
        description=__doc__, formatter_class=argparse.RawTextHelpFormatter)
    sub = p.add_subparsers(dest='cmd', required=True)
    sub.add_parser('toolchain-check').set_defaults(fn=toolchain_check)
    sub.add_parser('probe').set_defaults(fn=probe)
    sub.add_parser('plat-test').set_defaults(fn=plat_test)
    sub.add_parser('window-test').set_defaults(fn=window_test)
    for name, fn in (('gen', gen), ('host', host)):
        s = sub.add_parser(name)
        s.add_argument('--no-translate', action='store_true')
        if name == 'host':
            s.add_argument('--copy', help='a folder to copy the .vpk to')
        s.set_defaults(fn=fn)
    s = sub.add_parser('host-check')
    s.add_argument('--build')
    s.set_defaults(fn=host_check)
    s = sub.add_parser('setup')
    s.add_argument('--dir', required=True)
    s.add_argument('--game')
    s.add_argument('--compress', action='store_true')
    s.add_argument('--verify', action='store_true')
    s.add_argument('--server')
    s.add_argument('--arg', action='append')
    s.set_defaults(fn=setup)
    s = sub.add_parser('deploy')
    s.add_argument('--ip', required=True)
    s.add_argument('file', nargs='?')
    s.set_defaults(fn=deploy)
    s = sub.add_parser('logs')
    s.add_argument('--ip', required=True)
    s.set_defaults(fn=logs)
    a = p.parse_args()
    a.fn(a)


if __name__ == '__main__':
    main()
