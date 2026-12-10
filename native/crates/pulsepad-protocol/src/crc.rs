//! IEEE 802.3 CRC-32 helpers for Sony PlayStation Bluetooth HID reports.
//!
//! Polynomial `0xEDB88320` (reflected), init `0xFFFFFFFF`, xorout `0xFFFFFFFF`,
//! prefixed with the Bluetooth HIDP header seed byte:
//! - `0xA1`: Bluetooth Input reports (distinct from DS4 `report[2]` mode `0xA1`).
//! - `0xA2`: Bluetooth Output reports (distinct from forbidden DS4 `report[2]` mode `0xA2`).
//! - `0xA3`: Bluetooth Feature reports (e.g. Feature `0x05` IMU calibration).

use crc32fast::Hasher;
use thiserror::Error;

pub const BT_CRC_SEED_INPUT: u8 = 0xA1;
pub const BT_CRC_SEED_OUTPUT: u8 = 0xA2;
pub const BT_CRC_SEED_FEATURE: u8 = 0xA3;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum CrcError {
    #[error("logical BT report too short ({actual} B, minimum 5 B)")]
    ReportTooShort { actual: usize },
}

/// Compute seeded IEEE CRC-32 over `[seed] || payload`.
#[inline]
pub fn compute_bt_crc32(seed: u8, payload: &[u8]) -> u32 {
    let mut hasher = Hasher::new();
    hasher.update(&[seed]);
    hasher.update(payload);
    hasher.finalize()
}

/// Write trailing Little-Endian CRC-32 into the final 4 bytes of `logical_report`.
/// Returns `Err(CrcError::ReportTooShort)` if `logical_report.len() < 5`.
#[inline]
pub fn write_bt_crc32(seed: u8, logical_report: &mut [u8]) -> Result<(), CrcError> {
    if logical_report.len() < 5 {
        return Err(CrcError::ReportTooShort {
            actual: logical_report.len(),
        });
    }
    let split = logical_report.len() - 4;
    let crc = compute_bt_crc32(seed, &logical_report[..split]);
    logical_report[split..].copy_from_slice(&crc.to_le_bytes());
    Ok(())
}

/// Validate trailing Little-Endian CRC-32 at the end of `logical_report`.
#[inline]
pub fn validate_bt_crc32(seed: u8, logical_report: &[u8]) -> bool {
    if logical_report.len() < 5 {
        return false;
    }
    let split = logical_report.len() - 4;
    let expected = u32::from_le_bytes([
        logical_report[split],
        logical_report[split + 1],
        logical_report[split + 2],
        logical_report[split + 3],
    ]);
    compute_bt_crc32(seed, &logical_report[..split]) == expected
}

/// Convenience wrapper for Bluetooth Output (`0xA2`) reports.
#[inline]
pub fn write_bt_output_crc32(logical_report: &mut [u8]) -> Result<(), CrcError> {
    write_bt_crc32(BT_CRC_SEED_OUTPUT, logical_report)
}

/// Convenience wrapper verifying Bluetooth Input (`0xA1`) reports.
#[inline]
pub fn validate_bt_input_crc32(logical_report: &[u8]) -> bool {
    validate_bt_crc32(BT_CRC_SEED_INPUT, logical_report)
}

/// Convenience wrapper verifying Bluetooth Output (`0xA2`) reports.
#[inline]
pub fn validate_bt_output_crc32(logical_report: &[u8]) -> bool {
    validate_bt_crc32(BT_CRC_SEED_OUTPUT, logical_report)
}

/// Convenience wrapper verifying Bluetooth Feature (`0xA3`) reports.
#[inline]
pub fn validate_bt_feature_crc32(logical_report: &[u8]) -> bool {
    validate_bt_crc32(BT_CRC_SEED_FEATURE, logical_report)
}

/// Prepare a padded Windows `HIDCLASS` output buffer (typically 547 B):
/// copies `logical_report` (with CRC strictly at `logical_len - 4`) into `padded_out[..logical_len]`
/// and zeroes trailing padding bytes `padded_out[logical_len..]`.
pub fn stage_hidclass_padded_output(logical_report: &[u8], padded_out: &mut [u8]) -> bool {
    if padded_out.len() < logical_report.len() {
        return false;
    }
    padded_out[..logical_report.len()].copy_from_slice(logical_report);
    padded_out[logical_report.len()..].fill(0);
    true
}
