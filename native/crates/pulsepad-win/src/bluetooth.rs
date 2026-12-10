//! Un-elevated Windows 1-Click Self-Healing Bluetooth Manager for PlayStation & Xbox gamepads.
//!
//! Bluetooth safety and resource invariants:
//! - RAII radio & device-enumeration guards (zero HANDLE leaks on any error path).
//! - Class-of-Device (`Major == 0x05`, not Keyboard/Mouse, `Minor in {1, 2}`) + verified-gamepad
//!   MAC cache gating every `self_heal_connect_bt` / `disconnect_power_off_bt` call so Audio
//!   headsets (e.g. Sony WH-1000XM4), Keyboards, and Mice always fail closed.
//! - Zero `BTHPORT` SYSTEM registry mutations.

use parking_lot::Mutex;
use std::collections::HashSet;
use std::ffi::c_void;
use std::sync::LazyLock;
use std::time::Duration;
use windows::Win32::Devices::Bluetooth::{
    BLUETOOTH_ADDRESS, BLUETOOTH_DEVICE_INFO, BLUETOOTH_DEVICE_SEARCH_PARAMS,
    BLUETOOTH_FIND_RADIO_PARAMS, BLUETOOTH_SERVICE_DISABLE, BLUETOOTH_SERVICE_ENABLE,
    BluetoothAuthenticateDeviceEx, BluetoothFindDeviceClose, BluetoothFindFirstDevice,
    BluetoothFindFirstRadio, BluetoothFindNextDevice, BluetoothFindNextRadio,
    BluetoothFindRadioClose, BluetoothGetDeviceInfo, BluetoothRemoveDevice,
    BluetoothSetServiceState, HBLUETOOTH_DEVICE_FIND, HBLUETOOTH_RADIO_FIND,
    MITMProtectionNotRequired,
};
use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::System::IO::DeviceIoControl;
use windows::core::GUID;

/// Standard Bluetooth HID Service Class UUID `{00001124-0000-1000-8000-00805F9B34FB}`.
const HID_SERVICE_CLASS_UUID: GUID = GUID::from_u128(0x00001124_0000_1000_8000_00805F9B34FB);

/// Win32 Bluetooth IOCTL to cleanly tear down an active ACL link and power off a gamepad.
const IOCTL_BTH_DISCONNECT_DEVICE: u32 = 0x0041_000C;

/// Cache of MAC addresses verified as supported gamepads via `list_bt_controllers` or active HID slots.
static VERIFIED_GAMEPAD_MACS: LazyLock<Mutex<HashSet<[u8; 6]>>> =
    LazyLock::new(|| Mutex::new(HashSet::new()));

struct OwnedRadio(HANDLE);

impl Drop for OwnedRadio {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            let _ = unsafe { CloseHandle(self.0) };
        }
    }
}

struct OwnedRadioFind(HBLUETOOTH_RADIO_FIND);

impl Drop for OwnedRadioFind {
    fn drop(&mut self) {
        let _ = unsafe { BluetoothFindRadioClose(self.0) };
    }
}

struct OwnedDeviceFind(HBLUETOOTH_DEVICE_FIND);

impl Drop for OwnedDeviceFind {
    fn drop(&mut self) {
        let _ = unsafe { BluetoothFindDeviceClose(self.0) };
    }
}

/// Discovered or paired Bluetooth gamepad candidate exposed to the Flutter UI.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BtControllerCandidate {
    pub address_u64: u64,
    pub mac_bytes: [u8; 6],
    pub name: String,
    pub connected: bool,
    pub remembered: bool,
    pub authenticated: bool,
}

impl BtControllerCandidate {
    pub fn mac_string(&self) -> String {
        format!(
            "{:02X}:{:02X}:{:02X}:{:02X}:{:02X}:{:02X}",
            self.mac_bytes[0],
            self.mac_bytes[1],
            self.mac_bytes[2],
            self.mac_bytes[3],
            self.mac_bytes[4],
            self.mac_bytes[5]
        )
    }
}

/// Register a MAC observed on an attached physical HID/Xbox controller as a verified gamepad.
pub fn register_verified_gamepad_mac(mac: [u8; 6]) {
    if mac != [0u8; 6] && mac != [0xFFu8; 6] {
        let mut cache = VERIFIED_GAMEPAD_MACS.lock();
        if cache.len() < 64 {
            cache.insert(mac);
        }
    }
}

/// Convert a Windows `BLUETOOTH_ADDRESS.ullLong` (little-endian 6 bytes) to big-endian display bytes.
pub fn u64_to_mac_bytes(addr: u64) -> [u8; 6] {
    let le = addr.to_le_bytes();
    [le[5], le[4], le[3], le[2], le[1], le[0]]
}

/// Convert big-endian display MAC bytes back to Windows `BLUETOOTH_ADDRESS.ullLong`.
pub fn mac_bytes_to_u64(mac: [u8; 6]) -> u64 {
    u64::from_le_bytes([mac[5], mac[4], mac[3], mac[2], mac[1], mac[0], 0, 0])
}

/// Returns true iff the Bluetooth Class-of-Device (`ulClassofDevice`) identifies a Peripheral
/// (`Major == 0x05`) Joystick (`Minor == 1`) or Gamepad (`Minor == 2`) and NOT a Keyboard or Mouse.
pub const fn is_gamepad_bt_cod(cod: u32) -> bool {
    let major = (cod >> 8) & 0x1F;
    let peripheral_kbd_mouse = (cod >> 2) & 0x30;
    let minor_low = (cod >> 2) & 0x0F;
    major == 0x05 && peripheral_kbd_mouse == 0 && (minor_low == 1 || minor_low == 2)
}

/// Returns true if the Bluetooth device name matches a supported PlayStation or Xbox controller.
pub fn is_supported_gamepad_bt_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.contains("dualsense")
        || lower == "wireless controller"
        || lower.contains("dualshock")
        || lower.contains("xbox wireless controller")
        || lower.contains("xbox elite")
        || lower.contains("xbox adaptive")
}

/// Backwards-compatible alias for `is_supported_gamepad_bt_name`.
pub fn is_playstation_bt_name(name: &str) -> bool {
    is_supported_gamepad_bt_name(name)
}

fn enumerate_all_radios() -> Vec<OwnedRadio> {
    let mut radios = Vec::new();
    let radio_params = BLUETOOTH_FIND_RADIO_PARAMS {
        dwSize: std::mem::size_of::<BLUETOOTH_FIND_RADIO_PARAMS>() as u32,
    };
    let mut radio = HANDLE::default();
    let Ok(radio_find_raw) = (unsafe { BluetoothFindFirstRadio(&radio_params, &mut radio) }) else {
        return radios;
    };
    let radio_find = OwnedRadioFind(radio_find_raw);
    radios.push(OwnedRadio(radio));
    loop {
        let mut next = HANDLE::default();
        if unsafe { BluetoothFindNextRadio(radio_find.0, &mut next) }.is_ok() {
            radios.push(OwnedRadio(next));
        } else {
            break;
        }
    }
    radios
}

/// Enumerate paired & nearby supported gamepads across ALL local Bluetooth radios, caching
/// verified gamepad MACs so 1-click first-time pairing succeeds while non-gamepads fail closed.
pub fn list_bt_controllers(issue_inquiry: bool) -> Result<Vec<BtControllerCandidate>, String> {
    let mut results: Vec<BtControllerCandidate> = Vec::new();
    let radios = enumerate_all_radios();
    if radios.is_empty() {
        return Ok(results);
    }

    for radio in &radios {
        let search_params = BLUETOOTH_DEVICE_SEARCH_PARAMS {
            dwSize: std::mem::size_of::<BLUETOOTH_DEVICE_SEARCH_PARAMS>() as u32,
            fReturnAuthenticated: true.into(),
            fReturnRemembered: true.into(),
            fReturnUnknown: issue_inquiry.into(),
            fReturnConnected: true.into(),
            fIssueInquiry: issue_inquiry.into(),
            cTimeoutMultiplier: if issue_inquiry { 2 } else { 0 },
            hRadio: radio.0,
        };

        let mut info = BLUETOOTH_DEVICE_INFO {
            dwSize: std::mem::size_of::<BLUETOOTH_DEVICE_INFO>() as u32,
            ..Default::default()
        };

        if let Ok(dev_find_raw) = unsafe { BluetoothFindFirstDevice(&search_params, &mut info) } {
            let dev_find = OwnedDeviceFind(dev_find_raw);
            loop {
                let name = utf16_null_to_string(&info.szName);
                let cod_ok = info.ulClassofDevice == 0 || is_gamepad_bt_cod(info.ulClassofDevice);
                if is_supported_gamepad_bt_name(&name) && cod_ok {
                    let addr_u64 = unsafe { info.Address.Anonymous.ullLong };
                    let mac = u64_to_mac_bytes(addr_u64);
                    register_verified_gamepad_mac(mac);
                    if !results.iter().any(|c| c.address_u64 == addr_u64) {
                        results.push(BtControllerCandidate {
                            address_u64: addr_u64,
                            mac_bytes: mac,
                            name,
                            connected: info.fConnected.as_bool(),
                            remembered: info.fRemembered.as_bool(),
                            authenticated: info.fAuthenticated.as_bool(),
                        });
                    }
                }
                info = BLUETOOTH_DEVICE_INFO {
                    dwSize: std::mem::size_of::<BLUETOOTH_DEVICE_INFO>() as u32,
                    ..Default::default()
                };
                if unsafe { BluetoothFindNextDevice(dev_find.0, &mut info) }.is_err() {
                    break;
                }
            }
        }
    }

    Ok(results)
}

fn validate_gamepad_mac(radios: &[OwnedRadio], mac: [u8; 6]) -> Result<(), String> {
    if mac == [0u8; 6] || mac == [0xFFu8; 6] {
        return Err("Refused Bluetooth action: invalid zero/broadcast MAC address.".into());
    }
    if VERIFIED_GAMEPAD_MACS.lock().contains(&mac) {
        return Ok(());
    }
    let mut bt_addr = BLUETOOTH_ADDRESS::default();
    bt_addr.Anonymous.ullLong = mac_bytes_to_u64(mac);
    for r in radios {
        let mut probe = BLUETOOTH_DEVICE_INFO {
            dwSize: std::mem::size_of::<BLUETOOTH_DEVICE_INFO>() as u32,
            Address: bt_addr,
            ..Default::default()
        };
        if unsafe { BluetoothGetDeviceInfo(Some(r.0), &mut probe) } == 0 {
            let name = utf16_null_to_string(&probe.szName);
            let cod_ok = probe.ulClassofDevice == 0 || is_gamepad_bt_cod(probe.ulClassofDevice);
            if cod_ok && is_supported_gamepad_bt_name(&name) {
                register_verified_gamepad_mac(mac);
                return Ok(());
            }
            return Err(format!(
                "Refused Bluetooth action: '{name}' (CoD 0x{:06X}) is not a supported gamepad.",
                probe.ulClassofDevice
            ));
        }
    }
    Err(
        "Refused Bluetooth action: device MAC not verified as a supported gamepad (run Scan first)."
            .into(),
    )
}

/// Self-healing 1-click Bluetooth Connect / Pair / Unstick action for a verified gamepad MAC.
pub fn self_heal_connect_bt(mac: [u8; 6], force_rebond: bool) -> Result<String, String> {
    let radios = enumerate_all_radios();
    if radios.is_empty() {
        return Err("No Bluetooth radio found on this PC.".into());
    }
    validate_gamepad_mac(&radios, mac)?;

    let addr_u64 = mac_bytes_to_u64(mac);
    let mut bt_addr = BLUETOOTH_ADDRESS::default();
    bt_addr.Anonymous.ullLong = addr_u64;

    let mut chosen_radio = radios[0].0;
    let mut info = BLUETOOTH_DEVICE_INFO {
        dwSize: std::mem::size_of::<BLUETOOTH_DEVICE_INFO>() as u32,
        Address: bt_addr,
        ..Default::default()
    };
    let mut already_bonded = false;
    for r in &radios {
        let mut probe = BLUETOOTH_DEVICE_INFO {
            dwSize: std::mem::size_of::<BLUETOOTH_DEVICE_INFO>() as u32,
            Address: bt_addr,
            ..Default::default()
        };
        if unsafe { BluetoothGetDeviceInfo(Some(r.0), &mut probe) } == 0 {
            chosen_radio = r.0;
            info = probe;
            already_bonded = info.fAuthenticated.as_bool() && info.fRemembered.as_bool();
            break;
        }
    }

    let mut msg = String::new();
    if force_rebond {
        let rm = unsafe { BluetoothRemoveDevice(&bt_addr) };
        msg.push_str(&format!("Cleared stale BT bond (code {rm}); "));
        already_bonded = false;
        std::thread::sleep(Duration::from_millis(250));
    }

    if !already_bonded {
        let auth = unsafe {
            BluetoothAuthenticateDeviceEx(
                None,
                Some(chosen_radio),
                &mut info,
                None,
                MITMProtectionNotRequired,
            )
        };
        if auth == 1244 {
            return Err(
                "Controller not in pairing mode (hold PS + Share/Create until lightbar double-flashes, then click Connect)."
                    .into(),
            );
        }
        if auth != 0 && auth != 183 {
            msg.push_str(&format!("Auth returned Win32 code {auth}; "));
        }
    }

    let _ = unsafe {
        BluetoothSetServiceState(
            Some(chosen_radio),
            &info,
            &HID_SERVICE_CLASS_UUID,
            BLUETOOTH_SERVICE_DISABLE,
        )
    };
    std::thread::sleep(Duration::from_millis(300));
    let en = unsafe {
        BluetoothSetServiceState(
            Some(chosen_radio),
            &info,
            &HID_SERVICE_CLASS_UUID,
            BLUETOOTH_SERVICE_ENABLE,
        )
    };
    if en == 0 {
        msg.push_str("HID service bound successfully.");
        Ok(msg)
    } else if en == 5 {
        Err("Windows requires Administrator elevation for Bluetooth HID service reset (run PulsePad Studio as Administrator, or pair/reconnect via Windows Bluetooth Settings).".into())
    } else {
        Err(format!("{msg}HID service bind returned Win32 code {en}."))
    }
}

/// 1-click clean Bluetooth disconnect & power-off via `IOCTL_BTH_DISCONNECT_DEVICE` for a verified gamepad MAC.
pub fn disconnect_power_off_bt(mac: [u8; 6]) -> Result<(), String> {
    let radios = enumerate_all_radios();
    if radios.is_empty() {
        return Err("No Bluetooth radio found.".into());
    }
    validate_gamepad_mac(&radios, mac)?;

    let addr_u64 = mac_bytes_to_u64(mac);
    let mut last_err = None;
    for radio in &radios {
        let mut bytes_returned = 0u32;
        let res = unsafe {
            DeviceIoControl(
                radio.0,
                IOCTL_BTH_DISCONNECT_DEVICE,
                Some(&addr_u64 as *const u64 as *const c_void),
                std::mem::size_of::<u64>() as u32,
                None,
                0,
                Some(&mut bytes_returned),
                None,
            )
        };
        match res {
            Ok(()) => return Ok(()),
            Err(e) => last_err = Some(format!("IOCTL_BTH_DISCONNECT_DEVICE failed: {e}")),
        }
    }

    Err(last_err.unwrap_or_else(|| "Bluetooth disconnect failed".into()))
}

fn utf16_null_to_string(buf: &[u16]) -> String {
    let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..len])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mac_u64_conversion_roundtrips() {
        let mac = [0x02, 0x00, 0x00, 0x00, 0x00, 0x01];
        let u = mac_bytes_to_u64(mac);
        assert_eq!(u64_to_mac_bytes(u), mac);
    }

    #[test]
    fn cod_and_name_filters_reject_audio_keyboard_mouse_and_accept_gamepads() {
        // DualSense / DS4 / Xbox Gamepad CoD = 0x002508 (Major=5 Peripheral, Minor=2 Gamepad)
        assert!(is_gamepad_bt_cod(0x002508));
        assert!(is_gamepad_bt_cod(0x000504)); // Minor=1 Joystick
        // Sony WH-1000XM4 Audio headset CoD = 0x240404 -> MUST REJECT!
        assert!(!is_gamepad_bt_cod(0x240404));
        // BT Keyboard CoD = 0x002540 -> MUST REJECT!
        assert!(!is_gamepad_bt_cod(0x002540));
        // BT Mouse CoD = 0x002580 -> MUST REJECT!
        assert!(!is_gamepad_bt_cod(0x002580));
        // BT Keyboard+Mouse Combo = 0x0025C0 -> MUST REJECT!
        assert!(!is_gamepad_bt_cod(0x0025C0));

        assert!(is_supported_gamepad_bt_name("DualSense Wireless Controller"));
        assert!(is_supported_gamepad_bt_name("DualSense Edge Wireless Controller"));
        assert!(is_supported_gamepad_bt_name("Wireless Controller"));
        assert!(is_supported_gamepad_bt_name("Xbox Wireless Controller"));
        assert!(!is_supported_gamepad_bt_name("WH-1000XM4"));
        assert!(!is_supported_gamepad_bt_name("Keychron K2"));
    }

    #[test]
    fn unverified_non_gamepad_mac_fails_closed() {
        let bogus = [0x02, 0xDE, 0xAD, 0xBE, 0xEF, 0x99];
        assert!(validate_gamepad_mac(&[], bogus).is_err());
        assert!(validate_gamepad_mac(&[], [0u8; 6]).is_err());
    }
}
