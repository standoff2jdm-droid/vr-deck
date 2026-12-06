"""Direct BLE heart-rate client for Xiaomi Mi Band 7 (Zepp OS / Huami 2021).

Implements:
- NIST B-163 (sect163r2) ECDH matching tiny-ECDH-c / Gadgetbridge ECDH_B163
- Huami 2021 chunked transport (endpoint framing, CRC32 + AES-128-ECB encryption, ACK)
- Endpoint 0x0082 auth handshake + 0x0000 service capability lookup
- Endpoint 0x001d real-time heart rate stream + raw PPG Goertzel fallback estimator
"""
from __future__ import annotations

import asyncio
import json
import math
import os
import secrets
import struct
import threading
import time
import zlib
from collections import deque
from pathlib import Path
from typing import Callable, Optional

from cryptography.hazmat.primitives.ciphers import Cipher, algorithms, modes

from .config import LEGACY_HR_OSC_DIR, LEGACY_MIBAND7_FILE

UUID_MIBAND_SERVICE = "0000fee0-0000-1000-8000-00805f9b34fb"
UUID_RAW_SENSOR_CTRL = "00000001-0000-3512-2118-0009af100700"
UUID_RAW_SENSOR_DATA = "00000002-0000-3512-2118-0009af100700"
UUID_CHUNKED_WRITE = "00000016-0000-3512-2118-0009af100700"
UUID_CHUNKED_READ = "00000017-0000-3512-2118-0009af100700"
UUID_HR_SERVICE = "0000180d-0000-1000-8000-00805f9b34fb"
UUID_HR_MEASURE = "00002a37-0000-1000-8000-00805f9b34fb"
UUID_HR_CONTROL = "00002a39-0000-1000-8000-00805f9b34fb"

EP_SERVICES = 0x0000
EP_CONFIG = 0x000A
EP_HEARTRATE = 0x001D
EP_AUTH = 0x0082

CONFIG_DIR = LEGACY_HR_OSC_DIR
CONFIG_FILE = LEGACY_MIBAND7_FILE

# NIST B-163 (sect163r2) parameters matching Gadgetbridge ECDH_B163 / tiny-ECDH-c
_POLY = (1 << 163) | (1 << 7) | (1 << 6) | (1 << 3) | 1
_COEFF_B = 0x000000020A601907B8C953CA1481EB10512F78744A3205FD
_BASE_X = 0x00000003F0EBA16286A2D57EA0991168D4994637E8343E36
_BASE_Y = 0x00000000D51FBC6C71A0094FA2CDD545B11C5C0C797324F1
_ORDER_MASK = (1 << ((0x000000040000000000000000000292FE77E70C12A4234C33).bit_length() - 1)) - 1


def _gf_mul(x: int, y: int) -> int:
    z = x if (y & 1) else 0
    tmp = x
    for i in range(1, 163):
        tmp <<= 1
        if (tmp >> 163) & 1:
            tmp ^= _POLY
        if (y >> i) & 1:
            z ^= tmp
    return z


def _gf_inv(x: int) -> int:
    u, v, g, z = x, _POLY, 0, 1
    while u != 1:
        shift = u.bit_length() - v.bit_length()
        if shift < 0:
            u, v = v, u
            g, z = z, g
            shift = -shift
        u ^= v << shift
        z ^= g << shift
    return z


def _pt_double(x: int, y: int) -> tuple[int, int]:
    if x == 0:
        return 0, 0
    lam = _gf_mul(_gf_inv(x), y) ^ x
    y2 = _gf_mul(x, x)
    x2 = _gf_mul(lam, lam) ^ lam ^ 1
    y2 ^= _gf_mul(lam ^ 1, x2)
    return x2, y2


def _pt_add(x1: int, y1: int, x2: int, y2: int) -> tuple[int, int]:
    if x2 == 0 and y2 == 0:
        return x1, y1
    if x1 == 0 and y1 == 0:
        return x2, y2
    if x1 == x2:
        return _pt_double(x1, y1) if y1 == y2 else (0, 0)
    a = y1 ^ y2
    b = x1 ^ x2
    c = _gf_mul(_gf_inv(b), a)
    d = _gf_mul(c, c) ^ c ^ b ^ 1
    y_out = y1 ^ _gf_mul(x1 ^ d, c) ^ d
    return d, y_out


def _pt_mul(x: int, y: int, exp: int) -> tuple[int, int]:
    tx, ty = 0, 0
    for i in range(exp.bit_length() - 1, -1, -1):
        tx, ty = _pt_double(tx, ty)
        if (exp >> i) & 1:
            tx, ty = _pt_add(tx, ty, x, y)
    return tx, ty


def _on_curve(x: int, y: int) -> bool:
    if x == 0 and y == 0:
        return False
    x2 = _gf_mul(x, x)
    return (x2 ^ _gf_mul(x2, x) ^ _COEFF_B ^ _gf_mul(y, y)) == _gf_mul(x, y)


def ecdh_generate_keypair() -> tuple[bytes, bytes]:
    """Return (private_24b, public_48b) for NIST B-163."""
    while True:
        priv = secrets.token_bytes(24)
        exp = int.from_bytes(priv, "little") & _ORDER_MASK
        if exp.bit_length() >= 82:
            px, py = _pt_mul(_BASE_X, _BASE_Y, exp)
            return priv, px.to_bytes(24, "little") + py.to_bytes(24, "little")


def ecdh_shared_secret(priv: bytes, remote_pub: bytes) -> bytes:
    """Compute 48-byte shared ECDH point from local 24B priv and remote 48B pub."""
    if len(remote_pub) != 48:
        raise ValueError(f"Expected 48-byte remote ECDH public key, got {len(remote_pub)}")
    rx = int.from_bytes(remote_pub[:24], "little")
    ry = int.from_bytes(remote_pub[24:48], "little")
    if not _on_curve(rx, ry):
        raise ValueError("Remote ECDH public key is not on NIST B-163")
    exp = int.from_bytes(priv, "little") & _ORDER_MASK
    sx, _ = _pt_mul(rx, ry, exp)
    return sx.to_bytes(24, "little") + (0).to_bytes(24, "little")


def aes_ecb_encrypt(data: bytes, key: bytes) -> bytes:
    enc = Cipher(algorithms.AES(key), modes.ECB()).encryptor()
    return enc.update(data) + enc.finalize()


def aes_ecb_decrypt(data: bytes, key: bytes) -> bytes:
    dec = Cipher(algorithms.AES(key), modes.ECB()).decryptor()
    return dec.update(data) + dec.finalize()


def parse_auth_key(raw: str) -> bytes:
    """Normalize a 32-hex-char Huami/Xiaomi auth key into 16 bytes."""
    cleaned = raw.strip().lower()
    if cleaned.startswith("0x"):
        cleaned = cleaned[2:]
    cleaned = cleaned.replace(":", "").replace("-", "").replace(" ", "")
    key = bytes.fromhex(cleaned)
    if len(key) != 16:
        raise ValueError(f"Auth key must be 16 bytes (32 hex chars), got {len(key)} bytes")
    return key


class Huami2021Encoder:
    """Encode Zepp OS / Huami 2021 chunked BLE frames."""

    def __init__(self, mtu: int = 23):
        self.mtu = mtu
        self.write_handle = 0
        self.encrypted_seq = 0
        self.session_key: Optional[bytes] = None

    def set_encryption(self, seq: int, session_key: bytes) -> None:
        self.encrypted_seq = seq
        self.session_key = session_key

    def reset(self) -> None:
        self.write_handle = 0
        self.encrypted_seq = 0
        self.session_key = None

    def encode_chunks(self, endpoint: int, data: bytes, encrypt: bool = False) -> list[bytes]:
        if encrypt and self.session_key is None:
            raise RuntimeError("Cannot encrypt chunked payload before session key exchange")

        self.write_handle = (self.write_handle + 1) & 0xFF
        handle = self.write_handle
        plain_len = len(data)

        if encrypt:
            assert self.session_key is not None
            msg_key = bytes(self.session_key[i] ^ handle for i in range(16))
            buf = bytearray(data)
            buf += self.encrypted_seq.to_bytes(4, "little")
            self.encrypted_seq = (self.encrypted_seq + 1) & 0xFFFFFFFF
            crc = zlib.crc32(buf) & 0xFFFFFFFF
            buf += crc.to_bytes(4, "little")
            if len(buf) % 16:
                buf += b"\x00" * (16 - (len(buf) % 16))
            payload = aes_ecb_encrypt(bytes(buf), msg_key)
        else:
            payload = data

        chunks: list[bytes] = []
        offset = 0
        count = 0
        header_size = 11
        max_write = max(20, self.mtu - 3)

        while offset < len(payload):
            max_chunk_data = max_write - header_size
            part = payload[offset : offset + max_chunk_data]
            offset += len(part)
            flags = 0x08 if encrypt else 0x00
            if count == 0:
                flags |= 0x01
            if offset >= len(payload):
                flags |= 0x06

            hdr = bytearray(header_size)
            hdr[0] = 0x03
            hdr[1] = flags
            hdr[2] = 0x00
            hdr[3] = handle
            hdr[4] = count & 0xFF
            if count == 0:
                hdr[5:9] = plain_len.to_bytes(4, "little")
                hdr[9:11] = endpoint.to_bytes(2, "little")

            chunks.append(bytes(hdr) + part)
            header_size = 5
            count += 1

        return chunks


class Huami2021Decoder:
    """Reassemble and optionally decrypt incoming Huami 2021 chunked notifications."""

    def __init__(self):
        self.session_key: Optional[bytes] = None
        self.current_handle: Optional[int] = None
        self.current_type = 0
        self.current_len = 0
        self.buf = bytearray()
        self.last_handle = 0
        self.last_count = 0

    def set_session_key(self, session_key: Optional[bytes]) -> None:
        self.session_key = session_key

    def reset(self) -> None:
        self.current_handle = None
        self.current_type = 0
        self.current_len = 0
        self.buf.clear()

    def feed(self, data: bytes) -> tuple[bool, Optional[tuple[int, bytes]]]:
        if len(data) < 5 or data[0] != 0x03:
            return False, None

        flags = data[1]
        encrypted = bool(flags & 0x08)
        first_chunk = bool(flags & 0x01)
        last_chunk = bool(flags & 0x02)
        needs_ack = bool(flags & 0x04)

        handle = data[3]
        count = data[4]
        if self.current_handle is not None and self.current_handle != handle:
            self.reset()

        self.last_handle = handle
        self.last_count = count
        idx = 5

        if first_chunk:
            if len(data) < 11:
                self.reset()
                return needs_ack, None
            self.current_len = int.from_bytes(data[5:9], "little")
            self.current_type = int.from_bytes(data[9:11], "little")
            self.current_handle = handle
            self.buf.clear()
            idx = 11

        self.buf.extend(data[idx:])
        if not last_chunk:
            return needs_ack, None

        raw = bytes(self.buf)
        endpoint = self.current_type
        plain_len = self.current_len
        self.reset()

        if encrypted:
            if self.session_key is None:
                return needs_ack, None
            msg_key = bytes(self.session_key[i] ^ handle for i in range(16))
            raw = aes_ecb_decrypt(raw, msg_key)[:plain_len]

        return needs_ack, (endpoint, raw)


def parse_hr_measurement(data: bytes) -> int:
    """Parse Bluetooth SIG 0x2A37 Heart Rate Measurement payload into BPM (0 if invalid)."""
    if len(data) < 2:
        return 0
    flags = data[0]
    if flags & 0x01:
        if len(data) < 3:
            return 0
        bpm = int.from_bytes(data[1:3], "little")
    else:
        bpm = data[1]
    return bpm if 0 < bpm <= 255 else 0


def parse_services_list(payload: bytes) -> dict[int, bool]:
    """Parse endpoint 0x0000 CMD_RET_LIST (0x04) into {endpoint: encrypted}."""
    if len(payload) < 3 or payload[0] != 0x04:
        return {}
    num = int.from_bytes(payload[1:3], "little")
    services: dict[int, bool] = {}
    pos = 3
    for _ in range(num):
        if pos + 3 > len(payload):
            break
        ep = int.from_bytes(payload[pos : pos + 2], "little")
        enc = payload[pos + 2] == 0x01
        services[ep] = enc
        pos += 3
    return services


async def scan_ble_hr_devices(timeout: float = 6.0):
    """Discover nearby Mi Band 7 / Huami AND standard BLE HR (0x180D) devices.

    Returns list of (category, rssi, addr, name, uuids) where category is
    'miband7' | 'ble_hr' | 'other'.
    """
    import bleak

    found = await bleak.BleakScanner.discover(timeout=timeout, return_adv=True)
    matches = []
    for addr, (dev, adv) in found.items():
        name = (dev.name or adv.local_name or "").strip()
        uuids = [u.lower() for u in (adv.service_uuids or [])]
        is_huami = UUID_MIBAND_SERVICE in uuids or any(
            k in name.lower() for k in ("band 7", "band7", "xiaomi", "mi smart", "amazfit")
        )
        is_std_hr = UUID_HR_SERVICE in uuids or any(
            k in name.lower() for k in ("polar", "coospo", "garmin", "hrm", "heart")
        )
        kind = "miband7" if is_huami else ("ble_hr" if is_std_hr else "other")
        matches.append((kind, adv.rssi or -999, addr, name or "<no name>", uuids))
    rank = {"miband7": 0, "ble_hr": 1, "other": 2}
    matches.sort(key=lambda x: (rank.get(x[0], 2), -x[1]))
    return matches


async def scan_miband_devices(timeout: float = 6.0):
    """Backwards-compatible scan helper returning (is_huami, rssi, addr, name, uuids)."""
    rows = await scan_ble_hr_devices(timeout=timeout)
    return [(kind == "miband7", rssi, addr, name, uuids) for kind, rssi, addr, name, uuids in rows]


class GenericBLEHRMonitor:
    """Standard Bluetooth SIG 0x180D / 0x2A37 Heart Rate monitor (no auth key needed)."""

    def __init__(
        self,
        mac: Optional[str],
        on_bpm: Callable[[int], None],
        log_fn: Optional[Callable[[str], None]] = None,
        stop_event: Optional[threading.Event] = None,
    ) -> None:
        self.mac = mac
        self.on_bpm = on_bpm
        self.log_fn = log_fn
        self.stop_event = stop_event

    def _log(self, msg: str) -> None:
        if self.log_fn is not None:
            self.log_fn(msg)
        else:
            print(msg, flush=True)

    def _stopped(self) -> bool:
        return self.stop_event is not None and self.stop_event.is_set()

    async def _connect_once(self) -> None:
        import bleak

        target = self.mac
        if not target:
            rows = await scan_ble_hr_devices(timeout=6.0)
            preferred = [r for r in rows if r[0] == "ble_hr"] or [r for r in rows if r[0] == "miband7"]
            if not preferred:
                self._log("[ble-hr] no standard 0x180D heart rate sensor found")
                return
            target = preferred[0][2]
            self._log(f"[ble-hr] auto-selected {target} ({preferred[0][3]})")

        disconnected = asyncio.Event()

        def on_hr(_char, raw: bytearray) -> None:
            bpm = parse_hr_measurement(bytes(raw))
            if bpm > 0:
                self.on_bpm(bpm)

        self._log(f"[ble-hr] connecting to {target}...")
        async with bleak.BleakClient(target, disconnected_callback=lambda _c: disconnected.set(), timeout=15.0) as client:
            if client.services.get_characteristic(UUID_HR_MEASURE) is None:
                raise RuntimeError("Device does not expose standard 0x2A37 HR characteristic")
            await client.start_notify(UUID_HR_MEASURE, on_hr)
            self._log("[ble-hr] subscribed to 0x2A37 heart rate notifications")
            while not disconnected.is_set() and not self._stopped():
                try:
                    await asyncio.wait_for(disconnected.wait(), timeout=1.0)
                except asyncio.TimeoutError:
                    pass

    async def run_forever(self) -> None:
        while not self._stopped():
            try:
                await self._connect_once()
            except asyncio.CancelledError:
                raise
            except Exception as exc:
                self._log(f"[ble-hr] {exc}")
            for _ in range(30):
                if self._stopped():
                    break
                await asyncio.sleep(0.1)


async def test_hr_sensor_once(
    source: str,
    mac: str = "",
    auth_key_hex: str = "",
    timeout_sec: float = 25.0,
    progress_cb: Optional[Callable[[str], None]] = None,
) -> tuple[bool, str]:
    """Connect to BLE HR sensor or Mi Band 7 once, wait for first BPM sample, and report status."""
    stop_ev = threading.Event()
    got_bpm: list[int] = []
    last_err: list[str] = []

    def on_bpm(val: int) -> None:
        if val > 0:
            got_bpm.append(val)
            stop_ev.set()

    def on_log(msg: str) -> None:
        if progress_cb is not None:
            progress_cb(msg)
        if any(k in msg.lower() for k in ("error", "invalid", "rejected", "not advertising", "not expose")):
            last_err.append(msg)

    target_mac = mac.strip().upper() or None
    if source == "miband7":
        key = parse_auth_key(auth_key_hex)
        mon = MiBand7BLEMonitor(target_mac, key, on_bpm, log_fn=on_log, stop_event=stop_ev)
    elif source == "ble_hr":
        mon = GenericBLEHRMonitor(target_mac, on_bpm, log_fn=on_log, stop_event=stop_ev)
    else:
        return False, f"Unsupported BLE test source: {source}"

    task = asyncio.create_task(mon.run_forever())
    loop = asyncio.get_running_loop()
    deadline = loop.time() + timeout_sec
    try:
        while not stop_ev.is_set() and loop.time() < deadline:
            await asyncio.sleep(0.25)
        stop_ev.set()
        if got_bpm:
            return True, f"OK — {got_bpm[-1]} BPM"
        if last_err:
            return False, last_err[-1]
        return False, "__TIMEOUT__"
    finally:
        task.cancel()
        try:
            await task
        except asyncio.CancelledError:
            pass
        except Exception:
            pass


def _moving_average(values: list[float], half_w: int) -> list[float]:
    n = len(values)
    if n == 0 or half_w <= 0:
        return list(values)
    pref = [0.0] * (n + 1)
    for idx, val in enumerate(values):
        pref[idx + 1] = pref[idx] + val
    out = [0.0] * n
    for idx in range(n):
        lo = 0 if idx < half_w else idx - half_w
        hi = n if idx + half_w + 1 > n else idx + half_w + 1
        out[idx] = (pref[hi] - pref[lo]) / (hi - lo)
    return out


class PPGHeartRateEstimator:
    """Estimate BPM from Huami raw PPG (type=1), accel (type=0), and ms timestamps (type=7)."""

    CLIP_ADC = 2097150
    AGC_STEP_THRESHOLD = 60000
    MIN_BPM = 45
    MAX_BPM = 185
    MIN_SNR = 3.2
    MOTION_STD_THRESHOLD = 1200.0

    def __init__(self) -> None:
        self._ppg: deque[int] = deque(maxlen=320)
        self._accel_xyz: deque[tuple[int, int, int]] = deque(maxlen=320)
        self._ts_points: deque[tuple[float, int]] = deque(maxlen=24)
        self._total_ppg = 0
        self.fs = 25.0
        self._fs_initialized = False
        self._last_bpm = 0.0
        self._last_valid_time = 0.0
        self._pending_jump_bpm = 0.0
        self._pending_jump_count = 0
        self.last_snr = 0.0
        self.last_motion = 0.0
        self.last_status = "init"

    def feed_packet(self, data: bytes) -> None:
        if len(data) < 2:
            return
        pkt_type = data[0]
        if pkt_type == 0x00 and len(data) >= 8:
            for off in range(2, len(data) - 5, 6):
                x, y, z = struct.unpack_from("<hhh", data, off)
                self._accel_xyz.append((x, y, z))
        elif pkt_type == 0x01 and len(data) >= 6:
            for off in range(2, len(data) - 3, 4):
                (val,) = struct.unpack_from("<i", data, off)
                self._total_ppg += 1
                if self._ppg:
                    prev = self._ppg[-1]
                    prev_ok = 0 < prev < self.CLIP_ADC
                    curr_ok = 0 < val < self.CLIP_ADC
                    if prev_ok and curr_ok and abs(val - prev) > self.AGC_STEP_THRESHOLD:
                        self._ppg.clear()
                    elif not prev_ok and curr_ok and len(self._ppg) < 60:
                        self._ppg.clear()
                self._ppg.append(val)
        elif pkt_type == 0x07 and len(data) >= 11:
            sensor = data[2]
            ts_sec = int.from_bytes(data[3:11], "little") / 1000.0
            if sensor == 1 and self._total_ppg > 0:
                if self._ts_points:
                    prev_t, prev_s = self._ts_points[-1]
                    dt = ts_sec - prev_t
                    ds = self._total_ppg - prev_s
                    if dt <= 0.0:
                        return
                    if dt > 3.0 or ds <= 0 or (ds / dt) < 18.0:
                        self._ts_points.clear()
                self._ts_points.append((ts_sec, self._total_ppg))
                self._update_sample_rate()

    def _update_sample_rate(self) -> None:
        if len(self._ts_points) < 6:
            return
        t0, s0 = self._ts_points[0]
        if self._ts_points[-1][0] - t0 < 3.0:
            return
        n = len(self._ts_points)
        xs = [t - t0 for t, _ in self._ts_points]
        ys = [float(s - s0) for _, s in self._ts_points]
        mx = sum(xs) / n
        my = sum(ys) / n
        den = sum((x - mx) ** 2 for x in xs)
        if den <= 1e-9:
            return
        slope = sum((x - mx) * (y - my) for x, y in zip(xs, ys)) / den
        if 22.0 <= slope <= 28.0:
            self.fs = slope if not self._fs_initialized else (0.7 * self.fs + 0.3 * slope)
            self._fs_initialized = True

    def _hold_or_zero(self, now: float, max_hold_sec: float) -> int:
        if self._last_bpm > 0.0 and (now - self._last_valid_time) <= max_hold_sec:
            return int(round(self._last_bpm))
        if (now - self._last_valid_time) > max_hold_sec:
            self._last_bpm = 0.0
        return 0

    def estimate(self, now: Optional[float] = None) -> int:
        if now is None:
            now = time.monotonic()

        min_samples = max(100, int(round(4.5 * self.fs)))
        if len(self._ppg) < min_samples:
            self.last_status = "warmup"
            self.last_snr = 0.0
            return 0

        win = list(self._ppg)[-250:]
        bad_total = sum(1 for v in win if v <= 0 or v >= self.CLIP_ADC)
        recent_bad = sum(1 for v in win[-50:] if v <= 0 or v >= self.CLIP_ADC)
        if recent_bad > 15 or bad_total > int(0.2 * len(win)):
            self.last_status = "off-wrist"
            self.last_snr = 0.0
            return self._hold_or_zero(now, 3.0)

        prev_valid = next(v for v in win if 0 < v < self.CLIP_ADC)
        clean: list[float] = []
        for v in win:
            if 0 < v < self.CLIP_ADC:
                prev_valid = v
            clean.append(float(prev_valid))

        if max(clean) - min(clean) < 15.0:
            self.last_status = "flatline"
            self.last_snr = 0.0
            return self._hold_or_zero(now, 3.0)

        if len(self._accel_xyz) >= 25:
            acc = list(self._accel_xyz)[-75:]
            n_acc = len(acc)
            mx = sum(p[0] for p in acc) / n_acc
            my = sum(p[1] for p in acc) / n_acc
            mz = sum(p[2] for p in acc) / n_acc
            var_sum = (
                sum((p[0] - mx) ** 2 + (p[1] - my) ** 2 + (p[2] - mz) ** 2 for p in acc) / n_acc
            )
            acc_rms = math.sqrt(var_sum)
            self.last_motion = acc_rms
            if acc_rms > self.MOTION_STD_THRESHOLD:
                self.last_status = "high-motion"
                return self._hold_or_zero(now, 10.0)

        hw_base = max(6, int(round(0.55 * self.fs)))
        baseline = _moving_average(clean, hw_base)
        hp = [c - b for c, b in zip(clean, baseline)]
        n = len(hp)
        bp = (
            [hp[0]]
            + [0.25 * hp[i - 1] + 0.5 * hp[i] + 0.25 * hp[i + 1] for i in range(1, n - 1)]
            + [hp[-1]]
        )

        std = math.sqrt(sum(v * v for v in bp) / n)
        if std < 1.5:
            self.last_status = "low-signal"
            self.last_snr = 0.0
            return self._hold_or_zero(now, 4.0)

        inv_std = 1.0 / std
        denom = float(n - 1)
        x_win = [
            (bp[i] * inv_std) * (0.5 * (1.0 - math.cos(2.0 * math.pi * i / denom)))
            for i in range(n)
        ]

        bpms = range(self.MIN_BPM, self.MAX_BPM + 1)
        two_pi_over_fs = 2.0 * math.pi / (60.0 * self.fs)
        powers: list[float] = []
        for bpm in bpms:
            omega = bpm * two_pi_over_fs
            coeff = 2.0 * math.cos(omega)
            q1 = 0.0
            q2 = 0.0
            for sample in x_win:
                q0 = coeff * q1 - q2 + sample
                q2 = q1
                q1 = q0
            powers.append(max(0.0, q1 * q1 + q2 * q2 - coeff * q1 * q2))

        mean_p = sum(powers) / len(powers)
        if mean_p <= 1e-12:
            self.last_status = "low-signal"
            self.last_snr = 0.0
            return self._hold_or_zero(now, 4.0)

        raw_idx = max(range(len(powers)), key=powers.__getitem__)
        idx = raw_idx

        if self._last_bpm > 0.0 and (now - self._last_valid_time) <= 12.0:
            w_scores = [
                p
                * (
                    0.45
                    + 0.55 * math.exp(-0.5 * (((self.MIN_BPM + i) - self._last_bpm) / 16.0) ** 2)
                )
                for i, p in enumerate(powers)
            ]
            w_idx = max(range(len(w_scores)), key=w_scores.__getitem__)
            if (
                w_idx != raw_idx
                and powers[raw_idx] <= 2.2 * powers[w_idx]
                and (powers[w_idx] / mean_p) >= 2.8
            ):
                idx = w_idx

        cand_bpm = self.MIN_BPM + idx
        if cand_bpm >= 100:
            sub = round(cand_bpm / 2.0)
            sub_indices = [
                i for i in range(len(powers)) if abs((self.MIN_BPM + i) - sub) <= 3
            ]
            if sub_indices:
                s_idx = max(sub_indices, key=powers.__getitem__)
                if powers[s_idx] >= 0.55 * powers[idx] and (powers[s_idx] / mean_p) >= 3.0:
                    idx = s_idx

        snr = powers[idx] / mean_p
        self.last_snr = snr
        if snr < self.MIN_SNR:
            self.last_status = "low-snr"
            return self._hold_or_zero(now, 6.0)

        bpm_est = float(self.MIN_BPM + idx)
        if 0 < idx < len(powers) - 1:
            y0, y1, y2 = powers[idx - 1], powers[idx], powers[idx + 1]
            denom_p = y0 - 2.0 * y1 + y2
            if denom_p < -1e-12:
                bpm_est += max(-0.5, min(0.5, 0.5 * (y0 - y2) / denom_p))

        if self._last_bpm > 0.0 and (now - self._last_valid_time) <= 12.0:
            if abs(bpm_est - self._last_bpm) <= 20.0:
                self._last_bpm = 0.65 * self._last_bpm + 0.35 * bpm_est
                self._pending_jump_count = 0
            elif self._pending_jump_count >= 1 and abs(bpm_est - self._pending_jump_bpm) <= 8.0:
                self._last_bpm = 0.5 * self._last_bpm + 0.5 * bpm_est
                self._pending_jump_count = 0
            else:
                self._pending_jump_bpm = bpm_est
                self._pending_jump_count = 1
                self.last_status = "confirm-jump"
                self._last_valid_time = now
                return int(round(self._last_bpm))
        else:
            self._last_bpm = bpm_est
            self._pending_jump_count = 0

        self._last_valid_time = now
        self.last_status = "ok"
        return int(round(self._last_bpm))


class MiBand7BLEMonitor:
    """Maintain authenticated Mi Band 7 BLE connection and stream live BPM."""

    def __init__(
        self,
        mac: Optional[str],
        auth_key: bytes,
        on_bpm: Callable[[int], None],
        debug: bool = False,
        log_fn: Optional[Callable[[str], None]] = None,
        stop_event: Optional[threading.Event] = None,
    ):
        self.mac = mac
        self.auth_key = auth_key
        self.on_bpm = on_bpm
        self.debug = debug
        self.log_fn = log_fn
        self.stop_event = stop_event
        self.encoder = Huami2021Encoder(mtu=23)
        self.decoder = Huami2021Decoder()
        self.services: dict[int, bool] = {}
        self._write_lock = asyncio.Lock()

    def _log(self, msg: str) -> None:
        if self.log_fn is not None:
            self.log_fn(msg)
        else:
            print(msg, flush=True)

    def _stopped(self) -> bool:
        return self.stop_event is not None and self.stop_event.is_set()

    async def _write_char(self, client, uuid: str, data: bytes) -> None:
        async with self._write_lock:
            char = client.services.get_characteristic(uuid)
            use_resp = True if (char and "write" in char.properties) else False
            if self.debug:
                self._log(f"[ble tx] {uuid[-8:-4]}: {data.hex()}")
            await client.write_gatt_char(uuid, data, response=use_resp)

    async def _send_endpoint(self, client, endpoint: int, data: bytes, encrypt: bool) -> None:
        for chunk in self.encoder.encode_chunks(endpoint, data, encrypt=encrypt):
            await self._write_char(client, UUID_CHUNKED_WRITE, chunk)

    async def _release_bluez_connection(self, mac: str) -> bool:
        try:
            proc = await asyncio.create_subprocess_exec(
                "bluetoothctl",
                "info",
                mac,
                stdout=asyncio.subprocess.PIPE,
                stderr=asyncio.subprocess.DEVNULL,
            )
            stdout, _ = await asyncio.wait_for(proc.communicate(), timeout=3.0)
        except Exception:
            return False
        if b"Connected: yes" not in stdout:
            return False
        if self.debug:
            self._log(f"[miband7] {mac} held in BlueZ; disconnecting to resume advertising")
        try:
            disc = await asyncio.create_subprocess_exec(
                "bluetoothctl",
                "disconnect",
                mac,
                stdout=asyncio.subprocess.DEVNULL,
                stderr=asyncio.subprocess.DEVNULL,
            )
            await asyncio.wait_for(disc.communicate(), timeout=5.0)
        except Exception:
            return False
        await asyncio.sleep(1.0)
        return True

    async def _resolve_target(self):
        import bleak

        if self.mac:
            await self._release_bluez_connection(self.mac)
            dev = await bleak.BleakScanner.find_device_by_address(self.mac, timeout=8.0)
            if dev is not None:
                return dev
            if await self._release_bluez_connection(self.mac):
                dev = await bleak.BleakScanner.find_device_by_address(self.mac, timeout=8.0)
            return dev or self.mac

        matches = await scan_miband_devices(timeout=6.0)
        huami = [m for m in matches if m[0]]
        if not huami:
            return None
        addr = huami[0][2]
        self._log(f"[miband7] auto-selected {addr} ({huami[0][3]})")
        return addr

    async def _connect_once(self) -> None:
        import bleak

        target = await self._resolve_target()
        if not target:
            self._log("[miband7] band not advertising (turn off phone Bluetooth first)")
            return

        loop = asyncio.get_running_loop()
        auth_fut: asyncio.Future[bool] = loop.create_future()
        services_fut: asyncio.Future[dict[int, bool]] = loop.create_future()
        disconnected_ev = asyncio.Event()

        self.encoder.reset()
        self.decoder.reset()
        self.services.clear()

        priv_ec, pub_ec = ecdh_generate_keypair()

        async def handle_chunked_payload(endpoint: int, payload: bytes) -> None:
            if endpoint == EP_AUTH:
                if len(payload) >= 3 and payload[:3] == b"\x10\x04\x01":
                    if len(payload) < 67:
                        if not auth_fut.done():
                            auth_fut.set_exception(
                                RuntimeError(f"Short auth pubkey payload: {len(payload)}")
                            )
                        return
                    remote_rand = payload[3:19]
                    remote_pub = payload[19:67]
                    shared = ecdh_shared_secret(priv_ec, remote_pub)
                    seq = int.from_bytes(shared[:4], "little")
                    sess_key = bytes(shared[8 + i] ^ self.auth_key[i] for i in range(16))
                    self.encoder.set_encryption(seq, sess_key)
                    self.decoder.set_session_key(sess_key)

                    out1 = aes_ecb_encrypt(remote_rand, self.auth_key)
                    out2 = aes_ecb_encrypt(remote_rand, sess_key)
                    await self._send_endpoint(client, EP_AUTH, b"\x05" + out1 + out2, encrypt=False)
                elif len(payload) >= 3 and payload[:2] == b"\x10\x05":
                    if payload[2] == 0x01:
                        if not auth_fut.done():
                            auth_fut.set_result(True)
                    elif payload[2] == 0x25:
                        if not auth_fut.done():
                            auth_fut.set_exception(RuntimeError("Invalid Mi Band 7 Auth Key (0x25)"))
                    elif not auth_fut.done():
                        auth_fut.set_exception(
                            RuntimeError(f"Auth rejected, status=0x{payload[2]:02x}")
                        )
            elif endpoint == EP_SERVICES and len(payload) >= 3 and payload[0] == 0x04:
                svcs = parse_services_list(payload)
                self.services = svcs
                if not services_fut.done():
                    services_fut.set_result(svcs)

        def on_chunked_notify(_char, raw: bytearray) -> None:
            raw_bytes = bytes(raw)
            if self.debug:
                self._log(f"[ble rx] chunked: {raw_bytes.hex()}")
            needs_ack, decoded = self.decoder.feed(raw_bytes)
            if needs_ack:
                ack = bytes([0x04, 0x00, self.decoder.last_handle, 0x01, self.decoder.last_count])
                asyncio.create_task(self._write_char(client, UUID_CHUNKED_READ, ack))
            if decoded is not None:
                ep, payload = decoded
                if self.debug:
                    self._log(f"[ble ep] 0x{ep:04x}: {payload.hex()}")
                asyncio.create_task(handle_chunked_payload(ep, payload))

        last_2a37_at = [0.0]

        def on_hr_notify(_char, raw: bytearray) -> None:
            raw_bytes = bytes(raw)
            bpm = parse_hr_measurement(raw_bytes)
            if self.debug:
                self._log(f"[ble hr] {raw_bytes.hex()} -> {bpm}")
            if bpm > 0:
                last_2a37_at[0] = time.monotonic()
                self.on_bpm(bpm)

        def on_disc(_client) -> None:
            disconnected_ev.set()

        self._log(f"[miband7] connecting to {target}...")
        async with bleak.BleakClient(target, disconnected_callback=on_disc, timeout=15.0) as client:
            await client.start_notify(UUID_CHUNKED_READ, on_chunked_notify)

            init_cmd = bytes([0x04, 0x02, 0x00, 0x02]) + pub_ec
            await self._send_endpoint(client, EP_AUTH, init_cmd, encrypt=False)
            await asyncio.wait_for(auth_fut, timeout=12.0)
            self._log("[miband7] authenticated OK")

            await self._send_endpoint(client, EP_SERVICES, b"\x03", encrypt=False)
            try:
                await asyncio.wait_for(services_fut, timeout=4.0)
            except asyncio.TimeoutError:
                self.services = {}

            if client.services.get_characteristic(UUID_HR_MEASURE) is not None:
                await client.start_notify(UUID_HR_MEASURE, on_hr_notify)

            use_zepp_hr = (
                EP_HEARTRATE in self.services
                or client.services.get_characteristic(UUID_HR_CONTROL) is None
            )
            raw_data_char = client.services.get_characteristic(UUID_RAW_SENSOR_DATA)
            raw_ctrl_char = client.services.get_characteristic(UUID_RAW_SENSOR_CTRL)
            has_raw_sensor = raw_data_char is not None and raw_ctrl_char is not None

            if use_zepp_hr or has_raw_sensor:
                hr_enc = self.services.get(EP_HEARTRATE, False)
                ppg = PPGHeartRateEstimator()
                raw_pkt_stats = [0.0, 0, 0]

                def on_raw_notify(_char, raw: bytearray) -> None:
                    raw_bytes = bytes(raw)
                    raw_pkt_stats[0] = time.monotonic()
                    if raw_bytes:
                        if raw_bytes[0] == 0x01 and len(raw_bytes) >= 6:
                            raw_pkt_stats[1] += (len(raw_bytes) - 2) // 4
                        elif raw_bytes[0] == 0x00 and len(raw_bytes) >= 8:
                            raw_pkt_stats[2] += (len(raw_bytes) - 2) // 6
                    ppg.feed_packet(raw_bytes)

                async def start_raw_stream() -> float:
                    await self._write_char(client, UUID_RAW_SENSOR_CTRL, b"\x01\x03\x19")
                    await self._write_char(
                        client, UUID_RAW_SENSOR_CTRL, b"\x01\x03\x00\x00\x00\x19"
                    )
                    await self._write_char(client, UUID_RAW_SENSOR_CTRL, b"\x02")
                    return time.monotonic()

                last_raw_start = 0.0
                if has_raw_sensor:
                    await client.start_notify(UUID_RAW_SENSOR_DATA, on_raw_notify)
                    last_raw_start = await start_raw_stream()
                    self._log("[miband7] remote PPG raw sensor started (0x0001/0x0002)")

                if use_zepp_hr:
                    await self._send_endpoint(client, EP_HEARTRATE, b"\x04\x01", encrypt=hr_enc)
                    self._log(f"[miband7] realtime HR started via 0x001d (encrypted={hr_enc})")

                try:
                    while not disconnected_ev.is_set() and not self._stopped():
                        try:
                            await asyncio.wait_for(disconnected_ev.wait(), timeout=1.0)
                            break
                        except asyncio.TimeoutError:
                            pass
                        if self._stopped():
                            break
                        now = time.monotonic()
                        if use_zepp_hr:
                            await self._send_endpoint(
                                client, EP_HEARTRATE, b"\x04\x02", encrypt=hr_enc
                            )
                        if has_raw_sensor:
                            stalled = raw_pkt_stats[0] > 0.0 and (now - raw_pkt_stats[0]) > 3.5
                            no_initial = raw_pkt_stats[0] == 0.0 and (now - last_raw_start) > 4.0
                            if (stalled or no_initial) and (now - last_raw_start) > 5.0:
                                if self.debug:
                                    self._log("[miband7] raw PPG stream stalled; restarting sensor")
                                last_raw_start = await start_raw_stream()
                            if (now - last_2a37_at[0]) > 5.0:
                                bpm = ppg.estimate(now)
                                if bpm > 0:
                                    self.on_bpm(bpm)
                finally:
                    if client.is_connected:
                        if has_raw_sensor:
                            try:
                                await self._write_char(client, UUID_RAW_SENSOR_CTRL, b"\x03")
                            except Exception:
                                pass
                        if use_zepp_hr:
                            try:
                                await self._send_endpoint(
                                    client, EP_HEARTRATE, b"\x04\x00", encrypt=hr_enc
                                )
                            except Exception:
                                pass
            else:
                await self._write_char(client, UUID_HR_CONTROL, b"\x15\x02\x00")
                await self._write_char(client, UUID_HR_CONTROL, b"\x15\x01\x00")
                await self._write_char(client, UUID_HR_CONTROL, b"\x15\x01\x01")
                self._log("[miband7] realtime HR started via legacy 0x2a39")
                while not disconnected_ev.is_set() and not self._stopped():
                    for _ in range(12):
                        if disconnected_ev.is_set() or self._stopped():
                            break
                        await asyncio.sleep(1.0)
                    if not disconnected_ev.is_set() and not self._stopped():
                        await self._write_char(client, UUID_HR_CONTROL, b"\x16")

    async def run_forever(self) -> None:
        while not self._stopped():
            try:
                await self._connect_once()
            except asyncio.CancelledError:
                raise
            except Exception as exc:
                self._log(f"[miband7] {exc}")
            for _ in range(30):
                if self._stopped():
                    break
                await asyncio.sleep(0.1)
