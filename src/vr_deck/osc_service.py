"""VRChat OSC UDP encoder, multi-source HR bridge engine, and live telemetry snapshot service."""
from __future__ import annotations

import asyncio
import json
import math
import socket
import struct
import subprocess
import threading
import time
import urllib.request
from dataclasses import dataclass
from http.server import BaseHTTPRequestHandler, HTTPServer
from typing import Callable, Optional
from urllib.parse import parse_qs, urlparse

from .config import AppConfig
from miband7_ble_hr import GenericBLEHRMonitor, MiBand7BLEMonitor, parse_auth_key
from .telemetry import SystemTelemetry, TelemetryCollector, format_vrchat_chatbox
from .vr_session import release_ble_lock, try_acquire_ble_lock


def _pad(b: bytes) -> bytes:
    return b + b"\0" * ((-len(b)) % 4)


def encode_osc_message(address: str, *args: object) -> bytes:
    """Encode an OSC 1.0 UDP datagram message (bool/int/float/str)."""
    tags, data = ",", b""
    for a in args:
        if isinstance(a, bool):
            tags += "T" if a else "F"
        elif isinstance(a, int):
            tags += "i"
            data += struct.pack(">i", a)
        elif isinstance(a, float):
            tags += "f"
            data += struct.pack(">f", a)
        else:
            tags += "s"
            data += _pad(str(a).encode("utf-8") + b"\0")
    return _pad(address.encode("utf-8") + b"\0") + _pad(tags.encode("utf-8") + b"\0") + data


class _ReuseHTTPServer(HTTPServer):
    allow_reuse_address = True


@dataclass
class BridgeSnapshot:
    running: bool = False
    source: str = "miband7"
    bpm: int = 0
    hr_connected: bool = False
    hr_status: str = ""
    telemetry: Optional[SystemTelemetry] = None
    chatbox_preview: str = ""
    packets_sent: int = 0
    rapl_denied: bool = False


class OscBridgeEngine:
    """Thread-safe VRChat OSC + HR + Hardware Telemetry engine controllable from GUI or CLI."""

    def __init__(
        self,
        config: AppConfig,
        on_snapshot: Optional[Callable[[BridgeSnapshot], None]] = None,
        on_log: Optional[Callable[[str], None]] = None,
    ) -> None:
        self._lock = threading.RLock()
        self._config = config
        self._on_snapshot = on_snapshot
        self._on_log = on_log

        self._stop_ev = threading.Event()
        self._inprogress_hits = 0
        self._last_bt_reset = 0.0
        self._owns_ble_lock = False
        self._main_thread: Optional[threading.Thread] = None
        self._http_srv: Optional[_ReuseHTTPServer] = None
        self._hr_state = {"bpm": 0, "ts": 0.0, "status": ""}
        self._packets_sent = 0
        self._running = False
        self._ble_debug = False
        self._last_send_error = ""

    def _log(self, msg: str) -> None:
        if self._on_log is not None:
            self._on_log(msg)
        else:
            print(msg, flush=True)

    @property
    def is_running(self) -> bool:
        with self._lock:
            return self._running

    def update_config(self, config: AppConfig) -> None:
        with self._lock:
            self._config = config

    def set_ble_debug(self, debug: bool) -> None:
        with self._lock:
            self._ble_debug = debug

    def send_test_message(self, note: str = "VR Deck OSC test") -> tuple[bool, str]:
        """Send a one-shot chatbox + HR packet so users can verify VRChat OSC quickly."""
        with self._lock:
            cfg = self._config
        host = (cfg.vrchat_host or "127.0.0.1").strip()
        try:
            port = int(cfg.vrchat_port)
        except (TypeError, ValueError):
            port = 9000
        target = (host, port)
        try:
            with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as sock:
                sock.sendto(encode_osc_message("/chatbox/input", note[:144], True, False), target)
                sock.sendto(encode_osc_message("/avatar/parameters/HR", 72), target)
                sock.sendto(encode_osc_message("/avatar/parameters/isHRConnected", True), target)
        except OSError as exc:
            msg = f"OSC test failed for {host}:{port}: {exc}"
            self._log(msg)
            return False, msg
        msg = f"OSC test sent to {host}:{port} (chatbox + HR=72)"
        self._log(msg)
        return True, msg

    def _send_raw_packet(self, sock: socket.socket, target: tuple[str, int], payload: bytes) -> bool:
        try:
            sock.sendto(payload, target)
        except OSError as exc:
            error = str(exc)
            if error != self._last_send_error:
                self._last_send_error = error
                self._log(f"[osc] send to {target[0]}:{target[1]} failed: {error}")
            return False
        self._last_send_error = ""
        return True

    def _send_packet(self, sock: socket.socket, target: tuple[str, int], address: str, value: object) -> bool:
        return self._send_raw_packet(sock, target, encode_osc_message(address, value))

    def start(self, config: Optional[AppConfig] = None) -> None:
        with self._lock:
            if self._running:
                if config is not None:
                    self._config = config
                return
            if config is not None:
                self._config = config
            self._stop_ev.clear()
            self._hr_state = {"bpm": 0, "ts": 0.0, "status": ""}
            self._last_send_error = ""
            self._running = True
            self._main_thread = threading.Thread(
                target=self._run_loop,
                name="vr-deck-osc",
                daemon=True,
            )
            self._main_thread.start()

    def stop(self) -> None:
        with self._lock:
            if not self._running:
                return
            self._stop_ev.set()
            srv = self._http_srv
            self._http_srv = None
            thread = self._main_thread
        if srv is not None:
            try:
                srv.shutdown()
                srv.server_close()
            except Exception:
                pass
        if thread is not None:
            thread.join(timeout=4.0)
        with self._lock:
            self._running = False
            source = self._config.hr_source
        self._emit_snapshot(BridgeSnapshot(running=False, source=source))
        self._log("[osc] stopped")

    def _emit_snapshot(self, snap: BridgeSnapshot) -> None:
        if self._on_snapshot is not None:
            self._on_snapshot(snap)

    def _start_http_source(self, bind: str, port: int) -> None:
        engine = self

        class Handler(BaseHTTPRequestHandler):
            def _send_json(self, code: int, payload: dict[str, object]) -> None:
                raw = json.dumps(payload).encode()
                self.send_response(code)
                self.send_header("Content-Type", "application/json")
                self.send_header("Content-Length", str(len(raw)))
                self.end_headers()
                self.wfile.write(raw)

            def _take(self, body: bytes = b"") -> None:
                parsed = urlparse(self.path)
                if parsed.path == "/health":
                    with engine._lock:
                        cur_bpm = engine._hr_state["bpm"]
                    self._send_json(200, {"ok": True, "bpm": cur_bpm})
                    return
                q = parse_qs(parsed.query)
                raw_bpm: object = None
                if "bpm" in q:
                    raw_bpm = q["bpm"][0]
                elif body:
                    try:
                        raw_bpm = json.loads(body).get("bpm")
                    except Exception:
                        raw_bpm = body.decode(errors="ignore").strip()
                try:
                    val = int(float(str(raw_bpm)))
                    if val < 0 or val > 255:
                        raise ValueError("bpm out of range")
                    with engine._lock:
                        engine._hr_state.update(bpm=val, ts=time.time())
                    self._send_json(200, {"ok": True, "bpm": val})
                except Exception:
                    self._send_json(400, {"ok": False})

            def do_GET(self) -> None:
                self._take()

            def do_POST(self) -> None:
                try:
                    n = int(self.headers.get("Content-Length") or 0)
                except ValueError:
                    n = 0
                if n < 0 or n > 4096:
                    self._send_json(413, {"ok": False, "error": "body too large"})
                    return
                self._take(self.rfile.read(n))

            def log_message(self, *args: object) -> None:
                pass

        try:
            srv = _ReuseHTTPServer((bind, port), Handler)
            with self._lock:
                self._http_srv = srv
            threading.Thread(target=srv.serve_forever, daemon=True, name="vr-deck-http-hr").start()
            self._log(f"[http] listening on {bind}:{port} -> /hr?bpm=72")
        except OSError as exc:
            self._log(f"[http] failed to bind {bind}:{port}: {exc}")

    def _start_pulsoid_source(self, token: str) -> None:
        if not token:
            self._log("[pulsoid] missing token; configure Pulsoid token first")
            return

        def run() -> None:
            req = urllib.request.Request(
                "https://dev.pulsoid.net/api/v1/data/heart_rate/latest",
                headers={"Authorization": f"Bearer {token}"},
            )
            self._log("[pulsoid] polling started")
            while not self._stop_ev.is_set():
                try:
                    with urllib.request.urlopen(req, timeout=5) as resp:
                        data = json.load(resp)
                    val = int(data["data"]["heart_rate"])
                    if 0 <= val <= 300:
                        with self._lock:
                            self._hr_state.update(bpm=val, ts=time.time())
                except Exception as exc:
                    self._log(f"[pulsoid] {exc}")
                self._stop_ev.wait(2.0)

        threading.Thread(target=run, daemon=True, name="vr-deck-pulsoid").start()

    def _on_hr_bpm(self, source: str, bpm: int) -> None:
        with self._lock:
            was_active = (
                self._hr_state["bpm"] > 0
                and self._hr_state.get("status") == "ok"
                and (time.time() - self._hr_state["ts"]) < 10.0
            )
            self._hr_state.update(bpm=bpm, ts=time.time(), status="ok")
        if not was_active:
            self._log(f"[{source}] live HR active: {bpm} BPM")

    def _stop_bluez_scan(self) -> None:
        self._log("[ble] BlueZ busy (InProgress) — stopping active scan...")
        try:
            subprocess.run(["bluetoothctl", "scan", "off"], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, timeout=3, check=False)
        except Exception:
            pass

    def _recover_bluez_adapter(self) -> None:
        now = time.monotonic()
        if (now - self._last_bt_reset) < 60.0:
            return
        self._last_bt_reset = now
        self._log("[ble] BlueZ stuck (InProgress) — resetting adapter...")
        try:
            subprocess.run(["bluetoothctl", "power", "off"], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, timeout=4, check=False)
            time.sleep(1.0)
            subprocess.run(["bluetoothctl", "power", "on"], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, timeout=4, check=False)
        except Exception:
            pass

    def _on_hr_status(self, source: str, status: str) -> None:
        clean = status
        low = status.lower()
        if "unlikely error" in low or "device_confirm_passkey" in low or "not permitted" in low:
            clean = "Pair band in Bluetooth settings"
        elif "inprogress" in low or "in progress" in low:
            clean = "Bluetooth busy, resetting..."
            self._inprogress_hits += 1
            if self._inprogress_hits == 1:
                threading.Thread(target=self._stop_bluez_scan, daemon=True).start()
            elif self._inprogress_hits >= 2:
                self._inprogress_hits = 0
                threading.Thread(target=self._recover_bluez_adapter, daemon=True).start()
        else:
            self._inprogress_hits = 0
        with self._lock:
            prev = self._hr_state.get("status")
            self._hr_state["status"] = clean
        if clean and clean != prev and clean not in {"scanning", "connecting", "authenticating", "disconnected", "ok"}:
            self._log(f"[{source}] status: {clean}")

    def _start_miband7_source(self, mac: str, auth_key_hex: str) -> None:
        try:
            key_bytes = parse_auth_key(auth_key_hex)
        except Exception as exc:
            self._log(f"[miband7] auth key error: {exc}")
            return
        if not try_acquire_ble_lock():
            self._log("[miband7] another vr-deck instance already holds BLE lock; skipping duplicate BLE polling")
            return
        self._owns_ble_lock = True

        resolved_mac = mac.strip().upper() or None
        monitor = MiBand7BLEMonitor(
            resolved_mac,
            key_bytes,
            lambda bpm: self._on_hr_bpm("miband7", bpm),
            debug=self._ble_debug,
            log_fn=self._log,
            stop_event=self._stop_ev,
            status_cb=lambda st: self._on_hr_status("miband7", st),
        )
        threading.Thread(
            target=lambda: asyncio.run(monitor.run_forever()),
            daemon=True,
            name="vr-deck-miband7",
        ).start()
        self._log(f"[miband7] direct BLE mode (mac={resolved_mac or 'auto'})")

    def _start_ble_hr_source(self, mac: str) -> None:
        if not try_acquire_ble_lock():
            self._log("[ble-hr] another vr-deck instance already holds BLE lock; skipping duplicate BLE polling")
            return
        self._owns_ble_lock = True
        resolved_mac = mac.strip().upper() or None
        monitor = GenericBLEHRMonitor(
            resolved_mac,
            lambda bpm: self._on_hr_bpm("ble-hr", bpm),
            log_fn=self._log,
            stop_event=self._stop_ev,
            status_cb=lambda st: self._on_hr_status("ble-hr", st),
        )
        threading.Thread(
            target=lambda: asyncio.run(monitor.run_forever()),
            daemon=True,
            name="vr-deck-ble-hr",
        ).start()
        self._log(f"[ble-hr] standard 0x180D BLE mode (mac={resolved_mac or 'auto'})")

    def _run_loop(self) -> None:
        with self._lock:
            cfg = self._config

        sock = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
        collector = TelemetryCollector() if cfg.enable_stats else None
        if collector is not None:
            self._stop_ev.wait(0.25)

        source = cfg.hr_source
        if source == "http":
            self._start_http_source(cfg.http_bind, cfg.http_port)
        elif source == "pulsoid":
            self._start_pulsoid_source(cfg.pulsoid_token)
        elif source == "miband7":
            if cfg.miband7_auth_key:
                self._start_miband7_source(cfg.miband7_mac, cfg.miband7_auth_key)
            else:
                self._log("[miband7] missing Auth Key; running hardware/HMD telemetry only")
        elif source == "ble_hr":
            self._start_ble_hr_source(cfg.ble_hr_mac or cfg.miband7_mac)
        elif source == "fake":
            self._log("[fake] simulating heart rate waveform")
        elif source == "none":
            self._log("[osc] heart rate disabled; hardware/HMD telemetry only")

        t0 = time.monotonic()
        rapl_warned = False

        try:
            while not self._stop_ev.is_set():
                with self._lock:
                    cfg = self._config

                if cfg.enable_stats and collector is None:
                    collector = TelemetryCollector()
                    self._stop_ev.wait(0.25)
                elif not cfg.enable_stats and collector is not None:
                    collector.close()
                    collector = None

                if cfg.hr_source == "fake":
                    sim = int(80 + 20 * math.sin((time.monotonic() - t0) / 5.0))
                    with self._lock:
                        self._hr_state.update(bpm=sim, ts=time.time())

                hr_enabled = cfg.hr_source != "none"
                with self._lock:
                    hr_ts = float(self._hr_state["ts"])
                    hr_bpm = int(self._hr_state["bpm"])
                    hr_status_raw = str(self._hr_state.get("status") or "")
                ok = hr_enabled and (time.time() - hr_ts) < max(3.0, cfg.hr_timeout_sec) and hr_bpm > 0
                bpm = hr_bpm if ok else 0
                stats = collector.sample() if collector is not None else None

                if collector is not None and collector.rapl_denied and not rapl_warned:
                    rapl_warned = True
                    self._log(
                        "[stats] intel-rapl unreadable (/sys/class/powercap/intel-rapl:0/energy_uj); CPU watts omitted"
                    )

                host = (cfg.vrchat_host or "127.0.0.1").strip()
                try:
                    port = int(cfg.vrchat_port)
                except (TypeError, ValueError):
                    port = 9000
                target = (host, port)
                if cfg.enable_params:
                    param_msgs: list[tuple[str, object]] = []
                    if hr_enabled:
                        param_msgs.extend([
                            ("/avatar/parameters/HR", bpm),
                            ("/avatar/parameters/onesHR", bpm % 10),
                            ("/avatar/parameters/tensHR", (bpm // 10) % 10),
                            ("/avatar/parameters/hundredsHR", bpm // 100),
                            ("/avatar/parameters/HRPercent", min(bpm, 255) / 255.0),
                            ("/avatar/parameters/isHRConnected", ok),
                            ("/avatar/parameters/isHRActive", ok),
                        ])
                    if stats is not None:
                        if stats.hmd_battery_pct is not None:
                            param_msgs.append(("/avatar/parameters/HMDBattery", stats.hmd_battery_pct / 100.0))
                            param_msgs.append(("/avatar/parameters/HMDCharging", stats.hmd_charging))
                        if stats.cpu_pct is not None:
                            param_msgs.append(("/avatar/parameters/CPULoad", stats.cpu_pct / 100.0))
                        if stats.gpu_pct is not None:
                            param_msgs.append(("/avatar/parameters/GPULoad", stats.gpu_pct / 100.0))
                    for addr, val in param_msgs:
                        if self._send_packet(sock, target, addr, val):
                            self._packets_sent += 1

                msg = format_vrchat_chatbox(
                    bpm if ok else None,
                    stats,
                    show_hr=hr_enabled and cfg.chatbox_show_hr,
                    show_hmd=cfg.chatbox_show_hmd,
                    show_cpu=cfg.chatbox_show_cpu,
                    show_gpu=cfg.chatbox_show_gpu,
                    custom_note=cfg.chatbox_custom_note,
                    compact=cfg.chatbox_compact,
                )
                if cfg.enable_chatbox and msg:
                    payload = encode_osc_message("/chatbox/input", msg, True, False)
                    if self._send_raw_packet(sock, target, payload):
                        self._packets_sent += 1

                self._emit_snapshot(
                    BridgeSnapshot(
                        running=True,
                        source=cfg.hr_source,
                        bpm=bpm,
                        hr_connected=ok,
                        hr_status="ok" if ok else hr_status_raw,
                        telemetry=stats,
                        chatbox_preview=msg,
                        packets_sent=self._packets_sent,
                        rapl_denied=bool(collector and collector.rapl_denied),
                    )
                )
                self._stop_ev.wait(max(1.5, float(cfg.osc_interval_sec)))
        finally:
            with self._lock:
                srv = self._http_srv
                self._http_srv = None
            if srv is not None:
                try:
                    srv.shutdown()
                    srv.server_close()
                except Exception:
                    pass
            if collector is not None:
                collector.close()
            try:
                sock.close()
            except Exception:
                pass
            if self._owns_ble_lock:
                release_ble_lock()
                self._owns_ble_lock = False
            with self._lock:
                self._running = False
