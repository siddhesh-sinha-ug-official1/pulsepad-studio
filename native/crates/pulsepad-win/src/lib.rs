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
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::PathBuf;
use std::sync::{Arc, Once};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};
use windows::Win32::Foundation::HANDLE;
use windows::Win32::System::Console::SetConsoleCtrlHandler;
use windows::Win32::System::Threading::{
    AvRevertMmThreadCharacteristics, AvSetMmThreadCharacteristicsW, GetCurrentThread,
    GetThreadPriority, SetThreadPriority, THREAD_PRIORITY, THREAD_PRIORITY_HIGHEST,
};
use windows::core::{BOOL, PCWSTR, w};

static CTRL_C_STOP_FLAG: Mutex<Option<Arc<AtomicBool>>> = Mutex::new(None);
static PANIC_HOOK_ONCE: Once = Once::new();
static CRASH_LOG_LOCK: Mutex<()> = Mutex::new(());

/// Scoped RAII real-time thread priority guard using Windows MMCSS (`"Pro Audio"` or `"Games"`)
/// with automatic fallback to `THREAD_PRIORITY_HIGHEST`, reverting cleanly on `Drop`.
pub struct MmcssGuard {
    mmcss_handle: Option<HANDLE>,
    prev_priority: Option<i32>,
}

impl MmcssGuard {
    pub fn enter_pro_audio() -> Option<Self> {
        Self::enter_task(w!("Pro Audio"))
    }

    pub fn enter_games() -> Option<Self> {
        Self::enter_task(w!("Games"))
    }

    fn enter_task(task_name: PCWSTR) -> Option<Self> {
        let mut task_idx = 0u32;
        if let Ok(h) = unsafe { AvSetMmThreadCharacteristicsW(task_name, &mut task_idx) }
            && !h.is_invalid()
        {
            return Some(Self {
                mmcss_handle: Some(h),
                prev_priority: None,
            });
        }
        // Fallback if MMCSS service is unavailable or task quota reached: boost thread priority cleanly.
        let cur = unsafe { GetCurrentThread() };
        let prev = unsafe { GetThreadPriority(cur) };
        if unsafe { SetThreadPriority(cur, THREAD_PRIORITY_HIGHEST) }.is_ok() {
            Some(Self {
                mmcss_handle: None,
                prev_priority: (prev != i32::MAX).then_some(prev),
            })
        } else {
            None
        }
    }
}

impl Drop for MmcssGuard {
    fn drop(&mut self) {
        if let Some(h) = self.mmcss_handle.take() {
            let _ = unsafe { AvRevertMmThreadCharacteristics(h) };
        }
        if let Some(prev) = self.prev_priority.take() {
            let cur = unsafe { GetCurrentThread() };
            let _ = unsafe { SetThreadPriority(cur, THREAD_PRIORITY(prev)) };
        }
    }
}

fn replace_ascii_case_insensitive(haystack: &str, needle: &str, replacement: &str) -> String {
    if needle.is_empty() || needle.len() > haystack.len() || !needle.is_ascii() {
        return haystack.to_string();
    }
    let hay_bytes = haystack.as_bytes();
    let needle_bytes = needle.as_bytes();
    let mut out = String::with_capacity(haystack.len());
    let mut i = 0;
    while i < hay_bytes.len() {
        if i + needle_bytes.len() <= hay_bytes.len()
            && hay_bytes[i..i + needle_bytes.len()].eq_ignore_ascii_case(needle_bytes)
        {
            out.push_str(replacement);
            i += needle_bytes.len();
        } else if let Some(ch) = haystack[i..].chars().next() {
            out.push(ch);
            i += ch.len_utf8();
        } else {
            break;
        }
    }
    out
}

fn is_path_sep_or_end(b: u8) -> bool {
    matches!(
        b,
        b'\\' | b'/' | b' ' | b'\t' | b'"' | b'\'' | b'<' | b'>' | b'|' | b')' | b']' | b',' | b';'
    )
}

/// Redact Windows user profile paths (`C:\Users\<Name>`, `C:/Users/<Name>`, `C:\\Users\\<Name>`,
/// `\Device\HarddiskVolumeN\Users\<Name>`) case-insensitively without regex crate overhead.
fn redact_windows_users_paths(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = String::with_capacity(input.len());
    let mut i = 0;
    while i < bytes.len() {
        // Match `X:\Users\`, `X:/Users/`, `X:\\Users\\` OR `\Device\HarddiskVolume<digits>\Users\`
        let mut prefix_end: Option<usize> = None;
        if i + 3 < bytes.len() && bytes[i].is_ascii_alphabetic() && bytes[i + 1] == b':' {
            let mut p = i + 2;
            while p < bytes.len() && (bytes[p] == b'\\' || bytes[p] == b'/') && p - (i + 2) < 2 {
                p += 1;
            }
            if p > i + 2
                && p + 5 <= bytes.len()
                && bytes[p..p + 5].eq_ignore_ascii_case(b"users")
            {
                let mut sep_after = p + 5;
                while sep_after < bytes.len()
                    && (bytes[sep_after] == b'\\' || bytes[sep_after] == b'/')
                    && sep_after - (p + 5) < 2
                {
                    sep_after += 1;
                }
                if sep_after > p + 5 {
                    prefix_end = Some(sep_after);
                }
            }
        } else if i + 24 <= bytes.len()
            && bytes[i..i + 22].eq_ignore_ascii_case(b"\\device\\harddiskvolume")
        {
            let mut p = i + 22;
            let digits_start = p;
            while p < bytes.len() && bytes[p].is_ascii_digit() {
                p += 1;
            }
            if p > digits_start && p < bytes.len() && (bytes[p] == b'\\' || bytes[p] == b'/') {
                p += 1;
                if p + 6 <= bytes.len()
                    && bytes[p..p + 5].eq_ignore_ascii_case(b"users")
                    && (bytes[p + 5] == b'\\' || bytes[p + 5] == b'/')
                {
                    prefix_end = Some(p + 6);
                }
            }
        }

        if let Some(mut name_end) = prefix_end {
            let name_start = name_end;
            while name_end < bytes.len() && !is_path_sep_or_end(bytes[name_end]) {
                name_end += 1;
            }
            if name_end > name_start {
                out.push_str("%USERPROFILE%");
                i = name_end;
                continue;
            }
        }
        if let Some(ch) = input[i..].chars().next() {
            out.push(ch);
            i += ch.len_utf8();
        } else {
            break;
        }
    }
    out
}

/// Redact Bluetooth MAC addresses (`AA:BB:CC:DD:EE:FF`, `MAC:AABBCCDDEEFF`, `DEV_AABBCCDDEEFF`).
fn redact_mac_addresses(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = String::with_capacity(input.len());
    let mut i = 0;
    while i < bytes.len() {
        // Colon-delimited 17-char MAC: XX:XX:XX:XX:XX:XX
        if i + 17 <= bytes.len()
            && bytes[i + 2] == b':'
            && bytes[i + 5] == b':'
            && bytes[i + 8] == b':'
            && bytes[i + 11] == b':'
            && bytes[i + 14] == b':'
            && [0, 1, 3, 4, 6, 7, 9, 10, 12, 13, 15, 16]
                .iter()
                .all(|&o| bytes[i + o].is_ascii_hexdigit())
            && (i == 0 || !bytes[i - 1].is_ascii_hexdigit())
            && (i + 17 == bytes.len() || !bytes[i + 17].is_ascii_hexdigit())
        {
            out.push_str("XX:XX:XX:XX:XX:XX");
            i += 17;
            continue;
        }
        // Compact 12-hex MAC after `MAC:` or `DEV_`
        if i + 16 <= bytes.len()
            && (bytes[i..i + 4].eq_ignore_ascii_case(b"mac:")
                || bytes[i..i + 4].eq_ignore_ascii_case(b"dev_"))
            && bytes[i + 4..i + 16].iter().all(u8::is_ascii_hexdigit)
            && (i + 16 == bytes.len() || !bytes[i + 16].is_ascii_hexdigit())
        {
            let tag = if bytes[i..i + 4].eq_ignore_ascii_case(b"mac:") {
                "MAC:XXXXXXXXXXXX"
            } else {
                "DEV_XXXXXXXXXXXX"
            };
            out.push_str(tag);
            i += 16;
            continue;
        }
        if let Some(ch) = input[i..].chars().next() {
            out.push(ch);
            i += ch.len_utf8();
        } else {
            break;
        }
    }
    out
}

fn sanitize_source_location_file(file: &str) -> &str {
    let bytes = file.as_bytes();
    for (idx, win) in bytes.windows(7).enumerate() {
        if win.eq_ignore_ascii_case(b"crates\\") || win.eq_ignore_ascii_case(b"crates/") {
            return &file[idx..];
        }
    }
    file.rsplit(['\\', '/']).next().unwrap_or(file)
}

/// Sanitize a diagnostic message so Windows user profile paths (backslashes, forward slashes,
/// JSON-escaped slashes, NT volume paths, mixed case) and Bluetooth MACs never leak into crash logs.
pub fn sanitize_diagnostic_text(raw: &str) -> String {
    let mut out = raw.replace(['\r', '\n'], " ");
    if let Ok(profile) = std::env::var("USERPROFILE")
        && !profile.is_empty()
    {
        let fwd = profile.replace('\\', "/");
        let esc = profile.replace('\\', "\\\\");
        out = replace_ascii_case_insensitive(&out, &esc, "%USERPROFILE%");
        out = replace_ascii_case_insensitive(&out, &profile, "%USERPROFILE%");
        out = replace_ascii_case_insensitive(&out, &fwd, "%USERPROFILE%");
    }
    out = redact_windows_users_paths(&out);
    out = redact_mac_addresses(&out);
    if out.len() > 768 {
        let mut cut = 768;
        while cut > 0 && !out.is_char_boundary(cut) {
            cut -= 1;
        }
        out.truncate(cut);
        out.push_str("...");
    }
    out
}

fn crash_log_path() -> PathBuf {
    let base = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    base.join("PulsePadStudio").join("last_crash.log")
}

/// Append a bounded, sanitized local diagnostic entry to `%LOCALAPPDATA%\PulsePadStudio\last_crash.log`
/// (100% offline, zero telemetry, capped at 32 KiB).
pub fn record_local_crash_note(source: &str, detail: &str) {
    let _g = CRASH_LOG_LOCK.lock();
    let path = crash_log_path();
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let truncate = fs::metadata(&path).map(|m| m.len() > 32_768).unwrap_or(false);
    let mut opts = OpenOptions::new();
    opts.create(true).write(true);
    if truncate {
        opts.truncate(true);
    } else {
        opts.append(true);
    }
    if let Ok(mut f) = opts.open(&path) {
        let ts = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let clean = sanitize_diagnostic_text(detail);
        let _ = writeln!(f, "[{ts}] v{} [{source}] {clean}", env!("CARGO_PKG_VERSION"));
    }
}

/// Install a process-wide Rust panic logger once (chaining any existing hook) so unexpected panics
/// in background worker threads are captured cleanly in `%LOCALAPPDATA%\PulsePadStudio\last_crash.log`.
pub fn install_panic_logger_once() {
    PANIC_HOOK_ONCE.call_once(|| {
        let prev = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            let thread_name = std::thread::current()
                .name()
                .unwrap_or("unnamed")
                .to_string();
            let loc = info
                .location()
                .map(|l| format!("{}:{}", sanitize_source_location_file(l.file()), l.line()))
                .unwrap_or_else(|| "unknown".into());
            let payload = if let Some(s) = info.payload().downcast_ref::<&str>() {
                (*s).to_string()
            } else if let Some(s) = info.payload().downcast_ref::<String>() {
                s.clone()
            } else {
                "non-string panic payload".into()
            };
            record_local_crash_note(
                "rust-panic",
                &format!("thread={thread_name} at {loc}: {payload}"),
            );
            prev(info);
        }));
    });
}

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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitize_diagnostic_text_scrubs_windows_paths_nt_paths_and_macs() {
        let raw = concat!(
            "Failed at C:\\Users\\Alex\\AppData\\Local\\PulsePadStudio\\profiles.json ",
            "uri=file:///c:/users/alex/file.txt ",
            "json=\"C:\\\\Users\\\\Alex\\\\install\" ",
            "nt=\\Device\\HarddiskVolume3\\Users\\Alex\\pulsepad.exe ",
            "bt=02:00:00:11:22:33 key=MAC:020000112233 id=DEV_020000112233"
        );
        let clean = sanitize_diagnostic_text(raw);
        assert!(
            !clean.to_ascii_lowercase().contains("alex"),
            "username leaked in: {clean}"
        );
        assert!(
            !clean.contains("02:00:00:11:22:33")
                && !clean.to_ascii_lowercase().contains("020000112233"),
            "MAC leaked in: {clean}"
        );
        assert!(clean.contains("%USERPROFILE%"));
        assert!(clean.contains("XX:XX:XX:XX:XX:XX"));
        assert!(clean.contains("MAC:XXXXXXXXXXXX"));
        assert!(clean.contains("DEV_XXXXXXXXXXXX"));
    }

    #[test]
    fn sanitize_source_location_strips_build_host_prefixes() {
        assert_eq!(
            sanitize_source_location_file(
                r"C:\Users\User\.cargo\registry\src\index.crates.io-123\foo-1.0\src\lib.rs"
            ),
            "lib.rs"
        );
        assert_eq!(
            sanitize_source_location_file(
                r"C:\Users\User\repo\native\crates\pulsepad-win\src\wasapi.rs"
            ),
            r"crates\pulsepad-win\src\wasapi.rs"
        );
    }
}
