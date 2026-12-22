//! NIST B-163 (sect163r2) ECDH matching tiny-ECDH-c / Gadgetbridge ECDH_B163,
//! AES-128-ECB helpers, and Huami/Xiaomi auth key parsing & persistence.

use aes::cipher::{BlockDecrypt, BlockEncrypt, KeyInit};
use aes::Aes128;
use anyhow::{bail, Context, Result};
use rand::RngCore;
use std::collections::HashMap;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

/// 192-bit little-endian bitvector representing an element of GF(2^163) (or intermediate up to 192 bits).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
struct U192([u64; 3]);

// NIST B-163 (sect163r2) parameters matching Gadgetbridge ECDH_B163 / tiny-ECDH-c
// _POLY = (1 << 163) | (1 << 7) | (1 << 6) | (1 << 3) | 1
const POLY: U192 = U192([0x0000_0000_0000_00C9, 0x0000_0000_0000_0000, 1u64 << 35]);

// _COEFF_B = 0x000000020A601907B8C953CA1481EB10512F78744A3205FD
const COEFF_B: U192 = U192([0x512F_7874_4A32_05FD, 0xB8C9_53CA_1481_EB10, 0x0000_0002_0A60_1907]);

// _BASE_X = 0x00000003F0EBA16286A2D57EA0991168D4994637E8343E36
const BASE_X: U192 = U192([0xD499_4637_E834_3E36, 0x86A2_D57E_A099_1168, 0x0000_0003_F0EB_A162]);

// _BASE_Y = 0x00000000D51FBC6C71A0094FA2CDD545B11C5C0C797324F1
const BASE_Y: U192 = U192([0xB11C_5C0C_7973_24F1, 0x71A0_094F_A2CD_D545, 0x0000_0000_D51F_BC6C]);

// _ORDER = 0x000000040000000000000000000292FE77E70C12A4234C33
// bit_length = 163, so _ORDER_MASK = (1 << 162) - 1
const ORDER_MASK: U192 = U192([u64::MAX, u64::MAX, (1u64 << 34) - 1]);

impl U192 {
    const ZERO: Self = U192([0, 0, 0]);
    const ONE: Self = U192([1, 0, 0]);

    #[inline]
    fn is_zero(self) -> bool {
        self.0[0] == 0 && self.0[1] == 0 && self.0[2] == 0
    }

    #[inline]
    fn is_one(self) -> bool {
        self.0[0] == 1 && self.0[1] == 0 && self.0[2] == 0
    }

    #[inline]
    fn bit(self, idx: usize) -> bool {
        if idx >= 192 {
            return false;
        }
        ((self.0[idx / 64] >> (idx % 64)) & 1) != 0
    }

    #[inline]
    fn bit_length(self) -> usize {
        if self.0[2] != 0 {
            128 + (64 - self.0[2].leading_zeros() as usize)
        } else if self.0[1] != 0 {
            64 + (64 - self.0[1].leading_zeros() as usize)
        } else {
            64 - self.0[0].leading_zeros() as usize
        }
    }

    #[inline]
    fn xor(self, rhs: Self) -> Self {
        U192([self.0[0] ^ rhs.0[0], self.0[1] ^ rhs.0[1], self.0[2] ^ rhs.0[2]])
    }

    #[inline]
    fn and(self, rhs: Self) -> Self {
        U192([self.0[0] & rhs.0[0], self.0[1] & rhs.0[1], self.0[2] & rhs.0[2]])
    }

    #[inline]
    fn shl1(self) -> Self {
        U192([
            self.0[0] << 1,
            (self.0[1] << 1) | (self.0[0] >> 63),
            (self.0[2] << 1) | (self.0[1] >> 63),
        ])
    }

    #[inline]
    fn shl(self, shift: usize) -> Self {
        if shift == 0 {
            return self;
        }
        if shift >= 192 {
            return Self::ZERO;
        }
        let word_shift = shift / 64;
        let bit_shift = shift % 64;
        let mut out = [0u64; 3];
        for i in word_shift..3 {
            let src = i - word_shift;
            out[i] = self.0[src] << bit_shift;
            if bit_shift != 0 && src > 0 {
                out[i] |= self.0[src - 1] >> (64 - bit_shift);
            }
        }
        U192(out)
    }

    fn from_le_bytes_24(b: &[u8]) -> Self {
        debug_assert_eq!(b.len(), 24);
        let w0 = u64::from_le_bytes(b[0..8].try_into().unwrap());
        let w1 = u64::from_le_bytes(b[8..16].try_into().unwrap());
        let w2 = u64::from_le_bytes(b[16..24].try_into().unwrap());
        U192([w0, w1, w2])
    }

    fn to_le_bytes_24(self) -> [u8; 24] {
        let mut out = [0u8; 24];
        out[0..8].copy_from_slice(&self.0[0].to_le_bytes());
        out[8..16].copy_from_slice(&self.0[1].to_le_bytes());
        out[16..24].copy_from_slice(&self.0[2].to_le_bytes());
        out
    }
}

#[inline]
fn gf_mul(x: U192, y: U192) -> U192 {
    let mut z = if y.bit(0) { x } else { U192::ZERO };
    let mut tmp = x;
    for i in 1..163 {
        tmp = tmp.shl1();
        if tmp.bit(163) {
            tmp = tmp.xor(POLY);
        }
        if y.bit(i) {
            z = z.xor(tmp);
        }
    }
    z
}

fn gf_inv(x: U192) -> U192 {
    if x.is_zero() {
        return U192::ZERO;
    }
    let mut u = x;
    let mut v = POLY;
    let mut g = U192::ZERO;
    let mut z = U192::ONE;
    while !u.is_one() {
        let u_len = u.bit_length();
        let v_len = v.bit_length();
        let shift = if u_len < v_len {
            std::mem::swap(&mut u, &mut v);
            std::mem::swap(&mut g, &mut z);
            v_len - u_len
        } else {
            u_len - v_len
        };
        u = u.xor(v.shl(shift));
        z = z.xor(g.shl(shift));
    }
    z
}

fn pt_double(x: U192, y: U192) -> (U192, U192) {
    if x.is_zero() {
        return (U192::ZERO, U192::ZERO);
    }
    let lam = gf_mul(gf_inv(x), y).xor(x);
    let mut y2 = gf_mul(x, x);
    let x2 = gf_mul(lam, lam).xor(lam).xor(U192::ONE);
    y2 = y2.xor(gf_mul(lam.xor(U192::ONE), x2));
    (x2, y2)
}

fn pt_add(x1: U192, y1: U192, x2: U192, y2: U192) -> (U192, U192) {
    if x2.is_zero() && y2.is_zero() {
        return (x1, y1);
    }
    if x1.is_zero() && y1.is_zero() {
        return (x2, y2);
    }
    if x1 == x2 {
        return if y1 == y2 {
            pt_double(x1, y1)
        } else {
            (U192::ZERO, U192::ZERO)
        };
    }
    let a = y1.xor(y2);
    let b = x1.xor(x2);
    let c = gf_mul(gf_inv(b), a);
    let d = gf_mul(c, c).xor(c).xor(b).xor(U192::ONE);
    let y_out = y1.xor(gf_mul(x1.xor(d), c)).xor(d);
    (d, y_out)
}

fn pt_mul(x: U192, y: U192, exp: U192) -> (U192, U192) {
    let mut tx = U192::ZERO;
    let mut ty = U192::ZERO;
    let bits = exp.bit_length();
    for i in (0..bits).rev() {
        (tx, ty) = pt_double(tx, ty);
        if exp.bit(i) {
            (tx, ty) = pt_add(tx, ty, x, y);
        }
    }
    (tx, ty)
}

fn on_curve(x: U192, y: U192) -> bool {
    if x.is_zero() && y.is_zero() {
        return false;
    }
    let x2 = gf_mul(x, x);
    let lhs = x2.xor(gf_mul(x2, x)).xor(COEFF_B).xor(gf_mul(y, y));
    let rhs = gf_mul(x, y);
    lhs == rhs
}

/// Derive a 48-byte public key from a 24-byte private scalar on NIST B-163.
pub fn ecdh_public_from_private(priv_key: &[u8; 24]) -> [u8; 48] {
    let exp = U192::from_le_bytes_24(priv_key).and(ORDER_MASK);
    let (px, py) = pt_mul(BASE_X, BASE_Y, exp);
    let mut pub_bytes = [0u8; 48];
    pub_bytes[0..24].copy_from_slice(&px.to_le_bytes_24());
    pub_bytes[24..48].copy_from_slice(&py.to_le_bytes_24());
    pub_bytes
}

/// Return (private_24b, public_48b) for NIST B-163.
pub fn ecdh_generate_keypair() -> ([u8; 24], [u8; 48]) {
    let mut rng = rand::thread_rng();
    loop {
        let mut priv_bytes = [0u8; 24];
        rng.fill_bytes(&mut priv_bytes);
        let exp = U192::from_le_bytes_24(&priv_bytes).and(ORDER_MASK);
        if exp.bit_length() >= 82 {
            let pub_bytes = ecdh_public_from_private(&priv_bytes);
            return (priv_bytes, pub_bytes);
        }
    }
}

/// Compute 48-byte shared ECDH point from local 24B priv and remote 48B pub.
pub fn ecdh_shared_secret(priv_key: &[u8; 24], remote_pub: &[u8]) -> Result<[u8; 48]> {
    if remote_pub.len() != 48 {
        bail!(
            "Expected 48-byte remote ECDH public key, got {}",
            remote_pub.len()
        );
    }
    let rx = U192::from_le_bytes_24(&remote_pub[0..24]);
    let ry = U192::from_le_bytes_24(&remote_pub[24..48]);
    if !on_curve(rx, ry) {
        bail!("Remote ECDH public key is not on NIST B-163");
    }
    let exp = U192::from_le_bytes_24(priv_key).and(ORDER_MASK);
    let (sx, _) = pt_mul(rx, ry, exp);
    let mut out = [0u8; 48];
    out[0..24].copy_from_slice(&sx.to_le_bytes_24());
    Ok(out)
}

/// AES-128-ECB encryption (input length must be a multiple of 16 bytes; trailing partial blocks are zero-padded if any).
pub fn aes_ecb_encrypt(data: &[u8], key: &[u8; 16]) -> Vec<u8> {
    let cipher = Aes128::new_from_slice(key).expect("16-byte AES key");
    let padded_len = if data.is_empty() {
        0
    } else {
        data.len().div_ceil(16) * 16
    };
    let mut out = vec![0u8; padded_len];
    out[..data.len()].copy_from_slice(data);
    for chunk in out.chunks_exact_mut(16) {
        let block = aes::Block::from_mut_slice(chunk);
        cipher.encrypt_block(block);
    }
    out
}

/// AES-128-ECB decryption (processes full 16-byte blocks).
pub fn aes_ecb_decrypt(data: &[u8], key: &[u8; 16]) -> Vec<u8> {
    let cipher = Aes128::new_from_slice(key).expect("16-byte AES key");
    let full_len = (data.len() / 16) * 16;
    let mut out = data[..full_len].to_vec();
    for chunk in out.chunks_exact_mut(16) {
        let block = aes::Block::from_mut_slice(chunk);
        cipher.decrypt_block(block);
    }
    out
}

/// Normalize a 32-hex-char Huami/Xiaomi auth key into 16 bytes.
pub fn parse_auth_key(raw: &str) -> Result<[u8; 16]> {
    let mut cleaned = raw.trim().to_ascii_lowercase();
    if let Some(stripped) = cleaned.strip_prefix("0x") {
        cleaned = stripped.to_string();
    }
    cleaned.retain(|c| c != ':' && c != '-' && c != ' ');
    let bytes = hex::decode(&cleaned).context("Invalid hex in Auth Key")?;
    if bytes.len() != 16 {
        bail!(
            "Auth key must be 16 bytes (32 hex chars), got {} bytes",
            bytes.len()
        );
    }
    let mut key = [0u8; 16];
    key.copy_from_slice(&bytes);
    Ok(key)
}

pub fn miband7_config_dir() -> PathBuf {
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            let home = std::env::var_os("HOME")
                .map(PathBuf::from)
                .unwrap_or_else(|| PathBuf::from("/tmp"));
            home.join(".config")
        });
    base.join("miband7-ble-hr")
}

pub fn miband7_config_file() -> PathBuf {
    miband7_config_dir().join("config.json")
}

pub fn legacy_miband7_file() -> PathBuf {
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            let home = std::env::var_os("HOME")
                .map(PathBuf::from)
                .unwrap_or_else(|| PathBuf::from("/tmp"));
            home.join(".config")
        });
    base.join("hr-osc").join("miband7.json")
}

/// Load (mac, auth_key_bytes) from args -> env -> config.json (with legacy fallback).
pub fn load_miband7_config(
    mac_arg: Option<&str>,
    auth_arg: Option<&str>,
) -> Result<(Option<String>, [u8; 16])> {
    let mut cfg: HashMap<String, String> = HashMap::new();
    for cand in [miband7_config_file(), legacy_miband7_file()] {
        if cand.is_file() {
            if let Ok(text) = fs::read_to_string(&cand) {
                if let Ok(serde_json::Value::Object(map)) = serde_json::from_str(&text) {
                    for (k, v) in map {
                        if let Some(s) = v.as_str() {
                            cfg.insert(k, s.to_string());
                        }
                    }
                    break;
                }
            }
        }
    }

    let mac_raw = mac_arg
        .filter(|s| !s.trim().is_empty())
        .map(|s| s.to_string())
        .or_else(|| std::env::var("MIBAND7_MAC").ok().filter(|s| !s.trim().is_empty()))
        .or_else(|| cfg.get("mac").cloned())
        .unwrap_or_default();
    let mac_trimmed = mac_raw.trim().to_ascii_uppercase();
    let mac = if mac_trimmed.is_empty() {
        None
    } else {
        Some(mac_trimmed)
    };

    let mut auth_raw = auth_arg
        .filter(|s| !s.trim().is_empty())
        .map(|s| s.to_string())
        .or_else(|| {
            std::env::var("MIBAND7_AUTH_KEY")
                .ok()
                .filter(|s| !s.trim().is_empty())
        })
        .or_else(|| cfg.get("auth_key").cloned())
        .unwrap_or_default();

    if auth_raw.trim().is_empty() {
        let legacy_txt = miband7_config_dir().join("auth_key.txt");
        if legacy_txt.is_file() {
            if let Ok(txt) = fs::read_to_string(&legacy_txt) {
                auth_raw = txt.trim().to_string();
            }
        }
    }
    if auth_raw.trim().is_empty() {
        bail!(
            "Missing Mi Band 7 Auth Key. Pass --auth-key or save {}",
            miband7_config_file().display()
        );
    }
    Ok((mac, parse_auth_key(&auth_raw)?))
}

/// Persist Mi Band 7 MAC & normalized Auth Key into a JSON file with 0600 permissions.
pub fn save_miband7_config_to(
    target: &Path,
    auth_key_hex: &str,
    mac: Option<&str>,
) -> Result<PathBuf> {
    let key_hex = hex::encode(parse_auth_key(auth_key_hex)?);
    if let Some(parent) = target.parent() {
        fs::create_dir_all(parent)?;
        let _ = fs::set_permissions(parent, fs::Permissions::from_mode(0o700));
    }
    let payload = serde_json::json!({
        "mac": mac.map(|m| m.trim().to_ascii_uppercase()).unwrap_or_default(),
        "auth_key": key_hex,
    });
    let tmp = target.with_extension("tmp");
    fs::write(&tmp, format!("{}\n", serde_json::to_string_pretty(&payload)?))?;
    fs::set_permissions(&tmp, fs::Permissions::from_mode(0o600))?;
    fs::rename(&tmp, target)?;
    Ok(target.to_path_buf())
}

pub fn save_miband7_config(auth_key_hex: &str, mac: Option<&str>) -> Result<PathBuf> {
    save_miband7_config_to(&miband7_config_file(), auth_key_hex, mac)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_base_point_on_curve() {
        assert!(on_curve(BASE_X, BASE_Y));
    }

    #[test]
    fn test_ecdh_key_agreement_symmetry() {
        let (priv_a, pub_a) = ecdh_generate_keypair();
        let (priv_b, pub_b) = ecdh_generate_keypair();
        let sec_a = ecdh_shared_secret(&priv_a, &pub_b).unwrap();
        let sec_b = ecdh_shared_secret(&priv_b, &pub_a).unwrap();
        assert_eq!(sec_a, sec_b);
        assert_eq!(&sec_a[24..48], &[0u8; 24]);
        assert_ne!(&sec_a[0..24], &[0u8; 24]);
    }

    #[test]
    fn test_ecdh_matches_python_gadgetbridge_vector() {
        let mut priv_key = [0u8; 24];
        for i in 0..24 {
            priv_key[i] = (i + 1) as u8;
        }
        let pub_key = ecdh_public_from_private(&priv_key);
        assert_eq!(
            hex::encode(pub_key),
            "a1e4ad02c2a44ea24152962c140ea063c69b2e5c07000000cd5073a06d67b78a3bc5f519ab85fb9cf5855dc801000000"
        );
    }

    #[test]
    fn test_aes_ecb_roundtrip() {
        let key = parse_auth_key("0x0102030405060708090a0b0c0d0e0f10").unwrap();
        let plain = b"HelloMiBand71234";
        let enc = aes_ecb_encrypt(plain, &key);
        let dec = aes_ecb_decrypt(&enc, &key);
        assert_eq!(dec.as_slice(), plain);
    }

    #[test]
    fn test_parse_auth_key_variants() {
        let k1 = parse_auth_key("b018eed60c15f285eab4ce99c57b4695").unwrap();
        let k2 = parse_auth_key("0xB0:18:EE:D6-0C 15 f2 85 ea b4 ce 99 c5 7b 46 95").unwrap();
        assert_eq!(k1, k2);
        assert!(parse_auth_key("abcd").is_err());
    }
}
