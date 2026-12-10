//! Physical-only Windows SetupAPI + `hid.dll` + Overlapped HID I/O transport for DS4 & DualSense.
//!
//! Device isolation and HID transport invariants:
//! - 16-level `CM_Get_Parent` PnP ancestor walk stopping strictly at `HTREE\ROOT\0` (eliminates
//!   ViGEmBus/VHF/USBIP/DuoController virtual controller feedback loops).
//! - Populates `DEVPKEY_Device_ContainerId` for exact USB UAC audio pairing.
//! - Classifies Classic BT (`BTHENUM` / `{00001124-`) and BLE (`BTHLE` / `{00001812-`) cleanly.
//! - Strict DS4 v2 BT MAC fallback (`DEV_<12HEX>` or `<12HEX>_C00000000`).
//! - RAII `HDEVINFO` & `HANDLE` guards, `GENERIC_WRITE`-only output handles, and `read_or_wake`
//!   overlapped cancellation with mandatory `GetOverlappedResult(..., TRUE)` IRP drain.

use pulsepad_core::{ControllerModel, ControllerTransport, ImuCalibration, SONY_VID};
use pulsepad_protocol::crc::stage_hidclass_padded_output;
use pulsepad_protocol::features::{
    DualSenseFirmwareInfo, parse_controller_bt_mac, parse_dualsense_firmware_info,
    parse_imu_calibration,
};
use std::collections::HashSet;
use std::ffi::c_void;
use std::time::{Duration, Instant};
use windows::Win32::Devices::DeviceAndDriverInstallation::{
    CM_Get_Device_IDW, CM_Get_Parent, CR_SUCCESS, DIGCF_DEVICEINTERFACE, DIGCF_PRESENT, HDEVINFO,
    SP_DEVICE_INTERFACE_DATA, SP_DEVICE_INTERFACE_DETAIL_DATA_W, SP_DEVINFO_DATA,
    SPDRP_ENUMERATOR_NAME, SetupDiDestroyDeviceInfoList, SetupDiEnumDeviceInterfaces,
    SetupDiGetClassDevsW, SetupDiGetDeviceInstanceIdW, SetupDiGetDeviceInterfaceDetailW,
    SetupDiGetDevicePropertyW, SetupDiGetDeviceRegistryPropertyW,
};
use windows::Win32::Devices::HumanInterfaceDevice::{
    HIDD_ATTRIBUTES, HIDP_CAPS, HidD_FreePreparsedData, HidD_GetAttributes, HidD_GetFeature,
    HidD_GetHidGuid, HidD_GetPreparsedData, HidD_SetNumInputBuffers, HidP_GetCaps,
    PHIDP_PREPARSED_DATA,
};
use windows::Win32::Devices::Properties::{
    DEVPKEY_Device_ContainerId, DEVPROP_TYPE_GUID, DEVPROPTYPE,
};
use windows::Win32::Foundation::{
    CloseHandle, ERROR_IO_PENDING, ERROR_SHARING_VIOLATION, GENERIC_READ, GENERIC_WRITE,
    GetLastError, HANDLE, INVALID_HANDLE_VALUE, WAIT_OBJECT_0,
};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, FILE_ATTRIBUTE_NORMAL, FILE_FLAG_OVERLAPPED, FILE_SHARE_READ, FILE_SHARE_WRITE,
    OPEN_EXISTING, ReadFile, WriteFile,
};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};
use windows::Win32::System::Threading::{
    CreateEventW, ResetEvent, WaitForMultipleObjects, WaitForSingleObject,
};
use windows::core::{GUID, PCWSTR};
use zeroize::Zeroize;

/// RAII guard for SetupAPI `HDEVINFO`.
pub(crate) struct OwnedDevInfo(pub HDEVINFO);

impl Drop for OwnedDevInfo {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            let _ = unsafe { SetupDiDestroyDeviceInfoList(self.0) };
        }
    }
}

/// RAII guard for Win32 `HANDLE`.
pub(crate) struct OwnedWinHandle(pub HANDLE);

impl Drop for OwnedWinHandle {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            let _ = unsafe { CloseHandle(self.0) };
        }
    }
}

/// Discovered physical Sony PlayStation HID interface.
#[derive(Clone, Debug)]
pub struct DiscoveredHidController {
    pub device_path: String,
    /// PnP Device Instance ID (e.g. `HID\{00001124-...}\...`) used by HidHide cloaking.
    pub instance_id: String,
    pub model: ControllerModel,
    pub transport: ControllerTransport,
    pub vid: u16,
    pub pid: u16,
    pub input_report_len: usize,
    pub output_report_len: usize,
    pub feature_report_len: usize,
    pub enumerator: String,
    pub container_id: Option<GUID>,
    pub competing_handle_detected: bool,
    pub competing_processes: Vec<String>,
    pub bt_mac: Option<[u8; 6]>,
    pub imu_calibration: ImuCalibration,
    pub ds5_firmware: Option<DualSenseFirmwareInfo>,
}

/// Pure, testable classifier over a PnP ancestor chain starting from the child device node
/// upward toward the root (`HTREE\ROOT\0`).
///
/// Rules:
/// - Stops immediately upon reaching `HTREE\ROOT\0` or the Windows ACPI HAL root
///   (`ROOT\ACPI_HAL\...`), which sits above all physical PCI/ACPI/USB/Bluetooth hardware.
/// - Rejects any virtual/software ancestor (`ROOT\` other than `ROOT\ACPI_HAL\`, `SWD\`,
///   `VIGEMBUS\`, `VHF\`, `USBIP`, `DUOCONTROLLER`, `VIRTUAL`, `VIIPER`).
/// - Requires observing at least one genuine physical bus ancestor (`USB\`, `BTHENUM\`, `BTHLE`,
///   `PCI\`, `ACPI\`).
pub fn classify_pnp_ancestor_chain<S: AsRef<str>>(ancestors: &[S]) -> bool {
    let mut saw_physical_bus = false;
    for raw in ancestors.iter().take(16) {
        let id = raw.as_ref().to_ascii_uppercase();
        if id == r"HTREE\ROOT\0" || id.starts_with(r"ROOT\ACPI_HAL\") {
            break;
        }
        if id.starts_with(r"ROOT\")
            || id.starts_with(r"SWD\")
            || id.starts_with(r"VIGEMBUS\")
            || id.starts_with(r"VHF\")
            || id.contains("USBIP")
            || id.contains("DUOCONTROLLER")
            || id.contains("VIRTUAL")
            || id.contains("VIIPER")
        {
            return false;
        }
        if id.starts_with(r"USB\")
            || id.starts_with(r"BTHENUM\")
            || id.starts_with("BTHLE")
            || id.starts_with(r"PCI\")
            || id.starts_with(r"ACPI\")
        {
            saw_physical_bus = true;
        }
    }
    saw_physical_bus
}

/// Walk up to 16 PnP parent nodes via `CM_Get_Parent` to prove the device resides on a genuine
/// physical bus (USB/BT/BLE/PCI/ACPI) and NOT a virtual root-enumerated driver (ViGEmBus/VHF/USBIP).
pub(crate) fn is_physical_devinst(devinst: u32) -> bool {
    let mut chain: Vec<String> = Vec::with_capacity(16);
    let mut cur = devinst;
    let mut id_buf = [0u16; 260];
    for _ in 0..16 {
        id_buf.fill(0);
        if unsafe { CM_Get_Device_IDW(cur, &mut id_buf, 0) } != CR_SUCCESS {
            break;
        }
        let end = id_buf.iter().position(|&c| c == 0).unwrap_or(id_buf.len());
        let id = String::from_utf16_lossy(&id_buf[..end]);
        let is_htree_root = id.eq_ignore_ascii_case(r"HTREE\ROOT\0");
        chain.push(id);
        if is_htree_root {
            break;
        }
        let mut parent = 0u32;
        if unsafe { CM_Get_Parent(&mut parent, cur, 0) } != CR_SUCCESS || parent == cur {
            break;
        }
        cur = parent;
    }
    classify_pnp_ancestor_chain(&chain)
}

/// Read `DEVPKEY_Device_ContainerId` GUID from a SetupAPI device node (pairs USB HID + USB Audio).
pub(crate) fn read_dev_container_id(dev_info: HDEVINFO, dev_data: &SP_DEVINFO_DATA) -> Option<GUID> {
    let mut prop_type = DEVPROPTYPE(0);
    let mut buf = [0u8; 16];
    let mut req = 0u32;
    let ok = unsafe {
        SetupDiGetDevicePropertyW(
            dev_info,
            dev_data,
            &DEVPKEY_Device_ContainerId,
            &mut prop_type,
            Some(&mut buf),
            Some(&mut req),
            0,
        )
    };
    if ok.is_err() || prop_type != DEVPROP_TYPE_GUID || req < 16 {
        return None;
    }
    let d1 = u32::from_le_bytes([buf[0], buf[1], buf[2], buf[3]]);
    let d2 = u16::from_le_bytes([buf[4], buf[5]]);
    let d3 = u16::from_le_bytes([buf[6], buf[7]]);
    let d4 = [
        buf[8], buf[9], buf[10], buf[11], buf[12], buf[13], buf[14], buf[15],
    ];
    let g = GUID::from_values(d1, d2, d3, d4);
    if g == GUID::zeroed() { None } else { Some(g) }
}

/// Format a Win32 GUID in standard braced uppercase string form `{XXXXXXXX-XXXX-XXXX-XXXX-XXXXXXXXXXXX}`.
pub fn format_guid_braced(g: &GUID) -> String {
    format!(
        "{{{:08X}-{:04X}-{:04X}-{:02X}{:02X}-{:02X}{:02X}{:02X}{:02X}{:02X}{:02X}}}",
        g.data1,
        g.data2,
        g.data3,
        g.data4[0],
        g.data4[1],
        g.data4[2],
        g.data4[3],
        g.data4[4],
        g.data4[5],
        g.data4[6],
        g.data4[7],
    )
}

/// Quick string pre-filter before SetupAPI `CM_Get_Parent` ancestor verification.
pub fn is_physical_hid_bus(enumerator: &str, device_path: &str) -> bool {
    let e = enumerator.to_ascii_uppercase();
    let p = device_path.to_ascii_uppercase();
    let forbidden = [
        "VIGEM",
        "USBIP",
        r"ROOT\",
        "VHF",
        "VIRTUAL",
        "VIIPER",
        "DUOCONTROLLER",
    ];
    if forbidden.iter().any(|tok| e.contains(tok) || p.contains(tok)) {
        return false;
    }
    e.contains("HID")
        || e.contains("USB")
        || e.contains("BTH")
        || p.contains("BTHENUM")
        || p.contains("BTHLE")
        || p.contains("USB#")
}

/// Enumerate active known competing controller manager processes (unprivileged Toolhelp snapshot).
pub fn detect_competing_controller_processes() -> Vec<String> {
    let mut found = Vec::new();
    let known = [
        "steam.exe",
        "ds4windows.exe",
        "dsx.exe",
        "dualsensex.exe",
        "dualsensey.exe",
        "rewasd.exe",
        "dualsenseclient.exe",
    ];
    let Ok(snap_raw) = (unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) }) else {
        return found;
    };
    let snap = OwnedWinHandle(snap_raw);
    let mut entry = PROCESSENTRY32W {
        dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
        ..Default::default()
    };
    if unsafe { Process32FirstW(snap.0, &mut entry) }.is_ok() {
        loop {
            let end = entry
                .szExeFile
                .iter()
                .position(|&c| c == 0)
                .unwrap_or(entry.szExeFile.len());
            let exe = String::from_utf16_lossy(&entry.szExeFile[..end]);
            let lower = exe.to_ascii_lowercase();
            if known.contains(&lower.as_str())
                && !found.iter().any(|f: &String| f.eq_ignore_ascii_case(&exe))
            {
                found.push(exe);
            }
            if unsafe { Process32NextW(snap.0, &mut entry) }.is_err() {
                break;
            }
        }
    }
    found
}

/// Zero-privilege 1 ms HID contention probe:
/// 1. First attempts a shared `GENERIC_READ | GENERIC_WRITE` open (`FILE_SHARE_READ | FILE_SHARE_WRITE`);
///    if this fails with `ERROR_SHARING_VIOLATION`, another process holds a hard exclusive lock.
/// 2. Otherwise checks whether any other process holds a write handle (`FILE_SHARE_READ` only);
///    returns `(hard_exclusive, shared_writer_present)` so callers only warn on shared writers when
///    a known competing mapper (`Steam`, `DS4Windows`, `DSX`, `reWASD`) is actually running — avoiding
///    false positives from benign Windows `GameInputSvc`.
pub fn probe_hid_handle_contention_detailed(device_path: &str) -> (bool, bool) {
    let wide = to_wide_null(device_path);
    let shared = unsafe {
        CreateFileW(
            PCWSTR(wide.as_ptr()),
            (GENERIC_READ | GENERIC_WRITE).0,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            None,
            OPEN_EXISTING,
            FILE_ATTRIBUTE_NORMAL,
            None,
        )
    };
    match shared {
        Ok(h) if !h.is_invalid() => {
            let _ = unsafe { CloseHandle(h) };
        }
        _ => {
            if unsafe { GetLastError() == ERROR_SHARING_VIOLATION } {
                return (true, true);
            }
            return (false, false);
        }
    }

    let excl_write = unsafe {
        CreateFileW(
            PCWSTR(wide.as_ptr()),
            GENERIC_WRITE.0,
            FILE_SHARE_READ,
            None,
            OPEN_EXISTING,
            FILE_ATTRIBUTE_NORMAL,
            None,
        )
    };
    match excl_write {
        Ok(h) if !h.is_invalid() => {
            let _ = unsafe { CloseHandle(h) };
            (false, false)
        }
        _ => (false, unsafe { GetLastError() == ERROR_SHARING_VIOLATION }),
    }
}

/// Backwards-compatible contention helper returning `true` when either a hard exclusive lock is held
/// OR another writer exists alongside a known competing controller manager process.
pub fn probe_hid_handle_contention(device_path: &str) -> bool {
    let (hard_excl, shared_writer) = probe_hid_handle_contention_detailed(device_path);
    hard_excl || (shared_writer && !detect_competing_controller_processes().is_empty())
}

/// Enumerate all currently connected physical DualShock 4 and DualSense/Edge HID interfaces.
pub fn enumerate_sony_hid_controllers() -> Vec<DiscoveredHidController> {
    enumerate_sony_hid_controllers_excluding(&HashSet::new())
}

/// Enumerate physical Sony controllers while skipping expensive/disruptive `HidD_GetFeature`
/// and write-contention probes for device paths already actively owned by PulsePad workers.
pub fn enumerate_sony_hid_controllers_excluding(
    active_paths: &HashSet<String>,
) -> Vec<DiscoveredHidController> {
    let mut out = Vec::new();
    let hid_guid = unsafe { HidD_GetHidGuid() };
    let Ok(dev_info_raw) = (unsafe {
        SetupDiGetClassDevsW(
            Some(&hid_guid),
            None,
            None,
            DIGCF_PRESENT | DIGCF_DEVICEINTERFACE,
        )
    }) else {
        return out;
    };
    let dev_info = OwnedDevInfo(dev_info_raw);

    let mut competing_procs: Option<Vec<String>> = None;
    let mut index = 0u32;
    loop {
        let mut iface_data = SP_DEVICE_INTERFACE_DATA {
            cbSize: std::mem::size_of::<SP_DEVICE_INTERFACE_DATA>() as u32,
            ..Default::default()
        };
        if unsafe { SetupDiEnumDeviceInterfaces(dev_info.0, None, &hid_guid, index, &mut iface_data) }
            .is_err()
        {
            break;
        }
        index += 1;

        let mut req_size = 0u32;
        let _ = unsafe {
            SetupDiGetDeviceInterfaceDetailW(
                dev_info.0,
                &iface_data,
                None,
                0,
                Some(&mut req_size),
                None,
            )
        };
        if !(6..=4096).contains(&req_size) {
            continue;
        }

        let mut detail_words = vec![0u32; (req_size as usize).div_ceil(4)];
        let detail_ptr = detail_words.as_mut_ptr() as *mut SP_DEVICE_INTERFACE_DETAIL_DATA_W;
        unsafe {
            (*detail_ptr).cbSize = std::mem::size_of::<SP_DEVICE_INTERFACE_DETAIL_DATA_W>() as u32;
        }
        let mut dev_data = SP_DEVINFO_DATA {
            cbSize: std::mem::size_of::<SP_DEVINFO_DATA>() as u32,
            ..Default::default()
        };
        if unsafe {
            SetupDiGetDeviceInterfaceDetailW(
                dev_info.0,
                &iface_data,
                Some(detail_ptr),
                req_size,
                None,
                Some(&mut dev_data),
            )
        }
        .is_err()
        {
            continue;
        }

        let path = unsafe {
            let text_ptr = std::ptr::addr_of!((*detail_ptr).DevicePath) as *const u16;
            let max_chars = (req_size as usize).saturating_sub(4) / 2;
            let slice = std::slice::from_raw_parts(text_ptr, max_chars);
            let len = slice.iter().position(|&c| c == 0).unwrap_or(slice.len());
            String::from_utf16_lossy(&slice[..len])
        };

        let enumerator = read_dev_registry_string(dev_info.0, &dev_data, SPDRP_ENUMERATOR_NAME.0);
        if !is_physical_hid_bus(&enumerator, &path) || !is_physical_devinst(dev_data.DevInst) {
            continue;
        }

        let instance_id = read_dev_instance_id(dev_info.0, &dev_data);
        let container_id = read_dev_container_id(dev_info.0, &dev_data);

        // Fast path for already-attached controllers: skip HidD_GetFeature & contention probe
        // so streaming Bluetooth HID pipes never experience periodic stalls.
        if active_paths.contains(&path) {
            out.push(DiscoveredHidController {
                device_path: path,
                instance_id,
                model: ControllerModel::Unknown,
                transport: ControllerTransport::Unknown,
                vid: SONY_VID,
                pid: 0,
                input_report_len: 0,
                output_report_len: 0,
                feature_report_len: 0,
                enumerator,
                container_id,
                competing_handle_detected: false,
                competing_processes: Vec::new(),
                bt_mac: None,
                imu_calibration: ImuCalibration::default(),
                ds5_firmware: None,
            });
            continue;
        }

        let wide = to_wide_null(&path);
        let Ok(meta_raw) = (unsafe {
            CreateFileW(
                PCWSTR(wide.as_ptr()),
                0,
                FILE_SHARE_READ | FILE_SHARE_WRITE,
                None,
                OPEN_EXISTING,
                FILE_ATTRIBUTE_NORMAL,
                None,
            )
        }) else {
            continue;
        };
        if meta_raw.is_invalid() {
            continue;
        }
        let meta_handle = OwnedWinHandle(meta_raw);

        let mut attrs = HIDD_ATTRIBUTES {
            Size: std::mem::size_of::<HIDD_ATTRIBUTES>() as u32,
            ..Default::default()
        };
        let got_attrs = unsafe { HidD_GetAttributes(meta_handle.0, &mut attrs) };
        if !got_attrs || attrs.VendorID != SONY_VID {
            continue;
        }
        let model = ControllerModel::from_vid_pid(attrs.VendorID, attrs.ProductID);
        if model == ControllerModel::Unknown || !model.is_sony() {
            continue;
        }

        let mut preparsed = PHIDP_PREPARSED_DATA::default();
        let mut caps = HIDP_CAPS::default();
        let got_caps = unsafe {
            if HidD_GetPreparsedData(meta_handle.0, &mut preparsed) {
                let ok = HidP_GetCaps(preparsed, &mut caps).is_ok();
                let _ = HidD_FreePreparsedData(preparsed);
                ok
            } else {
                false
            }
        };
        drop(meta_handle);

        if !got_caps {
            continue;
        }
        // Only accept Gamepad (0x05) or Joystick (0x04) on Generic Desktop (0x01)
        if caps.UsagePage != 0x01 || (caps.Usage != 0x05 && caps.Usage != 0x04) {
            continue;
        }

        let in_len = caps.InputReportByteLength as usize;
        let out_len = caps.OutputReportByteLength as usize;
        let feat_len = caps.FeatureReportByteLength as usize;
        let transport = classify_transport(model, in_len, &path);
        let (hard_excl, shared_writer) = probe_hid_handle_contention_detailed(&path);
        let procs = if hard_excl || shared_writer {
            competing_procs
                .get_or_insert_with(detect_competing_controller_processes)
                .clone()
        } else {
            Vec::new()
        };
        let contention = hard_excl || (shared_writer && !procs.is_empty());

        let (mut bt_mac, imu_cal, ds5_fw) =
            query_controller_metadata(&path, model, transport, feat_len);
        if bt_mac.is_none() && transport == ControllerTransport::Bluetooth {
            bt_mac = parse_bt_mac_from_path(&path);
        }

        out.push(DiscoveredHidController {
            device_path: path,
            instance_id,
            model,
            transport,
            vid: attrs.VendorID,
            pid: attrs.ProductID,
            input_report_len: in_len,
            output_report_len: out_len,
            feature_report_len: feat_len,
            enumerator,
            container_id,
            competing_handle_detected: contention,
            competing_processes: procs,
            bt_mac,
            imu_calibration: imu_cal,
            ds5_firmware: ds5_fw,
        });
    }

    out
}

pub(crate) fn classify_transport(
    model: ControllerModel,
    in_len: usize,
    path: &str,
) -> ControllerTransport {
    let upper = path.to_ascii_uppercase();
    if upper.contains("BTHENUM")
        || upper.contains("BTHLEDEVICE")
        || upper.contains(r"BTHLE\")
        || upper.contains("{00001124-")
        || upper.contains("{00001812-")
    {
        return ControllerTransport::Bluetooth;
    }
    if model.is_dualsense() || model.is_ds4() {
        if in_len >= 78 {
            ControllerTransport::Bluetooth
        } else {
            ControllerTransport::Usb
        }
    } else if upper.contains("USB#") || upper.starts_with(r"USB\") {
        ControllerTransport::Usb
    } else {
        ControllerTransport::Unknown
    }
}

/// Strict Bluetooth MAC fallback extractor from Windows `BTHENUM`/`BTHLE` HID paths:
/// matches ONLY `DEV_<12HEX>` or `<12HEX>_C00000000` tokens so unrelated 12-hex USB/PnP tokens
/// never spoof a Bluetooth MAC.
pub fn parse_bt_mac_from_path(path: &str) -> Option<[u8; 6]> {
    let upper = path.to_ascii_uppercase();
    let parse_12hex = |hex: &str| -> Option<[u8; 6]> {
        if hex.len() != 12 || !hex.chars().all(|c| c.is_ascii_hexdigit()) {
            return None;
        }
        let mut mac = [0u8; 6];
        for i in 0..6 {
            mac[i] = u8::from_str_radix(&hex[i * 2..i * 2 + 2], 16).ok()?;
        }
        if mac == [0u8; 6] || mac == [0xFFu8; 6] {
            None
        } else {
            Some(mac)
        }
    };

    for token in upper.split(['#', '&', '\\']) {
        if let Some(rest) = token.strip_prefix("DEV_")
            && let Some(mac) = parse_12hex(rest.get(..12).unwrap_or(""))
        {
            return Some(mac);
        }
        if let Some(prefix) = token.strip_suffix("_C00000000")
            && let Some(mac) = parse_12hex(prefix)
        {
            return Some(mac);
        }
    }
    None
}

fn query_controller_metadata(
    device_path: &str,
    model: ControllerModel,
    transport: ControllerTransport,
    feat_len: usize,
) -> (Option<[u8; 6]>, ImuCalibration, Option<DualSenseFirmwareInfo>) {
    let wide = to_wide_null(device_path);
    // Open with dwDesiredAccess = 0 first so `HidD_GetFeature` succeeds even under exclusive-read
    // contention and without allocating a kernel input ring; fall back to GENERIC_READ if needed.
    let open_meta = |access: u32| unsafe {
        CreateFileW(
            PCWSTR(wide.as_ptr()),
            access,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            None,
            OPEN_EXISTING,
            FILE_ATTRIBUTE_NORMAL,
            None,
        )
    };
    let handle_raw = match open_meta(0) {
        Ok(h) if !h.is_invalid() => h,
        _ => match open_meta(GENERIC_READ.0) {
            Ok(h) if !h.is_invalid() => h,
            _ => return (None, ImuCalibration::default(), None),
        },
    };
    let handle = OwnedWinHandle(handle_raw);
    let is_bt = transport == ControllerTransport::Bluetooth;

    let buf_len = feat_len.max(64);
    let mut buf = vec![0u8; buf_len];

    // 1. Read IMU calibration (also switches DualSense/DS4 BT into full extended reporting)
    let cal_id = if model.is_dualsense() || is_bt {
        0x05u8
    } else {
        0x02u8
    };
    buf.fill(0);
    buf[0] = cal_id;
    let imu_cal =
        if unsafe { HidD_GetFeature(handle.0, buf.as_mut_ptr() as *mut c_void, buf.len() as u32) } {
            parse_imu_calibration(&buf, model.is_dualsense(), is_bt).unwrap_or_default()
        } else {
            ImuCalibration::default()
        };

    // 2. Read controller Bluetooth MAC address (0x09 DualSense, 0x12 DS4)
    buf.fill(0);
    buf[0] = if model.is_dualsense() { 0x09 } else { 0x12 };
    let bt_mac =
        if unsafe { HidD_GetFeature(handle.0, buf.as_mut_ptr() as *mut c_void, buf.len() as u32) } {
            parse_controller_bt_mac(&buf, is_bt)
        } else {
            None
        };

    // 3. Read DualSense firmware / board info (0x20)
    let ds5_fw = if model.is_dualsense() {
        buf.fill(0);
        buf[0] = 0x20;
        if unsafe { HidD_GetFeature(handle.0, buf.as_mut_ptr() as *mut c_void, buf.len() as u32) }
        {
            parse_dualsense_firmware_info(&buf, is_bt)
        } else {
            None
        }
    } else {
        None
    };

    buf.zeroize();
    (bt_mac, imu_cal, ds5_fw)
}

/// Structured HID I/O error distinguishing transient timeout/busy from fatal device disconnect.
#[derive(Clone, Debug)]
pub enum HidIoError {
    Disconnected(u32),
    Timeout,
    Other(String),
}

impl HidIoError {
    pub fn is_fatal_disconnect(&self) -> bool {
        matches!(self, Self::Disconnected(_))
    }
}

impl std::fmt::Display for HidIoError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Disconnected(code) => write!(f, "HID device disconnected (Win32 {code})"),
            Self::Timeout => write!(f, "HID operation timed out"),
            Self::Other(s) => write!(f, "{s}"),
        }
    }
}

fn is_disconnect_win32_code(code: u32) -> bool {
    matches!(
        code,
        2     // ERROR_FILE_NOT_FOUND
        | 6   // ERROR_INVALID_HANDLE
        | 22  // ERROR_BAD_COMMAND
        | 31  // ERROR_GEN_FAILURE
        | 55  // ERROR_DEV_NOT_EXIST
        | 1167 // ERROR_DEVICE_NOT_CONNECTED
        | 1168 // ERROR_NOT_FOUND
    )
}

/// Safe overlapped Win32 HID session with pinned buffers and kernel-safe `CancelIoEx` teardown.
pub struct OverlappedHidHandle {
    handle: HANDLE,
    read_event: HANDLE,
    write_event: HANDLE,
    input_len: usize,
    output_len: usize,
    read_buf: Box<[u8]>,
    write_buf: Box<[u8]>,
}

// Safety: `OverlappedHidHandle` owns its OS HANDLEs exclusively and is moved to its dedicated I/O thread.
unsafe impl Send for OverlappedHidHandle {}

impl OverlappedHidHandle {
    /// Open an overlapped HID handle (`ReadOnly` when `write_access == false`, `ReadWrite` when `true`).
    pub fn open(
        device_path: &str,
        input_len: usize,
        output_len: usize,
        write_access: bool,
        exclusive_audio_lock: bool,
    ) -> Result<Self, String> {
        let access = if write_access {
            (GENERIC_READ | GENERIC_WRITE).0
        } else {
            GENERIC_READ.0
        };
        Self::open_with_access(
            device_path,
            input_len,
            output_len,
            access,
            exclusive_audio_lock,
        )
    }

    /// Open a strictly `GENERIC_WRITE`-only HID output handle so `slot_output` never accumulates
    /// unread HID input packets inside the kernel ring buffer.
    pub fn open_write_only(
        device_path: &str,
        output_len: usize,
        exclusive_audio_lock: bool,
    ) -> Result<Self, String> {
        Self::open_with_access(
            device_path,
            1,
            output_len,
            GENERIC_WRITE.0,
            exclusive_audio_lock,
        )
    }

    fn open_with_access(
        device_path: &str,
        input_len: usize,
        output_len: usize,
        access: u32,
        exclusive_audio_lock: bool,
    ) -> Result<Self, String> {
        let wide = to_wide_null(device_path);
        let share = if exclusive_audio_lock {
            FILE_SHARE_READ
        } else {
            FILE_SHARE_READ | FILE_SHARE_WRITE
        };

        let handle = unsafe {
            CreateFileW(
                PCWSTR(wide.as_ptr()),
                access,
                share,
                None,
                OPEN_EXISTING,
                FILE_FLAG_OVERLAPPED,
                None,
            )
        }
        .map_err(|e| format!("CreateFileW HID open failed: {e}"))?;

        if handle == INVALID_HANDLE_VALUE {
            return Err("CreateFileW returned INVALID_HANDLE_VALUE".into());
        }

        // Bound the kernel HID input ring to 8 reports (instead of Windows' default 32) on read
        // handles so transient scheduling spikes cannot accumulate multi-frame stale input queues.
        if (access & GENERIC_READ.0) != 0 {
            let _ = unsafe { HidD_SetNumInputBuffers(handle, 8) };
        }

        let read_event = match unsafe { CreateEventW(None, true, false, None) } {
            Ok(ev) => ev,
            Err(e) => {
                let _ = unsafe { CloseHandle(handle) };
                return Err(format!("CreateEventW read failed: {e}"));
            }
        };
        let write_event = match unsafe { CreateEventW(None, true, false, None) } {
            Ok(ev) => ev,
            Err(e) => {
                let _ = unsafe { CloseHandle(read_event) };
                let _ = unsafe { CloseHandle(handle) };
                return Err(format!("CreateEventW write failed: {e}"));
            }
        };

        let exact_in = input_len.max(1);
        let exact_out = output_len.max(1);

        Ok(Self {
            handle,
            read_event,
            write_event,
            input_len: exact_in,
            output_len: exact_out,
            read_buf: vec![0u8; exact_in].into_boxed_slice(),
            write_buf: vec![0u8; exact_out].into_boxed_slice(),
        })
    }

    pub fn output_cap_len(&self) -> usize {
        self.output_len
    }

    /// Perform a bounded-timeout overlapped HID read, safely cancelling & draining any timed-out IRP.
    pub fn read_timeout(&mut self, timeout: Duration) -> Result<Option<&[u8]>, HidIoError> {
        self.read_or_wake(HANDLE::default(), timeout)
    }

    /// Perform a bounded-timeout overlapped HID read that wakes immediately (`< 1 ms`) when
    /// `wake_event` is signaled (e.g., on `E-STOP` or shutdown), draining the cancelled IRP cleanly
    /// via `CancelIoEx` + `GetOverlappedResult(..., TRUE)` before returning `Ok(None)`.
    pub fn read_or_wake(
        &mut self,
        wake_event: HANDLE,
        timeout: Duration,
    ) -> Result<Option<&[u8]>, HidIoError> {
        let _ = unsafe { ResetEvent(self.read_event) };
        let mut ov = OVERLAPPED {
            hEvent: self.read_event,
            ..Default::default()
        };
        let mut bytes_read = 0u32;
        let res = unsafe {
            ReadFile(
                self.handle,
                Some(&mut self.read_buf[..self.input_len]),
                None,
                Some(&mut ov),
            )
        };
        match res {
            Ok(()) => {
                unsafe { GetOverlappedResult(self.handle, &ov, &mut bytes_read, true) }.map_err(
                    |e| {
                        let code = (e.code().0 as u32) & 0xFFFF;
                        if is_disconnect_win32_code(code) {
                            HidIoError::Disconnected(code)
                        } else {
                            HidIoError::Other(format!("HID Read GetOverlappedResult failed: {e}"))
                        }
                    },
                )?;
                Ok(Some(&self.read_buf[..bytes_read as usize]))
            }
            Err(_) => {
                let err = unsafe { GetLastError() };
                if err != ERROR_IO_PENDING {
                    if is_disconnect_win32_code(err.0) {
                        return Err(HidIoError::Disconnected(err.0));
                    }
                    return Err(HidIoError::Other(format!(
                        "HID ReadFile failed: Win32 {}",
                        err.0
                    )));
                }
                let timeout_ms = timeout.as_millis().min(u32::MAX as u128) as u32;
                let wait = if !wake_event.is_invalid() && !wake_event.0.is_null() {
                    let handles = [self.read_event, wake_event];
                    unsafe { WaitForMultipleObjects(&handles, false, timeout_ms) }
                } else {
                    unsafe { WaitForSingleObject(self.read_event, timeout_ms) }
                };
                if wait == WAIT_OBJECT_0 {
                    unsafe { GetOverlappedResult(self.handle, &ov, &mut bytes_read, true) }
                        .map_err(|e| {
                            let code = (e.code().0 as u32) & 0xFFFF;
                            if is_disconnect_win32_code(code) {
                                HidIoError::Disconnected(code)
                            } else {
                                HidIoError::Other(format!(
                                    "HID Read GetOverlappedResult failed: {e}"
                                ))
                            }
                        })?;
                    Ok(Some(&self.read_buf[..bytes_read as usize]))
                } else {
                    let _ = unsafe { CancelIoEx(self.handle, Some(&ov)) };
                    let mut drained = 0u32;
                    let _ = unsafe { GetOverlappedResult(self.handle, &ov, &mut drained, true) };
                    Ok(None)
                }
            }
        }
    }

    /// Write a logical HID output report (with CRC already placed at `logical_report.len() - 4`),
    /// automatically padding to `caps.OutputReportByteLength` for Windows `HIDCLASS` and returning
    /// measured completion latency in microseconds.
    pub fn write_report_timed(
        &mut self,
        logical_report: &[u8],
        timeout: Duration,
    ) -> Result<u32, HidIoError> {
        if logical_report.len() > self.write_buf.len() {
            return Err(HidIoError::Other(format!(
                "Report length {} exceeds HID output cap {}",
                logical_report.len(),
                self.write_buf.len()
            )));
        }

        let send_len = if logical_report.len() < self.output_len {
            stage_hidclass_padded_output(logical_report, &mut self.write_buf);
            self.output_len
        } else {
            self.write_buf[..logical_report.len()].copy_from_slice(logical_report);
            logical_report.len()
        };

        let _ = unsafe { ResetEvent(self.write_event) };
        let start = Instant::now();
        let mut ov = OVERLAPPED {
            hEvent: self.write_event,
            ..Default::default()
        };
        let mut written = 0u32;
        let res = unsafe {
            WriteFile(
                self.handle,
                Some(&self.write_buf[..send_len]),
                None,
                Some(&mut ov),
            )
        };

        match res {
            Ok(()) => {
                unsafe { GetOverlappedResult(self.handle, &ov, &mut written, true) }.map_err(
                    |e| {
                        let code = (e.code().0 as u32) & 0xFFFF;
                        if is_disconnect_win32_code(code) {
                            HidIoError::Disconnected(code)
                        } else {
                            HidIoError::Other(format!("HID Write GetOverlappedResult failed: {e}"))
                        }
                    },
                )?;
                Ok(start.elapsed().as_micros() as u32)
            }
            Err(_) => {
                let err = unsafe { GetLastError() };
                if err != ERROR_IO_PENDING {
                    if is_disconnect_win32_code(err.0) {
                        return Err(HidIoError::Disconnected(err.0));
                    }
                    return Err(HidIoError::Other(format!(
                        "HID WriteFile failed: Win32 {}",
                        err.0
                    )));
                }
                let wait =
                    unsafe { WaitForSingleObject(self.write_event, timeout.as_millis() as u32) };
                if wait == WAIT_OBJECT_0 {
                    unsafe { GetOverlappedResult(self.handle, &ov, &mut written, true) }.map_err(
                        |e| {
                            let code = (e.code().0 as u32) & 0xFFFF;
                            if is_disconnect_win32_code(code) {
                                HidIoError::Disconnected(code)
                            } else {
                                HidIoError::Other(format!(
                                    "HID Write GetOverlappedResult failed: {e}"
                                ))
                            }
                        },
                    )?;
                    Ok(start.elapsed().as_micros() as u32)
                } else {
                    let _ = unsafe { CancelIoEx(self.handle, Some(&ov)) };
                    let mut drained = 0u32;
                    // If the HID write IRP completed right before CancelIoEx took effect, preserve
                    // the real completion instead of falsely reporting a dropped TX timeout!
                    if unsafe { GetOverlappedResult(self.handle, &ov, &mut drained, true) }.is_ok()
                        && drained > 0
                    {
                        return Ok(start.elapsed().as_micros() as u32);
                    }
                    Err(HidIoError::Timeout)
                }
            }
        }
    }
}

impl Drop for OverlappedHidHandle {
    fn drop(&mut self) {
        let _ = unsafe { CancelIoEx(self.handle, None) };
        self.read_buf.zeroize();
        self.write_buf.zeroize();
        let _ = unsafe { CloseHandle(self.read_event) };
        let _ = unsafe { CloseHandle(self.write_event) };
        let _ = unsafe { CloseHandle(self.handle) };
    }
}

pub(crate) fn read_dev_instance_id(dev_info: HDEVINFO, dev_data: &SP_DEVINFO_DATA) -> String {
    let mut buf = [0u16; 260];
    let mut req = 0u32;
    let ok = unsafe {
        SetupDiGetDeviceInstanceIdW(dev_info, dev_data, Some(&mut buf), Some(&mut req))
    };
    if ok.is_err() {
        return String::new();
    }
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..end])
}

fn read_dev_registry_string(
    dev_info: HDEVINFO,
    dev_data: &SP_DEVINFO_DATA,
    prop: u32,
) -> String {
    let mut buf = [0u8; 512];
    let mut req = 0u32;
    let ok = unsafe {
        SetupDiGetDeviceRegistryPropertyW(
            dev_info,
            dev_data,
            windows::Win32::Devices::DeviceAndDriverInstallation::SETUP_DI_REGISTRY_PROPERTY(prop),
            None,
            Some(&mut buf),
            Some(&mut req),
        )
    };
    if ok.is_err() || req < 2 {
        return String::new();
    }
    let valid_len = (req as usize).min(buf.len());
    let u16s: Vec<u16> = buf[..valid_len]
        .as_chunks::<2>()
        .0
        .iter()
        .map(|&c| u16::from_le_bytes(c))
        .collect();
    let end = u16s.iter().position(|&c| c == 0).unwrap_or(u16s.len());
    String::from_utf16_lossy(&u16s[..end])
}

pub(crate) fn to_wide_null(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pnp_ancestor_chain_accepts_physical_and_rejects_virtual_and_stops_at_htree_root() {
        // Real Windows 11 USB DualSense chain (including ROOT\ACPI_HAL\0000!) MUST pass!
        assert!(classify_pnp_ancestor_chain(&[
            r"HID\VID_054C&PID_0CE6&MI_03\7&1234&0&0000",
            r"USB\VID_054C&PID_0CE6&MI_03\6&19A1E68A&0&0003",
            r"USB\VID_054C&PID_0CE6\5&ABCD&0&2",
            r"USB\ROOT_HUB30\4&1111&0&0",
            r"PCI\VEN_8086&DEV_51ED\3&11583659&0&A0",
            r"ACPI\PNP0A08\0",
            r"ACPI_HAL\PNP0C08\0",
            r"ROOT\ACPI_HAL\0000",
            r"HTREE\ROOT\0",
        ]));

        // Real Windows 11 BT & BLE controller chains (including ROOT\ACPI_HAL\0000!) MUST pass!
        assert!(classify_pnp_ancestor_chain(&[
            r"HID\{00001124-0000-1000-8000-00805F9B34FB}_VID&0002054C_PID&0CE6\8&1111&0&0000",
            r"BTHENUM\{00001124-0000-1000-8000-00805F9B34FB}_VID&0002054C_PID&0CE6\7&2222&0&020000000001_C00000000",
            r"BTH\MS_BTHBRB\6&26954D18&0&1",
            r"USB\VID_8087&PID_0032\5&3333&0&14",
            r"USB\ROOT_HUB30\4&1111&0&0",
            r"PCI\VEN_8086&DEV_7AE0\3&11583659&1&A0",
            r"ACPI\PNP0A08\0",
            r"ACPI_HAL\PNP0C08\0",
            r"ROOT\ACPI_HAL\0000",
            r"HTREE\ROOT\0",
        ]));
        assert!(classify_pnp_ancestor_chain(&[
            r"HID\{00001812-0000-1000-8000-00805F9B34FB}_DEV_VID&02045E_PID&0B13\9&1111&0&0000",
            r"BTHLEDEVICE\{00001812-0000-1000-8000-00805F9B34FB}_DEV_VID&02045E_PID&0B13\8&2222&0&0001",
            r"ROOT\ACPI_HAL\0000",
            r"HTREE\ROOT\0",
        ]));

        // ViGEmBus Virtual DS4 / X360 MUST be rejected fail-closed!
        assert!(!classify_pnp_ancestor_chain(&[
            r"HID\VID_054C&PID_05C4\1&1234&0&0000",
            r"VIGEMBUS\VID_054C&PID_05C4\0001",
            r"ROOT\SYSTEM\0002",
            r"HTREE\ROOT\0",
        ]));
        assert!(!classify_pnp_ancestor_chain(&[
            r"HID\VID_054C&PID_0CE6\2&5678&0&0000",
            r"ROOT\DUOCONTROLLER\0000",
            r"HTREE\ROOT\0",
        ]));
        assert!(!classify_pnp_ancestor_chain(&[
            r"HID\VID_054C&PID_0CE6\3&9999&0&0000",
            r"SWD\VIRTUAL\0001",
            r"HTREE\ROOT\0",
        ]));
    }

    #[test]
    fn bt_mac_fallback_parses_strict_dev_and_c00000000_patterns_only() {
        let p_ds4 = r"\\?\hid#{00001124-0000-1000-8000-00805f9b34fb}_vid&0002054c_pid&09cc#8&12ab34&0&020000000001_c00000000#{4d1e55b2-f16f-11cf-88cb-001111000030}";
        assert_eq!(
            parse_bt_mac_from_path(p_ds4),
            Some([0x02, 0x00, 0x00, 0x00, 0x00, 0x01])
        );
        let p_ble = r"\\?\hid#bthledevice#dev_020000000002#0001";
        assert_eq!(
            parse_bt_mac_from_path(p_ble),
            Some([0x02, 0x00, 0x00, 0x00, 0x00, 0x02])
        );
        // Unrelated 12-hex USB serial must NOT be mistaken for a BT MAC!
        let p_usb = r"\\?\hid#vid_054c&pid_0ce6#7&112233445566&0&0000";
        assert_eq!(parse_bt_mac_from_path(p_usb), None);
    }

    #[test]
    fn transport_classifies_ble_as_bluetooth() {
        assert_eq!(
            classify_transport(
                ControllerModel::XboxSeries,
                64,
                r"\\?\hid#{00001812-0000-1000-8000-00805f9b34fb}_dev_vid&02045e_pid&0b13"
            ),
            ControllerTransport::Bluetooth
        );
    }
}
