//! VRChat OSC 1.0 UDP encoder, multi-source HR bridge engine, and live telemetry snapshot service.

use crate::config::AppConfig;
use crate::telemetry::{
    format_vrchat_chatbox, ChatboxFormatOptions, SystemTelemetry, TelemetryCollector,
};
use crate::vr_session::{
    release_ble_lock, release_osc_lock, stop_external_osc_units, try_acquire_ble_lock,
    try_acquire_osc_lock,
};
use miband7_ble_hr::{parse_auth_key, GenericBLEHRMonitor, MiBand7BLEMonitor};
use serde::{Deserialize, Serialize};
use std::net::{SocketAddr, ToSocketAddrs, UdpSocket};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

#[derive(Debug, Clone)]
pub enum OscArg<'a> {
    Bool(bool),
    Int(i32),
    Float(f32),
    Str(&'a str),
}

fn pad4(buf: &mut Vec<u8>) {
    let rem = buf.len() % 4;
    if rem != 0 {
        buf.resize(buf.len() + (4 - rem), 0u8);
    }
}

/// Encode an OSC 1.0 UDP datagram message (`bool`/`i32`/`f32`/`&str`).
pub fn encode_osc_message(address: &str, args: &[OscArg<'_>]) -> Vec<u8> {
    let mut out = Vec::with_capacity(64);
    out.extend_from_slice(address.as_bytes());
    out.push(0);
    pad4(&mut out);

    let mut tags = String::with_capacity(args.len() + 1);
    tags.push(',');
    let mut data = Vec::new();
    for a in args {
        match *a {
            OscArg::Bool(b) => tags.push(if b { 'T' } else { 'F' }),
            OscArg::Int(v) => {
                tags.push('i');
                data.extend_from_slice(&v.to_be_bytes());
            }
            OscArg::Float(f) => {
                tags.push('f');
                let safe = if f.is_finite() { f } else { 0.0 };
                data.extend_from_slice(&safe.to_be_bytes());
            }
            OscArg::Str(s) => {
                tags.push('s');
                data.extend_from_slice(s.as_bytes());
                data.push(0);
                pad4(&mut data);
            }
        }
    }
    out.extend_from_slice(tags.as_bytes());
    out.push(0);
    pad4(&mut out);
    out.extend_from_slice(&data);
    out
}

/// Parse `host`, `host:port`, `[::1]:9000`, or a bare IPv6 address.
pub fn parse_host_port(raw: &str, default_port: u16) -> Result<(String, u16), String> {
    let value = raw.trim();
    if value.is_empty() || value.chars().any(char::is_whitespace) {
        return Err("empty or whitespace host".into());
    }
    let (host, port) = if let Some(inner) = value.strip_prefix('[') {
        let Some((h, rest)) = inner.split_once(']') else {
            return Err("invalid bracketed IPv6 address".into());
        };
        if h.is_empty() {
            return Err("invalid bracketed IPv6 address".into());
        }
        if rest.is_empty() {
            (h.to_string(), default_port)
        } else if let Some(port_text) = rest.strip_prefix(':') {
            if port_text.is_empty() {
                return Err("empty port".into());
            }
            let p: u16 = port_text
                .parse()
                .map_err(|_| "invalid port number".to_string())?;
            (h.to_string(), p)
        } else {
            return Err("invalid port separator".into());
        }
    } else if value.matches(':').count() == 1 {
        let (h, port_text) = value.rsplit_once(':').unwrap();
        if port_text.is_empty() {
            return Err("empty port".into());
        }
        let p: u16 = port_text
            .parse()
            .map_err(|_| "invalid port number".to_string())?;
        (h.to_string(), p)
    } else {
        (value.to_string(), default_port)
    };
    if host.is_empty() {
        return Err("empty host".into());
    }
    if port == 0 {
        return Err("port must be between 1 and 65535".into());
    }
    Ok((host, port))
}

fn resolve_udp_endpoint(host: &str, port: u16) -> Result<SocketAddr, String> {
    (host, port)
        .to_socket_addrs()
        .map_err(|e| e.to_string())?
        .next()
        .ok_or_else(|| format!("Cannot resolve host '{host}'"))
}

fn bind_udp_for(target: SocketAddr) -> std::io::Result<UdpSocket> {
    match target {
        SocketAddr::V4(_) => UdpSocket::bind("0.0.0.0:0"),
        SocketAddr::V6(_) => UdpSocket::bind("[::]:0"),
    }
}

/// Send a one-shot chatbox + HR packet so users can verify VRChat OSC at any time.
pub fn send_osc_test(
    cfg: &AppConfig,
    note: &str,
    on_log: Option<&dyn Fn(&str)>,
) -> (bool, String) {
    let host = if cfg.vrchat_host.trim().is_empty() {
        "127.0.0.1"
    } else {
        cfg.vrchat_host.trim()
    };
    let port = if cfg.vrchat_port == 0 {
        9000
    } else {
        cfg.vrchat_port
    };
    let target = match resolve_udp_endpoint(host, port) {
        Ok(addr) => addr,
        Err(e) => {
            let msg = format!("OSC test failed for {host}:{port}: {e}");
            if let Some(cb) = on_log {
                cb(&msg);
            }
            return (false, msg);
        }
    };
    let sock = match bind_udp_for(target) {
        Ok(s) => s,
        Err(e) => {
            let msg = format!("OSC test failed for {host}:{port}: {e}");
            if let Some(cb) = on_log {
                cb(&msg);
            }
            return (false, msg);
        }
    };
    let clipped: String = note.chars().take(144).collect();
    let packets = [
        encode_osc_message(
            "/chatbox/input",
            &[
                OscArg::Str(&clipped),
                OscArg::Bool(true),
                OscArg::Bool(false),
            ],
        ),
        encode_osc_message("/avatar/parameters/HR", &[OscArg::Int(72)]),
        encode_osc_message("/avatar/parameters/isHRConnected", &[OscArg::Bool(true)]),
    ];
    for pkt in packets {
        if let Err(e) = sock.send_to(&pkt, target) {
            let msg = format!("OSC test failed for {host}:{port}: {e}");
            if let Some(cb) = on_log {
                cb(&msg);
            }
            return (false, msg);
        }
    }
    let msg = format!("OSC test sent to {host}:{port} (chatbox + HR=72)");
    if let Some(cb) = on_log {
        cb(&msg);
    }
    (true, msg)
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct BridgeSnapshot {
    pub running: bool,
    pub source: String,
    pub bpm: u16,
    pub hr_connected: bool,
    pub hr_status: String,
    pub telemetry: Option<SystemTelemetry>,
    pub chatbox_preview: String,
    pub packets_sent: u64,
    pub rapl_denied: bool,
    pub sample_seq: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct SourceSignature {
    hr_source: String,
    miband7_mac: String,
    miband7_auth_key: String,
    ble_hr_mac: String,
    pulsoid_token: String,
    http_bind: String,
    http_port: u16,
    ble_debug: bool,
}

impl SourceSignature {
    fn from_cfg(cfg: &AppConfig) -> Self {
        Self {
            hr_source: cfg.hr_source.clone(),
            miband7_mac: cfg.miband7_mac.trim().to_ascii_uppercase(),
            miband7_auth_key: cfg.miband7_auth_key.trim().to_ascii_lowercase(),
            ble_hr_mac: cfg.ble_hr_mac.trim().to_ascii_uppercase(),
            pulsoid_token: cfg.pulsoid_token.trim().to_string(),
            http_bind: cfg.http_bind.trim().to_string(),
            http_port: cfg.http_port,
            ble_debug: cfg.ble_debug,
        }
    }
}

#[derive(Default)]
struct HrState {
    bpm: u16,
    ts: Option<Instant>,
    status: String,
    seq: u64,
    inprogress_hits: u32,
    last_bt_reset: Option<Instant>,
    bt_recovery_active: bool,
}

struct SourceSession {
    stop_flag: Arc<AtomicBool>,
    threads: Vec<JoinHandle<()>>,
    owns_ble_lock: bool,
}

impl SourceSession {
    fn stop(&mut self) {
        self.stop_flag.store(true, Ordering::Relaxed);
        for t in self.threads.drain(..) {
            let _ = t.join();
        }
        if self.owns_ble_lock {
            self.owns_ble_lock = false;
            release_ble_lock();
        }
    }
}

pub type SnapshotCallback = Arc<dyn Fn(BridgeSnapshot) + Send + Sync>;
pub type OscLogCallback = Arc<dyn Fn(String) + Send + Sync>;

/// Thread-safe VRChat OSC + HR + Hardware Telemetry engine controllable from GUI or CLI.
pub struct OscBridgeEngine {
    config: Arc<Mutex<AppConfig>>,
    hr_state: Arc<Mutex<HrState>>,
    on_snapshot: Option<SnapshotCallback>,
    on_log: Option<OscLogCallback>,
    running: Arc<AtomicBool>,
    run_stop: Mutex<Option<Arc<AtomicBool>>>,
    main_thread: Mutex<Option<JoinHandle<()>>>,
}

impl OscBridgeEngine {
    pub fn new(
        config: AppConfig,
        on_snapshot: Option<SnapshotCallback>,
        on_log: Option<OscLogCallback>,
    ) -> Self {
        Self {
            config: Arc::new(Mutex::new(config)),
            hr_state: Arc::new(Mutex::new(HrState::default())),
            on_snapshot,
            on_log,
            running: Arc::new(AtomicBool::new(false)),
            run_stop: Mutex::new(None),
            main_thread: Mutex::new(None),
        }
    }

    pub fn is_running(&self) -> bool {
        self.running.load(Ordering::Relaxed)
    }

    pub fn update_config(&self, config: AppConfig) {
        *self.config.lock().unwrap() = config;
    }

    pub fn set_ble_debug(&self, debug: bool) {
        self.config.lock().unwrap().ble_debug = debug;
    }

    pub fn send_test_message(&self, note: &str) -> (bool, String) {
        let cfg = self.config.lock().unwrap().clone();
        let cb = self.on_log.clone();
        let logger = move |m: &str| {
            if let Some(ref f) = cb {
                f(m.to_string());
            } else {
                println!("{m}");
            }
        };
        send_osc_test(&cfg, note, Some(&logger))
    }

    pub fn start(&self, new_cfg: Option<AppConfig>) {
        if let Some(c) = new_cfg {
            *self.config.lock().unwrap() = c;
        }
        if self.running.swap(true, Ordering::SeqCst) {
            return;
        }
        {
            let mut st = self.hr_state.lock().unwrap();
            *st = HrState::default();
        }
        let stop_ev = Arc::new(AtomicBool::new(false));
        *self.run_stop.lock().unwrap() = Some(stop_ev.clone());

        let config = self.config.clone();
        let hr_state = self.hr_state.clone();
        let on_snapshot = self.on_snapshot.clone();
        let on_log = self.on_log.clone();
        let running = self.running.clone();

        let handle = thread::Builder::new()
            .name("vr-deck-osc".into())
            .spawn(move || {
                run_bridge_loop(config, hr_state, on_snapshot, on_log, running, stop_ev);
            })
            .expect("spawn vr-deck-osc");
        *self.main_thread.lock().unwrap() = Some(handle);
    }

    pub fn stop(&self) {
        if let Some(ev) = self.run_stop.lock().unwrap().take() {
            ev.store(true, Ordering::Relaxed);
        }
        if let Some(h) = self.main_thread.lock().unwrap().take() {
            let _ = h.join();
        }
        self.running.store(false, Ordering::Relaxed);
        let source = self.config.lock().unwrap().hr_source.clone();
        if let Some(cb) = &self.on_snapshot {
            cb(BridgeSnapshot {
                running: false,
                source,
                ..Default::default()
            });
        }
        emit_log(&self.on_log, "[osc] stopped");
    }
}

fn emit_log(cb: &Option<OscLogCallback>, msg: impl Into<String>) {
    let s = msg.into();
    if let Some(f) = cb {
        f(s);
    } else {
        println!("{s}");
    }
}

fn inspect_ble_error(
    hr_state: &Arc<Mutex<HrState>>,
    on_log: &Option<OscLogCallback>,
    text: &str,
    target_mac: Option<String>,
) -> Option<&'static str> {
    let low = text.to_ascii_lowercase();
    if low.contains("invalid mi band 7 auth key")
        || low.contains("(0x25)")
        || low.contains("auth rejected")
    {
        return Some("invalid_auth_key");
    }
    if low.contains("unlikely error")
        || low.contains("device_confirm_passkey")
        || low.contains("not permitted")
    {
        return Some("bluez_pair");
    }
    if low.contains("inprogress") || low.contains("in progress") {
        let hits = {
            let mut st = hr_state.lock().unwrap();
            st.inprogress_hits += 1;
            let h = st.inprogress_hits;
            if h >= 2 {
                st.inprogress_hits = 0;
            }
            h
        };
        if hits == 1 {
            let log_c = on_log.clone();
            thread::spawn(move || {
                emit_log(
                    &log_c,
                    "[ble] BlueZ busy (InProgress) — stopping active scan...",
                );
                let _ = Command::new("bluetoothctl")
                    .args(["scan", "off"])
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .status();
                if let Some(mac) = target_mac {
                    let _ = Command::new("bluetoothctl")
                        .args(["disconnect", &mac])
                        .stdout(Stdio::null())
                        .stderr(Stdio::null())
                        .status();
                }
            });
        } else {
            let should_reset = {
                let mut st = hr_state.lock().unwrap();
                let cool = st
                    .last_bt_reset
                    .map(|t| t.elapsed().as_secs_f64() >= 90.0)
                    .unwrap_or(true);
                if !st.bt_recovery_active && cool {
                    st.bt_recovery_active = true;
                    st.last_bt_reset = Some(Instant::now());
                    true
                } else {
                    false
                }
            };
            if should_reset {
                let st_c = hr_state.clone();
                let log_c = on_log.clone();
                thread::spawn(move || {
                    emit_log(
                        &log_c,
                        "[ble] BlueZ stuck (repeated InProgress) — resetting adapter...",
                    );
                    let _ = Command::new("bluetoothctl")
                        .args(["power", "off"])
                        .stdout(Stdio::null())
                        .stderr(Stdio::null())
                        .status();
                    thread::sleep(Duration::from_secs(1));
                    let _ = Command::new("bluetoothctl")
                        .args(["power", "on"])
                        .stdout(Stdio::null())
                        .stderr(Stdio::null())
                        .status();
                    st_c.lock().unwrap().bt_recovery_active = false;
                });
            }
        }
        return Some("bluez_busy");
    }
    None
}

fn start_http_source(
    session: &mut SourceSession,
    bind: &str,
    port: u16,
    hr_state: Arc<Mutex<HrState>>,
    on_log: Option<OscLogCallback>,
) {
    let addr = if bind.contains(':') && !bind.starts_with('[') {
        format!("[{bind}]:{port}")
    } else {
        format!("{bind}:{port}")
    };
    let server = match tiny_http::Server::http(&addr) {
        Ok(s) => s,
        Err(e) => {
            emit_log(&on_log, format!("[http] failed to bind {addr}: {e}"));
            return;
        }
    };
    hr_state.lock().unwrap().status = "http_ready".into();
    emit_log(&on_log, format!("[http] listening on {addr} -> /hr?bpm=72"));

    let stop = session.stop_flag.clone();
    let handle = thread::Builder::new()
        .name("vr-deck-http-hr".into())
        .spawn(move || {
            while !stop.load(Ordering::Relaxed) {
                match server.recv_timeout(Duration::from_millis(250)) {
                    Ok(Some(mut req)) => {
                        let url = req.url().to_string();
                        if url.starts_with("/health") {
                            let cur_bpm = hr_state.lock().unwrap().bpm;
                            let body = serde_json::json!({"ok": true, "bpm": cur_bpm}).to_string();
                            let resp = tiny_http::Response::from_string(body).with_header(
                                tiny_http::Header::from_bytes("Content-Type", "application/json")
                                    .unwrap(),
                            );
                            let _ = req.respond(resp);
                            continue;
                        }

                        let mut raw_bpm: Option<String> = None;
                        if let Some((_, query)) = url.split_once('?') {
                            for pair in query.split('&') {
                                if let Some((k, v)) = pair.split_once('=') {
                                    if k == "bpm" {
                                        raw_bpm = Some(v.to_string());
                                        break;
                                    }
                                }
                            }
                        }

                        if raw_bpm.is_none() && req.body_length().unwrap_or(0) <= 4096 {
                            let mut body_str = String::new();
                            if req.as_reader().read_to_string(&mut body_str).is_ok()
                                && !body_str.trim().is_empty()
                            {
                                if let Ok(v) = serde_json::from_str::<serde_json::Value>(&body_str)
                                {
                                    if let Some(b) = v.get("bpm") {
                                        raw_bpm = Some(b.to_string().trim_matches('"').to_string());
                                    } else {
                                        raw_bpm = Some(v.to_string().trim_matches('"').to_string());
                                    }
                                } else {
                                    raw_bpm = Some(body_str.trim().to_string());
                                }
                            }
                        }

                        let parsed = raw_bpm
                            .and_then(|s| s.parse::<f64>().ok())
                            .filter(|&v| v.is_finite() && (0.0..=255.0).contains(&v))
                            .map(|v| v as u16);

                        if let Some(val) = parsed {
                            {
                                let mut st = hr_state.lock().unwrap();
                                if val > 0 {
                                    st.seq += 1;
                                }
                                st.bpm = val;
                                st.ts = Some(Instant::now());
                                st.status = if val > 0 { "ok" } else { "http_ready" }.into();
                            }
                            let body = serde_json::json!({"ok": true, "bpm": val}).to_string();
                            let resp = tiny_http::Response::from_string(body).with_header(
                                tiny_http::Header::from_bytes("Content-Type", "application/json")
                                    .unwrap(),
                            );
                            let _ = req.respond(resp);
                        } else {
                            let resp = tiny_http::Response::from_string(r#"{"ok":false}"#)
                                .with_status_code(400)
                                .with_header(
                                    tiny_http::Header::from_bytes(
                                        "Content-Type",
                                        "application/json",
                                    )
                                    .unwrap(),
                                );
                            let _ = req.respond(resp);
                        }
                    }
                    Ok(None) => {}
                    Err(_) => break,
                }
            }
        })
        .expect("spawn http-hr");
    session.threads.push(handle);
}

fn start_pulsoid_source(
    session: &mut SourceSession,
    token: &str,
    bind: &str,
    port: u16,
    hr_state: Arc<Mutex<HrState>>,
    on_log: Option<OscLogCallback>,
) {
    if token.trim().is_empty() {
        emit_log(
            &on_log,
            "[pulsoid] no token set — starting local HTTP listener (/hr?bpm=...)",
        );
        start_http_source(session, bind, port, hr_state, on_log);
        return;
    }

    let tok = token.trim().to_string();
    let stop = session.stop_flag.clone();
    hr_state.lock().unwrap().status = "pulsoid_live".into();
    emit_log(&on_log, "[pulsoid] polling started");

    let handle = thread::Builder::new()
        .name("vr-deck-pulsoid".into())
        .spawn(move || {
            let mut last_err = String::new();
            while !stop.load(Ordering::Relaxed) {
                let res = ureq::get("https://dev.pulsoid.net/api/v1/data/heart_rate/latest")
                    .set("Authorization", &format!("Bearer {tok}"))
                    .set("User-Agent", "vr-deck")
                    .timeout(Duration::from_secs(5))
                    .call();
                match res {
                    Ok(resp) => {
                        if let Ok(val_json) = resp.into_json::<serde_json::Value>() {
                            if let Some(hr) = val_json
                                .pointer("/data/heart_rate")
                                .and_then(|v| v.as_u64())
                            {
                                if hr <= 300 {
                                    last_err.clear();
                                    let mut st = hr_state.lock().unwrap();
                                    if hr > 0 {
                                        st.seq += 1;
                                    }
                                    st.bpm = hr as u16;
                                    st.ts = Some(Instant::now());
                                    st.status = if hr > 0 { "ok" } else { "pulsoid_live" }.into();
                                }
                            }
                        }
                    }
                    Err(e) => {
                        let err = e.to_string();
                        if err != last_err {
                            last_err = err.clone();
                            emit_log(&on_log, format!("[pulsoid] {err}"));
                        }
                    }
                }
                for _ in 0..20 {
                    if stop.load(Ordering::Relaxed) {
                        break;
                    }
                    thread::sleep(Duration::from_millis(100));
                }
            }
        })
        .expect("spawn pulsoid");
    session.threads.push(handle);
}

fn start_source_for_config(
    cfg: &AppConfig,
    hr_state: Arc<Mutex<HrState>>,
    on_log: Option<OscLogCallback>,
) -> SourceSession {
    let mut session = SourceSession {
        stop_flag: Arc::new(AtomicBool::new(false)),
        threads: Vec::new(),
        owns_ble_lock: false,
    };

    {
        let mut st = hr_state.lock().unwrap();
        let seq = st.seq;
        *st = HrState {
            seq,
            ..Default::default()
        };
    }

    match cfg.hr_source.as_str() {
        "http" => start_http_source(&mut session, &cfg.http_bind, cfg.http_port, hr_state, on_log),
        "pulsoid" => start_pulsoid_source(
            &mut session,
            &cfg.pulsoid_token,
            &cfg.http_bind,
            cfg.http_port,
            hr_state,
            on_log,
        ),
        "miband7" => {
            if cfg.miband7_auth_key.is_empty() {
                hr_state.lock().unwrap().status = "no_auth_key".into();
                emit_log(
                    &on_log,
                    "[miband7] missing Auth Key; running hardware/HMD telemetry only",
                );
            } else {
                match parse_auth_key(&cfg.miband7_auth_key) {
                    Err(e) => {
                        hr_state.lock().unwrap().status = "invalid_auth_key".into();
                        emit_log(&on_log, format!("[miband7] auth key error: {e}"));
                    }
                    Ok(key_bytes) => {
                        if !try_acquire_ble_lock() {
                            hr_state.lock().unwrap().status = "ble_locked".into();
                            emit_log(
                                &on_log,
                                "[miband7] another vr-deck instance holds BLE lock; skipping duplicate BLE polling",
                            );
                        } else {
                            session.owns_ble_lock = true;
                            let resolved_mac = {
                                let m = cfg.miband7_mac.trim().to_ascii_uppercase();
                                if m.is_empty() { None } else { Some(m) }
                            };
                            emit_log(
                                &on_log,
                                format!(
                                    "[miband7] direct BLE mode (mac={})",
                                    resolved_mac.as_deref().unwrap_or("auto")
                                ),
                            );
                            let stop = session.stop_flag.clone();
                            let debug = cfg.ble_debug;
                            let handle = thread::Builder::new()
                                .name("vr-deck-miband7".into())
                                .spawn(move || {
                                    let rt = tokio::runtime::Builder::new_current_thread()
                                        .enable_all()
                                        .build()
                                        .expect("tokio ble rt");
                                    let st_bpm = hr_state.clone();
                                    let log_bpm = on_log.clone();
                                    let on_bpm = Arc::new(move |bpm: u16| {
                                        let was_active = {
                                            let mut st = st_bpm.lock().unwrap();
                                            st.inprogress_hits = 0;
                                            let active = st.bpm > 0
                                                && st.status == "ok"
                                                && st
                                                    .ts
                                                    .map(|t| t.elapsed().as_secs_f64() < 10.0)
                                                    .unwrap_or(false);
                                            st.bpm = bpm;
                                            st.ts = Some(Instant::now());
                                            st.status = "ok".into();
                                            st.seq += 1;
                                            active
                                        };
                                        if !was_active {
                                            emit_log(
                                                &log_bpm,
                                                format!("[miband7] live HR active: {bpm} BPM"),
                                            );
                                        }
                                    });
                                    let st_log = hr_state.clone();
                                    let log_c = on_log.clone();
                                    let mac_c = resolved_mac.clone();
                                    let log_fn = Arc::new(move |msg: String| {
                                        emit_log(&log_c, &msg);
                                        if let Some(c) =
                                            inspect_ble_error(&st_log, &log_c, &msg, mac_c.clone())
                                        {
                                            st_log.lock().unwrap().status = c.into();
                                        }
                                    });
                                    let st_stat = hr_state.clone();
                                    let log_s = on_log.clone();
                                    let mac_s = resolved_mac.clone();
                                    let status_cb = Arc::new(move |status: String| {
                                        let classified = inspect_ble_error(
                                            &st_stat,
                                            &log_s,
                                            &status,
                                            mac_s.clone(),
                                        );
                                        let clean = classified.unwrap_or(status.as_str());
                                        let mut st = st_stat.lock().unwrap();
                                        if classified.is_none() && clean != "disconnected" {
                                            st.inprogress_hits = 0;
                                        }
                                        if clean == "disconnected"
                                            && matches!(
                                                st.status.as_str(),
                                                "invalid_auth_key" | "bluez_busy" | "bluez_pair"
                                            )
                                        {
                                            return;
                                        }
                                        let prev = st.status.clone();
                                        st.status = clean.to_string();
                                        drop(st);
                                        if !clean.is_empty()
                                            && clean != prev
                                            && !matches!(
                                                clean,
                                                "scanning"
                                                    | "connecting"
                                                    | "authenticating"
                                                    | "disconnected"
                                                    | "ok"
                                            )
                                        {
                                            emit_log(&log_s, format!("[miband7] status: {clean}"));
                                        }
                                    });

                                    let mon = MiBand7BLEMonitor {
                                        mac: resolved_mac,
                                        auth_key: key_bytes,
                                        on_bpm,
                                        debug,
                                        log_fn: Some(log_fn),
                                        stop_flag: stop,
                                        status_cb: Some(status_cb),
                                    };
                                    rt.block_on(mon.run_forever());
                                })
                                .expect("spawn miband7");
                            session.threads.push(handle);
                        }
                    }
                }
            }
        }
        "ble_hr" => {
            if !try_acquire_ble_lock() {
                hr_state.lock().unwrap().status = "ble_locked".into();
                emit_log(
                    &on_log,
                    "[ble-hr] another vr-deck instance holds BLE lock; skipping duplicate BLE polling",
                );
            } else {
                session.owns_ble_lock = true;
                let mac_raw = if !cfg.ble_hr_mac.trim().is_empty() {
                    cfg.ble_hr_mac.trim()
                } else {
                    cfg.miband7_mac.trim()
                };
                let resolved_mac = if mac_raw.is_empty() {
                    None
                } else {
                    Some(mac_raw.to_ascii_uppercase())
                };
                emit_log(
                    &on_log,
                    format!(
                        "[ble-hr] standard 0x180D BLE mode (mac={})",
                        resolved_mac.as_deref().unwrap_or("auto")
                    ),
                );
                let stop = session.stop_flag.clone();
                let handle = thread::Builder::new()
                    .name("vr-deck-ble-hr".into())
                    .spawn(move || {
                        let rt = tokio::runtime::Builder::new_current_thread()
                            .enable_all()
                            .build()
                            .expect("tokio ble-hr rt");
                        let st_bpm = hr_state.clone();
                        let log_bpm = on_log.clone();
                        let on_bpm = Arc::new(move |bpm: u16| {
                            let was_active = {
                                let mut st = st_bpm.lock().unwrap();
                                let active = st.bpm > 0 && st.status == "ok";
                                st.bpm = bpm;
                                st.ts = Some(Instant::now());
                                st.status = "ok".into();
                                st.seq += 1;
                                active
                            };
                            if !was_active {
                                emit_log(&log_bpm, format!("[ble-hr] live HR active: {bpm} BPM"));
                            }
                        });
                        let st_log = hr_state.clone();
                        let log_c = on_log.clone();
                        let mac_c = resolved_mac.clone();
                        let log_fn = Arc::new(move |msg: String| {
                            emit_log(&log_c, &msg);
                            if let Some(c) =
                                inspect_ble_error(&st_log, &log_c, &msg, mac_c.clone())
                            {
                                st_log.lock().unwrap().status = c.into();
                            }
                        });
                        let st_stat = hr_state.clone();
                        let log_s = on_log.clone();
                        let mac_s = resolved_mac.clone();
                        let status_cb = Arc::new(move |status: String| {
                            let classified =
                                inspect_ble_error(&st_stat, &log_s, &status, mac_s.clone());
                            let clean = classified.unwrap_or(status.as_str());
                            st_stat.lock().unwrap().status = clean.to_string();
                        });

                        let mon = GenericBLEHRMonitor {
                            mac: resolved_mac,
                            on_bpm,
                            log_fn: Some(log_fn),
                            stop_flag: stop,
                            status_cb: Some(status_cb),
                        };
                        rt.block_on(mon.run_forever());
                    })
                    .expect("spawn ble-hr");
                session.threads.push(handle);
            }
        }
        "fake" => emit_log(&on_log, "[fake] simulating heart rate waveform"),
        _ => emit_log(&on_log, "[osc] heart rate disabled; hardware/HMD telemetry only"),
    }

    session
}

fn run_bridge_loop(
    config: Arc<Mutex<AppConfig>>,
    hr_state: Arc<Mutex<HrState>>,
    on_snapshot: Option<SnapshotCallback>,
    on_log: Option<OscLogCallback>,
    running: Arc<AtomicBool>,
    run_stop: Arc<AtomicBool>,
) {
    // Ensure no competing background OSC service/process is running before claiming UDP 9000.
    stop_external_osc_units(2.0);
    let mut locked = try_acquire_osc_lock();
    if !locked {
        let deadline = Instant::now() + Duration::from_millis(1500);
        while !locked && Instant::now() < deadline && !run_stop.load(Ordering::Relaxed) {
            thread::sleep(Duration::from_millis(100));
            locked = try_acquire_osc_lock();
        }
    }
    if !locked {
        emit_log(
            &on_log,
            "[osc] another OSC bridge already holds the global lock; skipping duplicate start",
        );
        running.store(false, Ordering::Relaxed);
        return;
    }

    let init_cfg = config.lock().unwrap().clone();
    let mut collector = if init_cfg.enable_stats {
        Some(TelemetryCollector::new())
    } else {
        None
    };
    if collector.is_some() {
        for _ in 0..5 {
            if run_stop.load(Ordering::Relaxed) {
                break;
            }
            thread::sleep(Duration::from_millis(50));
        }
    }

    let mut cur_sig = SourceSignature::from_cfg(&init_cfg);
    let mut session = start_source_for_config(&init_cfg, hr_state.clone(), on_log.clone());
    let t0 = Instant::now();
    let mut rapl_warned = false;
    let mut packets_sent = 0u64;
    let mut last_send_error = String::new();
    let mut cached_udp: Option<((String, u16), UdpSocket, SocketAddr)> = None;

    let mut send_udp = |host: &str, port: u16, payload: &[u8]| -> bool {
        let key = (host.to_string(), port);
        if cached_udp.as_ref().is_none_or(|(k, _, _)| k != &key) {
            match resolve_udp_endpoint(host, port).and_then(|addr| {
                bind_udp_for(addr)
                    .map(|s| (addr, s))
                    .map_err(|e| e.to_string())
            }) {
                Ok((addr, sock)) => cached_udp = Some((key, sock, addr)),
                Err(err) => {
                    if err != last_send_error {
                        last_send_error = err.clone();
                        emit_log(&on_log, format!("[osc] cannot resolve {host}:{port}: {err}"));
                    }
                    return false;
                }
            }
        }
        if let Some((_, ref sock, addr)) = cached_udp {
            match sock.send_to(payload, addr) {
                Ok(_) => {
                    last_send_error.clear();
                    true
                }
                Err(e) => {
                    let err = e.to_string();
                    if err != last_send_error {
                        last_send_error = err.clone();
                        emit_log(&on_log, format!("[osc] send to {host}:{port} failed: {err}"));
                    }
                    false
                }
            }
        } else {
            false
        }
    };

    while !run_stop.load(Ordering::Relaxed) {
        let cfg = config.lock().unwrap().clone();
        let new_sig = SourceSignature::from_cfg(&cfg);
        if new_sig != cur_sig {
            emit_log(
                &on_log,
                format!(
                    "[osc] HR source settings changed ({}); reloading source...",
                    cfg.hr_source
                ),
            );
            session.stop();
            if run_stop.load(Ordering::Relaxed) {
                break;
            }
            cur_sig = new_sig;
            session = start_source_for_config(&cfg, hr_state.clone(), on_log.clone());
        }

        if cfg.enable_stats && collector.is_none() {
            collector = Some(TelemetryCollector::new());
            thread::sleep(Duration::from_millis(250));
        } else if !cfg.enable_stats && collector.is_some() {
            collector = None;
        }

        if cfg.hr_source == "fake" {
            let sim = (80.0 + 20.0 * (t0.elapsed().as_secs_f64() / 5.0).sin()) as u16;
            let mut st = hr_state.lock().unwrap();
            st.bpm = sim;
            st.ts = Some(Instant::now());
            st.status = "ok".into();
            st.seq += 1;
        }

        let hr_enabled = cfg.hr_source != "none";
        let (hr_bpm, hr_ts, hr_status_raw, sample_seq) = {
            let st = hr_state.lock().unwrap();
            (st.bpm, st.ts, st.status.clone(), st.seq)
        };
        let timeout_s = cfg.hr_timeout_sec.max(3.0);
        let ok = hr_enabled
            && hr_bpm > 0
            && hr_ts.is_some_and(|t| t.elapsed().as_secs_f64() < timeout_s);
        let bpm = if ok { hr_bpm } else { 0 };

        let stats = collector.as_mut().map(TelemetryCollector::sample);
        if let Some(ref c) = collector {
            if c.rapl_denied() && !rapl_warned {
                rapl_warned = true;
                emit_log(
                    &on_log,
                    "[stats] intel-rapl unreadable (/sys/class/powercap/intel-rapl:0/energy_uj); CPU watts omitted",
                );
            }
        }

        let host = if cfg.vrchat_host.trim().is_empty() {
            "127.0.0.1"
        } else {
            cfg.vrchat_host.trim()
        };
        let port = if cfg.vrchat_port == 0 {
            9000
        } else {
            cfg.vrchat_port
        };

        if cfg.enable_params {
            let mut msgs: Vec<(&str, OscArg<'static>)> = Vec::new();
            if hr_enabled {
                let bpm_i = bpm as i32;
                msgs.push(("/avatar/parameters/HR", OscArg::Int(bpm_i)));
                msgs.push(("/avatar/parameters/onesHR", OscArg::Int(bpm_i % 10)));
                msgs.push(("/avatar/parameters/tensHR", OscArg::Int((bpm_i / 10) % 10)));
                msgs.push(("/avatar/parameters/hundredsHR", OscArg::Int(bpm_i / 100)));
                msgs.push((
                    "/avatar/parameters/HRPercent",
                    OscArg::Float((bpm.min(255) as f32) / 255.0),
                ));
                msgs.push(("/avatar/parameters/isHRConnected", OscArg::Bool(ok)));
                msgs.push(("/avatar/parameters/isHRActive", OscArg::Bool(ok)));
            }
            if let Some(ref s) = stats {
                if let Some(hmd) = s.hmd_battery_pct {
                    msgs.push(("/avatar/parameters/HMDBattery", OscArg::Float(hmd as f32 / 100.0)));
                    msgs.push(("/avatar/parameters/HMDCharging", OscArg::Bool(s.hmd_charging)));
                }
                if let Some(cpu) = s.cpu_pct {
                    msgs.push(("/avatar/parameters/CPULoad", OscArg::Float(cpu as f32 / 100.0)));
                }
                if let Some(gpu) = s.gpu_pct {
                    msgs.push(("/avatar/parameters/GPULoad", OscArg::Float(gpu as f32 / 100.0)));
                }
            }
            for (addr, arg) in msgs {
                let pkt = encode_osc_message(addr, &[arg]);
                if send_udp(host, port, &pkt) {
                    packets_sent += 1;
                }
            }
        }

        let msg = format_vrchat_chatbox(
            if ok { Some(bpm) } else { None },
            stats.as_ref(),
            ChatboxFormatOptions {
                show_hr: hr_enabled && cfg.chatbox_show_hr,
                show_hmd: cfg.chatbox_show_hmd,
                show_cpu: cfg.chatbox_show_cpu,
                show_gpu: cfg.chatbox_show_gpu,
                custom_note: &cfg.chatbox_custom_note,
                compact: cfg.chatbox_compact,
            },
        );
        if cfg.enable_chatbox && !msg.is_empty() {
            let pkt = encode_osc_message(
                "/chatbox/input",
                &[OscArg::Str(&msg), OscArg::Bool(true), OscArg::Bool(false)],
            );
            if send_udp(host, port, &pkt) {
                packets_sent += 1;
            }
        }

        if let Some(cb) = &on_snapshot {
            cb(BridgeSnapshot {
                running: true,
                source: cfg.hr_source.clone(),
                bpm,
                hr_connected: ok,
                hr_status: if ok { "ok".into() } else { hr_status_raw },
                telemetry: stats,
                chatbox_preview: msg,
                packets_sent,
                rapl_denied: collector.as_ref().is_some_and(TelemetryCollector::rapl_denied),
                sample_seq,
            });
        }

        let sleep_ms = (cfg.osc_interval_sec.max(1.5) * 1000.0) as u64;
        let step = 100u64;
        let mut waited = 0u64;
        while waited < sleep_ms && !run_stop.load(Ordering::Relaxed) {
            let d = (sleep_ms - waited).min(step);
            thread::sleep(Duration::from_millis(d));
            waited += d;
        }
    }

    // Clear avatar HR flags cleanly on shutdown so VRChat doesn't freeze on stale BPM
    let end_cfg = config.lock().unwrap().clone();
    if end_cfg.enable_params && end_cfg.hr_source != "none" {
        let host = if end_cfg.vrchat_host.trim().is_empty() {
            "127.0.0.1"
        } else {
            end_cfg.vrchat_host.trim()
        };
        let port = if end_cfg.vrchat_port == 0 {
            9000
        } else {
            end_cfg.vrchat_port
        };
        for (addr, arg) in [
            ("/avatar/parameters/HR", OscArg::Int(0)),
            ("/avatar/parameters/isHRConnected", OscArg::Bool(false)),
            ("/avatar/parameters/isHRActive", OscArg::Bool(false)),
        ] {
            let pkt = encode_osc_message(addr, &[arg]);
            let _ = send_udp(host, port, &pkt);
        }
    }

    session.stop();
    release_osc_lock();
    running.store(false, Ordering::Relaxed);
}
