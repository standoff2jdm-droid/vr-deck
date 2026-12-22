//! Pure-Rust BLE library for live heart rate streaming from Xiaomi Mi Band 7
//! (Huami 2021 NIST B-163 ECDH + PPG fallback) and standard 0x180D HR monitors.

pub mod ble;
pub mod crypto;
pub mod ppg;
pub mod protocol;
pub mod rssi;

pub use ble::{
    scan_ble_hr_devices, test_hr_sensor_once, BleDeviceMatch, BpmCallback, GenericBLEHRMonitor,
    LogCallback, MiBand7BLEMonitor, StatusCallback,
};
pub use crypto::{
    aes_ecb_decrypt, aes_ecb_encrypt, ecdh_generate_keypair, ecdh_public_from_private,
    ecdh_shared_secret, legacy_miband7_file, load_miband7_config, miband7_config_dir,
    miband7_config_file, parse_auth_key, save_miband7_config, save_miband7_config_to,
};
pub use ppg::PPGHeartRateEstimator;
pub use protocol::{
    parse_hr_measurement, parse_services_list, Huami2021Decoder, Huami2021Encoder, EP_AUTH,
    EP_CONFIG, EP_HEARTRATE, EP_SERVICES, UUID_CHUNKED_READ_STR, UUID_CHUNKED_WRITE_STR,
    UUID_HR_CONTROL_STR, UUID_HR_MEASURE_STR, UUID_HR_SERVICE_STR, UUID_MIBAND_SERVICE_STR,
    UUID_RAW_SENSOR_CTRL_STR, UUID_RAW_SENSOR_DATA_STR,
};
pub use rssi::{rssi_quality, stream_ble_rssi, RssiSample};
