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
| `platforms/vita/install-vita.bat` | puts the app and the game on the card ([vita.md](vita.md)) | `setup-switch.bat` |
| `tools/vita_release.py` | packs the release folder as a zip | |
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
compressed, about 7.8 GB, with nothing left out:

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

The console runs from a compressed copy. Loading is slower than from a
plain one.

## Characters on the GPU

`FFXI_SCENE_CHARS=1` in `run.args` moves character skinning from the
game's thread to the GPU, as on the Switch. It is off by default. It
draws correctly on the console.

- `host/scene.c` takes each mesh draw. The mesh's vertices go to the GPU
  once, with both bones of every vertex.
- `gfx_chars_draw` in `gfx_gxm.c` draws them with one pair of programs
  (`gfx_gxm_chars.h`). A draw's state and its skeleton, up to 128 bones,
  are the vertex program's uniforms.
- The game still draws environment-mapped armour, fading characters and
  the shine pass, skinned on NEON as before.
- A mesh not drawn for 1,800 frames loses its GPU copy.

In `host64.log`:

| Line | Meaning |
| --- | --- |
| `[recomp] scene: the characters drawn by the scene renderer` | The lever was read. |
| `[gxm] characters: programs ready, the GPU skins them` | Both programs compiled. The first run takes about a second for it. |
| `[gxm]   characters per frame: ...` | Items, draws, uniform sets and time, every two seconds. |
| `[gxm] characters: the programs failed` | Nothing is drawn. The compiler's errors are above it. |
| `[gxm] characters: no room for uniforms` | The 4 MB vertex ring filled. Some characters are missing that frame. |

`FFXI_SCENELOG=1` adds how many mesh draws were taken and why the rest
were left to the game.

`python3 tools/build_posix.py gxmcharstest` checks the uniform packing on
a PC against the Switch shader's arithmetic. It cannot compile the Cg.

## The PS2 client's limits

The game's own thread is the Vita's limit. `host/ps2vita.inc` cuts its
work in crowds. `FFXI_PS2=0` turns all of it off.

| Setting | What |
| --- | --- |
| `FFXI_VITA_CHARS` | characters drawn at most, default 15. `0` leaves the game's own cap |
| `FFXI_DISPOBJ=0` | every actor gets an object, not only the nearest |
| `FFXI_PS2_ENGINE=0` | hidden actors are posed and effects are not thinned |
| `FFXI_POOL_DATA_MB` | the size of the game's data pool |

The hooks need a new translation. On the console the typical frame rate
in the world went from about 11 to 14 fps.

## Memory

- A new thread's stack may use the headroom kept free for stacks. Each
  later thread commits 1 MB of stack.
- The C heap is 48 MB. The game's 218 MB startup pool is refused, and
  its data pool is smaller (`FFXI_POOL_DATA_MB`).
- The guest window is backed in 256 KB units. A unit holds all its
  memory while one page is in use. With 1 MB units about 51 MB was lost
  that way. It is now 10 to 20 MB. `FFXI_VITA_UNIT_KB` sets the size, a
  power of two from 64 to 1024.

Changing zones no longer runs out of memory.

## The D3D worker

`FFXI_D3D_WORKER=1` in `run.args` records the game's Direct3D calls and
runs them on a second thread. It runs on the console: the median went
from 16 to 19 fps, with stretches at 26 to 27.

VitaSDK's GCC 15.2 compiled the worker's batch allocation to a batch of
zeros, and the game hung on a black screen at its first Direct3D call.
The port is built with `-fno-tree-pta`, which keeps the stores. It runs
on the console.

The native character and shadow draws (`kzdraw`, `gxshadow`,
`calclight`) set the device's state from the host. Each such call
waited for the worker to finish, so the two threads took turns and the
game's thread was idle about a fifth of the time. On the Vita these
calls are now recorded like the game's own. This has not run on a
console.

| Setting | What |
| --- | --- |
| `FFXI_D3D_HOST_DEFER=0` | host calls wait for the worker, as before |
| `FFXI_D3D_STATS=0` | no `[d3d8] worker:` lines |
| `FFXI_D3D_CHECK=N` | check the buffers every N frames (240 here, 0 off) |
| `FFXI_SLEEP1_US=0` | the game thread's `Sleep(1)` sleeps a full millisecond |

In `host64.log`, every 10 seconds:

| Line | Meaning |
| --- | --- |
| `[d3d8] worker: ... syncs/frame, ... waited` | How often the game's thread waited for the worker, for how long, and in which calls. |
| `[vita] game thread: waited ... slept ...` | Its waits for the guest lock and its `Sleep` calls. |
| `[vita] game thread: ... kept for a hungry thread ...` | How much of that wait the lock was free, and how its handovers went. |
| `[vita] other threads: held the guest lock ...` | The time the game's other threads had the lock. |
| `[vita] other threads' samples` | What those threads ran, as shares of all samples. |
| `[vita] other threads: Sleep calls ...` | Their `Sleep` calls, by length. |

A `Sleep(1)` from any thread but the game's lasts 4 ms, so the sound
threads take the game's turn less often. `FFXI_SLEEP1_US=0` in `run.args`
gives the 1 ms sleep back.

The samples name shims and drawing steps only. To name the game's own
functions too, build with `XI_VITA_FNPROF=2`. Every function then notes
itself and its caller, which slows the game.

## The translation's cuts

The game's code is translated with the Wii's cuts (`recomp/wii_cuts.py`).
Registers and flags move only where something reads them, and no x87
result is rounded to the control word's precision.

- The log says `[vita] translation: with the Wii's cuts` at startup.
- `XI_VITA_CUTS=0` at build time translates without them. Either way the
  whole translation is made and compiled again.
- The game's math then runs at 53 bits, not Direct3D's 24. At 53 bits
  the Tab target's pick once looped forever between two targets at the
  same distance (see `CreateDevice` in `d3d8.c`).

## Less detail when frames run slow

The PS2 client's limits (`host/ps2eng.inc`) thin effects and skip far
poses by a pressure. On the Vita it starts at frames of 33 ms and is
full at 66 ms. `FFXI_PS2_FRAME_ROOM` and `FFXI_PS2_FRAME_SLOW` in
`run.args` set other times, 50 and 150 on other ports.
`FFXI_PS2_FXDENSITY=0` leaves effects whole.

`FFXI_PS2_FXDRAWS=150` is a test switch, off by default. It draws about
that many effect elements a frame and skips the rest evenly. The Bastok
airship alone is about 420. `FFXI_PS2_FXDRAWS_LOG=1` lists the kinds of
element drawn in each `[ps2eng]` period: class, blend, owner, distance
and any four-letter names found in them.

`FFXI_PS2_FXOWNER` is the steady cap, 12 on the Vita and off on other
ports. Under pressure, an emitter with more than 12 live elements
draws about 12. Each element is kept or left out for its whole life,
so nothing flickers. The Bastok airship is 12 emitters of 20 to 45
elements: it runs at about 16 fps with the cap and 10 without.
`FFXI_PS2_FXOWNER=0` in `run.args` draws them all.

`FFXI_COLL_PRUNE` is a test switch for the zone's collision tests, off
by default. Near shops those tests take a quarter of the frame: each one
tries every triangle of every mesh in a block of grid cells. With `1`, a
test skips a mesh whose box its segment misses (`host/collprune.inc`).
With `2` it skips nothing and counts hits in meshes that `1` would have
skipped. The `[collprune]` line must show 0 of those.

## The zone drawn natively

The body of the game's DrawBGModel runs as C (`host/gxworld.c`, the
Wii's path). `FFXI_GX_WORLD=0` in `run.args` gives it back to the game. The game makes about 55 device
calls for each piece of scenery. The native body makes the same calls
from the host, and the D3D worker runs them.

- The log says `[gxworld] the zone's instances drawn here` at startup.
- Morphing, bump-mapped and animated models stay the game's.
- The Vita build has no boxes for `FFXI_GX_ZONECULL`.
- `FFXI_GX_WORLD_DRY=1` compares on the game's thread. Do not use it
  with the worker on.

On a console the scenery looked right and a town ran about a tenth
faster.

## Occlusion

The game's occlusion test is answered without drawing. This removed the
slowdown on the airship. It needs a new translation.

## Packaging

`vita-elf-create` stops with an overlap error when the code ends within
a few KB of the module data's page. `build_vita.py` then links again
with 16 KB of padding.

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
