//! Feature report parsers for DS4 and DualSense (factory IMU calibration, BT MAC address,
//! and firmware/hardware board identification).

use crate::crc::validate_bt_feature_crc32;
use pulsepad_core::ImuCalibration;

/// Parse DualSense BT/USB Feature Report `0x05` (41 B) or DS4 BT Feature `0x05` (41 B) /
/// DS4 USB Feature `0x02` (37 B) into factory IMU calibration coefficients.
///
/// Enforces:
/// - Rejects `0x02` for DualSense or over Bluetooth.
/// - Unconditionally validates `0xA3` CRC-32 on 41-byte Bluetooth `0x05` frames (never skips `[0,0,0,0]`).
/// - Rejects physically implausible scales (`gyro_scale` outside `1e-4..=1.0`, `accel_scale` outside `1e-5..=0.05`).
pub fn parse_imu_calibration(
    report: &[u8],
    is_dualsense: bool,
    is_bluetooth: bool,
) -> Option<ImuCalibration> {
    if report.len() < 37 {
        return None;
    }
    let report_id = report[0];
    if report_id != 0x02 && report_id != 0x05 {
        return None;
    }
    if is_dualsense && report_id != 0x05 {
        return None;
    }
    if is_bluetooth {
        if report_id != 0x05 || report.len() < 41 {
            return None;
        }
        if !validate_bt_feature_crc32(&report[..41]) {
            return None;
        }
    }

    let read_i16 = |off: usize| i16::from_le_bytes([report[off], report[off + 1]]);

    let gyro_pitch_bias = read_i16(1);
    let gyro_yaw_bias = read_i16(3);
    let gyro_roll_bias = read_i16(5);

    let use_interleaved = if is_dualsense {
        true
    } else {
        // Real Sony DS4 USB Feature 0x02 (both v1 & v2) and DS4 v1 BT 0x05 use interleaved
        // layout ([pitch+, pitch-, yaw+, yaw-, roll+, roll-] => [9] < 0 && [15] > 0), whereas
        // DS4 v2 BT Feature 0x05 uses grouped layout ([pitch+, yaw+, roll+, pitch-, yaw-, roll-]).
        read_i16(9) < 0 && read_i16(15) > 0
    };

    let (
        gyro_pitch_plus,
        gyro_pitch_minus,
        gyro_yaw_plus,
        gyro_yaw_minus,
        gyro_roll_plus,
        gyro_roll_minus,
        gyro_speed_plus,
        gyro_speed_minus,
        acc_x_plus,
        acc_x_minus,
        acc_y_plus,
        acc_y_minus,
        acc_z_plus,
        acc_z_minus,
    ) = if use_interleaved {
        // Interleaved layout: DualSense USB/BT `0x05` & early DS4 v1 BT `0x05`
        (
            read_i16(7),
            read_i16(9),
            read_i16(11),
            read_i16(13),
            read_i16(15),
            read_i16(17),
            read_i16(19),
            read_i16(21),
            read_i16(23),
            read_i16(25),
            read_i16(27),
            read_i16(29),
            read_i16(31),
            read_i16(33),
        )
    } else {
        // Grouped layout: DS4 USB `0x02` & DS4 v2 BT `0x05`
        (
            read_i16(7),
            read_i16(13),
            read_i16(9),
            read_i16(15),
            read_i16(11),
            read_i16(17),
            read_i16(19),
            read_i16(21),
            read_i16(23),
            read_i16(25),
            read_i16(27),
            read_i16(29),
            read_i16(31),
            read_i16(33),
        )
    };

    let speed_2x = (gyro_speed_plus as i32 + gyro_speed_minus as i32) as f32;
    if !speed_2x.is_finite() || speed_2x <= 0.0 {
        return None;
    }

    let calc_gyro_scale = |plus: i16, minus: i16| -> Option<f32> {
        let denom = (plus as i32 - minus as i32) as f32;
        if denom <= 0.0 {
            return None;
        }
        let scale = speed_2x / denom;
        if scale.is_finite() && (1e-4..=1.0).contains(&scale) {
            Some(scale)
        } else {
            None
        }
    };

    let calc_acc = |plus: i16, minus: i16| -> Option<(f32, f32)> {
        let range = (plus as i32 - minus as i32) as f32;
        if range <= 0.0 {
            return None;
        }
        let bias = (plus as f32 + minus as f32) * 0.5;
        let scale = 2.0 / range;
        if bias.is_finite() && scale.is_finite() && (1e-5..=0.05).contains(&scale) {
            Some((bias, scale))
        } else {
            None
        }
    };

    let gp_s = calc_gyro_scale(gyro_pitch_plus, gyro_pitch_minus)?;
    let gy_s = calc_gyro_scale(gyro_yaw_plus, gyro_yaw_minus)?;
    let gr_s = calc_gyro_scale(gyro_roll_plus, gyro_roll_minus)?;
    let (ax_b, ax_s) = calc_acc(acc_x_plus, acc_x_minus)?;
    let (ay_b, ay_s) = calc_acc(acc_y_plus, acc_y_minus)?;
    let (az_b, az_s) = calc_acc(acc_z_plus, acc_z_minus)?;

    Some(ImuCalibration {
        valid: true,
        gyro_bias: [gyro_pitch_bias, gyro_yaw_bias, gyro_roll_bias],
        gyro_scale: [gp_s, gy_s, gr_s],
        accel_bias: [ax_b, ay_b, az_b],
        accel_scale: [ax_s, ay_s, az_s],
    })
}

/// Extract 6-byte controller Bluetooth MAC address (big-endian display order) from:
/// - DualSense Feature `0x09` (20 B over Bluetooth with verified trailing `0xA3` CRC-32)
/// - DS4 Feature `0x12` (16 B on USB & BT — no `0xA3` CRC-32 trailer)
pub fn parse_controller_bt_mac(report: &[u8], is_bluetooth: bool) -> Option<[u8; 6]> {
    if report.len() < 7 || (report[0] != 0x09 && report[0] != 0x12) {
        return None;
    }
    if is_bluetooth
        && report[0] == 0x09
        && (report.len() < 20 || !validate_bt_feature_crc32(&report[..20]))
    {
        return None;
    }
    let mac = [
        report[6], report[5], report[4], report[3], report[2], report[1],
    ];
    if mac == [0u8; 6] || mac == [0xFFu8; 6] {
        return None;
    }
    Some(mac)
}

/// Parsed DualSense firmware & hardware board metadata from Feature Report `0x20` (64 B).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DualSenseFirmwareInfo {
    pub hw_info: u32,
    pub fw_version: u32,
    pub update_version: u16,
}

/// Parse DualSense Feature Report `0x20` (64 B). Over Bluetooth, unconditionally validates
/// trailing `0xA3` CRC-32 at bytes `60..64`.
pub fn parse_dualsense_firmware_info(
    report: &[u8],
    is_bluetooth: bool,
) -> Option<DualSenseFirmwareInfo> {
    if report.len() < 46 || report[0] != 0x20 {
        return None;
    }
    if is_bluetooth && (report.len() < 64 || !validate_bt_feature_crc32(&report[..64])) {
        return None;
    }
    let hw_info = u32::from_le_bytes([report[24], report[25], report[26], report[27]]);
    let fw_version = u32::from_le_bytes([report[28], report[29], report[30], report[31]]);
    let update_version = u16::from_le_bytes([report[44], report[45]]);
    Some(DualSenseFirmwareInfo {
        hw_info,
        fw_version,
        update_version,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_real_sony_ds4_v2_bt_feature_05_with_crc() {
        // Real captured 41-byte Sony DualShock 4 v2 (PID 0x09CC) Bluetooth Feature Report 0x05
        let report: [u8; 41] = [
            0x05, 0xF8, 0xFF, 0x03, 0x00, 0xFF, 0xFF, 0x04, 0x22, 0xC0, 0x22, 0xE1, 0x23, 0x00,
            0xDE, 0x4D, 0xDD, 0x09, 0xDC, 0x1C, 0x02, 0x1C, 0x02, 0x6A, 0x1F, 0x95, 0xE0, 0x7A,
            0x20, 0x85, 0xDF, 0x49, 0x20, 0xB7, 0xDF, 0x04, 0x00, 0x0F, 0xE5, 0x7C, 0xEC,
        ];
        let cal = parse_imu_calibration(&report, false, true)
            .expect("DS4 v2 BT 0x05 must parse cleanly");
        assert!(cal.valid);
        assert_eq!(cal.gyro_bias, [-8, 3, -1]);
        assert!(cal.gyro_scale[0] > 0.05 && cal.gyro_scale[0] < 0.08);
        assert!(cal.accel_scale[0] > 0.0001 && cal.accel_scale[0] < 0.0002);

        // Zeroed CRC bytes MUST be rejected over Bluetooth!
        let mut zero_crc = report;
        zero_crc[37..41].fill(0);
        assert!(parse_imu_calibration(&zero_crc, false, true).is_none());
    }

    #[test]
    fn parses_ds4_usb_feature_02_interleaved_and_ds4_16b_mac() {
        // Real DS4 v1/v2 USB Feature Report 0x02 (37 B) uses INTERLEAVED gyro layout
        // [pitch_bias, yaw_bias, roll_bias, pitch+, pitch-, yaw+, yaw-, roll+, roll-, speed+, speed-, acc_x+, acc_x-, acc_y+, acc_y-, acc_z+, acc_z-]
        let mut usb = [0u8; 37];
        usb[0] = 0x02;
        let put_i16 = |buf: &mut [u8], off: usize, v: i16| {
            buf[off..off + 2].copy_from_slice(&v.to_le_bytes());
        };
        put_i16(&mut usb, 1, -4);
        put_i16(&mut usb, 3, 2);
        put_i16(&mut usb, 5, -1);
        put_i16(&mut usb, 7, 8700);
        put_i16(&mut usb, 9, -8700);
        put_i16(&mut usb, 11, 8800);
        put_i16(&mut usb, 13, -8800);
        put_i16(&mut usb, 15, 8900);
        put_i16(&mut usb, 17, -8900);
        put_i16(&mut usb, 19, 540);
        put_i16(&mut usb, 21, 540);
        put_i16(&mut usb, 23, 8192);
        put_i16(&mut usb, 25, -8192);
        put_i16(&mut usb, 27, 8192);
        put_i16(&mut usb, 29, -8192);
        put_i16(&mut usb, 31, 8192);
        put_i16(&mut usb, 33, -8192);

        let cal = parse_imu_calibration(&usb, false, false)
            .expect("DS4 USB 0x02 interleaved layout must parse cleanly");
        assert!(cal.valid);
        assert_eq!(cal.gyro_bias, [-4, 2, -1]);

        // DS4 Feature 0x12 is 16 bytes without 0xA3 CRC trailer even over Bluetooth
        let mut mac_rep = [0u8; 16];
        mac_rep[0] = 0x12;
        mac_rep[1..7].copy_from_slice(&[0x02, 0x00, 0x00, 0x00, 0x00, 0x02]);
        assert_eq!(
            parse_controller_bt_mac(&mac_rep, true),
            Some([0x02, 0x00, 0x00, 0x00, 0x00, 0x02])
        );
    }
}
