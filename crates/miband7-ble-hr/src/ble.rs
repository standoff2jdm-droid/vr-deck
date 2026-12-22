//! Async Linux BlueZ BLE scanner, standard 0x180D HR monitor, and Xiaomi Mi Band 7 (Huami 2021) monitor.

use crate::crypto::{aes_ecb_encrypt, ecdh_generate_keypair, ecdh_shared_secret, parse_auth_key};
use crate::ppg::PPGHeartRateEstimator;
use crate::protocol::{
    parse_hr_measurement, parse_services_list, uuid_chunked_read, uuid_chunked_write,
    uuid_hr_control, uuid_hr_measure, uuid_raw_sensor_ctrl, uuid_raw_sensor_data, EP_AUTH,
    EP_HEARTRATE, EP_SERVICES, Huami2021Decoder, Huami2021Encoder, UUID_HR_SERVICE_STR,
    UUID_MIBAND_SERVICE_STR,
};
use anyhow::{anyhow, bail, Result};
use bluer::gatt::remote::Characteristic;
use bluer::{Adapter, Address, Device, DiscoveryFilter, DiscoveryTransport, Session};
use futures::StreamExt;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::str::FromStr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::process::Command;
use tokio::sync::{oneshot, Mutex};
use uuid::Uuid;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BleDeviceMatch {
    /// "miband7" | "ble_hr" | "other"
    pub kind: String,
    pub rssi: i16,
    pub addr: String,
    pub name: String,
    pub uuids: Vec<String>,
}

/// Discover nearby Mi Band 7 / Huami AND standard BLE HR (0x180D) devices.
pub async fn scan_ble_hr_devices(timeout_secs: f64) -> Result<Vec<BleDeviceMatch>> {
    let session = Session::new().await?;
    let adapter = session.default_adapter().await?;
    let _ = adapter.set_powered(true).await;

    let filter = DiscoveryFilter {
        transport: DiscoveryTransport::Le,
        duplicate_data: true,
        ..Default::default()
    };
    let _ = adapter.set_discovery_filter(filter).await;

    let mut found: HashMap<Address, BleDeviceMatch> = HashMap::new();

    if let Ok(events) = adapter.discover_devices().await {
        futures::pin_mut!(events);
        let deadline = tokio::time::Instant::now()
            + Duration::from_secs_f64(timeout_secs.clamp(1.0, 30.0));
        loop {
            let now = tokio::time::Instant::now();
            if now >= deadline {
                break;
            }
            let rem = deadline - now;
            match tokio::time::timeout(rem, events.next()).await {
                Ok(Some(bluer::AdapterEvent::DeviceAdded(addr))) => {
                    if let Ok(dev) = adapter.device(addr) {
                        if let Some(m) = classify_device(&dev, addr).await {
                            found.insert(addr, m);
                        }
                    }
                }
                Ok(Some(_)) => {}
                Ok(None) | Err(_) => break,
            }
        }
    }

    // Also include cached devices from adapter (some devices may already be known in BlueZ)
    if let Ok(addrs) = adapter.device_addresses().await {
        for addr in addrs {
            if let Ok(dev) = adapter.device(addr) {
                if let Some(m) = classify_device(&dev, addr).await {
                    if m.rssi > -999 {
                        found.entry(addr).or_insert(m);
                    }
                }
            }
        }
    }

    let mut matches: Vec<BleDeviceMatch> = found.into_values().collect();
    matches.sort_by(|a, b| {
        let rank = |k: &str| match k {
            "miband7" => 0,
            "ble_hr" => 1,
            _ => 2,
        };
        rank(&a.kind)
            .cmp(&rank(&b.kind))
            .then_with(|| b.rssi.cmp(&a.rssi))
    });
    Ok(matches)
}

async fn classify_device(dev: &Device, addr: Address) -> Option<BleDeviceMatch> {
    let name = dev
        .name()
        .await
        .ok()
        .flatten()
        .unwrap_or_default()
        .trim()
        .to_string();
    let rssi = dev.rssi().await.ok().flatten().unwrap_or(-999);
    let uuids_set = dev.uuids().await.ok().flatten().unwrap_or_default();
    let mut uuids: Vec<String> = uuids_set
        .into_iter()
        .map(|u| u.to_string().to_ascii_lowercase())
        .collect();
    uuids.sort();

    let low_name = name.to_ascii_lowercase();
    let is_huami = uuids.iter().any(|u| u == UUID_MIBAND_SERVICE_STR)
        || ["band 7", "band7", "xiaomi", "mi smart", "amazfit"]
            .iter()
            .any(|k| low_name.contains(k));
    let is_std_hr = uuids.iter().any(|u| u == UUID_HR_SERVICE_STR)
        || ["polar", "coospo", "garmin", "hrm", "heart"]
            .iter()
            .any(|k| low_name.contains(k));
    let kind = if is_huami {
        "miband7"
    } else if is_std_hr {
        "ble_hr"
    } else {
        "other"
    };

    Some(BleDeviceMatch {
        kind: kind.to_string(),
        rssi,
        addr: addr.to_string().to_ascii_uppercase(),
        name: if name.is_empty() {
            "<no name>".to_string()
        } else {
            name
        },
        uuids,
    })
}

async fn run_bluetoothctl(args: &[&str], timeout_secs: f64) -> (i32, String) {
    let fut = Command::new("bluetoothctl")
        .args(args)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .output();
    match tokio::time::timeout(Duration::from_secs_f64(timeout_secs), fut).await {
        Ok(Ok(out)) => (
            out.status.code().unwrap_or(-1),
            String::from_utf8_lossy(&out.stdout).to_string(),
        ),
        _ => (-1, String::new()),
    }
}

async fn bluez_device_flags(mac: &str) -> (bool, bool) {
    let (rc, out) = run_bluetoothctl(&["info", mac], 3.0).await;
    if rc != 0 && out.is_empty() {
        return (false, false);
    }
    (out.contains("Paired: yes"), out.contains("Connected: yes"))
}

async fn release_bluez_device(mac: &str, remove_if_paired: bool) -> &'static str {
    let (paired, connected) = bluez_device_flags(mac).await;
    if paired && remove_if_paired {
        let (rc, _) = run_bluetoothctl(&["remove", mac], 5.0).await;
        if rc == 0 {
            tokio::time::sleep(Duration::from_secs(1)).await;
            return "removed";
        }
    }
    if connected {
        let (rc, _) = run_bluetoothctl(&["disconnect", mac], 5.0).await;
        if rc == 0 {
            tokio::time::sleep(Duration::from_secs(1)).await;
            return "disconnected";
        }
    }
    ""
}

async fn find_device_by_mac(adapter: &Adapter, mac: &str, timeout_secs: f64) -> Option<Device> {
    let target_addr = Address::from_str(mac).ok()?;

    // Quick discovery pass so BlueZ refreshes advertisements
    let filter = DiscoveryFilter {
        transport: DiscoveryTransport::Le,
        duplicate_data: true,
        ..Default::default()
    };
    let _ = adapter.set_discovery_filter(filter).await;

    if let Ok(events) = adapter.discover_devices().await {
        futures::pin_mut!(events);
        let deadline =
            tokio::time::Instant::now() + Duration::from_secs_f64(timeout_secs.clamp(1.0, 20.0));
        loop {
            if let Ok(dev) = adapter.device(target_addr) {
                if dev.rssi().await.ok().flatten().is_some() {
                    return Some(dev);
                }
            }
            let now = tokio::time::Instant::now();
            if now >= deadline {
                break;
            }
            match tokio::time::timeout(deadline - now, events.next()).await {
                Ok(Some(bluer::AdapterEvent::DeviceAdded(addr))) if addr == target_addr => {
                    if let Ok(dev) = adapter.device(addr) {
                        return Some(dev);
                    }
                }
                Ok(Some(_)) => {}
                Ok(None) | Err(_) => break,
            }
        }
    }

    // Fallback: check if device already known in adapter
    if let Ok(addrs) = adapter.device_addresses().await {
        if addrs.contains(&target_addr) {
            if let Ok(dev) = adapter.device(target_addr) {
                if dev.rssi().await.ok().flatten().is_some()
                    || dev.is_connected().await.unwrap_or(false)
                {
                    return Some(dev);
                }
            }
        }
    }
    None
}

async fn collect_characteristics(device: &Device) -> Result<HashMap<Uuid, Characteristic>> {
    let mut map = HashMap::new();
    for svc in device.services().await? {
        for ch in svc.characteristics().await? {
            if let Ok(u) = ch.uuid().await {
                map.insert(u, ch);
            }
        }
    }
    Ok(map)
}

async fn write_char_auto(ch: &Characteristic, data: &[u8]) -> Result<()> {
    let flags = ch.flags().await.unwrap_or_default();
    if flags.write {
        ch.write_ext(
            data,
            &bluer::gatt::remote::CharacteristicWriteRequest {
                op_type: bluer::gatt::WriteOp::Request,
                ..Default::default()
            },
        )
        .await?;
    } else {
        ch.write_ext(
            data,
            &bluer::gatt::remote::CharacteristicWriteRequest {
                op_type: bluer::gatt::WriteOp::Command,
                ..Default::default()
            },
        )
        .await?;
    }
    Ok(())
}

pub type BpmCallback = Arc<dyn Fn(u16) + Send + Sync>;
pub type LogCallback = Arc<dyn Fn(String) + Send + Sync>;
pub type StatusCallback = Arc<dyn Fn(String) + Send + Sync>;

/// Standard Bluetooth SIG 0x180D / 0x2A37 Heart Rate monitor (no auth key needed).
pub struct GenericBLEHRMonitor {
    pub mac: Option<String>,
    pub on_bpm: BpmCallback,
    pub log_fn: Option<LogCallback>,
    pub stop_flag: Arc<AtomicBool>,
    pub status_cb: Option<StatusCallback>,
}

impl GenericBLEHRMonitor {
    fn set_status(&self, code: &str) {
        if let Some(cb) = &self.status_cb {
            cb(code.to_string());
        }
    }

    fn log(&self, msg: impl Into<String>) {
        let s = msg.into();
        if let Some(cb) = &self.log_fn {
            cb(s);
        } else {
            println!("{s}");
        }
    }

    fn stopped(&self) -> bool {
        self.stop_flag.load(Ordering::Relaxed)
    }

    async fn connect_once(&self) -> Result<()> {
        self.set_status("scanning");
        let session = Session::new().await?;
        let adapter = session.default_adapter().await?;
        let _ = adapter.set_powered(true).await;

        let target_mac = if let Some(ref m) = self.mac {
            m.trim().to_ascii_uppercase()
        } else {
            let rows = scan_ble_hr_devices(6.0).await?;
            let chosen = rows
                .iter()
                .find(|r| r.kind == "ble_hr")
                .or_else(|| rows.iter().find(|r| r.kind == "miband7"));
            let Some(dev) = chosen else {
                self.set_status("not_advertising");
                self.log("[ble-hr] no standard 0x180D heart rate sensor found");
                return Ok(());
            };
            self.log(format!("[ble-hr] auto-selected {} ({})", dev.addr, dev.name));
            dev.addr.clone()
        };

        let Some(device) = find_device_by_mac(&adapter, &target_mac, 6.0).await else {
            self.set_status("not_advertising");
            self.log(format!("[ble-hr] {target_mac} not advertising right now"));
            return Ok(());
        };

        self.set_status("connecting");
        self.log(format!("[ble-hr] connecting to {target_mac}..."));
        tokio::time::timeout(Duration::from_secs(15), device.connect()).await??;

        let res = async {
            let chars = collect_characteristics(&device).await?;
            let hr_char = chars
                .get(&uuid_hr_measure())
                .ok_or_else(|| anyhow!("Device does not expose standard 0x2A37 HR characteristic"))?;
            let stream = hr_char.notify().await?;
            futures::pin_mut!(stream);
            self.set_status("warmup");
            self.log("[ble-hr] subscribed to 0x2A37 heart rate notifications");

            while !self.stopped() {
                match tokio::time::timeout(Duration::from_secs(1), stream.next()).await {
                    Ok(Some(raw)) => {
                        let bpm = parse_hr_measurement(&raw);
                        if bpm > 0 {
                            self.set_status("ok");
                            (self.on_bpm)(bpm);
                        }
                    }
                    Ok(None) => break,
                    Err(_) => {
                        if !device.is_connected().await.unwrap_or(false) {
                            break;
                        }
                    }
                }
            }
            Ok::<(), anyhow::Error>(())
        }
        .await;

        let _ = device.disconnect().await;
        if !self.stopped() {
            self.set_status("disconnected");
        }
        res
    }

    pub async fn run_forever(&self) {
        while !self.stopped() {
            if let Err(exc) = self.connect_once().await {
                self.set_status("disconnected");
                self.log(format!("[ble-hr] {exc}"));
            }
            for _ in 0..30 {
                if self.stopped() {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
        }
    }
}

/// Maintain authenticated Mi Band 7 BLE connection and stream live BPM.
pub struct MiBand7BLEMonitor {
    pub mac: Option<String>,
    pub auth_key: [u8; 16],
    pub on_bpm: BpmCallback,
    pub debug: bool,
    pub log_fn: Option<LogCallback>,
    pub stop_flag: Arc<AtomicBool>,
    pub status_cb: Option<StatusCallback>,
}

impl MiBand7BLEMonitor {
    fn set_status(&self, code: &str) {
        if let Some(cb) = &self.status_cb {
            cb(code.to_string());
        }
    }

    fn log(&self, msg: impl Into<String>) {
        let s = msg.into();
        if let Some(cb) = &self.log_fn {
            cb(s);
        } else {
            println!("{s}");
        }
    }

    fn stopped(&self) -> bool {
        self.stop_flag.load(Ordering::Relaxed)
    }

    async fn release_bluez(&self, mac: &str, remove_if_paired: bool) -> &'static str {
        let action = release_bluez_device(mac, remove_if_paired).await;
        if action == "removed" {
            self.log(format!(
                "[miband7] cleared BlueZ HID pairing (bluetoothctl remove {mac})"
            ));
        } else if action == "disconnected" && self.debug {
            self.log(format!(
                "[miband7] {mac} held in BlueZ; disconnected to resume advertising"
            ));
        }
        action
    }

    async fn resolve_target(&self, adapter: &Adapter) -> Result<Option<(String, Device)>> {
        if let Some(ref raw_mac) = self.mac {
            let mac = raw_mac.trim().to_ascii_uppercase();
            self.release_bluez(&mac, false).await;
            if let Some(dev) = find_device_by_mac(adapter, &mac, 7.0).await {
                return Ok(Some((mac, dev)));
            }
            if !self.release_bluez(&mac, false).await.is_empty() {
                if let Some(dev) = find_device_by_mac(adapter, &mac, 7.0).await {
                    return Ok(Some((mac, dev)));
                }
            }
            return Ok(None);
        }

        let matches = scan_ble_hr_devices(6.0).await?;
        let Some(huami) = matches.into_iter().find(|m| m.kind == "miband7") else {
            return Ok(None);
        };
        let addr = huami.addr.clone();
        self.release_bluez(&addr, false).await;
        self.log(format!("[miband7] auto-selected {addr} ({})", huami.name));
        let parsed = Address::from_str(&addr)?;
        let dev = adapter.device(parsed)?;
        Ok(Some((addr, dev)))
    }

    async fn send_endpoint(
        encoder: &Mutex<Huami2021Encoder>,
        write_lock: &Mutex<()>,
        chunked_write: &Characteristic,
        endpoint: u16,
        data: &[u8],
        encrypt: bool,
        debug: bool,
        log_fn: &Option<LogCallback>,
    ) -> Result<()> {
        let chunks = {
            let mut enc = encoder.lock().await;
            enc.encode_chunks(endpoint, data, encrypt)?
        };
        for chunk in chunks {
            let _g = write_lock.lock().await;
            if debug {
                let msg = format!("[ble tx] 0016: {}", hex::encode(&chunk));
                if let Some(cb) = log_fn {
                    cb(msg);
                } else {
                    println!("{msg}");
                }
            }
            write_char_auto(chunked_write, &chunk).await?;
        }
        Ok(())
    }

    async fn connect_once(&self) -> Result<Option<String>> {
        self.set_status("scanning");
        let session = Session::new().await?;
        let adapter = session.default_adapter().await?;
        let _ = adapter.set_powered(true).await;

        let Some((target_mac, device)) = self.resolve_target(&adapter).await? else {
            self.set_status("not_advertising");
            self.log("[miband7] band not advertising (turn off phone Bluetooth first)");
            return Ok(None);
        };

        self.set_status("connecting");
        self.log(format!("[miband7] connecting to {target_mac}..."));
        tokio::time::timeout(Duration::from_secs(15), device.connect()).await??;

        let res = self.run_authenticated_session(&device).await;
        let _ = device.disconnect().await;
        res?;
        Ok(Some(target_mac))
    }

    async fn run_authenticated_session(&self, device: &Device) -> Result<()> {
        let chars = collect_characteristics(device).await?;
        let chunked_read = chars
            .get(&uuid_chunked_read())
            .ok_or_else(|| anyhow!("Missing Huami chunked read characteristic (0x0017)"))?
            .clone();
        let chunked_write = chars
            .get(&uuid_chunked_write())
            .ok_or_else(|| anyhow!("Missing Huami chunked write characteristic (0x0016)"))?
            .clone();

        let encoder = Arc::new(Mutex::new(Huami2021Encoder::new(23)));
        let decoder = Arc::new(Mutex::new(Huami2021Decoder::new()));
        let write_lock = Arc::new(Mutex::new(()));

        let (priv_ec, pub_ec) = ecdh_generate_keypair();
        let (auth_tx, auth_rx) = oneshot::channel::<Result<()>>();
        let (svcs_tx, svcs_rx) = oneshot::channel::<HashMap<u16, bool>>();
        let auth_tx = Arc::new(Mutex::new(Some(auth_tx)));
        let svcs_tx = Arc::new(Mutex::new(Some(svcs_tx)));

        let chunked_stream = chunked_read.notify().await?;

        // Background task handling chunked notifications (ACKs + auth + services list)
        let enc_c = encoder.clone();
        let dec_c = decoder.clone();
        let wlock_c = write_lock.clone();
        let cr_c = chunked_read.clone();
        let cw_c = chunked_write.clone();
        let auth_key = self.auth_key;
        let debug = self.debug;
        let log_fn_c = self.log_fn.clone();
        let auth_tx_c = auth_tx.clone();
        let svcs_tx_c = svcs_tx.clone();

        let chunked_task = tokio::spawn(async move {
            futures::pin_mut!(chunked_stream);
            while let Some(raw_bytes) = chunked_stream.next().await {
                if debug {
                    let msg = format!("[ble rx] chunked: {}", hex::encode(&raw_bytes));
                    if let Some(cb) = &log_fn_c {
                        cb(msg);
                    } else {
                        println!("{msg}");
                    }
                }
                let (needs_ack, last_handle, last_count, decoded) = {
                    let mut dec = dec_c.lock().await;
                    let (ack, d) = dec.feed(&raw_bytes);
                    (ack, dec.last_handle, dec.last_count, d)
                };
                if needs_ack {
                    let ack = [0x04u8, 0x00, last_handle, 0x01, last_count];
                    let _g = wlock_c.lock().await;
                    let _ = write_char_auto(&cr_c, &ack).await;
                }
                if let Some((ep, payload)) = decoded {
                    if debug {
                        let msg = format!("[ble ep] 0x{ep:04x}: {}", hex::encode(&payload));
                        if let Some(cb) = &log_fn_c {
                            cb(msg);
                        } else {
                            println!("{msg}");
                        }
                    }
                    if ep == EP_AUTH {
                        if payload.len() >= 3 && payload[0..3] == [0x10, 0x04, 0x01] {
                            if payload.len() < 67 {
                                if let Some(tx) = auth_tx_c.lock().await.take() {
                                    let _ = tx.send(Err(anyhow!(
                                        "Short auth pubkey payload: {}",
                                        payload.len()
                                    )));
                                }
                                continue;
                            }
                            let remote_rand = &payload[3..19];
                            let remote_pub = &payload[19..67];
                            match ecdh_shared_secret(&priv_ec, remote_pub) {
                                Ok(shared) => {
                                    let seq = u32::from_le_bytes(shared[0..4].try_into().unwrap());
                                    let mut sess_key = [0u8; 16];
                                    for i in 0..16 {
                                        sess_key[i] = shared[8 + i] ^ auth_key[i];
                                    }
                                    enc_c.lock().await.set_encryption(seq, sess_key);
                                    dec_c.lock().await.set_session_key(Some(sess_key));

                                    let out1 = aes_ecb_encrypt(remote_rand, &auth_key);
                                    let out2 = aes_ecb_encrypt(remote_rand, &sess_key);
                                    let mut reply = Vec::with_capacity(33);
                                    reply.push(0x05);
                                    reply.extend_from_slice(&out1);
                                    reply.extend_from_slice(&out2);
                                    let _ = Self::send_endpoint(
                                        &enc_c,
                                        &wlock_c,
                                        &cw_c,
                                        EP_AUTH,
                                        &reply,
                                        false,
                                        debug,
                                        &log_fn_c,
                                    )
                                    .await;
                                }
                                Err(e) => {
                                    if let Some(tx) = auth_tx_c.lock().await.take() {
                                        let _ = tx.send(Err(e));
                                    }
                                }
                            }
                        } else if payload.len() >= 3 && payload[0..2] == [0x10, 0x05] {
                            if let Some(tx) = auth_tx_c.lock().await.take() {
                                if payload[2] == 0x01 {
                                    let _ = tx.send(Ok(()));
                                } else if payload[2] == 0x25 {
                                    let _ = tx.send(Err(anyhow!(
                                        "Invalid Mi Band 7 Auth Key (0x25)"
                                    )));
                                } else {
                                    let _ = tx.send(Err(anyhow!(
                                        "Auth rejected, status=0x{:02x}",
                                        payload[2]
                                    )));
                                }
                            }
                        }
                    } else if ep == EP_SERVICES && payload.len() >= 3 && payload[0] == 0x04 {
                        let svcs = parse_services_list(&payload);
                        if let Some(tx) = svcs_tx_c.lock().await.take() {
                            let _ = tx.send(svcs);
                        }
                    }
                }
            }
        });

        let session_res = async {
            self.set_status("authenticating");
            let mut init_cmd = Vec::with_capacity(52);
            init_cmd.extend_from_slice(&[0x04, 0x02, 0x00, 0x02]);
            init_cmd.extend_from_slice(&pub_ec);
            Self::send_endpoint(
                &encoder,
                &write_lock,
                &chunked_write,
                EP_AUTH,
                &init_cmd,
                false,
                self.debug,
                &self.log_fn,
            )
            .await?;

            match tokio::time::timeout(Duration::from_secs(12), auth_rx).await {
                Ok(Ok(Ok(()))) => {}
                Ok(Ok(Err(e))) => return Err(e),
                Ok(Err(_)) => bail!("Auth channel closed"),
                Err(_) => bail!("Timed out waiting for Mi Band 7 auth handshake"),
            }
            self.set_status("warmup");
            self.log("[miband7] authenticated OK");

            Self::send_endpoint(
                &encoder,
                &write_lock,
                &chunked_write,
                EP_SERVICES,
                &[0x03],
                false,
                self.debug,
                &self.log_fn,
            )
            .await?;

            let services = tokio::time::timeout(Duration::from_secs(4), svcs_rx)
                .await
                .ok()
                .and_then(|r| r.ok())
                .unwrap_or_default();

            let last_2a37_at = Arc::new(Mutex::new(None::<Instant>));
            let hr_task = if let Some(hr_char) = chars.get(&uuid_hr_measure()) {
                let stream = hr_char.notify().await?;
                let on_bpm = self.on_bpm.clone();
                let status_cb = self.status_cb.clone();
                let log_fn = self.log_fn.clone();
                let debug = self.debug;
                let last_2a37 = last_2a37_at.clone();
                Some(tokio::spawn(async move {
                    futures::pin_mut!(stream);
                    while let Some(raw) = stream.next().await {
                        let bpm = parse_hr_measurement(&raw);
                        if debug {
                            let msg = format!("[ble hr] {} -> {bpm}", hex::encode(&raw));
                            if let Some(cb) = &log_fn {
                                cb(msg);
                            } else {
                                println!("{msg}");
                            }
                        }
                        if bpm > 0 {
                            *last_2a37.lock().await = Some(Instant::now());
                            if let Some(cb) = &status_cb {
                                cb("ok".to_string());
                            }
                            on_bpm(bpm);
                        }
                    }
                }))
            } else {
                None
            };

            let use_zepp_hr = services.contains_key(&EP_HEARTRATE)
                || !chars.contains_key(&uuid_hr_control());
            let raw_data_char = chars.get(&uuid_raw_sensor_data()).cloned();
            let raw_ctrl_char = chars.get(&uuid_raw_sensor_ctrl()).cloned();
            let has_raw_sensor = raw_data_char.is_some() && raw_ctrl_char.is_some();

            if use_zepp_hr || has_raw_sensor {
                let hr_enc = *services.get(&EP_HEARTRATE).unwrap_or(&false);
                let ppg = Arc::new(Mutex::new(PPGHeartRateEstimator::new()));
                let last_raw_pkt_at = Arc::new(Mutex::new(None::<Instant>));
                let mut raw_task: Option<tokio::task::JoinHandle<()>> = None;
                let mut raw_started = false;
                let mut last_raw_start = Instant::now();
                let connected_at = Instant::now();
                let t_origin = Instant::now();

                async fn start_raw(
                    raw_ctrl: &Characteristic,
                    write_lock: &Mutex<()>,
                ) -> Result<Instant> {
                    let _g = write_lock.lock().await;
                    write_char_auto(raw_ctrl, &[0x01, 0x03, 0x19]).await?;
                    write_char_auto(raw_ctrl, &[0x01, 0x03, 0x00, 0x00, 0x00, 0x19]).await?;
                    write_char_auto(raw_ctrl, &[0x02]).await?;
                    Ok(Instant::now())
                }

                if has_raw_sensor && !use_zepp_hr {
                    if let (Some(rd), Some(rc)) = (&raw_data_char, &raw_ctrl_char) {
                        let stream = rd.notify().await?;
                        let ppg_c = ppg.clone();
                        let last_pkt_c = last_raw_pkt_at.clone();
                        raw_task = Some(tokio::spawn(async move {
                            futures::pin_mut!(stream);
                            while let Some(raw) = stream.next().await {
                                *last_pkt_c.lock().await = Some(Instant::now());
                                ppg_c.lock().await.feed_packet(&raw);
                            }
                        }));
                        last_raw_start = start_raw(rc, &write_lock).await?;
                        raw_started = true;
                        self.log("[miband7] remote PPG raw sensor started (0x0001/0x0002)");
                    }
                }

                if use_zepp_hr {
                    Self::send_endpoint(
                        &encoder,
                        &write_lock,
                        &chunked_write,
                        EP_HEARTRATE,
                        &[0x04, 0x01],
                        hr_enc,
                        self.debug,
                        &self.log_fn,
                    )
                    .await?;
                    self.log(format!(
                        "[miband7] realtime HR started via 0x001d (encrypted={hr_enc})"
                    ));
                }

                let mut last_keepalive = Instant::now();
                let mut keepalive_fails = 0u32;

                while !self.stopped() {
                    tokio::time::sleep(Duration::from_secs(1)).await;
                    if self.stopped() || !device.is_connected().await.unwrap_or(false) {
                        break;
                    }
                    let now = Instant::now();
                    if use_zepp_hr && now.duration_since(last_keepalive) >= Duration::from_secs(3) {
                        last_keepalive = now;
                        match Self::send_endpoint(
                            &encoder,
                            &write_lock,
                            &chunked_write,
                            EP_HEARTRATE,
                            &[0x04, 0x02],
                            hr_enc,
                            self.debug,
                            &self.log_fn,
                        )
                        .await
                        {
                            Ok(()) => keepalive_fails = 0,
                            Err(e) => {
                                keepalive_fails += 1;
                                if self.debug {
                                    self.log(format!(
                                        "[miband7] keepalive error ({keepalive_fails}/3): {e}"
                                    ));
                                }
                                if keepalive_fails >= 3 {
                                    if let Some(t) = raw_task {
                                        t.abort();
                                    }
                                    if let Some(t) = hr_task {
                                        t.abort();
                                    }
                                    return Err(e);
                                }
                            }
                        }
                    }

                    let silent_2a37 = last_2a37_at
                        .lock()
                        .await
                        .map(|t| now.duration_since(t) > Duration::from_secs(5))
                        .unwrap_or(true);

                    if has_raw_sensor
                        && !raw_started
                        && now.duration_since(connected_at) > Duration::from_secs(6)
                        && silent_2a37
                    {
                        if let (Some(rd), Some(rc)) = (&raw_data_char, &raw_ctrl_char) {
                            if let Ok(stream) = rd.notify().await {
                                let ppg_c = ppg.clone();
                                let last_pkt_c = last_raw_pkt_at.clone();
                                raw_task = Some(tokio::spawn(async move {
                                    futures::pin_mut!(stream);
                                    while let Some(raw) = stream.next().await {
                                        *last_pkt_c.lock().await = Some(Instant::now());
                                        ppg_c.lock().await.feed_packet(&raw);
                                    }
                                }));
                                if let Ok(ts) = start_raw(rc, &write_lock).await {
                                    last_raw_start = ts;
                                    raw_started = true;
                                    self.log("[miband7] 0x2A37 silent; enabled fallback PPG raw sensor (0x0001/0x0002)");
                                }
                            }
                        }
                    }

                    if raw_started {
                        let last_pkt = *last_raw_pkt_at.lock().await;
                        let stalled = last_pkt
                            .map(|t| now.duration_since(t) > Duration::from_millis(3500))
                            .unwrap_or(false);
                        let no_initial = last_pkt.is_none()
                            && now.duration_since(last_raw_start) > Duration::from_secs(4);
                        if (stalled || no_initial)
                            && now.duration_since(last_raw_start) > Duration::from_secs(5)
                        {
                            if self.debug {
                                self.log("[miband7] raw PPG stream stalled; restarting sensor");
                            }
                            if let Some(rc) = &raw_ctrl_char {
                                if let Ok(ts) = start_raw(rc, &write_lock).await {
                                    last_raw_start = ts;
                                }
                            }
                        }
                        if silent_2a37 {
                            let mut guard = ppg.lock().await;
                            let bpm = guard.estimate(t_origin.elapsed().as_secs_f64());
                            let st = guard.last_status;
                            drop(guard);
                            if bpm > 0 {
                                self.set_status("ok");
                                (self.on_bpm)(bpm);
                            } else {
                                self.set_status(st);
                            }
                        }
                    }
                }

                if device.is_connected().await.unwrap_or(false) {
                    if raw_started {
                        if let Some(rc) = &raw_ctrl_char {
                            let _g = write_lock.lock().await;
                            let _ = write_char_auto(rc, &[0x03]).await;
                        }
                    }
                    if use_zepp_hr {
                        let _ = Self::send_endpoint(
                            &encoder,
                            &write_lock,
                            &chunked_write,
                            EP_HEARTRATE,
                            &[0x04, 0x00],
                            hr_enc,
                            self.debug,
                            &self.log_fn,
                        )
                        .await;
                    }
                }
                if let Some(t) = raw_task {
                    t.abort();
                }
            } else if let Some(ctrl) = chars.get(&uuid_hr_control()) {
                {
                    let _g = write_lock.lock().await;
                    write_char_auto(ctrl, &[0x15, 0x02, 0x00]).await?;
                    write_char_auto(ctrl, &[0x15, 0x01, 0x00]).await?;
                    write_char_auto(ctrl, &[0x15, 0x01, 0x01]).await?;
                }
                self.log("[miband7] realtime HR started via legacy 0x2a39");
                while !self.stopped() && device.is_connected().await.unwrap_or(false) {
                    for _ in 0..12 {
                        if self.stopped() || !device.is_connected().await.unwrap_or(false) {
                            break;
                        }
                        tokio::time::sleep(Duration::from_secs(1)).await;
                    }
                    if !self.stopped() && device.is_connected().await.unwrap_or(false) {
                        let _g = write_lock.lock().await;
                        let _ = write_char_auto(ctrl, &[0x16]).await;
                    }
                }
            }

            if let Some(t) = hr_task {
                t.abort();
            }
            Ok::<(), anyhow::Error>(())
        }
        .await;

        chunked_task.abort();
        session_res
    }

    pub async fn run_forever(&self) {
        let mut last_mac = self.mac.as_ref().map(|m| m.trim().to_ascii_uppercase());
        while !self.stopped() {
            let mut retry_ticks = 30usize;
            match self.connect_once().await {
                Ok(Some(m)) => {
                    last_mac = Some(m);
                    if !self.stopped() {
                        self.set_status("disconnected");
                    }
                }
                Ok(None) => {}
                Err(exc) => {
                    let err = exc.to_string();
                    if let Some(ref m) = last_mac {
                        let (paired, _) = bluez_device_flags(m).await;
                        if paired && self.release_bluez(m, false).await == "disconnected" {
                            retry_ticks = 15;
                        }
                    }
                    self.set_status("disconnected");
                    self.log(format!("[miband7] {err}"));
                }
            }
            for _ in 0..retry_ticks {
                if self.stopped() {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
        }
    }
}

/// Connect to BLE HR sensor or Mi Band 7 once, wait for first BPM sample, and report status.
pub async fn test_hr_sensor_once(
    source: &str,
    mac: &str,
    auth_key_hex: &str,
    timeout_secs: f64,
    progress_cb: Option<LogCallback>,
) -> (bool, String) {
    let stop_flag = Arc::new(AtomicBool::new(false));
    let got_bpm = Arc::new(std::sync::Mutex::new(None::<u16>));
    let last_err = Arc::new(std::sync::Mutex::new(None::<String>));

    let stop_c = stop_flag.clone();
    let got_c = got_bpm.clone();
    let on_bpm: BpmCallback = Arc::new(move |val: u16| {
        if val > 0 {
            *got_c.lock().unwrap() = Some(val);
            stop_c.store(true, Ordering::Relaxed);
        }
    });

    let err_c = last_err.clone();
    let prog_c = progress_cb.clone();
    let on_log: LogCallback = Arc::new(move |msg: String| {
        if let Some(cb) = &prog_c {
            cb(msg.clone());
        }
        let low = msg.to_ascii_lowercase();
        if [
            "error",
            "invalid",
            "rejected",
            "not advertising",
            "not expose",
        ]
        .iter()
        .any(|k| low.contains(k))
        {
            *err_c.lock().unwrap() = Some(msg);
        }
    });

    let target_mac = {
        let m = mac.trim().to_ascii_uppercase();
        if m.is_empty() {
            None
        } else {
            Some(m)
        }
    };

    let task = match source {
        "miband7" => {
            let key = match parse_auth_key(auth_key_hex) {
                Ok(k) => k,
                Err(e) => return (false, e.to_string()),
            };
            let mon = MiBand7BLEMonitor {
                mac: target_mac,
                auth_key: key,
                on_bpm,
                debug: false,
                log_fn: Some(on_log),
                stop_flag: stop_flag.clone(),
                status_cb: None,
            };
            tokio::spawn(async move { mon.run_forever().await })
        }
        "ble_hr" => {
            let mon = GenericBLEHRMonitor {
                mac: target_mac,
                on_bpm,
                log_fn: Some(on_log),
                stop_flag: stop_flag.clone(),
                status_cb: None,
            };
            tokio::spawn(async move { mon.run_forever().await })
        }
        other => return (false, format!("Unsupported BLE test source: {other}")),
    };

    let deadline = tokio::time::Instant::now() + Duration::from_secs_f64(timeout_secs.max(3.0));
    while !stop_flag.load(Ordering::Relaxed) && tokio::time::Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
    stop_flag.store(true, Ordering::Relaxed);
    task.abort();
    let _ = task.await;

    if let Some(bpm) = *got_bpm.lock().unwrap() {
        return (true, format!("OK — {bpm} BPM"));
    }
    if let Some(err) = last_err.lock().unwrap().clone() {
        return (false, err);
    }
    (false, "__TIMEOUT__".to_string())
}
