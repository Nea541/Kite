//! SMB/network location primitives shared by the file reader and Core API.
//!
//! The hard part of network browsing is usually not reading a directory, but waiting on a
//! sleeping server, a disconnected VPN, or a stale mapped drive. This module keeps the path
//! rules platform-independent and puts Windows-only SMB operations behind a small platform
//! layer: mapped-drive resolution/labels, share enumeration, and bounded TCP reachability probes.
//!
//! Network traffic is never touched during startup or device snapshots. It happens only when a
//! network folder is opened, or when `network_inspect` is called explicitly.

use std::io;
use std::net::{IpAddr, SocketAddr, TcpStream, ToSocketAddrs};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use crate::fs::{EntryKind, FileEntry};

/// Resolution budget for a reachability probe.
pub const RESOLVE_BUDGET: Duration = Duration::from_secs(3);
/// Connection timeout for each probed address/port pair.
pub const CONNECT_TIMEOUT: Duration = Duration::from_millis(1500);
/// Grace period after a negative probe so a just-slow Windows listing can still win the race.
pub const PROBE_GRACE: Duration = Duration::from_millis(1500);

/// Disk-tree share type (`STYPE_DISKTREE`).
pub const STYPE_DISKTREE: u32 = 0;
/// Print-queue share type (`STYPE_PRINTQ`).
pub const STYPE_PRINTQ: u32 = 1;
/// Device share type (`STYPE_DEVICE`).
pub const STYPE_DEVICE: u32 = 2;
/// IPC share type (`STYPE_IPC`).
pub const STYPE_IPC: u32 = 3;
/// Administrative/temporary share marker (`STYPE_SPECIAL`).
pub const STYPE_SPECIAL: u32 = 0x8000_0000;
const STYPE_MASK: u32 = 0xff;

/// Result of probing whether an SMB server answers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reach {
    /// The server accepted a SMB port connection.
    Up,
    /// The server name did not resolve.
    NoSuchHost,
    /// The name resolved, but no probed SMB port answered.
    Down,
    /// The probe could not decide (slow resolver, unavailable backend, ...).
    Unknown,
}

impl Reach {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Up => "up",
            Self::NoSuchHost => "no_such_host",
            Self::Down => "down",
            Self::Unknown => "unknown",
        }
    }
}

/// Suggested user action for a network listing failure.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FailKind {
    /// Generic failure (not found, access denied, ...).
    Other,
    /// The server appears unreachable; retry later.
    Offline,
    /// The server likely needs credentials.
    NeedsLogin,
}

/// One share returned by `NetShareEnum`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Share {
    pub name: String,
    pub kind: u32,
}

impl Share {
    pub fn is_disk(&self) -> bool {
        self.kind & STYPE_MASK == STYPE_DISKTREE
    }

    pub fn is_special(&self) -> bool {
        self.kind & STYPE_SPECIAL != 0
    }

    pub fn is_ipc(&self) -> bool {
        self.kind & STYPE_MASK == STYPE_IPC
    }

    pub fn type_name(&self) -> &'static str {
        match self.kind & STYPE_MASK {
            STYPE_DISKTREE => "disk",
            STYPE_PRINTQ => "printer",
            STYPE_DEVICE => "device",
            STYPE_IPC => "ipc",
            _ => "unknown",
        }
    }

    /// Whether File Explorer shows this share in the normal server listing.
    pub fn is_visible(&self) -> bool {
        self.is_disk() && !self.is_special() && !self.name.trim().is_empty()
    }
}

/// A mapped Windows drive resolved without touching the network.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MappedDriveInfo {
    pub drive: char,
    /// UNC target stored by Windows (`\\server\share`).
    pub unc: PathBuf,
    /// Explorer-style label (`Photos` or `share (\\server)`), when known.
    pub label: Option<String>,
    /// Whether Windows currently reports the drive as connected.
    pub connected: bool,
}

/// Normalizes Windows error codes and `HRESULT_FROM_WIN32` values to a Win32 code.
pub const fn win32_code(code: i32) -> i32 {
    const FACILITY_WIN32: u32 = 0x8007_0000;
    let bits = code.cast_unsigned();
    if bits & 0xffff_0000 == FACILITY_WIN32 {
        (bits & 0xffff).cast_signed()
    } else {
        code
    }
}

/// A wildcard-free server name for a bare `\\server` / `\\server\` path.
pub fn bare_server(path: &Path) -> Option<&str> {
    let text = path.to_str()?;
    let rest = text.strip_prefix(r"\\")?;
    let server = rest.strip_suffix('\\').unwrap_or(rest);
    let valid =
        !server.is_empty() && !server.contains(['\\', '/']) && server != "?" && server != ".";
    valid.then_some(server)
}

/// Whether `path` is exactly `\\server\share` (with optional trailing slash).
pub fn is_share_root(path: &Path) -> bool {
    let Some((server, share, rest)) = unc_parts(path) else {
        return false;
    };
    !server.is_empty() && !share.is_empty() && rest.is_empty()
}

/// The SMB server of a bare `\\server` path whose shares can be listed by `NetShareEnum`.
/// WSL servers, localhost, WebDAV-style hosts, and device namespaces are excluded.
pub fn share_server(path: &Path) -> Option<&str> {
    let server = bare_server(path)?;
    let lower = server.to_ascii_lowercase();
    let special = ["wsl$", "wsl.localhost", "localhost", "127.0.0.1", "::1"];
    (!special.contains(&lower.as_str()) && !lower.contains('@')).then_some(server)
}

/// Whether `path` is a UNC path or verbatim UNC path, including bare `\\server`.
pub fn is_unc_path(path: &Path) -> bool {
    let Some(text) = path.to_str() else {
        return false;
    };
    let lower = text.to_ascii_lowercase();
    lower.starts_with(r"\\?\unc\")
        || text.starts_with("//")
        || (text.starts_with(r"\\") && !lower.starts_with(r"\\?\"))
}

/// The SMB server of a UNC path or bare server path, excluding local/WSL/device namespaces.
pub fn server_of(path: &Path) -> Option<String> {
    let text = path.to_str()?;
    if let Some(server) = bare_server(path) {
        let lower = server.to_ascii_lowercase();
        if matches!(
            lower.as_str(),
            "wsl$" | "wsl.localhost" | "localhost" | "127.0.0.1" | "::1" | "?" | "."
        ) || lower.contains('@')
        {
            return None;
        }
        return Some(server.to_string());
    }
    let (server, _, _) = unc_parts(Path::new(text))?;
    if server.is_empty() || matches!(server.as_str(), "?" | ".") {
        return None;
    }
    let lower = server.to_ascii_lowercase();
    if matches!(
        lower.as_str(),
        "wsl$" | "wsl.localhost" | "localhost" | "127.0.0.1" | "::1"
    ) || lower.contains('@')
    {
        return None;
    }
    Some(server)
}

/// `\\server\share\folder` -> `\\server\share`.
pub fn share_root(path: &Path) -> Option<PathBuf> {
    let (server, share, _) = unc_parts(path)?;
    if server.is_empty() || share.is_empty() {
        return None;
    }
    Some(PathBuf::from(format!(r"\\{server}\{share}")))
}

/// Resolves a UNC path or a mapped drive path to its UNC form without touching the network.
pub fn resolve_unc(path: &Path) -> Option<PathBuf> {
    if is_unc_path(path) {
        return normalize_unc_path(path);
    }
    let info = mapped_drive_info(path)?;
    let (_, rest) = drive_letter_rest(path)?;
    let mut unc = info.unc;
    if !rest.is_empty() {
        unc.push(rest.replace('/', "\\"));
    }
    Some(unc)
}

/// Lists the shares advertised by `server` (Windows only; unsupported elsewhere).
pub fn list_shares(server: &str) -> io::Result<Vec<Share>> {
    platform::list_shares(server)
}

/// Resolves mapped-drive metadata without touching the network.
pub fn mapped_drive_info(path: &Path) -> Option<MappedDriveInfo> {
    platform::mapped_drive_info(path)
}

/// Reconnects a mapped drive when Windows remembers it but reports it unavailable.
/// Returns `None` when no reconnect is needed; touches the network otherwise.
pub fn reconnect_if_needed(path: &Path) -> Option<io::Result<()>> {
    platform::reconnect_if_needed(path)
}

/// Formats a mapped drive label the way File Explorer does.
pub fn format_mapped_label(unc: &str, custom: Option<&str>) -> Option<String> {
    if let Some(custom) = custom.map(str::trim).filter(|value| !value.is_empty()) {
        return Some(custom.to_owned());
    }
    let rest = unc.strip_prefix(r"\\")?.trim_end_matches('\\');
    let (head, name) = rest.rsplit_once('\\')?;
    if head.is_empty() || name.is_empty() {
        return None;
    }
    Some(format!(r"{name} (\\{head})"))
}

/// Converts visible disk shares into directory entries for `\\server` listings.
pub fn share_entries(server: &str, shares: &[Share]) -> Vec<FileEntry> {
    shares
        .iter()
        .filter(|share| share.is_visible())
        .map(|share| FileEntry {
            path: PathBuf::from(format!(r"\\{server}\{}", share.name)),
            name: share.name.clone(),
            kind: EntryKind::Directory,
            size: 0,
            modified: None,
            extension: String::new(),
            git_status: None,
            svn_status: None,
        })
        .collect()
}

/// Probes an SMB server with bounded resolution and connect waits.
pub fn probe_server(server: &str) -> Reach {
    tcp_reach(server, RESOLVE_BUDGET, CONNECT_TIMEOUT)
}

/// Records that Windows listed a server the TCP probe called down. Such a server is not probed
/// again in this process; firewall/proxy rules can reject our probe while Windows SMB succeeds.
pub fn probe_misjudged(server: &str) {
    let mut misjudged = misjudged()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if !misjudged
        .iter()
        .any(|known| known.eq_ignore_ascii_case(server))
    {
        misjudged.push(server.to_owned());
    }
}

/// Whether the probe result for `server` should be trusted.
pub fn probe_trusted(server: &str) -> bool {
    !misjudged()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .iter()
        .any(|known| known.eq_ignore_ascii_case(server))
}

fn misjudged() -> &'static Mutex<Vec<String>> {
    static MISJUDGED: OnceLock<Mutex<Vec<String>>> = OnceLock::new();
    MISJUDGED.get_or_init(|| Mutex::new(Vec::new()))
}

/// Standard-library resolver used on non-Windows platforms.
pub fn std_resolve(host: &str) -> io::Result<Vec<IpAddr>> {
    (host, 445)
        .to_socket_addrs()
        .map(|addresses| addresses.map(|address| address.ip()).collect())
}

/// TCP reachability probe with an injectable resolver.
pub fn tcp_reach(server: &str, resolve_budget: Duration, connect_timeout: Duration) -> Reach {
    tcp_reach_with(server, platform::resolve, resolve_budget, connect_timeout)
}

/// [`tcp_reach`] with an explicit resolver, used by tests and the Windows wide-char resolver.
pub fn tcp_reach_with(
    server: &str,
    resolve: fn(&str) -> io::Result<Vec<IpAddr>>,
    resolve_budget: Duration,
    connect_timeout: Duration,
) -> Reach {
    let (tx, rx) = std::sync::mpsc::sync_channel(1);
    let host = server.to_string();
    if std::thread::Builder::new()
        .name("kite-net-resolve".into())
        .spawn(move || {
            let result = resolve(&host);
            let _ = tx.send(result);
        })
        .is_err()
    {
        return Reach::Unknown;
    }
    let addrs = match rx.recv_timeout(resolve_budget) {
        Ok(Ok(addrs)) if !addrs.is_empty() => addrs,
        Ok(_) => return Reach::NoSuchHost,
        Err(_) => return Reach::Unknown,
    };
    let targets = addrs
        .iter()
        .take(4)
        .flat_map(|ip| [445, 139].map(|port| SocketAddr::new(*ip, port)))
        .collect::<Vec<_>>();
    let (done_tx, done_rx) = std::sync::mpsc::channel();
    let mut started = 0usize;
    for target in targets {
        let done_tx = done_tx.clone();
        if std::thread::Builder::new()
            .name("kite-net-probe".into())
            .spawn(move || {
                let connected = TcpStream::connect_timeout(&target, connect_timeout).is_ok();
                let _ = done_tx.send(connected);
            })
            .is_ok()
        {
            started += 1;
        }
    }
    drop(done_tx);
    if started == 0 {
        return Reach::Unknown;
    }
    let deadline = Instant::now() + connect_timeout + Duration::from_millis(200);
    for _ in 0..started {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            break;
        }
        match done_rx.recv_timeout(remaining) {
            Ok(true) => return Reach::Up,
            Ok(false) => {}
            Err(_) => break,
        }
    }
    Reach::Down
}

/// A friendly message for a definitely unreachable server, or `None` when it is usable.
pub fn describe_reach(reach: Reach, server: &str) -> Option<String> {
    match reach {
        Reach::NoSuchHost => Some(format!(
            "找不到网络服务器“{server}”，请检查名称或 DNS 设置。"
        )),
        Reach::Down => Some(format!(
            "无法连接到网络服务器“{server}”，服务器可能已离线或网络不可达。"
        )),
        Reach::Up | Reach::Unknown => None,
    }
}

/// Maps a network listing failure to a readable message and suggested action.
pub fn describe_io_error(error: &io::Error, network: bool) -> (String, FailKind) {
    #[cfg(target_os = "windows")]
    let code = error.raw_os_error().map(win32_code);
    #[cfg(not(target_os = "windows"))]
    let code: Option<i32> = None;

    match code {
        Some(53 | 59 | 64 | 121 | 1203 | 1222 | 1231 | 1232 | 1722 | 1726) => (
            "网络位置不可用，请检查服务器和网络连接。".to_string(),
            FailKind::Offline,
        ),
        Some(67) => ("找不到指定的网络共享。".to_string(), FailKind::Other),
        Some(1219) => (
            "已使用其他凭据连接到该服务器，请先断开现有连接。".to_string(),
            FailKind::Other,
        ),
        Some(86 | 1244 | 1326 | 1327 | 1330 | 1331 | 1909) => (
            "网络登录失败，请检查用户名、密码或账户状态。".to_string(),
            FailKind::NeedsLogin,
        ),
        Some(5) if network => (
            "访问被拒绝，该网络共享可能需要登录。".to_string(),
            FailKind::NeedsLogin,
        ),
        _ => (error.to_string(), FailKind::Other),
    }
}

fn unc_parts(path: &Path) -> Option<(String, String, String)> {
    let text = path.to_str()?;
    let rest = if text
        .get(..8)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case(r"\\?\UNC\"))
    {
        &text[8..]
    } else if let Some(rest) = text.strip_prefix(r"\\") {
        if rest.starts_with('?') || rest.starts_with('.') {
            return None;
        }
        rest
    } else {
        text.strip_prefix("//")?
    };
    let mut parts = rest.split(['\\', '/']);
    let server = parts.next().unwrap_or_default().to_string();
    let share = parts.next().unwrap_or_default().to_string();
    let tail = parts
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join("\\");
    Some((server, share, tail))
}

fn normalize_unc_path(path: &Path) -> Option<PathBuf> {
    let (server, share, tail) = unc_parts(path)?;
    if server.is_empty() {
        return None;
    }
    let mut text = format!(r"\\{server}");
    if !share.is_empty() {
        text.push('\\');
        text.push_str(&share);
    }
    if !tail.is_empty() {
        text.push('\\');
        text.push_str(&tail);
    }
    Some(PathBuf::from(text))
}

fn drive_letter_rest(path: &Path) -> Option<(char, &str)> {
    let text = path.to_str()?;
    let mut chars = text.chars();
    let letter = chars.next().filter(char::is_ascii_alphabetic)?;
    if chars.next()? != ':' {
        return None;
    }
    let rest = &text[2..];
    Some((letter, rest.trim_start_matches(['\\', '/'])))
}

#[cfg(target_os = "windows")]
mod platform {
    use super::{MappedDriveInfo, Share};
    use std::ffi::OsString;
    use std::io;
    use std::net::IpAddr;
    use std::os::windows::ffi::OsStringExt;
    use std::path::Path;
    use std::sync::Once;
    use windows::Win32::Foundation::{HWND, WIN32_ERROR};
    use windows::Win32::NetworkManagement::NetManagement::NetApiBufferFree;
    use windows::Win32::NetworkManagement::WNet::WNetGetConnectionW;
    use windows::Win32::Networking::WinSock::{
        ADDRINFOW, AF_INET, AF_INET6, FreeAddrInfoW, GetAddrInfoW, SOCKADDR_IN, SOCKADDR_IN6,
        WSADATA, WSAStartup,
    };
    use windows::Win32::Storage::FileSystem::{GetDriveTypeW, NetShareEnum, SHARE_INFO_1};
    use windows::core::{PCWSTR, PWSTR};

    const DRIVE_NO_ROOT_DIR: u32 = 1;
    const DRIVE_REMOTE: u32 = 4;
    const ERROR_CONNECTION_UNAVAIL: u32 = 1201;
    const MAX_PREFERRED_LENGTH: u32 = u32::MAX;
    const NERR_SUCCESS: u32 = 0;
    const ERROR_MORE_DATA: u32 = 234;

    fn wide(value: &str) -> Vec<u16> {
        value.encode_utf16().chain(std::iter::once(0)).collect()
    }

    fn drive_letter(path: &Path) -> Option<char> {
        let text = path.to_str()?;
        let mut chars = text.chars();
        let letter = chars.next().filter(char::is_ascii_alphabetic)?;
        (chars.next() == Some(':')).then_some(letter)
    }

    fn drive_target(letter: char) -> Option<(std::path::PathBuf, bool)> {
        let root = wide(&format!("{letter}:\\"));
        let drive_type = unsafe { GetDriveTypeW(PCWSTR(root.as_ptr())) };
        let connected = match drive_type {
            DRIVE_REMOTE => true,
            DRIVE_NO_ROOT_DIR => false,
            _ => return None,
        };
        let local = wide(&format!("{letter}:"));
        let mut buffer = vec![0u16; 1024];
        let mut len = buffer.len() as u32;
        let result = unsafe {
            WNetGetConnectionW(
                PCWSTR(local.as_ptr()),
                Some(PWSTR(buffer.as_mut_ptr())),
                &raw mut len,
            )
        };
        let expected = if connected {
            WIN32_ERROR(0)
        } else {
            WIN32_ERROR(ERROR_CONNECTION_UNAVAIL)
        };
        if result != expected {
            return None;
        }
        let end = buffer
            .iter()
            .position(|unit| *unit == 0)
            .unwrap_or(buffer.len());
        Some((
            std::path::PathBuf::from(OsString::from_wide(&buffer[..end])),
            connected,
        ))
    }

    fn explorer_custom_label(unc: &str) -> Option<String> {
        use winreg::RegKey;
        use winreg::enums::HKEY_CURRENT_USER;
        let path = format!(
            r"Software\Microsoft\Windows\CurrentVersion\Explorer\MountPoints2\{}",
            unc.replace('\\', "#")
        );
        let key = RegKey::predef(HKEY_CURRENT_USER).open_subkey(path).ok()?;
        let label = key.get_value::<String, _>("_LabelFromReg").ok()?;
        let label = label.trim();
        (!label.is_empty()).then(|| label.to_string())
    }

    pub(super) fn mapped_drive_info(path: &Path) -> Option<MappedDriveInfo> {
        let letter = drive_letter(path)?;
        let (unc, connected) = drive_target(letter)?;
        let custom = explorer_custom_label(&unc.to_string_lossy());
        let label = super::format_mapped_label(&unc.to_string_lossy(), custom.as_deref());
        Some(MappedDriveInfo {
            drive: letter,
            unc,
            label,
            connected,
        })
    }

    pub(super) fn reconnect_if_needed(path: &Path) -> Option<io::Result<()>> {
        let info = mapped_drive_info(path)?;
        if info.connected {
            return None;
        }
        windows_core::link!("mpr.dll" "system" fn WNetRestoreSingleConnectionW(
            hwnd: HWND,
            device: PCWSTR,
            use_ui: windows::core::BOOL
        ) -> u32);
        let device = wide(&format!("{}:", info.drive));
        let result = unsafe {
            WNetRestoreSingleConnectionW(HWND::default(), PCWSTR(device.as_ptr()), false.into())
        };
        if result == 0 {
            Some(Ok(()))
        } else {
            Some(Err(io::Error::from_raw_os_error(
                i32::try_from(result).unwrap_or(i32::MAX),
            )))
        }
    }

    pub(super) fn list_shares(server: &str) -> io::Result<Vec<Share>> {
        let name = wide(&format!(r"\\{server}"));
        let mut shares = Vec::new();
        let mut resume = 0u32;
        loop {
            let mut buffer: *mut u8 = std::ptr::null_mut();
            let mut read = 0u32;
            let mut total = 0u32;
            let status = unsafe {
                NetShareEnum(
                    PCWSTR(name.as_ptr()),
                    1,
                    &raw mut buffer,
                    MAX_PREFERRED_LENGTH,
                    &raw mut read,
                    &raw mut total,
                    Some(&raw mut resume),
                )
            };
            if status != NERR_SUCCESS && status != ERROR_MORE_DATA {
                if !buffer.is_null() {
                    unsafe {
                        let _ = NetApiBufferFree(Some(buffer.cast()));
                    }
                }
                return Err(io::Error::from_raw_os_error(
                    i32::try_from(status).unwrap_or(i32::MAX),
                ));
            }
            if !buffer.is_null() {
                #[allow(clippy::cast_ptr_alignment)]
                let records = unsafe {
                    std::slice::from_raw_parts(buffer.cast::<SHARE_INFO_1>(), read as usize)
                };
                for record in records {
                    if record.shi1_netname.is_null() {
                        continue;
                    }
                    let name = unsafe { record.shi1_netname.as_wide() };
                    shares.push(Share {
                        name: String::from_utf16_lossy(name),
                        kind: record.shi1_type.0,
                    });
                }
                unsafe {
                    let _ = NetApiBufferFree(Some(buffer.cast()));
                }
            }
            if status == NERR_SUCCESS || read == 0 {
                return Ok(shares);
            }
        }
    }

    pub(super) fn resolve(host: &str) -> io::Result<Vec<IpAddr>> {
        static STARTED: Once = Once::new();
        STARTED.call_once(|| {
            let mut data = WSADATA::default();
            let _ = unsafe { WSAStartup(0x0202, &raw mut data) };
        });
        let name = wide(host);
        let mut found: *mut ADDRINFOW = std::ptr::null_mut();
        let status =
            unsafe { GetAddrInfoW(PCWSTR(name.as_ptr()), PCWSTR::null(), None, &raw mut found) };
        if status != 0 {
            return Err(io::Error::from_raw_os_error(status));
        }
        let mut addresses = Vec::new();
        let mut current = found;
        while let Some(info) = unsafe { current.as_ref() } {
            if info.ai_family == i32::from(AF_INET.0) && !info.ai_addr.is_null() {
                let address = unsafe { info.ai_addr.cast::<SOCKADDR_IN>().read_unaligned() };
                let ip = unsafe { address.sin_addr.S_un.S_addr };
                addresses.push(IpAddr::from(ip.to_ne_bytes()));
            } else if info.ai_family == i32::from(AF_INET6.0) && !info.ai_addr.is_null() {
                let address = unsafe { info.ai_addr.cast::<SOCKADDR_IN6>().read_unaligned() };
                let ip = unsafe { address.sin6_addr.u.Byte };
                addresses.push(IpAddr::from(ip));
            }
            current = info.ai_next;
        }
        unsafe { FreeAddrInfoW(Some(found)) };
        Ok(addresses)
    }
}

#[cfg(not(target_os = "windows"))]
mod platform {
    use super::{MappedDriveInfo, Share};
    use std::io;
    use std::net::IpAddr;
    use std::path::Path;

    pub(super) fn mapped_drive_info(_path: &Path) -> Option<MappedDriveInfo> {
        None
    }

    pub(super) fn reconnect_if_needed(_path: &Path) -> Option<io::Result<()>> {
        None
    }

    pub(super) fn list_shares(_server: &str) -> io::Result<Vec<Share>> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "SMB share enumeration is only available on Windows",
        ))
    }

    pub(super) fn resolve(host: &str) -> io::Result<Vec<IpAddr>> {
        super::std_resolve(host)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bare_server_paths_are_recognized() {
        assert_eq!(bare_server(Path::new(r"\\192.0.2.10")), Some("192.0.2.10"));
        assert_eq!(bare_server(Path::new(r"\\nas\")), Some("nas"));
        assert_eq!(bare_server(Path::new(r"\\nas\share")), None);
        assert_eq!(bare_server(Path::new(r"\\?\C:\x")), None);
        assert_eq!(bare_server(Path::new(r"\\.")), None);
    }

    #[test]
    fn share_roots_and_servers_are_parsed_without_touching_network() {
        assert!(is_share_root(Path::new(r"\\nas\team")));
        assert!(is_share_root(Path::new(r"\\nas\team\")));
        assert!(!is_share_root(Path::new(r"\\nas\team\docs")));
        assert!(!is_share_root(Path::new(r"\\nas")));
        assert_eq!(
            server_of(Path::new(r"\\nas\team\docs")),
            Some("nas".to_string())
        );
        assert_eq!(
            share_root(Path::new(r"\\nas\team\docs")),
            Some(PathBuf::from(r"\\nas\team"))
        );
        assert_eq!(share_server(Path::new(r"\\nas")), Some("nas"));
        assert_eq!(share_server(Path::new(r"\\wsl$\Ubuntu")), None);
        assert_eq!(share_server(Path::new(r"\\nas@SSL")), None);
    }

    #[test]
    fn visible_share_entries_drop_admin_and_non_disk_entries() {
        let shares = vec![
            Share {
                name: "team".into(),
                kind: STYPE_DISKTREE,
            },
            Share {
                name: "C$".into(),
                kind: STYPE_DISKTREE | STYPE_SPECIAL,
            },
            Share {
                name: "IPC$".into(),
                kind: STYPE_IPC | STYPE_SPECIAL,
            },
            Share {
                name: "Printer".into(),
                kind: STYPE_PRINTQ,
            },
        ];
        let entries = share_entries("nas", &shares);
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].name, "team");
        assert_eq!(entries[0].path, PathBuf::from(r"\\nas\team"));
    }

    #[test]
    fn mapped_labels_match_explorer() {
        assert_eq!(
            format_mapped_label(r"\\10.16.20.142\dad", None).as_deref(),
            Some(r"dad (\\10.16.20.142)")
        );
        assert_eq!(
            format_mapped_label(r"\\nas\share\sub\", None).as_deref(),
            Some(r"sub (\\nas\share)")
        );
        assert_eq!(
            format_mapped_label(r"\\nas\share", Some("  Photos ")).as_deref(),
            Some("Photos")
        );
        assert_eq!(format_mapped_label(r"\\nas", None), None);
    }

    #[test]
    fn tcp_reach_honours_the_resolver() {
        fn no_host(_: &str) -> io::Result<Vec<IpAddr>> {
            Err(io::Error::from(io::ErrorKind::NotFound))
        }
        assert_eq!(
            tcp_reach_with(
                "missing.invalid",
                no_host,
                Duration::from_millis(50),
                Duration::from_millis(50)
            ),
            Reach::NoSuchHost
        );
        assert_eq!(Reach::Down.as_str(), "down");
    }
}
