# thaikeyfix

A tiny background Windows program that fixes text typed with the wrong keyboard
layout. Highlight the mistyped text in **any** application, press **Ctrl+`** (the
key just above Tab), and it swaps the characters between the Thai (Kedmanee) and
US English layouts in place.

It does **not** translate meaning. It remaps each character by its physical key
position — the same trick as classic layout-fixer tools. Example: trying to type
`สวัสดี` with the US layout still active gives `l;ylfu`; select it, press Ctrl+`,
and you get `สวัสดี` back. It works both directions and auto-detects which.

> **Why not Alt+Q?** Alt+Q is a built-in Microsoft Word shortcut (it opens the
> "Tell Me / Search" box), and Alt drives the Word ribbon, so it stole the
> keystroke and pasting misbehaved. Ctrl+` avoids all of that and is unused in
> Word.

## Two hotkeys

- **Ctrl+`** — convert the text you have **highlighted** yourself.
- **Ctrl+1** — **no highlighting needed.** Put the cursor at the end of the
  mistyped word and press it; the tool selects the last run of same-language
  characters automatically and converts just that.

Both auto-detect direction (Thai↔English) and can be used in any app that
supports normal keyboard selection and copy/paste.

## Language-switch sound

Whenever you switch the keyboard language — with the **`** (grave) key,
**Alt+Shift** or **Win+Space** — the tool plays a short beep pitched by the
language you just switched **to**:

- **English** → **high** beep (1400 Hz)
- **Thai** → **low** beep (550 Hz)

So you always know which language you're about to type without looking at the
taskbar. A beep requires **both**: a switch key was pressed (`, Alt+Shift,
Ctrl+Shift or Win+Space) within the last second, **and** the language of the
window you're in really changed. That means clicking between windows or
taskbar icons never beeps (no key was pressed — Windows' focus-time language
sync can't trigger it), and typing a literal `` ` `` character or using
Ctrl+Shift app shortcuts stays silent too (no language change follows).
Switching via the taskbar language menu with the mouse alone is the one path
that stays silent by design. Toggle the feature via
**Language sound: On/Off** in the tray menu; **Pause** also silences it. To
change the pitch or length, edit `BEEP_EN_HZ` / `BEEP_TH_HZ` / `BEEP_MS` in
`src/main.rs`.

## Save clipboard image to PNG (folder right-click menu)

Right-click the **empty background** of any folder in Explorer and pick
**Save clipboard image to PNG**: whatever image is on the clipboard (a PrtScn
screenshot, a picture copied from a browser or document) is saved into that
folder as `clip_YYYYMMDD_HHMMSS.png` (with `_2`, `_3`, ... if you save twice
in the same second). A soft chirp confirms the save; if the clipboard has no
image you get a small explanatory popup instead. Note that copying an image
*file* in Explorer copies the file, not the image — open the image and copy it
for this to work.

The menu registers itself automatically every time thaikeyfix starts, under
`HKCU\Software\Classes\Directory\Background\shell` (per-user; no admin
prompt), pointing at the running exe — so if you move the exe, the menu
follows on the next start. Turn it off (and remove the registry entry) via
**Folder menu (save clipboard PNG): On/Off** in the tray menu; the choice is
remembered across restarts.

## How it works

1. The two hotkeys are registered globally (`RegisterHotKey`), so they fire no
   matter which app is focused.
2. **Ctrl+`** waits for the held keys to lift, then simulates **Ctrl+C** to copy
   your selection. **Ctrl+1** instead grows a selection leftward one character at
   a time (Shift+Left), checking after each step whether the character is Thai
   or Latin, and stops when the run changes script — so it grabs exactly the last
   mistyped word/run.
3. The text is run through the Kedmanee↔QWERTY position table. If it contains
   any Thai characters it is converted Thai→English, otherwise English→Thai.
4. The result is placed on the clipboard and pasted back with **Ctrl+V**,
   replacing the selection. Your previous clipboard contents are then restored.

There is no universal Windows API to read text around the cursor from an
arbitrary app, so the copy-convert-paste (and simulated-selection) approach is
how every tool of this kind works.

## Install

No installation needed — it's a single portable exe.

- **Download:** grab `thaikeyfix-vX.Y.Z-x64.exe` from the
  [Releases page](https://github.com/nchotenin-tech/thaikeyfix/releases),
  put it anywhere, and run it.
- **winget** (once the package is approved):

  ```sh
  winget install Nitichote.Thaikeyfix
  ```

Or build it yourself:

## Build

You need the Rust toolchain (https://rustup.rs) on Windows.

```sh
cargo build --release
```

The binary lands at `target\release\thaikeyfix.exe`. Release builds use
`windows_subsystem = "windows"`, so there is **no console window** — it runs in
the background and shows only a **system-tray icon** (a small blue/green square
next to the clock).

## Run

Double-click `thaikeyfix.exe` (or run it from a terminal). Then in any program:
either select mistyped text → **Ctrl+`**, or just leave the cursor after the
mistyped word → **Ctrl+1**.

You'll see a small blue/green icon appear in the system tray (bottom-right, near
the clock — you may need to click the `^` to expand hidden icons). Right-click it
for:

- **Pause / Resume** — temporarily turn the hotkeys (and the sound) off without
  quitting.
- **Language sound: On/Off** — toggle the language-switch beep.
- **Folder menu (save clipboard PNG): On/Off** — add/remove the Explorer
  right-click menu entry.
- **About...** — shows the version and author.
- **Quit thaikeyfix** — stop the program.

The compiled `.exe` also carries the author and description under right-click →
**Properties → Details** (embedded via `build.rs`).

Run a **debug** build (`cargo run`) if you want a console with log messages while
testing.

### Start automatically with Windows

Put a shortcut to the exe in your Startup folder. Press `Win+R`, enter
`shell:startup`, and drop a shortcut to `thaikeyfix.exe` in there.

## Test

The layout table has unit tests (no Windows APIs needed for these):

```sh
cargo test
```

## Customising

- **Change the hotkey:** edit `MOD_CONTROL` / `VK_OEM_3` in `src/main.rs`. The
  modifier flags are `MOD_CONTROL = 0x0002`, `MOD_ALT = 0x0001`,
  `MOD_SHIFT = 0x0004`; OR them together. The second value is the virtual-key
  code (e.g. `0x51` = `Q`, `0xC0` = `` ` ``). For example Ctrl+Shift+Q is
  `MOD_CONTROL | MOD_SHIFT` with `0x51`.
- **Change the mapping:** edit the `PAIRS` table in `src/layout.rs`. Each entry
  is `(english_char, thai_char)` for one key. The table is verified against
  Microsoft's official KBDTH0 layout and is a clean bijection.

## Known limitations

- It overwrites the selection via paste, so it only works where you can paste
  (most text fields; not, say, read-only views).
- The tool waits ~150 ms after Ctrl+C and ~400 ms after Ctrl+V (so apps like
  Word finish pasting before the old clipboard is restored). If conversion still
  occasionally misses or pastes the old text on a slow machine, increase those
  `Duration::from_millis(...)` values in `src/main.rs`.
- 11 punctuation keys (e.g. `_ / - % + " , . ( ) ?`) produce ASCII on the Thai
  side. In an all-ASCII selection the direction detector can't tell those apart
  from English, so isolated punctuation may convert unexpectedly. Real mistyped
  words (which contain Thai letters) are unaffected.
- Only the standard Kedmanee layout is included. Pattachote or other layouts
  would need a different `PAIRS` table.

## Project layout

```
Cargo.toml        dependencies (arboard, enigo, winapi, png, winreg)
src/main.rs       hotkey registration, message loop, copy/convert/paste,
                  language-switch sound, CLI mode for the folder menu
src/layout.rs     the Kedmanee<->QWERTY table + convert() + tests
src/clipsave.rs   clipboard-image -> PNG + Explorer context-menu registry
```
