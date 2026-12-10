//! Durable Persistent Profile Store (`%LOCALAPPDATA%\PulsePadStudio\profiles.json`),
//! automatic foreground-window `.exe` game switching, Touchpad-as-Mouse, Gyro-to-Mouse /
//! Gyro-to-Right-Stick, and zero-allocation 1:1 keyboard/mouse/media remap dispatcher via Win32 `SendInput`.
//!
//! Persistence and desktop input invariants:
//! - Durable atomic writes: unique temp file -> `File::sync_all()` -> `MoveFileExW` (3x retry)
//!   with temp cleanup on error.
//! - Non-destructive load: `<= 2 MiB` metadata cap, `.corrupt.<epoch>` backup on parse failure
//!   returning `(ProfileStore, corrupt_recovered: bool)`, NEVER overwriting on `PermissionDenied`.
//! - Zero-allocation `DesktopInputProcessor` with `MapVirtualKeyW(MAPVK_VK_TO_VSC_EX)` scancodes,
//!   `KEYEVENTF_EXTENDEDKEY`, UIPI failed key-up retention (2 s expiry, cleared on re-press), and
//!   support for `EdgeFnL..EdgeBrp` + `XboxShare`.

use parking_lot::Mutex;
use pulsepad_core::{
    ControllerInputState, ControllerProfile, GyroActivation, GyroAimMode, ImuCalibration,
    MAX_PROFILE_FILE_BYTES, ProfileStore, RemapAction, RemappableInput, TouchpadMode, buttons,
};
use std::fs::{self, OpenOptions};
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use windows::Win32::Foundation::{CloseHandle, GetLastError, MAX_PATH};
use windows::Win32::Storage::FileSystem::{
    MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH, MoveFileExW,
};
use windows::Win32::System::Threading::{
    OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    INPUT, INPUT_0, INPUT_KEYBOARD, INPUT_MOUSE, KEYBD_EVENT_FLAGS, KEYBDINPUT,
    KEYEVENTF_EXTENDEDKEY, KEYEVENTF_KEYUP, MAP_VIRTUAL_KEY_TYPE, MOUSEEVENTF_LEFTDOWN,
    MOUSEEVENTF_LEFTUP, MOUSEEVENTF_MIDDLEDOWN, MOUSEEVENTF_MIDDLEUP, MOUSEEVENTF_MOVE,
    MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP, MOUSEEVENTF_WHEEL, MOUSEEVENTF_XDOWN,
    MOUSEEVENTF_XUP, MOUSEINPUT, MapVirtualKeyW, SendInput, VIRTUAL_KEY, VK_MEDIA_PLAY_PAUSE,
    VK_VOLUME_DOWN, VK_VOLUME_MUTE, VK_VOLUME_UP,
};
use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};
use windows::core::{PCWSTR, PWSTR};

const MAPVK_VK_TO_VSC_EX: MAP_VIRTUAL_KEY_TYPE = MAP_VIRTUAL_KEY_TYPE(4);

static PROFILE_SAVE_LOCK: Mutex<()> = Mutex::new(());
static PROFILE_TMP_SEQ: AtomicU64 = AtomicU64::new(1);

/// Default persistent storage path: `%LOCALAPPDATA%\PulsePadStudio\profiles.json`.
pub fn default_profile_store_path() -> PathBuf {
    let base = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    base.join("PulsePadStudio").join("profiles.json")
}

/// Load the profile store from `%LOCALAPPDATA%\PulsePadStudio\profiles.json`.
/// Returns `(ProfileStore, corrupt_recovered)`.
pub fn load_profile_store() -> (ProfileStore, bool) {
    load_profile_store_from_path(&default_profile_store_path())
}

/// Non-destructive, size-capped profile store loader with `.corrupt.<epoch>` quarantine.
pub fn load_profile_store_from_path(path: &Path) -> (ProfileStore, bool) {
    let meta = match fs::metadata(path) {
        Ok(m) => m,
        Err(e) if e.kind() == ErrorKind::NotFound => {
            let store = ProfileStore::with_builtin_presets();
            let _ = save_profile_store_to_path(path, &store);
            return (store, false);
        }
        Err(e) if e.kind() == ErrorKind::PermissionDenied => {
            // Never overwrite a locked/permission-denied user file!
            return (ProfileStore::with_builtin_presets(), false);
        }
        Err(_) => {
            return (ProfileStore::with_builtin_presets(), false);
        }
    };

    if meta.len() > MAX_PROFILE_FILE_BYTES {
        backup_corrupt_profile_file(path);
        let store = ProfileStore::with_builtin_presets();
        let _ = save_profile_store_to_path(path, &store);
        return (store, true);
    }

    match fs::read_to_string(path) {
        Ok(text) => match serde_json::from_str::<ProfileStore>(&text) {
            Ok(mut store) => {
                store.sanitize_and_validate();
                (store, false)
            }
            Err(_) => {
                backup_corrupt_profile_file(path);
                let store = ProfileStore::with_builtin_presets();
                let _ = save_profile_store_to_path(path, &store);
                (store, true)
            }
        },
        Err(e) if e.kind() == ErrorKind::PermissionDenied => {
            // Never overwrite on PermissionDenied!
            (ProfileStore::with_builtin_presets(), false)
        }
        Err(_) => (ProfileStore::with_builtin_presets(), false),
    }
}

fn backup_corrupt_profile_file(path: &Path) {
    let epoch = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let backup = path.with_extension(format!("json.corrupt.{epoch}"));
    let _ = fs::rename(path, backup);
}

/// Atomically and durably persist the profile store to `%LOCALAPPDATA%\PulsePadStudio\profiles.json`.
pub fn save_profile_store(store: &ProfileStore) -> Result<(), String> {
    save_profile_store_to_path(&default_profile_store_path(), store)
}

/// Durable atomic write (`unique .tmp` -> `File::sync_all()` -> `MoveFileExW` 3x retry + cleanup).
pub fn save_profile_store_to_path(path: &Path, store: &ProfileStore) -> Result<(), String> {
    let _guard = PROFILE_SAVE_LOCK.lock();
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("create_dir_all failed: {e}"))?;
    }
    let json = serde_json::to_string_pretty(store)
        .map_err(|e| format!("profile serialize failed: {e}"))?;
    if (json.len() as u64) > MAX_PROFILE_FILE_BYTES {
        return Err(format!(
            "profile store exceeds {} byte safety cap",
            MAX_PROFILE_FILE_BYTES
        ));
    }

    let seq = PROFILE_TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp = path.with_extension(format!("json.tmp.{}.{seq}", std::process::id()));
    {
        let mut f = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp)
            .map_err(|e| format!("open temp profile store failed: {e}"))?;
        if let Err(e) = f.write_all(json.as_bytes()).and_then(|()| f.sync_all()) {
            drop(f);
            let _ = fs::remove_file(&tmp);
            return Err(format!("write/sync temp profile store failed: {e}"));
        }
    }

    let src_w: Vec<u16> = tmp
        .to_string_lossy()
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    let dst_w: Vec<u16> = path
        .to_string_lossy()
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();

    let mut last_err = String::new();
    for delay_ms in [0u64, 20, 50, 100] {
        if delay_ms > 0 {
            std::thread::sleep(Duration::from_millis(delay_ms));
        }
        if unsafe {
            MoveFileExW(
                PCWSTR(src_w.as_ptr()),
                PCWSTR(dst_w.as_ptr()),
                MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
            )
        }
        .is_ok()
        {
            return Ok(());
        }
        last_err = format!("MoveFileExW profile store failed (Win32 {})", unsafe {
            GetLastError().0
        });
    }
    let _ = fs::remove_file(&tmp);
    Err(last_err)
}

/// Resolve the lowercase executable filename (e.g., `"cod.exe"`, `"chrome.exe"`) of the current
/// Windows foreground window for automatic game-profile switching.
pub fn foreground_process_exe_name() -> Option<String> {
    unsafe {
        let hwnd = GetForegroundWindow();
        if hwnd.0.is_null() {
            return None;
        }
        let mut pid = 0u32;
        let _ = GetWindowThreadProcessId(hwnd, Some(&mut pid));
        if pid == 0 {
            return None;
        }
        let Ok(proc_h) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else {
            return None;
        };
        let mut buf = [0u16; MAX_PATH as usize * 2];
        let mut size = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(
            proc_h,
            PROCESS_NAME_WIN32,
            PWSTR(buf.as_mut_ptr()),
            &mut size,
        )
        .is_ok();
        let _ = CloseHandle(proc_h);
        if !ok || size == 0 {
            return None;
        }
        let full = String::from_utf16_lossy(&buf[..size as usize]);
        let name = full.rsplit(['\\', '/']).next()?.to_ascii_lowercase();
        if name.is_empty() { None } else { Some(name) }
    }
}

/// Zero-allocation 256-bit set for virtual keys `0x00..=0xFF`.
#[derive(Clone, Copy, Default)]
struct VkBitset([u64; 4]);

impl VkBitset {
    #[inline]
    fn set(&mut self, vk: u16) {
        if vk < 256 {
            self.0[(vk >> 6) as usize] |= 1u64 << (vk & 63);
        }
    }

    #[inline]
    fn clear(&mut self, vk: u16) {
        if vk < 256 {
            self.0[(vk >> 6) as usize] &= !(1u64 << (vk & 63));
        }
    }

    #[inline]
    fn contains(&self, vk: u16) -> bool {
        vk < 256 && (self.0[(vk >> 6) as usize] & (1u64 << (vk & 63))) != 0
    }

    #[inline]
    fn is_empty(&self) -> bool {
        self.0 == [0; 4]
    }

    fn clear_all(&mut self) {
        self.0 = [0; 4];
    }
}

/// Per-controller zero-allocation stateful processor for Touchpad-as-Mouse, Gyro, and 1:1 desktop bindings.
pub struct DesktopInputProcessor {
    prev_t0_active: bool,
    prev_t0_id: u8,
    prev_t0_x: u16,
    prev_t0_y: u16,
    t0_down_at: Option<Instant>,
    t0_down_x: u16,
    t0_down_y: u16,
    t0_moved_far: bool,
    prev_two_finger: bool,
    two_finger_down_at: Option<Instant>,
    two_finger_scrolled: bool,
    prev_two_y: f32,
    scroll_accum: f32,
    mouse_rem_x: f32,
    mouse_rem_y: f32,
    smooth_yaw: f32,
    smooth_pitch: f32,
    last_gyro_tick: Option<Instant>,
    held_vk: VkBitset,
    pending_uipi_vk: [Option<(u16, Instant)>; 16],
    held_mouse_mask: u8,
    held_media_mask: u8,
}

impl DesktopInputProcessor {
    pub fn new() -> Self {
        Self {
            prev_t0_active: false,
            prev_t0_id: 0,
            prev_t0_x: 0,
            prev_t0_y: 0,
            t0_down_at: None,
            t0_down_x: 0,
            t0_down_y: 0,
            t0_moved_far: false,
            prev_two_finger: false,
            two_finger_down_at: None,
            two_finger_scrolled: false,
            prev_two_y: 0.0,
            scroll_accum: 0.0,
            mouse_rem_x: 0.0,
            mouse_rem_y: 0.0,
            smooth_yaw: 0.0,
            smooth_pitch: 0.0,
            last_gyro_tick: None,
            held_vk: VkBitset::default(),
            pending_uipi_vk: [None; 16],
            held_mouse_mask: 0,
            held_media_mask: 0,
        }
    }

    /// Release all currently held synthetic keyboard/mouse keys immediately so zero stuck keys can occur.
    pub fn release_all_held(&mut self) {
        for vk in 0x08u16..=0xFE {
            if self.held_vk.contains(vk) {
                let _ = send_vk(vk, false);
            }
        }
        self.held_vk.clear_all();
        for slot in &mut self.pending_uipi_vk {
            if let Some((vk, _)) = slot.take() {
                let _ = send_vk(vk, false);
            }
        }
        for mb in 0..5u8 {
            if (self.held_mouse_mask & (1 << mb)) != 0 {
                let _ = send_mouse_button(mb, false);
            }
        }
        self.held_mouse_mask = 0;
        self.held_media_mask = 0;
        self.prev_t0_active = false;
        self.prev_two_finger = false;
        self.mouse_rem_x = 0.0;
        self.mouse_rem_y = 0.0;
        self.scroll_accum = 0.0;
        self.smooth_yaw = 0.0;
        self.smooth_pitch = 0.0;
        self.last_gyro_tick = None;
    }

    /// Process one controller input frame:
    /// - Dispatches Touchpad-as-Mouse & 1:1 keyboard/mouse/media remaps via `SendInput` (zero heap allocs).
    /// - Returns `(gyro_rs_dx, gyro_rs_dy)` to blend into the virtual right stick when `GyroAimMode::RightStick`.
    pub fn process_frame(
        &mut self,
        input: &ControllerInputState,
        imu_cal: &ImuCalibration,
        profile: &ControllerProfile,
        allow_desktop_injection: bool,
    ) -> (f32, f32) {
        if !allow_desktop_injection {
            if !self.held_vk.is_empty() || self.held_mouse_mask != 0 {
                self.release_all_held();
            }
            return (0.0, 0.0);
        }

        let mut mouse_dx = 0.0f32;
        let mut mouse_dy = 0.0f32;

        // 1. Touchpad-as-Mouse (only on pads that have a physical touchpad)
        if profile.touchpad.mode == TouchpadMode::MouseTrackpad && input.model.touchpad_max_x() > 0
        {
            let (tdx, tdy) = self.process_touchpad_mouse(input, profile);
            mouse_dx += tdx;
            mouse_dy += tdy;
        } else {
            self.prev_t0_active = false;
            self.prev_two_finger = false;
        }

        // 2. Calibrated 6-axis Gyro (Mouse or Right Stick; Sony controllers only)
        let mut gyro_rs = (0.0f32, 0.0f32);
        let gyro_active = input.model.is_sony() && is_gyro_active(input, profile.gyro.activation);
        let now = Instant::now();
        let dt_secs = self
            .last_gyro_tick
            .map(|prev| now.duration_since(prev).as_secs_f32().clamp(0.001, 0.05))
            .unwrap_or(0.004);
        self.last_gyro_tick = Some(now);

        if profile.gyro.mode != GyroAimMode::Off && gyro_active {
            let deg_s = imu_cal.gyro_deg_per_sec(input.gyro);
            let raw_yaw = -deg_s[1];
            let raw_pitch = if profile.gyro.invert_y {
                deg_s[0]
            } else {
                -deg_s[0]
            };
            let sm = if profile.gyro.smoothing.is_finite() {
                profile.gyro.smoothing.clamp(0.0, 0.85)
            } else {
                0.25
            };
            let alpha = 1.0 - sm;
            self.smooth_yaw += (raw_yaw - self.smooth_yaw) * alpha;
            self.smooth_pitch += (raw_pitch - self.smooth_pitch) * alpha;

            let sx = if profile.gyro.sensitivity_x.is_finite() {
                profile.gyro.sensitivity_x.clamp(0.1, 5.0)
            } else {
                1.0
            };
            let sy = if profile.gyro.sensitivity_y.is_finite() {
                profile.gyro.sensitivity_y.clamp(0.1, 5.0)
            } else {
                1.0
            };
            match profile.gyro.mode {
                GyroAimMode::Off => {}
                GyroAimMode::Mouse => {
                    mouse_dx += self.smooth_yaw * dt_secs * 18.0 * sx;
                    mouse_dy += self.smooth_pitch * dt_secs * 18.0 * sy;
                }
                GyroAimMode::RightStick => {
                    gyro_rs = (
                        (self.smooth_yaw * 0.006 * sx).clamp(-1.0, 1.0),
                        (self.smooth_pitch * 0.006 * sy).clamp(-1.0, 1.0),
                    );
                }
            }
        } else {
            self.smooth_yaw = 0.0;
            self.smooth_pitch = 0.0;
        }

        if mouse_dx.is_finite() && mouse_dy.is_finite() && (mouse_dx.abs() > 1e-4 || mouse_dy.abs() > 1e-4) {
            self.mouse_rem_x += mouse_dx;
            self.mouse_rem_y += mouse_dy;
            let ix = self.mouse_rem_x.trunc() as i32;
            let iy = self.mouse_rem_y.trunc() as i32;
            if ix != 0 || iy != 0 {
                self.mouse_rem_x -= ix as f32;
                self.mouse_rem_y -= iy as f32;
                send_mouse_move(ix, iy);
            }
        }

        // 3. Strictly 1:1 keyboard, mouse button, and media key remappings
        self.process_button_desktop_remaps(input, profile, now);

        gyro_rs
    }

    fn process_touchpad_mouse(
        &mut self,
        input: &ControllerInputState,
        profile: &ControllerProfile,
    ) -> (f32, f32) {
        let t0 = input.touches[0];
        let t1 = input.touches[1];
        let mut dx = 0.0f32;
        let mut dy = 0.0f32;

        if t0.active && t1.active {
            let avg_y = (t0.y as f32 + t1.y as f32) * 0.5;
            if !self.prev_two_finger {
                self.prev_two_finger = true;
                self.two_finger_down_at = Some(Instant::now());
                self.two_finger_scrolled = false;
                self.prev_two_y = avg_y;
                self.scroll_accum = 0.0;
            } else if profile.touchpad.two_finger_scroll {
                let delta_y = avg_y - self.prev_two_y;
                self.prev_two_y = avg_y;
                if delta_y.abs() > 1.5 {
                    self.scroll_accum += -delta_y * 0.65;
                    let steps = (self.scroll_accum / 24.0).trunc() as i32;
                    if steps != 0 {
                        self.scroll_accum -= (steps * 24) as f32;
                        self.two_finger_scrolled = true;
                        send_mouse_wheel(steps * 120);
                    }
                }
            }
            self.prev_t0_active = false;
            return (0.0, 0.0);
        }

        if self.prev_two_finger {
            if profile.touchpad.two_finger_right_click
                && !self.two_finger_scrolled
                && self
                    .two_finger_down_at
                    .is_some_and(|t| t.elapsed() < Duration::from_millis(220))
            {
                let _ = send_mouse_button(1, true);
                let _ = send_mouse_button(1, false);
            }
            self.prev_two_finger = false;
            self.two_finger_down_at = None;
            return (0.0, 0.0);
        }

        if t0.active {
            if !self.prev_t0_active || self.prev_t0_id != t0.tracking_id {
                self.prev_t0_active = true;
                self.prev_t0_id = t0.tracking_id;
                self.prev_t0_x = t0.x;
                self.prev_t0_y = t0.y;
                self.t0_down_at = Some(Instant::now());
                self.t0_down_x = t0.x;
                self.t0_down_y = t0.y;
                self.t0_moved_far = false;
            } else {
                let raw_dx = t0.x as i32 - self.prev_t0_x as i32;
                let raw_dy = t0.y as i32 - self.prev_t0_y as i32;
                self.prev_t0_x = t0.x;
                self.prev_t0_y = t0.y;
                if raw_dx.abs() < 320 && raw_dy.abs() < 320 {
                    let sens = if profile.touchpad.sensitivity.is_finite() {
                        profile.touchpad.sensitivity.clamp(0.2, 4.0) * 0.9
                    } else {
                        0.9
                    };
                    dx = raw_dx as f32 * sens;
                    dy = raw_dy as f32 * sens;
                }
                let dist = (t0.x as i32 - self.t0_down_x as i32).abs()
                    + (t0.y as i32 - self.t0_down_y as i32).abs();
                if dist > 28 {
                    self.t0_moved_far = true;
                }
            }
        } else if self.prev_t0_active {
            if profile.touchpad.tap_to_click
                && !self.t0_moved_far
                && self
                    .t0_down_at
                    .is_some_and(|t| t.elapsed() < Duration::from_millis(190))
            {
                let _ = send_mouse_button(0, true);
                let _ = send_mouse_button(0, false);
            }
            self.prev_t0_active = false;
            self.t0_down_at = None;
        }

        (dx, dy)
    }

    fn process_button_desktop_remaps(
        &mut self,
        input: &ControllerInputState,
        profile: &ControllerProfile,
        now: Instant,
    ) {
        let mut desired_vk = VkBitset::default();
        let mut desired_mouse = 0u8;
        let mut desired_media = 0u8;

        for entry in &profile.remaps {
            if !is_physical_pressed(input, entry.input) {
                continue;
            }
            match entry.action {
                RemapAction::KeyboardVk(vk) if (0x08..=0xFE).contains(&vk) => {
                    desired_vk.set(vk);
                }
                RemapAction::MouseButton(mb) if mb < 5 => {
                    desired_mouse |= 1u8 << mb;
                }
                RemapAction::MediaKey(mk) if mk < 4 => {
                    desired_media |= 1u8 << mk;
                }
                _ => {}
            }
        }

        // Retry any UIPI-blocked key-ups (expire after 2 s, or clear immediately if freshly re-pressed)
        for slot in &mut self.pending_uipi_vk {
            if let Some((vk, failed_at)) = *slot
                && (desired_vk.contains(vk)
                    || now.duration_since(failed_at) > Duration::from_secs(2)
                    || send_vk(vk, false))
            {
                *slot = None;
            }
        }

        // Keyboard diffs (zero heap allocs)
        for vk in 0x08u16..=0xFE {
            let want = desired_vk.contains(vk);
            let have = self.held_vk.contains(vk);
            if want && !have {
                if send_vk(vk, true) {
                    self.held_vk.set(vk);
                }
            } else if !want && have {
                self.held_vk.clear(vk);
                if !send_vk(vk, false) {
                    // Retain failed key-up for UIPI retry (2 s TTL)
                    if let Some(empty) = self.pending_uipi_vk.iter_mut().find(|s| s.is_none()) {
                        *empty = Some((vk, now));
                    }
                }
            }
        }

        // Mouse button diffs
        for mb in 0..5u8 {
            let bit = 1u8 << mb;
            let want = (desired_mouse & bit) != 0;
            let have = (self.held_mouse_mask & bit) != 0;
            if want && !have {
                let _ = send_mouse_button(mb, true);
            } else if !want && have {
                let _ = send_mouse_button(mb, false);
            }
        }
        self.held_mouse_mask = desired_mouse;

        // Media key rising-edge pulses
        let new_media = desired_media & !self.held_media_mask;
        for mk in 0..4u8 {
            if (new_media & (1u8 << mk)) != 0 {
                let vk = match mk {
                    0 => VK_VOLUME_UP.0,
                    1 => VK_VOLUME_DOWN.0,
                    2 => VK_MEDIA_PLAY_PAUSE.0,
                    _ => VK_VOLUME_MUTE.0,
                };
                let _ = send_vk(vk, true);
                let _ = send_vk(vk, false);
            }
        }
        self.held_media_mask = desired_media;
    }
}

impl Default for DesktopInputProcessor {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for DesktopInputProcessor {
    fn drop(&mut self) {
        self.release_all_held();
    }
}

fn is_gyro_active(input: &ControllerInputState, act: GyroActivation) -> bool {
    match act {
        GyroActivation::AlwaysOn => true,
        GyroActivation::HoldL2 => input.l2 > 40 || (input.buttons & buttons::L2_DIGITAL) != 0,
        GyroActivation::TouchpadTouch => input.touches[0].active || input.touches[1].active,
        GyroActivation::HoldMuteButton => (input.buttons & buttons::MUTE_BUTTON) != 0,
    }
}

fn is_physical_pressed(input: &ControllerInputState, p: RemappableInput) -> bool {
    let b = input.buttons;
    match p {
        RemappableInput::Cross => (b & buttons::CROSS) != 0,
        RemappableInput::Circle => (b & buttons::CIRCLE) != 0,
        RemappableInput::Square => (b & buttons::SQUARE) != 0,
        RemappableInput::Triangle => (b & buttons::TRIANGLE) != 0,
        RemappableInput::L1 => (b & buttons::L1) != 0,
        RemappableInput::R1 => (b & buttons::R1) != 0,
        RemappableInput::L2Digital => input.l2 > 32 || (b & buttons::L2_DIGITAL) != 0,
        RemappableInput::R2Digital => input.r2 > 32 || (b & buttons::R2_DIGITAL) != 0,
        RemappableInput::L3 => (b & buttons::L3) != 0,
        RemappableInput::R3 => (b & buttons::R3) != 0,
        RemappableInput::CreateShare => (b & buttons::SHARE_CREATE) != 0,
        RemappableInput::Options => (b & buttons::OPTIONS) != 0,
        RemappableInput::PsButton => (b & buttons::PS) != 0,
        RemappableInput::TouchpadClick => (b & buttons::TOUCHPAD_CLICK) != 0,
        RemappableInput::TouchpadLeft => {
            (b & buttons::TOUCHPAD_CLICK) != 0
                && input.touches.iter().any(|t| t.active && t.x < 960)
        }
        RemappableInput::TouchpadRight => {
            (b & buttons::TOUCHPAD_CLICK) != 0
                && input.touches.iter().any(|t| t.active && t.x >= 960)
        }
        RemappableInput::MuteButton => (b & buttons::MUTE_BUTTON) != 0,
        RemappableInput::DpadUp => (b & buttons::DPAD_UP) != 0,
        RemappableInput::DpadDown => (b & buttons::DPAD_DOWN) != 0,
        RemappableInput::DpadLeft => (b & buttons::DPAD_LEFT) != 0,
        RemappableInput::DpadRight => (b & buttons::DPAD_RIGHT) != 0,
        RemappableInput::EdgeFnL => (b & buttons::EDGE_FN_L) != 0,
        RemappableInput::EdgeFnR => (b & buttons::EDGE_FN_R) != 0,
        RemappableInput::EdgeBlp => (b & buttons::EDGE_BLP) != 0,
        RemappableInput::EdgeBrp => (b & buttons::EDGE_BRP) != 0,
        RemappableInput::XboxShare => (b & buttons::XBOX_SHARE) != 0,
    }
}

/// Dispatch one keyboard press/release with hardware scancode (`MAPVK_VK_TO_VSC_EX`) and
/// `KEYEVENTF_EXTENDEDKEY` so DirectInput / RawInput games recognize extended keys accurately.
fn send_vk(vk: u16, down: bool) -> bool {
    if !(0x08..=0xFE).contains(&vk) {
        return false;
    }
    let sc_ext = unsafe { MapVirtualKeyW(vk as u32, MAPVK_VK_TO_VSC_EX) };
    let w_scan = (sc_ext & 0xFF) as u16;
    let is_ext = (sc_ext & 0xFF00) == 0xE000 || (sc_ext & 0xFF00) == 0xE100;
    let mut flags = KEYBD_EVENT_FLAGS(0);
    if is_ext {
        flags |= KEYEVENTF_EXTENDEDKEY;
    }
    if !down {
        flags |= KEYEVENTF_KEYUP;
    }
    let inp = INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: VIRTUAL_KEY(vk),
                wScan: w_scan,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: 0,
            },
        },
    };
    unsafe { SendInput(&[inp], std::mem::size_of::<INPUT>() as i32) == 1 }
}

fn send_mouse_move(dx: i32, dy: i32) {
    let inp = INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 {
            mi: MOUSEINPUT {
                dx,
                dy,
                mouseData: 0,
                dwFlags: MOUSEEVENTF_MOVE,
                time: 0,
                dwExtraInfo: 0,
            },
        },
    };
    unsafe {
        let _ = SendInput(&[inp], std::mem::size_of::<INPUT>() as i32);
    }
}

fn send_mouse_wheel(delta: i32) {
    let inp = INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 {
            mi: MOUSEINPUT {
                dx: 0,
                dy: 0,
                mouseData: delta as u32,
                dwFlags: MOUSEEVENTF_WHEEL,
                time: 0,
                dwExtraInfo: 0,
            },
        },
    };
    unsafe {
        let _ = SendInput(&[inp], std::mem::size_of::<INPUT>() as i32);
    }
}

fn send_mouse_button(btn: u8, down: bool) -> bool {
    let (flags, data) = match (btn, down) {
        (0, true) => (MOUSEEVENTF_LEFTDOWN, 0),
        (0, false) => (MOUSEEVENTF_LEFTUP, 0),
        (1, true) => (MOUSEEVENTF_RIGHTDOWN, 0),
        (1, false) => (MOUSEEVENTF_RIGHTUP, 0),
        (2, true) => (MOUSEEVENTF_MIDDLEDOWN, 0),
        (2, false) => (MOUSEEVENTF_MIDDLEUP, 0),
        (3, true) => (MOUSEEVENTF_XDOWN, 1),
        (3, false) => (MOUSEEVENTF_XUP, 1),
        (_, true) => (MOUSEEVENTF_XDOWN, 2),
        (_, false) => (MOUSEEVENTF_XUP, 2),
    };
    let inp = INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 {
            mi: MOUSEINPUT {
                dx: 0,
                dy: 0,
                mouseData: data,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: 0,
            },
        },
    };
    unsafe { SendInput(&[inp], std::mem::size_of::<INPUT>() as i32) == 1 }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn durable_save_and_corrupt_quarantine_and_size_cap_work() {
        let dir = std::env::temp_dir().join(format!(
            "pulsepad_prof_test_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("profiles.json");

        // 1. Clean save & reload roundtrip
        let store = ProfileStore::with_builtin_presets();
        save_profile_store_to_path(&path, &store).expect("atomic durable save");
        let (loaded, recovered) = load_profile_store_from_path(&path);
        assert!(!recovered);
        assert_eq!(loaded.schema_version, 2);
        assert_eq!(loaded.profiles.len(), store.profiles.len());

        // 2. Corrupt JSON triggers backup + recovery flag = true
        fs::write(&path, "{broken json!!!").unwrap();
        let (loaded2, recovered2) = load_profile_store_from_path(&path);
        assert!(recovered2);
        assert!(!loaded2.profiles.is_empty());
        let has_backup = fs::read_dir(&dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .any(|e| e.file_name().to_string_lossy().contains(".corrupt."));
        assert!(has_backup, "corrupt file must be backed up, not lost");

        // 3. Oversized (> 2 MiB) file rejected safely & recovered
        let huge = vec![b' '; (MAX_PROFILE_FILE_BYTES as usize) + 128];
        fs::write(&path, huge).unwrap();
        let (_loaded3, recovered3) = load_profile_store_from_path(&path);
        assert!(recovered3);

        let _ = fs::remove_dir_all(&dir);
    }
}
