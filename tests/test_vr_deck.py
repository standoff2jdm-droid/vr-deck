"""Unit tests for VR Deck core telemetry, Mi Band 7 BLE protocol, OSC framing, config, and patches."""
from __future__ import annotations

import math
import struct

from vr_deck.config import AppConfig, load_config, save_config
from vr_deck.fork_builder import get_bundled_wayvr_patches
from vr_deck.miband7_ble import (
    Huami2021Decoder,
    Huami2021Encoder,
    PPGHeartRateEstimator,
    ecdh_generate_keypair,
    ecdh_shared_secret,
    parse_auth_key,
    parse_hr_measurement,
    parse_services_list,
)
from vr_deck.osc_service import encode_osc_message
from vr_deck.preflight import run_preflight_checks
from vr_deck.telemetry import SystemTelemetry, format_vrchat_chatbox


def test_encode_osc_message_padding_and_types():
    pkt = encode_osc_message("/avatar/parameters/HR", 75)
    assert len(pkt) % 4 == 0
    assert pkt.startswith(b"/avatar/parameters/HR\x00\x00\x00,i\x00\x00")
    assert struct.unpack(">i", pkt[-4:])[0] == 75

    pkt_bool = encode_osc_message("/avatar/parameters/isHRConnected", True)
    assert pkt_bool.endswith(b",T\x00\x00")


def test_chatbox_formatting_and_144_limit():
    stats = SystemTelemetry(
        cpu_pct=34,
        cpu_temp_c=65,
        cpu_power_w=71.2,
        gpu_pct=61,
        gpu_temp_c=69,
        gpu_power_w=82.4,
        hmd_battery_pct=88,
        hmd_charging=True,
    )
    msg = format_vrchat_chatbox(78, stats)
    assert "78 BPM" in msg
    assert "VR 88%+" in msg
    assert "CPU 34% · 71W · 65°C" in msg
    assert "GPU 61% · 82W · 69°C" in msg
    assert len(msg) <= 144

    long_note = format_vrchat_chatbox(72, stats, custom_note="x" * 200)
    assert len(long_note) == 144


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
        pkt = b"\x01\x00" + struct.pack("<i", val)
        est.feed_packet(pkt)
    bpm = est.estimate(now=10.0)
    assert 70 <= bpm <= 80


def test_config_roundtrip(tmp_path):
    p = tmp_path / "config.json"
    cfg = AppConfig(hr_source="fake", vrchat_port=9001, chatbox_custom_note="Hello VR")
    save_config(cfg, p)
    loaded = load_config(p)
    assert loaded.hr_source == "fake"
    assert loaded.vrchat_port == 9001
    assert loaded.chatbox_custom_note == "Hello VR"


def test_bundled_wayvr_patches_and_preflight():
    patches = get_bundled_wayvr_patches()
    assert len(patches) == 2
    assert any("openxr" in p.name for p in patches)
    assert any("keyboard" in p.name for p in patches)

    results = run_preflight_checks(AppConfig())
    assert len(results) >= 6
    assert any(r.check_id == "wivrn" for r in results)


def test_gui_main_window_smoke(monkeypatch):
    import os
    from PySide6.QtWidgets import QApplication
    from vr_deck.ui.main_window import MainWindow

    monkeypatch.setenv("QT_QPA_PLATFORM", "offscreen")
    app = QApplication.instance() or QApplication([])
    win = MainWindow(start_osc=False)
    assert win.tabs.count() == 5
    win.force_quit()
    app.processEvents()
    os.environ.pop("QT_QPA_PLATFORM", None)
