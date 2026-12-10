//! Clean-room Sony PlayStation DualShock 4 & DualSense protocol crate.
//!
//! Zero OS I/O, zero unsafe code, allocation-free report building and strict validation.

pub mod crc;
pub mod ds4;
pub mod dualsense;
pub mod features;
pub mod triggers;

#[cfg(test)]
mod tests {
    use crate::crc::*;
    use crate::ds4::*;
    use crate::dualsense::*;
    use crate::features::*;
    use crate::triggers::*;
    use pulsepad_core::*;

    #[test]
    fn crc32_roundtrip_corruption_and_short_buffer_error() {
        let mut tiny = [0u8; 4];
        assert_eq!(
            write_bt_output_crc32(&mut tiny),
            Err(CrcError::ReportTooShort { actual: 4 })
        );
        assert!(!validate_bt_output_crc32(&tiny));

        let mut buf = [0u8; 78];
        buf[0] = 0x31;
        buf[1] = 0x10;
        buf[2] = 0x10;
        write_bt_output_crc32(&mut buf).unwrap();
        assert!(validate_bt_output_crc32(&buf));
        assert!(!validate_bt_input_crc32(&buf)); // Different seed 0xA1 vs 0xA2

        buf[15] ^= 0x01;
        assert!(!validate_bt_output_crc32(&buf));
    }

    #[test]
    fn hidclass_padding_preserves_logical_crc_offset() {
        let mut logical = [0u8; DS5_BT_COMBINED_LEN];
        let state = [0u8; DS5_SET_STATE_LEN];
        let haptics = [12u8; DS5_HAPTICS_PAYLOAD_LEN];
        let opus = [0xFCu8; DS5_OPUS_PAYLOAD_LEN];
        assert!(build_dualsense_bt_combined_report(
            3,
            7,
            DualSenseAudioContract::DualSenseClient,
            BluetoothAudioDestination::DualSenseSpeaker,
            false,
            &state,
            &haptics,
            Some(&opus),
            &mut logical,
        ));
        let mut padded = [0xAAu8; 547];
        assert!(stage_hidclass_padded_output(&logical, &mut padded));
        assert!(validate_bt_output_crc32(&padded[..DS5_BT_COMBINED_LEN]));
        assert!(padded[DS5_BT_COMBINED_LEN..].iter().all(|&b| b == 0));
    }

    #[test]
    fn ds4_crc_checked_before_hid_bit_and_dongle_and_touch_clamped() {
        // Corrupt BT report with bit 0x80 clear must report BadCrc (not NoHidState)
        let mut bad = [0u8; DS4_BT_AUDIO_CONTROL_LEN];
        bad[0] = 0x11;
        bad[1] = 0x00;
        assert_eq!(
            parse_ds4_input(
                &bad,
                ControllerModel::DualShock4V2,
                ControllerTransport::Bluetooth,
                ControllerGeneration(1),
            ),
            Err(Ds4ParseError::BadCrc)
        );

        // Dongle disconnect flag gated strictly on DualShock4Dongle
        let mut usb = [0u8; DS4_USB_INPUT_LEN];
        usb[0] = 0x01;
        usb[5] = 0x08; // D-pad neutral
        usb[31] = 0x04;
        assert_eq!(
            parse_ds4_input(
                &usb,
                ControllerModel::DualShock4Dongle,
                ControllerTransport::Usb,
                ControllerGeneration(1),
            ),
            Err(Ds4ParseError::DongleDisconnected)
        );
        // Same byte on DualShock4V2 must NOT fail as DongleDisconnected
        assert!(
            parse_ds4_input(
                &usb,
                ControllerModel::DualShock4V2,
                ControllerTransport::Usb,
                ControllerGeneration(1),
            )
            .is_ok()
        );

        // Coalesced touch count 255 must clamp cleanly without panic and read latest valid packet
        let mut touch_usb = [0u8; DS4_USB_INPUT_LEN];
        touch_usb[0] = 0x01;
        touch_usb[5] = 0x08;
        touch_usb[33] = 255; // exceeds max 3 packets in 64 B USB frame
        // Packet 2 (3rd packet, index 2) starts at 34 + 2*9 = 52; finger 0 at 53..57
        touch_usb[53] = 0x05; // active, tracking_id=5
        touch_usb[54] = 0x34;
        touch_usb[55] = 0x12; // x = 0x234 = 564
        touch_usb[56] = 0x0A; // y = 0x0A1 = 161
        let st = parse_ds4_input(
            &touch_usb,
            ControllerModel::DualShock4V2,
            ControllerTransport::Usb,
            ControllerGeneration(1),
        )
        .unwrap();
        assert!(st.touches[0].active);
        assert_eq!(st.touches[0].tracking_id, 5);
        assert_eq!(st.touches[0].x, 0x234);
    }

    #[test]
    fn ds4_bt_mic_demux_requires_strict_msbc_sync_and_hid_flag_for_offset_78() {
        let mut raw = [0u8; DS4_BT_AUDIO_2FRAME_LEN];
        raw[0] = 0x14;
        raw[1] = 0x00; // HID bit clear -> byte 80 MUST NOT be used!
        raw[2] = 0x80;
        raw[80] = 0x01;
        raw[81] = 0xAD;
        raw[82] = 0x00;
        raw[83] = 0x00;
        write_bt_crc32(BT_CRC_SEED_INPUT, &mut raw).unwrap();
        assert!(extract_ds4_bt_mic_frames(&raw).is_empty());

        // With HID bit set, a stray 0xAD followed by non-zero bytes must NOT match mSBC
        raw[1] = 0x80;
        raw[81] = 0xAD;
        raw[82] = 0x11;
        raw[83] = 0x22;
        write_bt_crc32(BT_CRC_SEED_INPUT, &mut raw).unwrap();
        assert!(extract_ds4_bt_mic_frames(&raw).is_empty());

        // Strict 0xAD 0x00 0x00 header matches cleanly
        raw[81] = 0xAD;
        raw[82] = 0x00;
        raw[83] = 0x00;
        write_bt_crc32(BT_CRC_SEED_INPUT, &mut raw).unwrap();
        let frames = extract_ds4_bt_mic_frames(&raw);
        assert_eq!(frames.len(), 1);
        assert!(frames[0].is_msbc);
        assert_eq!(frames[0].payload.len(), DS4_MSBC_FRAME_LEN);
    }

    #[test]
    fn ds4_jack_detect_separates_usb_cable_from_headphones_and_mic() {
        let mut raw = [0u8; DS4_BT_AUDIO_CONTROL_LEN];
        raw[0] = 0x11;
        raw[1] = 0x80;
        raw[7] = 0x08;
        raw[32] = 0x10 | 0x08; // Cable ONLY
        write_bt_crc32(BT_CRC_SEED_INPUT, &mut raw).unwrap();

        let st = parse_ds4_input(
            &raw,
            ControllerModel::DualShock4V2,
            ControllerTransport::Bluetooth,
            ControllerGeneration(1),
        )
        .unwrap();
        assert_ne!(st.jack_status & jack_flags::USB_CABLE_POWER, 0);
        assert_eq!(st.jack_status & jack_flags::HEADPHONES_PLUGGED, 0);
        assert_eq!(st.jack_status & jack_flags::EXTERNAL_MIC_PLUGGED, 0);

        raw[32] = 0x20 | 0x40 | 0x06;
        write_bt_crc32(BT_CRC_SEED_INPUT, &mut raw).unwrap();
        let st2 = parse_ds4_input(
            &raw,
            ControllerModel::DualShock4V2,
            ControllerTransport::Bluetooth,
            ControllerGeneration(1),
        )
        .unwrap();
        assert_eq!(st2.jack_status & jack_flags::USB_CABLE_POWER, 0);
        assert_ne!(st2.jack_status & jack_flags::HEADPHONES_PLUGGED, 0);
        assert_ne!(st2.jack_status & jack_flags::EXTERNAL_MIC_PLUGGED, 0);
    }

    #[test]
    fn ds4_bt_control_enforces_poll_floor_never_a2_and_rl_rumble_order() {
        let mut out = [0u8; DS4_BT_AUDIO_CONTROL_LEN];
        let leds = LedConfig {
            r: 0x11,
            g: 0x22,
            b: 0x33,
            ds4_flash_on: 10,
            ds4_flash_off: 20,
            ..Default::default()
        };
        let overlay = Ds4AudioOverlay {
            speaker_enabled: true,
            mic_enabled: false,
            headphone_vol_l: 0xFF,
            headphone_vol_r: 0x40,
            mic_vol: 0xFF,
            speaker_vol: 0xFF,
            poll_interval_ms: 0,
        };
        build_ds4_bt_control_report(0xAA, 0xBB, leds, overlay, &mut out);
        assert!(validate_bt_output_crc32(&out));
        assert_eq!(out[1], 0xC0 | 4);
        assert_eq!(out[2], 0xA0);
        // Without mic_enabled, bit 0x40 MUST stay clear so 3.5 mm headset mics are never muted!
        assert_eq!(out[3], 0xB7);
        assert_eq!(out[6], 0xAA);
        assert_eq!(out[7], 0xBB);
        assert_eq!(out[21], DS4_MAX_AUDIO_VOLUME);
        assert_eq!(out[24], DS4_MAX_AUDIO_VOLUME);

        // Rumble-only dirty write emits valid = 0x01 (preserving active LED blink timers & audio vols)
        let mut r_only = [0u8; DS4_BT_AUDIO_CONTROL_LEN];
        build_ds4_bt_control_report_dirty(0x55, 0x99, leds, overlay, Ds4DirtyFlags::rumble_only(), &mut r_only);
        assert!(validate_bt_output_crc32(&r_only));
        assert_eq!(r_only[3], 0x01);
        assert_eq!(r_only[6], 0x55);
        assert_eq!(r_only[7], 0x99);
    }

    #[test]
    fn ds4_bt_sbc_4frame_targets_speaker_and_headset() {
        let mut sbc = [0u8; 4 * DS4_SBC_FRAME_LEN];
        for i in 0..4 {
            sbc[i * DS4_SBC_FRAME_LEN] = 0x9C;
        }
        let mut out = [0u8; DS4_BT_AUDIO_4FRAME_LEN];
        let len = build_ds4_bt_sbc_report(
            &sbc,
            4,
            0x0104,
            0,
            BluetoothAudioDestination::DualShock4Headset,
            false,
            &mut out,
        )
        .unwrap();
        assert_eq!(len, 462);
        assert_eq!(out[0], 0x17);
        assert_eq!(out[1], 0x44);
        assert_eq!(out[2], 0xA0);
        assert_eq!(out[3], 0x04);
        assert_eq!(out[4], 0x01);
        assert_eq!(out[5], 0x24);
        assert!(validate_bt_output_crc32(&out));

        sbc[DS4_SBC_FRAME_LEN] = 0x00;
        assert!(build_ds4_bt_sbc_report(
            &sbc,
            4,
            0x0108,
            4,
            BluetoothAudioDestination::DualShock4Speaker,
            false,
            &mut out,
        )
        .is_none());
    }

    #[test]
    fn dualsense_status1_parses_jack_latched_mute_and_charging_nibble() {
        let mut raw = [0u8; DS5_BT_EXTENDED_INPUT_LEN];
        raw[0] = 0x31;
        raw[1] = 0x01;
        raw[9] = 0x08;
        raw[54] = (0x1 << 4) | 7;
        raw[55] = 0x01 | 0x02 | 0x04;
        write_bt_crc32(BT_CRC_SEED_INPUT, &mut raw).unwrap();

        let st = parse_dualsense_input(
            &raw,
            ControllerModel::DualSense,
            ControllerTransport::Bluetooth,
            ControllerGeneration(2),
        )
        .unwrap();
        assert_eq!(st.completeness, ReportCompleteness::Full);
        assert_eq!(st.charging_state, 1);
        assert_eq!(st.battery_percent, 70);
        assert_ne!(st.jack_status & jack_flags::HEADPHONES_PLUGGED, 0);
        assert_ne!(st.jack_status & jack_flags::EXTERNAL_MIC_PLUGGED, 0);
        assert_ne!(st.jack_status & jack_flags::HW_MUTE_LATCHED, 0);
        assert_eq!(st.buttons & buttons::MUTE_BUTTON, 0);
    }

    #[test]
    fn dualsense_bt_mic_demux_and_toc_parse() {
        let mut raw = [0u8; DS5_BT_EXTENDED_INPUT_LEN];
        raw[0] = 0x31;
        raw[1] = 0x02;
        raw[2] = 0x2A;
        raw[3] = 0xB8;
        write_bt_crc32(BT_CRC_SEED_INPUT, &mut raw).unwrap();

        assert_eq!(
            parse_dualsense_input(
                &raw,
                ControllerModel::DualSense,
                ControllerTransport::Bluetooth,
                ControllerGeneration(3),
            ),
            Err(Ds5ParseError::MicrophoneFrameNotState)
        );

        let mic = extract_dualsense_bt_mic_frame(&raw).unwrap();
        assert_eq!(mic.sequence, 0x2A);
        assert_eq!(mic.toc.raw_toc, 0xB8);
        assert!(!mic.toc.is_stereo);
        assert_eq!(mic.toc.config, 23);
    }

    #[test]
    fn dualsense_dirty_bit_usb_off_lpf_clear_and_all_audio_mute() {
        let mut params = DualSenseOutputParams {
            transport: ControllerTransport::Bluetooth,
            rumble_right: 0,
            rumble_left: 0,
            improved_rumble_emu: true,
            haptic_lpf: false,
            haptic_power_reduction: 0,
            trigger_power_reduction: 0,
            trigger_left: TriggerEffectConfig::Bow {
                start_zone: 2,
                end_zone: 6,
                strength: 5,
                snap_force: 4,
            },
            trigger_right: TriggerEffectConfig::Weapon {
                start_zone: 3,
                end_zone: 6,
                strength: 7,
            },
            leds: LedConfig::default(),
            audio_route: AudioRouteTarget::ForceSpeaker,
            jack_headphones_plugged: false,
            speaker_volume_pct: 80,
            headphone_volume_pct: 75,
            mic_volume_pct: 75,
            speaker_preamp: 2,
            mic_muted: true,
            all_audio_muted: false,
            audio_contract: DualSenseAudioContract::DualSenseClient,
            host_timestamp: 1234,
        };

        let mut clean_state = [0u8; DS5_SET_STATE_LEN];
        build_dualsense_set_state(&params, DualSenseDirtyFlags::default(), &mut clean_state);
        assert_eq!(clean_state[0], 0);
        assert_eq!(clean_state[1], 0);
        assert_eq!(clean_state[38], 0);

        // Explicitly clearing haptic_lpf asserts ALLOW_HAPTIC_LPF with out[39] = 0x00
        let mut lpf_clear = [0u8; DS5_SET_STATE_LEN];
        let dirty_lpf = DualSenseDirtyFlags {
            haptic_lpf: true,
            ..Default::default()
        };
        build_dualsense_set_state(&params, dirty_lpf, &mut lpf_clear);
        assert_ne!(lpf_clear[1] & valid_flag1::ALLOW_HAPTIC_LPF, 0);
        assert_eq!(lpf_clear[39], 0x00);

        // USB AudioRouteTarget::Off MUST NOT mute the USB DAC unless all_audio_muted is true
        params.transport = ControllerTransport::Usb;
        params.audio_route = AudioRouteTarget::Off;
        let mut usb_off = [0u8; DS5_SET_STATE_LEN];
        build_dualsense_set_state(&params, DualSenseDirtyFlags::audio_only(), &mut usb_off);
        assert_eq!(
            usb_off[0] & (valid_flag0::ALLOW_HP_VOLUME | valid_flag0::ALLOW_SPK_VOLUME),
            0
        );

        // all_audio_muted DOES zero volumes and mute mic even on USB
        params.all_audio_muted = true;
        let mut usb_muted = [0u8; DS5_SET_STATE_LEN];
        build_dualsense_set_state(&params, DualSenseDirtyFlags::audio_only(), &mut usb_muted);
        assert_ne!(usb_muted[0] & valid_flag0::ALLOW_HP_VOLUME, 0);
        assert_ne!(usb_muted[0] & valid_flag0::ALLOW_SPK_VOLUME, 0);
        assert_ne!(usb_muted[1] & valid_flag1::ALLOW_AUDIO_MUTE, 0);
        assert_eq!(usb_muted[4], 0);
        assert_eq!(usb_muted[5], 0);
        assert_eq!(usb_muted[9] & 0x10, 0x10);

        // Leaving all_audio_muted on USB AudioRouteTarget::Off with restore_usb_unmute restores DAC volumes
        params.all_audio_muted = false;
        params.mic_muted = false;
        let mut usb_restored = [0u8; DS5_SET_STATE_LEN];
        build_dualsense_set_state(
            &params,
            DualSenseDirtyFlags {
                restore_usb_unmute: true,
                ..Default::default()
            },
            &mut usb_restored,
        );
        assert_ne!(usb_restored[0] & valid_flag0::ALLOW_HP_VOLUME, 0);
        assert_ne!(usb_restored[0] & valid_flag0::ALLOW_SPK_VOLUME, 0);
        assert_ne!(usb_restored[1] & valid_flag1::ALLOW_AUDIO_MUTE, 0);
        assert_eq!(usb_restored[4], pct_to_ds5_headphone_vol(75));
        assert_eq!(usb_restored[5], pct_to_ds5_speaker_vol(80));
        assert_eq!(usb_restored[9] & 0x10, 0x00);
    }

    #[test]
    fn dualsense_usb_output_slice_supports_48b_and_64b_edge() {
        let state = [0x5Au8; DS5_SET_STATE_LEN];
        let mut buf48 = [0u8; 48];
        assert_eq!(
            build_dualsense_usb_output_slice(&state, false, &mut buf48),
            Some(48)
        );
        assert_eq!(buf48[0], 0x02);
        assert_eq!(&buf48[1..48], &state);

        let mut buf64 = [0xFFu8; 64];
        assert_eq!(
            build_dualsense_usb_output_slice(&state, true, &mut buf64),
            Some(64)
        );
        assert_eq!(buf64[0], 0x02);
        assert_eq!(&buf64[1..48], &state);
        assert!(buf64[48..64].iter().all(|&b| b == 0));

        // Edge with 48 B cap falls back cleanly to 48 B
        assert_eq!(
            build_dualsense_usb_output_slice(&state, true, &mut buf48),
            Some(48)
        );
        let mut tiny = [0u8; 47];
        assert_eq!(build_dualsense_usb_output_slice(&state, false, &mut tiny), None);
    }

    #[test]
    fn translate_ds5_usb_0x02_to_bt_0x31_preserves_triggers_and_masks_audio_and_rumble() {
        let mut usb = [0u8; DS5_USB_OUTPUT_LEN];
        usb[0] = 0x02;
        usb[1] = 0xFF; // valid_flag0: all bits set
        usb[2] = 0xFF; // valid_flag1: all bits set
        usb[3] = 0x77; // rumble right
        usb[4] = 0x88; // rumble left
        let r2_trig = encode_trigger_effect(TriggerEffectConfig::Weapon {
            start_zone: 3,
            end_zone: 6,
            strength: 7,
        });
        let l2_trig = encode_trigger_effect(TriggerEffectConfig::Bow {
            start_zone: 2,
            end_zone: 5,
            strength: 6,
            snap_force: 5,
        });
        usb[11..22].copy_from_slice(&r2_trig);
        usb[22..33].copy_from_slice(&l2_trig);

        let mut bt = [0u8; DS5_BT_OUTPUT_STATE_LEN];
        let rumble = translate_ds5_usb_0x02_to_bt_0x31(&usb, 5, true, &mut bt).unwrap();
        assert_eq!(rumble, (0x77, 0x88));
        assert_eq!(bt[0], 0x31);
        assert_eq!(bt[1], 0x50);
        assert_eq!(bt[2], 0x10);
        assert!(validate_bt_output_crc32(&bt));
        // SetStateData starts at bt[3]: vf0 at bt[3], vf1 at bt[4]
        assert_eq!(bt[3] & 0xF0, 0, "audio volume/control flags must be masked");
        assert_eq!(bt[3] & 0x03, 0, "classic rumble must be masked when BT audio is active");
        assert_eq!(bt[3] & 0x0C, 0x0C, "R2/L2 trigger valid flags MUST be preserved");
        assert_eq!(bt[4] & 0x82, 0, "audio mute/control2 flags must be masked");
        assert_eq!(&bt[13..24], &r2_trig, "R2 adaptive trigger bytes must align");
        assert_eq!(&bt[24..35], &l2_trig, "L2 adaptive trigger bytes must align");

        // When BT audio is inactive, classic rumble bits 0x03 stay preserved
        let mut bt_no_audio = [0u8; DS5_BT_OUTPUT_STATE_LEN];
        translate_ds5_usb_0x02_to_bt_0x31(&usb, 6, false, &mut bt_no_audio).unwrap();
        assert_eq!(bt_no_audio[3] & 0x03, 0x03);
        assert_eq!(bt_no_audio[3] & 0xF0, 0);
    }

    #[test]
    fn trigger_opcodes_match_verified_firmware_values_and_zero_emits_off() {
        assert_eq!(encode_trigger_effect(TriggerEffectConfig::Off)[0], 0x05);
        assert_eq!(
            encode_trigger_effect(TriggerEffectConfig::Continuous { start: 40, force: 0 })[0],
            0x05
        );
        assert_eq!(
            encode_trigger_effect(TriggerEffectConfig::Section {
                start: 10,
                end: 90,
                force: 0
            })[0],
            0x05
        );
        assert_eq!(
            encode_trigger_effect(TriggerEffectConfig::SlopeFeedback {
                start_zone: 2,
                end_zone: 8,
                start_strength: 0,
                end_strength: 0,
            })[0],
            0x05
        );
        assert_eq!(
            encode_trigger_effect(TriggerEffectConfig::Bow {
                start_zone: 2,
                end_zone: 6,
                strength: 0,
                snap_force: 4,
            })[0],
            0x05
        );
        assert_eq!(
            encode_trigger_effect(TriggerEffectConfig::Weapon {
                start_zone: 3,
                end_zone: 6,
                strength: 0,
            })[0],
            0x05
        );
        assert_eq!(
            encode_trigger_effect(TriggerEffectConfig::Galloping {
                start_zone: 1,
                end_zone: 7,
                first_foot: 2,
                second_foot: 5,
                frequency: 0,
            })[0],
            0x05
        );
        assert_eq!(
            encode_trigger_effect(TriggerEffectConfig::Machine {
                start_zone: 2,
                end_zone: 8,
                amplitude_a: 0,
                amplitude_b: 0,
                frequency: 20,
                period: 4,
            })[0],
            0x05
        );
        assert_eq!(
            encode_trigger_effect(TriggerEffectConfig::Machine {
                start_zone: 2,
                end_zone: 8,
                amplitude_a: 3,
                amplitude_b: 7,
                frequency: 0,
                period: 4,
            })[0],
            0x05
        );

        assert_eq!(
            encode_trigger_effect(TriggerEffectConfig::Continuous {
                start: 40,
                force: 200
            })[0..3],
            [0x01, 40, 200]
        );
        assert_eq!(
            encode_trigger_effect(TriggerEffectConfig::Vibration {
                frequency: 12,
                force: 180,
                start: 50
            })[0..4],
            [0x06, 12, 180, 50]
        );
        let slope = encode_trigger_effect(TriggerEffectConfig::SlopeFeedback {
            start_zone: 2,
            end_zone: 8,
            start_strength: 2,
            end_strength: 8,
        });
        assert_eq!(slope[0], 0x21);
        assert_eq!(
            encode_trigger_effect(TriggerEffectConfig::Galloping {
                start_zone: 1,
                end_zone: 7,
                first_foot: 2,
                second_foot: 5,
                frequency: 10
            })[0],
            0x23
        );
        assert_eq!(
            encode_trigger_effect(TriggerEffectConfig::Machine {
                start_zone: 2,
                end_zone: 8,
                amplitude_a: 3,
                amplitude_b: 7,
                frequency: 20,
                period: 4
            })[0],
            0x27
        );
    }

    #[test]
    fn dualsense_0x32_0x35_0x36_respect_audio_contract_and_rolling_seq() {
        let state = [0u8; DS5_SET_STATE_LEN];
        let haptics = [0x10u8; DS5_HAPTICS_PAYLOAD_LEN];
        let opus = [0x42u8; DS5_OPUS_PAYLOAD_LEN];

        let mut h_rep = [0u8; DS5_BT_HAPTICS_LEN];
        build_dualsense_bt_haptics_report(
            2,
            5,
            DualSenseAudioContract::Ds4WindowsV5,
            &haptics,
            &mut h_rep,
        );
        assert_eq!(h_rep[5], 0x80);
        assert!(validate_bt_output_crc32(&h_rep));

        let mut a_rep = [0u8; DS5_BT_SPEAKER_LEN];
        assert!(build_dualsense_bt_audio_report(
            3,
            6,
            DualSenseAudioContract::Ds4WindowsV5,
            BluetoothAudioDestination::DualSenseSpeaker,
            false,
            &opus,
            &mut a_rep,
        ));
        assert_eq!(a_rep[5], 0x80);
        assert!(validate_bt_output_crc32(&a_rep));

        let mut rep = [0u8; DS5_BT_COMBINED_LEN];
        assert!(build_dualsense_bt_combined_report(
            0x0F,
            99,
            DualSenseAudioContract::Ds4WindowsV5,
            BluetoothAudioDestination::DualSenseHeadset,
            true,
            &state,
            &haptics,
            Some(&opus),
            &mut rep,
        ));
        assert_eq!(rep[0], 0x36);
        assert_eq!(rep[1], 0xF0);
        assert_eq!(rep[4], 0xFF);
        assert_eq!(rep[5], 0x80);
        assert_eq!(rep[142], 0x96);
        assert_eq!(rep[143], 200);
        assert!(validate_bt_output_crc32(&rep));

        assert!(restamp_dualsense_bt_sequence(&mut rep, 0x00));
        assert_eq!(rep[1], 0x00);
        assert!(validate_bt_output_crc32(&rep));
    }

    #[test]
    fn feature_bt_mac_and_firmware_validate_bt_crc_and_reject_erased_flash() {
        // Synthetic locally administered RFC 5342 MAC: 02:00:00:00:00:01
        let mut rep = [0u8; 20];
        rep[0] = 0x09;
        rep[1..7].copy_from_slice(&[0x01, 0x00, 0x00, 0x00, 0x00, 0x02]);
        // USB accepts without BT CRC
        assert_eq!(
            parse_controller_bt_mac(&rep, false),
            Some([0x02, 0x00, 0x00, 0x00, 0x00, 0x01])
        );
        // BT rejects missing/bad CRC
        assert_eq!(parse_controller_bt_mac(&rep, true), None);
        write_bt_crc32(BT_CRC_SEED_FEATURE, &mut rep).unwrap();
        assert_eq!(
            parse_controller_bt_mac(&rep, true),
            Some([0x02, 0x00, 0x00, 0x00, 0x00, 0x01])
        );

        rep[1..7].fill(0xFF);
        write_bt_crc32(BT_CRC_SEED_FEATURE, &mut rep).unwrap();
        assert_eq!(parse_controller_bt_mac(&rep, true), None);

        // DualSense Feature 0x20 requires 0xA3 CRC on BT
        let mut fw = [0u8; 64];
        fw[0] = 0x20;
        fw[44..46].copy_from_slice(&0x0641u16.to_le_bytes());
        assert!(parse_dualsense_firmware_info(&fw, false).is_some());
        assert!(parse_dualsense_firmware_info(&fw, true).is_none());
        write_bt_crc32(BT_CRC_SEED_FEATURE, &mut fw).unwrap();
        assert_eq!(
            parse_dualsense_firmware_info(&fw, true)
                .unwrap()
                .update_version,
            0x0641
        );
    }

    #[test]
    fn imu_calibration_rejects_bad_id_bad_crc_and_out_of_range_sensitivities() {
        let zeros = [0u8; 41];
        assert!(parse_imu_calibration(&zeros, false, true).is_none());

        // DualSense rejects report ID 0x02
        let mut rep02 = [0u8; 37];
        rep02[0] = 0x02;
        assert!(parse_imu_calibration(&rep02, true, false).is_none());

        // Valid DS4 BT 0x05 (interleaved)
        let mut rep = [0u8; 41];
        rep[0] = 0x05;
        let put = |b: &mut [u8], off: usize, v: i16| {
            b[off..off + 2].copy_from_slice(&v.to_le_bytes());
        };
        put(&mut rep, 7, 9000);
        put(&mut rep, 9, -9000);
        put(&mut rep, 11, 9000);
        put(&mut rep, 13, -9000);
        put(&mut rep, 15, 9000);
        put(&mut rep, 17, -9000);
        put(&mut rep, 19, 540);
        put(&mut rep, 21, 540);
        put(&mut rep, 23, 8192);
        put(&mut rep, 25, -8192);
        put(&mut rep, 27, 8192);
        put(&mut rep, 29, -8192);
        put(&mut rep, 31, 8192);
        put(&mut rep, 33, -8192);
        write_bt_crc32(BT_CRC_SEED_FEATURE, &mut rep).unwrap();

        let cal = parse_imu_calibration(&rep, false, true).expect("DS4 BT 0x05 valid");
        assert!(cal.valid);
        assert!(cal.gyro_scale[1] > 0.0);

        // Extreme implausible gyro scale (> 1.0 dps/LSB) rejected fail-closed
        put(&mut rep, 7, 2);
        put(&mut rep, 9, -2);
        write_bt_crc32(BT_CRC_SEED_FEATURE, &mut rep).unwrap();
        assert!(parse_imu_calibration(&rep, false, true).is_none());
    }

    #[test]
    fn ds4_bt_control_keeps_rumble_and_flash_valid_bits_on_stop() {
        let mut out = [0u8; DS4_BT_AUDIO_CONTROL_LEN];
        build_ds4_bt_control_report(0, 0, LedConfig::default(), Ds4AudioOverlay::default(), &mut out);
        assert_ne!(out[3] & 0x01, 0);
        assert_ne!(out[3] & 0x04, 0);
        assert!(validate_bt_output_crc32(&out));
    }

    #[test]
    fn dualsense_audio_only_prime_excludes_rumble_emu_bits() {
        let params = DualSenseOutputParams {
            transport: ControllerTransport::Bluetooth,
            rumble_right: 0,
            rumble_left: 0,
            improved_rumble_emu: true,
            haptic_lpf: false,
            haptic_power_reduction: 0,
            trigger_power_reduction: 0,
            trigger_left: TriggerEffectConfig::Off,
            trigger_right: TriggerEffectConfig::Off,
            leds: LedConfig::default(),
            audio_route: AudioRouteTarget::ForceSpeaker,
            jack_headphones_plugged: false,
            speaker_volume_pct: 85,
            headphone_volume_pct: 75,
            mic_volume_pct: 75,
            speaker_preamp: 2,
            mic_muted: true,
            all_audio_muted: false,
            audio_contract: DualSenseAudioContract::DualSenseClient,
            host_timestamp: 0,
        };
        let mut st = [0u8; DS5_SET_STATE_LEN];
        build_dualsense_set_state(&params, DualSenseDirtyFlags::audio_only(), &mut st);
        assert_eq!(st[0], 0xB0);
        assert_eq!(st[1], 0x82);
        assert_eq!(st[7], 0x30);
    }

    #[test]
    fn dualsense_motor_power_reduction_and_mic_gain_registers_encode_cleanly() {
        let params = DualSenseOutputParams {
            haptic_power_reduction: 3,  // upper nibble -> 0x30
            trigger_power_reduction: 5, // lower nibble -> 0x05 => 0x35
            mic_volume_pct: 100,        // -> 0x64
            ..Default::default()
        };
        let mut st = [0u8; DS5_SET_STATE_LEN];
        let dirty = DualSenseDirtyFlags {
            motor_power: true,
            mic_vol: true,
            ..Default::default()
        };
        build_dualsense_set_state(&params, dirty, &mut st);
        assert_ne!(st[1] & valid_flag1::ALLOW_MOTOR_POWER, 0);
        assert_eq!(st[36], 0x35);
        assert_ne!(st[0] & valid_flag0::ALLOW_MIC_VOLUME, 0);
        assert_eq!(st[6], 0x64);
    }
}
