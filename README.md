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

### What's new in 0.3.0

- **Guided four-step Setup Wizard** on first launch: language → components → heart rate (with BLE scan and live test) → system check and install. Reopen it any time from `Getting Started` or the tray menu.
- **Build dependency detection on Fedora-family systems** (Fedora, Bazzite, Nobara via `ID_LIKE`) with correct `dnf` package names, plus immutable-system guidance (`rpm-ostree` + reboot).
- **Install build packages from the app** via `pkexec` on Arch/Debian/Fedora, with a “copy the command” fallback.
- **Understandable build errors**: the last `cmake`/`cargo`/`npm` lines are shown instead of a bare “build failed”.
- **`packaging/install.sh` rewritten**: verifies Python ≥ 3.10, `venv`, PySide6 and git, prints distro-specific fixes, recreates broken environments, and checks `vr-deck --version` at the end. `packaging/uninstall.sh` added.
- `Getting Started` is now a clean dashboard with sorted checks and a copy button for every suggested command; manual setup moved under “Advanced manual setup”.

### Previous: 0.2.0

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

Requirements: Linux, Python 3.10+ with `venv`/`ensurepip`, and `git`.

```bash
git clone https://github.com/standoff2jdm-droid/vr-deck.git
cd vr-deck
./packaging/install.sh
vr-deck
```

The installer creates an isolated virtual environment in
`~/.local/share/vr-deck-venv`, installs the app, adds `~/.local/bin/vr-deck`
and a desktop entry, then verifies the install with `vr-deck --version`.
If something is missing it prints the exact command for your distribution.

- Rebuild a broken environment: `./packaging/install.sh --recreate`
- Remove everything: `./packaging/uninstall.sh` (`--purge` also deletes settings)

*(On Arch Linux with `pyside6` installed, the installer reuses system Qt 6
automatically via `--system-site-packages`, so no large PySide6 download is
needed.)*

### System Build Dependencies (Patched WiVRn & WayVR)

The app detects missing build packages **before** compiling and can install
them with one click (or shows a copyable command). The lists below are the
full manual sets.

**Arch Linux:**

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

**Fedora / Bazzite / Nobara:**

```bash
sudo dnf install @development-tools git cmake ninja-build pkgconf-pkg-config \
  vulkan-headers vulkan-loader-devel glslang shaderc glib2-devel gettext \
  openssl-devel boost-devel ffmpeg-free-devel libdrm-devel libva-devel x264-devel \
  avahi-devel eigen3-devel nlohmann-json-devel cli11-devel libnotify-devel \
  librsvg2-devel libarchive-devel libpng-devel pipewire-devel systemd-devel \
  hidapi-devel libusbx-devel libxcb-devel libX11-devel libXext-devel libXrandr-devel \
  wayland-devel mesa-libEGL-devel qt6-qtbase-devel qt6-qtdeclarative-devel \
  kf6-kirigami-devel kf6-kirigami-addons kf6-ki18n-devel kf6-kcoreaddons-devel \
  kf6-qqc2-desktop-style kf6-kiconthemes-devel qcoro-qt6-devel \
  clang libxkbcommon-devel libxkbcommon-x11-devel openxr-devel openvr-devel \
  dav1d-devel alsa-lib-devel fontconfig-devel libinput-devel
```

On immutable systems (Bazzite, Silverblue, Kinoite) replace `dnf install`
with `rpm-ostree install ...` and reboot.

*(For WayVR also install `rust`/`cargo` if it is not present yet.)*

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

- **`./packaging/install.sh` stops with an error** — the message names the missing piece and prints the exact package command. Re-run `./packaging/install.sh --recreate` after installing Python `venv` support or PySide6.
- **The wizard is gone / want to change components** — open `Getting Started` → **Open Setup Wizard**, or the tray menu → **Setup Wizard...**.
- **Build fails with a cmake/npm message** — the app now shows the last lines of the real output. Most often a build package is missing; open the wizard's last step and click **Install dependencies** (or copy the command).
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
