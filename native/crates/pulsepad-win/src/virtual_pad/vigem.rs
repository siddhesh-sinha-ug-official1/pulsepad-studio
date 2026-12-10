//! Clean-room Win32 overlapped IOCTL client for the WHQL-signed Nefarius **ViGEmBus** kernel driver.
//!
//! Eliminates the `vigem-client 0.1.4` crate and unmaintained `winapi 0.3.9` completely:
//! - Enumerates the bus strictly via SetupAPI `GUID_DEVINTERFACE_BUSENUM_VIGEM`
//!   (`{96E42B22-F5E9-42F8-B043-ED0F932F014F}`) and opens with `FILE_FLAG_OVERLAPPED`.
//! - Validates protocol compatibility immediately via `IOCTL_VIGEM_CHECK_VERSION` (`0x0001`).
//! - Implements full bidirectional rumble feedback on BOTH Xbox 360 (`IOCTL_XUSB_REQUEST_NOTIFICATION`)
//!   and Virtual USB DualShock 4 (`IOCTL_DS4_AWAIT_OUTPUT_AVAILABLE` with automatic fallback to
//!   `IOCTL_DS4_REQUEST_NOTIFICATION`).
//! - Deterministic `< 5 ms` teardown via dedicated abort event + `CancelIoEx` + `GetOverlappedResult`.
//! - Coordinates `XINPUT_ENUM_GATE` + `VIGEM_OWNED_XINPUT_MASK` via `IOCTL_XUSB_GET_USER_INDEX`.

use crate::hid::OwnedDevInfo;
use crate::xbox::{VIGEM_OWNED_XINPUT_MASK, XINPUT_ENUM_GATE, snapshot_active_xinput_mask};
use std::ffi::c_void;
use std::mem::size_of;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, Ordering};
use std::thread::{self, JoinHandle};
use std::time::Duration;
use windows::Win32::Devices::DeviceAndDriverInstallation::{
    DIGCF_DEVICEINTERFACE, DIGCF_PRESENT, SP_DEVICE_INTERFACE_DATA,
    SP_DEVICE_INTERFACE_DETAIL_DATA_W, SetupDiEnumDeviceInterfaces, SetupDiGetClassDevsW,
    SetupDiGetDeviceInterfaceDetailW,
};
use windows::Win32::Foundation::{
    CloseHandle, ERROR_INVALID_FUNCTION, ERROR_IO_PENDING, ERROR_NOT_SUPPORTED, GENERIC_READ,
    GENERIC_WRITE, GetLastError, HANDLE, INVALID_HANDLE_VALUE, WAIT_OBJECT_0,
};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, FILE_FLAG_OVERLAPPED, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
};
use windows::Win32::System::IO::{CancelIoEx, DeviceIoControl, GetOverlappedResult, OVERLAPPED};
use windows::Win32::System::Threading::{
    CreateEventW, ResetEvent, SetEvent, WaitForMultipleObjects, WaitForSingleObject,
};
use windows::core::{GUID, PCWSTR};

/// Official ViGEmBus PnP Device Interface GUID `{96E42B22-F5E9-42F8-B043-ED0F932F014F}`.
pub const GUID_DEVINTERFACE_BUSENUM_VIGEM: GUID =
    GUID::from_u128(0x96E42B22_F5E9_42F8_B043_ED0F932F014F);

const VIGEM_COMMON_VERSION: u32 = 0x0001;
const VIGEM_TARGET_XBOX360_WIRED: i32 = 0;
const VIGEM_TARGET_DUALSHOCK4_WIRED: i32 = 2;

const fn ctl_code(device_type: u32, function: u32, method: u32, access: u32) -> u32 {
    (device_type << 16) | (access << 14) | (function << 2) | method
}

const FILE_DEVICE_BUS_EXTENDER: u32 = 0x0000_002A;
const METHOD_BUFFERED: u32 = 0;
const FILE_READ_DATA: u32 = 1;
const FILE_WRITE_DATA: u32 = 2;
const IOCTL_VIGEM_BASE: u32 = 0x801;

const IOCTL_VIGEM_PLUGIN_TARGET: u32 =
    ctl_code(FILE_DEVICE_BUS_EXTENDER, IOCTL_VIGEM_BASE, METHOD_BUFFERED, FILE_WRITE_DATA);
const IOCTL_VIGEM_UNPLUG_TARGET: u32 =
    ctl_code(FILE_DEVICE_BUS_EXTENDER, IOCTL_VIGEM_BASE + 0x001, METHOD_BUFFERED, FILE_WRITE_DATA);
const IOCTL_VIGEM_CHECK_VERSION: u32 =
    ctl_code(FILE_DEVICE_BUS_EXTENDER, IOCTL_VIGEM_BASE + 0x002, METHOD_BUFFERED, FILE_WRITE_DATA);
const IOCTL_VIGEM_WAIT_DEVICE_READY: u32 =
    ctl_code(FILE_DEVICE_BUS_EXTENDER, IOCTL_VIGEM_BASE + 0x003, METHOD_BUFFERED, FILE_WRITE_DATA);
const IOCTL_XUSB_REQUEST_NOTIFICATION: u32 = ctl_code(
    FILE_DEVICE_BUS_EXTENDER,
    IOCTL_VIGEM_BASE + 0x200,
    METHOD_BUFFERED,
    FILE_READ_DATA | FILE_WRITE_DATA,
);
const IOCTL_XUSB_SUBMIT_REPORT: u32 =
    ctl_code(FILE_DEVICE_BUS_EXTENDER, IOCTL_VIGEM_BASE + 0x201, METHOD_BUFFERED, FILE_WRITE_DATA);
const IOCTL_DS4_SUBMIT_REPORT: u32 =
    ctl_code(FILE_DEVICE_BUS_EXTENDER, IOCTL_VIGEM_BASE + 0x202, METHOD_BUFFERED, FILE_WRITE_DATA);
const IOCTL_DS4_REQUEST_NOTIFICATION: u32 =
    ctl_code(FILE_DEVICE_BUS_EXTENDER, IOCTL_VIGEM_BASE + 0x203, METHOD_BUFFERED, FILE_WRITE_DATA);
const IOCTL_XUSB_GET_USER_INDEX: u32 = ctl_code(
    FILE_DEVICE_BUS_EXTENDER,
    IOCTL_VIGEM_BASE + 0x206,
    METHOD_BUFFERED,
    FILE_READ_DATA | FILE_WRITE_DATA,
);
const IOCTL_DS4_AWAIT_OUTPUT_AVAILABLE: u32 = ctl_code(
    FILE_DEVICE_BUS_EXTENDER,
    IOCTL_VIGEM_BASE + 0x207,
    METHOD_BUFFERED,
    FILE_READ_DATA | FILE_WRITE_DATA,
);

// Verify exact MIT ViGEmBusShared.h IOCTL values at compile time.
const _: () = {
    assert!(IOCTL_VIGEM_PLUGIN_TARGET == 0x002A_A004);
    assert!(IOCTL_VIGEM_UNPLUG_TARGET == 0x002A_A008);
    assert!(IOCTL_VIGEM_CHECK_VERSION == 0x002A_A00C);
    assert!(IOCTL_VIGEM_WAIT_DEVICE_READY == 0x002A_A010);
    assert!(IOCTL_XUSB_REQUEST_NOTIFICATION == 0x002A_E804);
    assert!(IOCTL_XUSB_SUBMIT_REPORT == 0x002A_A808);
    assert!(IOCTL_DS4_SUBMIT_REPORT == 0x002A_A80C);
    assert!(IOCTL_DS4_REQUEST_NOTIFICATION == 0x002A_A810);
    assert!(IOCTL_XUSB_GET_USER_INDEX == 0x002A_E81C);
    assert!(IOCTL_DS4_AWAIT_OUTPUT_AVAILABLE == 0x002A_E820);
};

/// Result of submitting a report frame to ViGEmBus.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SubmitOutcome {
    /// Kernel driver accepted and delivered the HID/XUSB report.
    Delivered,
    /// ViGEmBus returned Win32 `259` (`ERROR_NO_MORE_ITEMS` — no URB queued yet); callers MUST NOT
    /// cache this report as delivered so the next frame retries cleanly.
    DroppedNoUrb,
}

/// Returns true if an error message indicates Windows' 4-slot XInput OS bus is full.
pub fn is_xinput_bus_full_error(msg: &str) -> bool {
    msg.contains("XINPUT_BUS_FULL")
}

/// Bitmask (`bits 0..=7`) tracking active 1-based virtual DS4 lane numbers (`DS1..DS8`).
static VIGEM_DS4_LANE_MASK: AtomicU8 = AtomicU8::new(0);

fn claim_ds4_lane() -> u8 {
    let mut cur = VIGEM_DS4_LANE_MASK.load(Ordering::Acquire);
    loop {
        let free = !cur;
        if free == 0 {
            return 0;
        }
        let bit_idx = free.trailing_zeros() as u8;
        let bit = 1u8 << bit_idx;
        match VIGEM_DS4_LANE_MASK.compare_exchange_weak(
            cur,
            cur | bit,
            Ordering::AcqRel,
            Ordering::Acquire,
        ) {
            Ok(_) => return bit_idx + 1,
            Err(next) => cur = next,
        }
    }
}

fn release_ds4_lane(lane_1based: u8) {
    if (1..=8).contains(&lane_1based) {
        let bit = 1u8 << (lane_1based - 1);
        VIGEM_DS4_LANE_MASK.fetch_and(!bit, Ordering::AcqRel);
    }
}

#[repr(C)]
#[derive(Clone, Copy)]
struct VigemCheckVersion {
    size: u32,
    version: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct VigemPluginTarget {
    size: u32,
    serial_no: u32,
    target_type: i32,
    vendor_id: u16,
    product_id: u16,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct VigemUnplugTarget {
    size: u32,
    serial_no: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct VigemWaitDeviceReady {
    size: u32,
    serial_no: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub struct XusbReport {
    pub buttons: u16,
    pub left_trigger: u8,
    pub right_trigger: u8,
    pub thumb_lx: i16,
    pub thumb_ly: i16,
    pub thumb_rx: i16,
    pub thumb_ry: i16,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct XusbSubmitReport {
    size: u32,
    serial_no: u32,
    report: XusbReport,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct XusbRequestNotification {
    size: u32,
    serial_no: u32,
    large_motor: u8,
    small_motor: u8,
    led_number: u8,
    _pad: u8,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct XusbGetUserIndex {
    size: u32,
    serial_no: u32,
    user_index: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub struct Ds4Report {
    pub thumb_lx: u8,
    pub thumb_ly: u8,
    pub thumb_rx: u8,
    pub thumb_ry: u8,
    pub buttons: u16,
    pub special: u8,
    pub trigger_l: u8,
    pub trigger_r: u8,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct Ds4SubmitReport {
    size: u32,
    serial_no: u32,
    report: Ds4Report,
}

/// Extended 63-byte DualShock 4 USB report matching ViGEmBus `DS4_REPORT_EX`
/// (carries buttons, sticks, triggers, 6-axis IMU gyro/accel, battery, and multitouch contacts).
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Ds4ReportEx {
    pub thumb_lx: u8,
    pub thumb_ly: u8,
    pub thumb_rx: u8,
    pub thumb_ry: u8,
    pub buttons_le: [u8; 2],
    pub special: u8,
    pub trigger_l: u8,
    pub trigger_r: u8,
    pub timestamp_le: [u8; 2],
    pub battery_lvl: u8,
    pub gyro_x_le: [u8; 2],
    pub gyro_y_le: [u8; 2],
    pub gyro_z_le: [u8; 2],
    pub accel_x_le: [u8; 2],
    pub accel_y_le: [u8; 2],
    pub accel_z_le: [u8; 2],
    pub _unknown1: [u8; 5],
    pub battery_lvl_special: u8,
    pub _unknown2: [u8; 2],
    pub touch_packets_n: u8,
    pub current_touch: [u8; 9],
    pub previous_touch_0: [u8; 9],
    pub previous_touch_1: [u8; 9],
    pub _reserved: [u8; 3],
}

impl Default for Ds4ReportEx {
    fn default() -> Self {
        Self {
            thumb_lx: 128,
            thumb_ly: 128,
            thumb_rx: 128,
            thumb_ry: 128,
            buttons_le: 8u16.to_le_bytes(),
            special: 0,
            trigger_l: 0,
            trigger_r: 0,
            timestamp_le: [0; 2],
            battery_lvl: 0,
            gyro_x_le: [0; 2],
            gyro_y_le: [0; 2],
            gyro_z_le: [0; 2],
            accel_x_le: [0; 2],
            accel_y_le: [0; 2],
            accel_z_le: [0; 2],
            _unknown1: [0; 5],
            battery_lvl_special: 0x1A, // USB cable attached, full battery
            _unknown2: [0; 2],
            touch_packets_n: 1,
            current_touch: [0, 0x80, 0, 0, 0, 0x80, 0, 0, 0],
            previous_touch_0: [0, 0x80, 0, 0, 0, 0x80, 0, 0, 0],
            previous_touch_1: [0, 0x80, 0, 0, 0, 0x80, 0, 0, 0],
            _reserved: [0; 3],
        }
    }
}

impl Ds4ReportEx {
    /// Downgrade into legacy 10-byte `Ds4Report` if an older ViGEmBus rejects `IOCTL_DS4_SUBMIT_REPORT_EX`.
    pub fn to_basic(self) -> Ds4Report {
        Ds4Report {
            thumb_lx: self.thumb_lx,
            thumb_ly: self.thumb_ly,
            thumb_rx: self.thumb_rx,
            thumb_ry: self.thumb_ry,
            buttons: u16::from_le_bytes(self.buttons_le),
            special: self.special & 0x03,
            trigger_l: self.trigger_l,
            trigger_r: self.trigger_r,
        }
    }
}

#[repr(C, packed(1))]
#[derive(Clone, Copy)]
struct Ds4SubmitReportEx {
    size: u32,
    serial_no: u32,
    report: Ds4ReportEx,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct Ds4OutputReport {
    small_motor: u8,
    large_motor: u8,
    red: u8,
    green: u8,
    blue: u8,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct Ds4RequestNotification {
    size: u32,
    serial_no: u32,
    report: Ds4OutputReport,
}

#[repr(C, packed(1))]
#[derive(Clone, Copy)]
struct Ds4AwaitOutput {
    size: u32,
    serial_no: u32,
    buffer: [u8; 64],
}

const _: () = {
    assert!(size_of::<VigemCheckVersion>() == 8);
    assert!(size_of::<VigemPluginTarget>() == 16);
    assert!(size_of::<VigemUnplugTarget>() == 8);
    assert!(size_of::<VigemWaitDeviceReady>() == 8);
    assert!(size_of::<XusbReport>() == 12);
    assert!(size_of::<XusbSubmitReport>() == 20);
    assert!(size_of::<XusbRequestNotification>() == 12);
    assert!(size_of::<XusbGetUserIndex>() == 12);
    assert!(size_of::<Ds4Report>() == 10);
    assert!(size_of::<Ds4SubmitReport>() == 20);
    assert!(size_of::<Ds4ReportEx>() == 63);
    assert!(size_of::<Ds4SubmitReportEx>() == 71);
    assert!(size_of::<Ds4RequestNotification>() == 16);
    assert!(size_of::<Ds4AwaitOutput>() == 72);
};

/// Shared bidirectional rumble + optional game DS4 lightbar feedback updated by the ViGEmBus listener.
#[derive(Default)]
pub struct FeedbackAtomics {
    rumble_packed: AtomicU32,
    lightbar_packed: AtomicU32,
}

impl FeedbackAtomics {
    pub fn load(&self) -> (u8, u8) {
        let r = self.rumble_packed.load(Ordering::Relaxed);
        (((r >> 8) & 0xFF) as u8, (r & 0xFF) as u8)
    }

    pub fn store(&self, left_large: u8, right_small: u8) {
        let packed = ((left_large as u32) << 8) | (right_small as u32);
        self.rumble_packed.store(packed, Ordering::Relaxed);
    }

    pub fn store_lightbar(&self, r: u8, g: u8, b: u8) {
        let packed = (1u32 << 24) | ((r as u32) << 16) | ((g as u32) << 8) | (b as u32);
        self.lightbar_packed.store(packed, Ordering::Relaxed);
    }

    pub fn load_lightbar(&self) -> Option<[u8; 3]> {
        let v = self.lightbar_packed.load(Ordering::Relaxed);
        if (v & (1u32 << 24)) == 0 {
            None
        } else {
            Some([((v >> 16) & 0xFF) as u8, ((v >> 8) & 0xFF) as u8, (v & 0xFF) as u8])
        }
    }

    pub fn clear_lightbar(&self) {
        self.lightbar_packed.store(0, Ordering::Relaxed);
    }
}

struct SharedHandle(HANDLE);
unsafe impl Send for SharedHandle {}
unsafe impl Sync for SharedHandle {}

impl Drop for SharedHandle {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            let _ = unsafe { CancelIoEx(self.0, None) };
            let _ = unsafe { CloseHandle(self.0) };
        }
    }
}

struct OwnedEvent(HANDLE);
unsafe impl Send for OwnedEvent {}
unsafe impl Sync for OwnedEvent {}

impl OwnedEvent {
    fn new(manual_reset: bool) -> Result<Self, String> {
        let h = unsafe { CreateEventW(None, manual_reset, false, None) }
            .map_err(|e| format!("CreateEventW failed: {e}"))?;
        Ok(Self(h))
    }

    fn signal(&self) {
        let _ = unsafe { SetEvent(self.0) };
    }
}

impl Drop for OwnedEvent {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            let _ = unsafe { CloseHandle(self.0) };
        }
    }
}

fn open_vigem_bus_handle() -> Result<Arc<SharedHandle>, String> {
    let dev_info_raw = unsafe {
        SetupDiGetClassDevsW(
            Some(&GUID_DEVINTERFACE_BUSENUM_VIGEM),
            None,
            None,
            DIGCF_PRESENT | DIGCF_DEVICEINTERFACE,
        )
    }
    .map_err(|e| format!("ViGEmBus SetupDiGetClassDevsW failed: {e}"))?;
    let dev_info = OwnedDevInfo(dev_info_raw);

    let mut idx = 0u32;
    let mut last_err = "ViGEmBus driver interface not found".to_string();
    loop {
        let mut iface = SP_DEVICE_INTERFACE_DATA {
            cbSize: size_of::<SP_DEVICE_INTERFACE_DATA>() as u32,
            ..Default::default()
        };
        if unsafe {
            SetupDiEnumDeviceInterfaces(
                dev_info.0,
                None,
                &GUID_DEVINTERFACE_BUSENUM_VIGEM,
                idx,
                &mut iface,
            )
        }
        .is_err()
        {
            break;
        }
        idx += 1;

        let mut req_size = 0u32;
        let _ = unsafe {
            SetupDiGetDeviceInterfaceDetailW(
                dev_info.0,
                &iface,
                None,
                0,
                Some(&mut req_size),
                None,
            )
        };
        if !(6..=4096).contains(&req_size) {
            continue;
        }

        let mut words = vec![0u32; (req_size as usize).div_ceil(4)];
        let detail_ptr = words.as_mut_ptr() as *mut SP_DEVICE_INTERFACE_DETAIL_DATA_W;
        unsafe {
            (*detail_ptr).cbSize = size_of::<SP_DEVICE_INTERFACE_DETAIL_DATA_W>() as u32;
        }
        if unsafe {
            SetupDiGetDeviceInterfaceDetailW(
                dev_info.0,
                &iface,
                Some(detail_ptr),
                req_size,
                None,
                None,
            )
        }
        .is_err()
        {
            continue;
        }

        let path_ptr = unsafe { std::ptr::addr_of!((*detail_ptr).DevicePath) as *const u16 };
        let handle = unsafe {
            CreateFileW(
                PCWSTR(path_ptr),
                (GENERIC_READ | GENERIC_WRITE).0,
                FILE_SHARE_READ | FILE_SHARE_WRITE,
                None,
                OPEN_EXISTING,
                FILE_FLAG_OVERLAPPED,
                None,
            )
        };
        let Ok(h) = handle else {
            last_err = format!(
                "ViGEmBus CreateFileW failed (Win32 {})",
                unsafe { GetLastError().0 }
            );
            continue;
        };
        if h == INVALID_HANDLE_VALUE {
            continue;
        }
        let shared = Arc::new(SharedHandle(h));
        let ev = OwnedEvent::new(true)?;
        let ver = VigemCheckVersion {
            size: size_of::<VigemCheckVersion>() as u32,
            version: VIGEM_COMMON_VERSION,
        };
        match ioctl_overlapped_timeout(
            shared.0,
            ev.0,
            IOCTL_VIGEM_CHECK_VERSION,
            Some(&ver as *const _ as *const c_void),
            size_of::<VigemCheckVersion>() as u32,
            None,
            0,
            Duration::from_secs(2),
        ) {
            Ok(_) => return Ok(shared),
            Err(code) => {
                last_err = format!("ViGEmBus version check failed (Win32 {code})");
            }
        }
    }
    Err(last_err)
}

#[allow(clippy::too_many_arguments)]
fn ioctl_overlapped_timeout(
    handle: HANDLE,
    event: HANDLE,
    code: u32,
    in_ptr: Option<*const c_void>,
    in_len: u32,
    out_ptr: Option<*mut c_void>,
    out_len: u32,
    timeout: Duration,
) -> Result<u32, u32> {
    let _ = unsafe { ResetEvent(event) };
    let mut ov = OVERLAPPED {
        hEvent: event,
        ..Default::default()
    };
    let mut transferred = 0u32;
    let res = unsafe {
        DeviceIoControl(
            handle,
            code,
            in_ptr,
            in_len,
            out_ptr,
            out_len,
            None,
            Some(&mut ov),
        )
    };
    match res {
        Ok(()) => {
            // Fast path: write-only submits (`out_len == 0`) that complete synchronously require
            // zero extra GetOverlappedResult syscall on the 250-1000 Hz input hot path!
            if out_len == 0 {
                return Ok(0);
            }
            unsafe { GetOverlappedResult(handle, &ov, &mut transferred, true) }
                .map_err(|_| unsafe { GetLastError().0 })?;
            Ok(transferred)
        }
        Err(_) => {
            let err = unsafe { GetLastError() };
            if err != ERROR_IO_PENDING {
                return Err(err.0);
            }
            let wait = unsafe { WaitForSingleObject(event, timeout.as_millis() as u32) };
            if wait == WAIT_OBJECT_0 {
                unsafe { GetOverlappedResult(handle, &ov, &mut transferred, true) }
                    .map_err(|_| unsafe { GetLastError().0 })?;
                Ok(transferred)
            } else {
                let _ = unsafe { CancelIoEx(handle, Some(&ov)) };
                let mut drained = 0u32;
                // If the IRP completed right before CancelIoEx took effect, preserve the real result
                // instead of falsely reporting ERROR_TIMEOUT (1460) and leaking state!
                if unsafe { GetOverlappedResult(handle, &ov, &mut drained, true) }.is_ok() {
                    return Ok(drained);
                }
                Err(1460) // ERROR_TIMEOUT
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn ioctl_overlapped_abortable(
    handle: HANDLE,
    io_event: HANDLE,
    abort_event: HANDLE,
    code: u32,
    in_ptr: Option<*const c_void>,
    in_len: u32,
    out_ptr: Option<*mut c_void>,
    out_len: u32,
) -> Result<u32, u32> {
    let _ = unsafe { ResetEvent(io_event) };
    let mut ov = OVERLAPPED {
        hEvent: io_event,
        ..Default::default()
    };
    let mut transferred = 0u32;
    let res = unsafe {
        DeviceIoControl(
            handle,
            code,
            in_ptr,
            in_len,
            out_ptr,
            out_len,
            None,
            Some(&mut ov),
        )
    };
    match res {
        Ok(()) => {
            // Fast path: write-only submits (`out_len == 0`) that complete synchronously require
            // zero extra GetOverlappedResult syscall on the 250-1000 Hz input hot path!
            if out_len == 0 {
                return Ok(0);
            }
            unsafe { GetOverlappedResult(handle, &ov, &mut transferred, true) }
                .map_err(|_| unsafe { GetLastError().0 })?;
            Ok(transferred)
        }
        Err(_) => {
            let err = unsafe { GetLastError() };
            if err != ERROR_IO_PENDING {
                return Err(err.0);
            }
            // Abort event first so simultaneous signal prefers clean shutdown.
            let handles = [abort_event, io_event];
            let wait = unsafe { WaitForMultipleObjects(&handles, false, u32::MAX) };
            if wait.0 == WAIT_OBJECT_0.0 + 1 {
                unsafe { GetOverlappedResult(handle, &ov, &mut transferred, true) }
                    .map_err(|_| unsafe { GetLastError().0 })?;
                Ok(transferred)
            } else {
                let _ = unsafe { CancelIoEx(handle, Some(&ov)) };
                let mut drained = 0u32;
                let _ = unsafe { GetOverlappedResult(handle, &ov, &mut drained, true) };
                Err(995) // ERROR_OPERATION_ABORTED
            }
        }
    }
}

/// Returns `true` if WHQL ViGEmBus is installed and passes `IOCTL_VIGEM_CHECK_VERSION`.
pub fn probe_vigem_installed() -> bool {
    open_vigem_bus_handle().is_ok()
}

fn plugin_next_serial(
    bus: &SharedHandle,
    ev: &OwnedEvent,
    target_type: i32,
    vendor_id: u16,
    product_id: u16,
) -> Result<u32, String> {
    let mut last_err = 0u32;
    for serial in 1..=64u32 {
        let req = VigemPluginTarget {
            size: size_of::<VigemPluginTarget>() as u32,
            serial_no: serial,
            target_type,
            vendor_id,
            product_id,
        };
        match ioctl_overlapped_timeout(
            bus.0,
            ev.0,
            IOCTL_VIGEM_PLUGIN_TARGET,
            Some(&req as *const _ as *const c_void),
            size_of::<VigemPluginTarget>() as u32,
            None,
            0,
            Duration::from_secs(3),
        ) {
            Ok(_) => {
                let wait_req = VigemWaitDeviceReady {
                    size: size_of::<VigemWaitDeviceReady>() as u32,
                    serial_no: serial,
                };
                if let Err(code) = ioctl_overlapped_timeout(
                    bus.0,
                    ev.0,
                    IOCTL_VIGEM_WAIT_DEVICE_READY,
                    Some(&wait_req as *const _ as *const c_void),
                    size_of::<VigemWaitDeviceReady>() as u32,
                    None,
                    0,
                    Duration::from_secs(4),
                ) {
                    unplug_serial(bus, ev, serial);
                    return Err(format!("ViGEm WAIT_DEVICE_READY failed (Win32 {code})"));
                }
                return Ok(serial);
            }
            Err(code) => {
                last_err = code;
                // Only advance serial on serial-collision errors (87=INVALID_PARAMETER,
                // 183=ALREADY_EXISTS, 5=ACCESS_DENIED); fail fast on timeouts or device loss
                // so we never block 64 x 3s!
                if !matches!(code, 5 | 87 | 183) {
                    return Err(format!(
                        "ViGEm PLUGIN_TARGET failed on serial {serial} (Win32 {code})"
                    ));
                }
            }
        }
    }
    Err(format!(
        "ViGEm PLUGIN_TARGET exhausted serials (last Win32 {last_err})"
    ))
}

fn unplug_serial(bus: &SharedHandle, ev: &OwnedEvent, serial: u32) {
    let req = VigemUnplugTarget {
        size: size_of::<VigemUnplugTarget>() as u32,
        serial_no: serial,
    };
    let _ = ioctl_overlapped_timeout(
        bus.0,
        ev.0,
        IOCTL_VIGEM_UNPLUG_TARGET,
        Some(&req as *const _ as *const c_void),
        size_of::<VigemUnplugTarget>() as u32,
        None,
        0,
        Duration::from_secs(2),
    );
}

/// Plugged ViGEmBus Virtual Xbox 360 target with bidirectional rumble & deterministic XInput masking.
pub struct ViGEmX360Target {
    bus: Arc<SharedHandle>,
    io_event: OwnedEvent,
    serial: u32,
    owned_xinput_bit: u8,
    /// 1-based XInput bus lane (`1..=4`, displayed as `X1..X4`).
    bus_lane: u8,
    abort_event: Arc<OwnedEvent>,
    running: Arc<AtomicBool>,
    notify_thread: Option<JoinHandle<()>>,
}

impl ViGEmX360Target {
    pub fn plugin(feedback: Arc<FeedbackAtomics>) -> Result<Self, String> {
        let bus = open_vigem_bus_handle()?;
        let io_event = OwnedEvent::new(true)?;
        // Allocate abort_event BEFORE plugging a target so failure never leaks a ViGEm serial or XInput bit!
        let abort_event = Arc::new(OwnedEvent::new(true)?);

        // Hold XINPUT_ENUM_GATE across plugin + user-index registration so physical Xbox discovery
        // can NEVER race and attach to our newly spawned ViGEm Xbox 360 target!
        let (serial, owned_xinput_bit, bus_lane) = {
            let _gate = XINPUT_ENUM_GATE.lock();
            let before_mask = snapshot_active_xinput_mask();
            // Fail fast BEFORE plugging a 5th target if all 4 Windows XInput slots (X1-X4) are full!
            if (before_mask & 0x0F) == 0x0F {
                return Err(
                    "XINPUT_BUS_FULL: All 4 Windows XInput slots (X1-X4) are already occupied. Route additional controllers to PlayStation 4 (DS1-DS8) or Native."
                        .into(),
                );
            }
            let serial = plugin_next_serial(&bus, &io_event, VIGEM_TARGET_XBOX360_WIRED, 0, 0)?;

            // Retry IOCTL_XUSB_GET_USER_INDEX + XInput mask delta up to 20 x 25 ms (500 ms total).
            let mut bit = 0u8;
            let mut lane = 0u8;
            for attempt in 0..20u32 {
                if attempt > 0 {
                    thread::sleep(Duration::from_millis(25));
                }
                let mut get_idx = XusbGetUserIndex {
                    size: size_of::<XusbGetUserIndex>() as u32,
                    serial_no: serial,
                    user_index: u32::MAX,
                };
                if ioctl_overlapped_timeout(
                    bus.0,
                    io_event.0,
                    IOCTL_XUSB_GET_USER_INDEX,
                    Some(&get_idx as *const _ as *const c_void),
                    size_of::<XusbGetUserIndex>() as u32,
                    Some(&mut get_idx as *mut _ as *mut c_void),
                    size_of::<XusbGetUserIndex>() as u32,
                    Duration::from_millis(100),
                )
                .is_ok()
                    && get_idx.user_index < 4
                {
                    bit = 1u8 << get_idx.user_index;
                    lane = (get_idx.user_index as u8) + 1;
                    break;
                }
                let diff = snapshot_active_xinput_mask() & !before_mask;
                if diff != 0 {
                    let idx = diff.trailing_zeros() as u8;
                    bit = 1u8 << idx;
                    lane = idx + 1;
                    break;
                }
            }
            if bit == 0 {
                // Never leave an unindexed ghost X360 target plugged when OS XInput slots are exhausted!
                unplug_serial(&bus, &io_event, serial);
                return Err(
                    "XINPUT_BUS_FULL: Windows did not assign an XInput index (4-slot XInput limit reached)."
                        .into(),
                );
            }
            VIGEM_OWNED_XINPUT_MASK.fetch_or(bit, Ordering::SeqCst);
            (serial, bit, lane)
        };

        let running = Arc::new(AtomicBool::new(true));
        let bus_clone = Arc::clone(&bus);
        let abort_clone = Arc::clone(&abort_event);
        let run_clone = Arc::clone(&running);

        let notify_thread = thread::Builder::new()
            .name(format!("pulsepad-vigem-x360-fb-{serial}"))
            .spawn(move || {
                let Ok(ev) = OwnedEvent::new(true) else {
                    return;
                };
                while run_clone.load(Ordering::Relaxed) {
                    let mut req = XusbRequestNotification {
                        size: size_of::<XusbRequestNotification>() as u32,
                        serial_no: serial,
                        large_motor: 0,
                        small_motor: 0,
                        led_number: 0,
                        _pad: 0,
                    };
                    match ioctl_overlapped_abortable(
                        bus_clone.0,
                        ev.0,
                        abort_clone.0,
                        IOCTL_XUSB_REQUEST_NOTIFICATION,
                        Some(&req as *const _ as *const c_void),
                        size_of::<XusbRequestNotification>() as u32,
                        Some(&mut req as *mut _ as *mut c_void),
                        size_of::<XusbRequestNotification>() as u32,
                    ) {
                        Ok(_) => feedback.store(req.large_motor, req.small_motor),
                        Err(_) => break,
                    }
                }
            })
            .ok();

        Ok(Self {
            bus,
            io_event,
            serial,
            owned_xinput_bit,
            bus_lane,
            abort_event,
            running,
            notify_thread,
        })
    }

    /// 1-based XInput bus lane number (`1..=4` => `X1..X4`).
    pub fn bus_slot_number(&self) -> u8 {
        self.bus_lane
    }

    pub fn submit(&self, report: XusbReport) -> Result<SubmitOutcome, String> {
        let req = XusbSubmitReport {
            size: size_of::<XusbSubmitReport>() as u32,
            serial_no: self.serial,
            report,
        };
        match ioctl_overlapped_timeout(
            self.bus.0,
            self.io_event.0,
            IOCTL_XUSB_SUBMIT_REPORT,
            Some(&req as *const _ as *const c_void),
            size_of::<XusbSubmitReport>() as u32,
            None,
            0,
            Duration::from_millis(50),
        ) {
            Ok(_) => Ok(SubmitOutcome::Delivered),
            Err(259) => Ok(SubmitOutcome::DroppedNoUrb), // 259 = ERROR_NO_MORE_ITEMS (no URB queued yet)
            Err(code) => Err(format!("ViGEm XUSB submit failed (Win32 {code})")),
        }
    }

    pub fn unplug(&mut self) {
        if self.serial == 0 {
            return;
        }
        self.running.store(false, Ordering::SeqCst);
        self.abort_event.signal();
        let _ = unsafe { CancelIoEx(self.bus.0, None) };
        if let Some(th) = self.notify_thread.take() {
            let _ = th.join();
        }
        let _gate = XINPUT_ENUM_GATE.lock();
        unplug_serial(&self.bus, &self.io_event, self.serial);
        if self.owned_xinput_bit != 0 {
            VIGEM_OWNED_XINPUT_MASK.fetch_and(!self.owned_xinput_bit, Ordering::SeqCst);
            self.owned_xinput_bit = 0;
        }
        self.bus_lane = 0;
        self.serial = 0;
    }
}

impl Drop for ViGEmX360Target {
    fn drop(&mut self) {
        self.unplug();
    }
}

/// Plugged ViGEmBus Virtual Wired USB DualShock 4 target with extended touchpad/IMU reporting
/// (71-byte `DS4_SUBMIT_REPORT_EX` via `IOCTL_DS4_SUBMIT_REPORT` with legacy fallback) and
/// bidirectional rumble + lightbar feedback.
pub struct ViGEmDs4Target {
    bus: Arc<SharedHandle>,
    io_event: OwnedEvent,
    serial: u32,
    bus_lane: u8,
    use_legacy_submit: bool,
    abort_event: Arc<OwnedEvent>,
    running: Arc<AtomicBool>,
    notify_thread: Option<JoinHandle<()>>,
}

impl ViGEmDs4Target {
    pub fn plugin(feedback: Arc<FeedbackAtomics>) -> Result<Self, String> {
        let bus = open_vigem_bus_handle()?;
        let io_event = OwnedEvent::new(true)?;
        // Allocate abort_event BEFORE plugging so failure never leaks a target or DS4 lane bit!
        let abort_event = Arc::new(OwnedEvent::new(true)?);
        let serial = plugin_next_serial(
            &bus,
            &io_event,
            VIGEM_TARGET_DUALSHOCK4_WIRED,
            0x054C,
            0x05C4,
        )?;
        let bus_lane = claim_ds4_lane();

        let running = Arc::new(AtomicBool::new(true));
        let bus_clone = Arc::clone(&bus);
        let abort_clone = Arc::clone(&abort_event);
        let run_clone = Arc::clone(&running);

        let notify_thread = thread::Builder::new()
            .name(format!("pulsepad-vigem-ds4-fb-{serial}"))
            .spawn(move || {
                let Ok(ev) = OwnedEvent::new(true) else {
                    return;
                };
                let mut use_legacy_notify = false;
                while run_clone.load(Ordering::Relaxed) {
                    if !use_legacy_notify {
                        let mut await_out = Ds4AwaitOutput {
                            size: size_of::<Ds4AwaitOutput>() as u32,
                            serial_no: serial,
                            buffer: [0u8; 64],
                        };
                        match ioctl_overlapped_abortable(
                            bus_clone.0,
                            ev.0,
                            abort_clone.0,
                            IOCTL_DS4_AWAIT_OUTPUT_AVAILABLE,
                            Some(&await_out as *const _ as *const c_void),
                            size_of::<Ds4AwaitOutput>() as u32,
                            Some(&mut await_out as *mut _ as *mut c_void),
                            size_of::<Ds4AwaitOutput>() as u32,
                        ) {
                            Ok(_) => {
                                // Raw DS4 USB Output Report 0x05:
                                // [0]=0x05, [1]=valid_flags (0x01=rumble, 0x02=LED),
                                // [4]=Small(R), [5]=Large(L), [6..9]=RGB
                                if await_out.buffer[0] == 0x05 {
                                    if (await_out.buffer[1] & 0x01) != 0 {
                                        feedback.store(await_out.buffer[5], await_out.buffer[4]);
                                    }
                                    if (await_out.buffer[1] & 0x02) != 0 {
                                        feedback.store_lightbar(
                                            await_out.buffer[6],
                                            await_out.buffer[7],
                                            await_out.buffer[8],
                                        );
                                    }
                                }
                            }
                            Err(code)
                                if code == ERROR_INVALID_FUNCTION.0
                                    || code == ERROR_NOT_SUPPORTED.0 =>
                            {
                                use_legacy_notify = true;
                            }
                            Err(_) => break,
                        }
                    } else {
                        let mut req = Ds4RequestNotification {
                            size: size_of::<Ds4RequestNotification>() as u32,
                            serial_no: serial,
                            report: Ds4OutputReport {
                                small_motor: 0,
                                large_motor: 0,
                                red: 0,
                                green: 0,
                                blue: 0,
                            },
                        };
                        match ioctl_overlapped_abortable(
                            bus_clone.0,
                            ev.0,
                            abort_clone.0,
                            IOCTL_DS4_REQUEST_NOTIFICATION,
                            Some(&req as *const _ as *const c_void),
                            size_of::<Ds4RequestNotification>() as u32,
                            Some(&mut req as *mut _ as *mut c_void),
                            size_of::<Ds4RequestNotification>() as u32,
                        ) {
                            Ok(_) => {
                                feedback.store(req.report.large_motor, req.report.small_motor);
                                feedback.store_lightbar(
                                    req.report.red,
                                    req.report.green,
                                    req.report.blue,
                                );
                            }
                            Err(_) => break,
                        }
                    }
                }
            })
            .ok();

        Ok(Self {
            bus,
            io_event,
            serial,
            bus_lane,
            use_legacy_submit: false,
            abort_event,
            running,
            notify_thread,
        })
    }

    /// 1-based virtual DualShock 4 bus lane (`1..=8` => `DS1..DS8`).
    pub fn bus_slot_number(&self) -> u8 {
        self.bus_lane
    }

    /// True if ViGEmBus accepted 71-byte extended `DS4_SUBMIT_REPORT_EX` (touchpad + 6-axis IMU).
    pub fn is_extended_mode_active(&self) -> bool {
        !self.use_legacy_submit
    }

    pub fn submit(&self, report: Ds4Report) -> Result<SubmitOutcome, String> {
        let req = Ds4SubmitReport {
            size: size_of::<Ds4SubmitReport>() as u32,
            serial_no: self.serial,
            report,
        };
        match ioctl_overlapped_timeout(
            self.bus.0,
            self.io_event.0,
            IOCTL_DS4_SUBMIT_REPORT,
            Some(&req as *const _ as *const c_void),
            size_of::<Ds4SubmitReport>() as u32,
            None,
            0,
            Duration::from_millis(50),
        ) {
            Ok(_) => Ok(SubmitOutcome::Delivered),
            Err(259) => Ok(SubmitOutcome::DroppedNoUrb),
            Err(code) => Err(format!("ViGEm DS4 submit failed (Win32 {code})")),
        }
    }

    /// Submit a full 63-byte extended DS4 report (71-byte packed `DS4_SUBMIT_REPORT_EX` via
    /// `IOCTL_DS4_SUBMIT_REPORT` — ViGEmBus distinguishes legacy 20 B vs extended 71 B by `Size` /
    /// `InputBufferLength`), falling back automatically to legacy 20 B on pre-EX ViGEmBus builds.
    pub fn submit_ex(&mut self, report: Ds4ReportEx) -> Result<SubmitOutcome, String> {
        if self.use_legacy_submit {
            return self.submit(report.to_basic());
        }
        let req = Ds4SubmitReportEx {
            size: size_of::<Ds4SubmitReportEx>() as u32,
            serial_no: self.serial,
            report,
        };
        match ioctl_overlapped_timeout(
            self.bus.0,
            self.io_event.0,
            IOCTL_DS4_SUBMIT_REPORT,
            Some(&req as *const _ as *const c_void),
            size_of::<Ds4SubmitReportEx>() as u32,
            None,
            0,
            Duration::from_millis(50),
        ) {
            Ok(_) => Ok(SubmitOutcome::Delivered),
            Err(259) => Ok(SubmitOutcome::DroppedNoUrb),
            Err(code)
                if code == ERROR_INVALID_FUNCTION.0
                    || code == ERROR_NOT_SUPPORTED.0
                    || code == 24 // ERROR_BAD_LENGTH
                    || code == 87 // ERROR_INVALID_PARAMETER
            =>
            {
                self.use_legacy_submit = true;
                self.submit(report.to_basic())
            }
            Err(code) => Err(format!("ViGEm DS4_EX submit failed (Win32 {code})")),
        }
    }

    pub fn unplug(&mut self) {
        if self.serial == 0 {
            return;
        }
        self.running.store(false, Ordering::SeqCst);
        self.abort_event.signal();
        let _ = unsafe { CancelIoEx(self.bus.0, None) };
        if let Some(th) = self.notify_thread.take() {
            let _ = th.join();
        }
        unplug_serial(&self.bus, &self.io_event, self.serial);
        release_ds4_lane(self.bus_lane);
        self.bus_lane = 0;
        self.serial = 0;
    }
}

impl Drop for ViGEmDs4Target {
    fn drop(&mut self) {
        self.unplug();
    }
}
