# hopkey

Harpoon-style window hopping for Windows. Pin windows to numbered slots and jump
straight to them with a global hotkey. Slots survive restarts: when a window that
matches a saved slot opens again, hopkey re-attaches it automatically.

Written in Rust on the raw Win32 API (`windows` crate). No runtime, no Electron:
a tray icon, notification toasts, and a small slot list.

## Keys (default modifier: `Alt`)

| Keys              | Action                                                   |
| ----------------- | -------------------------------------------------------- |
| `Alt+1` … `Alt+9` | Jump to the window in slot N                             |
| `Alt+Shift+1` … `9` | Bind the focused window to slot N                      |
| `Alt+Shift+0`     | Open / close the slot list                               |

The slot list is a small command-palette popup: each bound slot shows the app's
icon, its title key, the full title, and whether the window is open (green dot) or
closed and waiting to be restored (dimmed). In it: `1`–`9` or a click jumps,
`↑`/`↓`/`Home`/`End` select, `Enter` jumps to the selection, `Delete` unbinds it,
`Esc` closes. It closes itself when it loses focus. Left-click the tray icon to open
it too. It follows the Windows light/dark app theme (Settings → Personalization →
Colors), switching live, and scales per monitor DPI.

The bind combination is always the jump modifier plus `Shift`. The modifier is
configurable (see below). `Win+N` is possible but collides with the Windows taskbar
shortcuts, which is why the default is `Alt`.

## Behavior spec

**Binding.** `Mod+Shift+N` binds the foreground top-level window to slot N. A window
lives in at most one slot: binding it to N removes it from its previous slot. Binding
replaces whatever slot N held before.

**Jumping.** `Mod+N` restores (if minimized) and focuses the slot's window.
- Empty slot: nothing happens, a toast says so.
- The slot's window is closed: nothing happens, a toast names what the slot is
  waiting for. The slot stays saved so the window can re-attach later.

**Identity.** A live binding follows the window handle (HWND + process id, so a
recycled handle is never mistaken for the old window). What gets saved to disk is
the process name plus the window's last title, from which a *title key* is derived.

**Title key.** The title is split on ` - `, ` — `, ` – ` and ` | `. If there are two
or more parts, the key is the part just before the last one (the last part is
usually the app name); otherwise it is the whole title. Leading `●` / `*` dirty
markers are ignored.

| Title                                         | Key        |
| --------------------------------------------- | ---------- |
| `main.rs - hopkey - Visual Studio Code`       | `hopkey`   |
| `● lib.rs - hopkey - Visual Studio Code`      | `hopkey`   |
| `notes.txt - Notepad`                         | `notes.txt`|
| `hopkey - File Explorer`                      | `hopkey`   |

**Re-attaching (restore).** Whenever a top-level window appears or changes its title,
and it is not already bound, hopkey checks it against every saved slot. It matches a
slot when the process name is the same (case-insensitive) and:
- the process is listed in `process_only` (browsers by default): process alone is enough;
- otherwise the slot's `title_match` (if set) or its title key appears in the window
  title (case-insensitive).

The lowest-numbered matching slot that has no live window gets it. If every matching
slot is already held by a live window, the newcomer is left unbound and a toast says
so (once per window). On startup hopkey scans existing windows the same way and shows
one summary toast.

**Following title changes.** hopkey listens for title-change events
(`SetWinEventHook`, `EVENT_OBJECT_NAMECHANGE`). When a bound window's title changes
(say VS Code switches to another folder), the slot's saved title, and therefore its
title key, is updated. A `title_match` you set by hand is never overwritten.

**Closing.** When a bound window is destroyed, its slot becomes "not open" but stays
saved.

## Configuration

Files live in `%APPDATA%\hopkey\` (tray menu → *Open config folder*).

`config.json` (yours; created with defaults on first run, restart hopkey after editing):

```json
{
  "modifier": "alt",
  "process_only": ["chrome.exe", "msedge.exe", "firefox.exe", "brave.exe"]
}
```

`modifier` is any `+`-joined combination of `alt`, `ctrl`, `win` (not `shift`, which
is reserved for binding), e.g. `"ctrl+alt"`. An invalid value falls back to `alt` with
a toast.

`slots.json` (written by hopkey): one entry per slot with `exe`, `title` and an
optional `title_match` override. To pin a slot to a fixed substring, quit hopkey,
add e.g. `"title_match": "hopkey"`, and start it again.

## Build

```powershell
cargo build --release
.\target\release\hopkey.exe
```

Builds with either the MSVC or GNU Rust toolchain. To start with Windows, put a
shortcut to `hopkey.exe` in `shell:startup`.

## Tests

```powershell
cargo test                      # unit tests; end-to-end tests skip themselves
```

The end-to-end suite (`tests/e2e.rs`) runs the real `hopkey.exe` against fake app
windows (`examples/fakeapp.rs`) and drives it with real keystrokes and clicks. It
takes over focus, Alt+1..9 and briefly the light/dark theme, so it only runs when
`HOPKEY_E2E=1`. CI runs it on every PR and uploads slot-list screenshots. Locally,
quit your own hopkey and keep hands off while it runs:

```powershell
cargo build --example fakeapp; $env:HOPKEY_E2E=1; cargo test --test e2e -- --test-threads=1
```

## Known limits

- UWP / Store apps all run as `ApplicationFrameHost.exe`, so they can only be told
  apart by title.
- Windows that run elevated can't be focused from a non-elevated hopkey.
- Hotkeys already taken by another app can't be registered; hopkey toasts which ones.

## Prior art

[qdesk](https://github.com/JakeBeaver/qdesk) does hotkey-to-window binding but
doesn't restore bindings across restarts.
