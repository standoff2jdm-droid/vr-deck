"""Unit tests for VR Deck core telemetry (Intel/AMD), BLE HR, OSC, i18n, patches, and GUI."""
from __future__ import annotations

import json
import math
import os
import struct
import subprocess
import sys

from vr_deck.cli import parse_host_port
from vr_deck.config import (
    AppConfig,
    autostart_enabled,
    load_config,
    sanitize_config,
    save_config,
    set_autostart,
)
from vr_deck.diagnostics import build_diagnostics_report
from vr_deck.fork_builder import (
    build_deps_supported,
    find_missing_build_deps,
    get_bundled_wayvr_patches,
    get_bundled_wivrn_patches,
    install_build_deps,
    install_slimevr,
    install_wivrn,
)
from vr_deck.i18n import _STRINGS, tr
from miband7_ble_hr import (
    Huami2021Decoder,
    Huami2021Encoder,
    PPGHeartRateEstimator,
    ecdh_generate_keypair,
    ecdh_shared_secret,
    parse_auth_key,
    parse_hr_measurement,
    parse_services_list,
)
from vr_deck.osc_service import OscBridgeEngine, encode_osc_message
from vr_deck.preflight import run_preflight_checks
from vr_deck.telemetry import GPUMonitor, SystemTelemetry, format_vrchat_chatbox
from vr_deck.vr_session import IncrementalFileTailer, VrStatus, probe_vr_status, render_compact_wivrn_session_sh


def test_encode_osc_message_padding_and_types():
    pkt = encode_osc_message("/avatar/parameters/HR", 75)
    assert len(pkt) % 4 == 0
    assert pkt.startswith(b"/avatar/parameters/HR\x00\x00\x00,i\x00\x00")
    assert struct.unpack(">i", pkt[-4:])[0] == 75

    pkt_bool = encode_osc_message("/avatar/parameters/isHRConnected", True)
    assert pkt_bool.endswith(b",T\x00\x00")

    logs: list[str] = []
    eng = OscBridgeEngine(AppConfig(), on_log=logs.append)
    eng._on_hr_status("miband7", "off-wrist")
    eng._on_hr_status("miband7", "off-wrist")
    eng._on_hr_status("miband7", "ok")
    eng._on_hr_bpm("miband7", 72)
    eng._on_hr_bpm("miband7", 74)
    assert logs == ["[miband7] status: off-wrist", "[miband7] live HR active: 72 BPM"]


def test_chatbox_standard_and_compact():
    stats = SystemTelemetry(
        cpu_pct=34,
        cpu_temp_c=65,
        cpu_power_w=71.2,
        gpu_pct=61,
        gpu_temp_c=69,
        gpu_power_w=82.4,
        gpu_vendor="amd",
        hmd_battery_pct=88,
        hmd_charging=True,
    )
    msg = format_vrchat_chatbox(78, stats)
    assert "78 BPM" in msg
    assert "VR 88%+" in msg
    assert "CPU 34% · 71W · 65°C" in msg
    assert "GPU 61% · 82W · 69°C" in msg
    assert len(msg) <= 144

    compact = format_vrchat_chatbox(78, stats, compact=True)
    assert "♥78 VR88%+" in compact
    assert "CPU34% 71W 65° | GPU61% 82W 69°" in compact
    assert len(compact) <= 144


def test_amd_gpu_sysfs_telemetry(tmp_path):
    dev = tmp_path / "device"
    hm = dev / "hwmon" / "hwmon0"
    hm.mkdir(parents=True)
    (dev / "gpu_busy_percent").write_text("73\n", encoding="utf-8")
    (hm / "temp1_label").write_text("edge\n", encoding="utf-8")
    (hm / "temp1_input").write_text("64000\n", encoding="utf-8")
    (hm / "power1_average").write_text("145000000\n", encoding="utf-8")

    mon = object.__new__(GPUMonitor)
    mon._nvml = None
    mon._handle = None
    mon._initialized = False
    mon.vendor = "amd"
    mon._amd_dev = dev
    mon._amd_temp_path = str(hm / "temp1_input")
    mon._amd_power_path = str(hm / "power1_average")

    pct, temp_c, watts = mon._read_amd()
    assert pct == 73
    assert temp_c == 64
    assert watts == 145.0


def test_miband7_chunked_crypto_and_ecdh():
    priv_a, pub_a = ecdh_generate_keypair()
    priv_b, pub_b = ecdh_generate_keypair()
    sec_a = ecdh_shared_secret(priv_a, pub_b)
    sec_b = ecdh_shared_secret(priv_b, pub_a)
    assert sec_a[:24] == sec_b[:24]

    session_key = bytes(range(16))
    enc = Huami2021Encoder(mtu=23)
    dec = Huami2021Decoder()
    enc.set_encryption(1, session_key)
    dec.set_session_key(session_key)

    chunks = enc.encode_chunks(0x001D, b"\x04\x01\xde\xad\xbe\xef", encrypt=True)
    decoded = None
    for ch in chunks:
        _, decoded = dec.feed(ch)
    assert decoded == (0x001D, b"\x04\x01\xde\xad\xbe\xef")


def test_hr_parsers_and_ppg_estimator():
    assert parse_hr_measurement(bytes([0x00, 74])) == 74
    assert parse_hr_measurement(bytes([0x01, 0x82, 0x00])) == 130
    assert parse_services_list(bytes([0x04, 0x01, 0x00, 0x1D, 0x00, 0x01])) == {0x001D: True}
    assert len(parse_auth_key("00112233445566778899aabbccddeeff")) == 16

    est = PPGHeartRateEstimator()
    for i in range(250):
        t = i / 25.0
        val = int(50000 + 800 * math.sin(2.0 * math.pi * (75.0 / 60.0) * t))
        est.feed_packet(b"\x01\x00" + struct.pack("<i", val))
    bpm = est.estimate(now=10.0)
    assert 70 <= bpm <= 80


def test_config_roundtrip_and_i18n_parity(tmp_path):
    p = tmp_path / "config.json"
    cfg = AppConfig(
        language="ru",
        hr_source="ble_hr",
        chatbox_compact=True,
        chatbox_custom_note="VR",
        slimevr_mode="flatpak",
        slimevr_cmd="flatpak run dev.slimevr.SlimeVR",
        auto_start_slimevr=True,
    )
    save_config(cfg, p)
    loaded = load_config(p)
    assert loaded.language == "ru"
    assert loaded.hr_source == "ble_hr"
    assert loaded.chatbox_compact is True
    assert loaded.slimevr_mode == "flatpak"
    assert loaded.slimevr_cmd == "flatpak run dev.slimevr.SlimeVR"
    assert loaded.auto_start_slimevr is True

    assert set(_STRINGS["en"].keys()) == set(_STRINGS["ru"].keys())
    assert "Быстрый старт" == tr("ru", "tab.started")
    assert "Getting Started" == tr("en", "tab.started")


def test_bundled_patches_preflight_and_compact_script(tmp_path):
    wayvr_patches = get_bundled_wayvr_patches()
    wivrn_patches = get_bundled_wivrn_patches()
    assert len(wayvr_patches) == 8
    assert len(wivrn_patches) == 2

    results = run_preflight_checks(AppConfig())
    assert any(r.check_id == "wivrn" for r in results)
    assert any(r.check_id == "slimevr" for r in results)

    ok_skip, msg_skip = install_slimevr("skip", AppConfig(), lambda _m: None)
    assert ok_skip is True
    assert "skip" in msg_skip.lower()

    script = render_compact_wivrn_session_sh(
        AppConfig(
            companion_cmd="/usr/bin/vrcx-0",
            auto_start_slimevr=True,
            slimevr_cmd="flatpak run dev.slimevr.SlimeVR",
        )
    )
    lines = [ln for ln in script.splitlines() if ln.strip()]
    assert len(lines) <= 9
    assert "'$HOME" not in script
    assert "dev.slimevr.SlimeVR" in script
    sh_path = tmp_path / "wivrn-session.sh"
    sh_path.write_text(script, encoding="utf-8")
    assert subprocess.run(["sh", "-n", str(sh_path)], check=False).returncode == 0


def test_build_deps_precheck_detects_missing_vulkan_headers(monkeypatch):
    import vr_deck.fork_builder as fb

    monkeypatch.setattr(fb, "detect_distro_id", lambda: "arch")
    monkeypatch.setattr(fb, "_dep_present", lambda _k, _v: True)
    missing_all, hint_all = find_missing_build_deps(("wivrn", "wayvr", "vrcx0"), distro="arch")
    assert missing_all == []
    assert hint_all == ""

    monkeypatch.setattr(
        fb,
        "_dep_present",
        lambda kind, key: not (kind == "path" and key == "/usr/include/vulkan/vulkan.h"),
    )
    missing, hint = find_missing_build_deps("wivrn")
    assert missing == ["vulkan-headers"]
    assert hint == "sudo pacman -S --needed vulkan-headers"

    logs: list[str] = []
    ok, msg = install_wivrn("patched", logs.append)
    assert ok is False
    assert "vulkan-headers" in msg
    assert any("sudo pacman -S --needed vulkan-headers" in ln for ln in logs)

    # Test automatic rustup default initialization when cargo shim has no default toolchain
    cargo_state = {"ready": False}
    ran: list[list[str]] = []

    monkeypatch.setattr(fb.shutil, "which", lambda t: f"/usr/bin/{t}" if t in ("cargo", "rustup") else None)
    monkeypatch.setattr(
        fb.subprocess,
        "run",
        lambda *_a, **_kw: type("P", (), {"returncode": 0 if cargo_state["ready"] else 1})(),
    )

    def fake_stream(cmd, *_a, **_kw):
        ran.append(cmd)
        if cmd == ["rustup", "default", "stable"]:
            cargo_state["ready"] = True
            return 0
        return 1

    monkeypatch.setattr(fb, "_run_stream", fake_stream)
    rust_logs: list[str] = []
    ok_rust, msg_rust = fb._ensure_rust_toolchain(rust_logs.append)
    assert ok_rust is True and msg_rust == ""
    assert ["rustup", "default", "stable"] in ran


def test_tailer_and_proc_probe(tmp_path):
    big = tmp_path / "big.log"
    lines = [f"line-{i:05d} " + ("x" * 100) for i in range(1000)]
    big.write_text("\n".join(lines) + "\n", encoding="utf-8")
    tailer = IncrementalFileTailer(big, initial_lines=10)
    first = tailer.poll()
    assert len(first) == 10
    assert first[-1].startswith("line-00999 ")
    assert tailer.poll() == []

    st = probe_vr_status(AppConfig())
    assert isinstance(st, VrStatus)


def test_gui_main_window_bilingual_smoke(monkeypatch, tmp_path):
    from PySide6.QtWidgets import QApplication
    import vr_deck.ui.main_window as mw
    from vr_deck.ui.widgets import StatusPill

    cfg_path = tmp_path / "config.json"
    monkeypatch.setenv("QT_QPA_PLATFORM", "offscreen")
    monkeypatch.setenv("XDG_STATE_HOME", str(tmp_path / "state"))
    monkeypatch.setattr(mw, "load_config", lambda: load_config(cfg_path))
    monkeypatch.setattr(mw, "save_config", lambda c: save_config(c, cfg_path))
    app = QApplication.instance() or QApplication([])
    pill = StatusPill("ON", "ok")
    pill.set_state("ok", "ON")
    assert pill._cur_state == "ok"

    win = mw.MainWindow(start_osc=False)
    assert win.tabs.count() == 3
    win.tab_home._on_checks_ready(run_preflight_checks(AppConfig()), "NVIDIA")
    assert win.tab_home.checks_list_layout.count() >= 8
    for _ in range(4):
        win.cmb_lang.setCurrentIndex(0)  # RU
        assert win.tabs.tabText(0) == "Главная"
        win.cmb_lang.setCurrentIndex(1)  # EN
        assert win.tabs.tabText(0) == "Home"
    win.force_quit()
    win.deleteLater()
    app.processEvents()
    os.environ.pop("QT_QPA_PLATFORM", None)


def test_fedora_build_deps_and_unsupported_distro(monkeypatch):
    import vr_deck.fork_builder as fb

    monkeypatch.setattr(fb, "detect_distro_id", lambda: "fedora")
    monkeypatch.setattr(fb, "_dep_present", lambda kind, key: (kind, key) not in {
        ("path", "/usr/include/vulkan/vulkan.h"),
        ("pc", "openssl"),
    })
    missing, hint = find_missing_build_deps("wivrn")
    assert missing == ["vulkan-headers", "openssl-devel"]
    assert hint == "sudo dnf install vulkan-headers openssl-devel"

    monkeypatch.setattr(fb, "is_immutable_distro", lambda: True)
    _, immutable_hint = find_missing_build_deps("wivrn")
    assert "rpm-ostree install" in immutable_hint
    ok, msg = install_build_deps("wivrn", lambda _m: None)
    assert ok is False
    assert "rpm-ostree" in msg

    assert build_deps_supported("gentoo") is False
    assert find_missing_build_deps("wivrn", distro="gentoo") == ([], "")


def test_run_stream_tail_and_no_missing_deps(monkeypatch):
    import vr_deck.fork_builder as fb

    logs: list[str] = []
    tail: list[str] = []
    rc = fb._run_stream(
        [sys.executable, "-c", "print('boom'); raise SystemExit(3)"],
        None,
        logs.append,
        tail=tail,
    )
    assert rc == 3
    assert "boom" in tail
    assert "Last output:" in fb._tail_hint(tail)

    monkeypatch.setattr(fb, "find_missing_build_deps", lambda *_a, **_kw: ([], ""))
    monkeypatch.setattr(fb, "build_deps_supported", lambda *_a, **_kw: True)
    ok, msg = install_build_deps("wivrn", lambda _m: None)
    assert ok is True
    assert "already installed" in msg


def test_setup_wizard_smoke(monkeypatch, tmp_path):
    from PySide6.QtWidgets import QApplication
    from vr_deck.ui.setup_wizard import SetupWizard

    monkeypatch.setenv("QT_QPA_PLATFORM", "offscreen")
    monkeypatch.setenv("XDG_CONFIG_HOME", str(tmp_path / "config"))
    app = QApplication.instance() or QApplication([])
    cfg = AppConfig(onboarding_completed=False)
    saved: list[AppConfig] = []
    wizard = SetupWizard(lambda: cfg, saved.append, lambda _m: None)

    assert wizard.stack.count() == 3
    assert wizard.cmb_hr.count() == 4

    # The runner locale decides the initial language, so switch explicitly.
    lang_idx = {wizard.cmb_lang.itemData(i): i for i in range(wizard.cmb_lang.count())}
    wizard.cmb_lang.setCurrentIndex(lang_idx["ru"])
    wizard.cmb_lang.setCurrentIndex(lang_idx["en"])
    assert cfg.language == "en"
    assert wizard.lbl_title.text() == tr("en", "wiz.title")
    assert saved

    wizard.retranslate("en")
    wizard._go_next()
    assert wizard.stack.currentIndex() == 1
    wizard.cmb_hr.setCurrentIndex(0)  # none
    wizard._go_next()
    assert wizard.stack.currentIndex() == 2
    assert wizard.btn_next.text() == tr("en", "wiz2.setup_btn")

    wizard.retranslate("ru")
    assert wizard.lbl_title.text() == "Настройка VR Deck"
    wizard.shutdown()
    wizard.deleteLater()
    app.processEvents()
    os.environ.pop("QT_QPA_PLATFORM", None)


def test_parse_host_port_variants():
    assert parse_host_port("127.0.0.1:9000") == ("127.0.0.1", 9000)
    assert parse_host_port("localhost") == ("localhost", 9000)
    assert parse_host_port("[::1]:9100") == ("::1", 9100)
    assert parse_host_port("2001:db8::1") == ("2001:db8::1", 9000)
    for bad in ("", "host:0", "host:70000", "[::1"):
        try:
            parse_host_port(bad)
        except ValueError:
            pass
        else:
            raise AssertionError(f"{bad!r} should fail")


def test_config_sanitize_and_bool_strings(tmp_path):
    p = tmp_path / "config.json"
    p.write_text(
        json.dumps(
            {
                "chatbox_compact": "false",
                "enable_stats": "no",
                "vrchat_port": 99999,
                "http_port": 1,
                "osc_interval_sec": 0.1,
                "hr_source": "bogus",
                "miband7_mac": "aa-bb-cc-dd-ee-ff",
                "miband7_auth_key": "0x" + "AB" * 16,
            }
        ),
        encoding="utf-8",
    )
    cfg = load_config(p)
    assert cfg.chatbox_compact is False
    assert cfg.enable_stats is False
    assert cfg.vrchat_port == 65535
    assert cfg.http_port == 1024
    assert cfg.osc_interval_sec == 1.5
    assert cfg.hr_source == "miband7"
    assert cfg.miband7_mac == "AA:BB:CC:DD:EE:FF"
    assert cfg.miband7_auth_key == "ab" * 16

    partial = AppConfig(miband7_auth_key="deadbeef")
    sanitize_config(partial)
    assert partial.miband7_auth_key == ""


def test_autostart_roundtrip(tmp_path, monkeypatch):
    monkeypatch.setenv("XDG_CONFIG_HOME", str(tmp_path / "config"))
    exe = tmp_path / "vr-deck"
    exe.write_text("#!/bin/sh\n", encoding="utf-8")
    exe.chmod(0o755)

    ok, msg = set_autostart(True, exe=str(exe))
    assert ok, msg
    assert autostart_enabled()
    entry = (tmp_path / "config" / "autostart" / "vr-deck.desktop").read_text(encoding="utf-8")
    assert f"Exec={exe} --minimized" in entry
    assert "X-GNOME-Autostart-enabled=true" in entry

    ok, msg = set_autostart(False)
    assert ok, msg
    assert not autostart_enabled()


def test_diagnostics_report_smoke():
    report = build_diagnostics_report(AppConfig(), run_preflight_checks(AppConfig()))
    assert "VR Deck 1.0.0" in report
    assert "Environment checks:" in report
    assert "wivrn:" in report


def test_send_test_message_uses_udp(monkeypatch):
    import vr_deck.osc_service as osc

    sent: list[tuple[bytes, tuple[str, int]]] = []

    class FakeSocket:
        def __enter__(self):
            return self

        def __exit__(self, *_exc):
            return False

        def sendto(self, payload, target):
            sent.append((payload, target))

    monkeypatch.setattr(osc.socket, "socket", lambda *_a, **_kw: FakeSocket())
    logs: list[str] = []
    engine = osc.OscBridgeEngine(
        AppConfig(vrchat_host="127.0.0.1", vrchat_port=9000),
        on_log=logs.append,
    )
    ok, msg = engine.send_test_message()
    assert ok, msg
    assert len(sent) == 3
    assert all(target == ("127.0.0.1", 9000) for _, target in sent)
    assert any(b"/chatbox/input" in payload for payload, _ in sent)
    assert logs

    def raising_socket(*_a, **_kw):
        raise OSError("network down")

    monkeypatch.setattr(osc.socket, "socket", raising_socket)
    ok, msg = engine.send_test_message()
    assert ok is False
    assert "network down" in msg


def test_rssi_monitor_dialog_smoke(monkeypatch):
    import time
    from PySide6.QtWidgets import QApplication
    from miband7_ble_hr import RssiSample
    from vr_deck.ui.rssi_window import RssiMonitorDialog

    monkeypatch.setenv("QT_QPA_PLATFORM", "offscreen")
    app = QApplication.instance() or QApplication([])
    dlg = RssiMonitorDialog(initial_mac="", lang="ru", auto_start=False)
    dlg._on_sample(
        RssiSample(
            mac="11:22:33:44:55:66",
            name="TestBand",
            rssi=-62,
            ts=time.monotonic(),
            dt_ms=98.5,
            connected=False,
        )
    )
    assert dlg.lbl_dbm.text() == "-62 dBm"
    assert len(dlg.chart._samples) == 1
    assert dlg.chart._samples[-1] == -62
    dlg.shutdown()
    dlg.deleteLater()
    app.processEvents()
    os.environ.pop("QT_QPA_PLATFORM", None)


def test_register_openvr_runtime(tmp_path):
    from vr_deck.fork_builder import register_openvr_runtime

    runtime_dir = tmp_path / "xrizer"
    openvr_dir = tmp_path / "openvr"
    vrpath = register_openvr_runtime(runtime_dir, openvr_dir=openvr_dir)
    assert vrpath.is_file()
    data = json.loads(vrpath.read_text(encoding="utf-8"))
    assert data["runtime"] == [str(runtime_dir)]
    assert data["version"] == 1


def test_set_vrchat_launch_options_in_vdf():
    from vr_deck.fork_builder import set_vrchat_launch_options_in_vdf

    sample = (
        '\t\t\t\t\t"438100"\n'
        '\t\t\t\t\t{\n'
        '\t\t\t\t\t\t"LastPlayed"\t\t"1797248760"\n'
        '\t\t\t\t\t}\n'
    )
    updated, changed = set_vrchat_launch_options_in_vdf(sample)
    assert changed is True
    assert '"LaunchOptions"\t\t"PRESSURE_VESSEL_IMPORT_OPENXR_1_RUNTIMES=1 %command%"' in updated

    # Idempotent on second run
    updated2, changed2 = set_vrchat_launch_options_in_vdf(updated)
    assert changed2 is False
    assert updated2 == updated

    # Preserves existing custom options
    with_custom = (
        '\t\t\t\t\t"438100"\n'
        '\t\t\t\t\t{\n'
        '\t\t\t\t\t\t"LaunchOptions"\t\t"%command% --no-vr"\n'
        '\t\t\t\t\t}\n'
    )
    updated3, changed3 = set_vrchat_launch_options_in_vdf(with_custom)
    assert changed3 is True
    assert '"LaunchOptions"\t\t"PRESSURE_VESSEL_IMPORT_OPENXR_1_RUNTIMES=1 %command% --no-vr"' in updated3


def test_detect_installed_software_and_native_theme(monkeypatch):
    from PySide6.QtWidgets import QApplication
    from vr_deck.preflight import detect_installed_software
    from vr_deck.ui.theme import build_native_stylesheet

    monkeypatch.setenv("QT_QPA_PLATFORM", "offscreen")
    app = QApplication.instance() or QApplication([])
    qss = build_native_stylesheet(app)
    assert "QMainWindow" in qss
    assert "QTabBar::tab:selected" in qss

    found = detect_installed_software(AppConfig())
    assert isinstance(found, dict)
    os.environ.pop("QT_QPA_PLATFORM", None)


def test_vrcx0_aur_helper_and_repo_check(monkeypatch):
    import vr_deck.fork_builder as fb

    monkeypatch.setattr(fb, "detect_distro_id", lambda: "arch")
    monkeypatch.setattr(fb.shutil, "which", lambda cmd: "/usr/bin/yay" if cmd == "yay" else None)
    assert fb.find_aur_helper() == "yay"

    monkeypatch.setattr(fb, "check_aur_package", lambda pkg="vrcx-0-bin": (True, "2.37.0-1"))
    calls = []
    monkeypatch.setattr(fb, "_run_stream", lambda cmd, cwd, log_cb, stop_ev, tail=None: calls.append(cmd) or 0)
    cfg = AppConfig()
    ok, msg = fb.install_vrcx0("aur", cfg, lambda _m: None)
    assert ok is True
    assert calls == [["yay", "-S", "--needed", "--noconfirm", "vrcx-0-bin"]]
    assert cfg.companion_cmd == "vrcx-0"

    monkeypatch.setattr(fb, "find_aur_helper", lambda: None)
    ok2, msg2 = fb.install_vrcx0("aur", cfg, lambda _m: None)
    assert ok2 is False
    assert "aur" in msg2.lower() or "yay" in msg2.lower()


def test_audio_standby_guard_restores_pc_audio(monkeypatch):
    from vr_deck.vr_session import AudioStandbyGuard

    guard = AudioStandbyGuard()
    calls = []
    state = {
        "sink": "wivrn.sink",
        "source": "wivrn.source",
        "sinks": "563\twivrn.sink\tPipeWire\ts16le 2ch 48000Hz\tSUSPENDED\n769\talsa_output.usb\tPipeWire\ts24le 2ch 48000Hz\tRUNNING\n",
        "sources": "562\twivrn.source\tPipeWire\ts16le 1ch 48000Hz\tSUSPENDED\n770\talsa_input.usb\tPipeWire\ts24le 1ch 48000Hz\tRUNNING\n",
    }

    def fake_pactl(*args):
        calls.append(args)
        if args == ("get-default-sink",):
            return state["sink"]
        if args == ("get-default-source",):
            return state["source"]
        if args == ("list", "short", "sinks"):
            return state["sinks"]
        if args == ("list", "short", "sources"):
            return state["sources"]
        if args[0] == "set-default-sink":
            state["sink"] = args[1]
        if args[0] == "set-default-source":
            state["source"] = args[1]
        return ""

    monkeypatch.setattr(AudioStandbyGuard, "_pactl_out", staticmethod(fake_pactl))
    monkeypatch.setattr("vr_deck.vr_session.shutil.which", lambda c: "/usr/bin/pactl" if c == "pactl" else None)

    assert guard.tick(wivrn_active=True) == []  # 1st poll: debounce
    res = guard.tick(wivrn_active=True)      # 2nd poll: suspended -> restore
    assert "sink -> alsa_output.usb" in res
    assert "source -> alsa_input.usb" in res
    assert state["sink"] == "alsa_output.usb"
    assert state["source"] == "alsa_input.usb"


def test_audio_standby_guard_switches_to_wivrn_on_connect(monkeypatch):
    from vr_deck.vr_session import AudioStandbyGuard

    guard = AudioStandbyGuard()
    state = {
        "sink": "alsa_output.usb",
        "source": "alsa_input.usb",
        "sinks": "563\twivrn.sink\tPipeWire\ts16le 2ch 48000Hz\tIDLE\n769\talsa_output.usb\tPipeWire\ts24le 2ch 48000Hz\tRUNNING\n",
        "sources": "562\twivrn.source\tPipeWire\ts16le 1ch 48000Hz\tIDLE\n770\talsa_input.usb\tPipeWire\ts24le 1ch 48000Hz\tRUNNING\n",
    }

    def fake_pactl(*args):
        if args == ("get-default-sink",):
            return state["sink"]
        if args == ("get-default-source",):
            return state["source"]
        if args == ("list", "short", "sinks"):
            return state["sinks"]
        if args == ("list", "short", "sources"):
            return state["sources"]
        if args[0] == "set-default-sink":
            state["sink"] = args[1]
        if args[0] == "set-default-source":
            state["source"] = args[1]
        return ""

    monkeypatch.setattr(AudioStandbyGuard, "_pactl_out", staticmethod(fake_pactl))
    monkeypatch.setattr("vr_deck.vr_session.shutil.which", lambda c: "/usr/bin/pactl" if c == "pactl" else None)

    res = guard.tick(wivrn_active=True)
    assert "sink -> wivrn.sink" in res
    assert "source -> wivrn.source" in res
    assert state["sink"] == "wivrn.sink"
    assert state["source"] == "wivrn.source"
    # Subsequent polls do not re-switch if already handled
    assert guard.tick(wivrn_active=True) == []
    # Disconnect restores saved PC audio
    res2 = guard.tick(wivrn_active=False)
    assert "sink -> alsa_output.usb" in res2
    assert "source -> alsa_input.usb" in res2


def test_osc_bluez_inprogress_auto_recovery(monkeypatch):
    import vr_deck.osc_service as osc

    eng = osc.OscBridgeEngine(AppConfig())
    resets = []
    monkeypatch.setattr(eng, "_recover_bluez_adapter", lambda: resets.append(1))
    eng._on_hr_status("miband7", "[org.bluez.Error.InProgress] In Progress")
    assert resets == []
    eng._on_hr_status("miband7", "[org.bluez.Error.InProgress] In Progress")
    # Background thread runs _recover_bluez_adapter shortly
    import time as _t
    for _ in range(20):
        if resets:
            break
        _t.sleep(0.02)
    assert resets == [1]
