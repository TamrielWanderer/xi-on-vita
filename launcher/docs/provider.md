# Account providers

The launcher signs in to LandSandBoat servers itself. Any other kind of
account comes from a **provider**: a library the launcher links at build
time. The launcher knows nothing about what a provider does. This page is
the whole contract.

Without a provider, the launcher builds and runs with LandSandBoat
accounts only (provider.rs answers every call with an error).

## Linking

`XI_PROVIDER` names a folder. It must hold:

- `provider.json`: `{"lib": "libprovider.a", "link": ["ws2_32"]}`.
  `lib` is a static library, found in the folder or in
  `<folder>/<rust target triple>/`. `link` lists extra system libraries.
- The library exports the C ABI below.

`build.rs` links it and sets `cfg(provider)`. A phone build passes the same
variable on to the game's build, as before.

## C ABI

UTF-8 JSON in, UTF-8 JSON out. See `provider/xi_provider.h`.

```c
int   xi_provider_init(const XiHost *host);   /* 0 = ok */
const char *xi_provider_manifest(void);       /* static JSON, see below */
char *xi_provider_call(const char *method, const char *args_json);
void  xi_provider_free(char *s);              /* frees xi_provider_call's result */
void  xi_provider_shutdown(void);
```

`xi_provider_call` blocks, so the launcher calls it off the UI thread. It
returns `{"ok": <value>}` or `{"err": "<message>"}`. Calls may run on any
thread, in parallel. The provider locks what it shares.

`XiHost` gives the provider what only the launcher has:

| Field | Use |
| --- | --- |
| `emit(ctx, event, json)` | Send an event to the window (`provider-event`). |
| `secret_get/set/delete(ctx, key)` | The OS keychain, under the launcher's service. |
| `config_dir`, `cache_dir`, `log_dir` | Where the provider may write. |
| `resource_dir` | The launcher's bundled resources. |
| `free_str(s)` | Frees a string `secret_get` returned. |

## Manifest

```json
{
  "abi": 1,
  "kind": "example",
  "label": "Example servers",
  "ui": { "html": "...", "css": "...", "js": "..." },
  "extends": ["lsb"],
  "game_version_file": "version.dat",
  "companions": ["Extras"]
}
```

- `kind` is the account's `kind` in `launcher.json`. The launcher treats it
  as an opaque string. Fields it does not know are kept in the account's
  `ext` map and passed to the provider unchanged.
- `ui` is injected into the window (see below).
- `game_version_file` names the file in a game folder that holds its version
  (phone builds copy it from a device). `companions` lists folders beside the
  game folder that a phone copy takes along.

## Hooks the launcher calls

All take and return JSON. `account` is the whole account object
(`id`, `kind`, `login`, `game_path`, `ext`...). `secrets` is
`{password, second_password, otp}` typed in the window.
`lsb.signed_in`'s `session` is `{account_id, hash: [16 numbers]}`.

| Method | Args | Result |
| --- | --- | --- |
| `account.check` | `{account}` | `null`, or a message that stops Play. |
| `account.label` | `{account}` | The server's name for status text, e.g. the Discord line. |
| `account.needs` | `{account}` | `{password_label, second_password: bool, second_label, otp_prompt, hint}` for the sign-in prompt. `second_password` says the account has a second password (kept under the keychain key `<id>:second`). |
| `signin` | `{account, secrets}` | `{state, ...}`. Keeps its session open. |
| `signout` | `{}` | `null`. |
| `signout_all` | `{wait_ms}` | `null`. Called on quit. |
| `game.installed` | `{game_path}` | The install's version string, or `null` when the provider cannot tell (the launcher then uses the build it knows). |
| `game.newest` | `{installed, server}` | `{version, current: bool}`: what is newest, and whether `installed` is up to date. |
| `game.update` | `{game_path, server}` | `{version}`. Brings the install up to date. Emits `update-progress` events (the shape the window already shows) while it works. |
| `game.version_file` | `{dir}` | The version string held in a folder of version files, or `null`. Phone builds read a phone's copy this way. |
| `game.changed_since` | `{game_path, since}` | `[[relative_path, size], ...]`: the files that changed after version `since`. Phone sync uses it. |
| `play.begin` | `{account, secrets}` | `null`. Runs first: sign in, update the install. Emits `state` events (see Events) for the status line. |
| `play.prepare` | `{account, host_version, mobile}` | `{args: [..], env: {..}, stdin: bool}`: host64's extra arguments and environment, after the client is ready. `stdin: true` gives host64 a stdin pipe for `play.line` replies. |
| `play.line` | `{account_id, line}` | `{reply}` or `null`. One host64 output line; a `reply` is written to host64's stdin. |
| `play.exited` | `{account, code}` | `null`. |
| `phone.ok` | `{source_dir}` | `{ok, detail}`: whether this machine can build a phone app with the provider's sign-in. |
| `phone.env` | `{source_dir}` | `{env: {..}}` to pass to a phone build. |
| `phone.import` | `{account, password, second_password}` | The JSON object the phone app imports for this account. |

`play.line` carries every stdout line. The provider ignores the ones it
does not own.

## Extending LandSandBoat accounts

A provider may list `"lsb"` in `extends`. The launcher still signs in to
LandSandBoat itself. It then tells the provider, so the provider can add
features beside the sign-in (a friends panel, say):

| Method | Args | Result |
| --- | --- | --- |
| `lsb.signed_in` | `{account, session}` | `{...}` or an error shown to the user. `session` is the launcher's sign-in result. |
| `lsb.play` | `{account, password, otp}` | `{session}`: the session to hand host64 (the one kept open, or a new sign-in), or `null` for the launcher to sign in. |
| `lsb.exited` | `{account, password, otp}` | `null`. The game has exited. |

## Events

The provider calls `host->emit`. The window gets `provider-event` with
`{event, data}`. Three events are the launcher's own, and it also forwards
them to its status line and progress bars:

- `state`: `{state, message}`, the game-state line (`signing-in`, `updating`...).
- `update-progress`: the update's progress record.

## Window API

The launcher reads `ui` from the manifest (`html`, `css`, `js`). It adds
the HTML to the page (inside `#xi-provider-root`), loads the style sheet and
runs the script, once, before its own scripts start. The script and style
sheet are served as `provider://localhost/ui.js` and `ui.css`.

The script gets `window.xi`:

```js
xi.invoke(method, args)   // calls the provider, same as xi_provider_call
xi.on(event, fn)          // provider events (provider-event)
xi.toast(msg, opts)
xi.accounts()             // current accounts
xi.selected()             // the selected account, or null
xi.phase()                // "select", "busy" or "ready"
xi.saveAccount(a)         // replace one account and save
xi.render()               // redraw the launcher
xi.$(selector)            // document.querySelector
xi.setHooks({ ... })      // the launcher's extension points
```

An account belongs to the provider when its `kind` is not `"lsb"`. Every
hook that takes an account is called only for such accounts, except where
noted. All hooks are optional.

Desktop hooks:

| Hook | Result |
| --- | --- |
| `kindName(a)` | Short name of the kind, shown on the card. |
| `sub(a)` | Line under the account name. |
| `secondPassword(a)` | `{label}` when the account has a second password, else `null`. |
| `passwordLabel(a)` | Placeholder of the password box. |
| `selectHint(a, {askPw, askSq})` | Line under the sign-in box. |
| `otpHint(a)` | Text asking for the one-time code. |
| `statusText(a)` | Server name in the status line. |
| `signingNote(a)` | Second line while signing in. |
| `readyNote(a)` | Text after "Signed in ·". |
| `playNote(a)` | Second line while the game starts. |
| `portraitNote(a)` | Note under the portrait picker. |
| `render(a, signedIn)` | Not per kind. Called on every redraw. |
| `signedIn(a)` | After a sign-in. |
| `leave()` | The session ends: sign out, or another account chosen. |
| `portraitChanged(a)` | The player picked a portrait. |
| `heldSession()` | `{account_id, line}` if the provider still holds a session after a window reload. |
| `sideOpen()` | `true` while the provider's panel hides the pivot list. |
| `newAccount()` | Extra fields of a new account. |

Wizard hooks (desktop): `wizardFill(a, form)`, `wizardCheck(step, form)`
(returns an error text), `wizardShow(tab, form)`, `wizardValues(form, draft)`
(fields merged into the account), `wizardTyped(form)`,
`wizardPasswords(form)` (`{password, second_password}`), `wizardSummary(v)`
(`{where, loginLabel, loginExtra}`).

The wizard mounts these templates from `ui.html`:

- `xi-wizard-kind`: the kind's choice button (`data-kind` is the kind).
- `xi-wizard-server`: the fields of step 1, in `data-for="<kind>"` blocks.
- `xi-wizard-signin`: the fields of step 2.

Phone and tablet hooks: `mDescription()`, `mKeep(state, f)`,
`mCheck(step, state)`, `mServerHtml(state)`, `mSigninHtml(state)`,
`mSummary(state)`, `mBind(body, state)`, `mSave(state)`, `mSaveOther(state)`.
`state` is `{d, redraw, focus}`; `d` is the account being edited. The
phone also calls `kindName`, `sub`, `playLine(a)`, `render` and
`portraitChanged`.

## Rules

- No provider names or protocols live in the launcher. Config fields it does
  not know sit in `ext` and round-trip.
- A provider never reads `launcher.json`. It gets accounts in arguments.
