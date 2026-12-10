# PS Vita port: developer notes

The port is at its start. What is here is the build tooling and a console
probe. The game does not build for the Vita yet.

## Layout

| Path | What it is | Modeled on |
| --- | --- | --- |
| `tools/build_vita.py` | `toolchain-check`, `probe`, `gen`, `host`, `setup`, `deploy`, `logs` | `build_switch.py` |
| `tools/vita_toolchain.py` | finds VitaSDK | `switch_toolchain.py` |
| `platforms/vita/toolchain/Dockerfile` | VitaSDK with kubridge, vitaShaRK, vitaGL and SDL3 | the Wii's |
| `platforms/vita/tests/vita_probe.c` | measures the console: memory, the guest window, files, network, CPU | `switch_plat_test.c` |
| `.github/workflows/vita.yml` | builds the image and the probe's `.vpk` | |

## What the console needs

- HENkaku or Ensō, with VitaShell.
- [kubridge](https://github.com/bythos14/kubridge) (`kubridge.skprx` under
  `*KERNEL` in `ur0:tai/config.txt`): the guest window is reserved and
  committed through it.
- `libshacccg.suprx` in `ur0:data`: the console's own shader compiler.
- Your `FINAL FANTASY XI` folder in `ux0:data/xi-on-anything/`.

## Build

With Docker:

```bash
docker build -t xi-vita -f platforms/vita/toolchain/Dockerfile platforms/vita/toolchain
docker run --rm --user "$(id -u):$(id -g)" -v "$PWD":/src xi-vita \
    python3 tools/build_vita.py probe
```

Or with VitaSDK installed (`VITASDK` set) and
`vdpm install kubridge vitaShaRK`:

```bash
python3 tools/build_vita.py toolchain-check
python3 tools/build_vita.py probe             # build/vita/xi-probe.vpk
python3 tools/build_vita.py deploy --ip <console IP> build/vita/xi-probe.vpk
python3 tools/build_vita.py logs --ip <console IP>
```

`deploy` and `logs` use VitaShell's FTP server (SELECT). Install the `.vpk`
from VitaShell, run it, wait for a green or red screen and press Cross.
`XI_VITA_KUBRIDGE=0` builds the probe without kubridge.

The translation alone, once the game is prepared (`tools/prepare.py`):

```bash
python3 tools/build_vita.py gen               # compiles it, prints its size
```

## Build settings

| Setting | What |
| --- | --- |
| `VITASDK` | VitaSDK's root |
| `XI_VITA_BUILD_DIR` | output, default `build/vita` |
| `XI_VITA_ARM=1` | ARM code, not Thumb-2 |
| `XI_VITA_JOBS` | compilers at once for the generated files, default 6 |
| `XI_VITA_GFX=null` | link `gfx_null.c` (no picture) |
| `XI_VITA_KUBRIDGE=0` | build without kubridge |
| `XI_VITA_TITLE_ID`, `XI_VITA_AUTH_ID` | the package's title id and the eboot's authority id |

## Milestones

`build_vita.py host` names the sources still missing.

1. **Probe.** Run it on a console and keep `probe.log`.
2. **Translation.** `gen` compiles for ARMv7. Record the code size.
3. **Platform layer.** `plat_posix.c` (`__vita__`): reserve, commit and
   decommit on kubridge, threads, address waits, time. `gwin.c`: a 512 MB
   window for `FFXI_VITA`. A `plat-test` as the Switch's.
4. **Headless boot.** `platforms/vita/vita_main.c`, `sdl_vita.c`,
   `tls_vita.c`, `mbedtls_config.h`, with `XI_VITA_GFX=null`: sign in and
   reach the lobby in the log.
5. **Graphics.** `runtime/portable/gfx/gfx_gxm.c` and the generator's Cg
   dialect (`gfx_msl.c`), with a program cache on the card.
6. **Input and sound.** Pads, touch as the mouse, the system keyboard,
   `SceAudio`.
7. **Memory and speed.** The Wii's PS2 limits (`platforms/wii/wii.reg`), then
   the native engine paths with NEON.

## Not verified

The tooling was written without a VitaSDK install at hand. The Python side
runs (argument parsing, the package images) and the probe passes a syntax
check against stand-in headers. The first real compile is the CI job's.
