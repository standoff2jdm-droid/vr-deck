# Changelog

All notable changes to VR Deck are documented here.

## [2.1.0] — 2026-12-22

Full native **Rust** rewrite of VR Deck + `miband7-ble-hr` (GTK4 + libadwaita GUI, native BlueZ BLE via `bluer`, StatusNotifierItem tray via `ksni`), plus critical WayVR & OSC fixes.

### Added

- **Full Rust Rewrite (`crates/vr-deck-core`, `crates/vr-deck-app`, `crates/miband7-ble-hr`)**: Zero Python runtime dependencies, instant startup, native GTK4/libadwaita UI with Obsidian Dark / Alabaster Light themes, system dark-mode detection, and compact standalone binaries (`vr-deck`, `vr-deck-osc`).
- **WayVR Patch `0010`**: Prevents crash (`cannot sample empty range` panic) in `dash-frontend` `get_supporter_anim` when a locale (e.g. Russian) has a single supporter animation variant.
- **WayVR Patch `0011`**:
  - Fixes mouse/pointer input breaking on WayVR apps after minimizing from the top bar (cleans up pending releases, DnD/button grabs, and pointer focus in `pause()`, and re-asserts `xdg_toplevel::State::Activated` in `resume()`).
  - Enables watch & hand interaction under OpenXR hand tracking (`/interaction_profiles/ext/hand_interaction_ext` `pose`, `click`, `grab` bindings).
  - Aligns watch position and angle (`WATCH_POS` / `WATCH_ROT`) cleanly along the forearm for OpenXR Quest Touch & hand tracking aim poses.
  - Defaults `block_game_input` to `true` and periodically re-applies Monado IO input/pose blocks while foreground overlays (monitors/dashboard/keyboard) are open so newly launched games never bypass input freeze.
  - Fixes `scroll_y` mistakenly checking `invert_scroll_direction_x` instead of `invert_scroll_direction_y`.

### Fixed

- **Duplicate background OSC engines**: Added machine-global `flock` locks (`$XDG_RUNTIME_DIR/vr-deck-osc.lock` and `vr-deck-ble.lock`), automatic termination of competing `vr-deck-osc.service` / `--osc-only` processes (excluding self PID), `osc_starting` GUI guard, and `vr-deck-osc.lock` awareness in `wivrn-session.sh` so two OSC bridges can no longer overwrite each other's VRChat chatbox/HR packets.
- **GTK4 UI & layout polish**: Overrode system AdwaitaMaterialYou accent bleeding (`STYLE_PROVIDER_PRIORITY_USER + 1`), fixed compact button heights, fixed sidebar width & `adw::Clamp` scaling on wide windows, balanced 50/50 split on OSC tab, and added missing `games.*` i18n keys.

## [2.0.0] — 2026-12-18

Complete architectural rewrite focused on reliability, thread safety, and fixing recurring runtime bugs.

### Fixed

- **WiVRn preflight & Home tile false "Not installed" warning**: Validates installed `openxr_wivrn.json` manifest instead of flagging WiVRn as missing when idle.
- **BLE `InProgress` & auth error recovery**: Intercepts BlueZ `InProgress`, pairing, and Mi Band 7 auth errors cleanly with cross-process BLE lock coordination.
- **OSC live reload & Pulsoid/HTTP mode**: Live reload on HR source/config changes, IPv4/IPv6 UDP support, and one-shot OSC test.
- **PipeWire `AudioStandbyGuard`**: Persists real PC default sink/source across restarts and skips internal PipeWire DSP/filter-chain nodes.

### Added

- Full Zero-Manual First-Run Auto-Installer (`SetupWizard`, `vr-deck setup`) with patched WiVRn + WayVR builds.
- YAAS-style Headset Status & 1-Click OBS Mirror (`scrcpy` + USB/Wi-Fi ADB).
- VR Performance Auto-Tuner (`Max FPS` / `Balanced` / `Quality`), WiVRn NVENC single-pass + parallel eye encoding patches (`0001`–`0002`), and per-game OpenVR/`xrizer` isolation.
- Moonlight-style VR Games card deck with Steam auto-discovery and custom games.

## [1.0.0] — 2026-12-15

- PipeWire stream routing on headset connect/disconnect.
- WayVR patches 0006–0008 (timezones, `ru_RU` locale, `exec()` restart, send apps to host desktop) and bundled default WayVR config.
- Real WiVRn `HeadsetConnected` D-Bus tracking and non-blocking Wait Headset dialog for VRChat launch.

## [0.4.0] — 2026-12-14

- Cross-process BLE lock and BlueZ recovery improvements.
- 3-tab beginner-friendly UI and 3-step Setup Wizard with SlimeVR & VRCX-0 support.

## [0.3.0] — 2026-12-13

- Guided Setup Wizard, Fedora/Bazzite build dependency detection, one-click dependency install via `pkexec`, `packaging/uninstall.sh`.

## [0.2.0] — 2026-12-13

- Diagnostics report, one-click OSC test, XDG autostart, safer config sanitization, CI workflow.

## [0.1.0] — 2026-12-08

- Initial public release.
