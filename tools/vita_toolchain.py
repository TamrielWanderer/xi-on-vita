"""Paths shared by the PS Vita tools (build_vita.py).

VITASDK is VitaSDK's root, as its bootstrap script sets it
(https://vitasdk.org). Without it, /usr/local/vitasdk is tried.

XI_VITA_BUILD_DIR is the output (default build/vita).
"""

import os
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
EXE = '.exe' if sys.platform == 'win32' else ''
OUT = Path(os.environ.get('XI_VITA_BUILD_DIR',
                          str(ROOT / 'build/vita'))).resolve()
TRIPLE = 'arm-vita-eabi'


def vitasdk():
    """VitaSDK's root, or None."""
    candidates = [os.environ.get('VITASDK'), '/usr/local/vitasdk',
                  'C:/vitasdk']
    for c in candidates:
        if c and (Path(c) / 'bin' / (TRIPLE + '-gcc' + EXE)).exists():
            return Path(c).resolve()
    return None


SDK = vitasdk()
BIN = SDK / 'bin' if SDK else None
SYSROOT = SDK / TRIPLE if SDK else None


def env():
    """The environment for VitaSDK's tools."""
    e = dict(os.environ)
    if SDK:
        e['VITASDK'] = SDK.as_posix()
        e['PATH'] = str(BIN) + os.pathsep + e.get('PATH', '')
    return e


def tool(name):
    """A compiler tool: gcc, g++, ar, objcopy, size, nm."""
    return str(BIN / (TRIPLE + '-' + name + EXE))


def sdk_tool(name):
    """A packaging tool: vita-elf-create, vita-make-fself, ..."""
    return str(BIN / (name + EXE))


def has_lib(name):
    """Whether lib<name>.a is in the SDK."""
    return bool(SDK) and (SYSROOT / 'lib' / ('lib' + name + '.a')).exists()


def require():
    if not SDK:
        raise SystemExit(
            'VitaSDK not found: install it (https://vitasdk.org, or '
            'platforms/vita/toolchain/Dockerfile) and set VITASDK')
