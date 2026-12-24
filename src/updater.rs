use std::collections::VecDeque;
use std::convert::Infallible;
use std::fs::{self, File, OpenOptions};
use std::io::{Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use semver::Version;
use serde::Deserialize;
use sha2::{Digest, Sha256};

const RELEASE_API_URL: &str = "https://api.github.com/repos/Nea541/Kite/releases/latest";
const LATEST_RELEASE_PAGE_URL: &str = "https://github.com/Nea541/Kite/releases/latest";
const MAIN_MANIFEST_URL: &str = "https://raw.githubusercontent.com/Nea541/Kite/main/Cargo.toml";
const RELEASE_DOWNLOAD_PREFIX: &str = "https://github.com/Nea541/Kite/releases/download/";
const LEGACY_RELEASE_DOWNLOAD_PREFIX: &str = "https://github.com/wyz541/kite/releases/download/";
const MAX_RELEASE_JSON_BYTES: u64 = 1024 * 1024;
const MAX_MANIFEST_BYTES: u64 = 128 * 1024;
const MAX_UPDATE_BYTES: u64 = 256 * 1024 * 1024;
const SHA256_READ_CHUNK_BYTES: usize = 1024 * 1024;
const SHA256_RECEIPT_CAPACITY: usize = 64;
#[cfg(test)]
static FULL_SHA256_COMPUTATIONS: AtomicU64 = AtomicU64::new(0);
const DOWNLOAD_RETRY_DELAYS: [Duration; 4] = [
    Duration::from_millis(300),
    Duration::from_millis(900),
    Duration::from_millis(1_800),
    Duration::from_millis(3_000),
];
const USER_AGENT: &str = concat!(
    "Kite/",
    env!("KITE_BUILD_VERSION"),
    " (+https://github.com/Nea541/Kite)"
);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UpdateInfo {
    pub current_version: String,
    pub latest_version: String,
    pub update_available: bool,
    pub release_name: String,
    pub release_url: String,
    pub release_notes: String,
    pub published_at: Option<String>,
    pub asset_name: String,
    pub asset_url: String,
    pub asset_sha256: String,
    pub asset_size: u64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct UpdateDownloadProgress {
    pub downloaded_bytes: u64,
    pub total_bytes: u64,
    pub active: bool,
}

impl UpdateDownloadProgress {
    pub fn fraction(&self) -> Option<f64> {
        if self.total_bytes == 0 {
            return None;
        }
        Some(
            (self.downloaded_bytes.min(self.total_bytes) as f64 / self.total_bytes as f64)
                .clamp(0.0, 1.0),
        )
    }
}

impl UpdateInfo {
    pub fn download(&self) -> Result<PathBuf, String> {
        download_update(self)
    }
}

static DOWNLOAD_PROGRESS_ACTIVE: AtomicBool = AtomicBool::new(false);
static DOWNLOAD_PROGRESS_DOWNLOADED: AtomicU64 = AtomicU64::new(0);
static DOWNLOAD_PROGRESS_TOTAL: AtomicU64 = AtomicU64::new(0);

struct DownloadProgressGuard;

impl Drop for DownloadProgressGuard {
    fn drop(&mut self) {
        DOWNLOAD_PROGRESS_ACTIVE.store(false, Ordering::Relaxed);
    }
}

fn start_download_progress(total_bytes: u64) {
    DOWNLOAD_PROGRESS_TOTAL.store(total_bytes, Ordering::Relaxed);
    DOWNLOAD_PROGRESS_DOWNLOADED.store(0, Ordering::Relaxed);
    DOWNLOAD_PROGRESS_ACTIVE.store(true, Ordering::Relaxed);
}

fn publish_download_progress(downloaded_bytes: u64, total_bytes: u64) {
    DOWNLOAD_PROGRESS_TOTAL.store(total_bytes, Ordering::Relaxed);
    DOWNLOAD_PROGRESS_DOWNLOADED.store(downloaded_bytes, Ordering::Relaxed);
}

pub fn download_progress() -> UpdateDownloadProgress {
    UpdateDownloadProgress {
        downloaded_bytes: DOWNLOAD_PROGRESS_DOWNLOADED.load(Ordering::Relaxed),
        total_bytes: DOWNLOAD_PROGRESS_TOTAL.load(Ordering::Relaxed),
        active: DOWNLOAD_PROGRESS_ACTIVE.load(Ordering::Relaxed),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[allow(dead_code)]
enum UpdateTarget {
    #[cfg_attr(not(target_os = "windows"), allow(dead_code))]
    WindowsX64,
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    MacOSArm64,
}

#[derive(Debug, Deserialize)]
struct GithubRelease {
    tag_name: String,
    name: Option<String>,
    html_url: String,
    body: Option<String>,
    published_at: Option<String>,
    draft: bool,
    prerelease: bool,
    assets: Vec<GithubAsset>,
}

#[derive(Debug, Deserialize)]
struct GithubAsset {
    name: String,
    size: u64,
    digest: Option<String>,
    browser_download_url: String,
}

pub fn current_version() -> &'static str {
    crate::build_info::VERSION
}

pub fn check_for_update() -> Result<UpdateInfo, String> {
    let current = Version::parse(current_version())
        .map_err(|error| format!("无法读取当前 Kite 版本：{error}"))?;
    let target = current_target()?;
    check_release_update(
        &current,
        target,
        fetch_api_release(),
        fetch_redirected_release,
        || fetch_main_manifest_version().ok(),
    )
}

fn check_release_update(
    current: &Version,
    target: UpdateTarget,
    api_release: Result<GithubRelease, String>,
    fallback_release: impl FnOnce() -> Result<GithubRelease, String>,
    manifest_version: impl FnOnce() -> Option<Version>,
) -> Result<UpdateInfo, String> {
    let api_error = match api_release.and_then(|release| resolve_release(release, current, target))
    {
        Ok(update) => return Ok(update),
        Err(error) => error,
    };
    match fallback_release().and_then(|release| resolve_release(release, current, target)) {
        Ok(update) => Ok(update),
        Err(fallback_error) => {
            eprintln!("Kite update lookup failed. API: {api_error}. Fallback: {fallback_error}");
            Err(update_check_failure_message(manifest_version().as_ref()))
        }
    }
}

fn update_check_failure_message(latest: Option<&Version>) -> String {
    match latest {
        Some(latest) => format!(
            "检测到 Kite {latest}，但 GitHub 暂时无法提供自动更新信息。请稍后重试，或前往 GitHub Releases 手动下载。"
        ),
        None => "GitHub 暂时无法提供更新信息。请检查网络或代理设置后重试，或前往 GitHub Releases 手动下载。"
            .to_string(),
    }
}

fn fetch_main_manifest_version() -> Result<Version, String> {
    let bytes = http_get_bytes(
        MAIN_MANIFEST_URL,
        "text/plain",
        MAX_MANIFEST_BYTES,
        "Kite 主分支版本",
    )?;
    let manifest = std::str::from_utf8(&bytes)
        .map_err(|error| format!("Kite 主分支 Cargo.toml 不是 UTF-8：{error}"))?;
    parse_package_version(manifest)
}

fn parse_package_version(manifest: &str) -> Result<Version, String> {
    let mut in_package = false;
    for line in manifest.lines() {
        let line = line.split('#').next().unwrap_or_default().trim();
        if line.is_empty() {
            continue;
        }
        if line.starts_with('[') {
            if in_package {
                break;
            }
            in_package = line == "[package]";
            continue;
        }
        if !in_package {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        if key.trim() != "version" {
            continue;
        }
        let value = value.trim().trim_matches('"');
        return Version::parse(value)
            .map_err(|error| format!("Kite 主分支 Cargo.toml 版本无效：{error}"));
    }
    Err("Kite 主分支 Cargo.toml 缺少 package.version".to_string())
}

#[cfg(test)]
fn fetch_latest_release() -> Result<GithubRelease, String> {
    match fetch_api_release() {
        Ok(release) => Ok(release),
        Err(api_error) => fetch_redirected_release().map_err(|fallback_error| {
            format!("无法读取 GitHub Release。API：{api_error}。回退：{fallback_error}")
        }),
    }
}

fn fetch_api_release() -> Result<GithubRelease, String> {
    let bytes = http_get_bytes(
        RELEASE_API_URL,
        "application/vnd.github+json",
        MAX_RELEASE_JSON_BYTES,
        "GitHub Release API",
    )?;
    serde_json::from_slice(&bytes).map_err(|error| format!("无法解析 GitHub Release：{error}"))
}

fn fetch_redirected_release() -> Result<GithubRelease, String> {
    let response = http_get_response(
        LATEST_RELEASE_PAGE_URL,
        "text/html",
        "GitHub 最新 Release 页面",
    )?;
    let final_url = response.get_url().to_string();
    drop(response);
    let tag = final_url
        .trim_end_matches('/')
        .rsplit('/')
        .next()
        .filter(|value| value.starts_with('v') || value.starts_with('V'))
        .ok_or_else(|| "无法从 GitHub 跳转地址读取 Release 版本".to_string())?;
    parse_release_version(tag)?;

    let checksum_url = format!("{RELEASE_DOWNLOAD_PREFIX}{tag}/SHA256SUMS.txt");
    validate_asset_url(&checksum_url)?;
    let bytes = http_get_bytes(
        &checksum_url,
        "text/plain",
        MAX_RELEASE_JSON_BYTES,
        "GitHub Release 校验文件",
    )?;
    let checksums = String::from_utf8(bytes)
        .map_err(|error| format!("GitHub Release 校验文件不是 UTF-8：{error}"))?;
    let assets = redirected_release_assets(tag, &checksums);
    if assets.is_empty() {
        return Err("GitHub Release 校验文件没有支持平台的更新包".to_string());
    }
    Ok(GithubRelease {
        tag_name: tag.to_string(),
        name: Some(format!("Kite {tag}")),
        html_url: format!("https://github.com/Nea541/Kite/releases/tag/{tag}"),
        body: Some("GitHub Release 未提供可读取的更新说明。".to_string()),
        published_at: None,
        draft: false,
        prerelease: false,
        assets,
    })
}

fn redirected_release_assets(tag: &str, checksums: &str) -> Vec<GithubAsset> {
    let mut assets = Vec::new();
    for name in [
        "Kite.exe".to_string(),
        format!("Kite-{tag}-windows-x64.zip"),
        format!("Kite-{tag}-macOS-arm64.zip"),
    ] {
        if let Some(hash) = checksum_for(checksums, &name) {
            assets.push(GithubAsset {
                name: name.clone(),
                size: 0,
                digest: Some(format!("sha256:{hash}")),
                browser_download_url: format!("{RELEASE_DOWNLOAD_PREFIX}{tag}/{name}"),
            });
        }
    }
    assets
}

fn http_get_bytes(url: &str, accept: &str, limit: u64, context: &str) -> Result<Vec<u8>, String> {
    let response = http_get_response(url, accept, context)?;
    let mut reader = response.into_reader().take(limit + 1);
    let mut bytes = Vec::new();
    reader
        .read_to_end(&mut bytes)
        .map_err(|error| format!("无法读取{context}：{error}"))?;
    if bytes.len() as u64 > limit {
        return Err(format!("{context}超过大小限制"));
    }
    Ok(bytes)
}

fn http_get_response(url: &str, accept: &str, context: &str) -> Result<ureq::Response, String> {
    let mut last_error = None;
    for agent in request_agents() {
        match agent
            .get(url)
            .set("Accept", accept)
            .set("X-GitHub-Api-Version", "2022-11-28")
            .set("User-Agent", USER_AGENT)
            .call()
        {
            Ok(response) => return Ok(response),
            Err(error) => last_error = Some(error.to_string()),
        }
    }
    Err(format!(
        "无法连接{context}：{}",
        last_error.unwrap_or_else(|| "没有可用的网络连接".to_string())
    ))
}

fn checksum_for(checksums: &str, asset_name: &str) -> Option<String> {
    checksums.lines().find_map(|line| {
        let mut parts = line.split_whitespace();
        let hash = parts.next()?;
        let name = parts.next()?.trim_start_matches('*');
        (name == asset_name).then(|| hash.to_string())
    })
}

fn resolve_release(
    release: GithubRelease,
    current: &Version,
    target: UpdateTarget,
) -> Result<UpdateInfo, String> {
    if release.draft || release.prerelease {
        return Err("GitHub 最新 Release 不是稳定版本".to_string());
    }
    let latest = parse_release_version(&release.tag_name)?;
    let update_available = latest > *current;
    let mut info = UpdateInfo {
        current_version: current.to_string(),
        latest_version: latest.to_string(),
        update_available,
        release_name: release
            .name
            .filter(|name| !name.trim().is_empty())
            .unwrap_or_else(|| release.tag_name.clone()),
        release_url: release.html_url,
        release_notes: release.body.unwrap_or_default(),
        published_at: release.published_at,
        asset_name: String::new(),
        asset_url: String::new(),
        asset_sha256: String::new(),
        asset_size: 0,
    };
    if !update_available {
        return Ok(info);
    }

    let asset = release
        .assets
        .iter()
        .find(|asset| asset_matches_target(&asset.name, target))
        .ok_or_else(|| format!("Release {} 不包含当前平台的更新包", latest))?;
    validate_asset_name(&asset.name)?;
    validate_asset_url(&asset.browser_download_url)?;
    if asset.size > MAX_UPDATE_BYTES {
        return Err("更新包大小无效".to_string());
    }
    let digest = asset
        .digest
        .as_deref()
        .ok_or_else(|| "更新包缺少 SHA-256 摘要".to_string())?;
    let digest = parse_sha256(digest)?;

    info.asset_name = asset.name.clone();
    info.asset_url = asset.browser_download_url.clone();
    info.asset_sha256 = digest;
    info.asset_size = asset.size;
    Ok(info)
}

pub(crate) fn parse_release_version(tag: &str) -> Result<Version, String> {
    let trimmed = tag.trim();
    let value = trimmed
        .strip_prefix('v')
        .or_else(|| trimmed.strip_prefix('V'))
        .unwrap_or(trimmed);
    Version::parse(value).map_err(|error| format!("无法解析 Release 版本“{tag}”：{error}"))
}

fn current_target() -> Result<UpdateTarget, String> {
    #[cfg(all(target_os = "windows", target_arch = "x86_64"))]
    {
        return Ok(UpdateTarget::WindowsX64);
    }
    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    {
        return Ok(UpdateTarget::MacOSArm64);
    }
    #[allow(unreachable_code)]
    Err("Kite 更新暂不支持当前平台".to_string())
}

fn asset_matches_target(name: &str, target: UpdateTarget) -> bool {
    match target {
        UpdateTarget::WindowsX64 => {
            let lower = name.to_ascii_lowercase();
            lower.starts_with("kite-v") && lower.ends_with("windows-x64.zip")
        }
        UpdateTarget::MacOSArm64 => {
            let lower = name.to_ascii_lowercase();
            lower.starts_with("kite-v") && lower.ends_with("macos-arm64.zip")
        }
    }
}

pub(crate) fn validate_asset_name(name: &str) -> Result<(), String> {
    if name.is_empty()
        || Path::new(name).file_name().and_then(|value| value.to_str()) != Some(name)
        || name.contains('/')
        || name.contains('\\')
    {
        return Err("更新包名称无效".to_string());
    }
    Ok(())
}

fn validate_asset_url(url: &str) -> Result<(), String> {
    let prefix_ok = [RELEASE_DOWNLOAD_PREFIX, LEGACY_RELEASE_DOWNLOAD_PREFIX]
        .iter()
        .any(|prefix| {
            url.get(..prefix.len())
                .is_some_and(|head| head.eq_ignore_ascii_case(prefix))
        });
    if !prefix_ok || url.contains(char::is_whitespace) {
        return Err("更新包地址不在 Kite Release 中".to_string());
    }
    Ok(())
}

pub(crate) fn parse_sha256(value: &str) -> Result<String, String> {
    let value = value.strip_prefix("sha256:").unwrap_or(value).trim();
    if value.len() != 64 || !value.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err("更新包 SHA-256 摘要无效".to_string());
    }
    Ok(value.to_ascii_lowercase())
}

pub(crate) fn update_agent_with_https(proxy: Option<&str>, https_only: bool) -> ureq::Agent {
    let mut builder = ureq::AgentBuilder::new()
        .https_only(https_only)
        .timeout_connect(Duration::from_secs(10))
        .timeout_read(Duration::from_secs(60))
        .timeout_write(Duration::from_secs(60));
    if let Some(proxy) = proxy
        && let Ok(proxy) = ureq::Proxy::new(proxy)
    {
        builder = builder.proxy(proxy);
    }
    builder.build()
}

fn request_agents() -> Vec<ureq::Agent> {
    request_agents_for(true)
}

pub(crate) fn request_agents_for(https_only: bool) -> Vec<ureq::Agent> {
    let mut agents = configured_proxy_urls()
        .into_iter()
        .map(|proxy| update_agent_with_https(Some(&proxy), https_only))
        .collect::<Vec<_>>();
    agents.push(update_agent_with_https(None, https_only));
    agents
}

fn configured_proxy_urls() -> Vec<String> {
    let mut proxies = Vec::new();
    for name in [
        "ALL_PROXY",
        "all_proxy",
        "HTTPS_PROXY",
        "https_proxy",
        "HTTP_PROXY",
        "http_proxy",
    ] {
        if let Ok(value) = std::env::var(name) {
            let value = value.trim();
            if !value.is_empty() && !proxies.iter().any(|proxy| proxy == value) {
                proxies.push(value.to_string());
            }
        }
    }
    #[cfg(target_os = "windows")]
    if let Some(proxy) = windows_system_proxy_url()
        && !proxies.iter().any(|value| value == &proxy)
    {
        proxies.push(proxy);
    }
    #[cfg(target_os = "macos")]
    if let Some(proxy) = macos_system_proxy_url()
        && !proxies.iter().any(|value| value == &proxy)
    {
        proxies.push(proxy);
    }
    proxies
}

#[cfg(target_os = "windows")]
fn windows_system_proxy_url() -> Option<String> {
    use winreg::RegKey;
    use winreg::enums::HKEY_CURRENT_USER;

    let settings = RegKey::predef(HKEY_CURRENT_USER)
        .open_subkey(r"Software\Microsoft\Windows\CurrentVersion\Internet Settings")
        .ok()?;
    let enabled: u32 = settings.get_value("ProxyEnable").ok()?;
    if enabled == 0 {
        return None;
    }
    let server: String = settings.get_value("ProxyServer").ok()?;
    parse_windows_proxy_server(&server)
}

#[cfg(target_os = "windows")]
fn parse_windows_proxy_server(value: &str) -> Option<String> {
    let value = value.trim();
    if value.is_empty() {
        return None;
    }
    if !value.contains('=') {
        return Some(proxy_url("http", value));
    }

    let mut http = None;
    let mut socks = None;
    for entry in value.split(';') {
        let Some((scheme, address)) = entry.split_once('=') else {
            continue;
        };
        let address = address.trim();
        if address.is_empty() {
            continue;
        }
        match scheme.trim().to_ascii_lowercase().as_str() {
            "https" => return Some(proxy_url("https", address)),
            "http" => http = Some(proxy_url("http", address)),
            "socks" | "socks5" => socks = Some(proxy_url("socks5", address)),
            _ => {}
        }
    }
    http.or(socks)
}

#[cfg(target_os = "windows")]
fn proxy_url(scheme: &str, address: &str) -> String {
    if address.contains("://") {
        address.to_string()
    } else {
        format!("{scheme}://{address}")
    }
}

#[cfg(target_os = "macos")]
fn macos_system_proxy_url() -> Option<String> {
    let output = std::process::Command::new("/usr/sbin/scutil")
        .arg("--proxy")
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    parse_macos_system_proxy(&String::from_utf8_lossy(&output.stdout))
}

#[cfg(any(target_os = "macos", test))]
fn parse_macos_system_proxy(value: &str) -> Option<String> {
    for (enable_key, host_key, port_key, scheme) in [
        ("HTTPSEnable", "HTTPSProxy", "HTTPSPort", "http"),
        ("HTTPEnable", "HTTPProxy", "HTTPPort", "http"),
        ("SOCKSEnable", "SOCKSProxy", "SOCKSPort", "socks5"),
    ] {
        if macos_proxy_field(value, enable_key) != Some("1") {
            continue;
        }
        let Some(host) = macos_proxy_field(value, host_key) else {
            continue;
        };
        let Some(port) = macos_proxy_field(value, port_key) else {
            continue;
        };
        if let Some(url) = proxy_url_with_port(scheme, host, port) {
            return Some(url);
        }
    }
    None
}

#[cfg(any(target_os = "macos", test))]
fn macos_proxy_field<'a>(value: &'a str, key: &str) -> Option<&'a str> {
    value.lines().find_map(|line| {
        let (candidate, field_value) = line.split_once(':')?;
        (candidate.trim() == key)
            .then(|| field_value.trim().trim_matches('"'))
            .filter(|field_value| !field_value.is_empty())
    })
}

#[cfg(any(target_os = "macos", test))]
fn proxy_url_with_port(scheme: &str, host: &str, port: &str) -> Option<String> {
    let port = port.parse::<u16>().ok()?;
    let host = if host.contains(':') && !host.starts_with('[') {
        format!("[{host}]")
    } else {
        host.to_string()
    };
    Some(format!("{scheme}://{host}:{port}"))
}

fn retryable_status(status: u16) -> bool {
    matches!(status, 403 | 408 | 425 | 429 | 500 | 502 | 503 | 504)
}

#[derive(Debug)]
enum DownloadAttemptError {
    Local(String),
    Rejected(String),
    Transient(String),
    Integrity(String),
}

impl DownloadAttemptError {
    fn detail(&self) -> &str {
        match self {
            Self::Local(detail)
            | Self::Rejected(detail)
            | Self::Transient(detail)
            | Self::Integrity(detail) => detail,
        }
    }

    fn should_retry(&self) -> bool {
        matches!(self, Self::Transient(_) | Self::Integrity(_))
    }
}

fn download_once(
    info: &UpdateInfo,
    partial: &Path,
    agent: &ureq::Agent,
) -> Result<(), DownloadAttemptError> {
    let mut resume_offset = fs::metadata(partial)
        .map(|metadata| metadata.len())
        .unwrap_or_default();
    if info.asset_size > 0 && resume_offset >= info.asset_size {
        fs::remove_file(partial)
            .map_err(|error| DownloadAttemptError::Local(format!("无法重置更新文件：{error}")))?;
        resume_offset = 0;
    }

    let mut request = agent
        .get(&info.asset_url)
        .set("Accept", "application/octet-stream")
        .set("User-Agent", USER_AGENT);
    if resume_offset > 0 {
        request = request.set("Range", &format!("bytes={resume_offset}-"));
    }
    let response = request.call().map_err(|error| match error {
        ureq::Error::Status(416, _) => DownloadAttemptError::Integrity(error.to_string()),
        ureq::Error::Status(status, _) if retryable_status(status) => {
            DownloadAttemptError::Transient(error.to_string())
        }
        ureq::Error::Status(_, _) => DownloadAttemptError::Rejected(error.to_string()),
        ureq::Error::Transport(_) => DownloadAttemptError::Transient(error.to_string()),
    })?;

    let append = response.status() == 206
        && content_range_start(response.header("Content-Range")) == Some(resume_offset);
    if !append {
        resume_offset = 0;
    }
    let content_length = response
        .header("Content-Length")
        .and_then(|value| value.parse::<u64>().ok())
        .unwrap_or_default();
    let total_bytes = if info.asset_size > 0 {
        info.asset_size
    } else {
        resume_offset.saturating_add(content_length)
    };
    if total_bytes > MAX_UPDATE_BYTES {
        return Err(DownloadAttemptError::Integrity(
            "更新包大小无效".to_string(),
        ));
    }
    publish_download_progress(resume_offset, total_bytes);

    let mut reader = response.into_reader().take(MAX_UPDATE_BYTES + 1);
    let mut file = if append {
        OpenOptions::new()
            .append(true)
            .create(true)
            .open(partial)
            .map_err(|error| DownloadAttemptError::Local(format!("无法打开更新文件：{error}")))?
    } else {
        OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .open(partial)
            .map_err(|error| DownloadAttemptError::Local(format!("无法创建更新文件：{error}")))?
    };
    let mut total = resume_offset;
    let mut buffer = [0u8; 64 * 1024];
    loop {
        let count = match reader.read(&mut buffer) {
            Ok(count) => count,
            Err(error) => {
                let _ = file.flush();
                return Err(DownloadAttemptError::Transient(format!(
                    "无法读取更新文件：{error}"
                )));
            }
        };
        if count == 0 {
            break;
        }
        total = total.saturating_add(count as u64);
        if total > MAX_UPDATE_BYTES {
            drop(file);
            return Err(DownloadAttemptError::Integrity(
                "更新文件超过大小限制".to_string(),
            ));
        }
        file.write_all(&buffer[..count])
            .map_err(|error| DownloadAttemptError::Local(format!("无法写入更新文件：{error}")))?;
        publish_download_progress(total, total_bytes);
    }
    file.flush()
        .map_err(|error| DownloadAttemptError::Local(format!("无法写入更新文件：{error}")))?;
    file.sync_all()
        .map_err(|error| DownloadAttemptError::Local(format!("无法保存更新文件：{error}")))?;
    drop(file);
    publish_download_progress(total, total_bytes);

    if info.asset_size > 0 && total != info.asset_size {
        return Err(DownloadAttemptError::Integrity(format!(
            "更新文件大小不匹配：期望 {}，实际 {total}",
            info.asset_size
        )));
    }
    let actual_hash = sha256_file(partial).map_err(DownloadAttemptError::Local)?;
    if actual_hash != info.asset_sha256 {
        return Err(DownloadAttemptError::Integrity(
            "更新文件 SHA-256 校验失败".to_string(),
        ));
    }
    Ok(())
}

fn content_range_start(value: Option<&str>) -> Option<u64> {
    value?
        .strip_prefix("bytes ")?
        .split_once('-')?
        .0
        .parse()
        .ok()
}

fn download_failure_message(version: &str) -> String {
    format!(
        "无法下载 Kite {version} 更新。请检查网络或系统代理设置后重试，或前往 GitHub Releases 手动下载。"
    )
}

fn integrity_failure_message(version: &str) -> String {
    format!("下载的 Kite {version} 更新包校验失败。请稍后重试，或前往 GitHub Releases 手动下载。")
}

fn append_update_diagnostic(directory: &Path, message: &str) {
    let log = directory.parent().unwrap_or(directory).join("update.log");
    let timestamp = chrono::Utc::now().to_rfc3339();
    if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(log) {
        let _ = writeln!(file, "[{timestamp}] {message}");
    }
}

pub fn download_update(info: &UpdateInfo) -> Result<PathBuf, String> {
    validate_asset_name(&info.asset_name)?;
    validate_asset_url(&info.asset_url)?;
    let expected_hash = parse_sha256(&info.asset_sha256)?;
    if info.asset_size > MAX_UPDATE_BYTES {
        return Err("更新包大小无效".to_string());
    }

    start_download_progress(info.asset_size);
    let _progress_guard = DownloadProgressGuard;

    let version = parse_release_version(&info.latest_version)?.to_string();
    let directory = dirs::data_local_dir()
        .or_else(dirs::cache_dir)
        .unwrap_or_else(std::env::temp_dir)
        .join("Kite")
        .join("updates")
        .join(version);
    fs::create_dir_all(&directory).map_err(|error| format!("无法创建更新目录：{error}"))?;
    let destination = directory.join(&info.asset_name);
    if destination.is_file()
        && destination.metadata().map(|meta| meta.len()).ok() == Some(info.asset_size)
        && sha256_file(&destination)? == expected_hash
    {
        publish_download_progress(info.asset_size, info.asset_size);
        return Ok(destination);
    }

    let partial = destination.with_extension("part");
    let agents = request_agents();
    let mut last_error = None;
    let mut integrity_failed = false;
    for pass in 0..=DOWNLOAD_RETRY_DELAYS.len() {
        if pass > 0 {
            std::thread::sleep(DOWNLOAD_RETRY_DELAYS[pass - 1]);
        }
        let mut retry_recommended = false;
        let mut downloaded = false;
        for agent in &agents {
            start_download_progress(info.asset_size);
            match download_once(info, &partial, agent) {
                Ok(()) => {
                    downloaded = true;
                    break;
                }
                Err(DownloadAttemptError::Local(detail)) => {
                    let _ = fs::remove_file(&partial);
                    return Err(detail);
                }
                Err(error) => {
                    retry_recommended |= error.should_retry();
                    if matches!(error, DownloadAttemptError::Integrity(_)) {
                        integrity_failed = true;
                        let _ = fs::remove_file(&partial);
                    }
                    last_error = Some(error.detail().to_string());
                }
            }
        }
        if downloaded {
            break;
        }
        if !retry_recommended {
            break;
        }
    }

    if !partial.is_file() {
        let _ = fs::remove_file(&partial);
        let detail = last_error.unwrap_or_else(|| "所有下载连接均未返回更新文件".to_string());
        append_update_diagnostic(
            &directory,
            &format!("Kite update download failed: {detail}"),
        );
        eprintln!("Kite update download failed: {detail}");
        return Err(if integrity_failed {
            integrity_failure_message(&info.latest_version)
        } else {
            download_failure_message(&info.latest_version)
        });
    }
    if destination.exists() {
        fs::remove_file(&destination).map_err(|error| format!("无法替换旧更新文件：{error}"))?;
    }
    fs::rename(&partial, &destination).map_err(|error| format!("无法保存更新文件：{error}"))?;
    Ok(destination)
}

#[cfg(feature = "performance")]
pub fn sha256_file_for_performance(path: &Path) -> Result<String, String> {
    sha256_file(path)
}

pub(crate) fn sha256_file(path: &Path) -> Result<String, String> {
    sha256_file_with_checkpoint(path, || Ok::<(), Infallible>(())).map_err(|error| match error {
        Sha256FileError::Io(detail) => detail,
        Sha256FileError::Changed => "更新文件在 SHA-256 校验期间发生变化".to_string(),
        Sha256FileError::Checkpoint(never) => match never {},
    })
}

#[derive(Debug)]
pub(crate) enum Sha256FileError<E> {
    Io(String),
    Changed,
    Checkpoint(E),
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct Sha256FileIdentity {
    len: u64,
    #[cfg(unix)]
    dev: u64,
    #[cfg(unix)]
    ino: u64,
    #[cfg(unix)]
    mtime: i64,
    #[cfg(unix)]
    mtime_nsec: i64,
    #[cfg(unix)]
    ctime: i64,
    #[cfg(unix)]
    ctime_nsec: i64,
    #[cfg(windows)]
    volume_serial: Option<u32>,
    #[cfg(windows)]
    file_index: Option<u64>,
    #[cfg(windows)]
    creation_time: u64,
    #[cfg(windows)]
    last_write_time: u64,
    #[cfg(windows)]
    file_attributes: u32,
    #[cfg(not(any(unix, windows)))]
    modified_ns: Option<u128>,
}

impl Sha256FileIdentity {
    fn from_path(path: &Path, metadata: &fs::Metadata) -> Self {
        #[cfg(windows)]
        let windows_id = crate::platform::windows_file_id(path);
        #[cfg(not(windows))]
        let _ = path;
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt as _;

            Self {
                len: metadata.len(),
                dev: metadata.dev(),
                ino: metadata.ino(),
                mtime: metadata.mtime(),
                mtime_nsec: metadata.mtime_nsec(),
                ctime: metadata.ctime(),
                ctime_nsec: metadata.ctime_nsec(),
            }
        }
        #[cfg(windows)]
        {
            use std::os::windows::fs::MetadataExt as _;

            Self {
                len: metadata.len(),
                volume_serial: windows_id.map(|identity| identity.volume_serial_number),
                file_index: windows_id.map(|identity| identity.file_index),
                creation_time: metadata.creation_time(),
                last_write_time: metadata.last_write_time(),
                file_attributes: metadata.file_attributes(),
            }
        }
        #[cfg(not(any(unix, windows)))]
        {
            Self {
                len: metadata.len(),
                modified_ns: metadata.modified().ok().and_then(|modified| {
                    modified
                        .duration_since(std::time::UNIX_EPOCH)
                        .ok()
                        .map(|duration| duration.as_nanos())
                }),
            }
        }
    }
}

#[derive(Default)]
struct Sha256ReceiptCache {
    entries: VecDeque<(Sha256FileIdentity, String)>,
}

fn sha256_receipt_cache() -> &'static Mutex<Sha256ReceiptCache> {
    static CACHE: OnceLock<Mutex<Sha256ReceiptCache>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(Sha256ReceiptCache::default()))
}

fn cached_sha256_receipt(identity: &Sha256FileIdentity) -> Option<String> {
    let mut cache = sha256_receipt_cache().lock().ok()?;
    let index = cache
        .entries
        .iter()
        .position(|(cached_identity, _)| cached_identity == identity)?;
    let entry = cache.entries.remove(index)?;
    let digest = entry.1.clone();
    cache.entries.push_back(entry);
    Some(digest)
}

fn store_sha256_receipt(identity: Sha256FileIdentity, digest: &str) {
    let Ok(mut cache) = sha256_receipt_cache().lock() else {
        return;
    };
    cache
        .entries
        .retain(|(cached_identity, _)| cached_identity != &identity);
    cache.entries.push_back((identity, digest.to_string()));
    while cache.entries.len() > SHA256_RECEIPT_CAPACITY {
        cache.entries.pop_front();
    }
}

fn sha256_identity_at_path(path: &Path) -> Result<Sha256FileIdentity, String> {
    fs::metadata(path)
        .map(|metadata| Sha256FileIdentity::from_path(path, &metadata))
        .map_err(|error| format!("无法复核更新文件路径身份 {}：{error}", path.display()))
}

#[cfg(test)]
fn full_sha256_computations() -> u64 {
    FULL_SHA256_COMPUTATIONS.load(Ordering::Relaxed)
}

#[cfg(test)]
fn record_full_sha256_computation() {
    FULL_SHA256_COMPUTATIONS.fetch_add(1, Ordering::Relaxed);
}

pub(crate) fn sha256_file_with_checkpoint<E>(
    path: &Path,
    mut checkpoint: impl FnMut() -> Result<(), E>,
) -> Result<String, Sha256FileError<E>> {
    checkpoint().map_err(Sha256FileError::Checkpoint)?;
    let file = File::open(path).map_err(|error| {
        Sha256FileError::Io(format!("无法读取更新文件 {}：{error}", path.display()))
    })?;
    let metadata = file.metadata().map_err(|error| {
        Sha256FileError::Io(format!(
            "无法读取更新文件元数据 {}：{error}",
            path.display()
        ))
    })?;
    if !metadata.is_file() {
        return Err(Sha256FileError::Io(format!(
            "更新文件不是普通文件：{}",
            path.display()
        )));
    }
    let identity = Sha256FileIdentity::from_path(path, &metadata);
    if let Some(digest) = cached_sha256_receipt(&identity) {
        let current_identity = file
            .metadata()
            .map(|metadata| Sha256FileIdentity::from_path(path, &metadata))
            .map_err(|error| {
                Sha256FileError::Io(format!("无法复核更新文件身份 {}：{error}", path.display()))
            })?;
        if current_identity == identity {
            if sha256_identity_at_path(path).map_err(Sha256FileError::Io)? != identity {
                return Err(Sha256FileError::Changed);
            }
            checkpoint().map_err(Sha256FileError::Checkpoint)?;
            return Ok(digest);
        }
    }

    #[cfg(test)]
    record_full_sha256_computation();

    let mut reader = &file;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0_u8; SHA256_READ_CHUNK_BYTES];
    loop {
        checkpoint().map_err(Sha256FileError::Checkpoint)?;
        let count = match reader.read(&mut buffer) {
            Ok(count) => count,
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(error) => {
                return Err(Sha256FileError::Io(format!(
                    "无法读取更新文件 {}：{error}",
                    path.display()
                )));
            }
        };
        if count == 0 {
            break;
        }
        hasher.update(&buffer[..count]);
    }
    let final_identity = file
        .metadata()
        .map(|metadata| Sha256FileIdentity::from_path(path, &metadata))
        .map_err(|error| {
            Sha256FileError::Io(format!("无法复核更新文件身份 {}：{error}", path.display()))
        })?;
    if final_identity != identity {
        return Err(Sha256FileError::Changed);
    }
    if sha256_identity_at_path(path).map_err(Sha256FileError::Io)? != identity {
        return Err(Sha256FileError::Changed);
    }
    let digest = format!("{:x}", hasher.finalize());
    store_sha256_receipt(identity, &digest);
    checkpoint().map_err(Sha256FileError::Checkpoint)?;
    Ok(digest)
}

#[cfg(any(target_os = "windows", test))]
fn ensure_update_target_writable(target: &Path) -> Result<(), String> {
    use std::time::{SystemTime, UNIX_EPOCH};

    let metadata = fs::metadata(target)
        .map_err(|error| format!("无法读取当前 Kite.exe：{}：{error}", target.display()))?;
    if !metadata.is_file() {
        return Err(format!("更新目标不是文件：{}", target.display()));
    }
    if metadata.permissions().readonly() {
        return Err(format!(
            "当前 Kite.exe 是只读文件，无法自动更新。请复制到可写目录后重试：{}",
            target.display()
        ));
    }

    let directory = target
        .parent()
        .ok_or_else(|| format!("无法定位 Kite.exe 所在目录：{}", target.display()))?;
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let probe = directory.join(format!(
        ".kite-update-write-test-{}-{nonce}.tmp",
        std::process::id()
    ));
    let result = (|| {
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&probe)?;
        file.write_all(b"Kite update write test")?;
        file.sync_all()
    })();
    let _ = fs::remove_file(&probe);
    result.map_err(|error| {
        format!(
            "当前 Kite.exe 所在目录不可写，无法自动更新。请先将 Kite.exe 复制到可写目录再重试：{}。错误：{error}",
            directory.display()
        )
    })
}

#[cfg(target_os = "windows")]
pub fn windows_update_target() -> Result<PathBuf, String> {
    let target =
        std::env::current_exe().map_err(|error| format!("无法定位当前 Kite.exe：{error}"))?;
    ensure_update_target_writable(&target)?;
    Ok(target)
}

#[cfg(target_os = "windows")]
pub(crate) struct WindowsUpdateHandoff {
    pub pid: u32,
    pub target_path: PathBuf,
    pub log_path: PathBuf,
    pub helper_path: PathBuf,
}

#[cfg(target_os = "windows")]
pub(crate) fn start_windows_update_helper(
    downloaded: &Path,
    expected_sha256: &str,
    version: &str,
) -> Result<WindowsUpdateHandoff, String> {
    use std::os::windows::process::CommandExt as _;
    use std::process::Command;

    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let version = parse_release_version(version)?.to_string();

    let target = windows_update_target()?;
    let updates = dirs::data_local_dir()
        .unwrap_or_else(std::env::temp_dir)
        .join("Kite")
        .join("updates");
    fs::create_dir_all(&updates).map_err(|error| format!("无法创建更新目录：{error}"))?;
    let helper = updates.join(format!("apply-{version}-{}.ps1", std::process::id()));
    let log = updates.join("update.log");
    let helper_contents = format!("\u{feff}{}", windows_update_helper());
    fs::write(&helper, helper_contents.as_bytes())
        .map_err(|error| format!("无法写入更新助手：{error}"))?;

    let powershell = std::env::var_os("SystemRoot")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"C:\Windows"))
        .join("System32")
        .join("WindowsPowerShell")
        .join("v1.0")
        .join("powershell.exe");
    let mut command = Command::new(powershell);
    command
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-ExecutionPolicy",
            "Bypass",
            "-WindowStyle",
            "Hidden",
            "-File",
        ])
        .arg(&helper)
        .arg(std::process::id().to_string())
        .arg(downloaded)
        .arg(&target)
        .arg(parse_sha256(expected_sha256)?)
        .arg(&log)
        .arg(&helper)
        .creation_flags(CREATE_NO_WINDOW);
    let child = command
        .spawn()
        .map_err(|error| format!("无法启动更新助手：{error}"))?;
    Ok(WindowsUpdateHandoff {
        pid: child.id(),
        target_path: target,
        log_path: log,
        helper_path: helper,
    })
}

#[cfg(target_os = "windows")]
pub fn install_windows_update(
    downloaded: &Path,
    expected_sha256: &str,
    version: &str,
) -> Result<(), String> {
    start_windows_update_helper(downloaded, expected_sha256, version).map(|_| ())
}

#[cfg(any(target_os = "windows", test))]
const WINDOWS_UPDATE_TARGET_REPLACEMENT: &str = r#"
# Windows executable images can share delete access while running.
# Rename the target directly instead of requiring an exclusive write lock.
function Move-UpdateTargetToBackup {
    param(
        [Parameter(Mandatory=$true)][string]$TargetPath,
        [Parameter(Mandatory=$true)][string]$BackupPath,
        [int]$TimeoutMilliseconds = 30000,
        [int]$RetryMilliseconds = 250
    )
    $deadline = (Get-Date).AddMilliseconds($TimeoutMilliseconds)
    $attempt = 0
    while ($true) {
        try {
            if (Test-Path -LiteralPath $BackupPath) { Remove-Item -LiteralPath $BackupPath -Force }
            if (Test-Path -LiteralPath $TargetPath) { Move-Item -LiteralPath $TargetPath -Destination $BackupPath -Force }
            return
        } catch {
            if ((Get-Date) -ge $deadline) { throw }
            $attempt++
            if (($attempt % 20) -eq 1) {
                Write-UpdateLog "Waiting for target file replacement lock (attempt $attempt)"
            }
            Stop-KiteProcesses
            Start-Sleep -Milliseconds $RetryMilliseconds
        }
    }
}
"#;

#[cfg(any(target_os = "windows", test))]
fn windows_update_helper() -> String {
    WINDOWS_UPDATE_HELPER.replace(
        "__MOVE_UPDATE_TARGET_TO_BACKUP__",
        WINDOWS_UPDATE_TARGET_REPLACEMENT,
    )
}

#[cfg(any(target_os = "windows", test))]
const WINDOWS_UPDATE_HELPER: &str = r#"
param(
    [Parameter(Mandatory=$true)][int]$ProcessId,
    [Parameter(Mandatory=$true)][string]$Source,
    [Parameter(Mandatory=$true)][string]$Target,
    [Parameter(Mandatory=$true)][string]$ExpectedHash,
    [Parameter(Mandatory=$true)][string]$LogPath,
    [Parameter(Mandatory=$true)][string]$ScriptPath
)
$ErrorActionPreference = 'Stop'
$targetDirectory = Split-Path -Parent $Target
$targetName = [IO.Path]::GetFileName($Target)
$updatesDirectory = Split-Path -Parent $LogPath
$backupDirectory = Join-Path $updatesDirectory ("backup-" + [Guid]::NewGuid().ToString('N'))
$stagingDirectory = Join-Path $updatesDirectory ("staging-" + [Guid]::NewGuid().ToString('N'))
$oldTarget = "$Target.old"
$sidecarNames = @(
    'kensaku-cli.exe',
    'kensaku-daemon.exe',
    'KENSAKU_LICENSE',
    'kensaku-backend.md'
)
$managedNames = @((@($targetName) + $sidecarNames) | Select-Object -Unique)
function Write-UpdateLog([string]$Message) {
    $line = "$(Get-Date -Format o) $Message"
    Add-Content -LiteralPath $LogPath -Value $line -Encoding UTF8
}
function Get-Sha256Hex([string]$Path) {
    $stream = [IO.File]::OpenRead($Path)
    try {
        $sha = [Security.Cryptography.SHA256]::Create()
        try {
            $hash = $sha.ComputeHash($stream)
        } finally {
            $sha.Dispose()
        }
    } finally {
        $stream.Dispose()
    }
    return ([BitConverter]::ToString($hash)).Replace('-', '').ToLowerInvariant()
}
function Show-UpdateError([string]$Message) {
    try {
        Add-Type -AssemblyName PresentationFramework
        [System.Windows.MessageBox]::Show(
            "$Message`n`n更新日志：$LogPath",
            "Kite 更新失败",
            [System.Windows.MessageBoxButton]::OK,
            [System.Windows.MessageBoxImage]::Error
        ) | Out-Null
    } catch {
    }
}
function Stop-KiteProcesses {
    $processName = [IO.Path]::GetFileNameWithoutExtension($Target)
    $deadline = (Get-Date).AddSeconds(10)
    while ((Get-Date) -lt $deadline) {
        $processes = @(Get-Process -Name $processName -ErrorAction SilentlyContinue | Where-Object { $_.Id -ne $PID })
        if ($processes.Count -eq 0) { return }
        foreach ($process in $processes) {
            try {
                Write-UpdateLog "Stopping Kite process $($process.Id) before update"
                Stop-Process -Id $process.Id -Force -ErrorAction Stop
            } catch {
                Write-UpdateLog "Unable to stop Kite process $($process.Id): $($_.Exception.Message)"
            }
        }
        Start-Sleep -Milliseconds 250
    }
    $remaining = @(Get-Process -Name $processName -ErrorAction SilentlyContinue | Where-Object { $_.Id -ne $PID })
    if ($remaining.Count -gt 0) {
        throw "无法结束现有 Kite 进程。请关闭所有 Kite 窗口后重试。"
    }
}
function Stop-KensakuProcesses {
    $root = [IO.Path]::GetFullPath($targetDirectory).TrimEnd('\') + '\'
    $deadline = (Get-Date).AddSeconds(10)
    while ((Get-Date) -lt $deadline) {
        $processes = @(
            Get-Process -Name 'kensaku-daemon', 'kensaku-cli' -ErrorAction SilentlyContinue |
                Where-Object {
                    try {
                        $processPath = $_.Path
                        $processPath -and [IO.Path]::GetFullPath($processPath).StartsWith($root, [StringComparison]::OrdinalIgnoreCase)
                    } catch {
                        $false
                    }
                }
        )
        if ($processes.Count -eq 0) { return }
        foreach ($process in $processes) {
            try {
                Write-UpdateLog "Stopping Kensaku process $($process.Id) before update"
                Stop-Process -Id $process.Id -Force -ErrorAction Stop
            } catch {
                Write-UpdateLog "Unable to stop Kensaku process $($process.Id): $($_.Exception.Message)"
            }
        }
        Start-Sleep -Milliseconds 250
    }
    throw "无法结束现有 Kensaku 进程。请关闭 Kite 后重试。"
}
__MOVE_UPDATE_TARGET_TO_BACKUP__
function Restore-ManagedFiles {
    foreach ($name in $managedNames) {
        $backupPath = Join-Path $backupDirectory $name
        $destination = Join-Path $targetDirectory $name
        if (Test-Path -LiteralPath $backupPath) {
            Copy-Item -LiteralPath $backupPath -Destination $destination -Force
        } elseif (Test-Path -LiteralPath $destination) {
            Remove-Item -LiteralPath $destination -Force
        }
    }
}
function Start-UpdatedKite {
    $deadline = (Get-Date).AddSeconds(15)
    $attempt = 0
    $lastError = $null
    while ((Get-Date) -lt $deadline) {
        $attempt++
        try {
            $started = Start-Process -FilePath $Target -WorkingDirectory $targetDirectory -PassThru -ErrorAction Stop
            Start-Sleep -Seconds 2
            $started.Refresh()
            if (-not $started.HasExited) {
                if ($attempt -gt 1) {
                    Write-UpdateLog "Updated Kite started after $attempt attempts"
                }
                return $started
            }
            $lastError = "Updated Kite exited during startup with code $($started.ExitCode)"
        } catch {
            $lastError = $_.Exception.Message
        }
        Write-UpdateLog "Updated Kite launch attempt $attempt failed; retrying: $lastError"
        Start-Sleep -Milliseconds 500
    }
    throw "无法启动更新后的 Kite：$lastError"
}
$kiteStopped = $false
$backupReady = $false
try {
    Write-UpdateLog "Starting update from $Source to $Target"
    $actualPackageHash = Get-Sha256Hex $Source
    if ($actualPackageHash -ne $ExpectedHash.ToLowerInvariant()) {
        throw "更新包 SHA-256 不匹配"
    }
    # Windows PowerShell's Expand-Archive can call a three-argument
    # ExtractToDirectory overload that is unavailable on some .NET Framework
    # installations. Use the stable two-argument ZipFile API instead.
    Add-Type -AssemblyName System.IO.Compression.FileSystem
    [IO.Compression.ZipFile]::ExtractToDirectory($Source, $stagingDirectory)
    foreach ($name in @('Kite.exe', 'kensaku-cli.exe', 'kensaku-daemon.exe')) {
        $sourcePath = Join-Path $stagingDirectory $name
        if (-not (Test-Path -LiteralPath $sourcePath)) {
            throw "更新包缺少文件：$name"
        }
    }
    $process = Get-Process -Id $ProcessId -ErrorAction SilentlyContinue
    if ($process) { $process.WaitForExit(10000) | Out-Null }
    Write-UpdateLog "Stopping existing Kite processes before update"
    Stop-KiteProcesses
    $kiteStopped = $true
    Stop-KensakuProcesses
    # Let image sections and antivirus/file-system notifications settle before
    # replacing and launching the executable at the same path.
    Start-Sleep -Milliseconds 1000
    New-Item -ItemType Directory -Path $backupDirectory | Out-Null
    foreach ($name in $managedNames) {
        $existing = Join-Path $targetDirectory $name
        if (Test-Path -LiteralPath $existing) {
            Copy-Item -LiteralPath $existing -Destination (Join-Path $backupDirectory $name) -Force
        }
    }
    $backupReady = $true
    $expectedKiteHash = Get-Sha256Hex (Join-Path $stagingDirectory 'Kite.exe')
    Move-UpdateTargetToBackup -TargetPath $Target -BackupPath $oldTarget
    Copy-Item -LiteralPath (Join-Path $stagingDirectory 'Kite.exe') -Destination $Target -Force
    foreach ($name in $sidecarNames) {
        $sourcePath = Join-Path $stagingDirectory $name
        if (Test-Path -LiteralPath $sourcePath) {
            Copy-Item -LiteralPath $sourcePath -Destination (Join-Path $targetDirectory $name) -Force
        }
    }
    $installedKiteHash = Get-Sha256Hex $Target
    if ($installedKiteHash -ne $expectedKiteHash) {
        throw "Installed Kite.exe SHA-256 mismatch"
    }
    Write-UpdateLog "Installed Kite package at $Target"
    $started = Start-UpdatedKite
    if (Test-Path -LiteralPath $oldTarget) { Remove-Item -LiteralPath $oldTarget -Force }
    Remove-Item -LiteralPath $Source -Force -ErrorAction SilentlyContinue
} catch {
    $failure = $_.Exception.Message
    Write-UpdateLog "Update failed: $($_.Exception.ToString())"
    if ($kiteStopped) {
        try {
            Stop-KiteProcesses
            Stop-KensakuProcesses
            if ($backupReady) { Restore-ManagedFiles }
            if (Test-Path -LiteralPath $oldTarget) { Remove-Item -LiteralPath $oldTarget -Force }
        } catch {
            Write-UpdateLog "Rollback failed: $($_.Exception.ToString())"
        }
    }
    Show-UpdateError $failure
    $currentProcess = Get-Process -Id $ProcessId -ErrorAction SilentlyContinue
    if (($kiteStopped -or -not $currentProcess) -and (Test-Path -LiteralPath $Target)) {
        Start-Process -FilePath $Target -WorkingDirectory $targetDirectory
    }
    exit 1
} finally {
    Remove-Item -LiteralPath $stagingDirectory -Recurse -Force -ErrorAction SilentlyContinue
    Remove-Item -LiteralPath $backupDirectory -Recurse -Force -ErrorAction SilentlyContinue
    Remove-Item -LiteralPath $ScriptPath -Force -ErrorAction SilentlyContinue
}
"#;

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[cfg(target_os = "windows")]
    use std::time::Instant;
    use std::time::{Duration, SystemTime, UNIX_EPOCH};

    fn release_json(version: &str, digest: &str) -> String {
        json!({
            "tag_name": format!("v{version}"),
            "name": format!("Kite v{version}"),
            "html_url": format!("https://github.com/Nea541/Kite/releases/tag/v{version}"),
            "body": "Release notes",
            "published_at": "2026-10-27T10:00:00Z",
            "draft": false,
            "prerelease": false,
            "assets": [
                {
                    "name": format!("Kite-v{version}-windows-x64.zip"),
                    "size": 2345,
                    "digest": format!("sha256:{digest}"),
                    "browser_download_url": format!("https://github.com/Nea541/Kite/releases/download/v{version}/Kite-v{version}-windows-x64.zip")
                },
                {
                    "name": "Kite.exe",
                    "size": 1234,
                    "digest": format!("sha256:{digest}"),
                    "browser_download_url": format!("https://github.com/Nea541/Kite/releases/download/v{version}/Kite.exe")
                },
                {
                    "name": format!("Kite-v{version}-macOS-arm64.zip"),
                    "size": 5678,
                    "digest": format!("sha256:{digest}"),
                    "browser_download_url": format!("https://github.com/Nea541/Kite/releases/download/v{version}/Kite-v{version}-macOS-arm64.zip")
                }
            ]
        })
        .to_string()
    }

    fn parse(json: &str) -> GithubRelease {
        serde_json::from_str(json).expect("parse release fixture")
    }

    #[test]
    fn download_progress_reports_a_bounded_fraction() {
        let half = UpdateDownloadProgress {
            downloaded_bytes: 512,
            total_bytes: 1024,
            active: true,
        };
        let overflow = UpdateDownloadProgress {
            downloaded_bytes: 2048,
            total_bytes: 1024,
            active: true,
        };
        let unknown = UpdateDownloadProgress {
            downloaded_bytes: 512,
            total_bytes: 0,
            active: true,
        };

        assert_eq!(half.fraction(), Some(0.5));
        assert_eq!(overflow.fraction(), Some(1.0));
        assert_eq!(unknown.fraction(), None);
    }

    #[test]
    fn writable_update_target_accepts_a_writable_directory() {
        let directory = std::env::temp_dir().join(format!(
            "kite-update-target-test-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        ));
        fs::create_dir_all(&directory).expect("create update target test directory");
        let target = directory.join("Kite.exe");
        fs::write(&target, b"old executable").expect("write update target fixture");

        let result = ensure_update_target_writable(&target);
        let _ = fs::remove_dir_all(&directory);

        assert!(result.is_ok());
    }

    #[cfg(unix)]
    #[test]
    fn read_only_update_target_directory_is_rejected() {
        use std::os::unix::fs::PermissionsExt as _;

        let directory = std::env::temp_dir().join(format!(
            "kite-read-only-update-target-test-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        ));
        fs::create_dir_all(&directory).expect("create read-only update target test directory");
        let target = directory.join("Kite.exe");
        fs::write(&target, b"old executable").expect("write update target fixture");
        fs::set_permissions(&directory, fs::Permissions::from_mode(0o555))
            .expect("make update target directory read-only");

        let result = ensure_update_target_writable(&target);

        fs::set_permissions(&directory, fs::Permissions::from_mode(0o755))
            .expect("restore update target directory permissions");
        let _ = fs::remove_dir_all(&directory);
        assert!(result.is_err());
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn windows_update_helper_stops_existing_kite_processes() {
        let helper = windows_update_helper();
        assert!(helper.contains("function Stop-KiteProcesses"));
        assert!(helper.contains("Stop-Process -Id "));
        assert!(helper.contains("-Force -ErrorAction Stop"));
        assert!(helper.contains("Stopping existing Kite processes before update"));
        assert!(!helper.contains("__MOVE_UPDATE_TARGET_TO_BACKUP__"));
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn windows_update_helper_retries_transient_executable_launch_failures() {
        let helper = windows_update_helper();
        assert!(helper.contains("function Start-UpdatedKite"));
        assert!(helper.contains("Updated Kite launch attempt"));
        assert!(helper.contains("Installed Kite.exe SHA-256 mismatch"));
        assert!(helper.contains("Start-Sleep -Milliseconds 1000"));
        assert!(helper.contains("Join-Path $stagingDirectory 'Kite.exe'"));
        assert!(helper.contains("kensaku-cli.exe"));
        assert!(!helper.contains("Copy-Item -LiteralPath $Source -Destination $Target -Force"));
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn windows_update_helper_is_utf8_with_bom() {
        let helper_contents = format!("\u{feff}{}", windows_update_helper());
        assert!(helper_contents.as_bytes().starts_with(&[0xef, 0xbb, 0xbf]));
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn windows_update_helper_replaces_target_with_a_loader_compatible_lock() {
        let directory = std::env::temp_dir().join(format!(
            "kite-update-loader-lock-test-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        ));
        fs::create_dir_all(&directory).expect("create loader lock test directory");
        let target = directory.join("KiteUpdateFixture.exe");
        let backup = directory.join("KiteUpdateFixture.exe.old");
        let source = directory.join("new-KiteUpdateFixture.exe");
        let ready = directory.join("holder-ready");
        let release = directory.join("holder-release");
        let holder_script = directory.join("holder.ps1");
        let test_script = directory.join("replace-target.ps1");
        fs::write(&target, b"old executable").expect("write locked target fixture");
        fs::write(&source, b"new executable").expect("write source fixture");
        fs::write(
            &holder_script,
            r#"
param([string]$Path, [string]$ReadyPath, [string]$ReleasePath)
$stream = [IO.File]::Open(
    $Path,
    [IO.FileMode]::Open,
    [IO.FileAccess]::Read,
    ([IO.FileShare]::Read -bor [IO.FileShare]::Delete)
)
[IO.File]::WriteAllText($ReadyPath, "ready")
$deadline = (Get-Date).AddSeconds(20)
while (-not (Test-Path -LiteralPath $ReleasePath) -and (Get-Date) -lt $deadline) {
    Start-Sleep -Milliseconds 25
}
$stream.Dispose()
"#,
        )
        .expect("write loader lock holder");
        let test_helper = format!(
            r#"
param(
    [string]$TargetPath,
    [string]$BackupPath,
    [string]$SourcePath
)
$ErrorActionPreference = 'Stop'
function Write-UpdateLog([string]$Message) {{}}
function Stop-KiteProcesses {{}}
{}
Move-UpdateTargetToBackup -TargetPath $TargetPath -BackupPath $BackupPath -TimeoutMilliseconds 750 -RetryMilliseconds 25
Copy-Item -LiteralPath $SourcePath -Destination $TargetPath -Force
"#,
            WINDOWS_UPDATE_TARGET_REPLACEMENT
        );
        fs::write(&test_script, test_helper).expect("write target replacement test");

        let mut holder = std::process::Command::new("powershell.exe")
            .args([
                "-NoProfile",
                "-NonInteractive",
                "-ExecutionPolicy",
                "Bypass",
                "-WindowStyle",
                "Hidden",
                "-File",
            ])
            .arg(&holder_script)
            .arg(&target)
            .arg(&ready)
            .arg(&release)
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .expect("start loader lock holder");

        let ready_deadline = Instant::now() + Duration::from_secs(5);
        while !ready.exists()
            && Instant::now() < ready_deadline
            && holder
                .try_wait()
                .expect("inspect loader lock holder")
                .is_none()
        {
            std::thread::sleep(Duration::from_millis(25));
        }
        let holder_ready = ready.exists();
        let output = holder_ready.then(|| {
            std::process::Command::new("powershell.exe")
                .args([
                    "-NoProfile",
                    "-NonInteractive",
                    "-ExecutionPolicy",
                    "Bypass",
                    "-File",
                ])
                .arg(&test_script)
                .arg(&target)
                .arg(&backup)
                .arg(&source)
                .output()
                .expect("run target replacement test")
        });

        let _ = fs::write(&release, b"release");
        let _ = holder.wait();
        let backup_contents = fs::read(&backup).ok();
        let target_contents = fs::read(&target).ok();
        let _ = fs::remove_dir_all(&directory);

        assert!(holder_ready, "loader lock holder did not become ready");
        let output = output.expect("loader lock holder was not ready");
        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            output.status.success(),
            "target replacement failed\nstdout: {stdout}\nstderr: {stderr}"
        );
        assert_eq!(
            backup_contents.as_deref(),
            Some(b"old executable".as_slice())
        );
        assert_eq!(
            target_contents.as_deref(),
            Some(b"new executable".as_slice())
        );
    }

    #[test]
    fn windows_update_helper_hashes_without_powershell_modules() {
        let helper = windows_update_helper();
        assert!(helper.contains("function Get-Sha256Hex"));
        assert!(helper.contains("Get-Sha256Hex $Target"));
        assert!(!helper.contains("Get-FileHash"));
    }

    #[test]
    fn windows_update_helper_uses_compatible_zip_extraction() {
        let helper = windows_update_helper();
        assert!(helper.contains("System.IO.Compression.FileSystem"));
        assert!(
            helper.contains(
                "[IO.Compression.ZipFile]::ExtractToDirectory($Source, $stagingDirectory)"
            )
        );
        assert!(!helper.contains("Expand-Archive -LiteralPath"));
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn windows_update_helper_has_valid_powershell_syntax() {
        let path = std::env::temp_dir().join(format!(
            "kite-update-helper-{}-{}.ps1",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        ));
        let helper_contents = format!("\u{feff}{}", windows_update_helper());
        fs::write(&path, helper_contents.as_bytes()).expect("write update helper syntax fixture");
        let command = format!(
            "$null = [scriptblock]::Create((Get-Content -Raw -LiteralPath '{}')); if ($?) {{ exit 0 }} else {{ exit 1 }}",
            path.display()
        );
        let status = std::process::Command::new("powershell.exe")
            .args(["-NoProfile", "-NonInteractive", "-Command", &command])
            .status()
            .expect("run PowerShell syntax check");
        let _ = fs::remove_file(&path);

        assert!(
            status.success(),
            "update helper contains invalid PowerShell syntax"
        );
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn windows_update_extraction_api_works_with_windows_powershell() {
        use zip::ZipWriter;
        use zip::write::SimpleFileOptions;

        let directory = std::env::temp_dir().join(format!(
            "kite-update-extract-api-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        ));
        fs::create_dir_all(&directory).expect("create extraction API test directory");
        let archive = directory.join("package.zip");
        let destination = directory.join("staging");
        let file = File::create(&archive).expect("create extraction API archive");
        let mut writer = ZipWriter::new(file);
        writer
            .start_file("Kite.exe", SimpleFileOptions::default())
            .expect("start extraction API entry");
        writer
            .write_all(b"updated executable")
            .expect("write entry");
        writer.finish().expect("finish extraction API archive");

        let quote = |path: &Path| path.to_string_lossy().replace('\'', "''");
        let command = format!(
            "$ErrorActionPreference='Stop'; Add-Type -AssemblyName System.IO.Compression.FileSystem; [IO.Compression.ZipFile]::ExtractToDirectory('{}', '{}')",
            quote(&archive),
            quote(&destination)
        );
        let output = std::process::Command::new("powershell.exe")
            .args(["-NoProfile", "-NonInteractive", "-Command", &command])
            .output()
            .expect("run PowerShell extraction API check");
        let extracted = fs::read(destination.join("Kite.exe"));
        let _ = fs::remove_dir_all(&directory);

        assert!(
            output.status.success(),
            "PowerShell extraction API failed\nstdout: {}\nstderr: {}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(
            extracted.expect("read extracted update entry"),
            b"updated executable"
        );
    }

    #[test]
    fn newer_windows_release_selects_complete_zip() {
        let digest = "a".repeat(64);
        let release = parse(&release_json("0.6.13", &digest));
        let info = resolve_release(
            release,
            &Version::parse("0.6.12").unwrap(),
            UpdateTarget::WindowsX64,
        )
        .expect("resolve update");

        assert!(info.update_available);
        assert_eq!(info.latest_version, "0.6.13");
        assert_eq!(info.asset_name, "Kite-v0.6.13-windows-x64.zip");
        assert_eq!(info.asset_sha256, digest);
    }

    #[test]
    fn main_manifest_version_reads_package_version_only() {
        let manifest = r#"
[package]
name = "kite-explorer"
version = "0.6.74"

[dependencies]
semver = { version = "1" }
"#;
        assert_eq!(
            parse_package_version(manifest).unwrap(),
            Version::new(0, 6, 74)
        );
    }

    #[test]
    fn update_failure_uses_actionable_message_without_network_details() {
        let latest = Version::new(0, 6, 74);
        let message = update_check_failure_message(Some(&latest));
        assert!(message.contains("Kite 0.6.74"));
        assert!(message.contains("GitHub Releases"));
        assert!(!message.contains("status code"));
        assert!(!message.contains("docs.rs"));
        assert!(!message.contains("TLS"));
    }

    #[test]
    fn retryable_http_statuses_cover_transient_failures() {
        for status in [403, 408, 425, 429, 500, 502, 503, 504] {
            assert!(retryable_status(status), "status {status} should retry");
        }
        for status in [400, 401, 404, 422] {
            assert!(
                !retryable_status(status),
                "status {status} should not retry"
            );
        }
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn windows_proxy_parser_prefers_https_entry() {
        assert_eq!(
            parse_windows_proxy_server("http=127.0.0.1:7890;https=127.0.0.1:7891"),
            Some("https://127.0.0.1:7891".to_string())
        );
        assert_eq!(
            parse_windows_proxy_server("127.0.0.1:7890"),
            Some("http://127.0.0.1:7890".to_string())
        );
        assert_eq!(
            parse_windows_proxy_server("socks=127.0.0.1:7892"),
            Some("socks5://127.0.0.1:7892".to_string())
        );
        assert_eq!(parse_windows_proxy_server("  "), None);
    }

    #[cfg(any(target_os = "macos", test))]
    #[test]
    fn macos_proxy_parser_prefers_https_entry() {
        let proxy = r#"<dictionary> {
  HTTPEnable : 1
  HTTPPort : 7890
  HTTPProxy : 127.0.0.1
  HTTPSEnable : 1
  HTTPSPort : 7891
  HTTPSProxy : 127.0.0.1
  SOCKSEnable : 1
  SOCKSPort : 7892
  SOCKSProxy : 127.0.0.1
}"#;
        assert_eq!(
            parse_macos_system_proxy(proxy),
            Some("http://127.0.0.1:7891".to_string())
        );
    }

    #[cfg(any(target_os = "macos", test))]
    #[test]
    fn macos_proxy_parser_skips_disabled_and_formats_ipv6_socks() {
        let proxy = r#"<dictionary> {
  HTTPEnable : 0
  HTTPPort : 7890
  HTTPProxy : 127.0.0.1
  SOCKSEnable : 1
  SOCKSPort : 1080
  SOCKSProxy : ::1
}"#;
        assert_eq!(
            parse_macos_system_proxy(proxy),
            Some("socks5://[::1]:1080".to_string())
        );
    }

    #[cfg(any(target_os = "macos", test))]
    #[test]
    fn macos_proxy_parser_ignores_incomplete_entries() {
        let proxy = r#"<dictionary> {
  HTTPSEnable : 1
  HTTPSProxy : 127.0.0.1
  HTTPEnable : 1
  HTTPPort : 7890
  HTTPProxy : 127.0.0.1
}"#;
        assert_eq!(
            parse_macos_system_proxy(proxy),
            Some("http://127.0.0.1:7890".to_string())
        );
        assert_eq!(parse_macos_system_proxy("<dictionary> { }"), None);
    }

    #[test]
    fn download_failure_message_omits_transport_details() {
        let message = download_failure_message("0.6.77");
        assert!(message.contains("Kite 0.6.77"));
        assert!(message.contains("系统代理"));
        assert!(message.contains("GitHub Releases"));
        assert!(!message.contains("Connection"));
        assert!(!message.contains("https://github.com"));
    }

    #[test]
    fn download_failure_is_written_to_update_diagnostics() {
        let directory = std::env::temp_dir().join(format!(
            "kite-update-diagnostic-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        ));
        let version_directory = directory.join("0.6.93");
        fs::create_dir_all(&version_directory).expect("create diagnostic test directory");

        append_update_diagnostic(
            &version_directory,
            "Kite update download failed: network failed",
        );

        let log = fs::read_to_string(directory.join("update.log")).expect("read update log");
        assert!(log.contains("Kite update download failed"));
        assert!(log.contains("network failed"));
        let _ = fs::remove_dir_all(directory);
    }

    #[test]
    fn download_retries_are_short_and_bounded() {
        assert_eq!(DOWNLOAD_RETRY_DELAYS.len(), 4);
        assert!(
            DOWNLOAD_RETRY_DELAYS
                .iter()
                .all(|delay| *delay <= Duration::from_secs(3))
        );
    }

    #[test]
    fn content_range_parser_requires_a_byte_range_start() {
        assert_eq!(
            content_range_start(Some("bytes 1024-2047/4096")),
            Some(1024)
        );
        assert_eq!(content_range_start(Some("items 1024-2047/4096")), None);
        assert_eq!(content_range_start(None), None);
    }

    #[test]
    fn published_release_is_checked_without_consulting_main_manifest() {
        let digest = "a".repeat(64);
        let release = parse(&release_json("0.6.88", &digest));
        let info = check_release_update(
            &Version::new(0, 6, 84),
            UpdateTarget::WindowsX64,
            Ok(release),
            || panic!("a published release must not need the redirected fallback"),
            || panic!("a published release must not depend on the main branch version"),
        )
        .expect("resolve published release");

        assert!(info.update_available);
        assert_eq!(info.latest_version, "0.6.88");
        assert_eq!(info.asset_name, "Kite-v0.6.88-windows-x64.zip");
    }

    #[test]
    fn redirected_release_contains_windows_and_macos_assets() {
        let tag = "v0.6.88";
        let checksums = format!(
            "aa  Kite.exe\nbb  Kite-{tag}-windows-x64.zip\ncc  Kite-{tag}-macOS-arm64.zip\n"
        );
        let assets = redirected_release_assets(tag, &checksums);
        let names = assets
            .iter()
            .map(|asset| asset.name.as_str())
            .collect::<Vec<_>>();
        assert_eq!(
            names,
            [
                "Kite.exe",
                "Kite-v0.6.88-windows-x64.zip",
                "Kite-v0.6.88-macOS-arm64.zip"
            ]
        );
        assert!(assets.iter().all(|asset| asset.size == 0));
    }

    #[test]
    fn api_artifact_failure_falls_back_to_the_redirected_release() {
        let digest = "a".repeat(64);
        let mut value: serde_json::Value =
            serde_json::from_str(&release_json("0.6.88", &digest)).unwrap();
        value["assets"][0]["digest"] = serde_json::Value::Null;
        let api_release: GithubRelease = serde_json::from_value(value).unwrap();
        let fallback = parse(&release_json("0.6.88", &digest));
        let info = check_release_update(
            &Version::new(0, 6, 84),
            UpdateTarget::WindowsX64,
            Ok(api_release),
            || Ok(fallback),
            || panic!("redirected fallback must resolve without the main manifest"),
        )
        .expect("redirected release should recover from an unusable API artifact");

        assert_eq!(info.latest_version, "0.6.88");
        assert_eq!(info.asset_name, "Kite-v0.6.88-windows-x64.zip");
    }

    #[test]
    fn windows_updates_require_the_complete_zip_asset() {
        assert!(asset_matches_target(
            "Kite-v0.6.88-windows-x64.zip",
            UpdateTarget::WindowsX64
        ));
        assert!(!asset_matches_target("Kite.exe", UpdateTarget::WindowsX64));
    }

    #[test]
    fn equal_version_reports_no_update() {
        let digest = "b".repeat(64);
        let release = parse(&release_json("0.6.12", &digest));
        let info = resolve_release(
            release,
            &Version::parse("0.6.12").unwrap(),
            UpdateTarget::MacOSArm64,
        )
        .expect("resolve equal version");

        assert!(!info.update_available);
        assert!(info.asset_name.is_empty());
    }

    #[test]
    fn update_requires_sha256_digest() {
        let digest = "c".repeat(64);
        let mut value: serde_json::Value =
            serde_json::from_str(&release_json("0.6.13", &digest)).unwrap();
        value["assets"][0]["digest"] = serde_json::Value::Null;
        let release: GithubRelease = serde_json::from_value(value).unwrap();
        let error = resolve_release(
            release,
            &Version::parse("0.6.12").unwrap(),
            UpdateTarget::WindowsX64,
        )
        .expect_err("missing digest must fail");

        assert!(error.contains("SHA-256"));
    }

    #[test]
    fn checksum_file_selects_exact_asset() {
        let checksums = "aa  Kite.exe\nbb *Kite-v0.6.13-windows-x64.zip\n";
        assert_eq!(checksum_for(checksums, "Kite.exe"), Some("aa".to_string()));
        assert_eq!(
            checksum_for(checksums, "Kite-v0.6.13-windows-x64.zip"),
            Some("bb".to_string())
        );
        assert_eq!(checksum_for(checksums, "Other.exe"), None);
    }

    #[test]
    fn update_url_must_stay_in_kite_release() {
        assert!(
            validate_asset_url("https://github.com/Nea541/Kite/releases/download/v0.6.13/Kite.exe")
                .is_ok()
        );
        assert!(
            validate_asset_url("https://github.com/wyz541/kite/releases/download/v0.6.13/Kite.exe")
                .is_ok()
        );
        assert!(
            validate_asset_url("https://github.com/wyz541/Kite/releases/download/v0.6.13/Kite.exe")
                .is_ok()
        );
        assert!(validate_asset_url("https://example.com/Kite.exe").is_err());
        assert!(
            validate_asset_url("https://github.com/other/Kite/releases/download/v0.6.13/Kite.exe")
                .is_err()
        );
    }

    #[test]
    fn sha256_receipt_reuses_an_unchanged_identity_and_rejects_replacement() {
        let directory = std::env::temp_dir().join(format!(
            "kite-sha256-receipt-test-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        ));
        fs::create_dir_all(&directory).expect("create receipt test directory");
        let path = directory.join("artifact.bin");
        fs::write(&path, b"same-size-aaa").expect("write first artifact");

        let before = full_sha256_computations();
        let first = sha256_file(&path).expect("hash first artifact");
        let after_first = full_sha256_computations();
        assert_eq!(first, format!("{:x}", Sha256::digest(b"same-size-aaa")));
        assert!(after_first > before);

        let reused = sha256_file(&path).expect("reuse stable artifact receipt");
        assert_eq!(reused, first);
        assert_eq!(
            full_sha256_computations(),
            after_first,
            "an unchanged file identity must reuse the receipt"
        );

        let replacement = directory.join("replacement.bin");
        fs::write(&replacement, b"same-size-bbb").expect("write replacement artifact");
        fs::remove_file(&path).expect("remove original artifact");
        fs::rename(&replacement, &path).expect("replace artifact path");
        let replaced = sha256_file(&path).expect("hash replacement artifact");
        assert_eq!(replaced, format!("{:x}", Sha256::digest(b"same-size-bbb")));
        assert!(
            full_sha256_computations() > after_first,
            "path replacement must invalidate the receipt"
        );
        let _ = fs::remove_dir_all(&directory);
    }

    #[cfg(target_os = "windows")]
    #[test]
    #[ignore = "downloads the live Windows release asset"]
    fn live_windows_update_downloads_and_matches_digest() {
        let release = fetch_latest_release().expect("fetch latest release");
        let info = resolve_release(release, &Version::new(0, 0, 1), UpdateTarget::WindowsX64)
            .expect("resolve latest release");
        let path = info.download().expect("download release asset");

        assert!(path.is_file());
        assert_eq!(sha256_file(&path).unwrap(), info.asset_sha256);
        let _ = fs::remove_file(path);
    }

    #[test]
    #[ignore = "uses the live GitHub Release API"]
    fn live_github_release_has_a_verified_asset() {
        let release = fetch_latest_release().expect("fetch latest release");
        let info = resolve_release(release, &Version::new(0, 0, 1), current_target().unwrap())
            .expect("resolve latest release");

        assert!(info.update_available);
        assert!(!info.asset_name.is_empty());
        assert_eq!(info.asset_sha256.len(), 64);
    }
}
