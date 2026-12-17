# DualSense → XInput

![Platform](https://img.shields.io/badge/platform-Windows%2010%2F11%20x64-0078D6)
![Rust](https://img.shields.io/badge/rust-1.74%2B-orange)
![License](https://img.shields.io/badge/license-MIT-green)
![Renderer](https://img.shields.io/badge/renderer-egui%20%2B%20softbuffer-blueviolet)

A lightweight Windows translator that turns a PlayStation **DualSense** (or
DualSense Edge) controller — over **USB or Bluetooth** — into a virtual
**XInput** controller via [ViGEmBus](https://github.com/nefarius/ViGEmBus), a focused, lightweight
alternative built to sip resources: **around 5 MB of RAM**, Rust + egui with a
tiny CPU software renderer, one small input thread, event-driven
rendering, a minimal, easy-to-use tray flyout, and real-time DualSense
lightbar control.

```
DualSense (HID) ──► input thread ──► mapping/profiles ──► ViGEmBus ──► virtual XInput
      ▲                 │
      │                 └── lightbar output reports (USB 0x02 / BT 0x31 + CRC)
      └── shared profile (versioned) ── egui UI + tray flyout (repaints on change only)
```

## Screenshots

<p align="center">
  <img src="docs/screenshot.png" alt="DualSense → XInput main window and tray flyout" width="900">
</p>

## Features

- **Plug-and-play translation** — DualSense sticks, D-pad, face/shoulder
  buttons and analog triggers become a standard XInput pad that games
  already understand.
- **USB & Bluetooth** — reads both USB (`0x01`) and Bluetooth (`0x31`)
  DualSense input reports, with automatic hot-plug/reconnect.
- **True analog triggers** — 8-bit L2/R2 pressure is mapped 1:1 and linearly
  by default (threshold `0.0`); adaptive triggers stay in neutral/off mode and
  a neutral reset report is sent on connect.
- **DualSense lightbar control** — pick Off / White / Blue / Red / Green /
  Purple / Orange and a 0–100 % brightness; applied in real time over HID
  output reports (`0x02` on USB, `0x31` with `0xA2`-seeded CRC-32 on
  Bluetooth) without touching rumble or adaptive-trigger state.
- **Minimalist UI** — dark, compact window with G2
  continuous-curvature (squircle) cards, buttons, sliders, toggles, dropdowns
  and color swatches, plus subtle 1 px borders.
- **Minimal, easy-to-use tray** — click the tray icon for a borderless dark
  popup above the taskbar with connection/battery status, a one-click
  translation toggle, lightbar presets + brightness, *Open Settings* and
  *Quit*. Closes on focus loss and is destroyed while hidden (zero idle cost).
- **Profiles** — presets for deadzones/trigger response, saved to
  `%APPDATA%\DualSenseXInput\profile.toml` along with your lightbar choice.
- **Very low resource usage** — around 5 MB of RAM, event-driven rendering
  with a tiny CPU software rasterizer (`egui` + `softbuffer`, no
  GPU/OpenGL/Vulkan driver), and no rendering at all while minimized or
  hidden in the tray.
## Download & install (prebuilt)

1. **Install the ViGEmBus driver** (1.17 or newer) from
   <https://github.com/nefarius/ViGEmBus>. This kernel driver is what lets Windows games see the
   virtual XInput controller. No other runtime is needed.
2. Download the latest `DualSense-to-XInput-*-win64.zip` from the
   **Releases** page and extract it to any folder.
3. Keep **both** `DualSense to XInput.exe` and `ViGEmClient.dll` in the same
   folder, then run the `.exe`. No admin rights are required.
4. Connect your DualSense (USB cable or Bluetooth pairing in Windows
   Settings). Translation autostarts when the ViGEmBus driver is detected —
   look for the new XInput controller in `joy.cpl` or in-game.

> **Why is `ViGEmClient.dll` included?** ViGEmBus installers ship only the
> kernel driver; apps are expected to ship the user-mode client DLL. This
> repository bundles an x64 build of the official
> [Nefarius ViGEmClient](https://github.com/nefarius/ViGEmClient) (MIT, see
> `ViGEmClient.LICENSE.txt`). The app loads it from its own folder with
> `LoadLibraryW`, so nothing goes into `System32`.

## Usage

### Main window

- **Status card** — DualSense connection and transport, battery level and
  charging state when reported, virtual XInput readiness, plain-language
  errors, and one prominent **Start Translation / Stop Translation** button.
- **Settings card** — profile preset picker (`Default`, `Precision`,
  `Relaxed`, `Left-hand`), left/right stick deadzone sliders, trigger
  threshold and response curve (linear / quadratic / cubic), and the compact
  single-row **Lightbar** control (preset swatches + brightness slider).
- **Footer** — *Minimize to Tray* and *Quit*. Closing the window with **X**
  minimizes to the tray; *Quit* stops translation and exits fully. Changes
  apply live and save automatically.

### Tray flyout

Left- or right-click the tray icon to open a compact, borderless, dark flyout
above the taskbar near the tray icons (with rounded corners on Windows 11):

- **Header** — `DUALSENSE` (or `DISCONNECTED` when unplugged) with connection
  icon + `USB` / `BLUETOOTH` and battery icon + percentage.
- **Translation row** — one click toggles translation on/off.
- **Lightbar** — color presets and brightness slider, synced with the main
  window and saved in the active profile.
- **Open Settings** — restores and focuses the main window.
- **Quit** — stops translation and exits cleanly.
- Clicking outside, pressing **Esc**, or clicking the tray icon again
  dismisses the flyout. It also works while the main window is minimized, and
  exists only while open — no hidden window or idle rendering.

### Lightbar output

The selected color/brightness is sent to the DualSense on connect and whenever
it changes. The output report sets only `valid_flag1`'s lightbar-control bit
and the RGB bytes (brightness scales RGB; `Off` sends `[0, 0, 0]`), so it does
not interfere with triggers or rumble. Rumble from games is not forwarded to
the DualSense in this version.

### Default mapping

| DualSense | XInput |
|---|---|
| Cross / Circle / Square / Triangle | A / B / X / Y |
| L1 / R1 | LB / RB |
| L3 / R3 (stick click) | LS / RS |
| Create / Options | View / Menu |
| PS | Guide |
| Touchpad click | unmapped |
| D-pad | D-pad |
| Left / right stick | Left / right stick |
| L2 / R2 analog pressure | LT / RT analog (1:1 linear by default) |

### Triggers (L2 / R2)

The true 8-bit analog pressure (0–255) is read from the DualSense input report
and, by default, passed **1:1 and linearly** to the virtual XInput triggers:
threshold `0.0`, curve `Linear`, so a light touch registers immediately and
every intermediate pull is forwarded unchanged — nothing snaps partial values
to 0 or 255, and the digital click bits do not override the analog value.
Raising the *Trigger threshold* slider or choosing a non-linear curve is
available as an optional reshape. **Adaptive triggers stay off**
(neutral/normal resistance): no effect is ever programmed, and a neutral
"effect off" report is sent on connect to clear anything another app left
behind.

### Hot-plug & errors

Unplug/replug over USB or Bluetooth at any time: sticks re-center on
disconnect and the next controller found is picked up automatically. The
virtual pad is created lazily and the worker retries every 3 s, so installing
or repairing ViGEmBus while the app is running works without a restart. If the
driver is unavailable, the controller and battery are still shown and only
translation is held back, with the driver error displayed alongside.

### Profiles & settings file

Settings live in `%APPDATA%\DualSenseXInput\profile.toml` (portable fallback:
`profile.toml` next to the working directory) and are written only when a
setting changes. Presets shape mapping/deadzones/triggers only; switching
presets keeps your current lightbar color and brightness.

| Preset | Notes |
|---|---|
| Default | Natural 1:1 triggers, 0.12 stick deadzones |
| Precision | Tighter 0.06 stick deadzones |
| Relaxed | Wider 0.20 stick deadzones, 0.12 trigger threshold, cubic curve |
| Left-hand | Left-handed layout with natural triggers |

## Why it stays cheap

| Resource | How |
|---|---|
| **CPU** | The input thread blocks in the kernel on `hid_read_timeout(8 ms)` — it wakes per controller report, never spins. Unchanged reports are dropped before reaching ViGEm, so a resting controller costs no extra syscalls. With no controller, enumeration runs a few times per second in interruptible sleeps. |
| **GPU** | None. egui's tessellated meshes are rasterized on the CPU into a `softbuffer` (see `src/render.rs`) and presented with GDI — no OpenGL/Vulkan driver heap, no shader cache, no VRAM, and it works on any Windows machine (including VMs and remote sessions). |
| **Rendering** | Fully event-driven: the UI redraws only on interaction or when the input worker reports a real state change (battery, connection, error). While minimized or hidden in the tray, the UI thread blocks in `GetMessageW` at 0 % CPU while translation continues. The tray flyout is a separate native window created only when opened and destroyed when dismissed, refreshing status at ~3 fps while visible — a closed flyout has no window and zero cost. |
| **RAM / binary** | Around 5 MB of RAM — tiny footprint with or without the flyout open, down from 100+ MB with a GPU backend. Release profile: LTO + `strip`. Dependencies are deliberately few — `egui` + `egui-winit` + `winit` + `softbuffer`, `hidapi`, `serde` + `toml`. The tray and ViGEm client are hand-written Win32 FFI (no `tray-icon`/`muda`, no ViGEm wrapper crate), and `ViGEmClient.dll` is loaded dynamically so the app still starts — with a clear error — if the driver is missing. |
| **Threads** | Exactly three: UI (egui/winit, also paints the flyout), input worker, tray message loop. All sleep when idle. |

## Build from source

### Prerequisites

- **Windows 10/11 (64-bit)**
- [Rust](https://www.rust-lang.org/tools/install) stable with the MSVC
  toolchain: `rustup default stable-x86_64-pc-windows-msvc`
- **Visual Studio Build Tools** with the *Desktop development with C++*
  workload (provides `link.exe`; VS Code alone is not enough)

### Commands

```powershell
cargo build --release   # -> target\release\dualsense-xinput.exe (+ ViGEmClient.dll)
cargo run --release     # build and launch
cargo test              # parser, mapper, lightbar/CRC unit tests
```

`build.rs` copies the bundled `ViGEmClient.dll` and its licence next to the
built executable automatically.

### Optional hardware test

With a DualSense connected, verify that the controller accepts the lightbar
output report:

```powershell
cargo test -- --ignored lightbar_report_is_accepted_by_hardware
```

## Project structure

```
src/
  main.rs         entry point (module wiring, windows subsystem)
  host.rs         winit event-loop host: main window + on-demand flyout window
  render.rs       CPU rasterizer for egui meshes into a softbuffer (no GPU driver)
  waker.rs        coalescing cross-thread wake-up handle for the event loop
  app.rs          main window UI, flyout/tray orchestration, lifecycle, persistence
  widgets.rs      palette, G2 squircle shapes + custom controls shared by both UIs
  flyout.rs       borderless tray flyout viewport, bridge, DWM chrome
  input_worker.rs dedicated translation thread + lightbar output + shared state
  ds5.rs          DualSense HID parser + output reports (USB 0x02 / BT 0x31 + CRC)
  mapper.rs       profiles (incl. lightbar color/brightness), deadzone/trigger math
  vigem.rs        minimal dynamic FFI to ViGEmClient.dll (virtual XInput)
  tray.rs         Win32 tray icon + hidden message window thread
  config.rs       %APPDATA%\DualSenseXInput\profile.toml load/save
docs/             README screenshot
build.rs          copies bundled ViGEmClient.dll + licence into target\<profile>\
ViGEmClient.dll   x64 build of official ViGEmClient (MIT), loaded from app dir
ViGEmClient.LICENSE.txt
```

## Troubleshooting

| Symptom | Fix |
|---|---|
| *"ViGEmClient.dll not found"* | The client DLL must sit **next to the `.exe`** (the repo ships it at the project root; `build.rs` copies it into `target\release` on every build). If you copied only the `.exe` somewhere, copy `ViGEmClient.dll` alongside it too. Also install ViGEmBus 1.17+. |
| *"vigem_connect failed: VIGEM_ERROR_BUS_NOT_FOUND"* | ViGEmBus driver missing or not started — install/repair ViGEmBus 1.17+ (1.22.0 works). Device Manager shows it as *Nefarius Virtual Gamepad Emulation Bus*. The worker retries every 3 s, so no restart is needed after installing. |
| *"missing export …"* | A wrong or 32-bit `ViGEmClient.dll` is next to the exe. Use the x64 DLL from this repository/release zip. |
| Virtual pad never appears in games | Translation must be started (autostart only fires when the driver probe passes). Check `joy.cpl` shows an XInput controller. |
| DualSense not detected | Try USB first (most reliable). For Bluetooth: pair in Windows Settings → Bluetooth, wake the pad with the PS button, and make sure no other app (Steam Input, etc.) has it open exclusively. |
| Sticks drift | Raise the stick deadzone slider, or pick the *Relaxed* profile. |
| Trigger acts too early/late | The default is exact 1:1 analog pass-through (threshold 0.0, linear). Only if you changed *Trigger threshold* / *Trigger curve* does any reshaping apply — set threshold back to 0.0 and curve to Linear for natural behaviour. |
| Battery shows "--" / not reported | Short/minimal Bluetooth reports carry no battery byte; USB and full-rate BT reports do. |
| Lightbar doesn't change | Choose a preset dot and drag the brightness slider in the Settings card or tray flyout; `Off` (or 0 %) turns it dark. Close other tools that also write DualSense output reports (Steam Input, etc.) if they fight over the device. |
| Build fails with `link.exe not found` | Install VS Build Tools with the C++ workload — see Prerequisites. |
| App seems "hung" while minimized/tray | That's by design: the UI thread sleeps; only the input thread works. Click the tray icon and choose *Open Settings* (or click the taskbar button) to restore. |

## Scope & limitations (v0.1.0)

- One controller at a time (first DualSense found); no input merging.
- Run a single instance (no instance guard yet; two copies would fight over
  the same HID device and virtual pad).
- Rumble, player LEDs, touchpad gestures and mic are **not** forwarded — game
  output is a plain XInput pad (buttons, analog sticks, analog triggers,
  D-pad). The DualSense lightbar RGB/brightness *is* driven by this app; other
  apps that also write DualSense output reports may conflict with it.
- Bluetooth full-rate (`0x31`) reports are requested on connect; stacks that
  only offer the minimal report still work, minus battery/motion data.
- Windows only (ViGEmBus + HID paths are Windows-specific by design).

## Credits & license

- **This project:** MIT — see [`LICENSE`](LICENSE).
- **Bundled `ViGEmClient.dll`:** x64 build of the official
  [Nefarius ViGEmClient](https://github.com/nefarius/ViGEmClient), MIT — see
  [`ViGEmClient.LICENSE.txt`](ViGEmClient.LICENSE.txt).
- **ViGEmBus driver:** installed separately by the user from
  <https://github.com/nefarius/ViGEmBus>.
- Not affiliated with Sony Interactive Entertainment or Microsoft.
  DualSense, PlayStation, Xbox and Windows are trademarks of their respective
  owners.
