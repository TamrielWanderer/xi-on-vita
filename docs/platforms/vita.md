# PS Vita (homebrew, in testing)

The game as a PS Vita homebrew app (`.vpk`), with your own game files
on the memory card. It is in testing and not ready to play
([status](../../README.md#ps-vita-port-status)).

Developer notes: [vita-dev.md](vita-dev.md).

## What you need

- A PS Vita with HENkaku or Ensō and
  [VitaShell](https://github.com/TheOfficialFloW/VitaShell).
- [kubridge](https://github.com/bythos14/kubridge): `kubridge.skprx` in
  `ur0:tai`, listed under `*KERNEL` in `ur0:tai/config.txt`. Restart the
  console after adding it.
- `libshacccg.suprx` in `ur0:data`. The
  [ShaRKBR33D](https://github.com/Rinnegatamante/ShaRKBR33D) app puts it
  there.
- A memory card with 16 GB free, or 9 GB for a compressed copy of the
  game.
- A Windows PC with your `FINAL FANTASY XI` folder, and a LandSandBoat
  server ([README.md](README.md)).
- The release folder: `install-vita.bat`, `install-vita.ps1`,
  `ffxi.reg`, `vita.reg` and `xi-on-anything.vpk`.

The `.vpk` holds the game's translated code. It is built from your own
`FFXiMain.dll` ([vita-dev.md](vita-dev.md)) and is not in public
downloads. Put yours in the release folder.

## Install

1. On the Vita, open VitaShell. Press START and set **SELECT button** to
   **USB**. Connect the USB cable and press SELECT.
2. On the PC, wait for the Vita's drive to show up in Explorer.
3. Double-click `install-vita.bat`. It asks for:
   - the Vita's drive letter,
   - your `FINAL FANTASY XI` folder, if it is not in the usual place,
   - your server's name or IP address,
   - your account name and password.
4. Wait for `Done`. The game is about 15 GB and the first copy takes
   two hours or more. Leave the Vita in USB mode until then.
5. In Windows, use **Safely Remove** on the Vita's drive. Do not skip
   this.
6. On the Vita, press Circle to leave USB mode.
7. In VitaShell, open `ux0:`, press Cross on `xi-on-anything.vpk` and
   confirm the install.
8. Start **XI on Vita** from the home screen.

The first start is slower. The game builds its texture cache then.

## Run it again

Run `install-vita.bat` again after a new `.vpk`, to change the server
or account, or when a copy stopped half way. It copies only what
changed and never deletes anything on the card. Install the new `.vpk`
from VitaShell again.

## Typing

The game types with the Vita's own keyboard.

- **Tap R** to chat. Type, then press the keyboard's Send key. The text
  goes into the chat line and is sent. Start with `/` for a command,
  such as `/tell Name hello`.
- **Hold R** for half a second to type into a text field that is open,
  such as a macro's line. The text is typed and nothing is sent.
- The keyboard also opens when the game opens the chat line itself.

The game keeps running behind the keyboard. It reads no button and no
touch until the keyboard is gone.

R no longer opens the game's own soft keyboard. `FFXI_VITA_KEYBOARD=0`
in `run.args` turns the Vita's keyboard off and gives R back.

## What it puts on the card

| On the card | What |
| --- | --- |
| `ux0:xi-on-anything.vpk` | The app. Delete it after the install. |
| `ux0:data/xi-on-anything/SquareEnix/` | The game. |
| `ux0:data/xi-on-anything/ffxi.reg`, `vita.reg` | The game's settings. |
| `ux0:data/xi-on-anything/run.args` | Your server, your account and the port's settings. |

The game adds `settings.reg`, the `data` folder and `host64.log` there
when it runs.

`run.args` keeps the lines you added. `FFXI_D3D_WORKER=0` is always
written: the second drawing thread hangs at startup.

## A smaller copy of the game

`build_vita.py setup --compress` writes the game as about 7.8 GB
([vita-dev.md](vita-dev.md#a-smaller-copy-of-the-game)). Point its
`--dir` at the release folder. `install-vita.bat` uses the
`data\xi-on-anything` folder beside it before your PC's install.

## When something goes wrong

- **The copy stopped.** Run `install-vita.bat` again.
  `install-vita.log` beside it names the files that failed.
- **A black screen or a crash.** Send
  `ux0:data/xi-on-anything/host64.log`.
- **The app closes at once.** Check kubridge and `libshacccg.suprx`
  above.
