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
  `*KERNEL` in `ur0:tai/config.txt`): the guest window's memory is placed at
  fixed addresses through it.
- `libshacccg.suprx` in `ur0:data`: the console's own shader compiler.
- Your `FINAL FANTASY XI` folder in `ux0:data/xi-on-anything/SquareEnix/`
  (`build_vita.py setup` copies it).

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

## A smaller copy of the game

The game is about 15 GB. `setup --compress` writes the DATs and sound
compressed, about 8.5 GB, with nothing left out:

```bash
python3 tools/build_vita.py setup --dir <ux0 root> --game "<game folder>" --compress --verify
```

- `tools/vita_pack.py` cuts each file under `ROM*` and `sound*` into
  64 KB blocks and deflates each, with a checksum. A file that does not
  shrink is copied as it is.
- `runtime/portable/zfile.h` reads them back inside `plat_posix.c`, so
  the game sees the original file. A damaged block fails the read.
- `FindFirstFile` reports the original's size. The game asks it for a
  DAT's size before reading.
- Running `setup --compress` over an earlier plain copy rewrites only
  the files that shrink.
- `--verify` reads the copy back, compares it with the game's files and
  deletes the ones that differ. Run `setup` again to write them.
- Linux, macOS, Android and iOS builds read a compressed copy too. The
  Windows, Switch, Wii and web builds do not.

Not run on a console yet.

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
4. **Headless boot.** `platforms/vita/vita_main.c` (SDL3 is VitaSDK's),
   `tls_vita.c`, `mbedtls_config.h`, with `XI_VITA_GFX=null`: sign in and
   reach the lobby in the log.
5. **Graphics.** `runtime/portable/gfx/gfx_gxm.c` and the generator's Cg
   dialect (`gfx_msl.c`), with a program cache on the card.
6. **Input and sound.** Pads, touch as the mouse, the system keyboard,
   `SceAudio`.
7. **Memory and speed.** The Wii's PS2 limits (`platforms/wii/wii.reg`), then
   the native engine paths with NEON.

## Verified

On a PCH-1006, firmware 3.60 with HENkaku:

- `xi-probe.vpk`: 15 of 15 checks. 325 MB of main memory free, 110 MB of
  CDRAM, the shader compiler loads, 444 MHz.
- `xi-plat-test.vpk`: 32 of 32 checks. The guest commits 304 MB at most.
- `xi-window-test.vpk`: fixed-address blocks of 1 MB, 256 KB and 64 KB
  allocate and free across `0xA0000000` to `0xC0000000`.

Found on the way:

- kubridge's `kuKernelMemReserve`, `kuKernelMemCommit` and
  `kuKernelMemDecommit` must not be used. Freeing a reserved range after
  any commit hangs the console, and so does process exit.
- VitaSDK's libgcc gives every thread the same copy of a `_Thread_local`
  variable. `emutls_vita.c` replaces it.
- `sceIoRead` reads the card at about 9 MB/s, `fread` at 2.9 MB/s.

- `gen`: build 2026-11-02 translates to 17.8 MB of Thumb-2 code.
- `host` with `XI_VITA_GFX=null`: a 13.5 MB package. It signs in to a
  LandSandBoat server, creates the 960x544 device, plays the title music
  and reaches the lobby's menus, with 65 MB of main memory free and 9 MB
  of the 96 MB C heap in use.

Open:

- Before commit d83b83e the game stopped in `gfx_queue.c`'s `rec()` at
  the device's first texture. Log lines added inside `rec()` made it
  pass, even when turned off. The cause is not known. The temporary
  `FFXI_D3D_STEPS` logging stays until it is.

`deploy` and `logs` have not been run.
