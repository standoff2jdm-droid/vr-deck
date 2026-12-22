//! Real-time low-latency BLE RSSI monitor using BlueZ DuplicateData streaming.

use anyhow::Result;
use bluer::{Address, DiscoveryFilter, DiscoveryTransport, Session};
use futures::StreamExt;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::str::FromStr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RssiSample {
    pub mac: String,
    pub name: String,
    pub rssi: i16,
    pub ts_secs: f64,
    pub dt_ms: Option<f64>,
    pub connected: bool,
}

/// Map RSSI dBm (-100..-35) to (label, percent 0..100).
pub fn rssi_quality(rssi: i16) -> (&'static str, u8) {
    let pct = (((rssi as f64 + 95.0) * (100.0 / 55.0)).clamp(0.0, 100.0)).round() as u8;
    let label = if rssi >= -65 {
        "EXCELLENT"
    } else if rssi >= -75 {
        "GOOD"
    } else if rssi >= -83 {
        "FAIR"
    } else {
        "WEAK"
    };
    (label, pct)
}

/// Stream raw BLE advertisements with BlueZ DuplicateData=true (~50-150ms latency)
/// plus fallback polling of connected BlueZ Device1.RSSI property.
pub async fn stream_ble_rssi(
    mac: Option<String>,
    on_sample: Arc<dyn Fn(RssiSample) + Send + Sync>,
    stop_flag: Arc<AtomicBool>,
) -> Result<()> {
    let target_mac = mac
        .map(|m| m.trim().to_ascii_uppercase())
        .filter(|m| !m.is_empty());
    let target_addr = target_mac
        .as_deref()
        .and_then(|m| Address::from_str(m).ok());

    let session = Session::new().await?;
    let adapter = session.default_adapter().await?;
    let _ = adapter.set_powered(true).await;

    let filter = DiscoveryFilter {
        transport: DiscoveryTransport::Le,
        duplicate_data: true,
        ..Default::default()
    };
    let _ = adapter.set_discovery_filter(filter).await;

    let events = adapter.discover_devices_with_changes().await?;
    futures::pin_mut!(events);
    let t0 = Instant::now();
    let mut last_ts_by_mac: HashMap<String, f64> = HashMap::new();
    let mut last_conn_poll = 0.0f64;

    while !stop_flag.load(Ordering::Relaxed) {
        match tokio::time::timeout(Duration::from_millis(120), events.next()).await {
            Ok(Some(bluer::AdapterEvent::DeviceAdded(addr))) => {
                let addr_str = addr.to_string().to_ascii_uppercase();
                if let Some(ref want) = target_mac {
                    if &addr_str != want {
                        continue;
                    }
                }
                if let Ok(dev) = adapter.device(addr) {
                    if let Ok(Some(rssi)) = dev.rssi().await {
                        if rssi != 0 {
                            let now = t0.elapsed().as_secs_f64();
                            let prev = last_ts_by_mac.insert(addr_str.clone(), now);
                            let dt_ms = prev.map(|p| (now - p) * 1000.0);
                            let name = dev
                                .name()
                                .await
                                .ok()
                                .flatten()
                                .unwrap_or_else(|| addr_str.clone());
                            on_sample(RssiSample {
                                mac: addr_str,
                                name,
                                rssi,
                                ts_secs: now,
                                dt_ms,
                                connected: false,
                            });
                        }
                    }
                }
            }
            Ok(Some(_)) => {}
            Ok(None) => break,
            Err(_) => {
                let now = t0.elapsed().as_secs_f64();
                // Poll known devices for RSSI updates (BlueZ emits PropertyChanged on Device,
                // which AdapterEvent::DeviceAdded may only trigger once when already cached)
                if let Some(addr) = target_addr {
                    let want = target_mac.as_ref().unwrap();
                    let last = last_ts_by_mac.get(want).copied().unwrap_or(0.0);
                    if (now - last) > 0.25 && (now - last_conn_poll) >= 0.25 {
                        last_conn_poll = now;
                        if let Ok(dev) = adapter.device(addr) {
                            if let Ok(Some(rssi)) = dev.rssi().await {
                                if rssi != 0 {
                                    let connected = dev.is_connected().await.unwrap_or(false);
                                    let prev = last_ts_by_mac.insert(want.clone(), now);
                                    let dt_ms = if connected {
                                        None
                                    } else {
                                        prev.map(|p| (now - p) * 1000.0)
                                    };
                                    let name = dev
                                        .name()
                                        .await
                                        .ok()
                                        .flatten()
                                        .unwrap_or_else(|| want.clone());
                                    on_sample(RssiSample {
                                        mac: want.clone(),
                                        name,
                                        rssi,
                                        ts_secs: now,
                                        dt_ms,
                                        connected,
                                    });
                                }
                            }
                        }
                    }
                } else if (now - last_conn_poll) >= 0.4 {
                    last_conn_poll = now;
                    if let Ok(addrs) = adapter.device_addresses().await {
                        for addr in addrs {
                            if let Ok(dev) = adapter.device(addr) {
                                if let Ok(Some(rssi)) = dev.rssi().await {
                                    if rssi != 0 {
                                        let addr_str = addr.to_string().to_ascii_uppercase();
                                        let prev = last_ts_by_mac.insert(addr_str.clone(), now);
                                        let dt_ms = prev.map(|p| (now - p) * 1000.0);
                                        let name = dev
                                            .name()
                                            .await
                                            .ok()
                                            .flatten()
                                            .unwrap_or_else(|| addr_str.clone());
                                        on_sample(RssiSample {
                                            mac: addr_str,
                                            name,
                                            rssi,
                                            ts_secs: now,
                                            dt_ms,
                                            connected: dev.is_connected().await.unwrap_or(false),
                                        });
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_rssi_quality() {
        assert_eq!(rssi_quality(-55).0, "EXCELLENT");
        assert_eq!(rssi_quality(-70).0, "GOOD");
        assert_eq!(rssi_quality(-80).0, "FAIR");
        assert_eq!(rssi_quality(-92).0, "WEAK");
        assert_eq!(rssi_quality(-40).1, 100);
        assert_eq!(rssi_quality(-100).1, 0);
    }
}
