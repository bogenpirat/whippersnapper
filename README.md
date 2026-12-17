<div align="center">

<img src="docs/logo.svg" width="112" alt="Whippersnapper logo">

# Whippersnapper

**Magnetic window edges for Windows 11.**<br>
Drag a window close to a screen edge, another window or a corner, and it snaps flush: no gap, no overlap, no flicker.

[![Windows 11](https://img.shields.io/badge/Windows%2011-0078D4?style=flat-square&logo=windows11&logoColor=white)](#requirements)
[![Rust](https://img.shields.io/badge/Rust-raw%20Win32-B7410E?style=flat-square&logo=rust&logoColor=white)](#how-it-works)
[![Idle CPU](https://img.shields.io/badge/idle%20CPU-0%25-2ea44f?style=flat-square)](#how-it-works)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue?style=flat-square)](LICENSE)

<img src="docs/snap.svg" width="820" alt="A window is dragged towards another window and snaps so their edges touch">

</div>

## Why

Windows 11 can tile windows into layouts, but it has no *magnetic* edges: when you place windows by hand
you end up with an 8 px gap here and a 3 px overlap there. Whippersnapper adds that one missing behaviour
and nothing else. It does nothing until you start a drag, and the system's own move loop stays in charge,
so Snap Layouts and drag-to-maximize keep working as they always have.

## Highlights

|     |     |
| --- | --- |
| 🧲 **Edges and corners** | Snaps to monitor work areas (the taskbar is respected), the visible edges of other windows, and corner to corner. |
| 📐 **Mixed DPI done right** | All geometry is in physical pixels, using the visible frame the DWM reports. The snap distance scales per monitor. A snap may never push a window onto a monitor with a different DPI; that is what makes other tools flicker at the boundary. |
| ⚖️ **Graceful conflicts** | When several targets are in reach, candidates are ranked deterministically, with a little stickiness so nearly equidistant edges don't flicker. |
| ↔️ **Resize and align** | Optional: snap the edges you are resizing, and line up parallel edges with a neighbour you are touching. |
| 🪶 **Featherweight** | About 2 MB private memory, no timers, no polling. The hook DLL is loaded only into the app whose window you drag, only for the length of the drag. |
| 🛡️ **Hands off games** | Never injects into games, anything fullscreen (including borderless "windowed fullscreen") or anything protected by anti-cheat. [Details below.](#games-are-never-touched) |
| 🔐 **Admin and 32-bit apps** | Elevated windows snap in the opt-in admin mode. 32-bit apps get their own 32-bit hook. |

## Getting started

### Requirements

- Windows 11. Developed and tested on build 26300; Windows 10 may work but is untested.
- To build: Rust (MSVC toolchain) with the `i686-pc-windows-msvc` target, and Visual Studio Build Tools with
  the Windows SDK (`rc.exe` compiles the resources).

### Download

Grab the latest `whippersnapper-x.y.z-windows.zip` from [Releases](../../releases/latest), unzip it anywhere
(for example `%LOCALAPPDATA%\Programs\Whippersnapper`) and run `whippersnapper.exe`. The binaries aren't
code-signed, so SmartScreen may warn the first time.

### Build and install from source

```powershell
rustup target add i686-pc-windows-msvc
cargo xtask dist        # release build → dist\whippersnapper\
cargo xtask install     # copy it to %LOCALAPPDATA%\Programs\Whippersnapper
```

`dist\whippersnapper\` holds four files that belong together: `whippersnapper.exe`, `wsnap_hook64.dll`,
`wsnap_hook32.dll` and `whippersnapper-x86.exe`. Run `whippersnapper.exe`. To have it start at logon,
turn on *Start with Windows* in Settings.

### Use

Whippersnapper lives in the notification area.

- **Click or double-click** the icon to open Settings.
- **Right-click** it to turn snapping on or off, open Settings or the debug log, or exit.
- **Hold Ctrl** (configurable) while dragging to move a window freely.
- Running `whippersnapper.exe` a second time opens the running instance's Settings.

## Settings

| Setting | Default | What it does |
| --- | :---: | --- |
| Snap distance | 12 px | Reach at 100% scaling (1–64). Becomes 15 px on a 125% monitor. |
| Screen edges | ✅ | Snap to monitor work-area edges. |
| Other windows' edges | ✅ | Snap to the visible edges of other windows. |
| Corners | ✅ | Allow corner-to-corner contact with diagonal neighbours. |
| Align edges | ✅ | While touching a window, line up with its parallel edges. |
| Snap while resizing | ✅ | Snap the edges being resized. |
| Ignore hidden edges | ✅ | Ignore the parts of edges covered by other windows. |
| Bypass key | Ctrl | Hold to drag without snapping. |
| Excluded apps | — | Executable names, one per line, that never get the hook. |
| Strict mode | off | Only the apps listed under it get the hook; nothing else snaps. |
| Forget selected | — | Removes a remembered fullscreen app and marks it as not a game. |
| Start with Windows | off | Run at logon. |
| Snap admin windows | off | Run elevated through a scheduled task, so elevated windows snap too. Asks for UAC once. |
| Write debug log | off | Logs every decision to `%LOCALAPPDATA%\Whippersnapper\log.txt`. |

Settings are saved to `%APPDATA%\Whippersnapper\config.toml` and take effect immediately.

## Games are never touched

Whippersnapper changes how desktop windows move. It has no business inside games. Loading a DLL into one
is exactly what anti-cheat software watches for.

So before every drag, the program that owns the window is checked, and **any match means no hook**:

- The checks only look at the program's path, files on disk, the registry and window class names.
- Nothing reads a game's memory or sends it anything.
- Every check fails closed: if a program's path can't be read, it isn't hooked.

<details>
<summary><b>The rules</b></summary>

<br>

- **Riot Games**: VALORANT, League of Legends, Legends of Runeterra, the Riot Client and Vanguard. Any one
  of these identifies them:
  - the executable name;
  - a `Riot Games`, `Riot Client` or `Riot Vanguard` folder;
  - an install folder Riot registers with Windows;
  - the `Riot Games` publisher in the version information.
- **Windows' own list of games**: every program Game Bar and Game Mode have identified as a game
  (`HKCU\System\GameConfigStore`).
- **Game stores and launchers**: anything inside a Steam, Epic Games, Battle.net, EA, Ubisoft, GOG, Xbox,
  Rockstar, Battlestate, Amazon Games or Wargaming folder, launchers included.
- **Anti-cheat files**: Easy Anti-Cheat, BattlEye, EA AntiCheat, Vanguard, ACE, GameGuard, XIGNCODE3,
  PunkBuster or HoYoverse protection files in the program's folder or up to three folders above it.
- **Game engine windows**: Unity, Unreal, SDL, GLFW, Source, CryEngine and LWJGL window classes.
- **Fullscreen**: exclusive fullscreen and borderless *windowed fullscreen* both count.
  - These count as fullscreen:
    - a borderless window covering a monitor, even one or two pixels short;
    - a window whose title bar has been pushed off screen;
    - an exclusive Direct3D app, as reported by Windows, when its window fills the monitor and is in front.
  - These do not:
    - an ordinary maximized window;
    - a window sized to fill the screen with its title bar visible.
  - A process that was fullscreen is left alone until it exits.
  - Its executable is also **remembered for good** in `remembered-fullscreen.txt` next to the config, so a
    game started in a window next time is still protected. Settings lists these programs.
  - Browsers, video players, PowerPoint, LibreOffice, PDF readers, Windows Terminal, VS Code, Remote Desktop
    and Explorer often go fullscreen without being games (`not_games` in the config). They are left alone
    only while they are fullscreen, and they are not remembered.
  - *Forget selected* in Settings removes a program that was wrongly taken for a game and adds it to
    `not_games`. It snaps again from the next drag; no restart needed.
- **Excluded apps** and **strict mode** give you the final say.

With the debug log on, every skipped program is logged with the rule that matched, for example
`skip valorant.exe: Riot Games program (executable name)`.

</details>

## How it works

```mermaid
sequenceDiagram
    autonumber
    actor You
    participant OS as Windows move loop
    participant App as whippersnapper.exe
    participant DLL as wsnap_hook DLL<br/>(in the dragged app)
    You->>OS: start dragging a title bar
    OS-->>App: EVENT_SYSTEM_MOVESIZESTART (out-of-context, no DLL)
    App->>App: filter: enabled, top-level, not a game,<br/>not fullscreen, integrity, bitness
    App->>App: snapshot monitors + visible window edges<br/>into shared memory (1–4 ms)
    App->>DLL: WH_CALLWNDPROC on that one thread
    loop every mouse move
        OS->>DLL: WM_MOVING / WM_SIZING with the proposed rect
        DLL->>DLL: solve, then rewrite the rect in place
    end
    You->>OS: release the mouse
    OS-->>App: EVENT_SYSTEM_MOVESIZEEND
    App->>DLL: unhook, so the DLL unloads
```

- **Stateless snapping.** The move loop recomputes the rect from the cursor on every mouse move, and the
  hook only adjusts that proposal. A snap lets go as soon as the cursor is out of reach, and Windows' own
  features keep working.
- **The solver** ([`crates/snap-core`](crates/snap-core)) is pure, OS-free, `no_std` Rust with unit tests.
  It evaluates combinations of X and Y candidates and ranks them by:
  1. more axes snapped (so corners win when both are in reach);
  2. smaller movement;
  3. screen edge before window edge before alignment;
  4. a small bonus for the edge already snapped to, so nearly equidistant targets don't flicker.
- **Pixel-exact.** Geometry uses `DWMWA_EXTENDED_FRAME_BOUNDS`, so the invisible resize borders don't count
  and windows touch exactly. Frame insets are measured on every message, because they change with DPI.
- **DPI-unaware apps.** Windows that Windows bitmap-scales are converted between logical and physical
  pixels, rounding towards contact: at most 1 px of overlap, never a gap.
- **Shared memory** is a `#[repr(C)]` layout of fixed-width integers read under a seqlock, so the 64-bit
  app and the 32-bit DLL see identical bytes.

### Project layout

| Path | What |
| --- | --- |
| [`crates/snap-core`](crates/snap-core) | Geometry, occlusion clipping, DPI rules and the solver. |
| [`crates/shared`](crates/shared) | Shared-memory layout used by the app and both DLLs. |
| [`crates/hook`](crates/hook) | The hook DLL, built for x64 and x86. |
| [`crates/app`](crates/app) | The tray app: events, snapshot, settings, game protection, admin mode. |
| [`crates/helper32`](crates/helper32) | 32-bit helper that hooks WOW64 apps. |
| [`crates/icon-art`](crates/icon-art) | Draws the icon in code: colour, light and dark variants. |
| [`tools/dpi-probe`](tools/dpi-probe) | Test window for every DPI-awareness mode and frame style. |
| [`tools/e2e`](tools/e2e) | End-to-end drag suite driven by `SendInput`. |
| [`xtask`](xtask) | `cargo xtask dist` and `cargo xtask install`. |

## Testing

```powershell
cargo test -p snap-core -p shared -p icon-art -p app
cargo test -p shared --target i686-pc-windows-msvc   # same layout on 32-bit
cargo xtask dist --debug; cargo run -p e2e           # real drags: hands off the mouse!
```

The end-to-end suite starts its own copy of Whippersnapper and drags `dpi-probe` windows with the real
cursor. It covers:

- every DPI-awareness mode and several frame styles;
- 32-bit apps;
- resizing;
- a 125% monitor;
- a slow crossing between monitors with different DPI.

It assumes the monitor layout of the development machine. Quit other snapping tools before running it.

## Releasing

Releases are made by the [Release workflow](.github/workflows/release.yml): **Actions → Release → Run
workflow**, then enter a version such as `1.2.3`. The workflow:

1. sets the version of every crate, the app manifest and `Cargo.lock` (`cargo xtask set-version 1.2.3`);
2. runs the unit tests on x64 and x86;
3. builds both architectures with `cargo xtask dist`;
4. commits the version change as `Release v1.2.3`, tags it `v1.2.3` and pushes both;
5. publishes a GitHub release with `whippersnapper-1.2.3-windows.zip`, its SHA-256 checksum and generated
   release notes.

Tick **Dry run** to only build and test. The zip is then attached to the workflow run instead, and nothing
is committed, tagged or released. The version shows in `whippersnapper.exe` → Properties → Details and at
the top of the debug log.

## Known limitations

- **Other snapping tools** (AquaSnap, WinSnap, AltSnap, …) also rewrite the dragged window's rect. With two
  running, they fight on every mouse move. Whippersnapper warns about this at startup; turn off the other
  tool's snapping, or quit it.
- Apps that move their own windows without the system move loop (some frameless, custom-drawn UIs) don't snap.
- Protected and AppContainer-sandboxed processes may refuse the DLL. They are skipped silently.
- Game detection is a set of rules, not a guarantee. A game could still get the hook when you drag it by its
  title bar if it meets all of these:
  - it is outside every store folder;
  - Windows doesn't list it as a game;
  - it has no anti-cheat files;
  - it has no game-engine window;
  - it was never seen fullscreen.

  Add such a game to *Excluded apps*, or use strict mode.
- DPI-unaware windows on scaled monitors can only be placed on a coarser grid, so they may overlap a
  neighbour by up to 1 physical pixel.
- Elevated windows snap only in admin mode.
- The settings dialog is light-themed only; Win32 dialogs have no documented dark mode.

## License

[MIT](LICENSE)
