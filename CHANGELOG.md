# Changelog

All notable changes to VR Deck are documented here.

## [0.3.0] — 2026-12-13

### Added

- **Guided first-run Setup Wizard** — four steps with a sidebar: language, components, heart rate (scan/test), and a system check before installation. It opens automatically on first launch and can be reopened from Getting Started or the tray.
- **Build dependency detection for Fedora** (including Bazzite/Nobara via `ID_LIKE=fedora`) with `dnf` package names; Arch and Debian mappings kept.
- **One-click dependency installation** from the wizard and advanced setup via `pkexec` (`pacman`/`apt-get`/`dnf`), with a copy-command fallback and clear immutable-system guidance (`rpm-ostree` + reboot).
- **`packaging/uninstall.sh`** (with optional `--purge`).
- Build failures now include the last lines of `cmake`/`cargo`/`npm` output, so the real error is visible in the app instead of just “build failed”.
- The Getting Started tab is now a clean dashboard: wizard button, sorted environment checks, copy button for every suggested command, and manual setup hidden behind “Advanced manual setup”.

### Changed

- `packaging/install.sh` now checks Python >= 3.10, `venv`/`ensurepip`, PySide6 >= 6.7, and git; recreates broken venvs, prints distro-specific fixes, and verifies `vr-deck --version` after installation. Added `--recreate`.
- Package installation failures and unsupported distributions are reported explicitly instead of silently skipping checks.
- Preflight adds a “Source Build Packages” check driven by the selected build modes.

### Fixed

- Installer no longer leaves users with an opaque traceback when Python venv support or PySide6 wheels are missing.
- Fedora-family systems are no longer told to run `apt` commands.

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
