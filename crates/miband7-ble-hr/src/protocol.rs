//! Huami 2021 / Zepp OS chunked BLE transport framing, GATT UUIDs, and standard 0x2A37 HR parser.

use crate::crypto::{aes_ecb_decrypt, aes_ecb_encrypt};
use anyhow::{bail, Result};
use std::collections::HashMap;
use uuid::Uuid;

pub const UUID_MIBAND_SERVICE_STR: &str = "0000fee0-0000-1000-8000-00805f9b34fb";
pub const UUID_RAW_SENSOR_CTRL_STR: &str = "00000001-0000-3512-2118-0009af100700";
pub const UUID_RAW_SENSOR_DATA_STR: &str = "00000002-0000-3512-2118-0009af100700";
pub const UUID_CHUNKED_WRITE_STR: &str = "00000016-0000-3512-2118-0009af100700";
pub const UUID_CHUNKED_READ_STR: &str = "00000017-0000-3512-2118-0009af100700";
pub const UUID_HR_SERVICE_STR: &str = "0000180d-0000-1000-8000-00805f9b34fb";
pub const UUID_HR_MEASURE_STR: &str = "00002a37-0000-1000-8000-00805f9b34fb";
pub const UUID_HR_CONTROL_STR: &str = "00002a39-0000-1000-8000-00805f9b34fb";

pub fn uuid_miband_service() -> Uuid {
    Uuid::parse_str(UUID_MIBAND_SERVICE_STR).unwrap()
}
pub fn uuid_raw_sensor_ctrl() -> Uuid {
    Uuid::parse_str(UUID_RAW_SENSOR_CTRL_STR).unwrap()
}
pub fn uuid_raw_sensor_data() -> Uuid {
    Uuid::parse_str(UUID_RAW_SENSOR_DATA_STR).unwrap()
}
pub fn uuid_chunked_write() -> Uuid {
    Uuid::parse_str(UUID_CHUNKED_WRITE_STR).unwrap()
}
pub fn uuid_chunked_read() -> Uuid {
    Uuid::parse_str(UUID_CHUNKED_READ_STR).unwrap()
}
pub fn uuid_hr_service() -> Uuid {
    Uuid::parse_str(UUID_HR_SERVICE_STR).unwrap()
}
pub fn uuid_hr_measure() -> Uuid {
    Uuid::parse_str(UUID_HR_MEASURE_STR).unwrap()
}
pub fn uuid_hr_control() -> Uuid {
    Uuid::parse_str(UUID_HR_CONTROL_STR).unwrap()
}

pub const EP_SERVICES: u16 = 0x0000;
pub const EP_CONFIG: u16 = 0x000A;
pub const EP_HEARTRATE: u16 = 0x001D;
pub const EP_AUTH: u16 = 0x0082;

/// Encode Zepp OS / Huami 2021 chunked BLE frames.
#[derive(Debug, Clone)]
pub struct Huami2021Encoder {
    pub mtu: usize,
    pub write_handle: u8,
    pub encrypted_seq: u32,
    pub session_key: Option<[u8; 16]>,
}

impl Default for Huami2021Encoder {
    fn default() -> Self {
        Self::new(23)
    }
}

impl Huami2021Encoder {
    pub fn new(mtu: usize) -> Self {
        Self {
            mtu,
            write_handle: 0,
            encrypted_seq: 0,
            session_key: None,
        }
    }

    pub fn set_encryption(&mut self, seq: u32, session_key: [u8; 16]) {
        self.encrypted_seq = seq;
        self.session_key = Some(session_key);
    }

    pub fn reset(&mut self) {
        self.write_handle = 0;
        self.encrypted_seq = 0;
        self.session_key = None;
    }

    pub fn encode_chunks(
        &mut self,
        endpoint: u16,
        data: &[u8],
        encrypt: bool,
    ) -> Result<Vec<Vec<u8>>> {
        if encrypt && self.session_key.is_none() {
            bail!("Cannot encrypt chunked payload before session key exchange");
        }

        self.write_handle = self.write_handle.wrapping_add(1);
        let handle = self.write_handle;
        let plain_len = data.len() as u32;

        let payload: Vec<u8> = if encrypt {
            let sess_key = self.session_key.unwrap();
            let mut msg_key = [0u8; 16];
            for i in 0..16 {
                msg_key[i] = sess_key[i] ^ handle;
            }
            let mut buf = Vec::with_capacity(data.len() + 24);
            buf.extend_from_slice(data);
            buf.extend_from_slice(&self.encrypted_seq.to_le_bytes());
            self.encrypted_seq = self.encrypted_seq.wrapping_add(1);
            let crc = crc32fast::hash(&buf);
            buf.extend_from_slice(&crc.to_le_bytes());
            let rem = buf.len() % 16;
            if rem != 0 {
                buf.resize(buf.len() + (16 - rem), 0u8);
            }
            aes_ecb_encrypt(&buf, &msg_key)
        } else {
            data.to_vec()
        };

        let mut chunks = Vec::new();
        let mut offset = 0usize;
        let mut count = 0u8;
        let mut header_size = 11usize;
        let max_write = self.mtu.saturating_sub(3).max(20);

        while offset < payload.len() {
            let max_chunk_data = max_write.saturating_sub(header_size).max(1);
            let end = (offset + max_chunk_data).min(payload.len());
            let part = &payload[offset..end];
            offset = end;

            let mut flags = if encrypt { 0x08u8 } else { 0x00u8 };
            if count == 0 {
                flags |= 0x01;
            }
            if offset >= payload.len() {
                flags |= 0x06;
            }

            let mut frame = Vec::with_capacity(header_size + part.len());
            frame.push(0x03);
            frame.push(flags);
            frame.push(0x00);
            frame.push(handle);
            frame.push(count);
            if count == 0 {
                frame.extend_from_slice(&plain_len.to_le_bytes());
                frame.extend_from_slice(&endpoint.to_le_bytes());
            }
            frame.extend_from_slice(part);
            chunks.push(frame);
            header_size = 5;
            count = count.wrapping_add(1);
        }

        Ok(chunks)
    }
}

/// Reassemble and optionally decrypt incoming Huami 2021 chunked notifications.
#[derive(Debug, Default)]
pub struct Huami2021Decoder {
    pub session_key: Option<[u8; 16]>,
    pub current_handle: Option<u8>,
    pub current_type: u16,
    pub current_len: usize,
    pub buf: Vec<u8>,
    pub last_handle: u8,
    pub last_count: u8,
}

impl Huami2021Decoder {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn set_session_key(&mut self, session_key: Option<[u8; 16]>) {
        self.session_key = session_key;
    }

    pub fn reset(&mut self) {
        self.current_handle = None;
        self.current_type = 0;
        self.current_len = 0;
        self.buf.clear();
    }

    /// Feed a raw BLE notification frame. Returns `(needs_ack, Option<(endpoint, payload)>)`.
    pub fn feed(&mut self, data: &[u8]) -> (bool, Option<(u16, Vec<u8>)>) {
        if data.len() < 5 || data[0] != 0x03 {
            return (false, None);
        }

        let flags = data[1];
        let encrypted = (flags & 0x08) != 0;
        let first_chunk = (flags & 0x01) != 0;
        let last_chunk = (flags & 0x02) != 0;
        let needs_ack = (flags & 0x04) != 0;

        let handle = data[3];
        let count = data[4];
        if let Some(cur) = self.current_handle {
            if cur != handle {
                self.reset();
            }
        }

        self.last_handle = handle;
        self.last_count = count;
        let mut idx = 5usize;

        if first_chunk {
            if data.len() < 11 {
                self.reset();
                return (needs_ack, None);
            }
            self.current_len =
                u32::from_le_bytes(data[5..9].try_into().unwrap()) as usize;
            self.current_type = u16::from_le_bytes(data[9..11].try_into().unwrap());
            self.current_handle = Some(handle);
            self.buf.clear();
            idx = 11;
        }

        self.buf.extend_from_slice(&data[idx..]);
        if !last_chunk {
            return (needs_ack, None);
        }

        let mut raw = std::mem::take(&mut self.buf);
        let endpoint = self.current_type;
        let plain_len = self.current_len;
        self.reset();

        if encrypted {
            let Some(sess_key) = self.session_key else {
                return (needs_ack, None);
            };
            let mut msg_key = [0u8; 16];
            for i in 0..16 {
                msg_key[i] = sess_key[i] ^ handle;
            }
            let dec = aes_ecb_decrypt(&raw, &msg_key);
            raw = dec[..plain_len.min(dec.len())].to_vec();
        }

        (needs_ack, Some((endpoint, raw)))
    }
}

/// Parse Bluetooth SIG 0x2A37 Heart Rate Measurement payload into BPM (0 if invalid).
pub fn parse_hr_measurement(data: &[u8]) -> u16 {
    if data.len() < 2 {
        return 0;
    }
    let flags = data[0];
    let bpm = if (flags & 0x01) != 0 {
        if data.len() < 3 {
            return 0;
        }
        u16::from_le_bytes([data[1], data[2]])
    } else {
        data[1] as u16
    };
    if bpm > 0 && bpm <= 255 {
        bpm
    } else {
        0
    }
}

/// Parse endpoint 0x0000 CMD_RET_LIST (0x04) into `{endpoint: encrypted}`.
pub fn parse_services_list(payload: &[u8]) -> HashMap<u16, bool> {
    let mut services = HashMap::new();
    if payload.len() < 3 || payload[0] != 0x04 {
        return services;
    }
    let num = u16::from_le_bytes([payload[1], payload[2]]) as usize;
    let mut pos = 3usize;
    for _ in 0..num {
        if pos + 3 > payload.len() {
            break;
        }
        let ep = u16::from_le_bytes([payload[pos], payload[pos + 1]]);
        let enc = payload[pos + 2] == 0x01;
        services.insert(ep, enc);
        pos += 3;
    }
    services
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_chunked_roundtrip_plain_and_encrypted() {
        let mut enc = Huami2021Encoder::new(23);
        let mut dec = Huami2021Decoder::new();

        // Plaintext multi-chunk
        let payload: Vec<u8> = (0..52u8).collect();
        let chunks = enc.encode_chunks(EP_AUTH, &payload, false).unwrap();
        assert!(chunks.len() > 2);
        let mut result = None;
        for ch in chunks {
            let (_ack, decoded) = dec.feed(&ch);
            if decoded.is_some() {
                result = decoded;
            }
        }
        let (ep, out) = result.unwrap();
        assert_eq!(ep, EP_AUTH);
        assert_eq!(out, payload);

        // Encrypted multi-chunk
        let key = [0x42u8; 16];
        enc.set_encryption(7, key);
        dec.set_session_key(Some(key));
        let chunks = enc.encode_chunks(EP_HEARTRATE, b"\x04\x01", true).unwrap();
        let mut result = None;
        for ch in chunks {
            let (_ack, decoded) = dec.feed(&ch);
            if decoded.is_some() {
                result = decoded;
            }
        }
        let (ep, out) = result.unwrap();
        assert_eq!(ep, EP_HEARTRATE);
        assert_eq!(out, b"\x04\x01");
    }

    #[test]
    fn test_parse_hr_measurement() {
        assert_eq!(parse_hr_measurement(&[0x00, 76]), 76);
        assert_eq!(parse_hr_measurement(&[0x01, 142, 0]), 142);
        assert_eq!(parse_hr_measurement(&[0x00, 0]), 0);
        assert_eq!(parse_hr_measurement(&[0x01, 40]), 0);
    }

    #[test]
    fn test_parse_services_list() {
        let payload = [0x04, 0x02, 0x00, 0x1D, 0x00, 0x01, 0x82, 0x00, 0x00];
        let svcs = parse_services_list(&payload);
        assert_eq!(svcs.get(&EP_HEARTRATE), Some(&true));
        assert_eq!(svcs.get(&EP_AUTH), Some(&false));
    }
}
