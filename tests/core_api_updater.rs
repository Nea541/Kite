use std::collections::{BTreeSet, HashMap};
use std::fs;
use std::io::{BufRead, BufReader, Cursor, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use kite_core::core_api::{CoreApi, CoreErrorKind, CoreResult, ExecutionContext};
use kite_core::updater_capability::{UpdaterCapability, UpdaterTarget};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipWriter};

struct ServerState {
    release_json: Vec<u8>,
    releases_json: Vec<u8>,
    release_latest_status: u16,
    asset: Vec<u8>,
    asset_name: String,
    fail_release_list: bool,
    atom_feed: Option<String>,
    range_enabled: bool,
    delay: Duration,
    corrupt_proxy_asset: bool,
    requests: Vec<String>,
}

struct FixtureServer {
    base_url: String,
    state: Arc<Mutex<ServerState>>,
    stop: Arc<AtomicBool>,
    thread: Option<thread::JoinHandle<()>>,
}

impl FixtureServer {
    fn start(asset: Vec<u8>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind updater fixture server");
        listener
            .set_nonblocking(true)
            .expect("set updater fixture listener nonblocking");
        let address = listener.local_addr().expect("fixture address");
        let base_url = format!("http://{address}");
        let state = Arc::new(Mutex::new(ServerState {
            release_json: Vec::new(),
            releases_json: Vec::new(),
            release_latest_status: 200,
            asset,
            asset_name: "Kite-v0.6.94-windows-x64.zip".to_string(),
            fail_release_list: false,
            atom_feed: None,
            range_enabled: true,
            delay: Duration::ZERO,
            corrupt_proxy_asset: false,
            requests: Vec::new(),
        }));
        let stop = Arc::new(AtomicBool::new(false));
        let thread_state = state.clone();
        let thread_stop = stop.clone();
        let thread = thread::spawn(move || {
            while !thread_stop.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((stream, _)) => {
                        let _ = handle_connection(stream, &thread_state);
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(5));
                    }
                    Err(_) => break,
                }
            }
        });
        Self {
            base_url,
            state,
            stop,
            thread: Some(thread),
        }
    }

    fn release_value(&self, version: &str, asset_name: &str, hash: &str, size: u64) -> Value {
        json!({
            "tag_name": format!("v{version}"),
            "name": format!("Kite v{version}"),
            "html_url": format!("https://github.com/wyz541/kite/releases/tag/v{version}"),
            "body": "## Highlights\n- Deterministic updater fixture.\n",
            "published_at": "2026-11-30T10:00:00Z",
            "draft": false,
            "prerelease": version.contains('-'),
            "assets": [{
                "name": asset_name,
                "size": size,
                "digest": format!("sha256:{hash}"),
                "browser_download_url": format!("{}/releases/download/v{version}/{asset_name}", self.base_url),
            }]
        })
    }

    fn set_release(&self, version: &str, asset_name: &str, hash: &str, size: u64) {
        let release = self.release_value(version, asset_name, hash, size);
        let mut state = self.state.lock().unwrap();
        state.release_json = serde_json::to_vec(&release).expect("serialize release fixture");
        state.releases_json =
            serde_json::to_vec(&vec![release]).expect("serialize release list fixture");
        state.asset_name = asset_name.to_string();
    }

    fn set_release_latest_status(&self, status: u16) {
        self.state.lock().unwrap().release_latest_status = status;
    }

    fn set_corrupt_proxy_asset(&self, corrupt: bool) {
        self.state.lock().unwrap().corrupt_proxy_asset = corrupt;
    }

    fn requests(&self) -> Vec<String> {
        self.state.lock().unwrap().requests.clone()
    }

    fn set_release_json(&self, release: Value) {
        let mut state = self.state.lock().unwrap();
        state.release_json = serde_json::to_vec(&release).expect("serialize release fixture");
        let list = if release.is_array() {
            release
        } else {
            Value::Array(vec![release])
        };
        state.releases_json = serde_json::to_vec(&list).expect("serialize release list fixture");
    }

    fn set_releases(&self, releases: Vec<Value>) {
        let mut state = self.state.lock().unwrap();
        state.releases_json =
            serde_json::to_vec(&releases).expect("serialize release list fixture");
        if let Some(asset_name) = releases
            .first()
            .and_then(|release| release["assets"].as_array())
            .and_then(|assets| assets.first())
            .and_then(|asset| asset["name"].as_str())
        {
            state.asset_name = asset_name.to_string();
        }
        if let Some(stable) = releases
            .iter()
            .find(|release| release["prerelease"].as_bool() == Some(false))
        {
            state.release_json =
                serde_json::to_vec(stable).expect("serialize latest stable fixture");
        }
    }

    fn set_release_list_failure(&self, feed: Option<String>) {
        let mut state = self.state.lock().unwrap();
        state.fail_release_list = true;
        state.atom_feed = feed;
    }

    fn set_delay(&self, delay: Duration) {
        self.state.lock().unwrap().delay = delay;
    }
}

impl Drop for FixtureServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn handle_connection(
    mut stream: TcpStream,
    state: &Arc<Mutex<ServerState>>,
) -> std::io::Result<()> {
    stream.set_read_timeout(Some(Duration::from_secs(10)))?;
    stream.set_write_timeout(Some(Duration::from_secs(30)))?;
    let mut reader = BufReader::new(stream.try_clone()?);
    let mut request_line = String::new();
    reader.read_line(&mut request_line)?;
    let mut parts = request_line.split_whitespace();
    let method = parts.next().unwrap_or_default();
    let path = parts.next().unwrap_or_default();
    let mut headers = HashMap::new();
    loop {
        let mut line = String::new();
        reader.read_line(&mut line)?;
        if line == "\r\n" || line.is_empty() {
            break;
        }
        if let Some((key, value)) = line.split_once(':') {
            headers.insert(key.trim().to_ascii_lowercase(), value.trim().to_string());
        }
    }

    let (status, content_type, body, extra_headers) = route_request(method, path, &headers, state)?;
    write_response(&mut stream, status, content_type, &body, &extra_headers)?;
    Ok(())
}

fn normalize_request_target(target: &str) -> String {
    let without_scheme = target
        .strip_prefix("http://")
        .or_else(|| target.strip_prefix("https://"));
    let Some(rest) = without_scheme else {
        return target.to_string();
    };
    rest.find('/')
        .map(|index| rest[index..].to_string())
        .unwrap_or_else(|| "/".to_string())
}

type RouteResponse = (u16, &'static str, Vec<u8>, Vec<(String, String)>);

fn route_request(
    method: &str,
    path: &str,
    headers: &HashMap<String, String>,
    state: &Arc<Mutex<ServerState>>,
) -> std::io::Result<RouteResponse> {
    let proxy_request = path.starts_with("http://") || path.starts_with("https://");
    state.lock().unwrap().requests.push(path.to_string());
    let normalized_target = normalize_request_target(path);
    let path = normalized_target.as_str();
    if path == "/api/releases/latest" {
        let state = state.lock().unwrap();
        if state.release_latest_status != 200 {
            return Ok((
                state.release_latest_status,
                "application/json",
                b"{\"message\":\"rate limited\"}".to_vec(),
                Vec::new(),
            ));
        }
        return Ok((
            200,
            "application/json",
            state.release_json.clone(),
            Vec::new(),
        ));
    }
    if path == "/api/releases?per_page=30" || path == "/api/releases" {
        let state = state.lock().unwrap();
        if state.fail_release_list {
            return Ok((
                429,
                "application/json",
                b"{\"message\":\"rate limited\"}".to_vec(),
                Vec::new(),
            ));
        }
        return Ok((
            200,
            "application/json",
            state.releases_json.clone(),
            Vec::new(),
        ));
    }
    if path == "/releases.atom" {
        let body = state
            .lock()
            .unwrap()
            .atom_feed
            .clone()
            .unwrap_or_else(|| "<feed></feed>".to_string());
        return Ok((200, "application/atom+xml", body.into_bytes(), Vec::new()));
    }
    if path == "/releases/latest" {
        return Ok((
            302,
            "text/plain",
            Vec::new(),
            vec![("Location".to_string(), "/releases/tag/v0.6.94".to_string())],
        ));
    }
    if path == "/releases/tag/v0.6.94" {
        return Ok((200, "text/html", b"fixture release".to_vec(), Vec::new()));
    }
    if let Some(download) = path.strip_prefix("/releases/download/") {
        let Some((_tag, file_name)) = download.split_once('/') else {
            return Ok((404, "text/plain", b"not found".to_vec(), Vec::new()));
        };
        let (mut asset, asset_name, range_enabled, delay, corrupt_proxy_asset) = {
            let state = state.lock().unwrap();
            (
                state.asset.clone(),
                state.asset_name.clone(),
                state.range_enabled,
                state.delay,
                state.corrupt_proxy_asset,
            )
        };
        if proxy_request && corrupt_proxy_asset && !asset.is_empty() {
            asset[0] ^= 0xff;
        }
        if file_name == "SHA256SUMS.txt" {
            let hash = hex_sha256(&asset);
            let mut names =
                BTreeSet::from([asset_name, "Kite-v0.6.94-windows-x64.zip".to_string()]);
            let releases = state.lock().unwrap().releases_json.clone();
            if let Ok(Value::Array(releases)) = serde_json::from_slice::<Value>(&releases) {
                for release in releases {
                    for asset in release["assets"].as_array().into_iter().flatten() {
                        if let Some(name) = asset["name"].as_str() {
                            names.insert(name.to_string());
                        }
                    }
                }
            }
            let body = names
                .into_iter()
                .map(|name| format!("{hash}  {name}\n"))
                .collect::<String>();
            return Ok((200, "text/plain", body.into_bytes(), Vec::new()));
        }
        if file_name != asset_name {
            return Ok((404, "text/plain", b"not found".to_vec(), Vec::new()));
        }
        if method == "HEAD" {
            return Ok((
                200,
                "application/octet-stream",
                Vec::new(),
                vec![("Content-Length".to_string(), asset.len().to_string())],
            ));
        }
        let range = headers.get("range").cloned();
        let (status, start, body, mut extra) = if range_enabled {
            if let Some(range) = range {
                if let Some(start) = range
                    .strip_prefix("bytes=")
                    .and_then(|value| value.split_once('-'))
                    .and_then(|(start, _)| start.parse::<usize>().ok())
                {
                    let start = start.min(asset.len());
                    (
                        206,
                        start,
                        asset[start..].to_vec(),
                        vec![(
                            "Content-Range".to_string(),
                            format!(
                                "bytes {start}-{}/{}",
                                asset.len().saturating_sub(1),
                                asset.len()
                            ),
                        )],
                    )
                } else {
                    (200, 0, asset, Vec::new())
                }
            } else {
                (200, 0, asset, Vec::new())
            }
        } else {
            (200, 0, asset, Vec::new())
        };
        extra.push(("Accept-Ranges".to_string(), "bytes".to_string()));
        extra.push(("ETag".to_string(), "\"fixture-etag\"".to_string()));
        extra.push((
            "Last-Modified".to_string(),
            "Wed, 30 Nov 2026 10:00:00 GMT".to_string(),
        ));
        extra.push(("Content-Length".to_string(), body.len().to_string()));
        if !delay.is_zero() {
            return slow_response(status, content_type_for(path), body, start, delay, extra);
        }
        return Ok((status, content_type_for(path), body, extra));
    }
    Ok((404, "text/plain", b"not found".to_vec(), Vec::new()))
}

fn content_type_for(_path: &str) -> &'static str {
    "application/octet-stream"
}

fn slow_response(
    status: u16,
    content_type: &'static str,
    body: Vec<u8>,
    start: usize,
    delay: Duration,
    headers: Vec<(String, String)>,
) -> std::io::Result<RouteResponse> {
    let _ = start;
    thread::sleep(delay);
    Ok((status, content_type, body, headers))
}

fn write_response(
    stream: &mut TcpStream,
    status: u16,
    content_type: &str,
    body: &[u8],
    headers: &[(String, String)],
) -> std::io::Result<()> {
    if status == 302 {
        write!(
            stream,
            "HTTP/1.1 302 Found\r\nContent-Length: 0\r\nConnection: close\r\n"
        )?;
        for (key, value) in headers {
            write!(stream, "{key}: {value}\r\n")?;
        }
        write!(stream, "\r\n")?;
        return stream.flush();
    }
    write!(
        stream,
        "HTTP/1.1 {status} OK\r\nContent-Type: {content_type}\r\nConnection: close\r\n"
    )?;
    let has_length = headers
        .iter()
        .any(|(key, _)| key.eq_ignore_ascii_case("Content-Length"));
    if !has_length {
        write!(stream, "Content-Length: {}\r\n", body.len())?;
    }
    for (key, value) in headers {
        write!(stream, "{key}: {value}\r\n")?;
    }
    write!(stream, "\r\n")?;
    if body.len() > 16 * 1024 {
        for chunk in body.chunks(16 * 1024) {
            stream.write_all(chunk)?;
            stream.flush()?;
            thread::sleep(Duration::from_millis(2));
        }
    } else {
        stream.write_all(body)?;
    }
    stream.flush()
}

fn hex_sha256(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

fn temporary_root(label: &str) -> PathBuf {
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = std::env::temp_dir().join(format!(
        "kite-core-updater-{label}-{}-{nonce}",
        std::process::id()
    ));
    fs::create_dir_all(&root).expect("create updater temp root");
    root
}

fn fixture_api(server: &FixtureServer, root: &Path) -> CoreApi {
    fixture_api_for(server, root, "0.6.93")
}

fn fixture_api_for(server: &FixtureServer, root: &Path, current_version: &str) -> CoreApi {
    let capability = UpdaterCapability::for_fixture(
        &server.base_url,
        root.to_path_buf(),
        current_version,
        UpdaterTarget::WindowsX64,
    )
    .expect("fixture updater capability");
    CoreApi::with_updater_capability(capability)
}

fn confirmed_context(id: &str) -> ExecutionContext {
    ExecutionContext {
        trace_id: id.to_string(),
        confirmed: true,
        ..ExecutionContext::default()
    }
}

fn invoke_terminal(
    api: &mut CoreApi,
    tool: &str,
    arguments: Value,
    context: ExecutionContext,
) -> CoreResult {
    let start = api
        .invoke(tool, arguments, context.clone())
        .expect("updater start request");
    let operation_id = start.data["operation"]["operation_id"]
        .as_str()
        .expect("operation id")
        .to_string();
    let deadline = Instant::now() + Duration::from_secs(30);
    let mut result = start;
    loop {
        let state = result.data["operation"]["state"]
            .as_str()
            .unwrap_or_default();
        if matches!(
            state,
            "succeeded" | "failed" | "cancelled" | "timed_out" | "handed_off"
        ) {
            return result;
        }
        assert!(
            Instant::now() < deadline,
            "updater operation did not finish"
        );
        result = api
            .invoke(
                "updater_status",
                json!({
                    "operation_id": operation_id,
                    "after_event_seq": result.data["next_event_seq"],
                    "wait_ms": 5_000,
                }),
                context.clone(),
            )
            .expect("updater status");
    }
}

fn macos_zip_fixture() -> Vec<u8> {
    let mut cursor = Cursor::new(Vec::new());
    {
        let mut writer = ZipWriter::new(&mut cursor);
        let options = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
        for (name, bytes) in [
            (
                "Kite.app/Contents/Info.plist",
                b"<plist><dict><key>CFBundleIdentifier</key><string>com.wyz541.kite</string><key>CFBundleShortVersionString</key><string>0.6.94</string><key>CFBundleVersion</key><string>0.6.94</string></dict></plist>".as_slice(),
            ),
            ("Kite.app/Contents/MacOS/Kite", b"fixture-kite".as_slice()),
        ] {
            writer.start_file(name, options).expect("start macOS zip fixture");
            writer.write_all(bytes).expect("write macOS zip fixture");
        }
        writer.finish().expect("finish macOS zip fixture");
    }
    cursor.into_inner()
}

fn zip_fixture() -> Vec<u8> {
    let mut cursor = Cursor::new(Vec::new());
    {
        let mut writer = ZipWriter::new(&mut cursor);
        let options = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
        for (name, bytes) in [
            ("Kite.exe", b"fixture-kite".as_slice()),
            ("kensaku-cli.exe", b"fixture-cli".as_slice()),
            ("kensaku-daemon.exe", b"fixture-daemon".as_slice()),
        ] {
            writer.start_file(name, options).expect("start zip fixture");
            writer.write_all(bytes).expect("write zip fixture");
        }
        writer.finish().expect("finish zip fixture");
    }
    cursor.into_inner()
}

#[test]
fn updater_check_selects_the_exact_platform_artifact() {
    let asset = zip_fixture();
    let hash = hex_sha256(&asset);
    let server = FixtureServer::start(asset.clone());
    server.set_release(
        "0.6.94",
        "Kite-v0.6.94-windows-x64.zip",
        &hash,
        asset.len() as u64,
    );
    let root = temporary_root("check");
    let mut api = fixture_api(&server, &root);
    let result = api
        .invoke(
            "updater_check",
            json!({ "target": "windows-x86_64" }),
            ExecutionContext {
                read_only: true,
                ..confirmed_context("updater-check")
            },
        )
        .expect("updater check");
    assert!(!result.changed);
    assert_eq!(result.data["update_available"], true);
    assert_eq!(result.data["reason"], "newer");
    assert_eq!(result.data["source"], "release_api");
    assert_eq!(result.data["artifact"]["target"], "windows-x86_64");
    assert_eq!(
        result.data["artifact"]["asset_name"],
        "Kite-v0.6.94-windows-x64.zip"
    );
    assert_eq!(result.data["artifact"]["sha256"], hash);
    assert_eq!(
        result.data["artifact"]["artifact_id"],
        format!("kite:stable:windows-x86_64:v0.6.94:sha256:{hash}")
    );
    assert_eq!(
        result.data["install_support"]["requires_confirmation"],
        true
    );
    assert_eq!(result.data["install_support"]["supported"], true);
    assert!(
        result.data["install_support"]["target_path"]
            .as_str()
            .is_some_and(|path| path.ends_with("fixture-Kite.exe"))
    );
    let _ = fs::remove_dir_all(root);
}

#[test]
fn updater_check_reports_up_to_date_and_rejects_ambiguous_assets() {
    let asset = zip_fixture();
    let hash = hex_sha256(&asset);
    let server = FixtureServer::start(asset.clone());
    server.set_release(
        "0.6.93",
        "Kite-v0.6.93-windows-x64.zip",
        &hash,
        asset.len() as u64,
    );
    let root = temporary_root("check-up-to-date");
    let mut api = fixture_api(&server, &root);
    let current = api
        .invoke(
            "updater_check",
            json!({ "target": "windows-x86_64" }),
            confirmed_context("updater-check-current"),
        )
        .expect("current check");
    assert_eq!(current.data["reason"], "up_to_date");
    assert_eq!(current.data["update_available"], false);
    assert!(current.data["artifact"].is_null());

    let version = "0.6.94";
    let asset_name = "Kite-v0.6.94-windows-x64.zip";
    server.set_release(version, asset_name, &hash, asset.len() as u64);
    let mut release = serde_json::from_slice::<Value>(&server.state.lock().unwrap().release_json)
        .expect("release json");
    let duplicate = release["assets"][0].clone();
    release["assets"].as_array_mut().unwrap().push(duplicate);
    server.set_release_json(release);
    let error = api
        .invoke(
            "updater_check",
            json!({ "target": "windows-x86_64" }),
            confirmed_context("updater-check-ambiguous"),
        )
        .expect_err("ambiguous assets must fail");
    assert_eq!(error.code, "updater_asset_ambiguous");
    let _ = fs::remove_dir_all(root);
}

#[test]
fn updater_stable_check_falls_back_to_release_page_and_handles_unknown_size() {
    let asset = zip_fixture();
    let hash = hex_sha256(&asset);
    let server = FixtureServer::start(asset.clone());
    server.set_release(
        "0.6.94",
        "Kite-v0.6.94-windows-x64.zip",
        &hash,
        asset.len() as u64,
    );
    server.set_release_latest_status(403);

    let root = temporary_root("stable-page-fallback");
    let mut api = fixture_api(&server, &root);
    let checked = api
        .invoke(
            "updater_check",
            json!({ "target": "windows-x86_64" }),
            confirmed_context("updater-stable-page-fallback"),
        )
        .expect("stable page fallback check");
    assert_eq!(checked.data["source"], "release_page_fallback");
    assert_eq!(checked.data["latest"]["version"], "0.6.94");
    assert_eq!(checked.data["artifact"]["size"], 0);
    assert_eq!(
        checked.data["artifact"]["asset_name"],
        "Kite-v0.6.94-windows-x64.zip"
    );

    let artifact = checked.data["artifact"].clone();
    let downloaded = invoke_terminal(
        &mut api,
        "updater_download",
        json!({
            "artifact": artifact.clone(),
            "resume_policy": "auto",
            "wait_ms": 0,
        }),
        confirmed_context("updater-page-fallback-download"),
    );
    assert_eq!(
        downloaded.data["operation"]["state"], "succeeded",
        "download snapshot: {}",
        downloaded.data
    );
    let artifact_path = downloaded.data["operation"]["result"]["artifact_path"]
        .as_str()
        .expect("artifact path")
        .to_string();
    assert!(fs::metadata(&artifact_path).unwrap().len() > 0);

    let verified = invoke_terminal(
        &mut api,
        "updater_verify",
        json!({
            "artifact_path": artifact_path,
            "expected": artifact,
            "wait_ms": 0,
        }),
        confirmed_context("updater-page-fallback-verify"),
    );
    assert_eq!(verified.data["operation"]["state"], "succeeded");
    assert_eq!(verified.data["operation"]["result"]["size_matches"], true);
    let _ = fs::remove_dir_all(root);
}

#[test]
fn updater_stable_check_falls_back_when_api_artifact_is_unusable() {
    let asset = zip_fixture();
    let hash = hex_sha256(&asset);
    let server = FixtureServer::start(asset.clone());
    server.set_release(
        "0.6.94",
        "Kite-v0.6.94-windows-x64.zip",
        &hash,
        asset.len() as u64,
    );
    let mut release = serde_json::from_slice::<Value>(&server.state.lock().unwrap().release_json)
        .expect("release json");
    release["assets"][0]["digest"] = Value::Null;
    server.set_release_json(release);

    let root = temporary_root("stable-resolution-fallback");
    let mut api = fixture_api(&server, &root);
    let checked = api
        .invoke(
            "updater_check",
            json!({ "target": "windows-x86_64" }),
            confirmed_context("updater-stable-resolution-fallback"),
        )
        .expect("stable resolution fallback check");
    assert_eq!(checked.data["source"], "release_page_fallback");
    assert_eq!(checked.data["latest"]["version"], "0.6.94");
    assert_eq!(checked.data["artifact"]["size"], 0);
    let _ = fs::remove_dir_all(root);
}

#[test]
fn updater_check_auto_follows_preview_channel_and_skips_unrelated_assets() {
    let asset = zip_fixture();
    let hash = hex_sha256(&asset);
    let server = FixtureServer::start(asset.clone());
    let windows_preview = server.release_value(
        "0.6.94-preview.2",
        "Kite-v0.6.94-preview.2-windows-x64.zip",
        &hash,
        asset.len() as u64,
    );
    let macos_only_preview = server.release_value(
        "0.6.94-preview.3",
        "Kite-v0.6.94-preview.3-macOS-arm64.zip",
        &hash,
        asset.len() as u64,
    );
    let stable = server.release_value(
        "0.6.93",
        "Kite-v0.6.93-windows-x64.zip",
        &hash,
        asset.len() as u64,
    );
    server.set_releases(vec![windows_preview, macos_only_preview, stable]);

    let root = temporary_root("preview-check");
    let mut api = fixture_api_for(&server, &root, "0.6.94-preview.1");
    let checked = api
        .invoke(
            "updater_check",
            json!({
                "channel": "auto",
                "target": "windows-x86_64",
            }),
            confirmed_context("updater-preview-check"),
        )
        .expect("preview check");
    assert_eq!(checked.data["channel"], "preview");
    assert_eq!(checked.data["latest"]["version"], "0.6.94-preview.2");
    assert_eq!(checked.data["update_available"], true);
    assert_eq!(checked.data["artifact"]["channel"], "preview");
    assert_eq!(
        checked.data["artifact"]["asset_name"],
        "Kite-v0.6.94-preview.2-windows-x64.zip"
    );
    assert_eq!(
        checked.data["artifact"]["artifact_id"],
        format!("kite:preview:windows-x86_64:v0.6.94-preview.2:sha256:{hash}")
    );

    let stable = api
        .invoke(
            "updater_check",
            json!({
                "channel": "stable",
                "target": "windows-x86_64",
            }),
            confirmed_context("updater-stable-check"),
        )
        .expect("stable check");
    assert_eq!(stable.data["channel"], "stable");
    assert_eq!(stable.data["latest"]["version"], "0.6.93");
    assert_eq!(stable.data["reason"], "current_newer");
    assert_eq!(stable.data["update_available"], false);
    let _ = fs::remove_dir_all(root);
}

#[test]
fn updater_preview_check_falls_back_to_the_release_feed_when_the_api_is_limited() {
    let asset = zip_fixture();
    let hash = hex_sha256(&asset);
    let server = FixtureServer::start(asset.clone());
    let windows_preview = server.release_value(
        "0.6.94-preview.2",
        "Kite-v0.6.94-preview.2-windows-x64.zip",
        &hash,
        asset.len() as u64,
    );
    let macos_only_preview = server.release_value(
        "0.6.94-preview.3",
        "Kite-v0.6.94-preview.3-macOS-arm64.zip",
        &hash,
        asset.len() as u64,
    );
    let feed = format!(
        "<?xml version=\"1.0\"?><feed xmlns=\"http://www.w3.org/2005/Atom\">{}{}</feed>",
        "<entry><updated>2026-12-23T01:00:00Z</updated><link rel=\"alternate\" href=\"https://github.com/Nea541/Kite/releases/tag/v0.6.94-preview.3\"/></entry>",
        "<entry><updated>2026-12-23T00:00:00Z</updated><link rel=\"alternate\" href=\"https://github.com/Nea541/Kite/releases/tag/v0.6.94-preview.2\"/></entry>"
    );
    server.set_releases(vec![windows_preview, macos_only_preview]);
    server.set_release_list_failure(Some(feed));

    let root = temporary_root("preview-feed");
    let mut api = fixture_api_for(&server, &root, "0.6.94-preview.1");
    let checked = api
        .invoke(
            "updater_check",
            json!({
                "channel": "auto",
                "target": "windows-x86_64",
            }),
            confirmed_context("updater-preview-feed"),
        )
        .expect("preview feed check");
    assert_eq!(checked.data["channel"], "preview");
    assert_eq!(checked.data["source"], "release_feed_fallback");
    assert_eq!(checked.data["latest"]["version"], "0.6.94-preview.2");
    assert_eq!(checked.data["artifact"]["channel"], "preview");
    assert_eq!(
        checked.data["artifact"]["asset_name"],
        "Kite-v0.6.94-preview.2-windows-x64.zip"
    );
    let _ = fs::remove_dir_all(root);
}

#[test]
fn updater_explicit_preview_channel_selects_a_prerelease_for_stable_clients() {
    let asset = zip_fixture();
    let hash = hex_sha256(&asset);
    let server = FixtureServer::start(asset.clone());
    let preview = server.release_value(
        "0.6.94-preview.2",
        "Kite-v0.6.94-preview.2-windows-x64.zip",
        &hash,
        asset.len() as u64,
    );
    let stable = server.release_value(
        "0.6.93",
        "Kite-v0.6.93-windows-x64.zip",
        &hash,
        asset.len() as u64,
    );
    server.set_releases(vec![preview, stable]);

    let root = temporary_root("preview-opt-in");
    let mut api = fixture_api(&server, &root);
    let checked = api
        .invoke(
            "updater_check",
            json!({
                "channel": "preview",
                "target": "windows-x86_64",
            }),
            confirmed_context("updater-preview-opt-in"),
        )
        .expect("preview opt-in check");
    assert_eq!(checked.data["channel"], "preview");
    assert_eq!(checked.data["latest"]["version"], "0.6.94-preview.2");
    assert_eq!(checked.data["update_available"], true);
    let _ = fs::remove_dir_all(root);
}

#[test]
fn updater_preview_artifact_downloads_verifies_and_installs() {
    let asset = zip_fixture();
    let hash = hex_sha256(&asset);
    let server = FixtureServer::start(asset.clone());
    let version = "0.6.94-preview.2";
    let asset_name = "Kite-v0.6.94-preview.2-windows-x64.zip";
    server.set_release(version, asset_name, &hash, asset.len() as u64);

    let root = temporary_root("preview-install");
    let mut api = fixture_api_for(&server, &root, "0.6.94-preview.1");
    let checked = api
        .invoke(
            "updater_check",
            json!({ "target": "windows-x86_64" }),
            confirmed_context("updater-preview-flow-check"),
        )
        .expect("preview check");
    let artifact = checked.data["artifact"].clone();
    assert_eq!(artifact["channel"], "preview");

    let downloaded = invoke_terminal(
        &mut api,
        "updater_download",
        json!({ "artifact": artifact.clone(), "wait_ms": 0 }),
        confirmed_context("updater-preview-download"),
    );
    assert_eq!(downloaded.data["operation"]["state"], "succeeded");
    let artifact_path = downloaded.data["operation"]["result"]["artifact_path"]
        .as_str()
        .expect("artifact path")
        .to_string();
    assert!(artifact_path.ends_with(asset_name));

    let verified = invoke_terminal(
        &mut api,
        "updater_verify",
        json!({
            "artifact_path": artifact_path.clone(),
            "expected": artifact.clone(),
            "wait_ms": 0,
        }),
        confirmed_context("updater-preview-verify"),
    );
    assert_eq!(verified.data["operation"]["state"], "succeeded");

    let installed = invoke_terminal(
        &mut api,
        "updater_install",
        json!({
            "artifact_path": artifact_path,
            "artifact": artifact,
            "confirmed_version": version,
            "restart": true,
            "wait_for_handoff_ms": 5_000,
        }),
        confirmed_context("updater-preview-install"),
    );
    assert_eq!(installed.data["operation"]["state"], "handed_off");
    let helper_invocation = root.join("Kite").join("updates").join(format!(
        "helper-{}.json",
        installed.data["operation"]["operation_id"]
            .as_str()
            .expect("install operation id")
    ));
    let invocation: Value =
        serde_json::from_slice(&fs::read(&helper_invocation).expect("read fake helper invocation"))
            .expect("parse fake helper invocation");
    assert_eq!(invocation["expected_version"], version);
    assert_eq!(
        downloaded.data["operation"]["result"]["artifact"]["channel"],
        "preview"
    );
    let _ = fs::remove_dir_all(root);
}

#[test]
fn updater_download_verify_and_install_share_one_artifact_identity() {
    let asset = zip_fixture();
    let hash = hex_sha256(&asset);
    let server = FixtureServer::start(asset.clone());
    server.set_release(
        "0.6.94",
        "Kite-v0.6.94-windows-x64.zip",
        &hash,
        asset.len() as u64,
    );
    let root = temporary_root("download-install");
    let mut api = fixture_api(&server, &root);
    let checked = api
        .invoke(
            "updater_check",
            json!({ "target": "windows-x86_64" }),
            confirmed_context("updater-download-check"),
        )
        .expect("updater check");
    let artifact = checked.data["artifact"].clone();

    let read_only = api
        .invoke(
            "updater_download",
            json!({ "artifact": artifact.clone() }),
            ExecutionContext {
                trace_id: "updater-download-read-only".to_string(),
                read_only: true,
                confirmed: true,
                ..ExecutionContext::default()
            },
        )
        .expect_err("read-only download must fail");
    assert_eq!(read_only.code, "read_only_mode");

    let downloaded = invoke_terminal(
        &mut api,
        "updater_download",
        json!({
            "artifact": artifact.clone(),
            "resume_policy": "auto",
            "wait_ms": 0,
        }),
        confirmed_context("updater-download"),
    );
    assert_eq!(
        downloaded.data["operation"]["state"], "succeeded",
        "download snapshot: {}",
        downloaded.data
    );
    let artifact_path = downloaded.data["operation"]["result"]["artifact_path"]
        .as_str()
        .expect("artifact path")
        .to_string();
    assert!(Path::new(&artifact_path).is_file());
    assert_eq!(
        downloaded.data["operation"]["result"]["artifact"]["artifact_id"],
        artifact["artifact_id"]
    );
    assert!(
        downloaded.data["events"]
            .as_array()
            .unwrap()
            .iter()
            .any(|event| event["type"] == "artifact_verified")
    );
    let reused = api
        .invoke(
            "updater_download",
            json!({ "artifact": artifact.clone(), "wait_ms": 0 }),
            confirmed_context("updater-download-reuse"),
        )
        .expect("reuse downloaded artifact");
    assert_eq!(reused.data["operation"]["state"], "succeeded");
    assert_eq!(reused.data["operation"]["result"]["reused_existing"], true);
    assert!(!reused.changed);

    let verified = invoke_terminal(
        &mut api,
        "updater_verify",
        json!({
            "artifact_path": artifact_path.clone(),
            "expected": artifact.clone(),
            "wait_ms": 0,
        }),
        confirmed_context("updater-verify"),
    );
    assert_eq!(verified.data["operation"]["state"], "succeeded");
    assert_eq!(
        verified.data["operation"]["result"]["identity_scope"],
        "release"
    );
    assert_eq!(verified.data["operation"]["result"]["verified"], true);

    let unconfirmed = api
        .invoke(
            "updater_install",
            json!({
                "artifact_path": artifact_path,
                "artifact": artifact.clone(),
                "confirmed_version": "0.6.94",
                "restart": true,
            }),
            ExecutionContext {
                trace_id: "updater-install-unconfirmed".to_string(),
                ..ExecutionContext::default()
            },
        )
        .expect_err("install without confirmation must fail");
    assert_eq!(unconfirmed.kind, CoreErrorKind::Forbidden);
    assert_eq!(unconfirmed.code, "confirmation_required");

    let mismatch = api
        .invoke(
            "updater_install",
            json!({
                "artifact_path": artifact_path,
                "artifact": artifact.clone(),
                "confirmed_version": "0.6.95",
                "restart": true,
            }),
            confirmed_context("updater-install-mismatch"),
        )
        .expect_err("confirmation mismatch must fail");
    assert_eq!(mismatch.code, "confirmation_mismatch");

    let expected_artifact_sha256 = artifact["sha256"].as_str().unwrap().to_string();
    let installed = invoke_terminal(
        &mut api,
        "updater_install",
        json!({
            "artifact_path": artifact_path.clone(),
            "artifact": artifact,
            "confirmed_version": "0.6.94",
            "restart": true,
            "wait_for_handoff_ms": 5_000,
        }),
        confirmed_context("updater-install"),
    );
    assert_eq!(installed.data["operation"]["state"], "handed_off");
    assert!(installed.changed);
    let journal = installed.data["operation"]["partial"]["install_journal_path"]
        .as_str()
        .expect("install journal");
    assert!(Path::new(journal).is_file());
    assert_eq!(
        installed.data["operation"]["result"]["install_verified"],
        false
    );
    assert_eq!(
        installed.data["operation"]["recovery"]["kind"],
        "verify_on_next_launch"
    );
    let helper_invocation = root.join("Kite").join("updates").join(format!(
        "helper-{}.json",
        installed.data["operation"]["operation_id"]
            .as_str()
            .unwrap()
    ));
    let invocation: Value =
        serde_json::from_slice(&fs::read(&helper_invocation).expect("read fake helper invocation"))
            .expect("parse fake helper invocation");
    assert_eq!(invocation["expected_version"], "0.6.94");
    assert_eq!(invocation["expected_sha256"], expected_artifact_sha256);
    let _ = fs::remove_dir_all(root);
}

#[test]
fn updater_status_maps_a_durable_install_journal_without_a_live_operation() {
    let asset = zip_fixture();
    let server = FixtureServer::start(asset);
    let root = temporary_root("journal-only");
    let updates = root.join("Kite").join("updates");
    fs::create_dir_all(&updates).expect("create journal directory");
    let operation_id = "uop_fixture_journal";
    let journal_path = updates.join(format!("install-{operation_id}.json"));
    fs::write(
        &journal_path,
        serde_json::to_vec_pretty(&json!({
            "schema_version": 1,
            "operation_id": operation_id,
            "artifact_id": "kite:stable:windows-x86_64:v0.6.94:sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
            "artifact_sha256": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
            "artifact_path": "fixture.zip",
            "version": "0.6.94",
            "target": "windows-x86_64",
            "target_path": "fixture-Kite.exe",
            "helper_pid": 4242,
            "helper_log_path": updates.join("update.log").to_string_lossy(),
            "state": "waiting_for_exit",
            "phase": "waiting_for_exit",
            "backup_path": "backup-fixture",
            "staging_path": "staging-fixture",
            "rollback_attempted": false,
            "rollback_succeeded": null,
            "started_at_unix_ms": 1,
            "updated_at_unix_ms": 2,
            "finished_at_unix_ms": null,
            "launch_succeeded": false,
            "error": null,
            "artifact": null
        }))
        .unwrap(),
    )
    .expect("write fixture journal");
    let mut api = fixture_api(&server, &root);
    let status = api
        .invoke(
            "updater_status",
            json!({ "operation_id": operation_id }),
            ExecutionContext {
                trace_id: "updater-journal-status".to_string(),
                read_only: true,
                ..ExecutionContext::default()
            },
        )
        .expect("journal-only status");
    assert!(!status.changed);
    assert_eq!(status.data["journal_only"], true);
    assert_eq!(status.data["operation"]["state"], "handed_off");
    assert_eq!(
        status.data["operation"]["partial"]["install_journal_path"],
        journal_path.to_string_lossy().as_ref()
    );
    let _ = fs::remove_dir_all(root);
}

#[test]
fn updater_download_checksum_failure_never_publishes_the_artifact() {
    let asset = zip_fixture();
    let actual_hash = hex_sha256(&asset);
    let server = FixtureServer::start(asset.clone());
    server.set_release(
        "0.6.94",
        "Kite-v0.6.94-windows-x64.zip",
        &actual_hash,
        asset.len() as u64,
    );
    let root = temporary_root("checksum-failure");
    let mut api = fixture_api(&server, &root);
    let checked = api
        .invoke(
            "updater_check",
            json!({ "target": "windows-x86_64" }),
            confirmed_context("updater-checksum-check"),
        )
        .expect("updater check");
    let mut artifact = checked.data["artifact"].clone();
    let bad_hash = "00".repeat(32);
    artifact["sha256"] = json!(bad_hash);
    artifact["artifact_id"] = json!(format!(
        "kite:stable:windows-x86_64:v0.6.94:sha256:{bad_hash}"
    ));
    let failed = invoke_terminal(
        &mut api,
        "updater_download",
        json!({ "artifact": artifact, "wait_ms": 0 }),
        confirmed_context("updater-checksum-download"),
    );
    assert_eq!(
        failed.data["operation"]["state"], "failed",
        "download snapshot: {}",
        failed.data
    );
    assert_eq!(
        failed.data["operation"]["error"]["code"],
        "updater_checksum_mismatch"
    );
    let final_path = root
        .join("Kite")
        .join("updates")
        .join("0.6.94")
        .join("Kite-v0.6.94-windows-x64.zip");
    assert!(!final_path.exists());
    let _ = fs::remove_dir_all(root);
}

#[test]
fn updater_download_cancellation_preserves_partial_and_resumes_with_range() {
    let asset = (0..1024 * 1024)
        .map(|index| (index % 251) as u8)
        .collect::<Vec<_>>();
    let hash = hex_sha256(&asset);
    let server = FixtureServer::start(asset.clone());
    server.set_release(
        "0.6.94",
        "Kite-v0.6.94-windows-x64.zip",
        &hash,
        asset.len() as u64,
    );
    let root = temporary_root("cancel-resume");
    let mut api = fixture_api(&server, &root);
    let checked = api
        .invoke(
            "updater_check",
            json!({ "target": "windows-x86_64" }),
            confirmed_context("updater-cancel-check"),
        )
        .expect("updater check");
    let artifact = checked.data["artifact"].clone();
    let started = api
        .invoke(
            "updater_download",
            json!({ "artifact": artifact.clone(), "wait_ms": 0 }),
            confirmed_context("updater-cancel-download"),
        )
        .expect("updater download start");
    let operation_id = started.data["operation"]["operation_id"]
        .as_str()
        .unwrap()
        .to_string();
    let partial = root
        .join("Kite")
        .join("updates")
        .join("0.6.94")
        .join("Kite-v0.6.94-windows-x64.zip.part");
    let meta = root
        .join("Kite")
        .join("updates")
        .join("0.6.94")
        .join("Kite-v0.6.94-windows-x64.zip.part.meta.json");
    let deadline = Instant::now() + Duration::from_secs(10);
    while fs::metadata(&partial)
        .map(|metadata| metadata.len())
        .unwrap_or(0)
        == 0
    {
        assert!(Instant::now() < deadline, "partial download did not start");
        thread::sleep(Duration::from_millis(10));
    }
    let cancelled = api
        .invoke(
            "updater_cancel",
            json!({ "operation_id": operation_id, "wait_ms": 5_000 }),
            confirmed_context("updater-cancel"),
        )
        .expect("cancel updater");
    assert_eq!(cancelled.data["cancel_result"], "requested");
    assert_eq!(cancelled.data["operation"]["state"], "cancelled");
    assert!(partial.is_file());
    assert!(meta.is_file());
    assert!(
        cancelled.data["operation"]["recovery"]["resume_supported"] == true,
        "cancel snapshot: {}",
        cancelled.data
    );

    server.set_delay(Duration::ZERO);
    let resumed = invoke_terminal(
        &mut api,
        "updater_download",
        json!({
            "artifact": artifact,
            "resume_policy": "auto",
            "wait_ms": 0,
        }),
        confirmed_context("updater-resume"),
    );
    assert_eq!(
        resumed.data["operation"]["state"], "succeeded",
        "resume snapshot: {}",
        resumed.data
    );
    assert!(
        resumed.data["operation"]["result"]["resumed_from_bytes"]
            .as_u64()
            .unwrap_or(0)
            > 0
    );
    assert!(
        Path::new(
            resumed.data["operation"]["result"]["artifact_path"]
                .as_str()
                .unwrap()
        )
        .is_file()
    );
    let _ = fs::remove_dir_all(root);
}

#[test]
fn updater_download_timeout_keeps_recoverable_partial_state() {
    let asset = (0..512 * 1024)
        .map(|index| (index % 239) as u8)
        .collect::<Vec<_>>();
    let hash = hex_sha256(&asset);
    let server = FixtureServer::start(asset.clone());
    server.set_release(
        "0.6.94",
        "Kite-v0.6.94-windows-x64.zip",
        &hash,
        asset.len() as u64,
    );
    let root = temporary_root("timeout");
    let mut api = fixture_api(&server, &root);
    let checked = api
        .invoke(
            "updater_check",
            json!({ "target": "windows-x86_64" }),
            confirmed_context("updater-timeout-check"),
        )
        .expect("updater check");
    let timed_out = invoke_terminal(
        &mut api,
        "updater_download",
        json!({
            "artifact": checked.data["artifact"].clone(),
            "operation_timeout_ms": 1,
            "wait_ms": 0,
        }),
        confirmed_context("updater-timeout"),
    );
    assert_eq!(timed_out.data["operation"]["state"], "timed_out");
    assert_eq!(
        timed_out.data["operation"]["error"]["code"],
        "updater_timeout"
    );
    assert_eq!(
        timed_out.data["operation"]["recovery"]["resume_supported"],
        true
    );
    let _ = fs::remove_dir_all(root);
}

#[test]
fn updater_accepts_release_bound_macos_app_bundle_fixture() {
    let asset = macos_zip_fixture();
    let hash = hex_sha256(&asset);
    let asset_name = "Kite-v0.6.94-macOS-arm64.zip";
    let server = FixtureServer::start(asset.clone());
    let root = temporary_root("macos-app-bundle");
    let artifact_path = root.join("Kite-v0.6.94-macOS-arm64.zip");
    fs::write(&artifact_path, &asset).expect("write macOS artifact");
    let capability = UpdaterCapability::for_fixture(
        &server.base_url,
        root.clone(),
        "0.6.93",
        UpdaterTarget::MacOSArm64,
    )
    .expect("macOS updater capability");
    let mut api = CoreApi::with_updater_capability(capability);
    let artifact = json!({
        "artifact_id": format!("kite:stable:macos-aarch64:v0.6.94:sha256:{hash}"),
        "release_tag": "v0.6.94",
        "version": "0.6.94",
        "channel": "stable",
        "target": "macos-aarch64",
        "asset_name": asset_name,
        "asset_url": format!("{}/releases/download/v0.6.94/{asset_name}", server.base_url),
        "size": asset.len(),
        "sha256": hash,
        "release_bound": true
    });
    let verified = invoke_terminal(
        &mut api,
        "updater_verify",
        json!({
            "artifact_path": artifact_path.to_string_lossy(),
            "expected": artifact.clone(),
            "wait_ms": 0,
        }),
        confirmed_context("updater-verify-macos"),
    );
    assert_eq!(verified.data["operation"]["state"], "succeeded");

    let installed = invoke_terminal(
        &mut api,
        "updater_install",
        json!({
            "artifact_path": artifact_path.to_string_lossy(),
            "artifact": artifact,
            "confirmed_version": "0.6.94",
            "restart": true,
            "wait_for_handoff_ms": 5_000,
        }),
        confirmed_context("updater-install-macos"),
    );
    assert_eq!(installed.data["operation"]["state"], "handed_off");
    assert_eq!(
        installed.data["operation"]["artifact"]["target"],
        "macos-aarch64"
    );
    assert!(
        Path::new(
            installed.data["operation"]["partial"]["install_journal_path"]
                .as_str()
                .expect("macOS install journal")
        )
        .is_file()
    );
    let _ = fs::remove_dir_all(root);
}

#[test]
fn updater_verify_reports_local_scope_and_size_failure() {
    let root = temporary_root("verify-local");
    let path = root.join("artifact.bin");
    fs::write(&path, b"local-fixture").expect("write local artifact");
    let hash = hex_sha256(b"local-fixture");
    let mut api = CoreApi::new();
    let verified = invoke_terminal(
        &mut api,
        "updater_verify",
        json!({
            "artifact_path": path,
            "expected": {
                "artifact_id": null,
                "release_tag": null,
                "version": null,
                "channel": null,
                "target": "windows-x86_64",
                "asset_name": "artifact.bin",
                "asset_url": null,
                "size": 13,
                "sha256": hash,
                "release_bound": false
            },
            "wait_ms": 0,
        }),
        confirmed_context("updater-verify-local"),
    );
    assert_eq!(verified.data["operation"]["state"], "succeeded");
    assert_eq!(
        verified.data["operation"]["result"]["identity_scope"],
        "local"
    );

    let replacement = root.join("replacement.bin");
    fs::write(&replacement, b"local-changed").expect("write replacement artifact");
    fs::remove_file(&path).expect("remove verified artifact");
    fs::rename(&replacement, &path).expect("replace verified artifact");
    let changed = invoke_terminal(
        &mut api,
        "updater_verify",
        json!({
            "artifact_path": path,
            "expected": {
                "artifact_id": null,
                "release_tag": null,
                "version": null,
                "channel": null,
                "target": "windows-x86_64",
                "asset_name": "artifact.bin",
                "asset_url": null,
                "size": 13,
                "sha256": hash,
                "release_bound": false
            },
            "wait_ms": 0,
        }),
        confirmed_context("updater-verify-replaced-artifact"),
    );
    assert_eq!(changed.data["operation"]["state"], "failed");
    assert_eq!(
        changed.data["operation"]["error"]["code"],
        "updater_checksum_mismatch"
    );

    let mismatch = invoke_terminal(
        &mut api,
        "updater_verify",
        json!({
            "artifact_path": path,
            "expected": {
                "artifact_id": null,
                "release_tag": null,
                "version": null,
                "channel": null,
                "target": "windows-x86_64",
                "asset_name": "artifact.bin",
                "asset_url": null,
                "size": 12,
                "sha256": hash,
                "release_bound": false
            },
            "wait_ms": 0,
        }),
        confirmed_context("updater-verify-size"),
    );
    assert_eq!(mismatch.data["operation"]["state"], "failed");
    assert_eq!(
        mismatch.data["operation"]["error"]["code"],
        "updater_size_mismatch"
    );
    let _ = fs::remove_dir_all(root);
}

#[cfg(feature = "performance")]
#[test]
#[ignore = "manual focused measurement for the large-file verification receipt"]
fn updater_sha256_large_file_receipt_latency() {
    const FILE_BYTES: u64 = 256 * 1024 * 1024;
    let root = temporary_root("sha256-receipt-latency");
    fs::create_dir_all(&root).expect("create receipt performance directory");
    let path = root.join("large.bin");
    let file = fs::File::create(&path).expect("create large receipt fixture");
    file.set_len(FILE_BYTES)
        .expect("size large receipt fixture");
    drop(file);

    let cold_started = Instant::now();
    let expected = kite_core::updater::sha256_file_for_performance(&path)
        .expect("warm large verification receipt");
    let cold_ms = cold_started.elapsed().as_secs_f64() * 1_000.0;
    let mut durations = Vec::new();
    for _ in 0..10 {
        let started = Instant::now();
        let digest = kite_core::updater::sha256_file_for_performance(&path)
            .expect("reuse large verification receipt");
        durations.push(started.elapsed().as_secs_f64() * 1_000.0);
        assert_eq!(digest, expected);
    }
    durations.sort_by(f64::total_cmp);
    let p50 = durations[durations.len() / 2];
    let p95_index = ((durations.len() - 1) as f64 * 0.95).ceil() as usize;
    eprintln!(
        "sha256 identity receipt, {} MiB: cold={cold_ms:.3} ms p50={p50:.3} ms p95={:.3} ms samples={}",
        FILE_BYTES / 1024 / 1024,
        durations[p95_index],
        durations.len()
    );
    let _ = fs::remove_dir_all(root);
}

#[test]
fn updater_route_uses_configured_http_proxy_for_check_and_download() {
    let asset = zip_fixture();
    let hash = hex_sha256(&asset);
    let server = FixtureServer::start(asset.clone());
    server.set_release(
        "0.6.94",
        "Kite-v0.6.94-windows-x64.zip",
        &hash,
        asset.len() as u64,
    );
    let proxy = server
        .base_url
        .strip_prefix("http://")
        .expect("fixture address")
        .to_string();
    let root = temporary_root("route-proxy");
    let mut api = fixture_api(&server, &root);

    let checked = api
        .invoke(
            "updater_check",
            json!({
                "target": "windows-x86_64",
                "download_route": proxy
            }),
            confirmed_context("route-proxy-check"),
        )
        .expect("route check");
    assert_eq!(checked.data["source"], "release_api");
    assert_eq!(checked.data["route_used"]["kind"], "http_proxy");
    assert_eq!(checked.data["route_used"]["host"], proxy);
    assert_eq!(checked.data["route_used"]["fell_back"], false);
    assert!(
        server.requests().first().is_some_and(|target| {
            target.starts_with("http://") && target.contains("/api/releases/latest")
        }),
        "configured proxy must carry the API request: {:?}",
        server.requests()
    );

    let artifact = checked.data["artifact"].clone();
    let downloaded = invoke_terminal(
        &mut api,
        "updater_download",
        json!({
            "artifact": artifact,
            "download_route": proxy,
            "wait_ms": 0,
        }),
        confirmed_context("route-proxy-download"),
    );
    assert_eq!(
        downloaded.data["operation"]["state"], "succeeded",
        "download snapshot: {}",
        downloaded.data
    );
    assert_eq!(
        downloaded.data["operation"]["result"]["route_used"]["kind"],
        "http_proxy"
    );
    assert_eq!(
        downloaded.data["operation"]["result"]["route_used"]["fell_back"],
        false
    );
    assert!(
        server.requests().iter().any(|target| {
            target.starts_with("http://") && target.contains("/releases/download/")
        }),
        "configured proxy must carry the artifact request: {:?}",
        server.requests()
    );

    let _ = fs::remove_dir_all(root);
}

#[test]
fn updater_route_falls_back_to_github_when_proxy_fails() {
    let asset = zip_fixture();
    let hash = hex_sha256(&asset);
    let server = FixtureServer::start(asset.clone());
    server.set_release(
        "0.6.94",
        "Kite-v0.6.94-windows-x64.zip",
        &hash,
        asset.len() as u64,
    );
    let listener = TcpListener::bind("127.0.0.1:0").expect("reserve dead proxy port");
    let dead_proxy = listener.local_addr().unwrap().to_string();
    drop(listener);
    let root = temporary_root("route-fallback");
    let mut api = fixture_api(&server, &root);

    let checked = api
        .invoke(
            "updater_check",
            json!({
                "target": "windows-x86_64",
                "download_route": dead_proxy
            }),
            confirmed_context("route-fallback-check"),
        )
        .expect("direct fallback check");
    assert_eq!(checked.data["source"], "release_api");
    assert_eq!(checked.data["route_used"]["kind"], "http_proxy");
    assert_eq!(checked.data["route_used"]["host"], dead_proxy);
    assert_eq!(checked.data["route_used"]["fell_back"], true);
    assert!(
        checked.data["route_used"]["fallback_reason"]
            .as_str()
            .is_some_and(|reason| !reason.is_empty())
    );
    assert!(
        server
            .requests()
            .first()
            .is_some_and(|target| target == "/api/releases/latest"),
        "fallback must reach the fixture directly: {:?}",
        server.requests()
    );

    let _ = fs::remove_dir_all(root);
}

#[test]
fn updater_route_retries_direct_when_proxy_asset_fails_integrity() {
    let asset = zip_fixture();
    let hash = hex_sha256(&asset);
    let server = FixtureServer::start(asset.clone());
    server.set_release(
        "0.6.94",
        "Kite-v0.6.94-windows-x64.zip",
        &hash,
        asset.len() as u64,
    );
    let proxy = server
        .base_url
        .strip_prefix("http://")
        .expect("fixture address")
        .to_string();
    let root = temporary_root("route-integrity");
    let mut api = fixture_api(&server, &root);
    let checked = api
        .invoke(
            "updater_check",
            json!({
                "target": "windows-x86_64",
                "download_route": proxy
            }),
            confirmed_context("route-integrity-check"),
        )
        .expect("route integrity check");
    let artifact = checked.data["artifact"].clone();
    server.set_corrupt_proxy_asset(true);

    let downloaded = invoke_terminal(
        &mut api,
        "updater_download",
        json!({
            "artifact": artifact,
            "download_route": proxy,
            "wait_ms": 0,
        }),
        confirmed_context("route-integrity-download"),
    );
    assert_eq!(
        downloaded.data["operation"]["state"], "succeeded",
        "download snapshot: {}",
        downloaded.data
    );
    assert_eq!(
        downloaded.data["operation"]["result"]["route_used"]["fell_back"],
        true
    );
    assert!(
        downloaded.data["operation"]["result"]["route_used"]["fallback_reason"]
            .as_str()
            .is_some_and(|reason| reason.contains("SHA-256"))
    );
    let download_requests = server
        .requests()
        .into_iter()
        .filter(|target| target.contains("/releases/download/"))
        .collect::<Vec<_>>();
    assert!(
        download_requests
            .iter()
            .any(|target| target.starts_with("http://")),
        "route download must be attempted first: {download_requests:?}"
    );
    assert!(
        download_requests
            .iter()
            .any(|target| target.starts_with("/releases/download/")),
        "direct GitHub retry must follow the bad mirror artifact: {download_requests:?}"
    );

    let _ = fs::remove_dir_all(root);
}

#[test]
fn updater_route_carries_stable_page_and_checksum_fallback_requests() {
    let asset = zip_fixture();
    let hash = hex_sha256(&asset);
    let server = FixtureServer::start(asset.clone());
    server.set_release(
        "0.6.94",
        "Kite-v0.6.94-windows-x64.zip",
        &hash,
        asset.len() as u64,
    );
    server.set_release_latest_status(403);
    let proxy = server
        .base_url
        .strip_prefix("http://")
        .expect("fixture address")
        .to_string();
    let root = temporary_root("route-page-fallback");
    let mut api = fixture_api(&server, &root);

    let checked = api
        .invoke(
            "updater_check",
            json!({
                "target": "windows-x86_64",
                "download_route": proxy
            }),
            confirmed_context("route-page-fallback"),
        )
        .expect("route page fallback");
    assert_eq!(checked.data["source"], "release_page_fallback");
    assert_eq!(checked.data["route_used"]["fell_back"], true);
    let requests = server.requests();
    assert!(
        requests
            .iter()
            .any(|target| target.starts_with("http://") && target.contains("/releases/latest")),
        "release page must use the configured route: {requests:?}"
    );
    assert!(
        requests
            .iter()
            .any(|target| { target.starts_with("http://") && target.contains("SHA256SUMS.txt") }),
        "checksum discovery must use the configured route: {requests:?}"
    );

    let _ = fs::remove_dir_all(root);
}

#[test]
fn updater_route_carries_preview_atom_and_checksum_fallback_requests() {
    let asset = zip_fixture();
    let hash = hex_sha256(&asset);
    let server = FixtureServer::start(asset.clone());
    let preview = server.release_value(
        "0.6.94-preview.2",
        "Kite-v0.6.94-preview.2-windows-x64.zip",
        &hash,
        asset.len() as u64,
    );
    server.set_releases(vec![preview]);
    server.set_release_list_failure(Some(
        "<?xml version=\"1.0\"?><feed xmlns=\"http://www.w3.org/2005/Atom\"><entry><updated>2026-12-23T00:00:00Z</updated><link rel=\"alternate\" href=\"https://github.com/Nea541/Kite/releases/tag/v0.6.94-preview.2\"/></entry></feed>".to_string(),
    ));
    let proxy = server
        .base_url
        .strip_prefix("http://")
        .expect("fixture address")
        .to_string();
    let root = temporary_root("route-feed-fallback");
    let mut api = fixture_api(&server, &root);

    let checked = api
        .invoke(
            "updater_check",
            json!({
                "channel": "preview",
                "target": "windows-x86_64",
                "download_route": proxy
            }),
            confirmed_context("route-feed-fallback"),
        )
        .expect("route feed fallback");
    assert_eq!(checked.data["source"], "release_feed_fallback");
    assert_eq!(checked.data["route_used"]["fell_back"], true);
    let requests = server.requests();
    assert!(
        requests
            .iter()
            .any(|target| target.starts_with("http://") && target.contains("/releases.atom")),
        "release feed must use the configured route: {requests:?}"
    );
    assert!(
        requests
            .iter()
            .any(|target| { target.starts_with("http://") && target.contains("SHA256SUMS.txt") }),
        "preview checksum discovery must use the configured route: {requests:?}"
    );

    let _ = fs::remove_dir_all(root);
}
