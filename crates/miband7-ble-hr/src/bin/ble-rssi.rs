//! Standalone CLI for real-time BLE RSSI monitoring (`ble-rssi`).

use clap::Parser;
use miband7_ble_hr::{load_miband7_config, rssi_quality, stream_ble_rssi, RssiSample};
use std::collections::{HashMap, VecDeque};
use std::io::{IsTerminal, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

#[derive(Parser, Debug)]
#[command(
    name = "ble-rssi",
    about = "Real-time low-latency BLE signal strength (RSSI dBm) monitor"
)]
struct Args {
    /// Target Bluetooth MAC (defaults to saved Mi Band 7 or --all)
    mac: Option<String>,
    /// Show live radar of all nearby BLE devices
    #[arg(long)]
    all: bool,
    /// Emit newline-delimited JSON samples
    #[arg(long)]
    json: bool,
}

fn render_bar(rssi: i16, width: usize, is_tty: bool) -> String {
    let (label, pct) = rssi_quality(rssi);
    let filled = ((width as f64 * pct as f64) / 100.0).round() as usize;
    let filled = filled.min(width);
    let bar = format!("{}{}", "█".repeat(filled), "░".repeat(width - filled));
    if !is_tty {
        return format!("[{bar}] {rssi:>4} dBm ({pct:>3}% {label})");
    }
    let color = if rssi >= -65 {
        "\x1b[92m"
    } else if rssi >= -78 {
        "\x1b[93m"
    } else {
        "\x1b[91m"
    };
    format!("{color}[{bar}] {rssi:>4} dBm ({pct:>3}% {label})\x1b[0m")
}

#[tokio::main]
async fn main() {
    let args = Args::parse();
    let mut mac = args
        .mac
        .map(|m| m.trim().to_ascii_uppercase())
        .filter(|m| !m.is_empty());
    let mut show_all = args.all;
    if mac.is_none() && !show_all {
        if let Ok((Some(saved), _)) = load_miband7_config(None, None) {
            mac = Some(saved);
        } else {
            show_all = true;
        }
    }

    let stop_flag = Arc::new(AtomicBool::new(false));
    let stop_c = stop_flag.clone();
    tokio::spawn(async move {
        let _ = tokio::signal::ctrl_c().await;
        stop_c.store(true, Ordering::Relaxed);
    });

    let is_tty = std::io::stdout().is_terminal();
    if !args.json {
        let target_lbl = if show_all {
            "ALL BLE devices".to_string()
        } else {
            mac.clone().unwrap_or_else(|| "auto".to_string())
        };
        println!("[ble-rssi] real-time monitor ({target_lbl}) — Ctrl+C to stop");
    }

    let history = Arc::new(Mutex::new(VecDeque::<i16>::with_capacity(60)));
    let pkt_times = Arc::new(Mutex::new(VecDeque::<f64>::with_capacity(40)));
    let devices = Arc::new(Mutex::new(HashMap::<String, RssiSample>::new()));
    let as_json = args.json;

    let on_sample = Arc::new(move |s: RssiSample| {
        if as_json {
            println!(
                "{}",
                serde_json::json!({
                    "mac": s.mac,
                    "name": s.name,
                    "rssi": s.rssi,
                    "dt_ms": s.dt_ms.map(|v| (v * 10.0).round() / 10.0),
                    "connected": s.connected,
                    "ts": chrono::Utc::now().timestamp_millis() as f64 / 1000.0,
                })
            );
            return;
        }

        if show_all {
            let mut map = devices.lock().unwrap();
            map.insert(s.mac.clone(), s.clone());
            let now = s.ts_secs;
            let mut rows: Vec<RssiSample> = map
                .values()
                .filter(|d| (now - d.ts_secs) < 10.0)
                .cloned()
                .collect();
            rows.sort_by(|a, b| b.rssi.cmp(&a.rssi));
            if is_tty {
                let mut out = std::io::stdout().lock();
                let _ = write!(
                    out,
                    "\x1b[2J\x1b[HReal-time BLE RSSI Radar ({} active, Ctrl+C to quit)\n{}\n",
                    rows.len(),
                    "-".repeat(78)
                );
                for d in rows.iter().take(15) {
                    let dt_s = if let Some(ms) = d.dt_ms {
                        format!("{ms:>5.0}ms")
                    } else if d.connected {
                        "   conn".to_string()
                    } else {
                        "     --".to_string()
                    };
                    let name_trunc: String = d.name.chars().take(20).collect();
                    let _ = writeln!(
                        out,
                        "{}  {:<20}  {}  dt={}",
                        d.mac,
                        name_trunc,
                        render_bar(d.rssi, 18, true),
                        dt_s
                    );
                }
                let _ = out.flush();
            } else {
                let dt_s = s
                    .dt_ms
                    .map(|ms| format!("{ms:.0}ms"))
                    .unwrap_or_else(|| "--".to_string());
                println!("{} ({})  {} dBm  dt={}", s.mac, s.name, s.rssi, dt_s);
            }
            return;
        }

        let mut h = history.lock().unwrap();
        if h.len() >= 60 {
            h.pop_front();
        }
        h.push_back(s.rssi);
        let mut pt = pkt_times.lock().unwrap();
        if pt.len() >= 40 {
            pt.pop_front();
        }
        pt.push_back(s.ts_secs);

        let min_v = *h.iter().min().unwrap_or(&s.rssi);
        let max_v = *h.iter().max().unwrap_or(&s.rssi);
        let avg = h.iter().map(|&v| v as f64).sum::<f64>() / h.len().max(1) as f64;
        let rate = if pt.len() >= 2 {
            (pt.len() - 1) as f64 / (pt.back().unwrap() - pt.front().unwrap()).max(0.05)
        } else {
            0.0
        };
        let dt_str = if let Some(ms) = s.dt_ms {
            format!("{ms:>4.0}ms")
        } else if s.connected {
            "conn".to_string()
        } else {
            "  --".to_string()
        };
        let line = format!(
            "{}  min:{:>4} avg:{:>5.1} max:{:>4}  dt:{}  {:>4.1} pkt/s  ({})",
            render_bar(s.rssi, 24, is_tty),
            min_v,
            avg,
            max_v,
            dt_str,
            rate,
            s.name
        );
        if is_tty {
            print!("\r\x1b[K{line}");
            let _ = std::io::stdout().flush();
        } else {
            let ts_str = chrono::Local::now().format("%H:%M:%S%.3f");
            println!("[{ts_str}] {line}");
        }
    });

    if let Err(e) = stream_ble_rssi(if show_all { None } else { mac }, on_sample, stop_flag).await {
        eprintln!("[ble-rssi] error: {e}");
    }
    if is_tty && !as_json {
        println!();
    }
}
