"""Temporary: how GCC compiles the D3D worker's batch code, by flag."""
import re
import subprocess
import sys

sys.path.insert(0, 'tools')
import build_vita as bv  # pylint: disable=wrong-import-position
import vita_toolchain as tc  # pylint: disable=wrong-import-position

VARIANTS = [
    [], ['-fno-tree-pta'], ['-fno-tree-dse'], ['-fno-tree-dce'],
    ['-fno-ipa-modref'], ['-fno-ipa-pure-const'], ['-fno-ipa-reference'],
    ['-fno-builtin-malloc'], ['-fno-malloc-dce'], ['-fmalloc-dce=0'],
    ['-fno-allocation-dce'], ['-fno-tree-fre', '-fno-tree-pre'],
    ['-fno-lifetime-dse'], ['-fno-tree-vrp'], ['-O1'],
    ['-fno-inline'], ['-fno-delete-null-pointer-checks'],
]


def main():
    _b, _bp, thirdparty = bv.desktop_tools()
    base = (bv.flags() + thirdparty.flags('mbedtls') + bv.MBEDTLS_CONFIG
            + ['-DGFX_QUEUE', '-Dmain=xi_host_main', '-std=gnu11'])
    for v in VARIANTS:
        obj = '/tmp/d3d8_probe.o'
        r = subprocess.run(
            [tc.tool('gcc')] + base + v
            + ['-c', 'runtime/portable/winapi/d3d8.c', '-o', obj],
            text=True, capture_output=True, env=tc.env(), check=False)
        if r.returncode:
            print('==', v, 'FAILED', r.stderr[-300:].replace('\n', ' | '))
            continue
        d = subprocess.run(
            [tc.tool('objdump'), '-dr', '--no-show-raw-insn', obj],
            text=True, capture_output=True, check=True).stdout
        funcs = re.split(r'\n(?=[0-9a-f]+ <[^>]+>:)', d)
        for f in funcs:
            name = f.split('>:')[0].split('<')[-1]
            if 'malloc' not in f or not re.match(
                    r'd3dw_(rec|batch_get|start)', name):
                continue
            lines = [ln for ln in f.splitlines() if 'R_ARM' not in ln]
            last = max(i for i, ln in enumerate(lines) if '<malloc>' in ln)
            print('==', v, name, 'mallocs',
                  sum('<malloc>' in ln for ln in lines))
            print('\n'.join(lines[last - 3:last + 16]))


main()
