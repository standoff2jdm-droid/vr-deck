# VR Deck v2.1.0

Универсальный Linux VR Control Deck, полностью переписанный на **Rust** (GTK4 + libadwaita GUI, нативный BlueZ BLE для Mi Band 7 / стандартных HR-датчиков, системный трей `ksni`, встроенные патчи WiVRn и WayVR).

## Возможности

- **VR-игры (Moonlight-style deck):** автообнаружение VR-игр в Steam, кастомные игры, 1-click запуск с ожиданием шлема, индивидуальные профили окружения и **изоляция OpenVR / `xrizer`** для каждой игры (плоские игры вроде CS2/Dota 2/Deadlock больше не цепляют VR-рантайм).
- **Шлем и стрим:** статус Quest 2 / Quest 3 / Quest 3S / Quest Pro / PICO 4 по USB и Wi-Fi ADB, автоустановка `scrcpy`, 1-click зеркало для OBS с кропом одного глаза 16:9 и звуком.
- **Производительность:** пресеты `Max FPS` / `Balanced` / `Quality` для WiVRn (NVENC single-pass + параллельное кодирование глаз, битрейт, кодек), Proton VR-флаги, `CAP_SYS_NICE` и `powerprofilesctl`.
- **Пульс и OSC (VRChat / Resonite):** Xiaomi Mi Band 7 (нативный ECDH/AES BLE), стандартные BLE HR-датчики (Polar / Garmin / Coospo), Pulsoid / локальный HTTP `/hr?bpm=...`, аппаратная телеметрия CPU/GPU/HMD, глобальный `flock` (`$XDG_RUNTIME_DIR/vr-deck-osc.lock`), исключающий дублирование фоновых OSC-процессов.
- **Патчи WiVRn и WayVR в комплекте:**
  - **WiVRn (2 патча):** быстрый NVENC single-pass + параллельное кодирование левого и правого глаза.
  - **WayVR (11 патчей):** RU-локализация и часовые пояса, фикс паники `dash-frontend` при русском языке, фикс мыши после сворачивания приложений, ровные часы на руке + работа часов и управления на hand tracking (`EXT_hand_interaction`), автоблокировка ввода в игре при открытых мониторах/оверлеях (`block_game_input: true`).

## Установка

### Из релиза (AppImage / tar.gz)

Скачайте `vr-deck-2.1.0-x86_64.AppImage` или `vr-deck-2.1.0-linux-x86_64.tar.gz` со страницы [GitHub Releases](https://github.com/standoff2jdm-droid/vr-deck/releases/latest):

```bash
# Вариант 1: AppImage
chmod +x vr-deck-2.1.0-x86_64.AppImage
./vr-deck-2.1.0-x86_64.AppImage

# Вариант 2: tar.gz (установка в ~/.local/bin и меню приложений)
tar -xzf vr-deck-2.1.0-linux-x86_64.tar.gz
cd vr-deck-2.1.0-linux-x86_64
./install.sh
```

### Сборка из исходников

Зависимости для сборки: Rust toolchain (`cargo`), `gtk4`, `libadwaita`, `dbus` (dev-пакеты).

```bash
cargo test --workspace
cargo build --release --workspace
./packaging/install.sh
```

## Архитектура

- `crates/miband7-ble-hr` — нативный Rust BLE-монитор Mi Band 7 (P-256 ECDH + AES-128-ECB + PPG) и стандартных BLE HR-датчиков (`0x180D` / `0x2A37`) на `bluer`.
- `crates/vr-deck-core` — конфиги, игры, изоляция `xrizer`, WiVRn/WayVR форк-билдер, PipeWire `AudioStandbyGuard`, телеметрия, OSC 1.0 мост, диагностика, i18n (EN/RU), встроенные патчи `assets/patches/`.
- `crates/vr-deck-app` — GTK4 + libadwaita GUI (`vr-deck`), headless OSC-демон (`vr-deck-osc`) и CLI (`setup`, `preflight`, `games`, `headset`, `perf`, `isolate`, `diagnostics`, `wivrn-hook`).

## Лицензия

MIT — см. [LICENSE](LICENSE).
