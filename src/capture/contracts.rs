//! Stable capability contracts owned by the capture/preview feature.
//!
//! The registry remains exposed through `core_api::tool_specs()`; this module
//! only keeps the declarative contract data out of the Core API dispatch file.

use serde_json::{Value, json};

use crate::core_api::{
    CORE_CAPABILITY_SCHEMA_VERSION, CoreErrorKind, PlatformNote, ToolEffects, ToolErrorSpec,
    ToolExecutionSpec, ToolSpec,
};

pub(crate) fn tool_specs() -> Vec<ToolSpec> {
    vec![
        capability_spec(
            "capture.sources",
            "Enumerate display, window, and region capture sources using platform-neutral ids.",
            schema(
                json!({
                    "includeThumbnails": { "type": "boolean", "default": false }
                }),
                &[],
            ),
            schema(
                json!({
                    "sources": {
                        "type": "array",
                        "items": {
                            "type": "object",
                            "required": ["id", "kind", "name", "scaleFactor"],
                            "properties": {
                                "id": { "type": "string" },
                                "kind": { "type": "string", "enum": ["display", "window", "region"] },
                                "name": { "type": "string" },
                                "displayBounds": { "$ref": "#/$defs/rect" },
                                "scaleFactor": { "type": "number", "exclusiveMinimum": 0 },
                                "thumbnailPath": { "type": ["string", "null"] },
                                "permission": { "type": "string", "enum": ["granted", "denied", "unknown"] }
                            }
                        }
                    },
                    "$defs": { "rect": { "type": "object", "required": ["x", "y", "width", "height"], "properties": { "x": { "type": "number" }, "y": { "type": "number" }, "width": { "type": "number" }, "height": { "type": "number" } } } }
                }),
                &["sources"],
            ),
            true,
            false,
            true,
            false,
            true,
            30_000,
            None,
            capture_platform_errors(),
            vec![
                platform_note(
                    "windows",
                    "implemented",
                    "Enumerates per-monitor DPI displays and top-level windows without translating pixels.",
                ),
                platform_note(
                    "macos",
                    "implemented_unverified",
                    "ScreenCaptureKit source enumeration is implemented in the macOS helper; local TCC/runtime verification is pending.",
                ),
            ],
        ),
        capability_spec(
            "capture.image",
            "Capture one display, window, or region frame and return a temporary CaptureAsset.",
            schema(
                json!({
                    "sourceId": { "type": "string" },
                    "region": {
                        "type": "object",
                        "required": ["x", "y", "width", "height"],
                        "properties": {
                            "x": { "type": "number" },
                            "y": { "type": "number" },
                            "width": { "type": "number", "exclusiveMinimum": 0 },
                            "height": { "type": "number", "exclusiveMinimum": 0 }
                        },
                        "additionalProperties": false
                    },
                    "includeCursor": { "type": "boolean", "default": false },
                    "delayMs": { "type": "integer", "minimum": 0, "maximum": 60000 }
                }),
                &["sourceId"],
            ),
            schema(
                json!({
                    "asset": capture_asset_schema(),
                    "permission": { "type": "string", "enum": ["granted", "denied", "unknown"] }
                }),
                &["asset"],
            ),
            false,
            false,
            false,
            false,
            true,
            60_000,
            None,
            capture_platform_errors(),
            vec![
                platform_note(
                    "windows",
                    "implemented",
                    "Uses Windows Graphics Capture with BitBlt/PrintWindow compatibility fallbacks.",
                ),
                platform_note(
                    "macos",
                    "implemented_unverified",
                    "ScreenCaptureKit display, window, and region capture is implemented in the macOS helper; local runtime verification is pending.",
                ),
            ],
        ),
        capability_spec(
            "annotation.apply",
            "Compose a non-destructive AnnotationDocument over a CaptureAsset and export PNG, JPEG, or WebP.",
            schema(
                json!({
                    "assetPath": { "type": "string" },
                    "document": annotation_document_schema(),
                    "format": { "type": "string", "enum": ["png", "jpeg", "webp"], "default": "png" },
                    "outputPath": { "type": "string" },
                    "conflictPolicy": { "type": "string", "enum": ["append", "error"], "default": "append" }
                }),
                &["assetPath", "document"],
            ),
            schema(
                json!({
                    "asset": capture_asset_schema(),
                    "artifact": { "type": ["object", "null"] },
                    "rendered": {
                        "type": "object",
                        "required": ["width", "height", "format", "byteLen", "contentSha256"],
                        "properties": {
                            "width": { "type": "integer", "minimum": 1 },
                            "height": { "type": "integer", "minimum": 1 },
                            "format": { "type": "string", "enum": ["png", "jpeg", "webp"] },
                            "byteLen": { "type": "integer", "minimum": 1 },
                            "contentSha256": { "type": "string", "pattern": "^[0-9a-f]{64}$" }
                        }
                    },
                    "changed": { "type": "boolean" }
                }),
                &["asset", "rendered", "changed"],
            ),
            false,
            false,
            false,
            false,
            false,
            120_000,
            None,
            annotation_errors(),
            vec![
                platform_note(
                    "windows",
                    "implemented",
                    "Core compositor is platform-independent.",
                ),
                platform_note(
                    "macos",
                    "implemented",
                    "Core compositor is platform-independent.",
                ),
            ],
        ),
        capability_spec(
            "annotation.edit",
            "Apply one Core-owned annotation document mutation (push, undo, or redo).",
            schema(
                json!({
                    "document": annotation_document_schema(),
                    "action": { "type": "string", "enum": ["push", "undo", "redo"] },
                    "operation": { "type": ["object", "null"] }
                }),
                &["document", "action"],
            ),
            schema(
                json!({ "document": { "type": "object" }, "changed": { "type": "boolean" } }),
                &["document", "changed"],
            ),
            false,
            false,
            false,
            false,
            false,
            30_000,
            None,
            annotation_errors(),
            vec![
                platform_note(
                    "windows",
                    "implemented",
                    "Annotation undo/redo is Core-owned.",
                ),
                platform_note(
                    "macos",
                    "implemented",
                    "Annotation undo/redo is Core-owned.",
                ),
            ],
        ),
        capability_spec(
            "ocr.recognize",
            "Recognize local text in a CaptureAsset and return text, regions, and confidence without translation.",
            schema(
                json!({
                    "assetPath": { "type": "string" },
                    "languages": { "type": "array", "items": { "type": "string" }, "default": [] },
                    "region": {
                        "type": "object",
                        "required": ["x", "y", "width", "height"],
                        "properties": {
                            "x": { "type": "number" },
                            "y": { "type": "number" },
                            "width": { "type": "number", "exclusiveMinimum": 0 },
                            "height": { "type": "number", "exclusiveMinimum": 0 }
                        },
                        "additionalProperties": false
                    },
                    "minimumConfidence": { "type": "number", "minimum": 0, "maximum": 1 }
                }),
                &["assetPath"],
            ),
            schema(
                json!({
                    "text": { "type": "string" },
                    "lines": {
                        "type": "array",
                        "items": {
                            "type": "object",
                            "required": ["text", "boundingBox", "confidence", "regions"],
                            "properties": {
                                "text": { "type": "string" },
                                "boundingBox": ocr_rect_schema(),
                                "confidence": { "type": ["number", "null"], "minimum": 0, "maximum": 1 },
                                "regions": { "type": "array", "items": ocr_region_schema() }
                            }
                        }
                    },
                    "regions": { "type": "array", "items": ocr_region_schema() },
                    "confidence": { "type": ["number", "null"], "minimum": 0, "maximum": 1 },
                    "language": { "type": ["string", "null"] },
                    "localOnly": { "type": "boolean", "const": true }
                }),
                &[
                    "text",
                    "lines",
                    "regions",
                    "confidence",
                    "language",
                    "localOnly",
                ],
            ),
            true,
            false,
            true,
            false,
            false,
            120_000,
            None,
            ocr_errors(),
            vec![
                platform_note(
                    "windows",
                    "implemented",
                    "Uses Windows.Media.Ocr locally. Windows does not expose per-word confidence, so confidence is null; minimumConfidence filters only known macOS Vision confidence values.",
                ),
                platform_note(
                    "macos",
                    "implemented_unverified",
                    "Uses a local Vision VNRecognizeTextRequest helper; local macOS runtime verification is pending.",
                ),
            ],
        ),
        capability_spec(
            "ocr.languages",
            "List locally installed OCR languages without contacting a network service.",
            schema(json!({}), &[]),
            schema(
                json!({
                    "languages": {
                        "type": "array",
                        "items": {
                            "type": "object",
                            "required": ["tag", "name"],
                            "properties": {
                                "tag": { "type": "string" },
                                "name": { "type": "string" }
                            }
                        }
                    },
                    "localOnly": { "type": "boolean", "const": true }
                }),
                &["languages", "localOnly"],
            ),
            true,
            false,
            true,
            false,
            false,
            30_000,
            None,
            ocr_errors(),
            vec![
                platform_note(
                    "windows",
                    "implemented",
                    "Lists OcrEngine.AvailableRecognizerLanguages.",
                ),
                platform_note(
                    "macos",
                    "implemented_unverified",
                    "Queries Vision supported recognition languages in the local helper; runtime verification is pending.",
                ),
            ],
        ),
        capability_spec(
            "capture.long",
            "Manage a persistent long-capture operation with fixture/stream frame ingestion, overlap detection, breakpoints, progress, cancellation, recovery, and stitched output.",
            schema(
                json!({
                    "action": { "type": "string", "enum": ["start", "append", "status", "cancel", "finish"] },
                    "operationId": { "type": "string", "maxLength": 96 },
                    "sourceId": { "type": "string" },
                    "region": {
                        "type": "object",
                        "required": ["x", "y", "width", "height"],
                        "properties": {
                            "x": { "type": "integer" },
                            "y": { "type": "integer" },
                            "width": { "type": "integer", "minimum": 1 },
                            "height": { "type": "integer", "minimum": 1 }
                        },
                        "additionalProperties": false
                    },
                    "direction": { "type": "string", "enum": ["vertical", "horizontal"], "default": "vertical" },
                    "mode": { "type": "string", "enum": ["automatic", "manual"], "default": "manual" },
                    "frameIntervalMs": { "type": "integer", "minimum": 1, "maximum": 60000, "default": 500 },
                    "scrollAmount": { "type": "integer", "minimum": 1, "maximum": 100, "default": 3 },
                    "maxFrames": { "type": "integer", "minimum": 2, "maximum": 10000, "default": 200 },
                    "minOverlapPixels": { "type": "integer", "minimum": 1, "maximum": 32768, "default": 8 },
                    "fixedLeadingPixels": { "type": "integer", "minimum": 0, "maximum": 32767, "default": 0 },
                    "fixedTrailingPixels": { "type": "integer", "minimum": 0, "maximum": 32767, "default": 0 },
                    "breakpointPolicy": { "type": "string", "enum": ["append", "fail"], "default": "append" },
                    "stopAfterDuplicateFrames": { "type": "integer", "minimum": 1, "maximum": 100, "default": 2 },
                    "includeCursor": { "type": "boolean", "default": false },
                    "fixture": {
                        "type": "object",
                        "properties": {
                            "frames": {
                                "type": "array",
                                "items": {
                                    "type": "object",
                                    "required": ["path"],
                                    "properties": {
                                        "path": { "type": "string" },
                                        "capturedAtUnixMs": { "type": "integer", "minimum": 0 },
                                        "scaleFactor": { "type": "number", "exclusiveMinimum": 0 }
                                    },
                                    "additionalProperties": false
                                }
                            },
                            "failAtFrame": { "type": "integer", "minimum": 1 }
                        },
                        "additionalProperties": false
                    }
                }),
                &["action"],
            ),
            long_capture_output_schema(),
            false,
            false,
            false,
            true,
            true,
            30 * 60 * 1_000,
            Some("operationId"),
            long_task_errors(),
            vec![
                platform_note(
                    "windows",
                    "implemented_unverified",
                    "Core fixture stitching is verified. Automatic append uses SendInput scrolling and Graphics Capture/fallback frame sampling through the same ingest path; real-app focus, dynamic pages, and mixed-DPI behavior still need manual verification.",
                ),
                platform_note(
                    "macos",
                    "implemented_unverified",
                    "Core fixture stitching is verified. Automatic append uses accessibility-gated helper scroll input and capture frames through the same ingest path; local Xcode/TCC/runtime verification is pending.",
                ),
            ],
        ),
        capability_spec(
            "recording.gif",
            "Manage a GIF recording operation with progress, cancellation, and a recovery point.",
            schema(
                json!({
                    "action": { "type": "string", "enum": ["start", "pause", "resume", "status", "cancel", "stop"] },
                    "operationId": { "type": "string" },
                    "sourceId": { "type": "string" },
                    "region": { "type": "object" },
                    "fps": { "type": "integer", "minimum": 1, "maximum": 30, "default": 15 },
                    "durationMs": { "type": "integer", "minimum": 1, "maximum": 30000 },
                    "includeCursor": { "type": "boolean", "default": false },
                    "maxWidth": { "type": "integer", "minimum": 1, "maximum": 4096, "default": 1920 },
                    "maxHeight": { "type": "integer", "minimum": 1, "maximum": 4096, "default": 1080 },
                    "maxBytes": { "type": "integer", "minimum": 1, "maximum": 268435456, "default": 52428800 },
                    "maxFrames": { "type": "integer", "minimum": 1, "maximum": 1800 },
                    "outputPath": { "type": "string" },
                    "conflictPolicy": { "type": "string", "enum": ["append", "error"], "default": "append" },
                    "fixtureFrames": {
                        "type": "array",
                        "minItems": 1,
                        "items": {
                            "type": "object",
                            "required": ["path", "timestampMs"],
                            "properties": {
                                "path": { "type": "string" },
                                "timestampMs": { "type": "integer", "minimum": 0 }
                            },
                            "additionalProperties": false
                        }
                    }
                }),
                &["action"],
            ),
            long_operation_output_schema(),
            false,
            false,
            false,
            true,
            true,
            30 * 60 * 1_000,
            Some("operationId"),
            long_task_errors(),
            vec![
                platform_note(
                    "windows",
                    "implemented",
                    "Windows Graphics Capture stream uses the shared Core sampler/encoder; local smoke passed for capture, pause/resume, stop, and cancel, with a full DPI/permission matrix still pending.",
                ),
                platform_note(
                    "macos",
                    "implemented_unverified",
                    "ScreenCaptureKit frame stream is wired through the macOS helper; local TCC/runtime acceptance remains pending.",
                ),
            ],
        ),
        capability_spec(
            "output.copy",
            "Copy rendered image bytes or plain text to the system clipboard.",
            copy_input_schema(),
            schema(
                json!({ "copied": { "type": "boolean" }, "mimeType": { "type": "string" } }),
                &["copied"],
            ),
            false,
            false,
            true,
            false,
            true,
            60_000,
            None,
            output_errors(),
            vec![
                platform_note(
                    "windows",
                    "implemented",
                    "Uses a message-only owner HWND. Image copies always write CF_DIB; a native PNG format is written only when the rendered bytes are PNG. The reported mimeType is the actual rendered format.",
                ),
                platform_note(
                    "macos",
                    "implemented_unverified",
                    "NSPasteboard copy is implemented through the macOS helper; local runtime verification is pending.",
                ),
            ],
        ),
        capability_spec(
            "output.save",
            "Render an image and save it as PNG, JPEG, or WebP without overwriting existing files.",
            schema(
                json!({
                    "assetPath": { "type": "string" },
                    "document": annotation_document_schema(),
                    "format": { "type": "string", "enum": ["png", "jpeg", "webp"], "default": "png" },
                    "destination": {
                        "type": "object",
                        "properties": {
                            "kind": { "type": "string", "enum": ["file", "directory", "current_directory"] },
                            "path": { "type": ["string", "null"] }
                        },
                        "additionalProperties": false
                    },
                    "fileName": { "type": ["string", "null"] },
                    "baseDirectory": { "type": ["string", "null"] },
                    "conflictPolicy": { "type": "string", "enum": ["append", "error"], "default": "append" }
                }),
                &["assetPath"],
            ),
            schema(
                json!({
                    "artifact": {
                        "type": "object",
                        "required": ["path", "fileName", "format", "width", "height", "byteLen", "contentSha256", "createdAtUnixMs"],
                        "properties": {
                            "path": { "type": "string" },
                            "fileName": { "type": "string" },
                            "format": { "type": "string", "enum": ["png", "jpeg", "webp"] },
                            "width": { "type": "integer", "minimum": 1 },
                            "height": { "type": "integer", "minimum": 1 },
                            "byteLen": { "type": "integer", "minimum": 1 },
                            "contentSha256": { "type": "string", "pattern": "^[0-9a-f]{64}$" },
                            "createdAtUnixMs": { "type": "integer", "minimum": 0 }
                        }
                    },
                    "historyRecorded": { "type": "boolean" },
                    "changed": { "type": "boolean" }
                }),
                &["artifact", "historyRecorded", "changed"],
            ),
            false,
            false,
            false,
            false,
            true,
            120_000,
            None,
            output_errors(),
            vec![
                platform_note(
                    "windows",
                    "implemented",
                    "Core writes files and appends conflict suffixes.",
                ),
                platform_note(
                    "macos",
                    "implemented",
                    "Core writes files and appends conflict suffixes.",
                ),
            ],
        ),
        capability_spec(
            "output.saveText",
            "Save plain text as a new TXT file without overwriting existing files.",
            schema(
                json!({
                    "text": { "type": "string", "minLength": 1 },
                    "destination": {
                        "type": "object",
                        "properties": {
                            "kind": { "type": "string", "enum": ["file", "directory", "current_directory"], "default": "directory" },
                            "path": { "type": ["string", "null"] }
                        },
                        "additionalProperties": false
                    },
                    "fileName": { "type": ["string", "null"] },
                    "baseDirectory": { "type": ["string", "null"] },
                    "conflictPolicy": { "type": "string", "enum": ["append", "error"], "default": "append" }
                }),
                &["text"],
            ),
            schema(
                json!({
                    "artifact": {
                        "type": "object",
                        "required": ["path", "fileName", "format", "byteLen", "contentSha256", "createdAtUnixMs"],
                        "properties": {
                            "path": { "type": "string" },
                            "fileName": { "type": "string" },
                            "format": { "type": "string", "const": "txt" },
                            "byteLen": { "type": "integer", "minimum": 1 },
                            "contentSha256": { "type": "string", "pattern": "^[0-9a-f]{64}$" },
                            "createdAtUnixMs": { "type": "integer", "minimum": 0 }
                        }
                    },
                    "changed": { "type": "boolean" }
                }),
                &["artifact", "changed"],
            ),
            false,
            false,
            false,
            false,
            true,
            30_000,
            None,
            output_errors(),
            vec![
                platform_note(
                    "windows",
                    "implemented",
                    "Core writes UTF-8 TXT files with conflict-safe names.",
                ),
                platform_note(
                    "macos",
                    "implemented",
                    "Core writes UTF-8 TXT files with conflict-safe names.",
                ),
            ],
        ),
        capability_spec(
            "output.share",
            "Share a rendered capture through the native system sharing surface.",
            schema(
                json!({
                    "assetPath": { "type": "string" },
                    "document": annotation_document_schema(),
                    "format": { "type": "string", "enum": ["png", "jpeg", "webp"], "default": "png" },
                    "windowHandle": { "type": ["integer", "null"], "minimum": 1 }
                }),
                &["assetPath"],
            ),
            schema(
                json!({ "shared": { "type": "boolean" }, "target": { "type": ["string", "null"] } }),
                &["shared"],
            ),
            false,
            false,
            false,
            false,
            true,
            60_000,
            None,
            output_errors(),
            vec![
                platform_note(
                    "windows",
                    "implemented",
                    "Uses Windows DataTransferManager through IDataTransferManagerInterop. The capture editor passes its HWND; windowless CLI calls return unsupported_platform_backend.",
                ),
                platform_note(
                    "macos",
                    "implemented_unverified",
                    "Uses NSSharingServicePicker from the macOS capture helper; local macOS runtime verification is pending.",
                ),
            ],
        ),
        capability_spec(
            "pin.inspect",
            "Read persisted pinned-image sessions and verify their asset fingerprints.",
            schema(
                json!({
                    "action": { "type": "string", "enum": ["get", "list"], "default": "list" },
                    "sessionId": { "type": ["string", "null"] },
                    "includeClosed": { "type": "boolean", "default": true }
                }),
                &[],
            ),
            schema(
                json!({
                    "session": pinned_session_schema(),
                    "sessions": { "type": "array", "items": pinned_session_schema() },
                    "changed": { "type": "boolean" }
                }),
                &["changed"],
            ),
            true,
            false,
            true,
            false,
            false,
            30_000,
            None,
            pinned_errors(),
            vec![
                platform_note(
                    "windows",
                    "implemented",
                    "Pinned-image state is Core-owned and persisted outside the UI.",
                ),
                platform_note(
                    "macos",
                    "implemented",
                    "Pinned-image state is Core-owned and persisted outside the UI.",
                ),
            ],
        ),
        capability_spec(
            "pin.session",
            "Create, update, restore, or close a persisted pinned-image session.",
            schema(
                json!({
                    "action": { "type": "string", "enum": ["create", "update", "restore", "close"] },
                    "sessionId": { "type": "string" },
                    "asset": capture_asset_schema(),
                    "document": { "type": ["object", "null"] },
                    "x": { "type": ["number", "null"] },
                    "y": { "type": ["number", "null"] },
                    "width": { "type": ["number", "null"], "exclusiveMinimum": 0 },
                    "height": { "type": ["number", "null"], "exclusiveMinimum": 0 },
                    "opacity": { "type": ["number", "null"], "minimum": 0, "maximum": 1 },
                    "layer": { "type": ["integer", "null"] },
                    "createdAtUnixMs": { "type": ["integer", "null"], "minimum": 0 },
                    "closedAtUnixMs": { "type": ["integer", "null"], "minimum": 0 }
                }),
                &["action", "sessionId"],
            ),
            schema(
                json!({
                    "session": pinned_session_schema(),
                    "changed": { "type": "boolean" }
                }),
                &["session", "changed"],
            ),
            false,
            false,
            true,
            false,
            false,
            30_000,
            None,
            pinned_errors(),
            vec![
                platform_note(
                    "windows",
                    "implemented",
                    "The capability owns session state; the Windows topmost window remains a UI shell concern.",
                ),
                platform_note(
                    "macos",
                    "implemented",
                    "The capability owns session state; the macOS topmost window remains a UI shell concern.",
                ),
            ],
        ),
        capability_spec(
            "capture.history.inspect",
            "Load the persisted recent-capture history without mutating it.",
            schema(
                json!({
                    "action": { "type": "string", "enum": ["load"] },
                    "path": { "type": "string", "minLength": 1 }
                }),
                &["action"],
            ),
            capture_history_output_schema(),
            true,
            false,
            true,
            false,
            false,
            30_000,
            None,
            history_errors(),
            vec![
                platform_note(
                    "windows",
                    "implemented",
                    "Core reads a versioned manifest and verifies persisted asset identity.",
                ),
                platform_note(
                    "macos",
                    "implemented",
                    "Core reads a versioned manifest and verifies persisted asset identity.",
                ),
            ],
        ),
        capability_spec(
            "capture.history",
            "Save or mutate the persisted recent-capture history with count, byte, age, disable, and asset-integrity enforcement.",
            schema(
                json!({
                    "action": { "type": "string", "enum": ["save", "push", "prune", "clear", "disable"] },
                    "path": { "type": "string", "minLength": 1 },
                    "history": capture_history_schema(),
                    "entry": capture_history_entry_schema(),
                    "nowUnixMs": { "type": "integer", "minimum": 0 }
                }),
                &["action"],
            ),
            capture_history_output_schema(),
            false,
            true,
            true,
            false,
            false,
            30_000,
            None,
            history_errors(),
            vec![
                platform_note(
                    "windows",
                    "implemented",
                    "Core persists history with an atomic manifest, cross-process lock, and content-addressed asset copies.",
                ),
                platform_note(
                    "macos",
                    "implemented",
                    "Core persists history with an atomic manifest, cross-process lock, and content-addressed asset copies.",
                ),
            ],
        ),
        capability_spec(
            "preview.inspect",
            "Inspect a file and return its UI-independent preview provider, capabilities, and fingerprint.",
            schema(json!({ "path": { "type": "string" } }), &["path"]),
            schema(
                json!({
                    "preview": {
                        "type": "object",
                        "required": ["path", "displayName", "kind", "mimeType", "byteLen", "capabilities"],
                        "properties": {
                            "path": { "type": "string" },
                            "displayName": { "type": "string" },
                            "kind": { "type": "string", "enum": ["image", "text", "code", "markdown", "unsupported"] },
                            "mimeType": { "type": "string" },
                            "byteLen": { "type": "integer", "minimum": 0 },
                            "modifiedUnixMs": { "type": ["integer", "null"] },
                            "contentSha256": { "type": ["string", "null"] },
                            "imageWidth": { "type": ["integer", "null"] },
                            "imageHeight": { "type": ["integer", "null"] },
                            "language": { "type": ["string", "null"] },
                            "capabilities": { "type": "object" },
                            "readOnlyReason": { "type": ["string", "null"] }
                        }
                    },
                    "changed": { "type": "boolean" }
                }),
                &["preview", "changed"],
            ),
            true,
            false,
            true,
            false,
            false,
            30_000,
            None,
            document_errors(),
            vec![
                platform_note(
                    "windows",
                    "implemented",
                    "Preview classification and metadata are Core-owned.",
                ),
                platform_note(
                    "macos",
                    "implemented",
                    "Preview classification and metadata are Core-owned.",
                ),
            ],
        ),
        capability_spec(
            "document.read",
            "Read an editable text, code, Markdown, or supported document payload with a content fingerprint.",
            schema(
                json!({
                    "path": { "type": "string" },
                    "maxBytes": { "type": "integer", "minimum": 1 }
                }),
                &["path"],
            ),
            schema(
                json!({
                    "document": {
                        "type": "object",
                        "required": ["path", "text", "language", "lineEnding", "hasBom", "contentSha256", "byteLen", "truncated"],
                        "properties": {
                            "path": { "type": "string" },
                            "text": { "type": "string" },
                            "language": { "type": "string" },
                            "lineEnding": { "type": "string", "enum": ["lf", "crlf"] },
                            "hasBom": { "type": "boolean" },
                            "contentSha256": { "type": "string", "pattern": "^[0-9a-f]{64}$" },
                            "byteLen": { "type": "integer", "minimum": 0 },
                            "truncated": { "type": "boolean" }
                        }
                    },
                    "changed": { "type": "boolean" }
                }),
                &["document", "changed"],
            ),
            true,
            false,
            true,
            false,
            false,
            30_000,
            None,
            document_errors(),
            vec![
                platform_note(
                    "windows",
                    "implemented",
                    "Document reads are platform-independent.",
                ),
                platform_note(
                    "macos",
                    "implemented",
                    "Document reads are platform-independent.",
                ),
            ],
        ),
        capability_spec(
            "document.save",
            "Save or save-as a document only when expectedSha256 still matches the source file and any existing destination fingerprint is confirmed.",
            schema(
                json!({
                    "path": { "type": "string" },
                    "text": { "type": "string" },
                    "expectedSha256": { "type": "string", "pattern": "^[0-9a-f]{64}$" },
                    "lineEnding": { "type": ["string", "null"], "enum": ["lf", "crlf", null] },
                    "hasBom": { "type": ["boolean", "null"] },
                    "maxBytes": { "type": ["integer", "null"], "minimum": 1 },
                    "mode": { "type": ["string", "null"], "enum": ["save", "save_as", null], "default": "save" },
                    "destinationPath": { "type": ["string", "null"] },
                    "overwrite": { "type": ["boolean", "null"], "default": false },
                    "expectedTargetDiskSha256": { "type": ["string", "null"], "pattern": "^[0-9a-f]{64}$" }
                }),
                &["path", "text", "expectedSha256"],
            ),
            schema(
                json!({
                    "document": { "type": "object" },
                    "changed": { "type": "boolean" }
                }),
                &["document", "changed"],
            ),
            false,
            true,
            false,
            false,
            false,
            60_000,
            Some("expectedSha256"),
            document_errors(),
            vec![
                platform_note(
                    "windows",
                    "implemented",
                    "Save guards use Core SHA-256 conflict detection.",
                ),
                platform_note(
                    "macos",
                    "implemented",
                    "Save guards use Core SHA-256 conflict detection.",
                ),
            ],
        ),
    ]
}

fn schema(properties: Value, required: &[&str]) -> Value {
    json!({
        "type": "object",
        "properties": properties,
        "required": required,
        "additionalProperties": false,
    })
}

#[allow(clippy::too_many_arguments)]
fn capability_spec(
    name: &str,
    description: &str,
    input_schema: Value,
    output_schema: Value,
    read_only: bool,
    destructive: bool,
    idempotent: bool,
    cancellable: bool,
    open_world: bool,
    timeout_ms: u64,
    recovery_point: Option<&str>,
    errors: Vec<ToolErrorSpec>,
    platform_notes: Vec<PlatformNote>,
) -> ToolSpec {
    ToolSpec {
        name: name.to_string(),
        capability: name.to_string(),
        schema_version: CORE_CAPABILITY_SCHEMA_VERSION,
        description: description.to_string(),
        input_schema,
        output_schema,
        annotations: json!({
            "title": name,
            "readOnlyHint": read_only,
            "destructiveHint": destructive,
            "idempotentHint": idempotent,
            "openWorldHint": open_world,
        }),
        effects: ToolEffects {
            read_only,
            destructive,
            idempotent,
            cancellable,
        },
        errors,
        execution: ToolExecutionSpec {
            timeout_ms,
            trace: true,
            recovery_point: recovery_point.map(str::to_string),
        },
        platform_notes,
    }
}

fn error_spec(code: &str, kind: CoreErrorKind, retryable: bool) -> ToolErrorSpec {
    ToolErrorSpec {
        code: code.to_string(),
        kind,
        retryable,
        recovery: None,
    }
}

fn platform_note(platform: &str, support: &str, note: &str) -> PlatformNote {
    PlatformNote {
        platform: platform.to_string(),
        support: support.to_string(),
        note: note.to_string(),
    }
}

fn capture_asset_schema() -> Value {
    json!({
        "type": "object",
        "required": ["schemaVersion", "assetId", "source", "width", "height", "scaleFactor", "capturedAtUnixMs", "tempPath", "format", "byteLen", "contentSha256"],
        "properties": {
            "schemaVersion": { "type": "integer", "const": 1 },
            "assetId": { "type": "string" },
            "source": {
                "type": "object",
                "required": ["kind"],
                "properties": {
                    "kind": { "type": "string", "enum": ["display", "window", "region", "clipboard", "file", "derived"] },
                    "id": { "type": ["string", "null"] },
                    "displayName": { "type": ["string", "null"] }
                }
            },
            "width": { "type": "integer", "minimum": 1 },
            "height": { "type": "integer", "minimum": 1 },
            "scaleFactor": { "type": "number", "exclusiveMinimum": 0 },
            "capturedAtUnixMs": { "type": "integer", "minimum": 0 },
            "tempPath": { "type": "string" },
            "format": { "type": "string", "enum": ["png", "jpeg", "webp", "gif", "bmp", "ico"] },
            "byteLen": { "type": "integer", "minimum": 1 },
            "contentSha256": { "type": "string", "pattern": "^[0-9a-f]{64}$" }
        }
    })
}

fn ocr_rect_schema() -> Value {
    json!({
        "type": "object",
        "required": ["x", "y", "width", "height"],
        "properties": {
            "x": { "type": "number" },
            "y": { "type": "number" },
            "width": { "type": "number", "minimum": 0 },
            "height": { "type": "number", "minimum": 0 }
        },
        "additionalProperties": false
    })
}

fn copy_input_schema() -> Value {
    let mut value = schema(
        json!({
            "assetPath": { "type": "string" },
            "text": { "type": "string", "minLength": 1 },
            "document": annotation_document_schema(),
            "format": { "type": "string", "enum": ["png", "jpeg", "webp"], "default": "png" }
        }),
        &[],
    );
    value["anyOf"] = json!([
        { "required": ["assetPath"], "not": { "required": ["text"] } },
        { "required": ["text"], "not": { "required": ["assetPath"] } }
    ]);
    value
}

fn ocr_region_schema() -> Value {
    json!({
        "type": "object",
        "required": ["text", "boundingBox", "confidence", "lineIndex", "wordIndex"],
        "properties": {
            "text": { "type": "string" },
            "boundingBox": ocr_rect_schema(),
            "confidence": { "type": ["number", "null"], "minimum": 0, "maximum": 1 },
            "lineIndex": { "type": "integer", "minimum": 0 },
            "wordIndex": { "type": ["integer", "null"], "minimum": 0 }
        },
        "additionalProperties": false
    })
}

fn annotation_document_schema() -> Value {
    json!({
        "type": "object",
        "required": ["schemaVersion", "assetId", "baseWidth", "baseHeight", "operations"],
        "properties": {
            "schemaVersion": { "type": "integer", "const": 1 },
            "assetId": { "type": "string" },
            "baseWidth": { "type": "integer", "minimum": 1 },
            "baseHeight": { "type": "integer", "minimum": 1 },
            "operations": {
                "type": "array",
                "items": {
                    "type": "object",
                    "required": ["id", "type"],
                    "properties": {
                        "id": { "type": "string" },
                        "type": { "type": "string", "enum": ["crop", "rect", "ellipse", "arrow", "line", "pen", "highlight", "text", "number", "mosaic", "blur"] },
                        "geometry": {
                            "type": "object",
                            "properties": {
                                "rect": {
                                    "type": "object",
                                    "required": ["x", "y", "width", "height"],
                                    "properties": {
                                        "x": { "type": "number" },
                                        "y": { "type": "number" },
                                        "width": { "type": "number", "exclusiveMinimum": 0 },
                                        "height": { "type": "number", "exclusiveMinimum": 0 }
                                    }
                                },
                                "points": {
                                    "type": "array",
                                    "items": { "type": "object", "required": ["x", "y"], "properties": { "x": { "type": "number" }, "y": { "type": "number" } } }
                                }
                            }
                        },
                        "style": {
                            "type": "object",
                            "properties": {
                                "color": { "type": "object" },
                                "strokeWidth": { "type": "number", "exclusiveMinimum": 0 },
                                "fill": { "type": "boolean" },
                                "opacity": { "type": "number", "minimum": 0, "maximum": 1 }
                            }
                        },
                        "text": { "type": ["string", "null"] },
                        "number": { "type": ["integer", "null"], "minimum": 1 },
                        "blockSize": { "type": ["integer", "null"], "minimum": 1 },
                        "blurRadius": { "type": ["integer", "null"], "minimum": 1 },
                        "fontSize": { "type": ["number", "null"], "exclusiveMinimum": 0 }
                    },
                    "additionalProperties": false
                }
            },
            "redoOperations": { "type": "array", "items": { "type": "object" } },
            "revision": { "type": "integer", "minimum": 0 },
            "nextNumber": { "type": "integer", "minimum": 1 }
        },
        "additionalProperties": false
    })
}

fn capture_history_output_schema() -> Value {
    schema(
        json!({
            "path": { "type": "string" },
            "history": capture_history_schema(),
            "removed": { "type": "array", "items": capture_history_entry_schema() },
            "totalBytes": { "type": "integer", "minimum": 0 },
            "changed": { "type": "boolean" }
        }),
        &["path", "history", "removed", "totalBytes", "changed"],
    )
}

fn capture_history_config_schema() -> Value {
    json!({
        "type": "object",
        "required": ["maxEntries", "maxTotalBytes", "maxAgeMs", "enabled"],
        "properties": {
            "maxEntries": { "type": "integer", "minimum": 0, "maximum": 10000 },
            "maxTotalBytes": { "type": "integer", "minimum": 0 },
            "maxAgeMs": { "type": "integer", "minimum": 0 },
            "enabled": { "type": "boolean" }
        },
        "additionalProperties": false
    })
}

fn capture_history_entry_schema() -> Value {
    json!({
        "type": "object",
        "required": ["entryId", "asset", "createdAtUnixMs"],
        "properties": {
            "entryId": { "type": "string", "minLength": 1 },
            "asset": capture_asset_schema(),
            "document": { "type": ["object", "null"] },
            "outputPaths": { "type": "array", "items": { "type": "string" } },
            "pinned": { "type": "boolean", "default": false },
            "createdAtUnixMs": { "type": "integer", "minimum": 0 }
        },
        "additionalProperties": false
    })
}

fn capture_history_schema() -> Value {
    json!({
        "type": "object",
        "required": ["schemaVersion", "config", "entries"],
        "properties": {
            "schemaVersion": { "type": "integer", "const": 1 },
            "config": capture_history_config_schema(),
            "entries": { "type": "array", "items": capture_history_entry_schema() }
        },
        "additionalProperties": false
    })
}

fn pinned_session_schema() -> Value {
    json!({
        "type": "object",
        "required": [
            "sessionId", "asset", "status", "x", "y", "width", "height", "opacity", "layer",
            "createdAtUnixMs", "closedAtUnixMs"
        ],
        "properties": {
            "sessionId": { "type": "string" },
            "asset": capture_asset_schema(),
            "document": { "type": ["object", "null"] },
            "status": { "type": "string", "enum": ["open", "closed"] },
            "x": { "type": "number" },
            "y": { "type": "number" },
            "width": { "type": "number", "exclusiveMinimum": 0 },
            "height": { "type": "number", "exclusiveMinimum": 0 },
            "opacity": { "type": "number", "minimum": 0, "maximum": 1 },
            "layer": { "type": "integer" },
            "createdAtUnixMs": { "type": "integer", "minimum": 0 },
            "closedAtUnixMs": { "type": ["integer", "null"], "minimum": 0 }
        }
    })
}
fn long_operation_output_schema() -> Value {
    json!({
        "type": "object",
        "required": ["operationId", "state", "progress", "cancellable", "recoveryPoint"],
        "properties": {
            "operationId": { "type": "string" },
            "state": { "type": "string", "enum": ["pending", "running", "paused", "finalizing", "finished", "cancelled", "failed"] },
            "progress": {
                "type": "object",
                "required": ["capturedFrames", "sampledFrames", "encodedFrames", "droppedFrames", "encodedBytes", "message"],
                "properties": {
                    "capturedFrames": { "type": "integer", "minimum": 0 },
                    "sampledFrames": { "type": "integer", "minimum": 0 },
                    "encodedFrames": { "type": "integer", "minimum": 0 },
                    "queuedFrames": { "type": "integer", "minimum": 0 },
                    "droppedFrames": { "type": "integer", "minimum": 0 },
                    "missedFrameIntervals": { "type": "integer", "minimum": 0 },
                    "encodedBytes": { "type": "integer", "minimum": 0 },
                    "elapsedMs": { "type": "integer", "minimum": 0 },
                    "message": { "type": "string" }
                }
            },
            "cancellable": { "type": "boolean" },
            "recoveryPoint": { "type": "string" },
            "config": { "type": "object" },
            "asset": { "type": ["object", "null"] },
            "error": { "type": ["object", "null"] }
        }
    })
}
fn long_capture_output_schema() -> Value {
    json!({
        "type": "object",
        "required": [
            "schemaVersion", "operationId", "state", "direction", "mode", "options",
            "progress", "cancellable", "recoveryPoint", "frames", "breakpoints", "changed"
        ],
        "properties": {
            "schemaVersion": { "type": "integer", "const": 1 },
            "operationId": { "type": "string" },
            "state": { "type": "string", "enum": ["running", "paused", "finished", "cancelled", "failed"] },
            "direction": { "type": "string", "enum": ["vertical", "horizontal"] },
            "mode": { "type": "string", "enum": ["automatic", "manual"] },
            "sourceId": { "type": ["string", "null"] },
            "region": { "type": ["object", "null"] },
            "options": { "type": "object" },
            "createdAtUnixMs": { "type": "integer", "minimum": 0 },
            "updatedAtUnixMs": { "type": "integer", "minimum": 0 },
            "progress": {
                "type": "object",
                "required": ["capturedFrames", "uniqueFrames", "duplicateFrames", "breakpointCount", "capturedPixels", "estimatedWidth", "estimatedHeight", "atEnd", "message", "updatedAtUnixMs"],
                "properties": {
                    "capturedFrames": { "type": "integer", "minimum": 0 },
                    "uniqueFrames": { "type": "integer", "minimum": 0 },
                    "duplicateFrames": { "type": "integer", "minimum": 0 },
                    "breakpointCount": { "type": "integer", "minimum": 0 },
                    "capturedPixels": { "type": "integer", "minimum": 0 },
                    "estimatedWidth": { "type": "integer", "minimum": 0 },
                    "estimatedHeight": { "type": "integer", "minimum": 0 },
                    "percent": { "type": ["number", "null"], "minimum": 0, "maximum": 1 },
                    "atEnd": { "type": "boolean" },
                    "message": { "type": "string" },
                    "updatedAtUnixMs": { "type": "integer", "minimum": 0 }
                }
            },
            "cancellable": { "type": "boolean" },
            "recoveryPoint": { "type": "string" },
            "asset": { "type": ["object", "null"] },
            "frames": {
                "type": "array",
                "items": {
                    "type": "object",
                    "required": ["index", "capturedAtUnixMs", "assetPath", "width", "height", "overlapPixels", "duplicate", "accepted", "breakpoint"],
                    "properties": {
                        "index": { "type": "integer", "minimum": 1 },
                        "capturedAtUnixMs": { "type": "integer", "minimum": 0 },
                        "sourcePath": { "type": "string" },
                        "assetPath": { "type": "string" },
                        "scaleFactor": { "type": "number", "exclusiveMinimum": 0 },
                        "width": { "type": "integer", "minimum": 1 },
                        "height": { "type": "integer", "minimum": 1 },
                        "contentStart": { "type": "integer", "minimum": 0 },
                        "contentLength": { "type": "integer", "minimum": 1 },
                        "contentSha256": { "type": "string" },
                        "overlapPixels": { "type": "integer", "minimum": 0 },
                        "duplicate": { "type": "boolean" },
                        "accepted": { "type": "boolean" },
                        "breakpoint": { "type": "boolean" }
                    }
                }
            },
            "breakpoints": {
                "type": "array",
                "items": {
                    "type": "object",
                    "required": ["frameIndex", "reason", "overlapPixels", "minimumOverlapPixels", "recovery"],
                    "properties": {
                        "frameIndex": { "type": "integer", "minimum": 1 },
                        "reason": { "type": "string" },
                        "overlapPixels": { "type": "integer", "minimum": 0 },
                        "minimumOverlapPixels": { "type": "integer", "minimum": 1 },
                        "recovery": { "type": "string" }
                    }
                }
            },
            "failure": { "type": ["object", "null"] },
            "duplicateStreak": { "type": "integer", "minimum": 0 },
            "totalExpectedFrames": { "type": ["integer", "null"], "minimum": 0 },
            "changed": { "type": "boolean" }
        }
    })
}

fn history_errors() -> Vec<ToolErrorSpec> {
    let mut errors = standard_errors();
    errors.extend([
        error_spec("history_corrupt", CoreErrorKind::InvalidInput, false),
        error_spec("history_asset_missing", CoreErrorKind::NotFound, false),
        error_spec("history_asset_mismatch", CoreErrorKind::Conflict, false),
        error_spec("history_store_unavailable", CoreErrorKind::External, true),
        error_spec(
            "unsupported_schema_version",
            CoreErrorKind::InvalidInput,
            false,
        ),
        error_spec(
            "duplicate_history_entry",
            CoreErrorKind::InvalidInput,
            false,
        ),
        error_spec("io", CoreErrorKind::External, true),
    ]);
    errors
}

fn standard_errors() -> Vec<ToolErrorSpec> {
    vec![
        error_spec("invalid_arguments", CoreErrorKind::InvalidInput, false),
        error_spec("read_only_mode", CoreErrorKind::Forbidden, false),
        error_spec("confirmation_required", CoreErrorKind::Forbidden, false),
        error_spec("timeout", CoreErrorKind::Timeout, true),
        error_spec("cancelled", CoreErrorKind::Cancelled, false),
    ]
}

fn capture_platform_errors() -> Vec<ToolErrorSpec> {
    let mut errors = standard_errors();
    errors.extend([
        error_spec(
            "unsupported_platform_backend",
            CoreErrorKind::Unsupported,
            false,
        ),
        error_spec("capture_failed", CoreErrorKind::External, true),
        error_spec("capture_permission_denied", CoreErrorKind::External, false),
        error_spec("protected_content", CoreErrorKind::External, false),
        error_spec("capture_source_not_found", CoreErrorKind::NotFound, true),
        error_spec("invalid_capture_region", CoreErrorKind::InvalidInput, false),
    ]);
    errors
}

fn ocr_errors() -> Vec<ToolErrorSpec> {
    let mut errors = standard_errors();
    errors.extend([
        error_spec("asset_not_found", CoreErrorKind::NotFound, false),
        error_spec("image_decode_failed", CoreErrorKind::External, false),
        error_spec("invalid_capture_region", CoreErrorKind::InvalidInput, false),
        error_spec("invalid_ocr_confidence", CoreErrorKind::InvalidInput, false),
        error_spec("invalid_ocr_language", CoreErrorKind::InvalidInput, false),
        error_spec(
            "ocr_language_unsupported",
            CoreErrorKind::Unsupported,
            false,
        ),
        error_spec("ocr_engine_unavailable", CoreErrorKind::Unsupported, false),
        error_spec("ocr_permission_denied", CoreErrorKind::Unauthorized, false),
        error_spec("ocr_recognition_failed", CoreErrorKind::External, true),
        error_spec("ocr_image_stream_failed", CoreErrorKind::External, true),
        error_spec(
            "unsupported_platform_backend",
            CoreErrorKind::Unsupported,
            false,
        ),
    ]);
    errors
}

fn annotation_errors() -> Vec<ToolErrorSpec> {
    let mut errors = standard_errors();
    errors.extend([
        error_spec("asset_not_found", CoreErrorKind::NotFound, false),
        error_spec("image_decode_failed", CoreErrorKind::External, false),
        error_spec(
            "invalid_annotation_geometry",
            CoreErrorKind::InvalidInput,
            false,
        ),
        error_spec(
            "asset_dimensions_mismatch",
            CoreErrorKind::InvalidInput,
            false,
        ),
    ]);
    errors
}

fn output_errors() -> Vec<ToolErrorSpec> {
    let mut errors = annotation_errors();
    errors.extend([
        error_spec("output_conflict", CoreErrorKind::Conflict, false),
        error_spec(
            "unsupported_output_format",
            CoreErrorKind::InvalidInput,
            false,
        ),
        error_spec(
            "unsupported_platform_backend",
            CoreErrorKind::Unsupported,
            false,
        ),
        error_spec("clipboard_unavailable", CoreErrorKind::External, true),
        error_spec("clipboard_write_failed", CoreErrorKind::External, true),
        error_spec("share_ui_unavailable", CoreErrorKind::External, true),
        error_spec("share_cancelled", CoreErrorKind::Cancelled, false),
        error_spec(
            "share_permission_denied",
            CoreErrorKind::Unauthorized,
            false,
        ),
        error_spec("empty_clipboard_text", CoreErrorKind::InvalidInput, false),
        error_spec("empty_output_text", CoreErrorKind::InvalidInput, false),
    ]);
    errors
}

fn document_errors() -> Vec<ToolErrorSpec> {
    let mut errors = standard_errors();
    errors.extend([
        error_spec("document_not_found", CoreErrorKind::NotFound, false),
        error_spec("document_conflict", CoreErrorKind::Conflict, false),
        error_spec("expected_hash_required", CoreErrorKind::InvalidInput, false),
        error_spec("document_io", CoreErrorKind::External, true),
    ]);
    errors
}

fn pinned_errors() -> Vec<ToolErrorSpec> {
    let mut errors = standard_errors();
    errors.extend([
        error_spec("pin_session_not_found", CoreErrorKind::NotFound, false),
        error_spec("pin_session_conflict", CoreErrorKind::Conflict, false),
        error_spec("pin_store_unavailable", CoreErrorKind::External, true),
        error_spec("pin_store_corrupt", CoreErrorKind::InvalidInput, false),
        error_spec("pin_asset_missing", CoreErrorKind::NotFound, true),
        error_spec("pin_asset_mismatch", CoreErrorKind::Conflict, false),
        error_spec("invalid_operation_state", CoreErrorKind::Conflict, false),
    ]);
    errors
}
fn long_task_errors() -> Vec<ToolErrorSpec> {
    let mut errors = capture_platform_errors();
    errors.extend([
        error_spec("invalid_operation_state", CoreErrorKind::Conflict, false),
        error_spec(
            "recording_operation_not_found",
            CoreErrorKind::NotFound,
            false,
        ),
        error_spec("recording_no_frames", CoreErrorKind::Conflict, true),
        error_spec("gif_frame_decode_failed", CoreErrorKind::External, false),
        error_spec("gif_encode_failed", CoreErrorKind::External, true),
        error_spec("gif_size_limit_exceeded", CoreErrorKind::External, false),
        error_spec("invalid_gif_fps", CoreErrorKind::InvalidInput, false),
        error_spec("invalid_gif_duration", CoreErrorKind::InvalidInput, false),
        error_spec("invalid_gif_dimensions", CoreErrorKind::InvalidInput, false),
        error_spec("invalid_gif_size_limit", CoreErrorKind::InvalidInput, false),
        error_spec(
            "invalid_gif_frame_limit",
            CoreErrorKind::InvalidInput,
            false,
        ),
        error_spec("long_operation_not_found", CoreErrorKind::NotFound, false),
        error_spec("long_capture_breakpoint", CoreErrorKind::Conflict, false),
        error_spec(
            "capture_frame_dimensions_mismatch",
            CoreErrorKind::InvalidInput,
            false,
        ),
        error_spec(
            "accessibility_permission_denied",
            CoreErrorKind::External,
            false,
        ),
        error_spec("long_capture_scroll_failed", CoreErrorKind::External, true),
        error_spec("fixture_capture_failed", CoreErrorKind::External, true),
    ]);
    errors
}
