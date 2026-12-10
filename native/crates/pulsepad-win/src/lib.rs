//! Windows 10/11 OS integration layer for PulsePad Studio:
//! SetupAPI/Overlapped HID, Physical Xbox Hub, Clean-Room ViGEmBus, Crash-Safe HidHide,
//! WASAPI System/Sink + Win11 Process Loopback + USB Mirror, Self-Healing Bluetooth,
//! Durable Profiles + Zero-Alloc SendInput, Cemuhook DSU, CueBus v1.0, and Modular 4-File Engine.

pub mod bluetooth;
pub mod components;
pub mod cuebus;
pub mod dsu;
pub mod engine;
pub mod hid;
pub mod hidhide;
pub mod profiles;
pub mod virtual_pad;
pub mod wasapi;
pub mod xbox;

use parking_lot::Mutex;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use windows::Win32::System::Console::SetConsoleCtrlHandler;
use windows::core::BOOL;

static CTRL_C_STOP_FLAG: Mutex<Option<Arc<AtomicBool>>> = Mutex::new(None);

unsafe extern "system" fn console_ctrl_handler(_ctrl_type: u32) -> BOOL {
    if let Some(flag) = CTRL_C_STOP_FLAG.lock().as_ref() {
        flag.store(true, Ordering::SeqCst);
        BOOL(1)
    } else {
        BOOL(0)
    }
}

/// Register a process-wide Win32 console Ctrl+C / Ctrl+Break / Close handler that sets `stop`
/// cleanly so CLI utilities (`pulsepad-hil.exe`) always run RAII hardware cleanup (e.g. mic re-mute).
pub fn install_ctrl_c_flag(stop: Arc<AtomicBool>) -> bool {
    *CTRL_C_STOP_FLAG.lock() = Some(stop);
    unsafe { SetConsoleCtrlHandler(Some(console_ctrl_handler), true).is_ok() }
}
