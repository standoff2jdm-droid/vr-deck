# VR Deck

Desktop control panel, **Getting Started** setup wizard, VR launcher, **Mi Band 7 BLE / Pulsoid / HTTP -> VRChat OSC** telemetry bridge, **WayVR / WiVRn fork builder**, and unified live **log viewer** for Linux VR (KDE Plasma / Wayland + WiVRn + WayVR).

---

## Features

- **Getting Started Wizard (`Getting Started` tab)**
  - Automatic preflight checks for `wivrn-server`, `wivrn-dashboard`, active OpenXR runtime, `wayvr`, Steam + `xrizer` / `OpenComposite`, BlueZ + `bleak` / `cryptography`, Intel RAPL CPU wattage permissions, NVML/Monado libs, and build toolchain.
  - One-click **Grant RAPL Read Access** (`/etc/tmpfiles.d/rapl-read.conf` via `pkexec`), **Set `vr-deck` as WiVRn Hook** (`~/.config/wivrn/config.json`), and **Build & Install Patched WayVR**.
- **VR Launch & Session Hook (`VR & Launch` tab)**
  - Start / restart `wayvr-overlay.service`, launch WiVRn Dashboard, VRChat (`steam://launch/438100/VR`), and optional companion apps (`VRCX-0` etc.).
  - `vr-deck session-hook` runs when WiVRn connects to your headset and starts detached systemd user services cleanly.
- **OSC & Live Telemetry (`OSC & Telemetry` tab)**
  - **Mi Band 7 Direct BLE** heart rate monitor (NIST B-163 ECDH + AES-128-ECB endpoint `0x0082`/`0x001d` + raw PPG Goertzel estimator fallback) with built-in **BLE Scanner**.
  - Also supports **Pulsoid API**, **Local HTTP (`/hr?bpm=72`)**, and **Simulated Sine** testing.
  - Live **Headset Battery % + Charging** (`libmonado_wivrn.so.25`), **CPU % / Watts / Temp** (`/proc/stat`, `hwmon`, Intel RAPL), and **GPU % / Watts / Temp** (NVIDIA NVML `libnvidia-ml.so.1`).
  - Sends `/chatbox/input` (<= 144 chars, customizable toggles + live preview) and `/avatar/parameters/{HR,onesHR,tensHR,hundredsHR,HRPercent,isHRConnected,isHRActive,HMDBattery,HMDCharging,CPULoad,GPULoad}`.
- **Custom WayVR & WiVRn Fork Builder (`Forks & Builds` tab)**
  - Build & install WayVR straight from the UI using:
    - Local checkout (`~/.local/src/wayvr`)
    - Upstream `wlx-team/wayvr` + bundled patches (`src/vr_deck/assets/patches/wayvr/`)
    - Custom GitHub Fork URL (`git clone` + `cargo build --release --all-features`)
  - Bundled WayVR patches fix:
    1. OpenXR `watch_id` crash when changing watch timezones + SteamVR-like input/pose freeze while foreground overlays/screens/keyboard are open.
    2. Bidirectional KDE Plasma `org.kde.keyboard` layout sync (`US`/`RU`, `layoutChanged` DBus listener + `setLayout` on `KEYMAP_CYCLE`).
  - Includes WiVRn CMake + Ninja fork builder (`WiVRn/WiVRn` or custom fork).
- **Unified Live Logs (`Logs` tab)**
  - Streams OSC / BLE logs, `~/.local/state/wivrn/wayvr.log`, and `journalctl --user` (`wivrn.service`, `wayvr-overlay.service`) with category filtering, search, copy, and diagnostic export.

---

## Installation

### Quick Install (Linux — Arch, Fedora, Ubuntu, SteamOS)

```bash
git clone https://github.com/<your-username>/vr-deck.git
cd vr-deck
./packaging/install.sh
```

Or install cleanly into a Python environment:

```bash
python3 -m venv --system-site-packages ~/.local/share/vr-deck-venv
~/.local/share/vr-deck-venv/bin/pip install -e .
vr-deck
```

*(On Arch Linux with `pacman -S pyside6`, `--system-site-packages` reuses the system Qt 6 installation automatically.)*

---

## CLI Usage

```bash
vr-deck                  # Launch desktop GUI + KDE system tray
vr-deck --minimized      # Launch minimized to system tray
vr-deck preflight        # Print environment readiness checks in terminal
vr-deck session-hook     # Run WiVRn headset-connect startup sequence
vr-deck --osc-only       # Run headless OSC + telemetry bridge
vr-deck-osc --scan       # Scan nearby Mi Band 7 / Huami BLE devices
vr-deck-osc --source fake --debug
```

---

## Publishing Your WayVR / WiVRn Forks to GitHub

1. Fork `https://github.com/wlx-team/wayvr` on GitHub.
2. Push the patched local WayVR repository:
   ```bash
   cd ~/.local/src/wayvr
   git remote add origin git@github.com:<your-username>/wayvr.git
   git push -u origin main
   ```
3. Paste `https://github.com/<your-username>/wayvr.git` into **VR Deck → Forks & Builds → Custom GitHub Fork URL** so anyone installing **VR Deck** can build your fork directly from the app (or use **Upstream + vr-deck Patches**, which applies `src/vr_deck/assets/patches/wayvr/*.patch` automatically).

---

## License

MIT
