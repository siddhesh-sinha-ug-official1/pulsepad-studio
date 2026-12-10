//! Offline-by-Default Component Package Manager & Verified Self-Updater (`components/mod.rs`).
//!
//! Manages four Windows components with zero background network calls or telemetry:
//! 1. `pulsepad_studio` — Self-update in-place (`Setup.exe` for Installed, transactional swap for Portable) + App Uninstall.
//! 2. `vigembus`        — WHQL ViGEmBus driver install / update / uninstall with Authenticode verification & active virtual-pad unplug.
//! 3. `hidhide`         — WHQL HidHide driver install / update / uninstall with Authenticode verification, non-latching session uncloak,
//!    maintenance hold against supervisor auto-cloak, and fail-closed `CloakedCount == 0` uninstall gate.
//! 4. `vcredist_x64`    — Official Microsoft Visual C++ x64 Runtime detection & on-demand install/repair (uninstall intentionally disabled).

pub mod net_verify;

use crate::engine::PulsePadEngineCore;
use crate::hidhide::HidHideStatus;
use crate::virtual_pad::probe_vigem_installed;
use net_verify::{
    ActiveHttpCancel, ElevatedRunOutcome, HttpError, LockedReadOnlyFile, constant_time_eq_32,
    http_download_and_sha256, http_get_text, http_probe_redirect_location, is_reparse_point,
    parse_and_validate_https_url, parse_sha256sums_entry, run_elevated_and_wait, sha256_hex,
    system32_tool, to_wide_null, validate_zip_archive, verify_authenticode_locked,
};
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_READ, KEY_WOW64_32KEY, KEY_WOW64_64KEY,
    REG_DWORD, REG_EXPAND_SZ, REG_SAM_FLAGS, REG_SZ, REG_VALUE_TYPE, RegCloseKey, RegEnumKeyExW,
    RegOpenKeyExW, RegQueryValueExW,
};
use windows::core::{PCWSTR, PWSTR};

pub const PULSEPAD_REPO: &str = "siddhesh-sinha-ug-official1/pulsepad-studio";
pub const VIGEMBUS_REPO: &str = "nefarius/ViGEmBus";
pub const HIDHIDE_REPO: &str = "nefarius/HidHide";
pub const VCREDIST_X64_URL: &str = "https://aka.ms/vs/17/release/vc_redist.x64.exe";
pub const PULSEPAD_INNO_UNINSTALL_KEY: &str =
    r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\{8C9E5B2A-7A4D-4F21-9D8C-4A7B1C6E2F90}_is1";
pub const PULSEPAD_APP_MUTEX: &str = r"Local\PulsePadStudio_SingleInstance_v2";
const VCREDIST_MIN_BASELINE: SemVer4 = SemVer4(14, 40, 33810, 0);

const MAX_API_JSON_BYTES: usize = 512 * 1024;
const MAX_SHA256SUMS_BYTES: usize = 64 * 1024;
const MAX_DRIVER_DOWNLOAD_BYTES: u64 = 80 * 1024 * 1024;
const MAX_APP_DOWNLOAD_BYTES: u64 = 128 * 1024 * 1024;
const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const DETACHED_PROCESS: u32 = 0x0000_0008;

const NEFARIUS_SIGNER_CNS: &[&str] = &["Nefarius Software Solutions e.U."];
const MICROSOFT_SIGNER_CNS: &[&str] = &["Microsoft Corporation"];

/// Required runtime manifest verified inside staged portable update archives before swap.
const REQUIRED_PORTABLE_FILES: &[&str] = &[
    "pulsepad_studio.exe",
    "pulsepad_engine.dll",
    "pulsepad-hil.exe",
    "flutter_windows.dll",
    r"data\icudtl.dat",
    r"data\app.so",
    r"data\flutter_assets\assets\icon\pulsepad_icon.png",
    "LICENSE",
    "THIRD_PARTY_NOTICES.md",
    "README.txt",
];

/// Canonical 4-tuple numeric version (`major.minor.patch.build`) normalizing `1.5.230 == v1.5.230.0`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct SemVer4(pub u32, pub u32, pub u32, pub u32);

impl SemVer4 {
    /// Parse a stable numeric version (`v1.5.230.0`, `1.5.230`, `14.52.37029.00`, `2.3.0+4`).
    /// Rejects `-prerelease`, empty strings, `> 4` dot-separated parts, and non-digit tokens.
    pub fn parse(raw: &str) -> Option<Self> {
        let mut s = raw.trim();
        if s.is_empty() {
            return None;
        }
        if let Some(stripped) = s.strip_prefix('v').or_else(|| s.strip_prefix('V')) {
            s = stripped;
        }
        // Strip optional +build metadata, then reject any -prerelease suffix
        if let Some((before_plus, _)) = s.split_once('+') {
            s = before_plus;
        }
        if s.contains('-') || s.is_empty() {
            return None;
        }
        let parts: Vec<&str> = s.split('.').collect();
        if parts.is_empty() || parts.len() > 4 {
            return None;
        }
        let mut nums = [0u32; 4];
        for (i, part) in parts.iter().enumerate() {
            if part.is_empty() || !part.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            nums[i] = part.parse::<u32>().ok()?;
        }
        Some(Self(nums[0], nums[1], nums[2], nums[3]))
    }

    pub fn display_clean(&self) -> String {
        if self.3 != 0 {
            format!("{}.{}.{}.{}", self.0, self.1, self.2, self.3)
        } else {
            format!("{}.{}.{}", self.0, self.1, self.2)
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ComponentId {
    PulsepadStudio,
    Vigembus,
    Hidhide,
    VcredistX64,
}

impl ComponentId {
    pub fn display_name(self) -> &'static str {
        match self {
            ComponentId::PulsepadStudio => "PulsePad Studio",
            ComponentId::Vigembus => "ViGEmBus Virtual Controller Driver",
            ComponentId::Hidhide => "HidHide Double-Input Shield",
            ComponentId::VcredistX64 => "Microsoft Visual C++ x64 Runtime",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InstallMode {
    Installed,
    Portable,
    SystemDriver,
    SystemRuntime,
    NotInstalled,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UpdateStatus {
    Unknown,
    NotInstalled,
    UpToDate,
    UpdateAvailable,
    CheckFailed,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ComponentEntry {
    pub id: ComponentId,
    pub display_name: String,
    pub publisher: String,
    pub installed: bool,
    pub install_mode: InstallMode,
    pub installed_version: Option<String>,
    pub latest_version: Option<String>,
    pub update_status: UpdateStatus,
    pub health_summary: String,
    pub requires_admin: bool,
    pub reboot_may_be_required: bool,
    pub can_install_or_update: bool,
    pub can_uninstall: bool,
    pub release_url: String,
    pub check_error: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ComponentInventory {
    pub app_version: String,
    pub install_mode: InstallMode,
    pub install_dir: String,
    pub last_checked_unix_s: Option<u64>,
    pub last_update_error: Option<String>,
    pub entries: Vec<ComponentEntry>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ComponentTaskState {
    Idle,
    Running,
    Succeeded,
    Failed,
    Cancelled,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ComponentTaskPhase {
    Idle,
    Checking,
    Downloading,
    Verifying,
    PreparingSafety,
    RunningInstaller,
    Applying,
    Complete,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ComponentTaskStatus {
    pub state: ComponentTaskState,
    pub phase: ComponentTaskPhase,
    pub component: Option<ComponentId>,
    pub action: String,
    pub message: String,
    pub bytes_done: u64,
    pub bytes_total: u64,
    pub cancellable: bool,
    pub requires_app_exit: bool,
    pub reboot_recommended: bool,
    pub error: Option<String>,
}

impl Default for ComponentTaskStatus {
    fn default() -> Self {
        Self {
            state: ComponentTaskState::Idle,
            phase: ComponentTaskPhase::Idle,
            component: None,
            action: String::new(),
            message: String::new(),
            bytes_done: 0,
            bytes_total: 0,
            cancellable: false,
            requires_app_exit: false,
            reboot_recommended: false,
            error: None,
        }
    }
}

#[derive(Clone, Debug)]
struct UpstreamReleaseInfo {
    version: SemVer4,
    html_url: String,
    assets: HashMap<String, String>,
}

#[derive(Clone, Debug)]
struct LocalDriverRegInfo {
    display_version: Option<String>,
    msi_guid: Option<String>,
}

fn now_unix_s() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

pub fn updates_staging_dir() -> PathBuf {
    if let Ok(local) = std::env::var("LOCALAPPDATA")
        && !local.trim().is_empty()
    {
        return PathBuf::from(local).join("PulsePadStudio").join("updates");
    }
    std::env::temp_dir().join("PulsePadStudio").join("updates")
}

/// Sweep stale staging artifacts older than 5 minutes on startup (ignoring locked files).
pub fn sweep_stale_updates_dir() {
    let dir = updates_staging_dir();
    if !dir.is_dir() || is_reparse_point(&dir) {
        return;
    }
    let cutoff = SystemTime::now()
        .checked_sub(Duration::from_secs(300))
        .unwrap_or(UNIX_EPOCH);
    let Ok(entries) = fs::read_dir(&dir) else {
        return;
    };
    for ent in entries.flatten() {
        let path = ent.path();
        let name = ent.file_name().to_string_lossy().to_ascii_lowercase();
        if name == "last_update_error.log" || name == "setup_update.log" {
            continue;
        }
        let Ok(meta) = ent.metadata() else {
            continue;
        };
        let modified = meta.modified().unwrap_or(SystemTime::now());
        if modified > cutoff {
            continue;
        }
        if meta.is_dir() {
            let _ = fs::remove_dir_all(&path);
        } else {
            let _ = fs::remove_file(&path);
        }
    }
}

fn consume_last_update_error() -> Option<String> {
    let p = updates_staging_dir().join("last_update_error.log");
    let raw = fs::read_to_string(&p).ok()?;
    let _ = fs::remove_file(&p);
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    // Truncate safely to <= 1 KiB UTF-8 so FFI JSON stays tiny
    let mut end = trimmed.len().min(1024);
    while end > 0 && !trimmed.is_char_boundary(end) {
        end -= 1;
    }
    Some(trimmed[..end].to_string())
}

// ============================================================================
// WINDOWS REGISTRY HELPERS (64-BIT + 32-BIT DUAL VIEW)
// ============================================================================

struct OwnedHKey(HKEY);

impl Drop for OwnedHKey {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            unsafe {
                let _ = RegCloseKey(self.0);
            }
        }
    }
}

fn open_reg_key(root: HKEY, subkey: &str, wow_flag: REG_SAM_FLAGS) -> Option<OwnedHKey> {
    let w = to_wide_null(subkey);
    let mut h = HKEY::default();
    let res = unsafe { RegOpenKeyExW(root, PCWSTR(w.as_ptr()), Some(0), KEY_READ | wow_flag, &mut h) };
    if res.is_ok() { Some(OwnedHKey(h)) } else { None }
}

fn read_reg_string(hkey: HKEY, value_name: &str) -> Option<String> {
    let w = to_wide_null(value_name);
    let mut reg_type = REG_VALUE_TYPE(0);
    let mut byte_len: u32 = 0;
    let r1 = unsafe {
        RegQueryValueExW(
            hkey,
            PCWSTR(w.as_ptr()),
            None,
            Some(&mut reg_type),
            None,
            Some(&mut byte_len),
        )
    };
    if r1.is_err() || byte_len == 0 || byte_len > 32_768 {
        return None;
    }
    if reg_type != REG_SZ && reg_type != REG_EXPAND_SZ {
        return None;
    }
    let mut buf = vec![0u16; (byte_len as usize).div_ceil(2) + 1];
    let mut actual = (buf.len() * 2) as u32;
    let r2 = unsafe {
        RegQueryValueExW(
            hkey,
            PCWSTR(w.as_ptr()),
            None,
            Some(&mut reg_type),
            Some(buf.as_mut_ptr().cast::<u8>()),
            Some(&mut actual),
        )
    };
    if r2.is_err() {
        return None;
    }
    let count = (actual as usize / 2).min(buf.len());
    let text = String::from_utf16_lossy(&buf[..count]);
    let clean = text.trim_end_matches('\0').trim().to_string();
    if clean.is_empty() { None } else { Some(clean) }
}

fn read_reg_dword(hkey: HKEY, value_name: &str) -> Option<u32> {
    let w = to_wide_null(value_name);
    let mut reg_type = REG_VALUE_TYPE(0);
    let mut val: u32 = 0;
    let mut len = std::mem::size_of::<u32>() as u32;
    let r = unsafe {
        RegQueryValueExW(
            hkey,
            PCWSTR(w.as_ptr()),
            None,
            Some(&mut reg_type),
            Some((&mut val as *mut u32).cast::<u8>()),
            Some(&mut len),
        )
    };
    if r.is_ok() && reg_type == REG_DWORD && len == 4 {
        Some(val)
    } else {
        None
    }
}

/// Strictly validate an MSI ProductCode GUID `{8-4-4-4-12}` ASCII hex string.
pub fn is_valid_braced_guid(s: &str) -> bool {
    let b = s.as_bytes();
    if b.len() != 38 || b[0] != b'{' || b[37] != b'}' {
        return false;
    }
    for (idx, &ch) in b[1..37].iter().enumerate() {
        if matches!(idx, 8 | 13 | 18 | 23) {
            if ch != b'-' {
                return false;
            }
        } else if !ch.is_ascii_hexdigit() {
            return false;
        }
    }
    true
}

/// Extract a strict MSI ProductCode `{8-4-4-4-12}` from either a `WindowsInstaller == 1` subkey
/// name or an `msiexec`-based `UninstallString` (`/X{GUID}` or `/I{GUID}`). Rejects arbitrary
/// shell commands or metacharacters!
pub fn extract_msi_product_guid(
    subkey_name: &str,
    windows_installer_dword: Option<u32>,
    uninstall_string: Option<&str>,
) -> Option<String> {
    let sub_trim = subkey_name.trim();
    if windows_installer_dword == Some(1) && is_valid_braced_guid(sub_trim) {
        return Some(sub_trim.to_ascii_uppercase());
    }
    let raw = uninstall_string?.trim();
    let lower = raw.to_ascii_lowercase();
    // Require explicit msiexec invocation (bare or quoted System32 path) and reject shell chaining chars
    if raw.contains('&') || raw.contains('|') || raw.contains(';') || raw.contains('`') || raw.contains('\n') {
        return None;
    }
    let starts_msi = lower.starts_with("msiexec")
        || lower.starts_with(r#""msiexec"#)
        || lower.contains(r"\msiexec.exe");
    if !starts_msi {
        return None;
    }
    let bytes = raw.as_bytes();
    for i in 0..bytes.len() {
        if bytes[i] == b'{' && i + 38 <= bytes.len()
            && let Ok(candidate) = std::str::from_utf8(&bytes[i..i + 38])
            && is_valid_braced_guid(candidate)
        {
            return Some(candidate.to_ascii_uppercase());
        }
    }
    None
}

fn scan_hklm_uninstall_driver<F>(match_name: F) -> LocalDriverRegInfo
where
    F: Fn(&str) -> bool,
{
    let mut best_ver: Option<String> = None;
    let mut best_guid: Option<String> = None;

    for view in [KEY_WOW64_64KEY, KEY_WOW64_32KEY] {
        let Some(root) = open_reg_key(
            HKEY_LOCAL_MACHINE,
            r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall",
            view,
        ) else {
            continue;
        };

        let mut idx: u32 = 0;
        let mut name_buf = vec![0u16; 256];
        loop {
            let mut name_len = name_buf.len() as u32;
            let res = unsafe {
                RegEnumKeyExW(
                    root.0,
                    idx,
                    Some(PWSTR(name_buf.as_mut_ptr())),
                    &mut name_len,
                    None,
                    None,
                    None,
                    None,
                )
            };
            if res.is_err() {
                break;
            }
            idx += 1;
            let sub_name = String::from_utf16_lossy(&name_buf[..name_len as usize]);
            let Some(sub_key) = open_reg_key(root.0, &sub_name, view) else {
                continue;
            };
            let Some(display_name) = read_reg_string(sub_key.0, "DisplayName") else {
                continue;
            };
            let lower_name = display_name.to_ascii_lowercase();
            if !match_name(&lower_name) {
                continue;
            }
            let publisher = read_reg_string(sub_key.0, "Publisher")
                .unwrap_or_default()
                .to_ascii_lowercase();
            if !publisher.is_empty() && !publisher.contains("nefarius") {
                continue;
            }

            let ver = read_reg_string(sub_key.0, "DisplayVersion");
            let wi = read_reg_dword(sub_key.0, "WindowsInstaller");
            let uninst = read_reg_string(sub_key.0, "UninstallString");
            let guid = extract_msi_product_guid(&sub_name, wi, uninst.as_deref());

            if best_ver.is_none() && ver.is_some() {
                best_ver = ver;
            }
            if guid.is_some() {
                if let Some(v) = read_reg_string(sub_key.0, "DisplayVersion") {
                    best_ver = Some(v);
                }
                best_guid = guid;
                break;
            }
        }
        if best_guid.is_some() {
            break;
        }
    }

    LocalDriverRegInfo {
        display_version: best_ver,
        msi_guid: best_guid,
    }
}

fn query_vcredist_x64_reg() -> Option<String> {
    for view in [KEY_WOW64_64KEY, KEY_WOW64_32KEY] {
        let Some(k) = open_reg_key(
            HKEY_LOCAL_MACHINE,
            r"SOFTWARE\Microsoft\VisualStudio\14.0\VC\Runtimes\x64",
            view,
        ) else {
            continue;
        };
        if read_reg_dword(k.0, "Installed") != Some(1) {
            continue;
        }
        if let (Some(maj), Some(min), Some(bld)) = (
            read_reg_dword(k.0, "Major"),
            read_reg_dword(k.0, "Minor"),
            read_reg_dword(k.0, "Bld"),
        ) {
            let rbld = read_reg_dword(k.0, "Rbld").unwrap_or(0);
            if rbld > 0 {
                return Some(format!("{maj}.{min}.{bld}.{rbld}"));
            }
            return Some(format!("{maj}.{min}.{bld}"));
        }
        if let Some(v) = read_reg_string(k.0, "Version") {
            return Some(v.trim_start_matches(['v', 'V']).to_string());
        }
        return Some("14.0.0".to_string());
    }
    None
}

fn normalize_dir_for_compare(p: &Path) -> String {
    let canonical = fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    let s = canonical.to_string_lossy().to_string();
    let stripped = s.strip_prefix(r"\\?\").unwrap_or(&s);
    stripped
        .trim_end_matches(['\\', '/'])
        .to_ascii_lowercase()
}

fn detect_app_install_mode(exe_dir: &Path) -> InstallMode {
    let unins = exe_dir.join("unins000.exe");
    if !unins.is_file() {
        return InstallMode::Portable;
    }
    if let Some(k) = open_reg_key(HKEY_CURRENT_USER, PULSEPAD_INNO_UNINSTALL_KEY, KEY_WOW64_64KEY)
        && let Some(loc) = read_reg_string(k.0, "InstallLocation")
        && normalize_dir_for_compare(Path::new(&loc)) == normalize_dir_for_compare(exe_dir)
    {
        return InstallMode::Installed;
    }
    if exe_dir.join("unins000.dat").is_file() {
        return InstallMode::Installed;
    }
    InstallMode::Portable
}

/// Strictly validate that a Portable `app_dir` is safe to update in-place (not a system folder,
/// drive root, UNC share, user root, Desktop/Downloads/Documents, `%TEMP%`, or `%LOCALAPPDATA%\PulsePadStudio`),
/// and verify write permission before downloading.
pub fn validate_portable_app_dir(app_dir: &Path) -> Result<PathBuf, String> {
    if is_reparse_point(app_dir) {
        return Err("Refusing portable self-update inside a junction/symlink directory".into());
    }
    let canonical = fs::canonicalize(app_dir)
        .map_err(|e| format!("Could not resolve application directory: {e}"))?;
    let raw = canonical.to_string_lossy().to_string();
    let clean = raw.strip_prefix(r"\\?\").unwrap_or(&raw).trim_end_matches(['\\', '/']);
    if clean.starts_with(r"\\") || clean.starts_with("UNC\\") {
        return Err("Portable self-update is disabled on network/UNC shares".into());
    }
    // Reject drive roots (e.g. C:, D:)
    if clean.len() <= 3 {
        return Err("Refusing portable self-update directly in a drive root".into());
    }
    let norm = clean.to_ascii_lowercase();

    let mut forbidden_roots: Vec<PathBuf> = Vec::new();
    for env_key in [
        "SystemRoot",
        "WINDIR",
        "ProgramFiles",
        "ProgramFiles(x86)",
        "ProgramData",
        "TEMP",
        "TMP",
    ] {
        if let Ok(v) = std::env::var(env_key)
            && !v.trim().is_empty()
        {
            forbidden_roots.push(PathBuf::from(v));
        }
    }
    if let Ok(local) = std::env::var("LOCALAPPDATA")
        && !local.trim().is_empty()
    {
        forbidden_roots.push(PathBuf::from(&local).join("PulsePadStudio"));
    }

    for forb in &forbidden_roots {
        let f_norm = normalize_dir_for_compare(forb);
        if norm == f_norm || norm.starts_with(&format!("{f_norm}\\")) {
            return Err(format!(
                "Portable self-update refused in protected folder ({clean}). Move PulsePad Studio into its own user folder first."
            ));
        }
    }

    // Reject exact user-profile root or direct Desktop / Downloads / Documents / LocalAppData roots
    let mut forbidden_exact: Vec<PathBuf> = Vec::new();
    if let Ok(profile) = std::env::var("USERPROFILE")
        && !profile.trim().is_empty()
    {
        let p = PathBuf::from(profile);
        forbidden_exact.push(p.clone());
        forbidden_exact.push(p.join("Desktop"));
        forbidden_exact.push(p.join("Downloads"));
        forbidden_exact.push(p.join("Documents"));
    }
    if let Ok(local) = std::env::var("LOCALAPPDATA")
        && !local.trim().is_empty()
    {
        forbidden_exact.push(PathBuf::from(local));
    }
    for exact in &forbidden_exact {
        if norm == normalize_dir_for_compare(exact) {
            return Err(format!(
                "Portable self-update refused directly in {clean}. Extract PulsePad Studio into a dedicated subfolder first."
            ));
        }
    }

    Ok(PathBuf::from(clean))
}

fn check_dir_writable(dir: &Path) -> Result<(), String> {
    let probe = dir.join(format!(".pulsepad_write_probe_{}.tmp", std::process::id()));
    fs::write(&probe, b"ok").map_err(|e| {
        format!(
            "Folder '{}' is not writable ({e}). Move PulsePad Studio to a user-writable folder or use the Windows Installer.",
            dir.display()
        )
    })?;
    let _ = fs::remove_file(&probe);
    Ok(())
}

/// Perform a strictly offline local component inventory check (`0` network calls).
pub fn query_inventory_offline(vigem_live: bool, hh_live: &HidHideStatus) -> ComponentInventory {
    let app_version = env!("CARGO_PKG_VERSION").to_string();
    let exe_dir = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.to_path_buf()))
        .unwrap_or_else(|| PathBuf::from("."));
    let install_mode = detect_app_install_mode(&exe_dir);
    let last_update_error = None;

    let vg_reg = scan_hklm_uninstall_driver(|n| {
        n.contains("vigem") || n.contains("virtual gamepad emulation bus")
    });
    let hh_reg = scan_hklm_uninstall_driver(|n| n.contains("hidhide"));
    let vc_ver = query_vcredist_x64_reg();

    let vg_installed = vigem_live || vg_reg.display_version.is_some();
    let hh_installed = hh_live.installed || hh_reg.display_version.is_some();
    let vc_installed = vc_ver.is_some();

    let app_entry = ComponentEntry {
        id: ComponentId::PulsepadStudio,
        display_name: ComponentId::PulsepadStudio.display_name().to_string(),
        publisher: "Siddhesh Sinha".to_string(),
        installed: true,
        install_mode,
        installed_version: Some(app_version.clone()),
        latest_version: None,
        update_status: UpdateStatus::Unknown,
        health_summary: match install_mode {
            InstallMode::Installed => {
                "Installed (Per-User Windows Installer). In-place self-updates and uninstall supported."
                    .to_string()
            }
            _ => "Running in Portable mode. In-place verified archive self-updates supported."
                .to_string(),
        },
        requires_admin: false,
        reboot_may_be_required: false,
        can_install_or_update: true,
        can_uninstall: install_mode == InstallMode::Installed && exe_dir.join("unins000.exe").is_file(),
        release_url: format!("https://github.com/{PULSEPAD_REPO}/releases"),
        check_error: None,
    };

    let vg_entry = ComponentEntry {
        id: ComponentId::Vigembus,
        display_name: ComponentId::Vigembus.display_name().to_string(),
        publisher: "Nefarius Software Solutions e.U.".to_string(),
        installed: vg_installed,
        install_mode: if vg_installed {
            InstallMode::SystemDriver
        } else {
            InstallMode::NotInstalled
        },
        installed_version: vg_reg.display_version.clone(),
        latest_version: None,
        update_status: if vg_installed {
            UpdateStatus::Unknown
        } else {
            UpdateStatus::NotInstalled
        },
        health_summary: if vigem_live {
            "Active. WHQL-signed virtual Xbox 360 (X1-X4) & DualShock 4 (DS1-DS8) driver ready."
                .to_string()
        } else if vg_installed {
            "Registered in Windows, but the driver bus did not respond yet (a reboot may be pending)."
                .to_string()
        } else {
            "Not installed. Optional — required only for Virtual Xbox 360 / DualShock 4 emulation."
                .to_string()
        },
        requires_admin: true,
        reboot_may_be_required: false,
        can_install_or_update: true,
        can_uninstall: vg_reg.msi_guid.is_some(),
        release_url: format!("https://github.com/{VIGEMBUS_REPO}/releases"),
        check_error: None,
    };

    let hh_health = if !hh_installed {
        "Not installed. Optional — shields physical Sony controllers from games to prevent double inputs."
            .to_string()
    } else if hh_live.busy {
        "Installed, but another app (such as HidHide Configuration Client or DS4Windows) holds its exclusive handle."
            .to_string()
    } else if !hh_live.self_whitelisted {
        "Installed — click Allow PulsePad so games only see your clean virtual controller.".to_string()
    } else if hh_live.active {
        format!(
            "Active & shielding ({} device{} cloaked). Crash-protected session recovery enabled.",
            hh_live.cloaked_devices.len(),
            if hh_live.cloaked_devices.len() == 1 { "" } else { "s" }
        )
    } else {
        "Installed, allow-listed, and ready.".to_string()
    };

    let hh_entry = ComponentEntry {
        id: ComponentId::Hidhide,
        display_name: ComponentId::Hidhide.display_name().to_string(),
        publisher: "Nefarius Software Solutions e.U.".to_string(),
        installed: hh_installed,
        install_mode: if hh_installed {
            InstallMode::SystemDriver
        } else {
            InstallMode::NotInstalled
        },
        installed_version: hh_reg.display_version.clone(),
        latest_version: None,
        update_status: if hh_installed {
            UpdateStatus::Unknown
        } else {
            UpdateStatus::NotInstalled
        },
        health_summary: hh_health,
        requires_admin: true,
        reboot_may_be_required: true,
        can_install_or_update: true,
        can_uninstall: hh_reg.msi_guid.is_some(),
        release_url: format!("https://github.com/{HIDHIDE_REPO}/releases"),
        check_error: None,
    };

    let vc_status = match vc_ver.as_deref().and_then(SemVer4::parse) {
        None => UpdateStatus::NotInstalled,
        Some(v) if v >= VCREDIST_MIN_BASELINE => UpdateStatus::UpToDate,
        Some(_) => UpdateStatus::UpdateAvailable,
    };
    let vc_entry = ComponentEntry {
        id: ComponentId::VcredistX64,
        display_name: ComponentId::VcredistX64.display_name().to_string(),
        publisher: "Microsoft Corporation".to_string(),
        installed: vc_installed,
        install_mode: if vc_installed {
            InstallMode::SystemRuntime
        } else {
            InstallMode::NotInstalled
        },
        installed_version: vc_ver.clone(),
        latest_version: Some("14.x Latest (Microsoft)".to_string()),
        update_status: vc_status,
        health_summary: if vc_installed {
            "Installed (shared Windows C++ x64 runtime). Repair/update available; uninstall is disabled for system safety."
                .to_string()
        } else {
            "Not detected in Registry. Click Install to download the signed Microsoft x64 runtime."
                .to_string()
        },
        requires_admin: true,
        reboot_may_be_required: false,
        can_install_or_update: true,
        can_uninstall: false,
        release_url: VCREDIST_X64_URL.to_string(),
        check_error: None,
    };

    ComponentInventory {
        app_version,
        install_mode,
        install_dir: exe_dir.to_string_lossy().to_string(),
        last_checked_unix_s: None,
        last_update_error,
        entries: vec![app_entry, vg_entry, hh_entry, vc_entry],
    }
}

// ============================================================================
// GITHUB RELEASE RESOLVER (API + ZERO-QUOTA REDIRECT FALLBACK)
// ============================================================================

#[derive(Deserialize)]
struct GhReleaseApi {
    tag_name: String,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
    #[serde(default)]
    html_url: String,
    #[serde(default)]
    assets: Vec<GhAssetApi>,
}

#[derive(Deserialize)]
struct GhAssetApi {
    name: String,
    browser_download_url: String,
}

fn fetch_latest_github_release(
    repo: &str,
    cancel: &ActiveHttpCancel,
) -> Result<UpstreamReleaseInfo, HttpError> {
    let api_url = format!("https://api.github.com/repos/{repo}/releases/latest");
    match http_get_text(&api_url, MAX_API_JSON_BYTES, cancel) {
        Ok(body) => {
            let rel: GhReleaseApi = serde_json::from_str(&body)
                .map_err(|e| HttpError::Other(format!("Invalid GitHub release JSON: {e}")))?;
            if rel.draft || rel.prerelease {
                return Err(HttpError::Other(
                    "Latest GitHub release is marked draft/prerelease; refusing".into(),
                ));
            }
            let version = SemVer4::parse(&rel.tag_name).ok_or_else(|| {
                HttpError::Other(format!("Unparseable release tag '{}'", rel.tag_name))
            })?;
            let mut assets = HashMap::new();
            for a in rel.assets {
                if !a.name.is_empty() && parse_and_validate_https_url(&a.browser_download_url).is_ok() {
                    assets.insert(a.name, a.browser_download_url);
                }
            }
            let html_url = if parse_and_validate_https_url(&rel.html_url).is_ok() {
                rel.html_url
            } else {
                format!("https://github.com/{repo}/releases/tag/{}", rel.tag_name)
            };
            Ok(UpstreamReleaseInfo {
                version,
                html_url,
                assets,
            })
        }
        Err(HttpError::RateLimited { .. }) => {
            // Zero-quota fallback via github.com/<repo>/releases/latest Location redirect!
            let latest_url = format!("https://github.com/{repo}/releases/latest");
            let loc = http_probe_redirect_location(&latest_url, cancel)?;
            let tag = loc
                .object_name
                .split('?')
                .next()
                .unwrap_or("")
                .rsplit('/')
                .next()
                .unwrap_or("")
                .to_string();
            let version = SemVer4::parse(&tag).ok_or_else(|| {
                HttpError::Other(format!(
                    "GitHub rate limit reached and redirect tag '{tag}' was unparseable"
                ))
            })?;
            let mut assets = HashMap::new();
            let dl_base = format!("https://github.com/{repo}/releases/download/{tag}");
            if repo == PULSEPAD_REPO {
                assets.insert(
                    "PulsePad-Studio-Windows-x64-Setup.exe".to_string(),
                    format!("{dl_base}/PulsePad-Studio-Windows-x64-Setup.exe"),
                );
                assets.insert(
                    "PulsePad-Studio-Windows-x64.zip".to_string(),
                    format!("{dl_base}/PulsePad-Studio-Windows-x64.zip"),
                );
                assets.insert("SHA256SUMS.txt".to_string(), format!("{dl_base}/SHA256SUMS.txt"));
            } else if repo == VIGEMBUS_REPO {
                let clean = version.display_clean();
                let name = format!("ViGEmBus_{clean}_x64_x86_arm64.exe");
                assets.insert(name.clone(), format!("{dl_base}/{name}"));
            } else if repo == HIDHIDE_REPO {
                let clean = format!("{}.{}.{}", version.0, version.1, version.2);
                let name = format!("HidHide_{clean}_x64.exe");
                assets.insert(name.clone(), format!("{dl_base}/{name}"));
            }
            Ok(UpstreamReleaseInfo {
                version,
                html_url: format!("https://github.com/{repo}/releases/tag/{tag}"),
                assets,
            })
        }
        Err(e) => Err(e),
    }
}

fn pick_driver_asset(component: ComponentId, rel: &UpstreamReleaseInfo) -> Option<(String, String)> {
    match component {
        ComponentId::Vigembus => rel
            .assets
            .iter()
            .find(|(k, _)| {
                let l = k.to_ascii_lowercase();
                l.starts_with("vigembus_") && l.ends_with(".exe")
            })
            .map(|(k, v)| (k.clone(), v.clone())),
        ComponentId::Hidhide => rel
            .assets
            .iter()
            .find(|(k, _)| {
                let l = k.to_ascii_lowercase();
                l.starts_with("hidhide_") && l.ends_with("_x64.exe")
            })
            .or_else(|| {
                rel.assets.iter().find(|(k, _)| {
                    let l = k.to_ascii_lowercase();
                    l.starts_with("hidhide_") && l.ends_with(".exe")
                })
            })
            .map(|(k, v)| (k.clone(), v.clone())),
        _ => None,
    }
}

// ============================================================================
// UNIFIED PID + MUTEX-WAITING HANDOFF SCRIPT (INSTALLER / PORTABLE / UNINSTALL)
// ============================================================================

const APPLY_HANDOFF_PS1: &str = r#"param(
    [Parameter(Mandatory=$true)][ValidateSet('installer','portable','uninstall')][string]$Mode,
    [Parameter(Mandatory=$true)][int]$TargetPid,
    [string]$ExePath = '',
    [string]$ExpectedSha256 = '',
    [string]$StageDir = '',
    [string]$AppDir = '',
    [string]$LogDir = ''
)
Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

function Write-FatalLog([string]$Msg) {
    try {
        if ($LogDir) {
            New-Item -ItemType Directory -Force -LiteralPath $LogDir | Out-Null
            Set-Content -LiteralPath (Join-Path $LogDir 'last_update_error.log') -Value $Msg -Encoding UTF8
        }
    } catch {}
    try {
        Add-Type -AssemblyName System.Windows.Forms -ErrorAction SilentlyContinue
        [System.Windows.Forms.MessageBox]::Show($Msg, 'PulsePad Studio Update', [System.Windows.Forms.MessageBoxButtons]::OK, [System.Windows.Forms.MessageBoxIcon]::Error) | Out-Null
    } catch {}
}

try {
    # 1. Wait up to 30s for PulsePad Studio process to exit cleanly
    $deadline = (Get-Date).AddSeconds(30)
    while ((Get-Date) -lt $deadline) {
        $p = Get-Process -Id $TargetPid -ErrorAction SilentlyContinue
        if (-not $p) { break }
        Start-Sleep -Milliseconds 200
    }
    if (Get-Process -Id $TargetPid -ErrorAction SilentlyContinue) {
        Write-FatalLog 'PulsePad Studio did not exit within 30 seconds. Update was aborted safely without modifying files.'
        exit 1
    }

    # 2. Wait up to 10s for single-instance kernel mutex to release completely
    $mutexDeadline = (Get-Date).AddSeconds(10)
    while ((Get-Date) -lt $mutexDeadline) {
        $opened = $null
        if ([System.Threading.Mutex]::TryOpenExisting('Local\PulsePadStudio_SingleInstance_v2', [ref]$opened)) {
            if ($opened) { $opened.Dispose() }
            Start-Sleep -Milliseconds 200
        } else {
            break
        }
    }

    if ($Mode -eq 'installer') {
        $actual = (Get-FileHash -LiteralPath $ExePath -Algorithm SHA256).Hash.ToLowerInvariant()
        if ($actual -ne $ExpectedSha256.ToLowerInvariant()) {
            Write-FatalLog 'SHA-256 verification failed right before running the installer. Update aborted.'
            exit 2
        }
        $setupLog = Join-Path $LogDir 'setup_update.log'
        $args = @('/SILENT', '/CLOSEAPPLICATIONS', '/NORESTART', '/LAUNCHAFTER=1', "/LOG=`"$setupLog`"")
        $proc = Start-Process -FilePath $ExePath -ArgumentList $args -Wait -PassThru
        if ($proc.ExitCode -ne 0) {
            Write-FatalLog "PulsePad Studio installer exited with code $($proc.ExitCode). Check $setupLog for details."
            exit $proc.ExitCode
        }
        Remove-Item -LiteralPath $ExePath -Force -ErrorAction SilentlyContinue
        exit 0
    }

    if ($Mode -eq 'uninstall') {
        $proc = Start-Process -FilePath $ExePath -ArgumentList @('/WAITMUTEX=1') -PassThru
        exit 0
    }

    if ($Mode -eq 'portable') {
        $StageDir = $StageDir.TrimEnd('\', '/')
        $AppDir = $AppDir.TrimEnd('\', '/')
        # Place backup directory on the SAME volume as AppDir so Move-Item is an atomic NTFS rename (works on D:\ / non-C: drives!)
        $backupDir = Join-Path $AppDir (".pulsepad_update_backup_" + [DateTimeOffset]::UtcNow.ToUnixTimeSeconds())
        New-Item -ItemType Directory -Force -LiteralPath $backupDir | Out-Null

        # Wait up to 10s for Defender/OS file locks on core binaries to clear
        $lockDeadline = (Get-Date).AddSeconds(10)
        $targetExe = Join-Path $AppDir 'pulsepad_studio.exe'
        while ((Get-Date) -lt $lockDeadline) {
            try {
                if (Test-Path -LiteralPath $targetExe) {
                    $fs = [System.IO.File]::Open($targetExe, [System.IO.FileMode]::Open, [System.IO.FileAccess]::ReadWrite, [System.IO.FileShare]::None)
                    $fs.Close()
                }
                break
            } catch {
                Start-Sleep -Milliseconds 250
            }
        }

        $managedItems = @(
            'pulsepad_studio.exe',
            'pulsepad_engine.dll',
            'pulsepad-hil.exe',
            'flutter_windows.dll',
            'data',
            'LICENSE',
            'THIRD_PARTY_NOTICES.md',
            'README.txt'
        )
        $movedBackups = @()
        try {
            # Move old managed files into backup directory first (preserves stale flutter_assets cleanup!)
            foreach ($item in $managedItems) {
                $src = Join-Path $AppDir $item
                if (Test-Path -LiteralPath $src) {
                    $dst = Join-Path $backupDir $item
                    Move-Item -LiteralPath $src -Destination $dst -Force
                    $movedBackups += $item
                }
            }
            # Copy staged new runtime into AppDir
            Get-ChildItem -LiteralPath $StageDir | ForEach-Object {
                Copy-Item -LiteralPath $_.FullName -Destination (Join-Path $AppDir $_.Name) -Recurse -Force
            }
        } catch {
            $errMsg = "Portable update failed while replacing files ($($_.Exception.Message)). Restored previous version automatically."
            # Roll back cleanly from backup directory
            foreach ($item in $movedBackups) {
                $cur = Join-Path $AppDir $item
                if (Test-Path -LiteralPath $cur) {
                    Remove-Item -LiteralPath $cur -Recurse -Force -ErrorAction SilentlyContinue
                }
                $bak = Join-Path $backupDir $item
                if (Test-Path -LiteralPath $bak) {
                    Move-Item -LiteralPath $bak -Destination $cur -Force -ErrorAction SilentlyContinue
                }
            }
            Remove-Item -LiteralPath $backupDir -Recurse -Force -ErrorAction SilentlyContinue
            Write-FatalLog $errMsg
            exit 3
        }

        Remove-Item -LiteralPath $backupDir -Recurse -Force -ErrorAction SilentlyContinue
        Remove-Item -LiteralPath $StageDir -Recurse -Force -ErrorAction SilentlyContinue
        Start-Process -FilePath (Join-Path $AppDir 'pulsepad_studio.exe') -WorkingDirectory $AppDir
        exit 0
    }
} catch {
    Write-FatalLog ("PulsePad Studio handoff error: " + $_.Exception.Message)
    exit 4
}
"#;

fn spawn_handoff_script(args: &[String]) -> Result<(), String> {
    let dir = updates_staging_dir();
    fs::create_dir_all(&dir).map_err(|e| format!("Failed to create updates directory: {e}"))?;
    if is_reparse_point(&dir) {
        return Err("Refusing to write handoff script inside a junction/symlink directory".into());
    }
    let script_path = dir.join("apply_handoff.ps1");
    fs::write(&script_path, APPLY_HANDOFF_PS1)
        .map_err(|e| format!("Failed to write apply_handoff.ps1: {e}"))?;

    let ps_exe = system32_tool(r"WindowsPowerShell\v1.0\powershell.exe");
    let mut cmd = Command::new(&ps_exe);
    cmd.arg("-NoProfile")
        .arg("-NonInteractive")
        .arg("-ExecutionPolicy")
        .arg("Bypass")
        .arg("-File")
        .arg(&script_path);
    for a in args {
        cmd.arg(a);
    }
    cmd.creation_flags(CREATE_NO_WINDOW | DETACHED_PROCESS);
    cmd.spawn()
        .map_err(|e| format!("Failed to spawn PowerShell handoff helper: {e}"))?;
    Ok(())
}

// ============================================================================
// SCOPED RAII MAINTENANCE GUARDS (VIGEMBUS + HIDHIDE)
// ============================================================================

struct VigemMaintenanceGuard {
    core: Arc<PulsePadEngineCore>,
}

impl VigemMaintenanceGuard {
    fn enter(core: Arc<PulsePadEngineCore>) -> Self {
        core.vigem_maintenance_active.store(true, Ordering::SeqCst);
        core.wake_all_slots_urgent();
        // Give active Sony input workers up to 150 ms to unplug open ViGEmBus handles
        std::thread::sleep(Duration::from_millis(150));
        Self { core }
    }
}

impl Drop for VigemMaintenanceGuard {
    fn drop(&mut self) {
        self.core.vigem_maintenance_active.store(false, Ordering::SeqCst);
        self.core.wake_all_slots_urgent();
    }
}

struct HidHideMaintenanceGuard {
    core: Arc<PulsePadEngineCore>,
}

impl HidHideMaintenanceGuard {
    fn enter(core: Arc<PulsePadEngineCore>) -> Self {
        core.hidhide_maintenance_active.store(true, Ordering::SeqCst);
        core.hidhide_manager.lock().set_maintenance_hold(true);
        Self { core }
    }
}

impl Drop for HidHideMaintenanceGuard {
    fn drop(&mut self) {
        self.core.hidhide_manager.lock().set_maintenance_hold(false);
        self.core.hidhide_maintenance_active.store(false, Ordering::SeqCst);
    }
}

struct TempFileGuard(PathBuf);

impl Drop for TempFileGuard {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

// ============================================================================
// SINGLE-FLIGHT COMPONENT MANAGER
// ============================================================================

struct ManagerInner {
    worker_active: bool,
    task: ComponentTaskStatus,
    cancel: Option<Arc<ActiveHttpCancel>>,
    last_checked_unix_s: Option<u64>,
    startup_update_error: Option<String>,
    upstream_cache: HashMap<ComponentId, UpstreamReleaseInfo>,
    check_errors: HashMap<ComponentId, String>,
}

/// Thread-safe, single-flight component manager owned by `PulsePadEngineCore`.
/// All public RPC methods return immediately (`< 5 ms`, zero Lane 1/2 blocking).
pub struct ComponentManager {
    inner: Mutex<ManagerInner>,
}

impl ComponentManager {
    pub fn new() -> Self {
        sweep_stale_updates_dir();
        let startup_update_error = consume_last_update_error();
        Self {
            inner: Mutex::new(ManagerInner {
                worker_active: false,
                task: ComponentTaskStatus::default(),
                cancel: None,
                last_checked_unix_s: None,
                startup_update_error,
                upstream_cache: HashMap::new(),
                check_errors: HashMap::new(),
            }),
        }
    }

    /// Offline inventory query enriched with any previously fetched upstream update metadata.
    pub fn query_inventory(&self, core: &PulsePadEngineCore) -> ComponentInventory {
        let vg_live = probe_vigem_installed();
        core.vigem_installed.store(vg_live, Ordering::Relaxed);
        let hh_live = core.hidhide_manager.lock().refresh_status();
        core.publish_hidhide_status(&hh_live);

        let mut inv = query_inventory_offline(vg_live, &hh_live);
        let mut g = self.inner.lock();
        inv.last_checked_unix_s = g.last_checked_unix_s;
        inv.last_update_error = g.startup_update_error.take();
        for entry in &mut inv.entries {
            if let Some(err) = g.check_errors.get(&entry.id) {
                entry.check_error = Some(err.clone());
                if entry.update_status == UpdateStatus::Unknown {
                    entry.update_status = UpdateStatus::CheckFailed;
                }
            }
            if let Some(up) = g.upstream_cache.get(&entry.id) {
                entry.latest_version = Some(up.version.display_clean());
                entry.release_url = up.html_url.clone();
                if !entry.installed {
                    entry.update_status = UpdateStatus::NotInstalled;
                } else if let Some(inst) = entry.installed_version.as_deref().and_then(SemVer4::parse) {
                    entry.update_status = if up.version > inst {
                        UpdateStatus::UpdateAvailable
                    } else {
                        UpdateStatus::UpToDate
                    };
                }
            }
        }
        inv
    }

    pub fn task_status(&self) -> ComponentTaskStatus {
        self.inner.lock().task.clone()
    }

    /// Cancel an active cancellable component task (aborts WinHTTP handle immediately).
    /// Refuses cancellation once a self-update has entered `Phase::Applying` (point of no return).
    pub fn cancel_task(&self) -> ComponentTaskStatus {
        let mut g = self.inner.lock();
        if !g.worker_active {
            return g.task.clone();
        }
        if !g.task.cancellable || g.task.phase == ComponentTaskPhase::Applying {
            return g.task.clone();
        }
        if let Some(c) = g.cancel.as_ref() {
            c.cancel();
        }
        g.task.message = "Cancelling operation...".to_string();
        g.task.cancellable = false;
        g.task.clone()
    }

    /// Non-blocking shutdown hook called by `PulsePadEngineCore::shutdown()` (cancels WinHTTP
    /// immediately without unbounded thread join so engine teardown stays `<= 2000 ms`).
    pub fn shutdown(&self) {
        let g = self.inner.lock();
        if let Some(c) = g.cancel.as_ref() {
            c.cancel();
        }
    }

    fn begin_task(
        &self,
        component: Option<ComponentId>,
        action: &str,
        phase: ComponentTaskPhase,
        message: &str,
        cancellable: bool,
    ) -> Result<(ComponentTaskStatus, Arc<ActiveHttpCancel>), String> {
        let mut g = self.inner.lock();
        if g.worker_active {
            return Err("Another component task is already running. Wait for it to finish or cancel it first.".into());
        }
        let cancel = Arc::new(ActiveHttpCancel::new());
        let status = ComponentTaskStatus {
            state: ComponentTaskState::Running,
            phase,
            component,
            action: action.to_string(),
            message: message.to_string(),
            bytes_done: 0,
            bytes_total: 0,
            cancellable,
            requires_app_exit: false,
            reboot_recommended: false,
            error: None,
        };
        g.worker_active = true;
        g.cancel = Some(Arc::clone(&cancel));
        g.task = status.clone();
        Ok((status, cancel))
    }

    fn update_task<F>(&self, f: F)
    where
        F: FnOnce(&mut ComponentTaskStatus),
    {
        let mut g = self.inner.lock();
        f(&mut g.task);
    }

    fn finish_task<F>(&self, f: F)
    where
        F: FnOnce(&mut ManagerInner),
    {
        let mut g = self.inner.lock();
        f(&mut g);
        g.worker_active = false;
        g.cancel = None;
        g.task.cancellable = false;
    }

    /// Start an on-demand upstream check for PulsePad Studio, ViGEmBus, and HidHide (`vcredist_x64`
    /// is evaluated offline from Windows Registry with zero 24 MiB download). Returns immediately.
    pub fn start_check_updates(&self, core: Arc<PulsePadEngineCore>) -> Result<ComponentTaskStatus, String> {
        let (initial, cancel) = self.begin_task(
            None,
            "check_updates",
            ComponentTaskPhase::Checking,
            "Checking official GitHub Releases for PulsePad Studio, ViGEmBus, and HidHide...",
            true,
        )?;
        let mgr = Arc::clone(&core.components);
        std::thread::Builder::new()
            .name("pulsepad-pkg-check".into())
            .spawn(move || {
                let targets = [
                    (ComponentId::PulsepadStudio, PULSEPAD_REPO),
                    (ComponentId::Vigembus, VIGEMBUS_REPO),
                    (ComponentId::Hidhide, HIDHIDE_REPO),
                ];
                let mut found: HashMap<ComponentId, UpstreamReleaseInfo> = HashMap::new();
                let mut errs: HashMap<ComponentId, String> = HashMap::new();
                let mut cancelled = false;

                for (idx, (cid, repo)) in targets.iter().enumerate() {
                    if cancel.is_cancelled() {
                        cancelled = true;
                        break;
                    }
                    mgr.update_task(|t| {
                        t.component = Some(*cid);
                        t.bytes_done = idx as u64;
                        t.bytes_total = targets.len() as u64;
                        t.message = format!("Checking {}...", cid.display_name());
                    });
                    match fetch_latest_github_release(repo, &cancel) {
                        Ok(info) => {
                            found.insert(*cid, info);
                        }
                        Err(HttpError::Cancelled) => {
                            cancelled = true;
                            break;
                        }
                        Err(e) => {
                            errs.insert(*cid, e.to_string());
                        }
                    }
                }

                // Refresh local driver state too
                let _ = core.query_driver_env_status();

                mgr.finish_task(|st| {
                    if cancelled || cancel.is_cancelled() {
                        st.task.state = ComponentTaskState::Cancelled;
                        st.task.phase = ComponentTaskPhase::Complete;
                        st.task.message = "Update check cancelled.".to_string();
                        return;
                    }
                    st.last_checked_unix_s = Some(now_unix_s());
                    for (k, v) in found {
                        st.upstream_cache.insert(k, v);
                        st.check_errors.remove(&k);
                    }
                    for (k, e) in &errs {
                        st.check_errors.insert(*k, e.clone());
                    }
                    st.task.component = None;
                    st.task.bytes_done = targets.len() as u64;
                    st.task.bytes_total = targets.len() as u64;
                    st.task.phase = ComponentTaskPhase::Complete;
                    if errs.len() == targets.len() {
                        st.task.state = ComponentTaskState::Failed;
                        st.task.error = Some(
                            errs.values().next().cloned().unwrap_or_else(|| "Update check failed".into()),
                        );
                        st.task.message = "Could not reach GitHub Releases. Check your connection and retry."
                            .to_string();
                    } else if !errs.is_empty() {
                        st.task.state = ComponentTaskState::Succeeded;
                        st.task.message = format!(
                            "Checked updates ({} of {} reached; {} had network errors).",
                            targets.len() - errs.len(),
                            targets.len(),
                            errs.len()
                        );
                    } else {
                        st.task.state = ComponentTaskState::Succeeded;
                        st.task.message = "All component versions checked against official releases."
                            .to_string();
                    }
                });
            })
            .map_err(|e| {
                self.finish_task(|st| {
                    st.task.state = ComponentTaskState::Failed;
                    st.task.error = Some(format!("Failed to spawn update check worker: {e}"));
                });
                format!("Failed to spawn update check worker: {e}")
            })?;
        Ok(initial)
    }

    /// Start verified install or update for a component (works directly even before Check for Updates).
    pub fn start_install_or_update(
        &self,
        core: Arc<PulsePadEngineCore>,
        component: ComponentId,
    ) -> Result<ComponentTaskStatus, String> {
        let (initial, cancel) = self.begin_task(
            Some(component),
            "install_or_update",
            ComponentTaskPhase::Checking,
            &format!("Preparing {}...", component.display_name()),
            true,
        )?;
        let mgr = Arc::clone(&core.components);
        std::thread::Builder::new()
            .name("pulsepad-pkg-install".into())
            .spawn(move || {
                let res = match component {
                    ComponentId::PulsepadStudio => run_self_update_worker(Arc::clone(&core), &mgr, &cancel),
                    ComponentId::Vigembus | ComponentId::Hidhide | ComponentId::VcredistX64 => {
                        run_driver_install_worker(Arc::clone(&core), component, &mgr, &cancel)
                    }
                };
                if let Err(err) = res {
                    mgr.finish_task(|st| {
                        if cancel.is_cancelled() || err == "Operation cancelled" {
                            st.task.state = ComponentTaskState::Cancelled;
                            st.task.phase = ComponentTaskPhase::Complete;
                            st.task.message = format!("{} cancelled.", component.display_name());
                            st.task.error = None;
                        } else {
                            st.task.state = ComponentTaskState::Failed;
                            st.task.phase = ComponentTaskPhase::Complete;
                            st.task.message = format!("{} failed.", component.display_name());
                            st.task.error = Some(err);
                        }
                    });
                }
            })
            .map_err(|e| {
                self.finish_task(|st| {
                    st.task.state = ComponentTaskState::Failed;
                    st.task.error = Some(format!("Failed to spawn install worker: {e}"));
                });
                format!("Failed to spawn install worker: {e}")
            })?;
        Ok(initial)
    }

    /// Start safe uninstall for `pulsepad_studio`, `vigembus`, or `hidhide` (`vcredist_x64` disabled).
    pub fn start_uninstall(
        &self,
        core: Arc<PulsePadEngineCore>,
        component: ComponentId,
    ) -> Result<ComponentTaskStatus, String> {
        if component == ComponentId::VcredistX64 {
            return Err(
                "Microsoft Visual C++ x64 Runtime is shared by Windows apps and games; uninstall is intentionally disabled."
                    .into(),
            );
        }
        let (initial, cancel) = self.begin_task(
            Some(component),
            "uninstall",
            ComponentTaskPhase::PreparingSafety,
            &format!("Preparing safe uninstall for {}...", component.display_name()),
            true,
        )?;
        let mgr = Arc::clone(&core.components);
        std::thread::Builder::new()
            .name("pulsepad-pkg-uninstall".into())
            .spawn(move || {
                let res = match component {
                    ComponentId::PulsepadStudio => run_self_uninstall_worker(Arc::clone(&core), &mgr),
                    ComponentId::Vigembus | ComponentId::Hidhide => {
                        run_driver_uninstall_worker(Arc::clone(&core), component, &mgr, &cancel)
                    }
                    ComponentId::VcredistX64 => Err("VC++ x64 uninstall is disabled.".into()),
                };
                if let Err(err) = res {
                    mgr.finish_task(|st| {
                        if cancel.is_cancelled() || err == "Operation cancelled" {
                            st.task.state = ComponentTaskState::Cancelled;
                            st.task.phase = ComponentTaskPhase::Complete;
                            st.task.message = format!("{} uninstall cancelled.", component.display_name());
                            st.task.error = None;
                        } else {
                            st.task.state = ComponentTaskState::Failed;
                            st.task.phase = ComponentTaskPhase::Complete;
                            st.task.message = format!("{} uninstall failed.", component.display_name());
                            st.task.error = Some(err);
                        }
                    });
                }
            })
            .map_err(|e| {
                self.finish_task(|st| {
                    st.task.state = ComponentTaskState::Failed;
                    st.task.error = Some(format!("Failed to spawn uninstall worker: {e}"));
                });
                format!("Failed to spawn uninstall worker: {e}")
            })?;
        Ok(initial)
    }

    fn resolve_upstream(
        &self,
        component: ComponentId,
        repo: &str,
        cancel: &ActiveHttpCancel,
    ) -> Result<UpstreamReleaseInfo, String> {
        if let Some(cached) = self.inner.lock().upstream_cache.get(&component).cloned() {
            return Ok(cached);
        }
        let fresh = fetch_latest_github_release(repo, cancel).map_err(|e| e.to_string())?;
        let mut g = self.inner.lock();
        g.upstream_cache.insert(component, fresh.clone());
        g.check_errors.remove(&component);
        g.last_checked_unix_s = Some(now_unix_s());
        Ok(fresh)
    }
}

impl Default for ComponentManager {
    fn default() -> Self {
        Self::new()
    }
}

// ============================================================================
// WORKER ROUTINES (SELF-UPDATE, DRIVER INSTALL, DRIVER UNINSTALL, APP UNINSTALL)
// ============================================================================

fn run_self_update_worker(
    core: Arc<PulsePadEngineCore>,
    mgr: &ComponentManager,
    cancel: &ActiveHttpCancel,
) -> Result<(), String> {
    let exe_dir = std::env::current_exe()
        .map_err(|e| format!("Failed to determine executable path: {e}"))?
        .parent()
        .ok_or_else(|| "Executable has no parent folder".to_string())?
        .to_path_buf();
    let mode = detect_app_install_mode(&exe_dir);
    let current_ver = SemVer4::parse(env!("CARGO_PKG_VERSION"))
        .ok_or_else(|| "Invalid embedded app version".to_string())?;

    // For Portable mode, validate folder safety + writability BEFORE any network download!
    let safe_portable_dir = if mode == InstallMode::Portable {
        let p = validate_portable_app_dir(&exe_dir)?;
        check_dir_writable(&p)?;
        Some(p)
    } else {
        None
    };

    mgr.update_task(|t| {
        t.phase = ComponentTaskPhase::Checking;
        t.message = "Fetching latest official PulsePad Studio release metadata...".to_string();
    });
    let rel = mgr.resolve_upstream(ComponentId::PulsepadStudio, PULSEPAD_REPO, cancel)?;
    if rel.version <= current_ver {
        mgr.finish_task(|st| {
            st.task.state = ComponentTaskState::Succeeded;
            st.task.phase = ComponentTaskPhase::Complete;
            st.task.message = format!(
                "PulsePad Studio v{} is already up to date.",
                current_ver.display_clean()
            );
        });
        return Ok(());
    }

    let sums_url = rel
        .assets
        .get("SHA256SUMS.txt")
        .ok_or_else(|| "Latest GitHub Release is missing SHA256SUMS.txt".to_string())?
        .clone();
    let asset_name = if mode == InstallMode::Installed {
        "PulsePad-Studio-Windows-x64-Setup.exe"
    } else {
        "PulsePad-Studio-Windows-x64.zip"
    };
    let asset_url = rel
        .assets
        .get(asset_name)
        .ok_or_else(|| format!("Latest GitHub Release is missing {asset_name}"))?
        .clone();

    mgr.update_task(|t| {
        t.phase = ComponentTaskPhase::Downloading;
        t.message = format!("Downloading SHA256SUMS.txt for v{}...", rel.version.display_clean());
    });
    let sums_text = http_get_text(&sums_url, MAX_SHA256SUMS_BYTES, cancel).map_err(|e| e.to_string())?;
    let expected_sha = parse_sha256sums_entry(&sums_text, asset_name)?;

    let staging_root = updates_staging_dir();
    fs::create_dir_all(&staging_root)
        .map_err(|e| format!("Failed to create updates folder: {e}"))?;
    if is_reparse_point(&staging_root) {
        return Err("Refusing to stage update inside a junction/symlink folder".into());
    }
    let _ = fs::remove_file(staging_root.join("last_update_error.log"));

    let nonce = format!("{}_{}", std::process::id(), now_unix_s());
    let dest_path = staging_root.join(format!("{nonce}_{asset_name}"));

    mgr.update_task(|t| {
        t.phase = ComponentTaskPhase::Downloading;
        t.message = format!("Downloading {asset_name} (v{})...", rel.version.display_clean());
    });
    let dl = http_download_and_sha256(
        &asset_url,
        &dest_path,
        MAX_APP_DOWNLOAD_BYTES,
        cancel,
        |done, total| {
            mgr.update_task(|t| {
                t.bytes_done = done;
                t.bytes_total = total;
            });
        },
    )
    .map_err(|e| e.to_string())?;

    mgr.update_task(|t| {
        t.phase = ComponentTaskPhase::Verifying;
        t.message = "Verifying SHA-256 checksum...".to_string();
    });
    if !constant_time_eq_32(&dl.sha256, &expected_sha) {
        let _ = fs::remove_file(&dest_path);
        return Err(format!(
            "SHA-256 checksum mismatch for {asset_name}! Download was deleted for safety."
        ));
    }

    if mode == InstallMode::Installed {
        // Point of no return: lock out Cancel, flush profiles, uncloak HidHide, spawn PID+Mutex waiter!
        mgr.update_task(|t| {
            t.phase = ComponentTaskPhase::Applying;
            t.cancellable = false;
            t.message = "Flushing profiles, restoring HidHide, and launching silent updater...".to_string();
        });
        let _ = core.flush_profiles_now();
        let hh = core.hidhide_manager.lock().uncloak_session_all();
        core.publish_hidhide_status(&hh);
        core.bump_structural_seq();

        let expected_hex = sha256_hex(&expected_sha);
        let args = vec![
            "-Mode".to_string(),
            "installer".to_string(),
            "-TargetPid".to_string(),
            std::process::id().to_string(),
            "-ExePath".to_string(),
            dest_path.to_string_lossy().to_string(),
            "-ExpectedSha256".to_string(),
            expected_hex,
            "-LogDir".to_string(),
            staging_root.to_string_lossy().to_string(),
        ];
        if let Err(e) = spawn_handoff_script(&args) {
            let _ = fs::remove_file(&dest_path);
            return Err(e);
        }

        mgr.finish_task(|st| {
            st.task.state = ComponentTaskState::Succeeded;
            st.task.phase = ComponentTaskPhase::Complete;
            st.task.requires_app_exit = true;
            st.task.message = format!(
                "Update v{} verified. Closing PulsePad Studio to install and relaunch...",
                rel.version.display_clean()
            );
        });
        return Ok(());
    }

    // Portable Zip mode: validate ZIP Central Directory -> extract to staged dir -> verify manifest
    let _zip_guard = TempFileGuard(dest_path.clone());
    mgr.update_task(|t| {
        t.phase = ComponentTaskPhase::Verifying;
        t.message = "Validating portable archive entries and extracting safely...".to_string();
    });
    let _entry_cnt = validate_zip_archive(&dest_path)?;

    let stage_dir = staging_root.join(format!("staged_{nonce}"));
    if stage_dir.exists() {
        let _ = fs::remove_dir_all(&stage_dir);
    }
    fs::create_dir_all(&stage_dir)
        .map_err(|e| format!("Failed to create portable staging directory: {e}"))?;

    let tar_exe = system32_tool("tar.exe");
    let tar_out = Command::new(&tar_exe)
        .arg("-xf")
        .arg(&dest_path)
        .arg("-C")
        .arg(&stage_dir)
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .map_err(|e| format!("Failed to execute System32 tar.exe: {e}"))?;
    if !tar_out.status.success() {
        let _ = fs::remove_dir_all(&stage_dir);
        return Err(format!(
            "Archive extraction failed (exit {:?}): {}",
            tar_out.status.code(),
            String::from_utf8_lossy(&tar_out.stderr).trim()
        ));
    }

    // Verify zero reparse points and complete 10-file runtime manifest inside stage_dir
    if let Err(e) = verify_staged_portable_bundle(&stage_dir) {
        let _ = fs::remove_dir_all(&stage_dir);
        return Err(e);
    }

    // Point of no return: lock out Cancel, flush profiles, uncloak HidHide, spawn transactional swap!
    mgr.update_task(|t| {
        t.phase = ComponentTaskPhase::Applying;
        t.cancellable = false;
        t.message = "Flushing profiles, restoring HidHide, and applying verified portable update..."
            .to_string();
    });
    let _ = core.flush_profiles_now();
    let hh = core.hidhide_manager.lock().uncloak_session_all();
    core.publish_hidhide_status(&hh);
    core.bump_structural_seq();

    let app_dir = safe_portable_dir.expect("validated above");
    let args = vec![
        "-Mode".to_string(),
        "portable".to_string(),
        "-TargetPid".to_string(),
        std::process::id().to_string(),
        "-StageDir".to_string(),
        stage_dir.to_string_lossy().to_string(),
        "-AppDir".to_string(),
        app_dir.to_string_lossy().to_string(),
        "-LogDir".to_string(),
        staging_root.to_string_lossy().to_string(),
    ];
    if let Err(e) = spawn_handoff_script(&args) {
        let _ = fs::remove_dir_all(&stage_dir);
        return Err(e);
    }

    mgr.finish_task(|st| {
        st.task.state = ComponentTaskState::Succeeded;
        st.task.phase = ComponentTaskPhase::Complete;
        st.task.requires_app_exit = true;
        st.task.message = format!(
            "Portable update v{} verified. Closing PulsePad Studio to swap files and relaunch...",
            rel.version.display_clean()
        );
    });
    Ok(())
}

fn verify_staged_portable_bundle(stage_dir: &Path) -> Result<(), String> {
    fn check_tree_no_reparse(dir: &Path) -> Result<(), String> {
        if is_reparse_point(dir) {
            return Err("Staged portable bundle contains a forbidden junction/symlink".into());
        }
        let entries = fs::read_dir(dir).map_err(|e| format!("Failed reading staged bundle: {e}"))?;
        for ent in entries.flatten() {
            let p = ent.path();
            if is_reparse_point(&p) {
                return Err(format!(
                    "Staged portable bundle contains forbidden reparse point: {}",
                    p.display()
                ));
            }
            if p.is_dir() {
                check_tree_no_reparse(&p)?;
            }
        }
        Ok(())
    }

    check_tree_no_reparse(stage_dir)?;
    for rel in REQUIRED_PORTABLE_FILES {
        if !stage_dir.join(rel).is_file() {
            return Err(format!(
                "Staged portable update archive is missing required runtime file '{rel}'"
            ));
        }
    }
    Ok(())
}

fn run_driver_install_worker(
    core: Arc<PulsePadEngineCore>,
    component: ComponentId,
    mgr: &ComponentManager,
    cancel: &ActiveHttpCancel,
) -> Result<(), String> {
    let (download_url, file_name, expected_cns, installer_params) = match component {
        ComponentId::Vigembus => {
            mgr.update_task(|t| {
                t.phase = ComponentTaskPhase::Checking;
                t.message = "Resolving official WHQL ViGEmBus release...".to_string();
            });
            let rel = mgr.resolve_upstream(ComponentId::Vigembus, VIGEMBUS_REPO, cancel)?;
            let (name, url) = pick_driver_asset(ComponentId::Vigembus, &rel)
                .ok_or_else(|| "Official ViGEmBus release is missing an x64 .exe installer".to_string())?;
            (url, name, NEFARIUS_SIGNER_CNS, "/norestart")
        }
        ComponentId::Hidhide => {
            mgr.update_task(|t| {
                t.phase = ComponentTaskPhase::Checking;
                t.message = "Resolving official WHQL HidHide release...".to_string();
            });
            let rel = mgr.resolve_upstream(ComponentId::Hidhide, HIDHIDE_REPO, cancel)?;
            let (name, url) = pick_driver_asset(ComponentId::Hidhide, &rel)
                .ok_or_else(|| "Official HidHide release is missing an x64 .exe installer".to_string())?;
            (url, name, NEFARIUS_SIGNER_CNS, "/norestart")
        }
        ComponentId::VcredistX64 => {
            let already = query_vcredist_x64_reg().is_some();
            let params = if already {
                "/repair /passive /norestart"
            } else {
                "/install /passive /norestart"
            };
            (
                VCREDIST_X64_URL.to_string(),
                "vc_redist.x64.exe".to_string(),
                MICROSOFT_SIGNER_CNS,
                params,
            )
        }
        ComponentId::PulsepadStudio => return Err("Use self-update for PulsePad Studio".into()),
    };

    let staging_root = updates_staging_dir();
    fs::create_dir_all(&staging_root)
        .map_err(|e| format!("Failed to create updates folder: {e}"))?;
    if is_reparse_point(&staging_root) {
        return Err("Refusing to download driver installer into a junction/symlink directory".into());
    }
    let dest_path = staging_root.join(format!("{}_{}_{file_name}", std::process::id(), now_unix_s()));
    let _temp_guard = TempFileGuard(dest_path.clone());

    mgr.update_task(|t| {
        t.phase = ComponentTaskPhase::Downloading;
        t.message = format!("Downloading {file_name}...");
    });
    let _dl = http_download_and_sha256(
        &download_url,
        &dest_path,
        MAX_DRIVER_DOWNLOAD_BYTES,
        cancel,
        |done, total| {
            mgr.update_task(|t| {
                t.bytes_done = done;
                t.bytes_total = total;
            });
        },
    )
    .map_err(|e| e.to_string())?;

    // Reopen with FILE_SHARE_READ ONLY and hold lock across WinVerifyTrust AND ShellExecuteExW!
    mgr.update_task(|t| {
        t.phase = ComponentTaskPhase::Verifying;
        t.message = format!("Verifying Authenticode digital signature on {file_name}...");
    });
    let locked = LockedReadOnlyFile::open(&dest_path)?;
    let verified_cn = verify_authenticode_locked(&locked, expected_cns, true)?;

    // Acquire component-specific hardware safety guards BEFORE launching elevated installer
    mgr.update_task(|t| {
        t.phase = ComponentTaskPhase::PreparingSafety;
        t.message = format!("Verified signer '{verified_cn}'. Preparing safe driver handoff...");
    });
    let _vg_guard = if component == ComponentId::Vigembus {
        Some(VigemMaintenanceGuard::enter(Arc::clone(&core)))
    } else {
        None
    };
    let _hh_guard = if component == ComponentId::Hidhide {
        let g = HidHideMaintenanceGuard::enter(Arc::clone(&core));
        let st = core.hidhide_manager.lock().uncloak_session_all();
        core.publish_hidhide_status(&st);
        core.bump_structural_seq();
        Some(g)
    } else {
        None
    };

    mgr.update_task(|t| {
        t.phase = ComponentTaskPhase::RunningInstaller;
        t.cancellable = false;
        t.message = format!(
            "Waiting for elevated {} installer (approve UAC prompt)...",
            component.display_name()
        );
    });
    let outcome = run_elevated_and_wait(&dest_path, installer_params, &staging_root, cancel)?;
    drop(locked); // Release read-only lock so TempFileGuard deletes the installer cleanly!
    drop(_vg_guard);
    drop(_hh_guard);

    let _ = core.query_driver_env_status();
    apply_elevated_outcome(mgr, component, "install", outcome)
}

fn run_driver_uninstall_worker(
    core: Arc<PulsePadEngineCore>,
    component: ComponentId,
    mgr: &ComponentManager,
    cancel: &ActiveHttpCancel,
) -> Result<(), String> {
    let reg = match component {
        ComponentId::Vigembus => {
            scan_hklm_uninstall_driver(|n| n.contains("vigem") || n.contains("virtual gamepad emulation bus"))
        }
        ComponentId::Hidhide => scan_hklm_uninstall_driver(|n| n.contains("hidhide")),
        _ => return Err("Unsupported driver uninstall target".into()),
    };
    let guid = reg.msi_guid.ok_or_else(|| {
        format!(
            "Could not find a verified Windows Installer (MSI) ProductCode for {} in HKLM Uninstall. Use Windows Settings -> Installed Apps.",
            component.display_name()
        )
    })?;

    let _vg_guard = if component == ComponentId::Vigembus {
        Some(VigemMaintenanceGuard::enter(Arc::clone(&core)))
    } else {
        None
    };
    let _hh_guard = if component == ComponentId::Hidhide {
        let g = HidHideMaintenanceGuard::enter(Arc::clone(&core));
        mgr.update_task(|t| {
            t.phase = ComponentTaskPhase::PreparingSafety;
            t.message = "Uncloaking PulsePad session devices and verifying HidHide is safe to remove..."
                .to_string();
        });
        let st = core.hidhide_manager.lock().uncloak_session_all();
        core.publish_hidhide_status(&st);
        core.bump_structural_seq();

        // Fail-closed HidHide safety gate: NEVER uninstall while errored, Busy, or ANY device cloaked!
        // Check `last_error` BEFORE `installed` so `HidHideOpenError::Failed` or IOCTL errors fail closed.
        if st.busy {
            return Err(
                "HidHide is currently in use by another app (such as HidHide Configuration Client or DS4Windows). Close that app first so PulsePad can verify zero controllers remain cloaked before uninstalling."
                    .into(),
            );
        }
        if let Some(err) = st.last_error {
            return Err(format!(
                "Could not verify HidHide cloak state ({err}). Uninstall aborted to prevent stranding hidden controllers."
            ));
        }
        if st.installed {
            if !st.cloaked_devices.is_empty() {
                return Err(format!(
                    "HidHide still has {} cloaked device(s) configured outside this PulsePad session. Open HidHide Configuration Client -> Devices, uncheck all devices, close HidHide Configuration Client, and retry.",
                    st.cloaked_devices.len()
                ));
            }
            // All clear: disable global cloak active bit before MSI removal
            let off_st = core.hidhide_manager.lock().set_active(false)?;
            core.publish_hidhide_status(&off_st);
            core.bump_structural_seq();
        }
        Some(g)
    } else {
        None
    };

    mgr.update_task(|t| {
        t.phase = ComponentTaskPhase::RunningInstaller;
        t.cancellable = false;
        t.message = format!(
            "Waiting for elevated {} uninstaller (approve UAC prompt)...",
            component.display_name()
        );
    });
    let msiexec = system32_tool("msiexec.exe");
    let sys32 = net_verify::system32_dir();
    let params = format!("/x {guid} /norestart");
    let outcome = run_elevated_and_wait(&msiexec, &params, &sys32, cancel)?;
    drop(_vg_guard);
    drop(_hh_guard);

    let _ = core.query_driver_env_status();
    apply_elevated_outcome(mgr, component, "uninstall", outcome)
}

fn run_self_uninstall_worker(core: Arc<PulsePadEngineCore>, mgr: &ComponentManager) -> Result<(), String> {
    let exe_dir = std::env::current_exe()
        .map_err(|e| format!("Failed to locate executable: {e}"))?
        .parent()
        .ok_or_else(|| "Executable has no parent folder".to_string())?
        .to_path_buf();
    let unins = exe_dir.join("unins000.exe");
    if detect_app_install_mode(&exe_dir) != InstallMode::Installed || !unins.is_file() {
        return Err(
            "PulsePad Studio is running in Portable mode — simply close the app and delete its folder to uninstall."
                .into(),
        );
    }

    mgr.update_task(|t| {
        t.phase = ComponentTaskPhase::Applying;
        t.cancellable = false;
        t.message = "Flushing profiles, restoring HidHide, and launching uninstaller...".to_string();
    });
    let _ = core.flush_profiles_now();
    let hh = core.hidhide_manager.lock().uncloak_session_all();
    core.publish_hidhide_status(&hh);
    core.bump_structural_seq();

    let staging_root = updates_staging_dir();
    let args = vec![
        "-Mode".to_string(),
        "uninstall".to_string(),
        "-TargetPid".to_string(),
        std::process::id().to_string(),
        "-ExePath".to_string(),
        unins.to_string_lossy().to_string(),
        "-LogDir".to_string(),
        staging_root.to_string_lossy().to_string(),
    ];
    spawn_handoff_script(&args)?;

    mgr.finish_task(|st| {
        st.task.state = ComponentTaskState::Succeeded;
        st.task.phase = ComponentTaskPhase::Complete;
        st.task.requires_app_exit = true;
        st.task.message = "Closing PulsePad Studio to launch the Windows uninstaller...".to_string();
    });
    Ok(())
}

fn apply_elevated_outcome(
    mgr: &ComponentManager,
    component: ComponentId,
    verb: &str,
    outcome: ElevatedRunOutcome,
) -> Result<(), String> {
    let name = component.display_name();
    match outcome {
        ElevatedRunOutcome::UserCancelledUac => {
            mgr.finish_task(|st| {
                st.task.state = ComponentTaskState::Cancelled;
                st.task.phase = ComponentTaskPhase::Complete;
                st.task.message = format!("{name} {verb} cancelled (UAC declined).");
            });
            Ok(())
        }
        ElevatedRunOutcome::DetachedOnCancel => {
            mgr.finish_task(|st| {
                st.task.state = ComponentTaskState::Cancelled;
                st.task.phase = ComponentTaskPhase::Complete;
                st.task.message = format!(
                    "Detached from {name} installer. Close its Windows wizard window if still open."
                );
            });
            Ok(())
        }
        ElevatedRunOutcome::Exited(0) => {
            let reboot = component == ComponentId::Hidhide;
            mgr.finish_task(|st| {
                st.task.state = ComponentTaskState::Succeeded;
                st.task.phase = ComponentTaskPhase::Complete;
                st.task.reboot_recommended = reboot;
                st.task.message = if reboot {
                    format!("{name} {verb} completed. Reboot Windows to finish applying the HidHide filter driver.")
                } else {
                    format!("{name} {verb} completed successfully.")
                };
            });
            Ok(())
        }
        ElevatedRunOutcome::Exited(3010) => {
            mgr.finish_task(|st| {
                st.task.state = ComponentTaskState::Succeeded;
                st.task.phase = ComponentTaskPhase::Complete;
                st.task.reboot_recommended = true;
                st.task.message = format!("{name} {verb} succeeded — Windows reboot required to activate changes.");
            });
            Ok(())
        }
        ElevatedRunOutcome::Exited(1638) if component == ComponentId::VcredistX64 => {
            mgr.finish_task(|st| {
                st.task.state = ComponentTaskState::Succeeded;
                st.task.phase = ComponentTaskPhase::Complete;
                st.task.message = "A newer Microsoft Visual C++ x64 Runtime is already installed.".to_string();
            });
            Ok(())
        }
        ElevatedRunOutcome::Exited(1602) => {
            mgr.finish_task(|st| {
                st.task.state = ComponentTaskState::Cancelled;
                st.task.phase = ComponentTaskPhase::Complete;
                st.task.message = format!("{name} {verb} was cancelled in the installer window.");
            });
            Ok(())
        }
        ElevatedRunOutcome::Exited(1618) => Err(
            "Another Windows Installer operation is already in progress (code 1618). Wait for it to finish and retry."
                .into(),
        ),
        ElevatedRunOutcome::Exited(code) => Err(format!(
            "{name} {verb} exited with Windows code {code}."
        )),
    }
}

// ============================================================================
// NON-VACUOUS UNIT & WINDOWS SECURITY VERIFICATION TESTS
// ============================================================================

#[cfg(test)]
mod tests {
    use super::*;
    use net_verify::{
        resolve_redirect_url, sha256_bytes, sha256_hex, validate_zip_entry_name,
    };

    #[test]
    fn semver4_normalizes_and_rejects_malformed() {
        assert_eq!(SemVer4::parse("1.5.230"), SemVer4::parse("v1.5.230.0"));
        assert_eq!(SemVer4::parse("14.52.37029.00"), Some(SemVer4(14, 52, 37029, 0)));
        assert_eq!(SemVer4::parse("2.3.0+4"), Some(SemVer4(2, 3, 0, 0)));
        assert!(SemVer4::parse("v2.3.0").unwrap() > SemVer4::parse("2.2.0").unwrap());
        assert!(SemVer4::parse("2.3.0-rc.1").is_none());
        assert!(SemVer4::parse("1.2.3.4.5").is_none());
        assert!(SemVer4::parse("").is_none());
        assert!(SemVer4::parse("v1.a.0").is_none());
    }

    #[test]
    fn https_url_and_redirect_allowlist_fail_closed() {
        let ok = parse_and_validate_https_url(
            "https://objects.githubusercontent.com/dl/file.zip?sig=abc&exp=123#frag",
        )
        .expect("allowlisted presigned URL must pass");
        assert_eq!(ok.host, "objects.githubusercontent.com");
        assert_eq!(ok.object_name, "/dl/file.zip?sig=abc&exp=123");

        // Relative redirects stay allowlisted and preserve query
        let rel = resolve_redirect_url(&ok, "/next/path?k=v").expect("origin-relative redirect");
        assert_eq!(rel.host, "objects.githubusercontent.com");
        assert_eq!(rel.object_name, "/next/path?k=v");

        let scheme_rel = resolve_redirect_url(&ok, "//github.com/nefarius/HidHide/releases/tag/v1.5.230.0")
            .expect("scheme-relative redirect");
        assert_eq!(scheme_rel.host, "github.com");

        // Reject HTTP downgrade, userinfo injection, non-443 ports, IP literals, unallowlisted hosts, CRLF
        for bad in [
            "http://github.com/a/b",
            "https://github.com@example.com/a/b",
            "https://github.com:8443/a/b",
            "https://127.0.0.1/a/b",
            "https://[::1]/a/b",
            "https://example.com/a/b",
            "https://github.com.example.com/a/b",
            "https://github.com/a\r\nX-Inject: 1",
            "https://github.com\\evil",
        ] {
            assert!(
                parse_and_validate_https_url(bad).is_err(),
                "Expected URL to be rejected: {bad}"
            );
        }
        assert!(resolve_redirect_url(&ok, "https://example.com/hijack").is_err());
        assert!(resolve_redirect_url(&ok, "http://github.com/downgrade").is_err());
    }

    #[test]
    fn msi_guid_validator_and_extractor_fail_closed() {
        let g = "{01E0AB21-D1CC-42B4-9DFF-84FFE4F26DAF}";
        assert!(is_valid_braced_guid(g));
        assert_eq!(
            extract_msi_product_guid("HidHide", None, Some(&format!("MsiExec.exe /X{g}"))),
            Some(g.to_string())
        );
        assert_eq!(
            extract_msi_product_guid(g, Some(1), None),
            Some(g.to_string())
        );
        // Reject shell injection, non-msiexec uninstallers, & multi-byte UTF-8 boundary slicing
        assert!(
            extract_msi_product_guid("x", None, Some(&format!("MsiExec.exe /X{g} && calc.exe")))
                .is_none()
        );
        assert!(
            extract_msi_product_guid("x", None, Some("MsiExec.exe /X{01E0AB21-éééééééééééééééééééé}"))
                .is_none()
        );
        assert!(extract_msi_product_guid("x", None, Some(r"C:\Temp\uninst.exe /S")).is_none());
        assert!(!is_valid_braced_guid("{01E0AB21-D1CC-42B4-9DFF-84FFE4F26DA}"));
    }

    #[test]
    fn cng_sha256_and_sha256sums_parser_verified() {
        // Official NIST FIPS 180-4 test vectors
        let empty = sha256_hex(&sha256_bytes(b"").unwrap());
        assert_eq!(
            empty,
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        let abc = sha256_hex(&sha256_bytes(b"abc").unwrap());
        assert_eq!(
            abc,
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );

        let sums = format!(
            "\u{FEFF}{abc}  PulsePad-Studio-Windows-x64.zip\r\n{empty} *PulsePad-Studio-Windows-x64-Setup.exe\r\n"
        );
        let d1 = parse_sha256sums_entry(&sums, "PulsePad-Studio-Windows-x64.zip").unwrap();
        assert_eq!(sha256_hex(&d1), abc);
        let d2 = parse_sha256sums_entry(&sums, "PulsePad-Studio-Windows-x64-Setup.exe").unwrap();
        assert_eq!(sha256_hex(&d2), empty);
        assert!(parse_sha256sums_entry(&sums, "missing.zip").is_err());

        // Reject conflicting duplicates
        let bad_dup = format!("{abc}  a.zip\n{empty}  a.zip\n");
        assert!(parse_sha256sums_entry(&bad_dup, "a.zip").is_err());
    }

    #[test]
    fn zip_entry_validator_rejects_traversal_and_ads() {
        assert!(validate_zip_entry_name("pulsepad_studio.exe").is_ok());
        assert!(validate_zip_entry_name("data/flutter_assets/assets/icon/pulsepad_icon.png").is_ok());
        for bad in [
            "",
            "../evil.dll",
            r"data\..\..\evil.exe",
            "/etc/passwd",
            r"\Windows\System32\evil.dll",
            "C:evil.exe",
            "file.exe:ads",
            "bad\nname.txt",
        ] {
            assert!(
                validate_zip_entry_name(bad).is_err(),
                "Expected ZIP entry to be rejected: {bad}"
            );
        }
    }

    #[test]
    fn portable_path_guard_blocks_unsafe_directories() {
        assert!(validate_portable_app_dir(Path::new(r"C:\")).is_err());
        if let Ok(sr) = std::env::var("SystemRoot") {
            assert!(validate_portable_app_dir(Path::new(&sr)).is_err());
        }
        if let Ok(pf) = std::env::var("ProgramFiles") {
            assert!(validate_portable_app_dir(Path::new(&pf)).is_err());
        }
        if let Ok(up) = std::env::var("USERPROFILE") {
            assert!(validate_portable_app_dir(Path::new(&up)).is_err());
            let desktop = PathBuf::from(&up).join("Desktop");
            if desktop.is_dir() {
                assert!(validate_portable_app_dir(&desktop).is_err());
            }
        }
        // A dedicated subfolder outside TEMP/ProgramFiles should be allowed
        let local_app = std::env::var("LOCALAPPDATA").unwrap();
        let probe = PathBuf::from(local_app).join(format!("PulsePadTestDir_{}", std::process::id()));
        fs::create_dir_all(&probe).unwrap();
        let res = validate_portable_app_dir(&probe);
        let _ = fs::remove_dir_all(&probe);
        assert!(res.is_ok(), "Dedicated user subfolder should be allowed: {res:?}");
    }

    #[test]
    fn offline_authenticode_verifies_windows_kernel_and_fails_closed_on_wrong_cn_or_unsigned() {
        // Probe embedded-signed Windows kernel binary (0 network calls with allow_online_revocation = false)
        let sys32 = net_verify::system32_dir();
        let signed = [
            sys32.join("ntoskrnl.exe"),
            sys32.join("consent.exe"),
            sys32.join(r"drivers\ntfs.sys"),
        ]
        .into_iter()
        .find(|p| p.is_file())
        .expect("Expected at least one embedded-signed Windows system binary");

        let locked = LockedReadOnlyFile::open(&signed).expect("lock system binary");
        let cn = verify_authenticode_locked(&locked, &["Microsoft Windows"], false)
            .expect("Embedded-signed Windows binary must verify cleanly");
        assert_eq!(cn, "Microsoft Windows");

        // Exact CN enforcement: even another Microsoft CN or Nefarius CN must fail closed!
        assert!(verify_authenticode_locked(&locked, MICROSOFT_SIGNER_CNS, false).is_err());
        assert!(verify_authenticode_locked(&locked, NEFARIUS_SIGNER_CNS, false).is_err());
        drop(locked);

        // Unsigned temp file must fail closed!
        let unsigned =
            std::env::temp_dir().join(format!("pulsepad_unsigned_{}.exe", std::process::id()));
        fs::write(&unsigned, b"MZ_NOT_SIGNED_TEST_PAYLOAD").unwrap();
        let locked_bad = LockedReadOnlyFile::open(&unsigned).unwrap();
        let bad_res = verify_authenticode_locked(&locked_bad, MICROSOFT_SIGNER_CNS, false);
        drop(locked_bad);
        let _ = fs::remove_file(&unsigned);
        assert!(
            bad_res.is_err(),
            "Unsigned binary must fail Authenticode verification"
        );
    }

    #[test]
    fn zip_central_directory_validator_accepts_valid_and_rejects_zip_slip() {
        fn build_stored_zip(entry_name: &str, payload: &[u8]) -> Vec<u8> {
            let name_b = entry_name.as_bytes();
            let crc = crc32fast::hash(payload);
            let mut out = Vec::new();
            // Local file header
            out.extend_from_slice(&0x0403_4b50u32.to_le_bytes());
            out.extend_from_slice(&20u16.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(&crc.to_le_bytes());
            out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
            out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
            out.extend_from_slice(&(name_b.len() as u16).to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(name_b);
            out.extend_from_slice(payload);

            let cd_off = out.len() as u32;
            // Central Directory header
            out.extend_from_slice(&0x0201_4b50u32.to_le_bytes());
            out.extend_from_slice(&20u16.to_le_bytes());
            out.extend_from_slice(&20u16.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(&crc.to_le_bytes());
            out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
            out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
            out.extend_from_slice(&(name_b.len() as u16).to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(&0u32.to_le_bytes());
            out.extend_from_slice(&0u32.to_le_bytes());
            out.extend_from_slice(name_b);

            let cd_size = out.len() as u32 - cd_off;
            // End of Central Directory
            out.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(&1u16.to_le_bytes());
            out.extend_from_slice(&1u16.to_le_bytes());
            out.extend_from_slice(&cd_size.to_le_bytes());
            out.extend_from_slice(&cd_off.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out
        }

        let good_p = std::env::temp_dir().join(format!("pulsepad_good_{}.zip", std::process::id()));
        let bad_p = std::env::temp_dir().join(format!("pulsepad_bad_{}.zip", std::process::id()));
        fs::write(&good_p, build_stored_zip("data/icudtl.dat", b"hello")).unwrap();
        fs::write(&bad_p, build_stored_zip("../evil.dll", b"boom")).unwrap();

        assert_eq!(validate_zip_archive(&good_p).unwrap(), 1);
        assert!(validate_zip_archive(&bad_p).is_err());

        let _ = fs::remove_file(&good_p);
        let _ = fs::remove_file(&bad_p);
    }

    #[test]
    fn offline_inventory_returns_all_four_components() {
        let inv = query_inventory_offline(false, &HidHideStatus::default());
        assert_eq!(inv.app_version, env!("CARGO_PKG_VERSION"));
        assert_eq!(inv.entries.len(), 4);
        assert_eq!(inv.entries[0].id, ComponentId::PulsepadStudio);
        assert_eq!(inv.entries[1].id, ComponentId::Vigembus);
        assert_eq!(inv.entries[2].id, ComponentId::Hidhide);
        assert_eq!(inv.entries[3].id, ComponentId::VcredistX64);
        assert!(!inv.entries[3].can_uninstall);
    }
}
