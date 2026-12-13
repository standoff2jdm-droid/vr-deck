# VR Deck

[![CI](https://github.com/standoff2jdm-droid/vr-deck/actions/workflows/ci.yml/badge.svg)](https://github.com/standoff2jdm-droid/vr-deck/actions/workflows/ci.yml)
[![Python 3.10+](https://img.shields.io/badge/python-3.10%2B-3776ab.svg)](https://www.python.org/)
[![License: MIT](https://img.shields.io/badge/license-MIT-green.svg)](LICENSE)

Friendly desktop control deck, **first-run auto-installer**, VR session launcher, **Bluetooth HR / Mi Band 7 BLE -> VRChat OSC** bridge, and live **log viewer** for Linux VR (WiVRn + WayVR, NVIDIA & AMD, Russian & English).

---

## Key Features

- **First-Run Auto-Setup Wizard (`Getting Started` / `Быстрый старт`)**
  - Select what you need (`Patched WiVRn` with single-pass NVENC + parallel eye encoding + SolarXR enabled, `Patched WayVR` with watch fix + pose freeze + KDE RU/US keyboard sync, optional `SlimeVR FBT` via official AppImage / Flatpak / Arch AUR, optional `VRCX-0` source/AppImage build, CPU power RAPL permissions, compact `wivrn-session.sh`).
  - Guided **Watch / Heart Rate Sensor** setup right inside onboarding:
    - **Standard Bluetooth HR (0x180D)** (Polar, Garmin, Coospo, etc. — zero Auth Key needed)
    - **Xiaomi Mi Band 7 Direct BLE** (BLE scan + Auth Key helper + live connection test)
    - **Pulsoid / Local HTTP**
- **SlimeVR Full-Body Tracking Integration**
  - Installs SlimeVR Server (`SlimeVR-amd64.AppImage` / `SlimeVR-aarch64.AppImage`, Flatpak `dev.slimevr.SlimeVR`, or AUR `slimevr-bin`), builds WiVRn with `-DWIVRN_FEATURE_SOLARXR=ON`, and adds 1-click launch + `wivrn-session.sh` autostart in `VR & Launch`.
- **Intel & AMD Hardware Support**
  - **CPUs:** Intel (`coretemp` + RAPL) & AMD Ryzen (`k10temp`/`zenpower`/`zenergy`/`amd_energy`).
  - **GPUs:** NVIDIA (`libnvidia-ml.so.1` NVML + `nvenc`) & AMD Radeon (`amdgpu` DRM/hwmon `gpu_busy_percent`/`power1_average`/`edge` + `vaapi`/`vulkan`).
- **Compact `wivrn-session.sh` & VR Launcher (`VR & Launch` / `VR и Запуск`)**
  - Generates a tightly compressed `~/.local/bin/wivrn-session.sh` wired to WiVRn (`~/.config/wivrn/config.json`).
  - Live service pills, 1-click full VR suite launch, and WayVR watch/keyboard tweaks.
- **OSC & Live Telemetry (`OSC & Telemetry` / `OSC и Телеметрия`)**
  - Live BPM sparkline chart, Headset Battery (`libmonado_wivrn`), CPU/GPU telemetry, **Standard** or **Compact Chatbox** preview, and customizable VRChat fields.
- **Unified Live Logs (`Logs` / `Логи`)**
  - Real-time log stream for OSC/BLE, WayVR, WiVRn (`journalctl --user`), and installer output.
- **Full Russian & English UI (`RU` / `EN`)**
- **One-click OSC test** — sends a chatbox message and `HR=72` to the configured VRChat target, so you can verify OSC without launching VRChat.
- **Copy diagnostics** — a single button collects version, OS, session, CPU/GPU, settings, paths, and environment checks for bug reports.
- **Run at login** — optional XDG autostart entry that starts VR Deck minimised in the system tray.
- **Crash-safe config** — hand-edited `config.json` values are normalised and clamped instead of breaking the app.

### What's new in 0.2.0

- Safer config loading (string booleans, port/interval clamps, MAC/Auth Key normalisation).
- Graceful OSC send errors with a single clear log line instead of a dead bridge thread.
- `--version`, `preflight --json`, `preflight --strict`, and `diagnostics` CLI commands.
- Window geometry is remembered between launches.
- Log folder shortcut and localised chart placeholders.
- CI workflow running the test suite on Python 3.10–3.13 (offscreen Qt).

---

## Bundled Fork Patches

- **WiVRn (`src/vr_deck/assets/patches/wivrn/`)**:
  - `0001-perf-nvenc-fast-single-pass-default-and-env-override.patch`
  - `0002-perf-compositor-encode-left-and-right-eyes-in-parall.patch`
- **WayVR (`src/vr_deck/assets/patches/wayvr/`)**:
  - `0001-fix-openxr-refresh-watch_id-and-freeze-game-input-po.patch`
  - `0002-feat-keyboard-sync-VR-keyboard-layouts-with-KDE-org..patch`

---

## Installation

```bash
git clone https://github.com/standoff2jdm-droid/vr-deck.git
cd vr-deck
./packaging/install.sh
vr-deck
```

*(On Arch Linux with `pyside6`, `install.sh` reuses system Qt 6 automatically via `--system-site-packages`.)*

### System Build Dependencies (Patched WiVRn & WayVR)

Before running the **Getting Started** source build on **Arch Linux** (the installer also auto-detects missing packages and prints the exact command):

```bash
sudo pacman -S --needed base-devel git cmake ninja pkgconf \
  vulkan-headers vulkan-icd-loader glslang shaderc glib2-devel gettext \
  openssl boost boost-libs ffmpeg libdrm libva x264 avahi eigen \
  nlohmann-json cli11 libnotify librsvg libarchive libpng libpipewire \
  systemd-libs hidapi libusb libxcb libx11 libxext libxrandr wayland \
  libglvnd qt6-base qt6-declarative extra-cmake-modules kirigami \
  kirigami-addons ki18n kcoreaddons qqc2-desktop-style kiconthemes qcoro \
  clang libxkbcommon libxkbcommon-x11 openxr openvr dav1d alsa-lib fontconfig libinput xwayland-satellite
```

*(For WayVR also install `rust` or `rustup` if `cargo` is not installed yet.)*

---

## CLI Reference

```bash
vr-deck                          # launch the GUI
vr-deck --minimized              # start in the system tray
vr-deck --start-osc              # launch GUI and start the OSC bridge immediately
vr-deck --version                # print the version
vr-deck preflight                # human-readable environment checks
vr-deck preflight --json         # machine-readable checks
vr-deck preflight --strict       # exit 1 when a required check fails
vr-deck diagnostics              # full support report (paste into an issue)
vr-deck --rssi                   # standalone live BLE RSSI meter
vr-deck --osc-only               # headless OSC + telemetry bridge
vr-deck --osc-only --source fake --vrchat 127.0.0.1:9000
vr-deck write-hook               # write ~/.local/bin/wivrn-session.sh and wire WiVRn
vr-deck session-hook             # used by WiVRn on headset connect
```

`vr-deck-osc` is the same headless bridge under a dedicated entry point.

## Troubleshooting

- **No heart rate / `--` in the HR card** — run the built-in BLE scan, make sure the band is on the wrist, and disable Bluetooth on the phone while the band is paired to the PC. Mi Band 7 also needs the 32-hex Auth Key.
- **OSC test fails** — check the target in `OSC & Telemetry` (default `127.0.0.1:9000`) and enable OSC in VRChat. The test sends `chatbox/input` and `avatar/parameters/HR`.
- **VRChat parameters do not move** — confirm the avatar exposes `HR`, `isHRConnected`, `HMDBattery`, `CPULoad`, and `GPULoad` (or disable the unused groups).
- **WiVRn does not launch the session hook** — click `Write compact wivrn-session.sh` in `VR & Launch`, then check `~/.config/wivrn/config.json`.
- **Need help** — open `Getting Started`, click **Copy Diagnostics**, and paste the report into a GitHub issue.

## Development

```bash
git clone https://github.com/standoff2jdm-droid/vr-deck.git
cd vr-deck
python3 -m venv .venv
.venv/bin/pip install -e ".[dev]"
QT_QPA_PLATFORM=offscreen .venv/bin/python -m pytest -q
```

The test suite runs headlessly; no physical headset or Bluetooth adapter is required.

---

## Companion Repositories

- **WayVR Fork (Patched):** [standoff2jdm-droid/wayvr](https://github.com/standoff2jdm-droid/wayvr) — OpenXR `watch_id` crash fix, foreground overlay input/pose freeze, and KDE `org.kde.keyboard` RU/US layout sync.
- **WiVRn Fork (Patched):** [standoff2jdm-droid/WiVRn](https://github.com/standoff2jdm-droid/WiVRn) — fast single-pass NVENC preset defaults and parallel left/right eye compositor encoding.
- **BLE Mi Band 7 / 0x180D Library & CLI:** [standoff2jdm-droid/miband7-ble-hr](https://github.com/standoff2jdm-droid/miband7-ble-hr) — pure-Python BLE heart rate library & CLI (`stdout` / JSON / HTTP) with zero VR or GUI dependencies.

---

## License

MIT
