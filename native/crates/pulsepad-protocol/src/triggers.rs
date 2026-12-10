//! DualSense 11-byte adaptive trigger effect encoder covering all verified standard
//! and extended firmware opcodes (`0x00`/`0x05`, `0x01`, `0x02`, `0x06`, `0x21` incl. Slope,
//! `0x22` Bow, `0x23` Galloping, `0x25` Weapon, `0x26` Multi-Zone Vibration, `0x27` Machine).

use pulsepad_core::TriggerEffectConfig;

pub const TRIGGER_BLOCK_LEN: usize = 11;

/// Encode a `TriggerEffectConfig` into the exact 11-byte DualSense `SetStateData` trigger block.
/// Zero-strength or zero-frequency configurations emit `0x05` (Off) cleanly rather than clamping
/// upward into unintended resistance or vibration.
pub fn encode_trigger_effect(config: TriggerEffectConfig) -> [u8; TRIGGER_BLOCK_LEN] {
    let mut out = [0u8; TRIGGER_BLOCK_LEN];
    match config {
        TriggerEffectConfig::Off => {
            out[0] = 0x05;
        }
        TriggerEffectConfig::Continuous { start, force } => {
            if force == 0 {
                out[0] = 0x05;
            } else {
                out[0] = 0x01;
                out[1] = start;
                out[2] = force;
            }
        }
        TriggerEffectConfig::Section { start, end, force } => {
            if force == 0 {
                out[0] = 0x05;
            } else {
                out[0] = 0x02;
                out[1] = start;
                out[2] = end.max(start);
                out[3] = force;
            }
        }
        TriggerEffectConfig::Vibration {
            frequency,
            force,
            start,
        } => {
            if frequency == 0 || force == 0 {
                out[0] = 0x05;
            } else {
                out[0] = 0x06;
                out[1] = frequency;
                out[2] = force;
                out[3] = start;
            }
        }
        TriggerEffectConfig::MultiZoneFeedback { zones } => {
            encode_10_zone_table(&mut out, 0x21, &zones);
        }
        TriggerEffectConfig::SlopeFeedback {
            start_zone,
            end_zone,
            start_strength,
            end_strength,
        } => {
            if start_strength == 0 && end_strength == 0 {
                out[0] = 0x05;
            } else {
                // Slope Feedback has no dedicated firmware opcode; compute a 10-zone ramp into 0x21.
                let sz = start_zone.min(9) as usize;
                let ez = end_zone.min(9).max(sz as u8) as usize;
                let s0 = start_strength.min(8) as f32;
                let s1 = end_strength.min(8) as f32;
                let mut zones = [0u8; 10];
                if sz == ez {
                    zones[sz] = s0.max(s1).round().clamp(0.0, 8.0) as u8;
                } else {
                    let span = (ez - sz) as f32;
                    for (i, slot) in zones.iter_mut().enumerate().take(ez + 1).skip(sz) {
                        let t = (i - sz) as f32 / span;
                        *slot = (s0 + (s1 - s0) * t).round().clamp(0.0, 8.0) as u8;
                    }
                }
                encode_10_zone_table(&mut out, 0x21, &zones);
            }
        }
        TriggerEffectConfig::Bow {
            start_zone,
            end_zone,
            strength,
            snap_force,
        } => {
            if strength == 0 {
                out[0] = 0x05;
            } else {
                let sz = start_zone.min(7);
                let ez = end_zone.clamp(sz + 1, 8);
                let mask: u16 = (1u16 << sz) | (1u16 << ez);
                let str_bits = strength.saturating_sub(1).min(7);
                let snap_bits = snap_force.saturating_sub(1).min(7);
                out[0] = 0x22;
                out[1] = (mask & 0xFF) as u8;
                out[2] = ((mask >> 8) & 0x03) as u8;
                out[3] = (str_bits & 0x07) | ((snap_bits & 0x07) << 3);
            }
        }
        TriggerEffectConfig::Galloping {
            start_zone,
            end_zone,
            first_foot,
            second_foot,
            frequency,
        } => {
            if frequency == 0 {
                out[0] = 0x05;
            } else {
                let sz = start_zone.min(8);
                let ez = end_zone.clamp(sz + 1, 9);
                let mask: u16 = (1u16 << sz) | (1u16 << ez);
                let f1 = first_foot.min(6);
                let f2 = second_foot.clamp(f1 + 1, 7);
                out[0] = 0x23;
                out[1] = (mask & 0xFF) as u8;
                out[2] = ((mask >> 8) & 0x03) as u8;
                out[3] = (f1 & 0x07) | ((f2 & 0x07) << 3);
                out[4] = frequency;
            }
        }
        TriggerEffectConfig::Weapon {
            start_zone,
            end_zone,
            strength,
        } => {
            if strength == 0 {
                out[0] = 0x05;
            } else {
                let sz = start_zone.clamp(2, 7);
                let ez = end_zone.clamp(sz.saturating_add(1).min(8), 8);
                let mask: u16 = (1u16 << sz) | (1u16 << ez);
                out[0] = 0x25;
                out[1] = (mask & 0xFF) as u8;
                out[2] = ((mask >> 8) & 0x03) as u8;
                out[3] = strength.saturating_sub(1).min(7);
            }
        }
        TriggerEffectConfig::MultiZoneVibration {
            amplitudes,
            frequency,
        } => {
            if frequency == 0 || amplitudes.iter().all(|&a| a == 0) {
                out[0] = 0x05;
            } else {
                encode_10_zone_table(&mut out, 0x26, &amplitudes);
                out[9] = frequency;
            }
        }
        TriggerEffectConfig::Machine {
            start_zone,
            end_zone,
            amplitude_a,
            amplitude_b,
            frequency,
            period,
        } => {
            if frequency == 0 || (amplitude_a == 0 && amplitude_b == 0) {
                out[0] = 0x05;
            } else {
                let sz = start_zone.clamp(1, 8);
                let ez = end_zone.clamp(sz.saturating_add(1).min(9), 9);
                let mask: u16 = (1u16 << sz) | (1u16 << ez);
                let amp_a = amplitude_a.min(7);
                let amp_b = amplitude_b.min(7);
                out[0] = 0x27;
                out[1] = (mask & 0xFF) as u8;
                out[2] = ((mask >> 8) & 0x03) as u8;
                out[3] = (amp_a & 0x07) | ((amp_b & 0x07) << 3);
                out[4] = frequency;
                out[5] = period;
            }
        }
    }
    out
}

/// Pack 10 3-bit force/amplitude values (0=off, 1..=8 mapped to 0..=7 with active zone mask)
/// into DualSense `0x21` / `0x26` wire representation.
fn encode_10_zone_table(out: &mut [u8; TRIGGER_BLOCK_LEN], opcode: u8, zones: &[u8; 10]) {
    let mut active_mask: u16 = 0;
    let mut packed_forces: u32 = 0;
    for (idx, &val) in zones.iter().enumerate() {
        if val > 0 {
            active_mask |= 1u16 << idx;
            let enc = (val.min(8) - 1) as u32;
            packed_forces |= enc << (idx * 3);
        }
    }
    if active_mask == 0 {
        out[0] = 0x05;
        return;
    }
    out[0] = opcode;
    out[1] = (active_mask & 0xFF) as u8;
    out[2] = ((active_mask >> 8) & 0x03) as u8;
    out[3] = (packed_forces & 0xFF) as u8;
    out[4] = ((packed_forces >> 8) & 0xFF) as u8;
    out[5] = ((packed_forces >> 16) & 0xFF) as u8;
    out[6] = ((packed_forces >> 24) & 0xFF) as u8;
}
