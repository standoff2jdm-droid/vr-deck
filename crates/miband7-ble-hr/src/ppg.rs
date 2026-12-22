//! Goertzel raw PPG heart rate estimator (fallback for Mi Band 7 raw sensor stream 0x0001/0x0002).

use std::collections::VecDeque;
use std::f64::consts::PI;

fn moving_average(values: &[f64], half_w: usize) -> Vec<f64> {
    let n = values.len();
    if n == 0 || half_w == 0 {
        return values.to_vec();
    }
    let mut pref = vec![0.0f64; n + 1];
    for (idx, &val) in values.iter().enumerate() {
        pref[idx + 1] = pref[idx] + val;
    }
    let mut out = vec![0.0f64; n];
    for idx in 0..n {
        let lo = idx.saturating_sub(half_w);
        let hi = (idx + half_w + 1).min(n);
        out[idx] = (pref[hi] - pref[lo]) / (hi - lo) as f64;
    }
    out
}

/// Estimate BPM from Huami raw PPG (type=1), accel (type=0), and ms timestamps (type=7).
pub struct PPGHeartRateEstimator {
    ppg: VecDeque<i32>,
    accel_xyz: VecDeque<(i16, i16, i16)>,
    ts_points: VecDeque<(f64, u64)>,
    total_ppg: u64,
    pub fs: f64,
    fs_initialized: bool,
    last_bpm: f64,
    last_valid_time: f64,
    pending_jump_bpm: f64,
    pending_jump_count: u32,
    pub last_snr: f64,
    pub last_motion: f64,
    pub last_status: &'static str,
}

impl Default for PPGHeartRateEstimator {
    fn default() -> Self {
        Self::new()
    }
}

impl PPGHeartRateEstimator {
    pub const CLIP_ADC: i32 = 2_097_150;
    pub const AGC_STEP_THRESHOLD: i32 = 60_000;
    pub const MIN_BPM: usize = 45;
    pub const MAX_BPM: usize = 185;
    pub const MIN_SNR: f64 = 3.2;
    pub const MOTION_STD_THRESHOLD: f64 = 1200.0;

    pub fn new() -> Self {
        Self {
            ppg: VecDeque::with_capacity(320),
            accel_xyz: VecDeque::with_capacity(320),
            ts_points: VecDeque::with_capacity(24),
            total_ppg: 0,
            fs: 25.0,
            fs_initialized: false,
            last_bpm: 0.0,
            last_valid_time: 0.0,
            pending_jump_bpm: 0.0,
            pending_jump_count: 0,
            last_snr: 0.0,
            last_motion: 0.0,
            last_status: "init",
        }
    }

    pub fn feed_packet(&mut self, data: &[u8]) {
        if data.len() < 2 {
            return;
        }
        match data[0] {
            0x00 if data.len() >= 8 => {
                let mut off = 2;
                while off + 6 <= data.len() {
                    let x = i16::from_le_bytes([data[off], data[off + 1]]);
                    let y = i16::from_le_bytes([data[off + 2], data[off + 3]]);
                    let z = i16::from_le_bytes([data[off + 4], data[off + 5]]);
                    if self.accel_xyz.len() >= 320 {
                        self.accel_xyz.pop_front();
                    }
                    self.accel_xyz.push_back((x, y, z));
                    off += 6;
                }
            }
            0x01 if data.len() >= 6 => {
                let mut off = 2;
                while off + 4 <= data.len() {
                    let val = i32::from_le_bytes([
                        data[off],
                        data[off + 1],
                        data[off + 2],
                        data[off + 3],
                    ]);
                    self.total_ppg += 1;
                    if let Some(&prev) = self.ppg.back() {
                        let prev_ok = prev > 0 && prev < Self::CLIP_ADC;
                        let curr_ok = val > 0 && val < Self::CLIP_ADC;
                        if prev_ok
                            && curr_ok
                            && (val - prev).abs() > Self::AGC_STEP_THRESHOLD
                        {
                            self.ppg.clear();
                        } else if !prev_ok && curr_ok && self.ppg.len() < 60 {
                            self.ppg.clear();
                        }
                    }
                    if self.ppg.len() >= 320 {
                        self.ppg.pop_front();
                    }
                    self.ppg.push_back(val);
                    off += 4;
                }
            }
            0x07 if data.len() >= 11 => {
                let sensor = data[2];
                let ts_ms = u64::from_le_bytes(data[3..11].try_into().unwrap());
                let ts_sec = ts_ms as f64 / 1000.0;
                if sensor == 1 && self.total_ppg > 0 {
                    if let Some(&(prev_t, prev_s)) = self.ts_points.back() {
                        let dt = ts_sec - prev_t;
                        let ds = self.total_ppg.saturating_sub(prev_s);
                        if dt <= 0.0 {
                            return;
                        }
                        if dt > 3.0 || ds == 0 || (ds as f64 / dt) < 18.0 {
                            self.ts_points.clear();
                        }
                    }
                    if self.ts_points.len() >= 24 {
                        self.ts_points.pop_front();
                    }
                    self.ts_points.push_back((ts_sec, self.total_ppg));
                    self.update_sample_rate();
                }
            }
            _ => {}
        }
    }

    fn update_sample_rate(&mut self) {
        if self.ts_points.len() < 6 {
            return;
        }
        let (t0, s0) = self.ts_points[0];
        if self.ts_points.back().unwrap().0 - t0 < 3.0 {
            return;
        }
        let n = self.ts_points.len() as f64;
        let xs: Vec<f64> = self.ts_points.iter().map(|&(t, _)| t - t0).collect();
        let ys: Vec<f64> = self.ts_points.iter().map(|&(_, s)| (s - s0) as f64).collect();
        let mx: f64 = xs.iter().sum::<f64>() / n;
        let my: f64 = ys.iter().sum::<f64>() / n;
        let den: f64 = xs.iter().map(|&x| (x - mx).powi(2)).sum();
        if den <= 1e-9 {
            return;
        }
        let slope: f64 = xs
            .iter()
            .zip(ys.iter())
            .map(|(&x, &y)| (x - mx) * (y - my))
            .sum::<f64>()
            / den;
        if (22.0..=28.0).contains(&slope) {
            self.fs = if !self.fs_initialized {
                slope
            } else {
                0.7 * self.fs + 0.3 * slope
            };
            self.fs_initialized = true;
        }
    }

    fn hold_or_zero(&mut self, now: f64, max_hold_sec: f64) -> u16 {
        if self.last_bpm > 0.0 && (now - self.last_valid_time) <= max_hold_sec {
            return self.last_bpm.round() as u16;
        }
        if (now - self.last_valid_time) > max_hold_sec {
            self.last_bpm = 0.0;
        }
        0
    }

    pub fn estimate(&mut self, now_secs: f64) -> u16 {
        let min_samples = 100usize.max((4.5 * self.fs).round() as usize);
        if self.ppg.len() < min_samples {
            self.last_status = "warmup";
            self.last_snr = 0.0;
            return 0;
        }

        let start = self.ppg.len().saturating_sub(250);
        let win: Vec<i32> = self.ppg.iter().skip(start).copied().collect();
        let bad_total = win.iter().filter(|&&v| v <= 0 || v >= Self::CLIP_ADC).count();
        let recent_start = win.len().saturating_sub(50);
        let recent_bad = win[recent_start..]
            .iter()
            .filter(|&&v| v <= 0 || v >= Self::CLIP_ADC)
            .count();
        if recent_bad > 15 || bad_total > (0.2 * win.len() as f64) as usize {
            self.last_status = "off-wrist";
            self.last_snr = 0.0;
            return self.hold_or_zero(now_secs, 3.0);
        }

        let Some(&first_valid) = win.iter().find(|&&v| v > 0 && v < Self::CLIP_ADC) else {
            self.last_status = "off-wrist";
            return 0;
        };
        let mut prev_valid = first_valid;
        let mut clean = Vec::with_capacity(win.len());
        let mut min_v = f64::INFINITY;
        let mut max_v = f64::NEG_INFINITY;
        for &v in &win {
            if v > 0 && v < Self::CLIP_ADC {
                prev_valid = v;
            }
            let fv = prev_valid as f64;
            min_v = min_v.min(fv);
            max_v = max_v.max(fv);
            clean.push(fv);
        }

        if max_v - min_v < 15.0 {
            self.last_status = "flatline";
            self.last_snr = 0.0;
            return self.hold_or_zero(now_secs, 3.0);
        }

        if self.accel_xyz.len() >= 25 {
            let a_start = self.accel_xyz.len().saturating_sub(75);
            let acc: Vec<(i16, i16, i16)> = self.accel_xyz.iter().skip(a_start).copied().collect();
            let n_acc = acc.len() as f64;
            let mx: f64 = acc.iter().map(|p| p.0 as f64).sum::<f64>() / n_acc;
            let my: f64 = acc.iter().map(|p| p.1 as f64).sum::<f64>() / n_acc;
            let mz: f64 = acc.iter().map(|p| p.2 as f64).sum::<f64>() / n_acc;
            let var_sum: f64 = acc
                .iter()
                .map(|p| {
                    (p.0 as f64 - mx).powi(2)
                        + (p.1 as f64 - my).powi(2)
                        + (p.2 as f64 - mz).powi(2)
                })
                .sum::<f64>()
                / n_acc;
            let acc_rms = var_sum.sqrt();
            self.last_motion = acc_rms;
            if acc_rms > Self::MOTION_STD_THRESHOLD {
                self.last_status = "high-motion";
                return self.hold_or_zero(now_secs, 10.0);
            }
        }

        let hw_base = 6usize.max((0.55 * self.fs).round() as usize);
        let baseline = moving_average(&clean, hw_base);
        let hp: Vec<f64> = clean
            .iter()
            .zip(baseline.iter())
            .map(|(&c, &b)| c - b)
            .collect();
        let n = hp.len();
        let mut bp = Vec::with_capacity(n);
        bp.push(hp[0]);
        for i in 1..n - 1 {
            bp.push(0.25 * hp[i - 1] + 0.5 * hp[i] + 0.25 * hp[i + 1]);
        }
        bp.push(hp[n - 1]);

        let std = (bp.iter().map(|&v| v * v).sum::<f64>() / n as f64).sqrt();
        if std < 1.5 {
            self.last_status = "low-signal";
            self.last_snr = 0.0;
            return self.hold_or_zero(now_secs, 4.0);
        }

        let inv_std = 1.0 / std;
        let denom = (n - 1) as f64;
        let x_win: Vec<f64> = bp
            .iter()
            .enumerate()
            .map(|(i, &v)| (v * inv_std) * (0.5 * (1.0 - (2.0 * PI * i as f64 / denom).cos())))
            .collect();

        let two_pi_over_fs = 2.0 * PI / (60.0 * self.fs);
        let mut powers = Vec::with_capacity(Self::MAX_BPM - Self::MIN_BPM + 1);
        for bpm in Self::MIN_BPM..=Self::MAX_BPM {
            let omega = bpm as f64 * two_pi_over_fs;
            let coeff = 2.0 * omega.cos();
            let mut q1 = 0.0f64;
            let mut q2 = 0.0f64;
            for &sample in &x_win {
                let q0 = coeff * q1 - q2 + sample;
                q2 = q1;
                q1 = q0;
            }
            powers.push((q1 * q1 + q2 * q2 - coeff * q1 * q2).max(0.0));
        }

        let mean_p = powers.iter().sum::<f64>() / powers.len() as f64;
        if mean_p <= 1e-12 {
            self.last_status = "low-signal";
            self.last_snr = 0.0;
            return self.hold_or_zero(now_secs, 4.0);
        }

        let raw_idx = powers
            .iter()
            .enumerate()
            .max_by(|a, b| a.1.total_cmp(b.1))
            .map(|(i, _)| i)
            .unwrap_or(0);
        let mut idx = raw_idx;

        if self.last_bpm > 0.0 && (now_secs - self.last_valid_time) <= 12.0 {
            let w_idx = powers
                .iter()
                .enumerate()
                .map(|(i, &p)| {
                    let bpm_f = (Self::MIN_BPM + i) as f64;
                    let w = 0.45 + 0.55 * (-0.5 * ((bpm_f - self.last_bpm) / 16.0).powi(2)).exp();
                    (i, p * w)
                })
                .max_by(|a, b| a.1.total_cmp(&b.1))
                .map(|(i, _)| i)
                .unwrap_or(raw_idx);
            if w_idx != raw_idx
                && powers[raw_idx] <= 2.2 * powers[w_idx]
                && (powers[w_idx] / mean_p) >= 2.8
            {
                idx = w_idx;
            }
        }

        let cand_bpm = Self::MIN_BPM + idx;
        if cand_bpm >= 100 {
            let sub = (cand_bpm as f64 / 2.0).round() as isize;
            let best_sub = (0..powers.len())
                .filter(|&i| ((Self::MIN_BPM + i) as isize - sub).abs() <= 3)
                .max_by(|&a, &b| powers[a].total_cmp(&powers[b]));
            if let Some(s_idx) = best_sub {
                if powers[s_idx] >= 0.55 * powers[idx] && (powers[s_idx] / mean_p) >= 3.0 {
                    idx = s_idx;
                }
            }
        }

        let snr = powers[idx] / mean_p;
        self.last_snr = snr;
        if snr < Self::MIN_SNR {
            self.last_status = "low-snr";
            return self.hold_or_zero(now_secs, 6.0);
        }

        let mut bpm_est = (Self::MIN_BPM + idx) as f64;
        if idx > 0 && idx + 1 < powers.len() {
            let (y0, y1, y2) = (powers[idx - 1], powers[idx], powers[idx + 1]);
            let denom_p = y0 - 2.0 * y1 + y2;
            if denom_p < -1e-12 {
                bpm_est += (0.5 * (y0 - y2) / denom_p).clamp(-0.5, 0.5);
            }
        }

        if self.last_bpm > 0.0 && (now_secs - self.last_valid_time) <= 12.0 {
            if (bpm_est - self.last_bpm).abs() <= 20.0 {
                self.last_bpm = 0.65 * self.last_bpm + 0.35 * bpm_est;
                self.pending_jump_count = 0;
            } else if self.pending_jump_count >= 1
                && (bpm_est - self.pending_jump_bpm).abs() <= 8.0
            {
                self.last_bpm = 0.5 * self.last_bpm + 0.5 * bpm_est;
                self.pending_jump_count = 0;
            } else {
                self.pending_jump_bpm = bpm_est;
                self.pending_jump_count = 1;
                self.last_status = "confirm-jump";
                self.last_valid_time = now_secs;
                return self.last_bpm.round() as u16;
            }
        } else {
            self.last_bpm = bpm_est;
            self.pending_jump_count = 0;
        }

        self.last_valid_time = now_secs;
        self.last_status = "ok";
        self.last_bpm.round() as u16
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_ppg_synthetic_75_bpm() {
        let mut est = PPGHeartRateEstimator::new();
        let fs = 25.0;
        let target_hz = 75.0 / 60.0;
        for i in 0..260 {
            let t = i as f64 / fs;
            let val = (100_000.0 + 4000.0 * (2.0 * PI * target_hz * t).sin()) as i32;
            let mut pkt = vec![0x01, 0x00];
            pkt.extend_from_slice(&val.to_le_bytes());
            est.feed_packet(&pkt);
        }
        let bpm = est.estimate(10.0);
        assert!((73..=77).contains(&bpm), "Expected ~75 BPM, got {bpm}");
        assert_eq!(est.last_status, "ok");
    }
}
