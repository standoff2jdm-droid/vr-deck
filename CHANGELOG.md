# Changelog

All notable changes to VR Deck are documented here.

## [0.2.0] — 2026-12-13

### Added

- **Test OSC** button in `OSC & Telemetry`: sends a chatbox message, `HR=72`, and `isHRConnected=true` to the configured target.
- **Copy Diagnostics** button in `Getting Started`: version, OS, session type, CPU/GPU, settings, paths, and environment checks.
- **Run at login** checkbox in `VR & Launch`: creates an XDG autostart entry that starts VR Deck minimised in the tray.
- `vr-deck --version`, `preflight --json`, `preflight --strict`, and the `diagnostics` CLI command.
- Window geometry is restored between launches.
- “Open folder” shortcut in the Logs tab.
- GitHub Actions CI for Python 3.10–3.13 with headless Qt.

### Fixed

- `probe_vr_status()` no longer mismatches `/proc` command and executable names when detecting companion apps.
- Companion, SlimeVR, VRChat, WiVRn dashboard, and `systemd-run` launch failures are reported instead of raising.
- Invalid VRChat host/port no longer kills the OSC bridge thread; send errors are logged once.
- `--vrchat` accepts `host:port`, `[::1]:9000`, and bare IPv6 addresses.
- HTTP heart-rate endpoint rejects bodies larger than 4 KiB.
- Hand-edited config values are normalised: booleans from strings, port/interval clamps, MAC and Auth Key validation.
- Localised the heart-rate and BLE RSSI chart placeholders.

## [0.1.0] — 2026-12-08

Initial public release: setup wizard, patched WiVRn/WayVR builds, SlimeVR, BLE HR / Mi Band 7, VRChat OSC telemetry, logs, RU/EN UI.
