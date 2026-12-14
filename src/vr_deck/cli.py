"""Command-line entrypoints for VR Deck GUI, headless OSC bridge, preflight, and WiVRn hook."""
from __future__ import annotations

import argparse
import asyncio
import json
import signal
import sys
import threading
from dataclasses import asdict

from . import __version__
from .config import load_config, sanitize_config, save_config
from miband7_ble_hr import parse_auth_key, scan_ble_hr_devices
from .osc_service import OscBridgeEngine
from .preflight import run_preflight_checks
from .vr_session import run_wivrn_session_hook, write_compact_wivrn_session_sh


def parse_host_port(raw: str, default_port: int = 9000) -> tuple[str, int]:
    """Parse ``host``, ``host:port``, ``[::1]:9000``, or a bare IPv6 address."""
    value = (raw or "").strip()
    if not value:
        raise ValueError("empty host")
    if value.startswith("["):
        host, sep, rest = value[1:].partition("]")
        if not sep or not host:
            raise ValueError("invalid bracketed IPv6 address")
        if rest and not rest.startswith(":"):
            raise ValueError("invalid port separator")
        if rest:
            if not rest[1:]:
                raise ValueError("empty port")
            port = int(rest[1:])
        else:
            port = default_port
    elif value.count(":") == 1:
        host, port_text = value.rsplit(":", 1)
        port = int(port_text)
    else:
        host, port = value, default_port
    if not host:
        raise ValueError("empty host")
    if not 1 <= port <= 65535:
        raise ValueError("port must be between 1 and 65535")
    return host, port


def _run_osc_headless(args: argparse.Namespace) -> int:
    cfg = load_config()
    if args.source:
        cfg.hr_source = args.source
    if args.vrchat:
        try:
            cfg.vrchat_host, cfg.vrchat_port = parse_host_port(args.vrchat)
        except ValueError as exc:
            raise SystemExit(f"Invalid --vrchat value {args.vrchat!r}: {exc}") from exc
    if args.bind:
        cfg.http_bind = args.bind
    if args.port:
        cfg.http_port = args.port
    if args.mac:
        if getattr(args, "save_miband7", False) or cfg.hr_source != "ble_hr":
            cfg.miband7_mac = args.mac.strip().upper()
        else:
            cfg.ble_hr_mac = args.mac.strip().upper()
    if args.auth_key:
        try:
            cfg.miband7_auth_key = parse_auth_key(args.auth_key).hex()
        except ValueError as exc:
            raise SystemExit(f"Invalid --auth-key: {exc}") from exc
    if args.timeout:
        cfg.hr_timeout_sec = args.timeout
    if args.no_chatbox:
        cfg.enable_chatbox = False
    if args.no_params:
        cfg.enable_params = False
    if args.no_stats:
        cfg.enable_stats = False

    if args.port is not None and not 1024 <= args.port <= 65535:
        raise SystemExit("--port must be between 1024 and 65535")
    if args.timeout is not None and not 3.0 <= args.timeout <= 120.0:
        raise SystemExit("--timeout must be between 3 and 120 seconds")
    sanitize_config(cfg)

    if getattr(args, "scan", False):
        matches = asyncio.run(scan_ble_hr_devices())
        for kind, rssi, addr, name, uuids in matches:
            print(f"[{kind:7}] {addr}  RSSI={rssi:>4}  {name}  uuids={uuids}")
        return 0

    if getattr(args, "save_miband7", False):
        if not args.auth_key:
            raise SystemExit("--save-miband7 requires --auth-key <32-hex-chars>")
        save_config(cfg)
        print(f"Saved Mi Band 7 config for MAC={cfg.miband7_mac or 'auto'}")
        return 0

    stop = threading.Event()
    signal.signal(signal.SIGINT, lambda *_: stop.set())
    signal.signal(signal.SIGTERM, lambda *_: stop.set())

    engine = OscBridgeEngine(cfg)
    engine.set_ble_debug(getattr(args, "debug", False))
    engine.start(cfg)
    while not stop.wait(0.5):
        if not engine.is_running:
            break
    engine.stop()
    return 0


def _add_osc_args(ap: argparse.ArgumentParser) -> None:
    ap.add_argument("--source", choices=["miband7", "ble_hr", "pulsoid", "http", "fake", "none"])
    ap.add_argument("--vrchat", help="VRChat OSC host:port (default 127.0.0.1:9000)")
    ap.add_argument("--bind", help="HTTP HR listener bind address")
    ap.add_argument("--port", type=int, help="HTTP HR listener port")
    ap.add_argument("--mac", help="Bluetooth MAC address")
    ap.add_argument("--auth-key", help="32-char hex Huami Auth Key (Mi Band 7)")
    ap.add_argument("--scan", action="store_true", help="Scan nearby BLE HR / Mi Band 7 devices")
    ap.add_argument("--save-miband7", action="store_true", help="Persist Mi Band 7 MAC/Auth Key")
    ap.add_argument("--debug", action="store_true", help="Verbose BLE debug frames")
    ap.add_argument("--timeout", type=float, help="Seconds before HR resets to 0")
    ap.add_argument("--no-chatbox", action="store_true")
    ap.add_argument("--no-params", action="store_true")
    ap.add_argument("--no-stats", action="store_true")


def main_osc(argv: list[str] | None = None) -> int:
    ap = argparse.ArgumentParser(prog="vr-deck-osc", description="Headless VRChat OSC + HR telemetry bridge")
    _add_osc_args(ap)
    return _run_osc_headless(ap.parse_args(argv))


def main(argv: list[str] | None = None) -> int:
    argv = list(sys.argv[1:] if argv is None else argv)
    if argv and argv[0] == "session-hook":
        return run_wivrn_session_hook(load_config())
    if argv and argv[0] == "write-hook":
        ok, msg = write_compact_wivrn_session_sh(load_config())
        print(msg)
        return 0 if ok else 1
    if argv and argv[0] == "preflight":
        rest = argv[1:]
        results = run_preflight_checks(load_config())
        if "--json" in rest:
            print(json.dumps([asdict(r) for r in results], ensure_ascii=False, indent=2))
        else:
            for res in results:
                print(f"[{res.status.upper():5}] {res.title}: {res.summary}")
        if "--strict" in rest and any(r.status == "error" for r in results):
            return 1
        return 0
    if argv and argv[0] == "diagnostics":
        from .diagnostics import build_diagnostics_report

        cfg = load_config()
        print(build_diagnostics_report(cfg, run_preflight_checks(cfg)), end="")
        return 0

    ap = argparse.ArgumentParser(prog="vr-deck", description="VR Deck: WiVRn, WayVR & VRChat OSC Control Deck")
    ap.add_argument("--version", action="version", version=f"%(prog)s {__version__}")
    ap.add_argument("--minimized", action="store_true", help="Start minimized to system tray")
    ap.add_argument("--start-osc", action="store_true", help="Start OSC engine immediately on GUI launch")
    ap.add_argument("--osc-only", action="store_true", help="Run headless OSC + telemetry bridge without GUI")
    ap.add_argument("--rssi", nargs="?", const="", default=None, metavar="MAC", help="Open real-time BLE RSSI signal strength meter window")
    _add_osc_args(ap)
    args = ap.parse_args(argv)

    if args.rssi is not None:
        from .ui import run_rssi_gui

        return run_rssi_gui(mac=args.rssi)
    if args.osc_only or args.scan or args.save_miband7:
        return _run_osc_headless(args)

    from .ui import run_gui

    return run_gui(minimized=args.minimized, start_osc=args.start_osc)


if __name__ == "__main__":
    raise SystemExit(main())
