//! Physical Microsoft Xbox One / Series X|S / Wired 360 Controller Hub integration.
//!
//! Zero-loop guarantee:
//! - Discovers physical `VID 0x045E` Xbox hardware via SetupAPI `DIGCF_PRESENT | DIGCF_ALLCLASSES`
//!   filtered by 16-level `CM_Get_Parent` ancestor verification + `DEVPKEY_Device_ContainerId`
//!   deduplication -> hard physical-count cap (`0` physical `ContainerId`s == `0` XInput slots).
//! - Synchronizes XInput enumeration against ViGEmBus virtual Xbox 360 targets via `XINPUT_ENUM_GATE`
//!   and `VIGEM_OWNED_XINPUT_MASK` so PulsePad NEVER attaches to its own virtual Xbox 360 controller.

use crate::hid::{
    OwnedDevInfo, format_guid_braced, is_physical_devinst, read_dev_container_id,
    read_dev_instance_id,
};
use parking_lot::Mutex;
use pulsepad_core::{
    ControllerGeneration, ControllerInputState, ControllerModel, ControllerTransport, MICROSOFT_VID,
    PID_XBOX_WIRELESS_ADAPTER_V1, PID_XBOX_WIRELESS_ADAPTER_V2, ReportCompleteness, TouchContact,
    buttons, jack_flags,
};
use std::collections::HashSet;
use std::sync::atomic::{AtomicU8, Ordering};
use windows::Win32::Devices::DeviceAndDriverInstallation::{
    DIGCF_ALLCLASSES, DIGCF_PRESENT, SP_DEVINFO_DATA, SetupDiEnumDeviceInfo, SetupDiGetClassDevsW,
};
use windows::Win32::UI::Input::XboxController::{
    BATTERY_DEVTYPE_GAMEPAD, BATTERY_LEVEL_EMPTY, BATTERY_LEVEL_FULL, BATTERY_LEVEL_LOW,
    BATTERY_LEVEL_MEDIUM, BATTERY_TYPE_DISCONNECTED, BATTERY_TYPE_UNKNOWN, BATTERY_TYPE_WIRED,
    XINPUT_BATTERY_INFORMATION, XINPUT_GAMEPAD_A, XINPUT_GAMEPAD_B, XINPUT_GAMEPAD_BACK,
    XINPUT_GAMEPAD_DPAD_DOWN, XINPUT_GAMEPAD_DPAD_LEFT, XINPUT_GAMEPAD_DPAD_RIGHT,
    XINPUT_GAMEPAD_DPAD_UP, XINPUT_GAMEPAD_LEFT_SHOULDER, XINPUT_GAMEPAD_LEFT_THUMB,
    XINPUT_GAMEPAD_RIGHT_SHOULDER, XINPUT_GAMEPAD_RIGHT_THUMB, XINPUT_GAMEPAD_START,
    XINPUT_GAMEPAD_X, XINPUT_GAMEPAD_Y, XINPUT_STATE, XINPUT_VIBRATION,
    XInputGetBatteryInformation, XInputGetState, XInputSetState,
};
use windows::core::GUID;

/// Global mutual-exclusion gate synchronizing physical Xbox discovery against ViGEm X360 plug/unplug.
pub static XINPUT_ENUM_GATE: Mutex<()> = Mutex::new(());

/// Bitmask (`bits 0..=3`) of XInput user indices owned by PulsePad's own ViGEmBus Xbox 360 targets.
pub static VIGEM_OWNED_XINPUT_MASK: AtomicU8 = AtomicU8::new(0);

/// Physical Microsoft Xbox controller discovered via PnP + unowned XInput index.
#[derive(Clone, Debug)]
pub struct DiscoveredXboxController {
    pub xinput_index: u32,
    pub device_path: String,
    pub instance_id: String,
    pub container_id: Option<GUID>,
    pub model: ControllerModel,
    pub transport: ControllerTransport,
    pub vid: u16,
    pub pid: u16,
}

#[derive(Clone, Debug)]
struct PhysicalXboxPnp {
    instance_id: String,
    container_id: Option<GUID>,
    model: ControllerModel,
    transport: ControllerTransport,
    pid: u16,
}

/// Parse `VID_XXXX`/`PID_XXXX` or BLE `VID&02XXXX`/`PID&XXXX` from a Windows PnP Device Instance ID.
pub fn parse_vid_pid_from_instance_id(instance_id: &str) -> Option<(u16, u16)> {
    let upper = instance_id.to_ascii_uppercase();
    let mut vid: Option<u16> = None;
    let mut pid: Option<u16> = None;

    for tok in upper.split(['\\', '&', '#']) {
        if let Some(hex) = tok.strip_prefix("VID_")
            && hex.len() >= 4
        {
            vid = u16::from_str_radix(&hex[..4], 16).ok();
        } else if let Some(hex) = tok.strip_prefix("PID_")
            && hex.len() >= 4
        {
            pid = u16::from_str_radix(&hex[..4], 16).ok();
        }
    }
    // BLE HID form: `VID&02045E_PID&0B13`
    if vid.is_none()
        && let Some(pos) = upper.find("VID&")
    {
        let rest = &upper[pos + 4..];
        let hex: String = rest.chars().take_while(|c| c.is_ascii_hexdigit()).collect();
        if hex.len() >= 4 {
            vid = u16::from_str_radix(&hex[hex.len() - 4..], 16).ok();
        }
    }
    if pid.is_none()
        && let Some(pos) = upper.find("PID&")
    {
        let rest = &upper[pos + 4..];
        let hex: String = rest.chars().take_while(|c| c.is_ascii_hexdigit()).collect();
        if hex.len() >= 4 {
            pid = u16::from_str_radix(&hex[..4], 16).ok();
        }
    }
    Some((vid?, pid?))
}

fn enumerate_physical_xbox_pnp() -> Vec<PhysicalXboxPnp> {
    let Ok(dev_info_raw) =
        (unsafe { SetupDiGetClassDevsW(None, None, None, DIGCF_PRESENT | DIGCF_ALLCLASSES) })
    else {
        return Vec::new();
    };
    let dev_info = OwnedDevInfo(dev_info_raw);
    let mut seen_containers: HashSet<u128> = HashSet::new();
    let mut seen_fallback_keys: HashSet<String> = HashSet::new();
    let mut found = Vec::new();

    let mut idx = 0u32;
    loop {
        let mut dev_data = SP_DEVINFO_DATA {
            cbSize: std::mem::size_of::<SP_DEVINFO_DATA>() as u32,
            ..Default::default()
        };
        if unsafe { SetupDiEnumDeviceInfo(dev_info.0, idx, &mut dev_data) }.is_err() {
            break;
        }
        idx += 1;

        let instance_id = read_dev_instance_id(dev_info.0, &dev_data);
        if instance_id.is_empty() {
            continue;
        }
        let Some((vid, pid)) = parse_vid_pid_from_instance_id(&instance_id) else {
            continue;
        };
        if vid != MICROSOFT_VID {
            continue;
        }
        let model = ControllerModel::from_vid_pid(vid, pid);
        if !model.is_xbox() {
            continue;
        }
        if !is_physical_devinst(dev_data.DevInst) {
            continue;
        }

        let container_id = read_dev_container_id(dev_info.0, &dev_data);
        if let Some(cid) = container_id {
            if !seen_containers.insert(cid.to_u128()) {
                continue;
            }
        } else {
            let key = instance_id.to_ascii_uppercase();
            if !seen_fallback_keys.insert(key) {
                continue;
            }
        }

        let upper = instance_id.to_ascii_uppercase();
        let is_wireless_adapter =
            pid == PID_XBOX_WIRELESS_ADAPTER_V1 || pid == PID_XBOX_WIRELESS_ADAPTER_V2;
        let transport = if is_wireless_adapter || upper.contains("BTH") || upper.contains("{00001812-") {
            ControllerTransport::Bluetooth
        } else {
            ControllerTransport::Usb
        };

        found.push(PhysicalXboxPnp {
            instance_id,
            container_id,
            model,
            transport,
            pid,
        });
    }
    found
}

/// Snapshot bitmask (`bits 0..=3`) of currently responsive XInput user indices.
pub fn snapshot_active_xinput_mask() -> u8 {
    let mut mask = 0u8;
    for idx in 0..4u32 {
        let mut st = XINPUT_STATE::default();
        if unsafe { XInputGetState(idx, &mut st) } == 0 {
            mask |= 1u8 << idx;
        }
    }
    mask
}

/// Enumerate connected physical Xbox controllers bounded strictly by physical PnP `ContainerId` count
/// (with multi-pad expansion when an Xbox Wireless Adapter dongle hosts 2-4 simultaneous wireless pads)
/// and excluding all XInput indices owned by PulsePad's own ViGEmBus targets.
pub fn enumerate_physical_xbox_controllers() -> Vec<DiscoveredXboxController> {
    // Hold `XINPUT_ENUM_GATE` across XInput slot inspection + PnP pairing so a concurrent ViGEm
    // Xbox 360 plug/unplug can never race between `free_indices` and `enumerate_physical_xbox_pnp`.
    let _gate = XINPUT_ENUM_GATE.lock();
    let owned = VIGEM_OWNED_XINPUT_MASK.load(Ordering::Acquire);
    let mut free_indices = Vec::new();
    for idx in 0..4u32 {
        if (owned & (1u8 << idx)) != 0 {
            continue;
        }
        let mut st = XINPUT_STATE::default();
        if unsafe { XInputGetState(idx, &mut st) } == 0 {
            free_indices.push(idx);
        }
    }
    if free_indices.is_empty() {
        return Vec::new();
    }

    let pnp_list = enumerate_physical_xbox_pnp();
    if pnp_list.is_empty() {
        return Vec::new();
    }

    // One Xbox Wireless Adapter (`0x02E6` / `0x02FE`) can host up to 4 concurrent wireless pads
    // sharing one USB ContainerId; pair direct USB/BT pads first, then assign remaining unowned
    // XInput slots to the physical wireless adapter if present.
    let wireless_adapter = pnp_list
        .iter()
        .find(|p| p.pid == PID_XBOX_WIRELESS_ADAPTER_V1 || p.pid == PID_XBOX_WIRELESS_ADAPTER_V2)
        .cloned();
    let direct_pads: Vec<PhysicalXboxPnp> = pnp_list
        .into_iter()
        .filter(|p| p.pid != PID_XBOX_WIRELESS_ADAPTER_V1 && p.pid != PID_XBOX_WIRELESS_ADAPTER_V2)
        .collect();

    let mut out = Vec::new();
    let mut idx_iter = free_indices.into_iter();
    for pnp in direct_pads {
        let Some(xidx) = idx_iter.next() else {
            break;
        };
        let device_path = if let Some(ref cid) = pnp.container_id {
            format!("XINPUT#CID#{}", format_guid_braced(cid))
        } else {
            format!("XINPUT#{xidx}#{}", pnp.instance_id)
        };
        out.push(DiscoveredXboxController {
            xinput_index: xidx,
            device_path,
            instance_id: pnp.instance_id,
            container_id: pnp.container_id,
            model: pnp.model,
            transport: pnp.transport,
            vid: MICROSOFT_VID,
            pid: pnp.pid,
        });
    }
    if let Some(adapter) = wireless_adapter {
        for xidx in idx_iter {
            let device_path = format!("XINPUT#ADAPTER#{xidx}#{}", adapter.instance_id);
            out.push(DiscoveredXboxController {
                xinput_index: xidx,
                device_path,
                instance_id: adapter.instance_id.clone(),
                container_id: adapter.container_id,
                model: adapter.model,
                transport: ControllerTransport::Bluetooth,
                vid: MICROSOFT_VID,
                pid: adapter.pid,
            });
        }
    }
    out
}

/// Poll one XInput state frame and normalize it into PulsePad's canonical HID-space `ControllerInputState`
/// (negating XInput `+Y UP` sticks to HID `+Y DOWN` so downstream stick tuning and visualizers are uniform).
pub fn poll_xinput_state(
    user_idx: u32,
    model: ControllerModel,
    transport: ControllerTransport,
    generation: ControllerGeneration,
    battery_pct: u8,
    charging_state: u8,
) -> Option<ControllerInputState> {
    if user_idx >= 4 {
        return None;
    }
    let mut xstate = XINPUT_STATE::default();
    if unsafe { XInputGetState(user_idx, &mut xstate) } != 0 {
        return None;
    }
    let g = xstate.Gamepad;
    let wb = g.wButtons.0;
    let mut btn = 0u32;
    if (wb & XINPUT_GAMEPAD_DPAD_UP.0) != 0 { btn |= buttons::DPAD_UP; }
    if (wb & XINPUT_GAMEPAD_DPAD_DOWN.0) != 0 { btn |= buttons::DPAD_DOWN; }
    if (wb & XINPUT_GAMEPAD_DPAD_LEFT.0) != 0 { btn |= buttons::DPAD_LEFT; }
    if (wb & XINPUT_GAMEPAD_DPAD_RIGHT.0) != 0 { btn |= buttons::DPAD_RIGHT; }
    if (wb & XINPUT_GAMEPAD_START.0) != 0 { btn |= buttons::OPTIONS; }
    if (wb & XINPUT_GAMEPAD_BACK.0) != 0 { btn |= buttons::SHARE_CREATE; }
    if (wb & XINPUT_GAMEPAD_LEFT_THUMB.0) != 0 { btn |= buttons::L3; }
    if (wb & XINPUT_GAMEPAD_RIGHT_THUMB.0) != 0 { btn |= buttons::R3; }
    if (wb & XINPUT_GAMEPAD_LEFT_SHOULDER.0) != 0 { btn |= buttons::L1; }
    if (wb & XINPUT_GAMEPAD_RIGHT_SHOULDER.0) != 0 { btn |= buttons::R1; }
    if (wb & XINPUT_GAMEPAD_A.0) != 0 { btn |= buttons::CROSS; }
    if (wb & XINPUT_GAMEPAD_B.0) != 0 { btn |= buttons::CIRCLE; }
    if (wb & XINPUT_GAMEPAD_X.0) != 0 { btn |= buttons::SQUARE; }
    if (wb & XINPUT_GAMEPAD_Y.0) != 0 { btn |= buttons::TRIANGLE; }
    if g.bLeftTrigger > 20 { btn |= buttons::L2_DIGITAL; }
    if g.bRightTrigger > 20 { btn |= buttons::R2_DIGITAL; }

    let (lx, ly) = xinput_thumb_to_hid_u8(g.sThumbLX, g.sThumbLY);
    let (rx, ry) = xinput_thumb_to_hid_u8(g.sThumbRX, g.sThumbRY);
    let jflags = if transport == ControllerTransport::Usb {
        jack_flags::USB_CABLE_POWER
    } else {
        0
    };

    Some(ControllerInputState {
        model,
        transport,
        generation,
        completeness: ReportCompleteness::Full,
        buttons: btn,
        lx,
        ly,
        rx,
        ry,
        l2: g.bLeftTrigger,
        r2: g.bRightTrigger,
        gyro: [0; 3],
        accel: [0; 3],
        sensor_timestamp: xstate.dwPacketNumber,
        temperature_raw: 0,
        battery_percent: battery_pct,
        charging_state,
        jack_status: jflags,
        trigger_status_l: 0,
        trigger_status_r: 0,
        touches: [TouchContact::default(); 2],
    })
}

/// Convert signed XInput thumbstick `(x, y)` (`+Y UP`) into canonical HID `0..=255` (`+Y DOWN`).
#[inline]
pub fn xinput_thumb_to_hid_u8(x: i16, y: i16) -> (u8, u8) {
    let hx = ((x as i32 + 32768) >> 8).clamp(0, 255) as u8;
    let hy = ((32767 - y as i32) >> 8).clamp(0, 255) as u8;
    (hx, hy)
}

/// Query Xbox gamepad battery percentage and charging state (`0=discharging, 1=charging/wired, 2=full, 3=unknown`).
pub fn poll_xinput_battery(user_idx: u32) -> (u8, u8) {
    if user_idx >= 4 {
        return (0, 3);
    }
    let mut info = XINPUT_BATTERY_INFORMATION::default();
    if unsafe { XInputGetBatteryInformation(user_idx, BATTERY_DEVTYPE_GAMEPAD, &mut info) } != 0 {
        return (0, 3);
    }
    if info.BatteryType == BATTERY_TYPE_DISCONNECTED || info.BatteryType == BATTERY_TYPE_UNKNOWN {
        return (0, 3);
    }
    if info.BatteryType == BATTERY_TYPE_WIRED {
        return (100, 2);
    }
    let pct = match info.BatteryLevel {
        BATTERY_LEVEL_EMPTY => 10,
        BATTERY_LEVEL_LOW => 30,
        BATTERY_LEVEL_MEDIUM => 65,
        BATTERY_LEVEL_FULL => 100,
        _ => 0,
    };
    (pct, 0)
}

/// Drive Xbox ERM vibration motors (`0..=255` mapped linearly to `0..=65535`).
pub fn set_xinput_rumble(user_idx: u32, left_heavy: u8, right_fast: u8) -> bool {
    if user_idx >= 4 {
        return false;
    }
    let vib = XINPUT_VIBRATION {
        wLeftMotorSpeed: (left_heavy as u16) * 257,
        wRightMotorSpeed: (right_fast as u16) * 257,
    };
    unsafe { XInputSetState(user_idx, &vib) == 0 }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn xinput_thumb_y_axis_negates_cleanly_to_hid_space() {
        assert_eq!(xinput_thumb_to_hid_u8(0, 32767), (128, 0)); // Full UP -> HID Y=0
        assert_eq!(xinput_thumb_to_hid_u8(0, -32768), (128, 255)); // Full DOWN -> HID Y=255
        assert_eq!(xinput_thumb_to_hid_u8(-32768, 0), (0, 127)); // Full LEFT -> HID X=0
        assert_eq!(xinput_thumb_to_hid_u8(32767, 0), (255, 127)); // Full RIGHT -> HID X=255
    }

    #[test]
    fn parses_usb_and_ble_xbox_vid_pid_instance_ids() {
        assert_eq!(
            parse_vid_pid_from_instance_id(r"USB\VID_045E&PID_0B12\3035373530"),
            Some((0x045E, 0x0B12))
        );
        assert_eq!(
            parse_vid_pid_from_instance_id(
                r"BTHLEDEVICE\{00001812-0000-1000-8000-00805F9B34FB}_DEV_VID&02045E_PID&0B13\8&1234"
            ),
            Some((0x045E, 0x0B13))
        );
    }
}
