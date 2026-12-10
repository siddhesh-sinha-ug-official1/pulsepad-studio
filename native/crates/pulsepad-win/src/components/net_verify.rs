//! Win32 HTTPS, CNG SHA-256, Authenticode & ZIP Security Verification Layer (`components/net_verify.rs`).
//!
//! Security invariants:
//! - Strictly HTTPS-only (`TLS 1.2+`, `TLS 1.2 | TLS 1.3` with Win10 fallback to `TLS 1.2`).
//! - Manual redirect loop (`WINHTTP_OPTION_REDIRECT_POLICY_NEVER`, max 5 hops) validating scheme,
//!   host allowlist (exact match), no userinfo (`@`), port `443` only, and preserving `?query`.
//! - Cookies disabled (`WINHTTP_DISABLE_COOKIES`); explicit DNS/connect/send/receive timeouts.
//! - Immediate cancellation via active `HINTERNET` close (unblocking `WinHttp*` in `< 50 ms`).
//! - Single-pass streaming download + CNG `BCrypt` SHA-256 (`pbHashObject = None`) to a `CREATE_NEW`
//!   file inside a verified non-reparse directory, followed by a `FILE_SHARE_READ`-only locked handle
//!   held across `WinVerifyTrust` + exact verified leaf-cert CN extraction + `ShellExecuteExW`.
//! - Pure-Rust ZIP Central-Directory validator (rejects zip-slip, symlinks, ADS, zip bombs) before
//!   invoking `%SystemRoot%\System32\tar.exe` resolved via `GetSystemDirectoryW`.

use parking_lot::Mutex;
use std::ffi::c_void;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom, Write};
use std::os::windows::ffi::OsStrExt;
use std::os::windows::io::{FromRawHandle, RawHandle};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use windows::Win32::Foundation::{
    CloseHandle, ERROR_CANCELLED, GetLastError, HANDLE, HWND, INVALID_HANDLE_VALUE, MAX_PATH,
    WAIT_OBJECT_0,
};
use windows::Win32::Networking::WinHttp::{
    WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, WINHTTP_ADDREQ_FLAG_ADD, WINHTTP_ADDREQ_FLAG_REPLACE,
    WINHTTP_DISABLE_COOKIES, WINHTTP_FLAG_SECURE, WINHTTP_FLAG_SECURE_PROTOCOL_TLS1_2,
    WINHTTP_FLAG_SECURE_PROTOCOL_TLS1_3, WINHTTP_OPTION_DISABLE_FEATURE,
    WINHTTP_OPTION_REDIRECT_POLICY, WINHTTP_OPTION_REDIRECT_POLICY_NEVER,
    WINHTTP_OPTION_SECURE_PROTOCOLS, WINHTTP_QUERY_CONTENT_LENGTH, WINHTTP_QUERY_CUSTOM,
    WINHTTP_QUERY_FLAG_NUMBER, WINHTTP_QUERY_LOCATION, WINHTTP_QUERY_STATUS_CODE,
    WinHttpAddRequestHeaders, WinHttpCloseHandle, WinHttpConnect, WinHttpOpen, WinHttpOpenRequest,
    WinHttpQueryDataAvailable, WinHttpQueryHeaders, WinHttpReadData, WinHttpReceiveResponse,
    WinHttpSendRequest, WinHttpSetOption, WinHttpSetTimeouts,
};
use windows::Win32::Security::Cryptography::{
    BCRYPT_ALG_HANDLE, BCRYPT_HASH_HANDLE, BCRYPT_OPEN_ALGORITHM_PROVIDER_FLAGS,
    BCRYPT_SHA256_ALGORITHM, BCryptCloseAlgorithmProvider, BCryptCreateHash, BCryptDestroyHash,
    BCryptFinishHash, BCryptHashData, BCryptOpenAlgorithmProvider, CERT_NAME_ATTR_TYPE,
    CertGetNameStringW, szOID_COMMON_NAME,
};
use windows::Win32::Security::WinTrust::{
    WINTRUST_ACTION_GENERIC_VERIFY_V2, WINTRUST_DATA, WINTRUST_DATA_0,
    WINTRUST_DATA_PROVIDER_FLAGS, WINTRUST_FILE_INFO, WTD_CACHE_ONLY_URL_RETRIEVAL,
    WTD_CHOICE_FILE, WTD_REVOCATION_CHECK_CHAIN_EXCLUDE_ROOT, WTD_REVOKE_NONE,
    WTD_REVOKE_WHOLECHAIN, WTD_STATEACTION_CLOSE, WTD_STATEACTION_VERIFY, WTD_UI_NONE,
    WTHelperGetProvCertFromChain, WTHelperGetProvSignerFromChain, WTHelperProvDataFromStateData,
    WinVerifyTrust,
};
use windows::Win32::Storage::FileSystem::{
    CREATE_NEW, CreateFileW, FILE_ATTRIBUTE_NORMAL, FILE_ATTRIBUTE_REPARSE_POINT,
    FILE_FLAG_SEQUENTIAL_SCAN, FILE_GENERIC_READ, FILE_GENERIC_WRITE, FILE_SHARE_READ,
    GetFileAttributesW, INVALID_FILE_ATTRIBUTES, OPEN_EXISTING,
};
use windows::Win32::System::Com::{
    COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoInitializeEx, CoUninitialize,
};
use windows::Win32::System::SystemInformation::GetSystemDirectoryW;
use windows::Win32::System::Threading::{GetExitCodeProcess, WaitForSingleObject};
use windows::Win32::UI::Shell::{
    SEE_MASK_FLAG_NO_UI, SEE_MASK_NOASYNC, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW,
    ShellExecuteExW,
};
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
use windows::core::{PCWSTR, PWSTR};

/// Exact, closed HTTPS host allowlist for all user-triggered update/component traffic.
pub const ALLOWED_HTTPS_HOSTS: &[&str] = &[
    "api.github.com",
    "github.com",
    "release-assets.githubusercontent.com",
    "objects.githubusercontent.com",
    "aka.ms",
    "download.visualstudio.microsoft.com",
];

const MAX_REDIRECT_HOPS: usize = 5;
const MAX_ZIP_ENTRIES: usize = 2048;
const MAX_ZIP_UNCOMPRESSED_BYTES: u64 = 256 * 1024 * 1024;
const CERT_E_REVOCATION_FAILURE_CODE: i32 = 0x800B_010Eu32 as i32;
const CRYPT_E_REVOCATION_OFFLINE_CODE: i32 = 0x8009_2013u32 as i32;

pub fn to_wide_null(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

pub fn path_to_wide_null(p: &Path) -> Vec<u16> {
    p.as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect()
}

/// Resolve `%SystemRoot%\System32` reliably via `GetSystemDirectoryW` (works on non-`C:` installs).
pub fn system32_dir() -> PathBuf {
    let mut buf = vec![0u16; MAX_PATH as usize + 64];
    let len = unsafe { GetSystemDirectoryW(Some(&mut buf)) } as usize;
    if len > 0 && len < buf.len() {
        PathBuf::from(String::from_utf16_lossy(&buf[..len]))
    } else {
        let root = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".to_string());
        PathBuf::from(root).join("System32")
    }
}

pub fn system32_tool(rel: &str) -> PathBuf {
    system32_dir().join(rel)
}

/// Check whether a path carries `FILE_ATTRIBUTE_REPARSE_POINT` (junction/symlink).
pub fn is_reparse_point(path: &Path) -> bool {
    let w = path_to_wide_null(path);
    let attrs = unsafe { GetFileAttributesW(PCWSTR(w.as_ptr())) };
    attrs != INVALID_FILE_ATTRIBUTES && (attrs & FILE_ATTRIBUTE_REPARSE_POINT.0) != 0
}

/// Validated HTTPS URL decomposed for WinHTTP (`host` + `object_name` preserving `?query`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParsedHttpsUrl {
    pub host: String,
    pub object_name: String,
    pub full_url: String,
}

/// Strictly parse and allowlist-validate an `https://` URL.
///
/// Rejects:
/// - non-HTTPS schemes (`http://`, `file://`, etc.)
/// - control characters, whitespace, backslashes
/// - userinfo (`@`) injection
/// - non-443 ports or IPv4/IPv6 literals
/// - any host not matching `ALLOWED_HTTPS_HOSTS` by exact ASCII case-insensitive equality
pub fn parse_and_validate_https_url(raw: &str) -> Result<ParsedHttpsUrl, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("Empty URL rejected".into());
    }
    if trimmed
        .bytes()
        .any(|b| b < 0x20 || b == 0x7F || b == b' ' || b == b'\\')
    {
        return Err("URL contains forbidden control, whitespace, or backslash character".into());
    }

    // Strip #fragment before parsing authority / object_name
    let no_frag = trimmed.split('#').next().unwrap_or(trimmed);
    let rest = if no_frag.len() >= 8 && no_frag[..8].eq_ignore_ascii_case("https://") {
        &no_frag[8..]
    } else {
        return Err("Only HTTPS URLs are allowed".into());
    };

    let (authority, object_name) = match rest.find(['/', '?']) {
        Some(idx) if rest.as_bytes()[idx] == b'/' => (&rest[..idx], rest[idx..].to_string()),
        Some(idx) => (&rest[..idx], format!("/{}", &rest[idx..])),
        None => (rest, "/".to_string()),
    };

    if authority.is_empty() {
        return Err("URL authority is empty".into());
    }
    if authority.contains('@') {
        return Err("URL userinfo (@) is forbidden".into());
    }
    if authority.contains('[') || authority.contains(']') {
        return Err("IPv6 / bracketed literals are forbidden".into());
    }

    let (host_raw, port_opt) = match authority.split_once(':') {
        Some((h, p)) => (h, Some(p)),
        None => (authority, None),
    };
    if let Some(port) = port_opt
        && port != "443"
    {
        return Err(format!("Non-standard HTTPS port ':{port}' is forbidden"));
    }

    let host = host_raw.to_ascii_lowercase();
    if host.is_empty()
        || host.starts_with('.')
        || host.ends_with('.')
        || host.contains("..")
        || host.bytes().all(|b| b.is_ascii_digit() || b == b'.')
    {
        return Err(format!("Invalid host '{host_raw}'"));
    }
    if !host
        .bytes()
        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'.')
    {
        return Err(format!("Host '{host_raw}' contains invalid characters"));
    }
    if !ALLOWED_HTTPS_HOSTS.contains(&host.as_str()) {
        return Err(format!("Host '{host}' is not in the HTTPS allowlist"));
    }

    let full_url = format!("https://{host}{object_name}");
    Ok(ParsedHttpsUrl {
        host,
        object_name,
        full_url,
    })
}

/// Resolve an HTTP `Location` header relative to `current` and validate via `parse_and_validate_https_url`.
pub fn resolve_redirect_url(
    current: &ParsedHttpsUrl,
    location: &str,
) -> Result<ParsedHttpsUrl, String> {
    let loc = location.trim();
    if loc.is_empty() {
        return Err("Empty redirect Location header".into());
    }
    if loc.contains("://") {
        return parse_and_validate_https_url(loc);
    }
    if let Some(rest) = loc.strip_prefix("//") {
        return parse_and_validate_https_url(&format!("https://{rest}"));
    }
    if loc.starts_with('/') {
        return parse_and_validate_https_url(&format!("https://{}{}", current.host, loc));
    }
    // Path-relative redirect
    let cur_path = current
        .object_name
        .split('?')
        .next()
        .unwrap_or(&current.object_name);
    let base_dir = match cur_path.rfind('/') {
        Some(idx) => &cur_path[..=idx],
        None => "/",
    };
    parse_and_validate_https_url(&format!("https://{}{}{}", current.host, base_dir, loc))
}

/// Shared cancellation handle that closes an in-flight WinHTTP request immediately.
#[derive(Default)]
pub struct ActiveHttpCancel {
    cancelled: AtomicBool,
    active_request: Mutex<Option<usize>>,
}

impl ActiveHttpCancel {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::SeqCst)
    }

    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::SeqCst);
        if let Some(raw) = self.active_request.lock().take() {
            unsafe {
                let _ = WinHttpCloseHandle(raw as *mut c_void);
            }
        }
    }

    fn register_request(&self, handle: *mut c_void) -> bool {
        let mut g = self.active_request.lock();
        if self.cancelled.load(Ordering::SeqCst) {
            return false;
        }
        *g = Some(handle as usize);
        true
    }

    /// Take ownership back for closing; returns `true` if still owned (caller must close),
    /// or `false` if `cancel()` already closed the handle.
    fn unregister_request(&self, handle: *mut c_void) -> bool {
        let mut g = self.active_request.lock();
        if *g == Some(handle as usize) {
            *g = None;
            true
        } else {
            false
        }
    }
}

struct OwnedHInternet(*mut c_void);

impl Drop for OwnedHInternet {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                let _ = WinHttpCloseHandle(self.0);
            }
            self.0 = std::ptr::null_mut();
        }
    }
}

struct RegisteredRequestGuard<'a> {
    handle: *mut c_void,
    cancel: &'a ActiveHttpCancel,
}

impl<'a> RegisteredRequestGuard<'a> {
    fn new(handle: *mut c_void, cancel: &'a ActiveHttpCancel) -> Result<Self, HttpError> {
        if !cancel.register_request(handle) {
            unsafe {
                let _ = WinHttpCloseHandle(handle);
            }
            return Err(HttpError::Cancelled);
        }
        Ok(Self { handle, cancel })
    }
}

impl Drop for RegisteredRequestGuard<'_> {
    fn drop(&mut self) {
        if !self.handle.is_null() && self.cancel.unregister_request(self.handle) {
            unsafe {
                let _ = WinHttpCloseHandle(self.handle);
            }
        }
        self.handle = std::ptr::null_mut();
    }
}

#[derive(Debug)]
pub enum HttpError {
    Cancelled,
    RateLimited { reset_epoch: Option<u64> },
    Status(u16, String),
    Other(String),
}

impl std::fmt::Display for HttpError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            HttpError::Cancelled => write!(f, "Operation cancelled"),
            HttpError::RateLimited { reset_epoch } => {
                if let Some(ts) = reset_epoch {
                    write!(f, "GitHub API rate limit reached (resets at Unix {ts})")
                } else {
                    write!(f, "GitHub API rate limit reached (HTTP 403/429)")
                }
            }
            HttpError::Status(code, msg) => write!(f, "HTTP {code}: {msg}"),
            HttpError::Other(msg) => write!(f, "{msg}"),
        }
    }
}

fn open_winhttp_session() -> Result<OwnedHInternet, HttpError> {
    let ua = to_wide_null(&format!("PulsePadStudio/{}", env!("CARGO_PKG_VERSION")));
    let session = unsafe {
        WinHttpOpen(
            PCWSTR(ua.as_ptr()),
            WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
            PCWSTR::null(),
            PCWSTR::null(),
            0,
        )
    };
    if session.is_null() {
        let err = unsafe { GetLastError().0 };
        return Err(HttpError::Other(format!("WinHttpOpen failed (Win32 {err})")));
    }
    let owned = OwnedHInternet(session);

    // Explicit DNS (10s), Connect (10s), Send (15s), Receive-per-read (30s) timeouts.
    unsafe {
        let _ = WinHttpSetTimeouts(owned.0, 10_000, 10_000, 15_000, 30_000);
    }

    // Require TLS 1.2+ (try TLS 1.2 | TLS 1.3; fall back cleanly to TLS 1.2 on older Win10 builds).
    let tls12_13 = (WINHTTP_FLAG_SECURE_PROTOCOL_TLS1_2 | WINHTTP_FLAG_SECURE_PROTOCOL_TLS1_3).to_ne_bytes();
    let ok_13 = unsafe {
        WinHttpSetOption(
            Some(owned.0),
            WINHTTP_OPTION_SECURE_PROTOCOLS,
            Some(&tls12_13),
        )
    };
    if ok_13.is_err() {
        let tls12 = WINHTTP_FLAG_SECURE_PROTOCOL_TLS1_2.to_ne_bytes();
        unsafe {
            WinHttpSetOption(
                Some(owned.0),
                WINHTTP_OPTION_SECURE_PROTOCOLS,
                Some(&tls12),
            )
            .map_err(|e| HttpError::Other(format!("Failed to enforce TLS 1.2: {e}")))?;
        }
    }

    Ok(owned)
}

fn query_header_u32(req: *mut c_void, info_level: u32) -> Option<u32> {
    let mut val: u32 = 0;
    let mut len = std::mem::size_of::<u32>() as u32;
    let ok = unsafe {
        WinHttpQueryHeaders(
            req,
            info_level | WINHTTP_QUERY_FLAG_NUMBER,
            PCWSTR::null(),
            Some((&mut val as *mut u32).cast::<c_void>()),
            &mut len,
            std::ptr::null_mut(),
        )
    };
    if ok.is_ok() { Some(val) } else { None }
}

fn query_header_string(req: *mut c_void, info_level: u32, custom_name: Option<&str>) -> Option<String> {
    let custom_w = custom_name.map(to_wide_null);
    let name_ptr = match &custom_w {
        Some(w) => PCWSTR(w.as_ptr()),
        None => PCWSTR::null(),
    };
    let mut bytes_len: u32 = 0;
    let _ = unsafe {
        WinHttpQueryHeaders(
            req,
            info_level,
            name_ptr,
            None,
            &mut bytes_len,
            std::ptr::null_mut(),
        )
    };
    if bytes_len == 0 || bytes_len > 16_384 {
        return None;
    }
    let mut buf = vec![0u16; (bytes_len as usize).div_ceil(2) + 1];
    let mut actual = (buf.len() * 2) as u32;
    let ok = unsafe {
        WinHttpQueryHeaders(
            req,
            info_level,
            name_ptr,
            Some(buf.as_mut_ptr().cast::<c_void>()),
            &mut actual,
            std::ptr::null_mut(),
        )
    };
    if ok.is_err() {
        return None;
    }
    let u16_count = (actual as usize / 2).min(buf.len());
    let text = String::from_utf16_lossy(&buf[..u16_count]);
    Some(text.trim_end_matches('\0').trim().to_string())
}

fn open_and_send_request<'a>(
    session: &OwnedHInternet,
    url: &ParsedHttpsUrl,
    verb: &str,
    cancel: &'a ActiveHttpCancel,
) -> Result<(OwnedHInternet, RegisteredRequestGuard<'a>, u32), HttpError> {
    if cancel.is_cancelled() {
        return Err(HttpError::Cancelled);
    }
    let host_w = to_wide_null(&url.host);
    let conn_raw = unsafe { WinHttpConnect(session.0, PCWSTR(host_w.as_ptr()), 443, 0) };
    if conn_raw.is_null() {
        let err = unsafe { GetLastError().0 };
        return Err(HttpError::Other(format!(
            "WinHttpConnect({}) failed (Win32 {err})",
            url.host
        )));
    }
    let conn = OwnedHInternet(conn_raw);

    let verb_w = to_wide_null(verb);
    let obj_w = to_wide_null(&url.object_name);
    let req_raw = unsafe {
        WinHttpOpenRequest(
            conn.0,
            PCWSTR(verb_w.as_ptr()),
            PCWSTR(obj_w.as_ptr()),
            PCWSTR::null(),
            PCWSTR::null(),
            std::ptr::null(),
            WINHTTP_FLAG_SECURE,
        )
    };
    if req_raw.is_null() {
        let err = unsafe { GetLastError().0 };
        return Err(HttpError::Other(format!(
            "WinHttpOpenRequest failed (Win32 {err})"
        )));
    }
    let req = RegisteredRequestGuard::new(req_raw, cancel)?;

    // Disable automatic redirects (we validate EVERY hop manually!) and disable cookies.
    let never = WINHTTP_OPTION_REDIRECT_POLICY_NEVER.to_ne_bytes();
    unsafe {
        if let Err(e) = WinHttpSetOption(
            Some(req.handle),
            WINHTTP_OPTION_REDIRECT_POLICY,
            Some(&never),
        ) {
            if cancel.is_cancelled() {
                return Err(HttpError::Cancelled);
            }
            return Err(HttpError::Other(format!(
                "Failed to set redirect policy: {e}"
            )));
        }

        let no_cookies = WINHTTP_DISABLE_COOKIES.to_ne_bytes();
        let _ = WinHttpSetOption(
            Some(req.handle),
            WINHTTP_OPTION_DISABLE_FEATURE,
            Some(&no_cookies),
        );
    }

    if url.host == "api.github.com" {
        let hdr = to_wide_null("Accept: application/vnd.github+json\r\n");
        let _ = unsafe {
            WinHttpAddRequestHeaders(
                req.handle,
                &hdr[..hdr.len() - 1],
                WINHTTP_ADDREQ_FLAG_ADD | WINHTTP_ADDREQ_FLAG_REPLACE,
            )
        };
    }

    let send_res = unsafe { WinHttpSendRequest(req.handle, None, None, 0, 0, 0) };
    if let Err(e) = send_res {
        if cancel.is_cancelled() {
            return Err(HttpError::Cancelled);
        }
        return Err(HttpError::Other(format!("HTTPS request failed: {e}")));
    }
    let recv_res = unsafe { WinHttpReceiveResponse(req.handle, std::ptr::null_mut()) };
    if let Err(e) = recv_res {
        if cancel.is_cancelled() {
            return Err(HttpError::Cancelled);
        }
        return Err(HttpError::Other(format!("HTTPS response failed: {e}")));
    }

    let status = query_header_u32(req.handle, WINHTTP_QUERY_STATUS_CODE).ok_or_else(|| {
        if cancel.is_cancelled() {
            HttpError::Cancelled
        } else {
            HttpError::Other("Missing HTTP status code".into())
        }
    })?;
    Ok((conn, req, status))
}

fn check_rate_limit(req: *mut c_void, status: u32) -> Option<HttpError> {
    if status == 429
        || (status == 403
            && query_header_string(req, WINHTTP_QUERY_CUSTOM, Some("X-RateLimit-Remaining"))
                .as_deref()
                == Some("0"))
    {
        let reset = query_header_string(req, WINHTTP_QUERY_CUSTOM, Some("X-RateLimit-Reset"))
            .and_then(|s| s.parse::<u64>().ok());
        return Some(HttpError::RateLimited { reset_epoch: reset });
    }
    None
}

/// Probe ONE redirect hop (e.g. `https://github.com/<owner>/<repo>/releases/latest`) and return
/// the validated `Location` URL without consuming GitHub API rate-limit quota.
pub fn http_probe_redirect_location(
    raw_url: &str,
    cancel: &ActiveHttpCancel,
) -> Result<ParsedHttpsUrl, HttpError> {
    let url = parse_and_validate_https_url(raw_url).map_err(HttpError::Other)?;
    let session = open_winhttp_session()?;
    let (_conn, req, status) = open_and_send_request(&session, &url, "HEAD", cancel)?;
    if matches!(status, 301 | 302 | 303 | 307 | 308) {
        let loc = query_header_string(req.handle, WINHTTP_QUERY_LOCATION, None)
            .ok_or_else(|| HttpError::Other("Redirect missing Location header".into()))?;
        return resolve_redirect_url(&url, &loc).map_err(HttpError::Other);
    }
    Err(HttpError::Status(
        status as u16,
        format!("Expected redirect from {}, got HTTP {status}", url.host),
    ))
}

/// Perform an HTTPS GET into a bounded UTF-8 string (`max_bytes`) following at most 5 allowlisted redirects.
pub fn http_get_text(
    raw_url: &str,
    max_bytes: usize,
    cancel: &ActiveHttpCancel,
) -> Result<String, HttpError> {
    let mut current = parse_and_validate_https_url(raw_url).map_err(HttpError::Other)?;
    let session = open_winhttp_session()?;

    for hop in 0..=MAX_REDIRECT_HOPS {
        let (_conn, req, status) = open_and_send_request(&session, &current, "GET", cancel)?;
        if matches!(status, 301 | 302 | 303 | 307 | 308) {
            if hop == MAX_REDIRECT_HOPS {
                return Err(HttpError::Other("Too many HTTPS redirects (>5)".into()));
            }
            let loc = query_header_string(req.handle, WINHTTP_QUERY_LOCATION, None)
                .ok_or_else(|| HttpError::Other("Redirect missing Location header".into()))?;
            current = resolve_redirect_url(&current, &loc).map_err(HttpError::Other)?;
            continue;
        }
        if let Some(rl) = check_rate_limit(req.handle, status) {
            return Err(rl);
        }
        if status != 200 {
            return Err(HttpError::Status(
                status as u16,
                format!("Unexpected response from {}", current.host),
            ));
        }

        let declared_len = query_header_string(req.handle, WINHTTP_QUERY_CONTENT_LENGTH, None)
            .and_then(|s| s.parse::<u64>().ok());
        if let Some(cl) = declared_len
            && cl > max_bytes as u64
        {
            return Err(HttpError::Other(format!(
                "Response Content-Length ({cl} B) exceeds limit ({max_bytes} B)"
            )));
        }

        let mut out = Vec::new();
        let mut chunk = vec![0u8; 16_384];
        loop {
            if cancel.is_cancelled() {
                return Err(HttpError::Cancelled);
            }
            let mut avail: u32 = 0;
            if let Err(e) = unsafe { WinHttpQueryDataAvailable(req.handle, &mut avail) } {
                if cancel.is_cancelled() {
                    return Err(HttpError::Cancelled);
                }
                return Err(HttpError::Other(format!(
                    "WinHttpQueryDataAvailable failed: {e}"
                )));
            }
            if avail == 0 {
                break;
            }
            let to_read = (avail as usize).min(chunk.len()) as u32;
            let mut read_now: u32 = 0;
            if let Err(e) = unsafe {
                WinHttpReadData(
                    req.handle,
                    chunk.as_mut_ptr().cast::<c_void>(),
                    to_read,
                    &mut read_now,
                )
            } {
                if cancel.is_cancelled() {
                    return Err(HttpError::Cancelled);
                }
                return Err(HttpError::Other(format!("WinHttpReadData failed: {e}")));
            }
            if read_now == 0 {
                break;
            }
            if out.len().saturating_add(read_now as usize) > max_bytes {
                return Err(HttpError::Other(format!(
                    "Response exceeded maximum allowed size ({max_bytes} B)"
                )));
            }
            out.extend_from_slice(&chunk[..read_now as usize]);
        }

        if let Some(cl) = declared_len
            && out.len() as u64 != cl
        {
            return Err(HttpError::Other(format!(
                "Truncated HTTPS response: read {} of {} bytes",
                out.len(),
                cl
            )));
        }

        return String::from_utf8(out)
            .map_err(|_| HttpError::Other("HTTPS response was not valid UTF-8".into()));
    }

    Err(HttpError::Other("Redirect loop terminated unexpectedly".into()))
}

/// Streaming Windows CNG `BCrypt` SHA-256 hasher (`pbHashObject = None`, RAII drop order enforced).
pub struct CngSha256 {
    hash: BCRYPT_HASH_HANDLE,
    alg: BCRYPT_ALG_HANDLE,
}

impl CngSha256 {
    pub fn new() -> Result<Self, String> {
        let mut alg = BCRYPT_ALG_HANDLE::default();
        let status = unsafe {
            BCryptOpenAlgorithmProvider(
                &mut alg,
                BCRYPT_SHA256_ALGORITHM,
                PCWSTR::null(),
                BCRYPT_OPEN_ALGORITHM_PROVIDER_FLAGS(0),
            )
        };
        if !status.is_ok() {
            return Err(format!(
                "BCryptOpenAlgorithmProvider(SHA256) failed (NTSTATUS 0x{:08X})",
                status.0 as u32
            ));
        }

        let mut hash = BCRYPT_HASH_HANDLE::default();
        let h_status = unsafe { BCryptCreateHash(alg, &mut hash, None, None, 0) };
        if !h_status.is_ok() {
            unsafe {
                let _ = BCryptCloseAlgorithmProvider(alg, 0);
            }
            return Err(format!(
                "BCryptCreateHash failed (NTSTATUS 0x{:08X})",
                h_status.0 as u32
            ));
        }
        Ok(Self { hash, alg })
    }

    pub fn update(&mut self, data: &[u8]) -> Result<(), String> {
        if data.is_empty() {
            return Ok(());
        }
        let status = unsafe { BCryptHashData(self.hash, data, 0) };
        if !status.is_ok() {
            return Err(format!(
                "BCryptHashData failed (NTSTATUS 0x{:08X})",
                status.0 as u32
            ));
        }
        Ok(())
    }

    pub fn finish(self) -> Result<[u8; 32], String> {
        let mut digest = [0u8; 32];
        let status = unsafe { BCryptFinishHash(self.hash, &mut digest, 0) };
        if !status.is_ok() {
            return Err(format!(
                "BCryptFinishHash failed (NTSTATUS 0x{:08X})",
                status.0 as u32
            ));
        }
        Ok(digest)
    }
}

impl Drop for CngSha256 {
    fn drop(&mut self) {
        // Destroy hash handle strictly BEFORE closing the algorithm provider handle!
        unsafe {
            let _ = BCryptDestroyHash(self.hash);
            let _ = BCryptCloseAlgorithmProvider(self.alg, 0);
        }
    }
}

pub fn sha256_bytes(data: &[u8]) -> Result<[u8; 32], String> {
    let mut h = CngSha256::new()?;
    h.update(data)?;
    h.finish()
}

pub fn sha256_hex(digest: &[u8; 32]) -> String {
    let mut s = String::with_capacity(64);
    for b in digest {
        use std::fmt::Write as _;
        let _ = write!(&mut s, "{b:02x}");
    }
    s
}

pub fn decode_hex_32(hex: &str) -> Result<[u8; 32], String> {
    let h = hex.trim();
    if h.len() != 64 {
        return Err(format!("Expected 64-char SHA-256 hex, got {} chars", h.len()));
    }
    let mut out = [0u8; 32];
    let (pairs, _) = h.as_bytes().as_chunks::<2>();
    for (i, pair) in pairs.iter().enumerate() {
        let hi = hex_nibble(pair[0]).ok_or_else(|| "Invalid hex character in SHA-256".to_string())?;
        let lo = hex_nibble(pair[1]).ok_or_else(|| "Invalid hex character in SHA-256".to_string())?;
        out[i] = (hi << 4) | lo;
    }
    Ok(out)
}

fn hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

/// Constant-time 32-byte digest comparison.
pub fn constant_time_eq_32(a: &[u8; 32], b: &[u8; 32]) -> bool {
    let mut diff = 0u8;
    for i in 0..32 {
        diff |= a[i] ^ b[i];
    }
    diff == 0
}

/// Parse a `SHA256SUMS.txt` file and return the exact 32-byte digest for `expected_filename`.
/// Strips optional UTF-8 BOM, supports optional `*` binary indicator, enforces exact case-sensitive
/// filename match, and rejects conflicting duplicate entries.
pub fn parse_sha256sums_entry(text: &str, expected_filename: &str) -> Result<[u8; 32], String> {
    let cleaned = text.strip_prefix('\u{FEFF}').unwrap_or(text);
    let mut matched: Option<[u8; 32]> = None;

    for raw_line in cleaned.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut parts = line.splitn(2, |c: char| c.is_ascii_whitespace());
        let Some(hex_part) = parts.next() else {
            continue;
        };
        let Some(rest) = parts.next() else {
            continue;
        };
        let file_part = rest.trim_start().strip_prefix('*').unwrap_or(rest.trim_start());
        if file_part == expected_filename {
            let digest = decode_hex_32(hex_part)?;
            if let Some(prev) = matched {
                if !constant_time_eq_32(&prev, &digest) {
                    return Err(format!(
                        "Conflicting duplicate SHA256SUMS entries for '{expected_filename}'"
                    ));
                }
            } else {
                matched = Some(digest);
            }
        }
    }

    matched.ok_or_else(|| format!("SHA256SUMS.txt does not contain an entry for '{expected_filename}'"))
}

/// Create a brand-new (`CREATE_NEW`) file with `FILE_SHARE_READ` ONLY (zero write/delete sharing).
fn create_exclusive_download_file(path: &Path) -> Result<File, String> {
    if let Some(parent) = path.parent()
        && is_reparse_point(parent)
    {
        return Err("Refusing to download into a junction or symbolic-link directory".into());
    }
    let w = path_to_wide_null(path);
    let h = unsafe {
        CreateFileW(
            PCWSTR(w.as_ptr()),
            FILE_GENERIC_WRITE.0,
            FILE_SHARE_READ,
            None,
            CREATE_NEW,
            FILE_ATTRIBUTE_NORMAL | FILE_FLAG_SEQUENTIAL_SCAN,
            None,
        )
    }
    .map_err(|e| format!("CreateFileW(CREATE_NEW) failed for {}: {e}", path.display()))?;
    if h == INVALID_HANDLE_VALUE {
        return Err("CreateFileW returned INVALID_HANDLE_VALUE".into());
    }
    Ok(unsafe { File::from_raw_handle(h.0 as RawHandle) })
}

/// Result of a single-pass streaming HTTPS download + CNG SHA-256 computation.
pub struct DownloadResult {
    pub bytes_written: u64,
    pub sha256: [u8; 32],
}

/// Stream an HTTPS download directly to `dest_path` (`CREATE_NEW`, `FILE_SHARE_READ`-only) while
/// computing its CNG SHA-256 in a single pass. Always deletes partial `dest_path` on any error/cancel.
pub fn http_download_and_sha256<F>(
    raw_url: &str,
    dest_path: &Path,
    max_bytes: u64,
    cancel: &ActiveHttpCancel,
    mut on_progress: F,
) -> Result<DownloadResult, HttpError>
where
    F: FnMut(u64, u64),
{
    let mut current = parse_and_validate_https_url(raw_url).map_err(HttpError::Other)?;
    let session = open_winhttp_session()?;

    for hop in 0..=MAX_REDIRECT_HOPS {
        let (_conn, req, status) = open_and_send_request(&session, &current, "GET", cancel)?;
        if matches!(status, 301 | 302 | 303 | 307 | 308) {
            if hop == MAX_REDIRECT_HOPS {
                return Err(HttpError::Other("Too many HTTPS redirects (>5)".into()));
            }
            let loc = query_header_string(req.handle, WINHTTP_QUERY_LOCATION, None)
                .ok_or_else(|| HttpError::Other("Redirect missing Location header".into()))?;
            current = resolve_redirect_url(&current, &loc).map_err(HttpError::Other)?;
            continue;
        }
        if let Some(rl) = check_rate_limit(req.handle, status) {
            return Err(rl);
        }
        if status != 200 {
            return Err(HttpError::Status(
                status as u16,
                format!("Download returned HTTP {status} from {}", current.host),
            ));
        }

        let declared_len = query_header_string(req.handle, WINHTTP_QUERY_CONTENT_LENGTH, None)
            .and_then(|s| s.parse::<u64>().ok());
        if let Some(cl) = declared_len
            && cl > max_bytes
        {
            return Err(HttpError::Other(format!(
                "Download size ({cl} B) exceeds cap ({max_bytes} B)"
            )));
        }
        let total_hint = declared_len.unwrap_or(0);

        let mut file = create_exclusive_download_file(dest_path).map_err(HttpError::Other)?;
        let mut hasher = CngSha256::new().map_err(HttpError::Other)?;
        let mut written: u64 = 0;
        let mut chunk = vec![0u8; 65_536];

        let stream_res: Result<[u8; 32], HttpError> = (|| {
            loop {
                if cancel.is_cancelled() {
                    return Err(HttpError::Cancelled);
                }
                let mut avail: u32 = 0;
                if let Err(e) = unsafe { WinHttpQueryDataAvailable(req.handle, &mut avail) } {
                    if cancel.is_cancelled() {
                        return Err(HttpError::Cancelled);
                    }
                    return Err(HttpError::Other(format!(
                        "WinHttpQueryDataAvailable failed: {e}"
                    )));
                }
                if avail == 0 {
                    break;
                }
                let to_read = (avail as usize).min(chunk.len()) as u32;
                let mut read_now: u32 = 0;
                if let Err(e) = unsafe {
                    WinHttpReadData(
                        req.handle,
                        chunk.as_mut_ptr().cast::<c_void>(),
                        to_read,
                        &mut read_now,
                    )
                } {
                    if cancel.is_cancelled() {
                        return Err(HttpError::Cancelled);
                    }
                    return Err(HttpError::Other(format!("WinHttpReadData failed: {e}")));
                }
                if read_now == 0 {
                    break;
                }
                let next_total = written.saturating_add(read_now as u64);
                if next_total > max_bytes {
                    return Err(HttpError::Other(format!(
                        "Download exceeded size cap ({max_bytes} B)"
                    )));
                }
                let slice = &chunk[..read_now as usize];
                file.write_all(slice)
                    .map_err(|e| HttpError::Other(format!("Disk write failed: {e}")))?;
                hasher.update(slice).map_err(HttpError::Other)?;
                written = next_total;
                on_progress(written, total_hint);
            }
            if let Some(cl) = declared_len
                && written != cl
            {
                return Err(HttpError::Other(format!(
                    "Truncated download: received {written} of {cl} bytes"
                )));
            }
            file.sync_all()
                .map_err(|e| HttpError::Other(format!("FlushFileBuffers failed: {e}")))?;
            hasher.finish().map_err(HttpError::Other)
        })();

        drop(file);
        match stream_res {
            Ok(sha256) => {
                return Ok(DownloadResult {
                    bytes_written: written,
                    sha256,
                });
            }
            Err(e) => {
                let _ = std::fs::remove_file(dest_path);
                return Err(e);
            }
        }
    }

    Err(HttpError::Other("Redirect loop terminated unexpectedly".into()))
}

/// Read-only Win32 handle opened with `FILE_SHARE_READ` ONLY (blocking concurrent rename/write/delete)
/// so a verified binary cannot be swapped between `WinVerifyTrust` and `ShellExecuteExW`.
pub struct LockedReadOnlyFile {
    pub handle: HANDLE,
    pub path: PathBuf,
}

impl LockedReadOnlyFile {
    pub fn open(path: &Path) -> Result<Self, String> {
        if is_reparse_point(path) {
            return Err("Refusing to verify a symbolic link or junction file".into());
        }
        let w = path_to_wide_null(path);
        let h = unsafe {
            CreateFileW(
                PCWSTR(w.as_ptr()),
                FILE_GENERIC_READ.0,
                FILE_SHARE_READ,
                None,
                OPEN_EXISTING,
                FILE_ATTRIBUTE_NORMAL,
                None,
            )
        }
        .map_err(|e| format!("Failed to lock {} for verification: {e}", path.display()))?;
        if h == INVALID_HANDLE_VALUE {
            return Err("CreateFileW lock returned INVALID_HANDLE_VALUE".into());
        }
        Ok(Self {
            handle: h,
            path: path.to_path_buf(),
        })
    }
}

impl Drop for LockedReadOnlyFile {
    fn drop(&mut self) {
        if !self.handle.is_invalid() && !self.handle.0.is_null() {
            unsafe {
                let _ = CloseHandle(self.handle);
            }
            self.handle = INVALID_HANDLE_VALUE;
        }
    }
}

struct WvtStateGuard {
    data: WINTRUST_DATA,
    action_guid: windows::core::GUID,
    active: bool,
}

impl Drop for WvtStateGuard {
    fn drop(&mut self) {
        if self.active {
            self.data.dwStateAction = WTD_STATEACTION_CLOSE;
            unsafe {
                let _ = WinVerifyTrust(
                    HWND::default(),
                    &mut self.action_guid,
                    (&mut self.data as *mut WINTRUST_DATA).cast::<c_void>(),
                );
            }
            self.active = false;
        }
    }
}

fn run_wvt_once(
    locked: &LockedReadOnlyFile,
    revocation_checks: windows::Win32::Security::WinTrust::WINTRUST_DATA_REVOCATION_CHECKS,
    prov_flags: WINTRUST_DATA_PROVIDER_FLAGS,
    expected_cns: &[&str],
) -> Result<String, (i32, String)> {
    let mut path_w = path_to_wide_null(&locked.path);
    let mut file_info = WINTRUST_FILE_INFO {
        cbStruct: std::mem::size_of::<WINTRUST_FILE_INFO>() as u32,
        pcwszFilePath: PCWSTR(path_w.as_mut_ptr()),
        hFile: locked.handle,
        pgKnownSubject: std::ptr::null_mut(),
    };

    let mut guard = WvtStateGuard {
        data: WINTRUST_DATA {
            cbStruct: std::mem::size_of::<WINTRUST_DATA>() as u32,
            pPolicyCallbackData: std::ptr::null_mut(),
            pSIPClientData: std::ptr::null_mut(),
            dwUIChoice: WTD_UI_NONE,
            fdwRevocationChecks: revocation_checks,
            dwUnionChoice: WTD_CHOICE_FILE,
            Anonymous: WINTRUST_DATA_0 {
                pFile: &mut file_info,
            },
            dwStateAction: WTD_STATEACTION_VERIFY,
            hWVTStateData: HANDLE::default(),
            pwszURLReference: PWSTR::null(),
            dwProvFlags: prov_flags,
            dwUIContext: windows::Win32::Security::WinTrust::WINTRUST_DATA_UICONTEXT(0),
            pSignatureSettings: std::ptr::null_mut(),
        },
        action_guid: WINTRUST_ACTION_GENERIC_VERIFY_V2,
        active: false,
    };

    let status = unsafe {
        WinVerifyTrust(
            HWND::default(),
            &mut guard.action_guid,
            (&mut guard.data as *mut WINTRUST_DATA).cast::<c_void>(),
        )
    };
    guard.active = true;

    if status != 0 {
        return Err((
            status,
            format!(
                "Authenticode WinVerifyTrust failed (0x{:08X})",
                status as u32
            ),
        ));
    }

    // Extract the EXACT verified leaf signer certificate from hWVTStateData (zero dual-parse TOCTOU!).
    let prov_data = unsafe { WTHelperProvDataFromStateData(guard.data.hWVTStateData) };
    if prov_data.is_null() {
        return Err((-1, "WTHelperProvDataFromStateData returned null".into()));
    }
    let signer = unsafe { WTHelperGetProvSignerFromChain(prov_data, 0, false, 0) };
    if signer.is_null() {
        return Err((-1, "WTHelperGetProvSignerFromChain returned null".into()));
    }
    let prov_cert = unsafe { WTHelperGetProvCertFromChain(signer, 0) };
    if prov_cert.is_null() {
        return Err((-1, "WTHelperGetProvCertFromChain returned null".into()));
    }
    let p_cert = unsafe { (*prov_cert).pCert };
    if p_cert.is_null() {
        return Err((-1, "Verified leaf signer certificate pointer is null".into()));
    }

    let mut cn_buf = vec![0u16; 512];
    let cn_len = unsafe {
        CertGetNameStringW(
            p_cert,
            CERT_NAME_ATTR_TYPE,
            0,
            Some(szOID_COMMON_NAME.as_ptr().cast::<c_void>()),
            Some(&mut cn_buf),
        )
    } as usize;
    if cn_len <= 1 {
        return Err((-1, "Signer certificate has no Common Name (CN)".into()));
    }
    let signer_cn = String::from_utf16_lossy(&cn_buf[..cn_len.saturating_sub(1)])
        .trim()
        .to_string();

    if !expected_cns
        .iter()
        .any(|allowed| signer_cn.eq_ignore_ascii_case(allowed))
    {
        return Err((
            -2,
            format!(
                "Untrusted Authenticode publisher CN '{signer_cn}' (expected one of: {})",
                expected_cns.join(", ")
            ),
        ));
    }

    Ok(signer_cn)
}

/// Verify embedded Authenticode signature AND exact leaf signer CN on an already-locked read-only handle.
///
/// - When `allow_online_revocation == true` (live downloads): checks whole-chain revocation and fails
///   closed on revoked/tampered/unsigned files, retrying offline cache-only ONLY on transient
///   `CERT_E_REVOCATION_FAILURE` / `CRYPT_E_REVOCATION_OFFLINE`.
/// - When `allow_online_revocation == false` (offline unit tests): uses `WTD_REVOKE_NONE |
///   WTD_CACHE_ONLY_URL_RETRIEVAL` (zero network traffic).
pub fn verify_authenticode_locked(
    locked: &LockedReadOnlyFile,
    expected_cns: &[&str],
    allow_online_revocation: bool,
) -> Result<String, String> {
    if !allow_online_revocation {
        return run_wvt_once(
            locked,
            WTD_REVOKE_NONE,
            WTD_CACHE_ONLY_URL_RETRIEVAL,
            expected_cns,
        )
        .map_err(|(_, msg)| msg);
    }

    match run_wvt_once(
        locked,
        WTD_REVOKE_WHOLECHAIN,
        WTD_REVOCATION_CHECK_CHAIN_EXCLUDE_ROOT,
        expected_cns,
    ) {
        Ok(cn) => Ok(cn),
        Err((code, _))
            if code == CERT_E_REVOCATION_FAILURE_CODE || code == CRYPT_E_REVOCATION_OFFLINE_CODE =>
        {
            // Retry against locally cached CRL/OCSP first before falling back to cache-only trust
            match run_wvt_once(
                locked,
                WTD_REVOKE_WHOLECHAIN,
                WTD_REVOCATION_CHECK_CHAIN_EXCLUDE_ROOT | WTD_CACHE_ONLY_URL_RETRIEVAL,
                expected_cns,
            ) {
                Ok(cn) => Ok(cn),
                Err((code2, _))
                    if code2 == CERT_E_REVOCATION_FAILURE_CODE
                        || code2 == CRYPT_E_REVOCATION_OFFLINE_CODE =>
                {
                    run_wvt_once(
                        locked,
                        WTD_REVOKE_NONE,
                        WTD_CACHE_ONLY_URL_RETRIEVAL,
                        expected_cns,
                    )
                    .map_err(|(_, msg)| msg)
                }
                Err((_, msg)) => Err(msg),
            }
        }
        Err((_, msg)) => Err(msg),
    }
}

/// Pure-Rust ZIP Central-Directory security validator executed BEFORE `tar.exe -xf`.
/// Rejects path traversal (`..`), absolute paths, drive letters, NTFS ADS (`:`), control chars,
/// Unix symlinks/special files (`0xA000` / non-regular), zip bombs (`> 256 MiB` or `> 2048` entries).
pub fn validate_zip_archive(path: &Path) -> Result<usize, String> {
    let mut f = File::open(path).map_err(|e| format!("Failed to open zip archive: {e}"))?;
    let file_len = f
        .metadata()
        .map_err(|e| format!("Failed to stat zip archive: {e}"))?
        .len();
    if file_len < 22 {
        return Err("Archive is too small to be a valid ZIP file".into());
    }

    let tail_len = file_len.min(65_557) as usize;
    f.seek(SeekFrom::Start(file_len - tail_len as u64))
        .map_err(|e| format!("ZIP seek failed: {e}"))?;
    let mut tail = vec![0u8; tail_len];
    f.read_exact(&mut tail)
        .map_err(|e| format!("ZIP tail read failed: {e}"))?;

    // Search backwards for End of Central Directory signature 0x06054b50
    let mut eocd_pos: Option<usize> = None;
    for i in (0..=tail_len.saturating_sub(22)).rev() {
        if tail[i..i + 4] == [0x50, 0x4B, 0x05, 0x06] {
            let comment_len = u16::from_le_bytes([tail[i + 20], tail[i + 21]]) as usize;
            if i + 22 + comment_len == tail_len {
                eocd_pos = Some(i);
                break;
            }
        }
    }
    let eocd = eocd_pos.ok_or_else(|| "ZIP End of Central Directory not found".to_string())?;

    let disk_no = u16::from_le_bytes([tail[eocd + 4], tail[eocd + 5]]);
    let cd_disk = u16::from_le_bytes([tail[eocd + 6], tail[eocd + 7]]);
    let disk_entries = u16::from_le_bytes([tail[eocd + 8], tail[eocd + 9]]) as usize;
    let entry_count = u16::from_le_bytes([tail[eocd + 10], tail[eocd + 11]]) as usize;
    if disk_no != 0 || cd_disk != 0 || disk_entries != entry_count {
        return Err("Multi-disk or inconsistent ZIP EOCD rejected".into());
    }
    let cd_size = u32::from_le_bytes([
        tail[eocd + 12],
        tail[eocd + 13],
        tail[eocd + 14],
        tail[eocd + 15],
    ]) as u64;
    let cd_offset = u32::from_le_bytes([
        tail[eocd + 16],
        tail[eocd + 17],
        tail[eocd + 18],
        tail[eocd + 19],
    ]) as u64;

    if entry_count == 0 || entry_count > MAX_ZIP_ENTRIES {
        return Err(format!(
            "ZIP entry count ({entry_count}) outside safe range 1..={MAX_ZIP_ENTRIES}"
        ));
    }
    if cd_offset == u32::MAX as u64 || cd_size == u32::MAX as u64 {
        return Err("ZIP64 archives are not supported for portable updates".into());
    }
    if cd_offset.saturating_add(cd_size) > file_len || cd_size > 8 * 1024 * 1024 {
        return Err("ZIP Central Directory bounds exceed archive size".into());
    }

    f.seek(SeekFrom::Start(cd_offset))
        .map_err(|e| format!("ZIP Central Directory seek failed: {e}"))?;
    let mut cd = vec![0u8; cd_size as usize];
    f.read_exact(&mut cd)
        .map_err(|e| format!("ZIP Central Directory read failed: {e}"))?;

    let mut pos = 0usize;
    let mut total_uncompressed: u64 = 0;

    for idx in 0..entry_count {
        if pos + 46 > cd.len() {
            return Err(format!("Truncated ZIP Central Directory entry #{idx}"));
        }
        if cd[pos..pos + 4] != [0x50, 0x4B, 0x01, 0x02] {
            return Err(format!("Invalid ZIP Central Directory signature at entry #{idx}"));
        }
        let version_made_by = u16::from_le_bytes([cd[pos + 4], cd[pos + 5]]);
        let uncomp_size = u32::from_le_bytes([
            cd[pos + 24],
            cd[pos + 25],
            cd[pos + 26],
            cd[pos + 27],
        ]);
        if uncomp_size == u32::MAX {
            return Err(format!("ZIP64 entry size rejected at entry #{idx}"));
        }
        let name_len = u16::from_le_bytes([cd[pos + 28], cd[pos + 29]]) as usize;
        let extra_len = u16::from_le_bytes([cd[pos + 30], cd[pos + 31]]) as usize;
        let comment_len = u16::from_le_bytes([cd[pos + 32], cd[pos + 33]]) as usize;
        let ext_attrs = u32::from_le_bytes([
            cd[pos + 38],
            cd[pos + 39],
            cd[pos + 40],
            cd[pos + 41],
        ]);

        let name_start = pos + 46;
        let name_end = name_start + name_len;
        let next_pos = name_end + extra_len + comment_len;
        if next_pos > cd.len() {
            return Err(format!("ZIP entry #{idx} metadata exceeds Central Directory"));
        }

        // Reject Unix/macOS symlinks, sockets, FIFOs, and device nodes
        let host_os = version_made_by >> 8;
        if host_os == 3 || host_os == 19 {
            let unix_type = (ext_attrs >> 16) & 0xF000;
            if unix_type == 0xA000
                || (unix_type != 0 && unix_type != 0x8000 && unix_type != 0x4000)
            {
                return Err(format!(
                    "ZIP entry #{idx} has forbidden POSIX file type (0x{unix_type:04X})"
                ));
            }
        }

        let name = std::str::from_utf8(&cd[name_start..name_end])
            .map_err(|_| format!("ZIP entry #{idx} filename is not valid UTF-8"))?;
        validate_zip_entry_name(name)?;

        total_uncompressed = total_uncompressed
            .checked_add(uncomp_size as u64)
            .ok_or_else(|| "ZIP uncompressed size overflow".to_string())?;
        if total_uncompressed > MAX_ZIP_UNCOMPRESSED_BYTES {
            return Err(format!(
                "ZIP total uncompressed size exceeds safe cap ({MAX_ZIP_UNCOMPRESSED_BYTES} B)"
            ));
        }

        pos = next_pos;
    }
    if pos != cd.len() {
        return Err("ZIP Central Directory has unexpected trailing data".into());
    }

    Ok(entry_count)
}

pub fn validate_zip_entry_name(name: &str) -> Result<(), String> {
    if name.is_empty() {
        return Err("ZIP contains an empty entry name".into());
    }
    if name.bytes().any(|b| b < 0x20 || b == 0x7F) {
        return Err("ZIP entry name contains control characters".into());
    }
    if name.starts_with('/') || name.starts_with('\\') || name.contains(':') {
        return Err(format!("ZIP entry '{name}' uses an absolute path or drive/ADS colon"));
    }
    for seg in name.split(['/', '\\']) {
        if seg == ".." {
            return Err(format!("ZIP entry '{name}' contains parent-directory traversal (..)"));
        }
    }
    Ok(())
}

/// Outcome of an elevated Windows installer or `msiexec.exe` execution.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ElevatedRunOutcome {
    Exited(u32),
    UserCancelledUac,
    DetachedOnCancel,
}

struct ComStaGuard(bool);

impl ComStaGuard {
    fn enter() -> Self {
        let hr = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) };
        Self(hr.is_ok())
    }
}

impl Drop for ComStaGuard {
    fn drop(&mut self) {
        if self.0 {
            unsafe {
                CoUninitialize();
            }
        }
    }
}

/// Launch an elevated executable via `ShellExecuteExW("runas")` on a COM STA worker thread,
/// polling `WaitForSingleObject(..., 250 ms)` so cancellation/shutdown never hangs forever.
pub fn run_elevated_and_wait(
    exe_path: &Path,
    params: &str,
    work_dir: &Path,
    cancel: &ActiveHttpCancel,
) -> Result<ElevatedRunOutcome, String> {
    let _com = ComStaGuard::enter();

    let verb_w = to_wide_null("runas");
    let file_w = path_to_wide_null(exe_path);
    let params_w = to_wide_null(params);
    let dir_w = path_to_wide_null(work_dir);

    let mut sei = SHELLEXECUTEINFOW {
        cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI,
        hwnd: HWND::default(),
        lpVerb: PCWSTR(verb_w.as_ptr()),
        lpFile: PCWSTR(file_w.as_ptr()),
        lpParameters: if params.is_empty() {
            PCWSTR::null()
        } else {
            PCWSTR(params_w.as_ptr())
        },
        lpDirectory: PCWSTR(dir_w.as_ptr()),
        nShow: SW_SHOWNORMAL.0,
        ..Default::default()
    };

    let ok = unsafe { ShellExecuteExW(&mut sei) };
    if ok.is_err() {
        let err = unsafe { GetLastError() };
        if err == ERROR_CANCELLED {
            return Ok(ElevatedRunOutcome::UserCancelledUac);
        }
        return Err(format!(
            "Elevated launch failed for {} (Win32 {})",
            exe_path.display(),
            err.0
        ));
    }

    let h_proc = sei.hProcess;
    if h_proc.is_invalid() || h_proc.0.is_null() {
        return Err("ShellExecuteExW succeeded without returning a process handle".into());
    }

    struct ProcessHandleGuard(HANDLE);
    impl Drop for ProcessHandleGuard {
        fn drop(&mut self) {
            if !self.0.is_invalid() && !self.0.0.is_null() {
                unsafe {
                    let _ = CloseHandle(self.0);
                }
            }
        }
    }
    let _proc_guard = ProcessHandleGuard(h_proc);

    loop {
        if cancel.is_cancelled() {
            return Ok(ElevatedRunOutcome::DetachedOnCancel);
        }
        let wait = unsafe { WaitForSingleObject(h_proc, 250) };
        if wait == WAIT_OBJECT_0 {
            let mut exit_code: u32 = 0;
            unsafe {
                GetExitCodeProcess(h_proc, &mut exit_code)
                    .map_err(|e| format!("GetExitCodeProcess failed: {e}"))?;
            }
            return Ok(ElevatedRunOutcome::Exited(exit_code));
        }
    }
}
