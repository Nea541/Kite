use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use image::{Rgba, RgbaImage};
use kite_core::core_api::{CoreApi, CoreError, CoreErrorKind, ExecutionContext};
use kite_core::document_capability::logical_content_sha256;
use serde_json::{Value, json};

struct Fixture {
    root: PathBuf,
}

impl Fixture {
    fn new(label: &str) -> Self {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "kite-document-{label}-{}-{unique}",
            std::process::id()
        ));
        fs::create_dir_all(&root).expect("create document fixture");
        Self {
            root: fs::canonicalize(root).expect("canonicalize document fixture"),
        }
    }

    fn path(&self, name: &str) -> PathBuf {
        self.root.join(name)
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn context() -> ExecutionContext {
    ExecutionContext {
        trace_id: "document-test".to_string(),
        ..ExecutionContext::default()
    }
}

fn read_only_context() -> ExecutionContext {
    ExecutionContext {
        read_only: true,
        ..context()
    }
}

fn with_key(mut context: ExecutionContext, key: &str) -> ExecutionContext {
    context.idempotency_key = Some(key.to_string());
    context
}

fn confirmed(mut context: ExecutionContext) -> ExecutionContext {
    context.confirmed = true;
    context
}

fn invoke(api: &mut CoreApi, tool: &str, arguments: Value, context: ExecutionContext) -> Value {
    api.invoke(tool, arguments, context)
        .unwrap_or_else(|error| panic!("{tool} failed: {error:?}"))
        .data
}

fn invoke_error(
    api: &mut CoreApi,
    tool: &str,
    arguments: Value,
    context: ExecutionContext,
) -> CoreError {
    api.invoke(tool, arguments, context)
        .expect_err("expected Core API error")
}

fn open_text(api: &mut CoreApi, path: &Path) -> Value {
    invoke(
        api,
        "document_open",
        json!({
            "path": path,
            "mode": "edit",
            "include_content": true
        }),
        context(),
    )
}

fn canonical_path_string(path: &Path) -> String {
    dunce::canonicalize(path)
        .unwrap_or_else(|_| path.to_path_buf())
        .to_string_lossy()
        .into_owned()
}

fn status(api: &mut CoreApi, document_id: &str, working_copy_sha256: &str) -> Value {
    invoke(
        api,
        "document_status",
        json!({
            "document_id": document_id,
            "working_copy_sha256": working_copy_sha256
        }),
        context(),
    )
}

fn replace_first_title(value: &mut Value, title: &str) -> bool {
    match value {
        Value::Object(object) => {
            if object.contains_key("title") {
                object.insert("title".to_string(), Value::String(title.to_string()));
                return true;
            }
            object
                .values_mut()
                .any(|child| replace_first_title(child, title))
        }
        Value::Array(values) => values
            .iter_mut()
            .any(|child| replace_first_title(child, title)),
        _ => false,
    }
}

#[test]
fn preview_inspect_covers_text_code_markdown_image_and_external() {
    let fixture = Fixture::new("preview");
    let mut api = CoreApi::new();

    let text = fixture.path("notes.txt");
    fs::write(&text, "alpha\nbeta\n").expect("write text");
    let text_preview = invoke(
        &mut api,
        "preview_inspect",
        json!({"path": text, "include_content": true, "max_text_chars": 5}),
        read_only_context(),
    );
    assert_eq!(text_preview["document"]["content_class"], "plain_text");
    assert_eq!(text_preview["preview"]["mode"], "text");
    assert_eq!(text_preview["preview"]["content"]["text"], "alpha");
    assert_eq!(text_preview["preview"]["content"]["truncated"], true);

    let code = fixture.path("main.rs");
    fs::write(&code, "fn main() {}\n").expect("write code");
    let code_preview = invoke(
        &mut api,
        "preview_inspect",
        json!({"path": code, "include_content": true}),
        read_only_context(),
    );
    assert_eq!(code_preview["document"]["content_class"], "code");
    assert_eq!(code_preview["document"]["language"], "rust");

    let markdown = fixture.path("README.md");
    fs::write(&markdown, "# Kite\n\n- [x] task\n").expect("write markdown");
    let markdown_preview = invoke(
        &mut api,
        "preview_inspect",
        json!({"path": markdown, "include_content": true}),
        read_only_context(),
    );
    assert_eq!(markdown_preview["document"]["content_class"], "markdown");
    assert_eq!(markdown_preview["preview"]["mode"], "markdown");

    let image = fixture.path("preview.png");
    RgbaImage::from_pixel(40, 20, Rgba([10, 20, 30, 255]))
        .save(&image)
        .expect("write image");
    let image_preview = invoke(
        &mut api,
        "preview_inspect",
        json!({
            "path": image,
            "include_image_data": true,
            "max_image_width": 20,
            "max_image_height": 20
        }),
        read_only_context(),
    );
    assert_eq!(image_preview["document"]["content_class"], "image");
    assert_eq!(image_preview["preview"]["mode"], "image");
    assert_eq!(image_preview["preview"]["image"]["preview_width"], 20);
    assert_eq!(image_preview["preview"]["image"]["preview_height"], 10);
    assert!(
        image_preview["preview"]["image"]["data_png_base64"]
            .as_str()
            .is_some_and(|value| !value.is_empty())
    );

    let unknown = fixture.path("payload.zzz");
    fs::write(&unknown, b"\x00\x01\x02\x03").expect("write unknown");
    let external = invoke(
        &mut api,
        "preview_inspect",
        json!({"path": unknown, "include_content": true}),
        read_only_context(),
    );
    assert_eq!(external["document"]["content_class"], "external");
    assert_eq!(external["preview"]["mode"], "external");
}

#[test]
fn document_open_save_preserves_bom_and_crlf_and_replays_idempotently() {
    let fixture = Fixture::new("save");
    let path = fixture.path("README.md");
    fs::write(&path, b"\xEF\xBB\xBFone\r\ntwo\r\n").expect("write markdown");
    let mut api = CoreApi::new();

    let opened = open_text(&mut api, &path);
    assert_eq!(opened["outcome"], "opened");
    assert_eq!(opened["document"]["content_class"], "markdown");
    assert_eq!(opened["content"]["line_ending"], "crlf");
    assert_eq!(opened["content"]["has_bom"], true);
    let document_id = opened["document"]["document_id"]
        .as_str()
        .expect("document id")
        .to_string();
    let revision = opened["state"]["revision"]
        .as_str()
        .expect("revision")
        .to_string();
    let initial_hash = opened["state"]["baseline"]["logical_sha256"]
        .as_str()
        .expect("hash")
        .to_string();
    assert_eq!(initial_hash, logical_content_sha256("one\ntwo\n"));

    let reused = invoke(
        &mut api,
        "document_open",
        json!({"path": path, "mode": "edit", "include_content": false}),
        context(),
    );
    assert_eq!(reused["outcome"], "already_open");
    assert_eq!(reused["document"]["document_id"], document_id);

    let content = "one\ntwo\nthree\n";
    let content_sha256 = logical_content_sha256(content);
    let save_arguments = json!({
        "document_id": document_id,
        "expected_revision": revision,
        "mode": "save",
        "content": content,
        "content_sha256": content_sha256,
    });
    let saved = api
        .invoke(
            "document_save",
            save_arguments.clone(),
            with_key(context(), "save-1"),
        )
        .expect("save document");
    assert!(saved.changed);
    let saved_revision = saved.data["revision"]
        .as_str()
        .expect("saved revision")
        .to_string();
    assert_ne!(saved_revision, revision);
    let bytes = fs::read(&path).expect("read saved bytes");
    assert!(bytes.starts_with(&[0xEF, 0xBB, 0xBF]));
    assert!(bytes.windows(2).any(|window| window == b"\r\n"));
    assert!(!bytes.windows(2).any(|window| window == b"\n\n"));

    let replay = api
        .invoke(
            "document_save",
            save_arguments,
            with_key(context(), "save-1"),
        )
        .expect("replay save");
    assert!(replay.idempotent_replay);
    assert!(!replay.changed);
    assert_eq!(replay.data["revision"], saved_revision);

    let closed = invoke(
        &mut api,
        "document_close",
        json!({
            "document_id": document_id,
            "expected_revision": saved_revision,
            "working_copy_sha256": content_sha256,
            "dirty_policy": "error"
        }),
        with_key(context(), "close-1"),
    );
    assert_eq!(closed["closed"], true);
    let tombstone = invoke(
        &mut api,
        "document_status",
        json!({"document_id": document_id, "check_external": false}),
        context(),
    );
    assert_eq!(tombstone["state"]["lifecycle"], "closed");
}

#[test]
fn save_as_preserves_identity_and_reopened_source_gets_a_unique_session() {
    let fixture = Fixture::new("save-as-identity");
    let source = fixture.path("source.md");
    let destination = fixture.path("copy.md");
    fs::write(&source, "source\n").expect("write source");
    let mut api = CoreApi::new();
    let opened = open_text(&mut api, &source);
    let document_id = opened["document"]["document_id"]
        .as_str()
        .expect("document id")
        .to_string();
    let revision = opened["state"]["revision"].as_str().expect("revision");
    let content = "source\n";
    let saved = api
        .invoke(
            "document_save",
            json!({
                "document_id": document_id,
                "expected_revision": revision,
                "mode": "save_as",
                "destination_path": destination,
                "content": content,
                "content_sha256": logical_content_sha256(content),
                "overwrite": false
            }),
            with_key(context(), "save-as-identity"),
        )
        .expect("save as")
        .data;
    assert_eq!(saved["document"]["document_id"], document_id);

    let reopened = open_text(&mut api, &source);
    assert_eq!(reopened["outcome"], "opened");
    let reopened_id = reopened["document"]["document_id"]
        .as_str()
        .expect("reopened id");
    assert_ne!(reopened_id, document_id);
    assert_eq!(reopened["document"]["path"], canonical_path_string(&source));
}

#[test]
fn external_change_requires_recovery_and_explicit_overwrite() {
    let fixture = Fixture::new("external");
    let path = fixture.path("notes.md");
    fs::write(&path, "base\n").expect("write base");
    let mut api = CoreApi::new();
    let opened = open_text(&mut api, &path);
    let document_id = opened["document"]["document_id"]
        .as_str()
        .unwrap()
        .to_string();
    let revision = opened["state"]["revision"].as_str().unwrap().to_string();
    let local = "local edit\n";
    let local_hash = logical_content_sha256(local);

    fs::write(&path, "external edit\n").expect("write external");
    let changed = status(&mut api, &document_id, &local_hash);
    assert_eq!(changed["state"]["dirty"], true);
    assert_eq!(changed["state"]["external_changed"], true);
    let token = changed["state"]["external_change"]["change_token"]
        .as_str()
        .expect("change token")
        .to_string();

    let error = invoke_error(
        &mut api,
        "document_save",
        json!({
            "document_id": document_id,
            "expected_revision": revision,
            "mode": "save",
            "content": local,
            "content_sha256": local_hash,
        }),
        with_key(context(), "save-external-1"),
    );
    assert_eq!(error.code, "document_external_change_detected");
    assert_eq!(fs::read_to_string(&path).unwrap(), "external edit\n");

    let kept = invoke(
        &mut api,
        "document_recover",
        json!({
            "document_id": document_id,
            "expected_revision": revision,
            "action": "keep_working_copy",
            "change_token": token,
            "working_copy_sha256": local_hash,
            "include_content": false
        }),
        with_key(context(), "keep-1"),
    );
    assert_eq!(kept["state"]["external_change_acknowledged"], true);
    let kept_revision = kept["state"]["revision"].as_str().unwrap().to_string();

    let unconfirmed = invoke_error(
        &mut api,
        "document_save",
        json!({
            "document_id": document_id,
            "expected_revision": kept_revision,
            "mode": "overwrite_external",
            "content": local,
            "content_sha256": local_hash,
            "change_token": token,
        }),
        with_key(context(), "overwrite-1"),
    );
    assert_eq!(unconfirmed.code, "confirmation_required");

    let overwritten = api
        .invoke(
            "document_save",
            json!({
                "document_id": document_id,
                "expected_revision": kept_revision,
                "mode": "overwrite_external",
                "content": local,
                "content_sha256": local_hash,
                "change_token": token,
            }),
            with_key(confirmed(context()), "overwrite-2"),
        )
        .expect("overwrite external");
    assert!(overwritten.changed);
    assert_eq!(fs::read_to_string(&path).unwrap(), local);
    assert_eq!(overwritten.data["state"]["external_changed"], false);
}

#[test]
fn revision_conflict_dirty_close_and_content_hash_errors_are_stable() {
    let fixture = Fixture::new("conflict");
    let path = fixture.path("draft.md");
    fs::write(&path, "base\n").expect("write draft");
    let mut api = CoreApi::new();
    let opened = open_text(&mut api, &path);
    let document_id = opened["document"]["document_id"]
        .as_str()
        .unwrap()
        .to_string();
    let revision = opened["state"]["revision"].as_str().unwrap().to_string();
    let dirty_content = "sentinel-secret-body\n";
    let dirty_hash = logical_content_sha256(dirty_content);

    let revision_error = invoke_error(
        &mut api,
        "document_save",
        json!({
            "document_id": document_id,
            "expected_revision": "rev-stale",
            "mode": "save",
            "content": dirty_content,
            "content_sha256": dirty_hash,
        }),
        with_key(context(), "stale-save"),
    );
    assert_eq!(revision_error.code, "document_revision_conflict");
    assert_eq!(
        revision_error.kind,
        kite_core::core_api::CoreErrorKind::Conflict
    );

    let hash_error = invoke_error(
        &mut api,
        "document_save",
        json!({
            "document_id": document_id,
            "expected_revision": revision,
            "mode": "save",
            "content": dirty_content,
            "content_sha256": "0".repeat(64),
        }),
        with_key(context(), "bad-hash"),
    );
    assert_eq!(hash_error.code, "document_content_hash_mismatch");
    assert!(!format!("{hash_error:?}").contains(dirty_content));

    let dirty_close = invoke_error(
        &mut api,
        "document_close",
        json!({
            "document_id": document_id,
            "expected_revision": revision,
            "working_copy_sha256": dirty_hash,
            "dirty_policy": "error"
        }),
        with_key(context(), "dirty-close"),
    );
    assert_eq!(dirty_close.code, "document_dirty");

    let confirm_error = invoke_error(
        &mut api,
        "document_close",
        json!({
            "document_id": document_id,
            "expected_revision": revision,
            "working_copy_sha256": dirty_hash,
            "dirty_policy": "discard"
        }),
        with_key(context(), "discard-close"),
    );
    assert_eq!(confirm_error.code, "confirmation_required");

    let closed = invoke(
        &mut api,
        "document_close",
        json!({
            "document_id": document_id,
            "expected_revision": revision,
            "working_copy_sha256": dirty_hash,
            "dirty_policy": "discard"
        }),
        with_key(confirmed(context()), "discard-close-2"),
    );
    assert_eq!(closed["closed"], true);
    assert_eq!(closed["discarded_dirty"], true);
    assert_eq!(fs::read_to_string(&path).unwrap(), "base\n");
}

#[test]
fn encoding_limits_and_save_as_target_conflicts_are_enforced() {
    let fixture = Fixture::new("limits");
    let mut api = CoreApi::new();

    let invalid = fixture.path("invalid.txt");
    fs::write(&invalid, [0xFF, 0xFE, 0x00]).expect("write invalid utf8");
    let encoding_error = invoke_error(
        &mut api,
        "document_open",
        json!({"path": invalid, "mode": "edit", "include_content": true}),
        context(),
    );
    assert_eq!(encoding_error.code, "document_encoding_unsupported");
    assert_eq!(
        encoding_error.kind,
        kite_core::core_api::CoreErrorKind::External
    );

    let oversized = fixture.path("large.txt");
    fs::write(&oversized, vec![b'a'; 8 * 1024 * 1024 + 1]).expect("write oversized text");
    let limit_error = invoke_error(
        &mut api,
        "document_open",
        json!({"path": oversized, "mode": "edit", "include_content": false}),
        context(),
    );
    assert_eq!(limit_error.code, "document_too_large");

    let source = fixture.path("source.md");
    let target = fixture.path("target.md");
    fs::write(&source, "source\n").expect("write source");
    fs::write(&target, "target\n").expect("write target");
    let opened = open_text(&mut api, &source);
    let document_id = opened["document"]["document_id"]
        .as_str()
        .unwrap()
        .to_string();
    let revision = opened["state"]["revision"].as_str().unwrap().to_string();
    let content = "source updated\n";
    let target_error = invoke_error(
        &mut api,
        "document_save",
        json!({
            "document_id": document_id,
            "expected_revision": revision,
            "mode": "save_as",
            "destination_path": target,
            "content": content,
            "content_sha256": logical_content_sha256(content),
            "overwrite": false
        }),
        with_key(context(), "save-as-existing"),
    );
    assert_eq!(target_error.code, "document_save_target_exists");
    assert_eq!(fs::read_to_string(&target).unwrap(), "target\n");
}

#[test]
fn untitled_document_requires_key_and_saves_as_new_file() {
    let fixture = Fixture::new("untitled");
    let destination = fixture.path("Untitled.md");
    let mut api = CoreApi::new();

    let missing_key = invoke_error(
        &mut api,
        "document_open",
        json!({
            "path": null,
            "mode": "edit",
            "provider_hint": "markdown",
            "include_content": true,
            "untitled": {
                "display_name": "Untitled.md",
                "content_class": "markdown",
                "language": "markdown",
                "initial_content": ""
            }
        }),
        context(),
    );
    assert_eq!(missing_key.code, "idempotency_key_required");

    let opened = invoke(
        &mut api,
        "document_open",
        json!({
            "path": null,
            "mode": "edit",
            "provider_hint": "markdown",
            "include_content": false,
            "untitled": {
                "display_name": "Untitled.md",
                "content_class": "markdown",
                "language": "markdown",
                "initial_content": ""
            }
        }),
        with_key(context(), "untitled-open"),
    );
    let document_id = opened["document"]["document_id"]
        .as_str()
        .unwrap()
        .to_string();
    let revision = opened["state"]["revision"].as_str().unwrap().to_string();
    let content = "# New\n";
    let saved = api
        .invoke(
            "document_save",
            json!({
                "document_id": document_id,
                "expected_revision": revision,
                "mode": "save_as",
                "destination_path": destination,
                "content": content,
                "content_sha256": logical_content_sha256(content),
            }),
            with_key(context(), "untitled-save"),
        )
        .expect("save untitled document");
    assert!(saved.changed);
    assert_eq!(
        saved.data["document"]["path"],
        canonical_path_string(&destination)
    );
    assert_eq!(fs::read_to_string(&destination).unwrap(), content);
}

#[test]
fn missing_document_can_rebind_and_reload_from_disk() {
    let fixture = Fixture::new("missing");
    let path = fixture.path("moved.md");
    let replacement = fixture.path("replacement.md");
    fs::write(&path, "original\n").expect("write original");
    let mut api = CoreApi::new();
    let opened = open_text(&mut api, &path);
    let document_id = opened["document"]["document_id"]
        .as_str()
        .unwrap()
        .to_string();
    let original_hash = opened["state"]["baseline"]["logical_sha256"]
        .as_str()
        .unwrap()
        .to_string();

    fs::remove_file(&path).expect("remove original");
    let missing = status(&mut api, &document_id, &original_hash);
    assert_eq!(missing["state"]["external_changed"], true);
    assert_eq!(missing["state"]["external_change"]["kind"], "missing");
    let missing_token = missing["state"]["external_change"]["change_token"]
        .as_str()
        .unwrap()
        .to_string();
    let missing_revision = missing["state"]["revision"].as_str().unwrap().to_string();

    fs::write(&replacement, "replacement\n").expect("write replacement");
    let rebound = invoke(
        &mut api,
        "document_recover",
        json!({
            "document_id": document_id,
            "expected_revision": missing_revision,
            "action": "rebind_path",
            "change_token": missing_token,
            "working_copy_sha256": original_hash,
            "path": replacement,
            "include_content": false
        }),
        with_key(context(), "rebind-1"),
    );
    assert_eq!(
        rebound["document"]["path"],
        canonical_path_string(&replacement)
    );
    assert_eq!(rebound["state"]["external_changed"], true);
    let rebound_token = rebound["state"]["external_change"]["change_token"]
        .as_str()
        .unwrap()
        .to_string();
    let rebound_revision = rebound["state"]["revision"].as_str().unwrap().to_string();

    let reloaded = invoke(
        &mut api,
        "document_recover",
        json!({
            "document_id": document_id,
            "expected_revision": rebound_revision,
            "action": "reload_from_disk",
            "change_token": rebound_token,
            "working_copy_sha256": original_hash,
            "include_content": true
        }),
        with_key(confirmed(context()), "reload-1"),
    );
    assert_eq!(reloaded["state"]["external_changed"], false);
    assert_eq!(reloaded["state"]["dirty"], false);
    assert_eq!(reloaded["content"]["text"], "replacement\n");
}

#[test]
fn mindmap_provider_uses_document_lifecycle_and_opaque_content_json() {
    let fixture = Fixture::new("mindmap-provider");
    let path = fixture.path("workbench.xmind");
    let source = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/mindmap/kite-rust-gpui-capability.xmind");
    fs::copy(&source, &path).expect("copy mindmap fixture");
    let mut api = CoreApi::new();

    let opened = invoke(
        &mut api,
        "document_open",
        json!({"path": path, "mode": "edit", "include_content": true}),
        with_key(context(), "mindmap-open"),
    );
    assert_eq!(opened["document"]["provider_id"], "xmind");
    assert_eq!(opened["document"]["view_kind"], "mindmap");
    assert_eq!(opened["content"]["kind"], "mindmap");
    let document_id = opened["document"]["document_id"]
        .as_str()
        .unwrap()
        .to_string();
    let revision = opened["state"]["revision"].as_str().unwrap().to_string();
    let original_content = opened["content"]["content_json"]
        .as_str()
        .unwrap()
        .to_string();
    assert_eq!(opened["state"]["dirty"], false);

    let before = fs::read(&path).unwrap();
    let content: Value = serde_json::from_str(&original_content).unwrap();
    let topic_id = &content[0]["rootTopic"]["id"];
    let edited = invoke(
        &mut api,
        "mindmap_content",
        json!({
            "content_json": original_content, "sheet_index": 0,
            "request": {"operation": "sheet_edit", "edit": {"rename": {"topic_id": topic_id, "title": "Canonical sheet edit"}}}
        }),
        read_only_context(),
    );
    let formatted = invoke(
        &mut api,
        "mindmap_content",
        json!({
            "content_json": edited["content_json"], "sheet_index": 0,
            "request": {"operation": "topic_style", "topic_id": topic_id, "style": {"font_size": 24.0}}
        }),
        read_only_context(),
    );
    let edited_content = formatted["content_json"].as_str().unwrap().to_owned();
    let edited_json: Value = serde_json::from_str(&edited_content).unwrap();
    assert_eq!(edited_json[0]["rootTopic"]["title"], "Canonical sheet edit");
    assert_ne!(formatted["content_json"], edited["content_json"]);
    assert_eq!(
        fs::read(&path).unwrap(),
        before,
        "editing and formatting must not write"
    );

    for (key, rev, digest, code) in [
        (
            "stale",
            "stale",
            logical_content_sha256(&edited_content),
            "document_revision_conflict",
        ),
        (
            "bad-hash",
            &revision,
            "0".repeat(64),
            "document_content_hash_mismatch",
        ),
    ] {
        let failure = invoke_error(
            &mut api,
            "document_save",
            json!({
                "document_id": document_id, "expected_revision": rev, "content": edited_content, "content_sha256": digest,
            }),
            with_key(context(), key),
        );
        assert_eq!(failure.code, code);
        assert_eq!(fs::read(&path).unwrap(), before);
    }

    let saved = invoke(
        &mut api,
        "document_save",
        json!({
            "document_id": document_id,
            "expected_revision": revision,
            "mode": "save",
            "content": edited_content,
            "content_sha256": logical_content_sha256(&edited_content),
        }),
        with_key(context(), "mindmap-canonical-save"),
    );
    assert_eq!(saved["state"]["dirty"], false);
    let saved_disk_hash = saved["state"]["disk"]["disk_sha256"]
        .as_str()
        .unwrap()
        .to_string();
    let saved_content_hash = logical_content_sha256(&edited_content);

    let mut external: Value = serde_json::from_str(&edited_content).unwrap();
    assert!(replace_first_title(&mut external, "External edit"));
    let external_content = serde_json::to_string(&external).unwrap();
    kite_core::mindmap_ffi::save_mindmap_content(
        path.to_string_lossy().into_owned(),
        saved_disk_hash,
        external_content.clone(),
    )
    .expect("external provider edit");

    let externally_changed_bytes = fs::read(&path).unwrap();
    // Matching edited content is not permission to adopt an out-of-band write.
    let exact_conflict = invoke_error(
        &mut api,
        "document_save",
        json!({
            "document_id": document_id, "expected_revision": saved["state"]["revision"],
            "content": external_content, "content_sha256": logical_content_sha256(&external_content),
        }),
        with_key(context(), "mindmap-matching-external"),
    );
    assert_eq!(exact_conflict.code, "document_external_change_detected");
    assert_eq!(fs::read(&path).unwrap(), externally_changed_bytes);

    let changed = status(&mut api, &document_id, &saved_content_hash);
    assert_eq!(changed["state"]["external_changed"], true);
    let change_token = changed["state"]["external_change"]["change_token"]
        .as_str()
        .unwrap()
        .to_string();
    let changed_revision = changed["state"]["revision"].as_str().unwrap().to_string();

    let conflict = invoke_error(
        &mut api,
        "document_save",
        json!({
            "document_id": document_id,
            "expected_revision": changed_revision,
            "mode": "save",
            "content": edited_content,
            "content_sha256": saved_content_hash,
        }),
        with_key(context(), "mindmap-external-conflict"),
    );
    assert_eq!(conflict.code, "document_external_change_detected");

    let reloaded = invoke(
        &mut api,
        "document_recover",
        json!({
            "document_id": document_id,
            "expected_revision": changed_revision,
            "action": "reload_from_disk",
            "change_token": change_token,
            "working_copy_sha256": saved_content_hash,
            "include_content": true,
        }),
        with_key(confirmed(context()), "mindmap-reload"),
    );
    assert_eq!(reloaded["state"]["external_changed"], false);
    assert_eq!(reloaded["state"]["dirty"], false);
    assert_eq!(reloaded["content"]["kind"], "mindmap");
    assert_eq!(
        reloaded["content"]["content_json"].as_str().unwrap(),
        external_content
    );
    let close_revision = reloaded["state"]["revision"].as_str().unwrap().to_string();
    let close_hash = reloaded["state"]["working_copy_sha256"]
        .as_str()
        .unwrap()
        .to_string();
    let closed = invoke(
        &mut api,
        "document_close",
        json!({
            "document_id": document_id,
            "expected_revision": close_revision,
            "working_copy_sha256": close_hash,
            "dirty_policy": "error",
        }),
        with_key(confirmed(context()), "mindmap-close"),
    );
    assert_eq!(closed["closed"], true);
}

#[test]
fn mindmap_provider_save_as_preserves_package_capabilities() {
    let fixture = Fixture::new("mindmap-save-as");
    let path = fixture.path("source.xmind");
    let destination = fixture.path("copy.xmind");
    let source = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/mindmap/kite-rust-gpui-capability.xmind");
    fs::copy(&source, &path).expect("copy mindmap fixture");
    let mut api = CoreApi::new();

    let opened = invoke(
        &mut api,
        "document_open",
        json!({"path": path, "mode": "edit", "include_content": true}),
        with_key(context(), "mindmap-save-as-open"),
    );
    let document_id = opened["document"]["document_id"]
        .as_str()
        .unwrap()
        .to_string();
    let revision = opened["state"]["revision"].as_str().unwrap().to_string();
    let content = opened["content"]["content_json"]
        .as_str()
        .unwrap()
        .to_string();
    let original_bytes = fs::read(&path).unwrap();
    fs::remove_file(&path).unwrap();
    let missing = status(&mut api, &document_id, &logical_content_sha256(&content));
    assert_eq!(missing["state"]["external_change"]["kind"], "missing");
    let saved = invoke(
        &mut api,
        "document_save",
        json!({
            "document_id": document_id,
            "expected_revision": revision,
            "mode": "save_as",
            "destination_path": destination,
            "content": content,
            "content_sha256": logical_content_sha256(&content),
            "overwrite": false,
        }),
        with_key(context(), "mindmap-save-as"),
    );
    assert_eq!(saved["state"]["dirty"], false);
    assert_eq!(
        saved["document"]["path"],
        canonical_path_string(&destination)
    );
    let copied =
        kite_core::mindmap_ffi::open_mindmap_document(destination.to_string_lossy().into_owned())
            .expect("open save-as copy");
    assert_eq!(copied.content_json, content);
    assert_eq!(fs::read(&destination).unwrap(), original_bytes);
    assert!(!path.exists());
    assert_eq!(saved["document"]["document_id"], document_id);
}

#[test]
fn mindmap_import_is_an_explicit_capability_not_a_document_provider() {
    let fixture = Fixture::new("mindmap-import");
    let markdown = fixture.path("outline.md");
    let output = fixture.path("outline.xmind");
    fs::write(&markdown, "# Outline\n\n## Section\n\nOne paragraph.\n").unwrap();
    let mut api = CoreApi::new();
    let formats = invoke(
        &mut api,
        "mindmap_import_inspect",
        json!({"operation": "formats"}),
        read_only_context(),
    );
    assert!(
        formats["formats"]
            .as_array()
            .unwrap()
            .iter()
            .any(|format| format["supported"] == true)
    );
    for (name, supported) in [
        ("can-convert.docx", Some(true)),
        ("spreadsheet.xlsx", None),
        ("unknown.zzz-kite", None),
    ] {
        let path = fixture.path(name);
        let bytes: &[u8] = if name == "unknown.zzz-kite" {
            b"\x00\x01\x02\x03"
        } else {
            b"fixture"
        };
        fs::write(&path, bytes).unwrap();
        let source = invoke(
            &mut api,
            "mindmap_import_inspect",
            json!({"operation": "detect", "source_path": path}),
            read_only_context(),
        );
        assert_eq!(source["source"]["format"]["supported"].as_bool(), supported);
        let open = invoke(
            &mut api,
            "document_open",
            json!({"path": path, "mode": "edit"}),
            context(),
        );
        assert_eq!(open["outcome"], "external_required");
    }
    let preview = invoke(
        &mut api,
        "mindmap_import_inspect",
        json!({"operation": "preview", "source_path": markdown}),
        read_only_context(),
    );
    assert!(!output.exists());
    let source_bytes = fs::read(&markdown).unwrap();
    let mut args = json!({"source_path": markdown, "expected_source_sha256": preview["source_sha256"], "output_path": output});
    let result = invoke(
        &mut api,
        "mindmap_import_convert",
        args.clone(),
        with_key(confirmed(context()), "convert"),
    );
    assert_eq!(result["source_unchanged"], true);
    assert_eq!(fs::read(&markdown).unwrap(), source_bytes);
    let opened = invoke(
        &mut api,
        "document_open",
        json!({"path": output, "mode": "edit"}),
        context(),
    );
    assert_eq!(opened["content"]["kind"], "mindmap");

    // Replay does not rewrite even if the target changed since the original call.
    let sentinel = b"a later writer owns these bytes";
    fs::write(&output, sentinel).unwrap();
    let replay = api
        .invoke(
            "mindmap_import_convert",
            args.clone(),
            with_key(confirmed(context()), "convert"),
        )
        .unwrap();
    assert!(replay.idempotent_replay);
    assert!(!replay.changed);
    assert_eq!(replay.data, result);
    assert_eq!(fs::read(&output).unwrap(), sentinel);
    for ctx in [confirmed(context()), with_key(confirmed(context()), "  ")] {
        let failure = invoke_error(&mut api, "mindmap_import_convert", args.clone(), ctx);
        assert_eq!(failure.code, "idempotency_key_required");
    }
    let collision = invoke_error(
        &mut api,
        "mindmap_import_convert",
        args.clone(),
        with_key(confirmed(context()), "collision"),
    );
    assert_eq!(collision.code, "target_exists");
    assert_eq!(collision.kind, CoreErrorKind::Conflict);
    assert_eq!(fs::read(&output).unwrap(), sentinel);

    args["overwrite"] = json!(true);
    let confirmation = invoke_error(
        &mut api,
        "mindmap_import_convert",
        args.clone(),
        with_key(context(), "unconfirmed-convert"),
    );
    assert_eq!(confirmation.code, "confirmation_required");
    for (index, invalid) in [
        json!(""),
        json!("  "),
        json!("not-a-digest"),
        json!("z".repeat(64)),
    ]
    .into_iter()
    .enumerate()
    {
        let mut invalid_args = args.clone();
        invalid_args["expected_source_sha256"] = invalid;
        let failure = invoke_error(
            &mut api,
            "mindmap_import_convert",
            invalid_args,
            with_key(confirmed(context()), &format!("bad-hash-{index}")),
        );
        assert_eq!(failure.code, "invalid_arguments");
        assert_eq!(fs::read(&output).unwrap(), sentinel);
    }
    fs::write(&markdown, b"# Changed after preview").unwrap();
    let stale = invoke_error(
        &mut api,
        "mindmap_import_convert",
        args,
        with_key(confirmed(context()), "stale-source"),
    );
    assert_eq!(stale.code, "source_changed");
    assert_eq!(stale.kind, CoreErrorKind::PreconditionFailed);
    assert_eq!(fs::read(output).unwrap(), sentinel);
}

#[test]
fn mindmap_import_preserves_typed_errors_at_the_core_boundary() {
    use kite_core::mindmap_ffi::MindmapConversionOptionsDto;

    let fixture = Fixture::new("mindmap-import-errors");
    let markdown = fixture.path("valid.md");
    let pdf = fixture.path("unsupported.pdf");
    let docx = fixture.path("invalid.docx");
    let oversized = fixture.path("oversized.md");
    let existing = fixture.path("existing.xmind");
    fs::write(&markdown, b"# Source").unwrap();
    fs::write(&pdf, b"PDF").unwrap();
    fs::write(&docx, b"not an OOXML package").unwrap();
    fs::File::create(&oversized)
        .unwrap()
        .set_len(256 * 1024 * 1024 + 1)
        .unwrap();
    let sentinel = b"existing output is not changed by invalid options";
    fs::write(&existing, sentinel).unwrap();
    let mut api = CoreApi::new();
    for (source, code) in [
        (&pdf, "unsupported_format"),
        (&docx, "invalid_source"),
        (&oversized, "limit_exceeded"),
    ] {
        let error = invoke_error(
            &mut api,
            "mindmap_import_inspect",
            json!({"operation": "preview", "source_path": source}),
            read_only_context(),
        );
        assert_eq!(error.code, code);
        assert_eq!(error.kind, CoreErrorKind::InvalidInput);
        assert!(error.recovery.is_some());
        if code == "limit_exceeded" {
            assert_eq!(error.details.unwrap()["maximum"], 256 * 1024 * 1024);
        }
    }

    let hash = logical_content_sha256("# Source");
    let missing_parent = fixture.path("missing/output.xmind");
    let write = invoke_error(
        &mut api,
        "mindmap_import_convert",
        json!({"source_path": markdown, "output_path": missing_parent, "expected_source_sha256": hash}),
        with_key(confirmed(context()), "write-failed"),
    );
    assert_eq!(write.code, "write_failed");
    assert_eq!(write.kind, CoreErrorKind::External);
    assert!(!missing_parent.exists());

    let invalid = invoke_error(
        &mut api,
        "mindmap_import_convert",
        json!({"source_path": markdown, "output_path": existing, "expected_source_sha256": hash,
        "overwrite": true, "options": MindmapConversionOptionsDto {
            max_nodes: 0, ..MindmapConversionOptionsDto::default()
        }}),
        with_key(confirmed(context()), "invalid-options"),
    );
    assert_eq!(invalid.code, "invalid_options");
    assert_eq!(invalid.kind, CoreErrorKind::InvalidInput);
    assert_eq!(fs::read(existing).unwrap(), sentinel);
}

#[cfg(unix)]
#[test]
fn read_only_source_rejects_in_place_save_but_allows_save_as() {
    use std::os::unix::fs::PermissionsExt;

    let fixture = Fixture::new("read-only-save-as");
    let source = fixture.path("source.md");
    let destination = fixture.path("copy.md");
    fs::write(&source, "source\n").expect("write source");
    fs::set_permissions(&source, fs::Permissions::from_mode(0o444)).expect("make source read-only");
    let mut api = CoreApi::new();
    let opened = open_text(&mut api, &source);
    let document_id = opened["document"]["document_id"]
        .as_str()
        .expect("document id")
        .to_string();
    let revision = opened["state"]["revision"]
        .as_str()
        .expect("revision")
        .to_string();
    assert_eq!(opened["state"]["read_only"], true);

    let save_error = invoke_error(
        &mut api,
        "document_save",
        json!({
            "document_id": document_id,
            "expected_revision": revision,
            "mode": "save",
            "content": "source\n",
            "content_sha256": logical_content_sha256("source\n"),
        }),
        with_key(context(), "read-only-save"),
    );
    assert_eq!(save_error.code, "document_read_only");

    let saved = invoke(
        &mut api,
        "document_save",
        json!({
            "document_id": document_id,
            "expected_revision": revision,
            "mode": "save_as",
            "destination_path": destination,
            "content": "edited copy\n",
            "content_sha256": logical_content_sha256("edited copy\n"),
            "overwrite": false,
        }),
        with_key(context(), "read-only-save-as"),
    );
    assert_eq!(saved["state"]["read_only"], false);
    assert_eq!(saved["state"]["dirty"], false);
    assert_eq!(fs::read_to_string(&source).unwrap(), "source\n");
    assert_eq!(fs::read_to_string(&destination).unwrap(), "edited copy\n");
}
