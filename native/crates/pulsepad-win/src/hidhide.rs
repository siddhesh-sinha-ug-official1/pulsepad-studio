//! Single-owner, crash-safe direct `\\.\HidHide` IOCTL manager for cloaking physical PlayStation
//! HID interfaces from games while keeping PulsePad Studio whitelisted.
//!
//! Crash-safe HidHide session invariants:
//! - Single-owner `HidHideManager` with `shutting_down` latch (zero bypassed cloak paths).
//! - Exclusive single-handle IOCTL discipline (`\\.\HidHide` enforces `WdfDeviceInitSetExclusive(TRUE)`,
//!   so every operation opens the control device at most ONCE with transient busy retries).
//! - Process-scoped exclusive kernel lockfile (`%LOCALAPPDATA%\PulsePadStudio\hidhide_owner.lock`,
//!   immune to Win32 mutex thread-affinity) and durable atomic crash journal
//!   (`%LOCALAPPDATA%\PulsePadStudio\hidhide_session.json`) written with `File::sync_all()` +
//!   `MoveFileExW` BEFORE executing any cloak IOCTL.
//! - Respects existing user `WL_INVERSE` settings without silently flipping them; computes true
//!   PulsePad visibility under both allow-list and inverse-blocklist modes.
//! - Preserves unrelated user-cloaked devices; restores `ACTIVE = false` ONLY if
//!   `prior_active_state == false && post_uncloak_blacklist.is_empty()`.
//! - Resolves current exe NT path via `GetFinalPathNameByHandleW(..., VOLUME_NAME_NT)` (SUBST/junction safe)
//!   and retries `ioctl_get_multi_sz` up to 3x on `ERROR_INSUFFICIENT_BUFFER` / `ERROR_MORE_DATA`.

use serde::{Deserialize, Serialize};
use std::ffi::c_void;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;
use windows::Win32::Foundation::{
    CloseHandle, ERROR_ACCESS_DENIED, ERROR_FILE_NOT_FOUND, ERROR_INSUFFICIENT_BUFFER,
    ERROR_MORE_DATA, ERROR_PATH_NOT_FOUND, ERROR_SHARING_VIOLATION, FILETIME, GENERIC_READ,
    GENERIC_WRITE, GetLastError, HANDLE, INVALID_HANDLE_VALUE, WAIT_ABANDONED, WAIT_OBJECT_0,
};
use windows::Win32::Storage::FileSystem::{
    CREATE_ALWAYS, CreateFileW, FILE_ATTRIBUTE_NORMAL, FILE_SHARE_DELETE, FILE_SHARE_MODE,
    FILE_SHARE_READ, FILE_SHARE_WRITE, GetFinalPathNameByHandleW, MOVEFILE_REPLACE_EXISTING,
    MOVEFILE_WRITE_THROUGH, MoveFileExW, OPEN_EXISTING, QueryDosDeviceW, SYNCHRONIZE,
    VOLUME_NAME_NT,
};
use windows::Win32::System::IO::DeviceIoControl;
use windows::Win32::System::Threading::{
    GetCurrentProcess, GetProcessTimes, OpenMutexW, ReleaseMutex, SYNCHRONIZATION_ACCESS_RIGHTS,
    WaitForSingleObject,
};
use windows::core::{PCWSTR, w};

const IOCTL_GET_WHITELIST: u32 = 0x8001_6000;
const IOCTL_SET_WHITELIST: u32 = 0x8001_6004;
const IOCTL_GET_BLACKLIST: u32 = 0x8001_6008;
const IOCTL_SET_BLACKLIST: u32 = 0x8001_600C;
const IOCTL_GET_ACTIVE: u32 = 0x8001_6010;
const IOCTL_SET_ACTIVE: u32 = 0x8001_6014;
const IOCTL_GET_WL_INVERSE: u32 = 0x8001_6018;

static JOURNAL_TMP_SEQ: AtomicU64 = AtomicU64::new(1);

/// Snapshot of the installed Nefarius HidHide filter driver state.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct HidHideStatus {
    pub installed: bool,
    /// True when `\\.\HidHide` exists (driver is installed) but another application currently
    /// holds the driver's single exclusive control handle (`ERROR_ACCESS_DENIED` / `ERROR_SHARING_VIOLATION`).
    #[serde(default)]
    pub busy: bool,
    pub active: bool,
    pub inverse_whitelist: bool,
    /// True when PulsePad Studio can see cloaked HID devices under the active allow/inverse-list mode.
    pub self_whitelisted: bool,
    pub self_nt_path: String,
    pub cloaked_devices: Vec<String>,
    pub last_error: Option<String>,
}

/// On-disk write-ahead crash recovery journal for PulsePad-owned HidHide cloaks.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct HidHideSessionJournal {
    pub schema_version: u32,
    pub pid: u32,
    pub creation_filetime_100ns: u64,
    #[serde(default)]
    pub owner_mutex_name: String,
    /// Process-scoped exclusive kernel lockfile path (schema v2; immune to Win32 mutex thread affinity).
    #[serde(default)]
    pub owner_lock_path: String,
    pub prior_active_state: bool,
    pub prior_inverse_state: bool,
    pub cloaked_instances: Vec<String>,
}

struct OwnedHandle(HANDLE);
unsafe impl Send for OwnedHandle {}

impl Drop for OwnedHandle {
    fn drop(&mut self) {
        if !self.0.is_invalid() && !self.0.0.is_null() {
            let _ = unsafe { CloseHandle(self.0) };
        }
    }
}

/// Probe result for a previous session's named owner mutex.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OwnerMutexState {
    DeadOrAbandoned,
    LiveOwner,
}

/// Inspect whether the named kernel mutex from a prior `hidhide_session.json` is abandoned/gone or live.
pub fn probe_owner_mutex(mutex_name: &str) -> OwnerMutexState {
    if mutex_name.is_empty() {
        return OwnerMutexState::DeadOrAbandoned;
    }
    let wide: Vec<u16> = mutex_name.encode_utf16().chain(std::iter::once(0)).collect();
    match unsafe {
        OpenMutexW(
            SYNCHRONIZATION_ACCESS_RIGHTS(SYNCHRONIZE.0),
            false,
            PCWSTR(wide.as_ptr()),
        )
    } {
        Ok(h) if !h.is_invalid() => {
            let guard = OwnedHandle(h);
            let wait = unsafe { WaitForSingleObject(guard.0, 0) };
            if wait == WAIT_ABANDONED || wait == WAIT_OBJECT_0 {
                let _ = unsafe { ReleaseMutex(guard.0) };
                OwnerMutexState::DeadOrAbandoned
            } else {
                // WAIT_TIMEOUT or unexpected error: treat conservatively as live owner
                OwnerMutexState::LiveOwner
            }
        }
        Err(_) => {
            let err = unsafe { GetLastError() };
            if err == ERROR_FILE_NOT_FOUND {
                OwnerMutexState::DeadOrAbandoned
            } else if err == ERROR_ACCESS_DENIED {
                // Live elevated process owns the mutex — never disturb it!
                OwnerMutexState::LiveOwner
            } else {
                OwnerMutexState::LiveOwner
            }
        }
        Ok(_) => OwnerMutexState::DeadOrAbandoned,
    }
}

/// Acquire a process-scoped exclusive kernel lockfile (`dwShareMode = 0`).
/// Automatically released by the Windows kernel when the owning process exits or crashes,
/// and completely immune to Win32 mutex thread-affinity across FFI / supervisor / Drop threads.
fn acquire_owner_lockfile(path: &Path) -> Result<OwnedHandle, String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("create_dir_all lockfile failed: {e}"))?;
    }
    let wide: Vec<u16> = path
        .to_string_lossy()
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    match unsafe {
        CreateFileW(
            PCWSTR(wide.as_ptr()),
            (GENERIC_READ | GENERIC_WRITE).0,
            FILE_SHARE_MODE(0),
            None,
            CREATE_ALWAYS,
            FILE_ATTRIBUTE_NORMAL,
            None,
        )
    } {
        Ok(h) if !h.is_invalid() => Ok(OwnedHandle(h)),
        Ok(_) => Err("CreateFileW owner lockfile returned INVALID_HANDLE_VALUE".into()),
        Err(e) => Err(format!("CreateFileW owner lockfile failed: {e}")),
    }
}

/// Probe whether a previous session's exclusive kernel lockfile is still held by a live process.
pub fn probe_owner_lockfile(path: &Path) -> OwnerMutexState {
    if path.as_os_str().is_empty() {
        return OwnerMutexState::DeadOrAbandoned;
    }
    let wide: Vec<u16> = path
        .to_string_lossy()
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    match unsafe {
        CreateFileW(
            PCWSTR(wide.as_ptr()),
            (GENERIC_READ | GENERIC_WRITE).0,
            FILE_SHARE_MODE(0),
            None,
            OPEN_EXISTING,
            FILE_ATTRIBUTE_NORMAL,
            None,
        )
    } {
        Ok(h) if !h.is_invalid() => {
            let _guard = OwnedHandle(h);
            OwnerMutexState::DeadOrAbandoned
        }
        Ok(_) => OwnerMutexState::DeadOrAbandoned,
        Err(_) => {
            let err = unsafe { GetLastError() };
            if err == ERROR_FILE_NOT_FOUND || err == ERROR_PATH_NOT_FOUND {
                OwnerMutexState::DeadOrAbandoned
            } else {
                // ERROR_SHARING_VIOLATION / ERROR_ACCESS_DENIED / unknown: fail closed as LiveOwner
                OwnerMutexState::LiveOwner
            }
        }
    }
}

/// Default HidHide crash-recovery journal path: `%LOCALAPPDATA%\PulsePadStudio\hidhide_session.json`.
pub fn default_hidhide_journal_path() -> PathBuf {
    let base = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    base.join("PulsePadStudio").join("hidhide_session.json")
}

fn lock_path_for_journal(journal_path: &Path) -> PathBuf {
    journal_path.with_extension("lock")
}

fn current_process_creation_time_100ns() -> u64 {
    let mut create = FILETIME::default();
    let mut exit = FILETIME::default();
    let mut kernel = FILETIME::default();
    let mut user = FILETIME::default();
    if unsafe {
        GetProcessTimes(
            GetCurrentProcess(),
            &mut create,
            &mut exit,
            &mut kernel,
            &mut user,
        )
    }
    .is_ok()
    {
        ((create.dwHighDateTime as u64) << 32) | (create.dwLowDateTime as u64)
    } else {
        0
    }
}

fn atomic_write_journal(path: &Path, journal: &HidHideSessionJournal) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("create_dir_all failed: {e}"))?;
    }
    let json =
        serde_json::to_string_pretty(journal).map_err(|e| format!("journal serialize failed: {e}"))?;
    let seq = JOURNAL_TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp = path.with_extension(format!("json.tmp.{}.{seq}", std::process::id()));

    {
        let mut f = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp)
            .map_err(|e| format!("open journal tmp failed: {e}"))?;
        f.write_all(json.as_bytes())
            .map_err(|e| format!("write journal tmp failed: {e}"))?;
        f.sync_all()
            .map_err(|e| format!("sync journal tmp failed: {e}"))?;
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
    for delay_ms in [0u64, 20, 60] {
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
        last_err = format!("MoveFileExW journal failed (Win32 {})", unsafe {
            GetLastError().0
        });
    }
    let _ = fs::remove_file(&tmp);
    Err(last_err)
}

/// Single-owner crash-safe HidHide session controller.
pub struct HidHideManager {
    journal_path: PathBuf,
    shutting_down: bool,
    maintenance_hold: bool,
    owner_lock: Option<OwnedHandle>,
    owner_lock_path: PathBuf,
    session_cloaked: Vec<String>,
    prior_active_state: bool,
    prior_inverse_state: bool,
    recovery_pending: bool,
    cached_status: HidHideStatus,
}

impl HidHideManager {
    pub fn new() -> Self {
        Self::with_journal_path(default_hidhide_journal_path())
    }

    pub fn with_journal_path(journal_path: PathBuf) -> Self {
        let owner_lock_path = lock_path_for_journal(&journal_path);
        Self {
            journal_path,
            shutting_down: false,
            maintenance_hold: false,
            owner_lock: None,
            owner_lock_path,
            session_cloaked: Vec::new(),
            prior_active_state: false,
            prior_inverse_state: false,
            recovery_pending: false,
            cached_status: HidHideStatus::default(),
        }
    }

    pub fn cached_status(&self) -> &HidHideStatus {
        &self.cached_status
    }

    pub fn recovery_pending(&self) -> bool {
        self.recovery_pending
    }

    pub fn refresh_status(&mut self) -> HidHideStatus {
        let st = query_status();
        self.cached_status = st.clone();
        st
    }

    /// Startup self-visibility guard: if HidHide is already installed and `ACTIVE == true` (e.g.
    /// left active by HidHide Configuration Client or another mapper) but PulsePad Studio is not
    /// currently visible to HID devices, register PulsePad's visibility on a single handle BEFORE
    /// the first HID enumeration scan so physical controllers are not hidden from PulsePad itself.
    pub fn ensure_startup_visibility(&mut self) -> HidHideStatus {
        let self_nt = current_exe_nt_path().unwrap_or_default();
        let st = match open_hidhide_with_retry() {
            Ok(h) => {
                let mut cur = query_status_on_handle(h.0, self_nt.clone());
                if cur.active && !cur.self_whitelisted && !self_nt.is_empty()
                    && ensure_self_visible_on_handle(h.0, &self_nt).is_ok()
                {
                    cur = query_status_on_handle(h.0, self_nt);
                }
                cur
            }
            Err(HidHideOpenError::NotInstalled) => HidHideStatus {
                installed: false,
                self_nt_path: self_nt,
                ..Default::default()
            },
            Err(HidHideOpenError::Busy(msg)) => HidHideStatus {
                installed: true,
                busy: true,
                self_nt_path: self_nt,
                last_error: Some(msg),
                ..Default::default()
            },
            Err(HidHideOpenError::Failed(msg)) => HidHideStatus {
                installed: false,
                self_nt_path: self_nt,
                last_error: Some(msg),
                ..Default::default()
            },
        };
        self.cached_status = st.clone();
        st
    }

    /// Check on startup for a stale crash journal left behind by a crashed/killed PulsePad process.
    /// Uncloaks ONLY PulsePad's previously cloaked instances and restores `ACTIVE`/`WL_INVERSE`
    /// only when safe (never disturbing unrelated user-cloaked devices).
    pub fn recover_stale_session(&mut self) -> bool {
        let Ok(text) = fs::read_to_string(&self.journal_path) else {
            return false;
        };
        let Ok(journal) = serde_json::from_str::<HidHideSessionJournal>(&text) else {
            let _ = fs::remove_file(&self.journal_path);
            return false;
        };
        let owner_state = if !journal.owner_lock_path.is_empty() {
            probe_owner_lockfile(Path::new(&journal.owner_lock_path))
        } else {
            probe_owner_mutex(&journal.owner_mutex_name)
        };
        if owner_state == OwnerMutexState::LiveOwner {
            return false;
        }

        let mut recovered_any = false;
        let mut can_remove_journal = false;
        let self_nt = current_exe_nt_path().unwrap_or_default();

        let next_status = match open_hidhide_with_retry() {
            Ok(h) => {
                if let Ok(mut blacklist) = ioctl_get_multi_sz(h.0, IOCTL_GET_BLACKLIST) {
                    let before = blacklist.len();
                    blacklist.retain(|id| {
                        !journal
                            .cloaked_instances
                            .iter()
                            .any(|s| s.eq_ignore_ascii_case(id))
                    });
                    let mut set_ok = true;
                    if blacklist.len() != before {
                        set_ok = ioctl_set_multi_sz(h.0, IOCTL_SET_BLACKLIST, &blacklist).is_ok();
                        if set_ok {
                            recovered_any = true;
                        }
                    }
                    if set_ok && !journal.prior_active_state && blacklist.is_empty()
                        && ioctl_set_bool(h.0, IOCTL_SET_ACTIVE, false).is_ok()
                    {
                        recovered_any = true;
                    }
                    can_remove_journal = set_ok;
                }
                query_status_on_handle(h.0, self_nt)
            }
            Err(HidHideOpenError::NotInstalled) => {
                // Driver is no longer installed on this machine; stale journal can be removed safely.
                can_remove_journal = true;
                HidHideStatus {
                    installed: false,
                    self_nt_path: self_nt,
                    ..Default::default()
                }
            }
            Err(HidHideOpenError::Busy(msg)) => {
                // Another tool temporarily holds the exclusive HidHide handle — keep journal to retry later.
                can_remove_journal = false;
                HidHideStatus {
                    installed: true,
                    busy: true,
                    self_nt_path: self_nt,
                    last_error: Some(msg),
                    ..Default::default()
                }
            }
            Err(HidHideOpenError::Failed(msg)) => {
                // Transient open/access failure — keep journal on disk so next startup retries recovery.
                can_remove_journal = false;
                HidHideStatus {
                    installed: false,
                    self_nt_path: self_nt,
                    last_error: Some(msg),
                    ..Default::default()
                }
            }
        };
        if can_remove_journal {
            let _ = fs::remove_file(&self.journal_path);
            if !journal.owner_lock_path.is_empty() {
                let _ = fs::remove_file(&journal.owner_lock_path);
            }
        }
        self.recovery_pending = recovered_any;
        self.cached_status = next_status;
        recovered_any
    }

    pub fn whitelist_self(&mut self) -> Result<HidHideStatus, String> {
        let st = whitelist_current_exe()?;
        self.cached_status = st.clone();
        Ok(st)
    }

    pub fn set_maintenance_hold(&mut self, active: bool) {
        self.maintenance_hold = active;
    }

    pub fn is_maintenance_hold(&self) -> bool {
        self.maintenance_hold
    }

    pub fn set_active(&mut self, active: bool) -> Result<HidHideStatus, String> {
        if self.shutting_down && active {
            return Err("HidHide manager is shutting down".into());
        }
        if self.maintenance_hold && active {
            return Err("HidHide driver maintenance is currently in progress".into());
        }
        let st = set_active(active)?;
        self.cached_status = st.clone();
        Ok(st)
    }

    /// Cloak or uncloak a verified physical controller instance ID using write-ahead journaling
    /// and strictly ONE exclusive `\\.\HidHide` handle per operation (zero self-deadlock).
    pub fn set_device_cloaked(
        &mut self,
        instance_id: &str,
        cloaked: bool,
    ) -> Result<HidHideStatus, String> {
        let trimmed = instance_id.trim();
        if trimmed.is_empty() {
            return Err("Empty device instance ID cannot be cloaked".into());
        }
        if self.shutting_down && cloaked {
            return Err("HidHide manager is shutting down".into());
        }
        if self.maintenance_hold && cloaked {
            return Err("HidHide driver maintenance is currently in progress".into());
        }

        if cloaked {
            // Fail closed if our executable NT path cannot be resolved — never activate HidHide
            // without first guaranteeing PulsePad itself is visible!
            let self_nt = current_exe_nt_path()?;
            let h = open_hidhide()?;

            // If an unrecovered crash journal is still pending on disk (e.g., HidHide was Busy at
            // startup), recover its stale instances on THIS SAME single handle BEFORE overwriting it!
            let mut inherited_prior_active: Option<bool> = None;
            let mut inherited_prior_inverse: Option<bool> = None;
            if self.owner_lock.is_none()
                && let Ok(text) = fs::read_to_string(&self.journal_path)
                && let Ok(stale) = serde_json::from_str::<HidHideSessionJournal>(&text)
            {
                let owner_state = if !stale.owner_lock_path.is_empty() {
                    probe_owner_lockfile(Path::new(&stale.owner_lock_path))
                } else {
                    probe_owner_mutex(&stale.owner_mutex_name)
                };
                if owner_state == OwnerMutexState::LiveOwner {
                    return Err(
                        "Another running PulsePad Studio instance currently owns the HidHide cloak session."
                            .into(),
                    );
                }
                let mut bl = ioctl_get_multi_sz(h.0, IOCTL_GET_BLACKLIST)?;
                let before = bl.len();
                bl.retain(|id| {
                    !stale
                        .cloaked_instances
                        .iter()
                        .any(|s| s.eq_ignore_ascii_case(id))
                });
                if bl.len() != before {
                    ioctl_set_multi_sz(h.0, IOCTL_SET_BLACKLIST, &bl)?;
                    self.recovery_pending = true;
                }
                if bl.is_empty() {
                    inherited_prior_active = Some(stale.prior_active_state);
                    inherited_prior_inverse = Some(stale.prior_inverse_state);
                }
            }

            let first_cloak = self.session_cloaked.is_empty();
            let already_tracked = self
                .session_cloaked
                .iter()
                .any(|id| id.eq_ignore_ascii_case(trimmed));

            let prev_active = if first_cloak {
                inherited_prior_active
                    .unwrap_or_else(|| ioctl_get_bool(h.0, IOCTL_GET_ACTIVE).unwrap_or(false))
            } else {
                self.prior_active_state
            };
            let prev_inverse = if first_cloak {
                inherited_prior_inverse
                    .unwrap_or_else(|| ioctl_get_bool(h.0, IOCTL_GET_WL_INVERSE).unwrap_or(false))
            } else {
                self.prior_inverse_state
            };

            // Step 1: Acquire process-scoped exclusive kernel lockfile BEFORE any cloak IOCTL!
            let created_owner_lock = self.owner_lock.is_none();
            if created_owner_lock {
                let lock = acquire_owner_lockfile(&self.owner_lock_path)?;
                self.owner_lock = Some(lock);
                self.prior_active_state = prev_active;
                self.prior_inverse_state = prev_inverse;
            }

            // Step 2: Persist updated write-ahead crash journal BEFORE mutating HidHide!
            let mut next_session = self.session_cloaked.clone();
            if !already_tracked {
                next_session.push(trimmed.to_string());
            }
            let journal = HidHideSessionJournal {
                schema_version: 2,
                pid: std::process::id(),
                creation_filetime_100ns: current_process_creation_time_100ns(),
                owner_mutex_name: String::new(),
                owner_lock_path: self.owner_lock_path.to_string_lossy().into_owned(),
                prior_active_state: self.prior_active_state,
                prior_inverse_state: self.prior_inverse_state,
                cloaked_instances: next_session.clone(),
            };
            if let Err(e) = atomic_write_journal(&self.journal_path, &journal) {
                if created_owner_lock {
                    self.release_owner_lock();
                }
                return Err(e);
            }

            // Step 3: Execute HidHide visibility + cloak IOCTLs on the SAME single handle `h.0`!
            let mut added_to_blacklist = false;
            let ioctl_res: Result<(), String> = (|| {
                ensure_self_visible_on_handle(h.0, &self_nt)?;
                let mut list = ioctl_get_multi_sz(h.0, IOCTL_GET_BLACKLIST)?;
                if !list.iter().any(|id| id.eq_ignore_ascii_case(trimmed)) {
                    list.push(trimmed.to_string());
                    ioctl_set_multi_sz(h.0, IOCTL_SET_BLACKLIST, &list)?;
                    added_to_blacklist = true;
                }
                if !ioctl_get_bool(h.0, IOCTL_GET_ACTIVE).unwrap_or(false) {
                    ioctl_set_bool(h.0, IOCTL_SET_ACTIVE, true)?;
                }
                Ok(())
            })();

            if let Err(e) = ioctl_res {
                // Roll back partial HidHide blacklist mutation if a later IOCTL failed!
                if added_to_blacklist
                    && let Ok(mut list) = ioctl_get_multi_sz(h.0, IOCTL_GET_BLACKLIST)
                {
                    let before = list.len();
                    list.retain(|id| !id.eq_ignore_ascii_case(trimmed));
                    if list.len() != before {
                        let _ = ioctl_set_multi_sz(h.0, IOCTL_SET_BLACKLIST, &list);
                    }
                }
                // Roll back journal if IOCTL failed!
                if self.session_cloaked.is_empty() {
                    let _ = fs::remove_file(&self.journal_path);
                    self.release_owner_lock();
                } else {
                    let rollback = HidHideSessionJournal {
                        cloaked_instances: self.session_cloaked.clone(),
                        ..journal
                    };
                    let _ = atomic_write_journal(&self.journal_path, &rollback);
                }
                return Err(e);
            }

            self.session_cloaked = next_session;
            let st = query_status_on_handle(h.0, self_nt);
            self.cached_status = st.clone();
            Ok(st)
        } else {
            let self_nt = current_exe_nt_path().unwrap_or_default();
            let h = open_hidhide()?;
            let mut list = ioctl_get_multi_sz(h.0, IOCTL_GET_BLACKLIST)?;
            let before = list.len();
            list.retain(|id| !id.eq_ignore_ascii_case(trimmed));
            if list.len() != before {
                ioctl_set_multi_sz(h.0, IOCTL_SET_BLACKLIST, &list)?;
            }

            let was_session_nonempty = !self.session_cloaked.is_empty();
            self.session_cloaked
                .retain(|id| !id.eq_ignore_ascii_case(trimmed));

            if was_session_nonempty && self.session_cloaked.is_empty() {
                if !self.prior_active_state && list.is_empty() {
                    let _ = ioctl_set_bool(h.0, IOCTL_SET_ACTIVE, false);
                }
                let _ = fs::remove_file(&self.journal_path);
                self.release_owner_lock();
            } else if !self.session_cloaked.is_empty() {
                let journal = HidHideSessionJournal {
                    schema_version: 2,
                    pid: std::process::id(),
                    creation_filetime_100ns: current_process_creation_time_100ns(),
                    owner_mutex_name: String::new(),
                    owner_lock_path: self.owner_lock_path.to_string_lossy().into_owned(),
                    prior_active_state: self.prior_active_state,
                    prior_inverse_state: self.prior_inverse_state,
                    cloaked_instances: self.session_cloaked.clone(),
                };
                let _ = atomic_write_journal(&self.journal_path, &journal);
            }

            let st = query_status_on_handle(h.0, self_nt);
            self.cached_status = st.clone();
            Ok(st)
        }
    }

    /// Non-latching session uncloak used before HidHide maintenance, upgrades, uninstalls, or
    /// app-update handoffs while the process remains alive. Unlike `shutdown_uncloak_all()`,
    /// this does NOT latch `self.shutting_down = true` and refreshes `cached_status`.
    pub fn uncloak_session_all(&mut self) -> HidHideStatus {
        if self.session_cloaked.is_empty() {
            if self.owner_lock.is_some() {
                let _ = fs::remove_file(&self.journal_path);
                self.release_owner_lock();
            }
            return self.refresh_status();
        }

        let self_nt = current_exe_nt_path().unwrap_or_default();
        let mut can_remove_journal = false;
        let next_status = match open_hidhide_with_retry() {
            Ok(h) => {
                let mut ioctl_err: Option<String> = None;
                match ioctl_get_multi_sz(h.0, IOCTL_GET_BLACKLIST) {
                    Ok(mut list) => {
                        let before = list.len();
                        list.retain(|id| {
                            !self
                                .session_cloaked
                                .iter()
                                .any(|s| s.eq_ignore_ascii_case(id))
                        });
                        let mut set_ok = true;
                        if list.len() != before
                            && let Err(e) = ioctl_set_multi_sz(h.0, IOCTL_SET_BLACKLIST, &list)
                        {
                            set_ok = false;
                            ioctl_err = Some(e);
                        }
                        if set_ok && !self.prior_active_state && list.is_empty() {
                            let _ = ioctl_set_bool(h.0, IOCTL_SET_ACTIVE, false);
                        }
                        can_remove_journal = set_ok;
                    }
                    Err(e) => {
                        ioctl_err = Some(e);
                    }
                }
                let mut st = query_status_on_handle(h.0, self_nt);
                if st.last_error.is_none() && ioctl_err.is_some() {
                    st.last_error = ioctl_err;
                }
                st
            }
            Err(HidHideOpenError::NotInstalled) => {
                can_remove_journal = true;
                HidHideStatus {
                    installed: false,
                    self_nt_path: self_nt,
                    ..Default::default()
                }
            }
            Err(HidHideOpenError::Busy(msg)) => {
                // Keep journal & session_cloaked intact so retry/recovery can still uncloak cleanly.
                can_remove_journal = false;
                HidHideStatus {
                    installed: true,
                    busy: true,
                    self_nt_path: self_nt,
                    last_error: Some(msg),
                    ..Default::default()
                }
            }
            Err(HidHideOpenError::Failed(msg)) => {
                can_remove_journal = false;
                HidHideStatus {
                    installed: false,
                    self_nt_path: self_nt,
                    last_error: Some(msg),
                    ..Default::default()
                }
            }
        };

        if can_remove_journal {
            self.session_cloaked.clear();
            let _ = fs::remove_file(&self.journal_path);
            self.release_owner_lock();
        }
        self.cached_status = next_status.clone();
        next_status
    }

    /// Latch shutdown mode and unconditionally uncloak every device cloaked during this session.
    /// Never removes an unowned journal file (preserving peer or transiently unrecovered stale journals).
    pub fn shutdown_uncloak_all(&mut self) {
        self.shutting_down = true;
        let _ = self.uncloak_session_all();
        // On final process shutdown, clear in-memory list and release the owner lockfile even if
        // HidHide was transiently Busy (leaving the crash journal on disk for next startup recovery).
        self.session_cloaked.clear();
        self.release_owner_lock();
    }

    fn release_owner_lock(&mut self) {
        if self.owner_lock.take().is_some() {
            let _ = fs::remove_file(&self.owner_lock_path);
        }
    }
}

impl Default for HidHideManager {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for HidHideManager {
    fn drop(&mut self) {
        self.shutdown_uncloak_all();
    }
}

enum HidHideOpenError {
    NotInstalled,
    Busy(String),
    Failed(String),
}

fn open_hidhide_classified() -> Result<OwnedHandle, HidHideOpenError> {
    let h = unsafe {
        CreateFileW(
            w!(r"\\.\HidHide"),
            (GENERIC_READ | GENERIC_WRITE).0,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            None,
            OPEN_EXISTING,
            FILE_ATTRIBUTE_NORMAL,
            None,
        )
    };
    match h {
        Ok(handle) if handle != INVALID_HANDLE_VALUE => Ok(OwnedHandle(handle)),
        Ok(_) => Err(HidHideOpenError::Failed(
            "HidHide returned INVALID_HANDLE_VALUE".into(),
        )),
        Err(e) => {
            let err = unsafe { GetLastError() };
            if err == ERROR_FILE_NOT_FOUND || err == ERROR_PATH_NOT_FOUND {
                Err(HidHideOpenError::NotInstalled)
            } else if err == ERROR_ACCESS_DENIED || err == ERROR_SHARING_VIOLATION {
                Err(HidHideOpenError::Busy(
                    "HidHide control handle is currently held by another app (close HidHide Configuration Client or DS4Windows and click Refresh).".into(),
                ))
            } else {
                Err(HidHideOpenError::Failed(format!(
                    "HidHide driver open failed: {e}"
                )))
            }
        }
    }
}

/// Open `\\.\HidHide` with bounded transient backoff on `Busy` (`0, 25, 60, 120 ms`),
/// because Nefarius `HidHide.sys` enforces `WdfDeviceInitSetExclusive(TRUE)` (1 handle system-wide).
fn open_hidhide_with_retry() -> Result<OwnedHandle, HidHideOpenError> {
    let mut last_busy = None;
    for delay_ms in [0u64, 25, 60, 120] {
        if delay_ms > 0 {
            std::thread::sleep(Duration::from_millis(delay_ms));
        }
        match open_hidhide_classified() {
            Ok(h) => return Ok(h),
            Err(HidHideOpenError::Busy(msg)) => last_busy = Some(msg),
            Err(other) => return Err(other),
        }
    }
    Err(HidHideOpenError::Busy(last_busy.unwrap_or_else(|| {
        "HidHide control handle is busy".into()
    })))
}

fn open_hidhide() -> Result<OwnedHandle, String> {
    open_hidhide_with_retry().map_err(|e| match e {
        HidHideOpenError::NotInstalled => "HidHide driver not installed".into(),
        HidHideOpenError::Busy(msg) => msg,
        HidHideOpenError::Failed(msg) => msg,
    })
}

/// Resolve the current executable's true kernel NT device path (`\Device\HarddiskVolumeX\...`)
/// via `GetFinalPathNameByHandleW(..., VOLUME_NAME_NT)` (safe on `SUBST` drives & junctions),
/// falling back to `QueryDosDeviceW` if needed.
pub fn current_exe_nt_path() -> Result<String, String> {
    let exe = std::env::current_exe().map_err(|e| format!("current_exe failed: {e}"))?;
    let wide: Vec<u16> = exe
        .to_string_lossy()
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    if let Ok(h) = unsafe {
        CreateFileW(
            PCWSTR(wide.as_ptr()),
            0,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            None,
            OPEN_EXISTING,
            FILE_ATTRIBUTE_NORMAL,
            None,
        )
    } && !h.is_invalid()
    {
        let guard = OwnedHandle(h);
        let mut buf = vec![0u16; 512];
        let len = unsafe { GetFinalPathNameByHandleW(guard.0, &mut buf, VOLUME_NAME_NT) };
        if len > 0 {
            if (len as usize) >= buf.len() {
                buf.resize(len as usize + 1, 0);
                let len2 = unsafe { GetFinalPathNameByHandleW(guard.0, &mut buf, VOLUME_NAME_NT) };
                if len2 > 0 && (len2 as usize) < buf.len() {
                    return Ok(String::from_utf16_lossy(&buf[..len2 as usize]));
                }
            } else {
                return Ok(String::from_utf16_lossy(&buf[..len as usize]));
            }
        }
    }
    dos_path_to_nt_path(&exe.to_string_lossy())
}

pub fn dos_path_to_nt_path(dos_path: &str) -> Result<String, String> {
    let cleaned = dos_path.strip_prefix(r"\\?\").unwrap_or(dos_path);
    let bytes = cleaned.as_bytes();
    if bytes.len() < 3 || bytes[1] != b':' {
        return Err(format!("Expected drive-qualified path, got: {cleaned}"));
    }
    let Some(first_ch) = cleaned.chars().next() else {
        return Err(format!("Expected drive-qualified path, got: {cleaned}"));
    };
    let drive = format!("{first_ch}:");
    let wide_drive: Vec<u16> = drive.encode_utf16().chain(std::iter::once(0)).collect();
    let mut target = vec![0u16; 512];
    let len = unsafe { QueryDosDeviceW(PCWSTR(wide_drive.as_ptr()), Some(&mut target)) };
    if len == 0 {
        return Err(format!("QueryDosDeviceW failed for {drive}"));
    }
    let nul = target.iter().position(|&c| c == 0).unwrap_or(len as usize);
    let nt_volume = String::from_utf16_lossy(&target[..nul]);
    Ok(format!("{nt_volume}{}", &cleaned[2..]))
}

fn query_status_on_handle(handle: HANDLE, self_nt_path: String) -> HidHideStatus {
    let mut last_error: Option<String> = None;
    let active = match ioctl_get_bool(handle, IOCTL_GET_ACTIVE) {
        Ok(v) => v,
        Err(e) => {
            last_error = Some(e);
            false
        }
    };
    let inverse = ioctl_get_bool(handle, IOCTL_GET_WL_INVERSE).unwrap_or(false);
    let whitelist = ioctl_get_multi_sz(handle, IOCTL_GET_WHITELIST).unwrap_or_default();
    let blacklist = match ioctl_get_multi_sz(handle, IOCTL_GET_BLACKLIST) {
        Ok(v) => v,
        Err(e) => {
            if last_error.is_none() {
                last_error = Some(e);
            }
            Vec::new()
        }
    };

    let in_list = !self_nt_path.is_empty()
        && whitelist
            .iter()
            .any(|p| p.eq_ignore_ascii_case(&self_nt_path));
    // Under normal allow-list mode (inverse == false), PulsePad must be IN the list.
    // Under inverse block-list mode (inverse == true), PulsePad must NOT be in the list.
    let self_whitelisted = if inverse { !in_list } else { in_list };

    HidHideStatus {
        installed: true,
        busy: false,
        active,
        inverse_whitelist: inverse,
        self_whitelisted,
        self_nt_path,
        cloaked_devices: blacklist,
        last_error,
    }
}

/// Ensure PulsePad Studio can see cloaked HID devices on an already-open `\\.\HidHide` handle
/// WITHOUT silently flipping the user's `WL_INVERSE` preference.
fn ensure_self_visible_on_handle(handle: HANDLE, self_nt: &str) -> Result<(), String> {
    let inverse = ioctl_get_bool(handle, IOCTL_GET_WL_INVERSE).unwrap_or(false);
    let mut list = ioctl_get_multi_sz(handle, IOCTL_GET_WHITELIST)?;
    if inverse {
        // Inverse mode = listed apps are BLOCKED; remove PulsePad if present so it remains visible.
        let before = list.len();
        list.retain(|p| !p.eq_ignore_ascii_case(self_nt));
        if list.len() != before {
            ioctl_set_multi_sz(handle, IOCTL_SET_WHITELIST, &list)?;
        }
    } else if !list.iter().any(|p| p.eq_ignore_ascii_case(self_nt)) {
        // Normal allow-list mode = listed apps are ALLOWED; add PulsePad.
        list.push(self_nt.to_string());
        ioctl_set_multi_sz(handle, IOCTL_SET_WHITELIST, &list)?;
    }
    Ok(())
}

/// Query full HidHide installation, busy state, active flag, whitelist, and cloaked device list.
pub fn query_status() -> HidHideStatus {
    let self_nt_path = current_exe_nt_path().unwrap_or_default();
    match open_hidhide_with_retry() {
        Ok(h) => query_status_on_handle(h.0, self_nt_path),
        Err(HidHideOpenError::NotInstalled) => HidHideStatus {
            installed: false,
            busy: false,
            self_nt_path,
            ..Default::default()
        },
        Err(HidHideOpenError::Busy(msg)) => HidHideStatus {
            installed: true,
            busy: true,
            self_nt_path,
            last_error: Some(msg),
            ..Default::default()
        },
        Err(HidHideOpenError::Failed(msg)) => HidHideStatus {
            installed: false,
            busy: false,
            self_nt_path,
            last_error: Some(msg),
            ..Default::default()
        },
    }
}

/// Ensure PulsePad Studio's current executable can see cloaked physical HID nodes,
/// strictly using ONE exclusive `\\.\HidHide` handle and preserving user `WL_INVERSE`.
pub fn whitelist_current_exe() -> Result<HidHideStatus, String> {
    let self_nt = current_exe_nt_path()?;
    let h = open_hidhide()?;
    ensure_self_visible_on_handle(h.0, &self_nt)?;
    Ok(query_status_on_handle(h.0, self_nt))
}

/// Toggle HidHide global cloaking active flag on a SINGLE handle (ensuring PulsePad visibility first when enabling).
pub fn set_active(active: bool) -> Result<HidHideStatus, String> {
    let self_nt = current_exe_nt_path()?;
    let h = open_hidhide()?;
    if active {
        ensure_self_visible_on_handle(h.0, &self_nt)?;
    }
    ioctl_set_bool(h.0, IOCTL_SET_ACTIVE, active)?;
    Ok(query_status_on_handle(h.0, self_nt))
}

/// Returns true if the given device instance ID is currently in HidHide's cloaked list while HidHide is active.
pub fn is_device_cloaked(status: &HidHideStatus, instance_id: &str) -> bool {
    status.installed
        && status.active
        && !instance_id.is_empty()
        && status
            .cloaked_devices
            .iter()
            .any(|id| id.eq_ignore_ascii_case(instance_id))
}

fn ioctl_get_bool(handle: HANDLE, code: u32) -> Result<bool, String> {
    let mut val = 0u8;
    let mut returned = 0u32;
    unsafe {
        DeviceIoControl(
            handle,
            code,
            None,
            0,
            Some(&mut val as *mut u8 as *mut c_void),
            1,
            Some(&mut returned),
            None,
        )
    }
    .map_err(|e| format!("HidHide IOCTL 0x{code:08X} failed: {e}"))?;
    Ok(val != 0)
}

fn ioctl_set_bool(handle: HANDLE, code: u32, enabled: bool) -> Result<(), String> {
    let val = u8::from(enabled);
    let mut returned = 0u32;
    unsafe {
        DeviceIoControl(
            handle,
            code,
            Some(&val as *const u8 as *const c_void),
            1,
            None,
            0,
            Some(&mut returned),
            None,
        )
    }
    .map_err(|e| format!("HidHide IOCTL 0x{code:08X} failed: {e}"))?;
    Ok(())
}

/// Read a UTF-16 MULTI_SZ list from HidHide with up to 3x resize retries on concurrent list growth.
fn ioctl_get_multi_sz(handle: HANDLE, code: u32) -> Result<Vec<String>, String> {
    for _attempt in 0..3 {
        let mut req_bytes = 0u32;
        if let Err(e) = unsafe {
            DeviceIoControl(
                handle,
                code,
                None,
                0,
                None,
                0,
                Some(&mut req_bytes),
                None,
            )
        } {
            let win_err = unsafe { GetLastError() };
            if win_err != ERROR_INSUFFICIENT_BUFFER && win_err != ERROR_MORE_DATA {
                return Err(format!("HidHide size query IOCTL 0x{code:08X} failed: {e}"));
            }
        }
        if req_bytes < 4 {
            return Ok(Vec::new());
        }
        let words = (req_bytes as usize).div_ceil(2) + 16;
        let mut buf = vec![0u16; words];
        let mut returned = 0u32;
        match unsafe {
            DeviceIoControl(
                handle,
                code,
                None,
                0,
                Some(buf.as_mut_ptr() as *mut c_void),
                (buf.len() * 2) as u32,
                Some(&mut returned),
                None,
            )
        } {
            Ok(()) => {
                let used_words = ((returned as usize) / 2).min(buf.len());
                return Ok(parse_multi_sz(&buf[..used_words]));
            }
            Err(e) => {
                let err = unsafe { GetLastError() };
                if err == ERROR_INSUFFICIENT_BUFFER || err == ERROR_MORE_DATA {
                    continue;
                }
                return Err(format!("HidHide multi-sz read 0x{code:08X} failed: {e}"));
            }
        }
    }
    Err(format!(
        "HidHide multi-sz read 0x{code:08X} exceeded 3 resize retries"
    ))
}

fn ioctl_set_multi_sz(handle: HANDLE, code: u32, items: &[String]) -> Result<(), String> {
    let encoded = encode_multi_sz(items);
    let mut returned = 0u32;
    unsafe {
        DeviceIoControl(
            handle,
            code,
            Some(encoded.as_ptr() as *const c_void),
            (encoded.len() * 2) as u32,
            None,
            0,
            Some(&mut returned),
            None,
        )
    }
    .map_err(|e| format!("HidHide multi-sz write 0x{code:08X} failed: {e}"))?;
    Ok(())
}

fn parse_multi_sz(words: &[u16]) -> Vec<String> {
    let mut out = Vec::new();
    let mut start = 0usize;
    while start < words.len() {
        let rel_end = words[start..]
            .iter()
            .position(|&c| c == 0)
            .unwrap_or(words.len() - start);
        if rel_end == 0 {
            break;
        }
        out.push(String::from_utf16_lossy(&words[start..start + rel_end]));
        start += rel_end + 1;
    }
    out
}

fn encode_multi_sz(items: &[String]) -> Vec<u16> {
    let mut out = Vec::new();
    for item in items {
        if item.is_empty() {
            continue;
        }
        out.extend(item.encode_utf16());
        out.push(0);
    }
    if out.is_empty() {
        out.push(0);
    }
    out.push(0);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn multi_sz_roundtrips_cleanly() {
        let src = vec![
            r"\Device\HarddiskVolume3\Apps\pulsepad_studio.exe".to_string(),
            r"HID\{00001124-0000-1000-8000-00805F9B34FB}\0001".to_string(),
        ];
        let enc = encode_multi_sz(&src);
        assert_eq!(enc[enc.len() - 2], 0);
        assert_eq!(enc[enc.len() - 1], 0);
        assert_eq!(parse_multi_sz(&enc), src);
    }

    #[test]
    fn empty_multi_sz_encodes_double_nul() {
        let enc = encode_multi_sz(&[]);
        assert_eq!(enc, vec![0, 0]);
        assert!(parse_multi_sz(&enc).is_empty());
    }

    #[test]
    fn owner_lockfile_is_process_scoped_and_detects_live_vs_dead() {
        let path = std::env::temp_dir().join(format!(
            "pulsepad_hh_lockfile_test_{}.lock",
            std::process::id()
        ));
        let _ = fs::remove_file(&path);
        assert_eq!(
            probe_owner_lockfile(&path),
            OwnerMutexState::DeadOrAbandoned
        );

        // Acquire on worker thread A, transfer handle to main thread B (proving ZERO thread affinity!)
        let path_clone = path.clone();
        let lock = std::thread::spawn(move || acquire_owner_lockfile(&path_clone).unwrap())
            .join()
            .unwrap();
        assert_eq!(probe_owner_lockfile(&path), OwnerMutexState::LiveOwner);

        // Drop on main thread B releases the exclusive kernel lock cleanly
        drop(lock);
        assert_eq!(
            probe_owner_lockfile(&path),
            OwnerMutexState::DeadOrAbandoned
        );
        let _ = fs::remove_file(&path);
    }

    #[test]
    fn owner_mutex_probe_detects_live_vs_abandoned_and_missing() {
        use windows::Win32::System::Threading::CreateMutexW;
        let missing_name = format!(
            "Local\\PulsePad_MissingTest_{}",
            std::process::id()
        );
        assert_eq!(
            probe_owner_mutex(&missing_name),
            OwnerMutexState::DeadOrAbandoned
        );

        // Live mutex held by another thread must report LiveOwner (WAIT_TIMEOUT)
        let live_name = format!("Local\\PulsePad_LiveTest_{}", std::process::id());
        let wide: Vec<u16> = live_name.encode_utf16().chain(std::iter::once(0)).collect();
        let (tx, rx) = crossbeam_channel::bounded::<()>(1);
        let (done_tx, done_rx) = crossbeam_channel::bounded::<()>(1);
        let t = std::thread::spawn(move || {
            let h = unsafe { CreateMutexW(None, true, PCWSTR(wide.as_ptr())) }.unwrap();
            let _ = tx.send(());
            let _ = done_rx.recv();
            let _ = unsafe { ReleaseMutex(h) };
            let _ = unsafe { CloseHandle(h) };
        });
        rx.recv().unwrap();
        assert_eq!(probe_owner_mutex(&live_name), OwnerMutexState::LiveOwner);
        let _ = done_tx.send(());
        t.join().unwrap();
        // Once released & closed, probe reports DeadOrAbandoned
        assert_eq!(
            probe_owner_mutex(&live_name),
            OwnerMutexState::DeadOrAbandoned
        );

        // Abandoned mutex (owning thread exits without ReleaseMutex!) MUST report DeadOrAbandoned!
        let aband_name = format!("Local\\PulsePad_AbandTest_{}", std::process::id());
        let aband_w: Vec<u16> = aband_name
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
        // Hold one extra handle on main thread so the kernel object stays alive as abandoned
        let holder = unsafe { CreateMutexW(None, false, PCWSTR(aband_w.as_ptr())) }.unwrap();
        let holder_guard = OwnedHandle(holder);
        let aband_w2 = aband_w.clone();
        std::thread::spawn(move || {
            let h2 = unsafe {
                OpenMutexW(
                    SYNCHRONIZATION_ACCESS_RIGHTS(SYNCHRONIZE.0),
                    false,
                    PCWSTR(aband_w2.as_ptr()),
                )
            }
            .unwrap();
            let _ = unsafe { WaitForSingleObject(h2, 1000) };
            // Deliberately exit thread WITHOUT calling ReleaseMutex!
            let _ = unsafe { CloseHandle(h2) };
        })
        .join()
        .unwrap();
        assert_eq!(
            probe_owner_mutex(&aband_name),
            OwnerMutexState::DeadOrAbandoned
        );
        drop(holder_guard);
    }

    #[test]
    fn current_exe_nt_path_resolves_device_volume_prefix() {
        let nt = current_exe_nt_path().expect("NT path must resolve");
        assert!(nt.starts_with(r"\Device\"), "Expected NT path, got: {nt}");
    }

    #[test]
    fn shutdown_does_not_delete_unowned_journal_file() {
        let path = std::env::temp_dir().join(format!(
            "pulsepad_unowned_hh_journal_{}.json",
            std::process::id()
        ));
        fs::write(&path, r#"{"schema_version":1}"#).unwrap();
        let mut mgr = HidHideManager::with_journal_path(path.clone());
        mgr.shutdown_uncloak_all();
        assert!(
            path.exists(),
            "shutdown without owner_mutex must preserve unowned/stale journal"
        );
        let _ = fs::remove_file(&path);
    }
}
