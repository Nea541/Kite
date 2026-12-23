use std::env;
use std::fs;
use std::io::{self, BufRead, Read as _, Write as _};
use std::process::ExitCode;
use std::time::{SystemTime, UNIX_EPOCH};

use kite_core::core_api::{CoreApi, CoreError, CoreResult, ExecutionContext, tool_specs};
use serde_json::{Map, Value, json};

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            let _ = serde_json::to_writer_pretty(io::stderr(), &error);
            let _ = writeln!(io::stderr());
            ExitCode::from(error.kind.exit_code())
        }
    }
}

fn run() -> Result<(), CoreError> {
    let (args, context) = parse_global_options(env::args().skip(1).collect())?;
    match args.first().map(String::as_str) {
        None | Some("help") | Some("--help") | Some("-h") => {
            print_help();
            Ok(())
        }
        Some("list-tools") => emit_value(
            serde_json::to_value(tool_specs())
                .map_err(|error| CoreError::new("serialization", error.to_string()))?,
            !args.iter().any(|arg| arg == "--compact"),
        ),
        Some("call") => run_call(&args[1..], context),
        Some("batch") => run_batch(context),
        Some("agent") => run_agent(&args[1..], context),
        Some("files") => run_files(&args[1..], context),
        Some("recording") => run_recording(&args[1..], context),
        Some("updater") => run_updater(&args[1..], context),
        Some("search") => run_search(&args[1..], context),
        Some("archive") => run_archive(&args[1..], context),
        Some("preview") => run_preview(&args[1..], context),
        Some("document") => run_document(&args[1..], context),
        Some("git") => run_git(&args[1..], context),
        Some("svn") => run_svn(&args[1..], context),
        Some("vcs") => run_vcs(&args[1..], context),
        Some("state") => {
            let result = CoreApi::new().invoke("app_state", json!({}), context)?;
            emit_result(result, true)
        }
        Some(command) => Err(CoreError::invalid_args(format!(
            "unknown command: {command}"
        ))),
    }
}

fn parse_global_options(args: Vec<String>) -> Result<(Vec<String>, ExecutionContext), CoreError> {
    let mut context = ExecutionContext::default();
    let mut cleaned = Vec::with_capacity(args.len());
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "--trace-id" => {
                index += 1;
                context.trace_id = required_flag_arg(&args, index, "--trace-id")?.to_string();
            }
            "--actor" => {
                index += 1;
                context.actor = Some(required_flag_arg(&args, index, "--actor")?.to_string());
            }
            "--idempotency-key" => {
                index += 1;
                context.idempotency_key =
                    Some(required_flag_arg(&args, index, "--idempotency-key")?.to_string());
            }
            "--deadline-ms" => {
                index += 1;
                let value = required_flag_arg(&args, index, "--deadline-ms")?;
                let timeout_ms = value.parse::<u64>().map_err(|error| {
                    CoreError::invalid_args(format!("invalid --deadline-ms: {error}"))
                })?;
                context = context.with_timeout_ms(timeout_ms);
            }
            "--read-only" => context.read_only = true,
            "--confirm" => context.confirmed = true,
            _ => cleaned.push(args[index].clone()),
        }
        index += 1;
    }
    Ok((cleaned, context))
}

fn run_call(args: &[String], context: ExecutionContext) -> Result<(), CoreError> {
    let Some(tool) = args.first() else {
        return Err(CoreError::invalid_args(
            "usage: kite-cli call <tool> [--args <json> | --args-file <path>] [--compact]",
        ));
    };
    let mut arguments = json!({});
    let mut compact = false;
    let mut index = 1;
    while index < args.len() {
        match args[index].as_str() {
            "--args" => {
                index += 1;
                let raw = args
                    .get(index)
                    .ok_or_else(|| CoreError::invalid_args("--args requires JSON"))?;
                arguments = serde_json::from_str(raw).map_err(|error| {
                    CoreError::invalid_args(format!("invalid --args JSON: {error}"))
                })?;
            }
            "--args-file" => {
                index += 1;
                let path = args
                    .get(index)
                    .ok_or_else(|| CoreError::invalid_args("--args-file requires a path"))?;
                let raw = fs::read_to_string(path)
                    .map_err(|error| CoreError::new("io", error.to_string()))?;
                arguments = serde_json::from_str(&raw).map_err(|error| {
                    CoreError::invalid_args(format!("invalid arguments file JSON: {error}"))
                })?;
            }
            "--compact" => compact = true,
            "--json" => {}
            flag => {
                return Err(CoreError::invalid_args(format!(
                    "unknown call flag: {flag}"
                )));
            }
        }
        index += 1;
    }
    let mut arguments = match arguments {
        Value::Object(arguments) => arguments,
        Value::Null => Map::new(),
        _ => return Err(CoreError::invalid_args("tool arguments must be an object")),
    };
    let mut context = context;
    prepare_search_arguments(tool, &mut arguments)?;
    prepare_files_arguments(tool, &mut arguments)?;
    if is_files_start_tool(tool) {
        ensure_idempotency_key(&mut context);
        let mut api = CoreApi::new();
        let (result, terminal_error) =
            start_and_wait_files(&mut api, tool, arguments, context, false)?;
        emit_result(result, !compact)?;
        if let Some(error) = terminal_error {
            return Err(error);
        }
        return Ok(());
    }
    let result = CoreApi::new().invoke(tool, Value::Object(arguments), context)?;
    emit_result(result, !compact)
}

fn run_batch(base_context: ExecutionContext) -> Result<(), CoreError> {
    let stdin = io::stdin();
    let stdout = io::stdout();
    let mut output = stdout.lock();
    let mut api = CoreApi::new();
    for (line_number, line) in stdin.lock().lines().enumerate() {
        let line = line.map_err(|error| CoreError::new("io", error.to_string()))?;
        if line.trim().is_empty() {
            continue;
        }
        let request = match serde_json::from_str::<Value>(&line) {
            Ok(request) => request,
            Err(error) => {
                let response = json!({
                    "ok": false,
                    "error": CoreError::invalid_args(format!(
                        "line {} is not valid JSON: {error}",
                        line_number + 1
                    )),
                });
                writeln!(output, "{response}")
                    .map_err(|error| CoreError::new("io", error.to_string()))?;
                continue;
            }
        };
        let tool = request
            .get("tool")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let arguments = request
            .get("arguments")
            .cloned()
            .unwrap_or_else(|| json!({}));
        let context = match request.get("context").cloned() {
            Some(context) => serde_json::from_value::<ExecutionContext>(context)
                .map_err(|error| CoreError::invalid_args(format!("invalid context: {error}")))?,
            None => base_context.clone(),
        };
        let response = match api.invoke(tool, arguments, context) {
            Ok(result) => json!({ "ok": true, "result": result }),
            Err(error) => json!({ "ok": false, "error": error }),
        };
        writeln!(output, "{response}").map_err(|error| CoreError::new("io", error.to_string()))?;
        output
            .flush()
            .map_err(|error| CoreError::new("io", error.to_string()))?;
    }
    Ok(())
}

fn run_agent(args: &[String], context: ExecutionContext) -> Result<(), CoreError> {
    match args.first().map(String::as_str) {
        None | Some("help") | Some("--help") | Some("-h") => {
            eprintln!(
                "usage: kite-cli agent <profiles|test|run|diagnostics> [options]\n\
                 \n  profiles\n  test [--profile ID]\n  run --prompt TEXT [--profile ID] [--cwd DIR] [--context PATH]... [--timeout-ms N]\n  diagnostics"
            );
            Ok(())
        }
        Some("profiles") => {
            let result = CoreApi::new().invoke("agent_profiles_list", json!({}), context)?;
            emit_result(result, true)
        }
        Some("test") => {
            let profile_id = flag_value(args, "--profile")?;
            let mut arguments = Map::new();
            if let Some(profile_id) = profile_id {
                arguments.insert("profile_id".to_string(), json!(profile_id));
            }
            let result = CoreApi::new().invoke(
                "agent_connection_test",
                Value::Object(arguments),
                context,
            )?;
            emit_result(result, true)
        }
        Some("run") => run_agent_run(&args[1..], context),
        Some("diagnostics") => {
            let result = CoreApi::new().invoke("agent_diagnostics", json!({}), context)?;
            emit_result(result, true)
        }
        Some(command) => Err(CoreError::invalid_args(format!(
            "unknown agent command: {command}"
        ))),
    }
}

fn run_agent_run(args: &[String], context: ExecutionContext) -> Result<(), CoreError> {
    let mut arguments = Map::new();
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "--profile" => {
                index += 1;
                arguments.insert(
                    "profile_id".to_string(),
                    json!(required_flag_arg(args, index, "--profile")?),
                );
            }
            "--cwd" => {
                index += 1;
                arguments.insert(
                    "working_directory".to_string(),
                    json!(required_flag_arg(args, index, "--cwd")?),
                );
            }
            "--context" => {
                index += 1;
                let value = required_flag_arg(args, index, "--context")?;
                let values = arguments
                    .entry("context_paths".to_string())
                    .or_insert_with(|| json!([]));
                values
                    .as_array_mut()
                    .expect("context_paths initialized as array")
                    .push(json!(value));
            }
            "--prompt" => {
                index += 1;
                let value = required_flag_arg(args, index, "--prompt")?;
                let prompt = if value == "-" {
                    let mut text = String::new();
                    io::stdin()
                        .read_to_string(&mut text)
                        .map_err(|error| CoreError::new("io", error.to_string()))?;
                    text
                } else {
                    value.to_string()
                };
                arguments.insert("prompt".to_string(), json!(prompt));
            }
            "--timeout-ms" => {
                index += 1;
                let value = required_flag_arg(args, index, "--timeout-ms")?;
                let parsed = value.parse::<u64>().map_err(|error| {
                    CoreError::invalid_args(format!("invalid --timeout-ms: {error}"))
                })?;
                arguments.insert("timeout_ms".to_string(), json!(parsed));
            }
            flag => {
                return Err(CoreError::invalid_args(format!(
                    "unknown agent run flag: {flag}"
                )));
            }
        }
        index += 1;
    }
    if !arguments.contains_key("prompt") {
        return Err(CoreError::invalid_args("agent run requires --prompt"));
    }
    let result = CoreApi::new().invoke("agent_run", Value::Object(arguments), context)?;
    emit_result(result, true)
}

fn run_preview(args: &[String], context: ExecutionContext) -> Result<(), CoreError> {
    match args.first().map(String::as_str) {
        None | Some("help") | Some("--help") | Some("-h") => {
            eprintln!(
                "usage: kite-cli preview inspect PATH [--working-directory DIR] [--no-content] [--max-text-chars N] [--include-image-data]"
            );
            Ok(())
        }
        Some("inspect") => {
            let path = args
                .get(1)
                .filter(|value| !value.starts_with("--"))
                .ok_or_else(|| CoreError::invalid_args("preview inspect requires PATH"))?;
            let flags = &args[2..];
            let mut arguments = Map::new();
            arguments.insert("path".to_string(), json!(path));
            insert_working_directory_flag(&mut arguments, flags)?;
            if args.iter().any(|arg| arg == "--no-content") {
                arguments.insert("include_content".to_string(), json!(false));
            }
            if let Some(value) = flag_value(flags, "--max-text-chars")? {
                arguments.insert(
                    "max_text_chars".to_string(),
                    json!(parse_u64_flag("--max-text-chars", &value)?),
                );
            }
            if args.iter().any(|arg| arg == "--include-image-data") {
                arguments.insert("include_image_data".to_string(), json!(true));
            }
            let result =
                CoreApi::new().invoke("preview_inspect", Value::Object(arguments), context)?;
            emit_result(result, true)
        }
        Some(command) => Err(CoreError::invalid_args(format!(
            "unknown preview command: {command}"
        ))),
    }
}

fn run_document(args: &[String], mut context: ExecutionContext) -> Result<(), CoreError> {
    match args.first().map(String::as_str) {
        None | Some("help") | Some("--help") | Some("-h") => {
            eprintln!(
                "usage: kite-cli document save SOURCE --content-file PATH [--mode save|save-as] [--destination PATH] [--working-directory DIR] [--expected-disk-sha256 HASH] [--overwrite]"
            );
            Ok(())
        }
        Some("save") => {
            let source = args
                .get(1)
                .filter(|value| !value.starts_with("--"))
                .ok_or_else(|| CoreError::invalid_args("document save requires SOURCE"))?;
            let flags = &args[2..];
            let content_file = flag_value(flags, "--content-file")?
                .ok_or_else(|| CoreError::invalid_args("document save requires --content-file"))?;
            let mode = flag_value(flags, "--mode")?.unwrap_or_else(|| "save".to_string());
            if !matches!(
                mode.as_str(),
                "save" | "save-as" | "save_as" | "overwrite-external"
            ) {
                return Err(CoreError::invalid_args(
                    "document save --mode must be save, save-as, or overwrite-external",
                ));
            }
            let mut open_arguments = Map::new();
            open_arguments.insert("path".to_string(), json!(source));
            open_arguments.insert("mode".to_string(), json!("edit"));
            open_arguments.insert("include_content".to_string(), json!(false));
            insert_working_directory_flag(&mut open_arguments, flags)?;
            let mut open_context = context.clone();
            open_context.idempotency_key = None;
            let mut api = CoreApi::new();
            let opened =
                api.invoke("document_open", Value::Object(open_arguments), open_context)?;
            let document_id = opened.data["document"]["document_id"]
                .as_str()
                .ok_or_else(|| {
                    CoreError::new("document_internal_error", "open result has no document_id")
                })?
                .to_string();
            let revision = opened.data["state"]["revision"]
                .as_str()
                .ok_or_else(|| {
                    CoreError::new("document_internal_error", "open result has no revision")
                })?
                .to_string();
            if let Some(expected) = flag_value(flags, "--expected-disk-sha256")? {
                let actual = opened.data["state"]["baseline"]["disk_sha256"]
                    .as_str()
                    .unwrap_or_default();
                if actual != expected {
                    return Err(CoreError::conflict(
                        "document_external_change_detected",
                        "document disk hash does not match --expected-disk-sha256",
                    )
                    .with_recovery(
                        "Run preview inspect or document_status to get the current disk hash.",
                    ));
                }
            }
            let mut content_context = context.clone();
            content_context.idempotency_key = None;
            let content_result = api.invoke(
                "document.read",
                json!({ "path": content_file }),
                content_context,
            )?;
            let content_document = content_result.data.get("document").ok_or_else(|| {
                CoreError::new(
                    "document_internal_error",
                    "document.read returned no document payload",
                )
            })?;
            let content = content_document
                .get("text")
                .and_then(Value::as_str)
                .ok_or_else(|| {
                    CoreError::new(
                        "document_internal_error",
                        "document.read returned no text payload",
                    )
                })?
                .to_string();
            let content_sha256 = content_document
                .get("contentSha256")
                .and_then(Value::as_str)
                .ok_or_else(|| {
                    CoreError::new(
                        "document_internal_error",
                        "document.read returned no content hash",
                    )
                })?
                .to_string();
            let mut save_arguments = Map::new();
            save_arguments.insert("document_id".to_string(), json!(document_id));
            save_arguments.insert("expected_revision".to_string(), json!(revision));
            let save_mode = match mode.as_str() {
                "save-as" | "save_as" => "save_as",
                "overwrite-external" => "overwrite_external",
                other => other,
            };
            save_arguments.insert("mode".to_string(), json!(save_mode));
            if let Some(destination) = flag_value(flags, "--destination")? {
                save_arguments.insert("destination_path".to_string(), json!(destination));
            } else if save_mode == "save_as" {
                return Err(CoreError::invalid_args(
                    "document save --mode save-as requires --destination",
                ));
            }
            insert_working_directory_flag(&mut save_arguments, flags)?;
            save_arguments.insert("content".to_string(), json!(content));
            save_arguments.insert("content_sha256".to_string(), json!(content_sha256));
            if let Some(change_token) = flag_value(flags, "--change-token")? {
                save_arguments.insert("change_token".to_string(), json!(change_token));
            }
            if let Some(hash) = flag_value(flags, "--expected-target-disk-sha256")? {
                save_arguments.insert("expected_target_disk_sha256".to_string(), json!(hash));
            }
            if args.iter().any(|arg| arg == "--overwrite") {
                save_arguments.insert("overwrite".to_string(), json!(true));
            }
            ensure_idempotency_key(&mut context);
            let save_key = context
                .idempotency_key
                .clone()
                .expect("document save idempotency key was ensured");
            let saved = api.invoke("document_save", Value::Object(save_arguments), context)?;
            let saved_revision = saved.data["revision"]
                .as_str()
                .unwrap_or_default()
                .to_string();
            let saved_sha256 = saved.data["content_sha256"]
                .as_str()
                .unwrap_or_default()
                .to_string();
            let close_context = ExecutionContext {
                idempotency_key: Some(format!("{save_key}-close")),
                ..ExecutionContext::default()
            };
            let _ = api.invoke(
                "document_close",
                json!({
                    "document_id": saved.data["document"]["document_id"],
                    "expected_revision": saved_revision,
                    "working_copy_sha256": saved_sha256,
                    "dirty_policy": "error"
                }),
                close_context,
            )?;
            emit_result(saved, true)
        }
        Some(command) => Err(CoreError::invalid_args(format!(
            "unknown document command: {command}"
        ))),
    }
}

fn run_files(args: &[String], context: ExecutionContext) -> Result<(), CoreError> {
    match args.first().map(String::as_str) {
        None | Some("help") | Some("--help") | Some("-h") => {
            eprintln!(
                "usage: kite-cli files <list|stat|read|copy|move|delete|rename|status|cancel> [options]\n\
                 \n  list [PATH] [--sort name|modified|kind|size] [--descending]\n\
                 \n  stat PATH\n\
                 \n  read PATH [--max-bytes N] [--truncate]\n\
                 \n  copy SOURCE... --destination DIR [--working-directory DIR] [--conflict-policy error|unique|replace] [--no-recursive] [--no-wait]\n\
                 \n  move SOURCE... --destination DIR [--working-directory DIR] [--conflict-policy error|unique|replace] [--no-recursive] [--no-wait]\n\
                 \n  delete PATH... [--working-directory DIR] [--permanent] [--no-recursive] [--no-wait]\n\
                 \n  rename SOURCE --name NAME [--working-directory DIR] [--conflict-policy error|unique|replace]\n\
                 \n  status OPERATION_ID [--wait-ms N] [--no-items] [--item-offset N] [--item-limit N]\n\
                 \n  cancel OPERATION_ID [--reason TEXT]"
            );
            Ok(())
        }
        Some("list") => {
            let mut arguments = Map::new();
            if let Some(path) = args.get(1).filter(|value| !value.starts_with("--")) {
                arguments.insert("path".to_string(), json!(path));
            }
            if let Some(sort) = flag_value(&args[1..], "--sort")? {
                arguments.insert("sort_by".to_string(), json!(sort));
            }
            if args.iter().any(|arg| arg == "--descending") {
                arguments.insert("ascending".to_string(), json!(false));
            }
            let result = CoreApi::new().invoke("files_list", Value::Object(arguments), context)?;
            emit_result(result, true)
        }
        Some("stat") => {
            let path = args
                .get(1)
                .ok_or_else(|| CoreError::invalid_args("files stat requires PATH"))?;
            let result = CoreApi::new().invoke("files_stat", json!({ "path": path }), context)?;
            emit_result(result, true)
        }
        Some("read") => {
            let path = args
                .get(1)
                .ok_or_else(|| CoreError::invalid_args("files read requires PATH"))?;
            let mut arguments = Map::new();
            arguments.insert("path".to_string(), json!(path));
            if let Some(max_bytes) = flag_value(&args[2..], "--max-bytes")? {
                let parsed = max_bytes.parse::<u64>().map_err(|error| {
                    CoreError::invalid_args(format!("invalid --max-bytes: {error}"))
                })?;
                arguments.insert("max_bytes".to_string(), json!(parsed));
            }
            if args.iter().any(|arg| arg == "--truncate") {
                arguments.insert("truncate".to_string(), json!(true));
            }
            let result =
                CoreApi::new().invoke("files_read_text", Value::Object(arguments), context)?;
            emit_result(result, true)
        }
        Some("copy") => run_files_transfer("files_copy", &args[1..], context),
        Some("move") => run_files_transfer("files_move", &args[1..], context),
        Some("delete") => run_files_delete(&args[1..], context),
        Some("rename") => run_files_rename(&args[1..], context),
        Some("status") => run_files_status(&args[1..], context),
        Some("cancel") => run_files_cancel(&args[1..], context),
        Some(command) => Err(CoreError::invalid_args(format!(
            "unknown files command: {command}"
        ))),
    }
}

fn run_files_transfer(
    tool: &str,
    args: &[String],
    mut context: ExecutionContext,
) -> Result<(), CoreError> {
    let mut sources = Vec::new();
    let mut index = 0;
    while index < args.len() && !args[index].starts_with("--") {
        sources.push(args[index].clone());
        index += 1;
    }
    if sources.is_empty() {
        return Err(CoreError::invalid_args(format!(
            "files {tool} requires SOURCE paths"
        )));
    }
    let flags = &args[index..];
    let destination = flag_value(flags, "--destination")?
        .ok_or_else(|| CoreError::invalid_args("files copy/move requires --destination"))?;
    let mut arguments = Map::new();
    arguments.insert("sources".to_string(), json!(sources));
    arguments.insert("destination".to_string(), json!(destination));
    insert_files_common_flags(&mut arguments, flags)?;
    let no_wait = flags.iter().any(|arg| arg == "--no-wait");
    ensure_idempotency_key(&mut context);
    prepare_files_arguments(tool, &mut arguments)?;
    let mut api = CoreApi::new();
    let (result, terminal_error) =
        start_and_wait_files(&mut api, tool, arguments, context, no_wait)?;
    emit_result(result, true)?;
    if let Some(error) = terminal_error {
        return Err(error);
    }
    Ok(())
}

fn run_files_delete(args: &[String], mut context: ExecutionContext) -> Result<(), CoreError> {
    let mut paths = Vec::new();
    let mut index = 0;
    while index < args.len() && !args[index].starts_with("--") {
        paths.push(args[index].clone());
        index += 1;
    }
    if paths.is_empty() {
        return Err(CoreError::invalid_args("files delete requires PATH paths"));
    }
    let flags = &args[index..];
    let mut arguments = Map::new();
    arguments.insert("paths".to_string(), json!(paths));
    if flags.iter().any(|arg| arg == "--permanent") {
        arguments.insert("mode".to_string(), json!("permanent"));
    }
    if flags.iter().any(|arg| arg == "--no-recursive") {
        arguments.insert("recursive".to_string(), json!(false));
    }
    insert_working_directory_flag(&mut arguments, flags)?;
    let no_wait = flags.iter().any(|arg| arg == "--no-wait");
    ensure_idempotency_key(&mut context);
    prepare_files_arguments("files_delete", &mut arguments)?;
    let mut api = CoreApi::new();
    let (result, terminal_error) =
        start_and_wait_files(&mut api, "files_delete", arguments, context, no_wait)?;
    emit_result(result, true)?;
    if let Some(error) = terminal_error {
        return Err(error);
    }
    Ok(())
}

fn run_files_rename(args: &[String], mut context: ExecutionContext) -> Result<(), CoreError> {
    let source = args
        .first()
        .filter(|arg| !arg.starts_with("--"))
        .ok_or_else(|| CoreError::invalid_args("files rename requires SOURCE"))?;
    let flags = &args[1..];
    let new_name = flag_value(flags, "--name")?
        .ok_or_else(|| CoreError::invalid_args("files rename requires --name"))?;
    let mut arguments = Map::new();
    arguments.insert("source".to_string(), json!(source));
    arguments.insert("new_name".to_string(), json!(new_name));
    insert_files_common_flags(&mut arguments, flags)?;
    ensure_idempotency_key(&mut context);
    prepare_files_arguments("files_rename", &mut arguments)?;
    let mut api = CoreApi::new();
    let (result, terminal_error) =
        start_and_wait_files(&mut api, "files_rename", arguments, context, false)?;
    emit_result(result, true)?;
    if let Some(error) = terminal_error {
        return Err(error);
    }
    Ok(())
}

fn run_files_status(args: &[String], context: ExecutionContext) -> Result<(), CoreError> {
    let operation_id = args
        .first()
        .filter(|arg| !arg.starts_with("--"))
        .ok_or_else(|| CoreError::invalid_args("files status requires OPERATION_ID"))?;
    let mut arguments = Map::new();
    arguments.insert("operation_id".to_string(), json!(operation_id));
    if let Some(value) = flag_value(&args[1..], "--wait-ms")? {
        arguments.insert(
            "wait_ms".to_string(),
            json!(parse_u64_flag("--wait-ms", &value)?),
        );
    }
    if args.iter().any(|arg| arg == "--no-items") {
        arguments.insert("include_items".to_string(), json!(false));
    }
    if let Some(value) = flag_value(&args[1..], "--item-offset")? {
        arguments.insert(
            "item_offset".to_string(),
            json!(parse_u64_flag("--item-offset", &value)?),
        );
    }
    if let Some(value) = flag_value(&args[1..], "--item-limit")? {
        arguments.insert(
            "item_limit".to_string(),
            json!(parse_u64_flag("--item-limit", &value)?),
        );
    }
    let result =
        CoreApi::new().invoke("files_operation_status", Value::Object(arguments), context)?;
    emit_result(result, true)
}

fn run_files_cancel(args: &[String], context: ExecutionContext) -> Result<(), CoreError> {
    let operation_id = args
        .first()
        .filter(|arg| !arg.starts_with("--"))
        .ok_or_else(|| CoreError::invalid_args("files cancel requires OPERATION_ID"))?;
    let mut arguments = Map::new();
    arguments.insert("operation_id".to_string(), json!(operation_id));
    if let Some(reason) = flag_value(&args[1..], "--reason")? {
        arguments.insert("reason".to_string(), json!(reason));
    }
    let result =
        CoreApi::new().invoke("files_operation_cancel", Value::Object(arguments), context)?;
    emit_result(result, true)
}

fn insert_files_common_flags(
    arguments: &mut Map<String, Value>,
    args: &[String],
) -> Result<(), CoreError> {
    insert_working_directory_flag(arguments, args)?;
    if let Some(value) = flag_value(args, "--conflict-policy")? {
        arguments.insert("conflict_policy".to_string(), json!(value));
    }
    if args.iter().any(|arg| arg == "--no-recursive") {
        arguments.insert("recursive".to_string(), json!(false));
    }
    Ok(())
}

fn insert_working_directory_flag(
    arguments: &mut Map<String, Value>,
    args: &[String],
) -> Result<(), CoreError> {
    if let Some(value) = flag_value(args, "--working-directory")? {
        arguments.insert("working_directory".to_string(), json!(value));
    }
    Ok(())
}

fn is_files_start_tool(tool: &str) -> bool {
    matches!(
        tool,
        "files_copy" | "files_move" | "files_delete" | "files_rename"
    )
}

fn ensure_idempotency_key(context: &mut ExecutionContext) {
    if context.idempotency_key.as_deref().is_none_or(str::is_empty) {
        let key = format!(
            "kite-cli-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        );
        eprintln!("idempotency_key={key}");
        context.idempotency_key = Some(key);
    }
}

fn prepare_files_arguments(
    tool: &str,
    arguments: &mut Map<String, Value>,
) -> Result<(), CoreError> {
    if !tool.starts_with("files_")
        || matches!(tool, "files_operation_status" | "files_operation_cancel")
        || arguments.contains_key("working_directory")
    {
        return Ok(());
    }
    let has_relative_path = match tool {
        "files_copy" | "files_move" => {
            arguments
                .get("sources")
                .and_then(Value::as_array)
                .is_some_and(|values| {
                    values
                        .iter()
                        .filter_map(Value::as_str)
                        .any(|value| !std::path::Path::new(value).is_absolute())
                })
                || arguments
                    .get("destination")
                    .and_then(Value::as_str)
                    .is_some_and(|value| !std::path::Path::new(value).is_absolute())
        }
        "files_delete" => arguments
            .get("paths")
            .and_then(Value::as_array)
            .is_some_and(|values| {
                values
                    .iter()
                    .filter_map(Value::as_str)
                    .any(|value| !std::path::Path::new(value).is_absolute())
            }),
        "files_rename" => arguments
            .get("source")
            .and_then(Value::as_str)
            .is_some_and(|value| !std::path::Path::new(value).is_absolute()),
        _ => false,
    };
    if has_relative_path {
        let cwd = std::env::current_dir().map_err(|error| {
            CoreError::invalid_args(format!("cannot resolve current directory: {error}"))
        })?;
        arguments.insert(
            "working_directory".to_string(),
            json!(cwd.to_string_lossy()),
        );
    }
    Ok(())
}

fn start_and_wait_files(
    api: &mut CoreApi,
    tool: &str,
    arguments: Map<String, Value>,
    context: ExecutionContext,
    no_wait: bool,
) -> Result<(CoreResult, Option<CoreError>), CoreError> {
    let mut result = api.invoke(tool, Value::Object(arguments), context.clone())?;
    let operation_id = result
        .data
        .get("operation_id")
        .and_then(Value::as_str)
        .ok_or_else(|| CoreError::new("files_internal_error", "missing operation_id"))?
        .to_string();
    if no_wait {
        return Ok((result, None));
    }
    loop {
        let state = files_state(&result.data).unwrap_or_default();
        if is_files_terminal_state(state) {
            let terminal_error = files_terminal_error(&result.data);
            return Ok((result, terminal_error));
        }
        result = api.invoke(
            "files_operation_status",
            json!({
                "operation_id": operation_id,
                "wait_ms": 30_000,
            }),
            context.clone(),
        )?;
    }
}

fn files_terminal_error(data: &Value) -> Option<CoreError> {
    let state = files_state(data).unwrap_or_default();
    if state == "completed" {
        return None;
    }
    if state == "cancelled" {
        return Some(
            CoreError::new("cancelled", "files operation was cancelled")
                .with_kind(kite_core::core_api::CoreErrorKind::Cancelled)
                .retryable(true)
                .with_details(data.clone()),
        );
    }
    if matches!(state, "partial" | "failed") {
        let first_error = data
            .get("items")
            .and_then(Value::as_array)
            .and_then(|items| items.iter().find_map(|item| item.get("error")));
        let code = first_error
            .and_then(|error| error.get("code"))
            .and_then(Value::as_str)
            .unwrap_or("files_operation_failed");
        let message = first_error
            .and_then(|error| error.get("message"))
            .and_then(Value::as_str)
            .unwrap_or("files operation did not complete successfully");
        let recovery = first_error
            .and_then(|error| error.get("recovery"))
            .and_then(Value::as_str)
            .unwrap_or("Inspect the operation snapshot and retry failed sources.");
        return Some(
            CoreError::new(code, message)
                .with_kind(kite_core::core_api::CoreErrorKind::External)
                .retryable(true)
                .with_recovery(recovery)
                .with_details(data.clone()),
        );
    }
    None
}

fn files_state(data: &Value) -> Option<&str> {
    data.get("state").and_then(Value::as_str)
}
fn is_files_terminal_state(state: &str) -> bool {
    matches!(state, "completed" | "partial" | "failed" | "cancelled")
}

fn run_search(args: &[String], context: ExecutionContext) -> Result<(), CoreError> {
    match args.first().map(String::as_str) {
        None | Some("help") | Some("--help") | Some("-h") => {
            eprintln!(
                "usage: kite-cli search <status|rebuild|names|content|events|cancel> [options]\n\
                 \n  status [ROOT]... [--indices name,content] [--request-id ID] [--include-result]\n\
                 \n  rebuild ROOT... [--indices name,content] [--mode incremental|full] [--request-id ID] [--wait-ms N]\n\
                 \n  names QUERY --root PATH... [--regex] [--case-sensitive] [--kind KIND] [--modified-within-seconds N] [--limit N] [--wait-ms N]\n\
                 \n  content QUERY --root PATH... [--regex] [--case-sensitive] [--kind KIND] [--modified-within-seconds N] [--max-files N] [--wait-ms N]\n\
                 \n  events REQUEST_ID [--after-sequence N] [--limit N] [--wait-ms N]\n\
                 \n  cancel REQUEST_ID"
            );
            Ok(())
        }
        Some("status") => {
            let mut arguments = Map::new();
            let roots = positional_values(&args[1..]);
            if !roots.is_empty() {
                arguments.insert("roots".to_string(), json!(roots));
            }
            insert_search_indices(&mut arguments, &args[1..])?;
            if let Some(request_id) = flag_value(&args[1..], "--request-id")? {
                arguments.insert("request_id".to_string(), json!(request_id));
            }
            if args.iter().any(|arg| arg == "--include-result") {
                arguments.insert("include_request_result".to_string(), json!(true));
            }
            let result =
                CoreApi::new().invoke("search_status", Value::Object(arguments), context)?;
            emit_result(result, true)
        }
        Some("rebuild") => {
            let roots = positional_values(&args[1..]);
            if roots.is_empty() {
                return Err(CoreError::invalid_args(
                    "search rebuild requires ROOT paths",
                ));
            }
            let mut arguments = Map::new();
            arguments.insert("roots".to_string(), json!(roots));
            insert_search_indices(&mut arguments, &args[1..])?;
            if let Some(mode) = flag_value(&args[1..], "--mode")? {
                arguments.insert("mode".to_string(), json!(mode));
            }
            if let Some(request_id) = flag_value(&args[1..], "--request-id")? {
                arguments.insert("request_id".to_string(), json!(request_id));
            }
            if let Some(value) = flag_value(&args[1..], "--wait-ms")? {
                arguments.insert(
                    "wait_ms".to_string(),
                    json!(parse_u64_flag("--wait-ms", &value)?),
                );
            }
            let result =
                CoreApi::new().invoke("search_rebuild", Value::Object(arguments), context)?;
            emit_result(result, true)
        }
        Some(command @ ("names" | "content")) => run_search_query(command, &args[1..], context),
        Some("events") => {
            let request_id = args
                .get(1)
                .filter(|arg| !arg.starts_with("--"))
                .ok_or_else(|| CoreError::invalid_args("search events requires REQUEST_ID"))?;
            let mut arguments = Map::new();
            arguments.insert("request_id".to_string(), json!(request_id));
            if let Some(value) = flag_value(&args[2..], "--after-sequence")? {
                arguments.insert(
                    "after_sequence".to_string(),
                    json!(parse_u64_flag("--after-sequence", &value)?),
                );
            }
            if let Some(value) = flag_value(&args[2..], "--limit")? {
                arguments.insert(
                    "limit".to_string(),
                    json!(parse_u64_flag("--limit", &value)?),
                );
            }
            if let Some(value) = flag_value(&args[2..], "--wait-ms")? {
                arguments.insert(
                    "wait_ms".to_string(),
                    json!(parse_u64_flag("--wait-ms", &value)?),
                );
            }
            let result =
                CoreApi::new().invoke("search_events", Value::Object(arguments), context)?;
            emit_result(result, true)
        }
        Some("cancel") => {
            let request_id = args
                .get(1)
                .filter(|arg| !arg.starts_with("--"))
                .ok_or_else(|| CoreError::invalid_args("search cancel requires REQUEST_ID"))?;
            let result = CoreApi::new().invoke(
                "search_cancel",
                json!({ "request_id": request_id }),
                context,
            )?;
            emit_result(result, true)
        }
        Some(command) => Err(CoreError::invalid_args(format!(
            "unknown search command: {command}"
        ))),
    }
}

fn run_search_query(
    command: &str,
    args: &[String],
    context: ExecutionContext,
) -> Result<(), CoreError> {
    let query = args
        .first()
        .filter(|arg| !arg.starts_with("--"))
        .ok_or_else(|| CoreError::invalid_args(format!("search {command} requires QUERY")))?;
    let roots = flag_values(&args[1..], "--root")?;
    if roots.is_empty() {
        return Err(CoreError::invalid_args(format!(
            "search {command} requires at least one --root PATH"
        )));
    }
    let tool = if command == "names" {
        "search_names"
    } else {
        "search_content"
    };
    let mut arguments = Map::new();
    arguments.insert("scope".to_string(), json!({ "roots": roots }));
    arguments.insert("query".to_string(), json!(query));
    if args.iter().any(|arg| arg == "--regex") {
        arguments.insert("query_mode".to_string(), json!("regex"));
    }
    if args.iter().any(|arg| arg == "--case-sensitive") {
        arguments.insert("case_sensitive".to_string(), json!(true));
    }
    let mut filters = Map::new();
    if let Some(kind) = flag_value(&args[1..], "--kind")? {
        filters.insert("kind".to_string(), json!(kind));
    }
    if let Some(value) = flag_value(&args[1..], "--modified-within-seconds")? {
        filters.insert(
            "modified_within_seconds".to_string(),
            json!(parse_u64_flag("--modified-within-seconds", &value)?),
        );
    }
    if !filters.is_empty() {
        arguments.insert("filters".to_string(), Value::Object(filters));
    }
    if command == "names" {
        if let Some(value) = flag_value(&args[1..], "--limit")? {
            arguments.insert(
                "limit".to_string(),
                json!(parse_u64_flag("--limit", &value)?),
            );
        }
    } else if let Some(value) = flag_value(&args[1..], "--max-files")? {
        arguments.insert(
            "max_files".to_string(),
            json!(parse_u64_flag("--max-files", &value)?),
        );
    }
    if let Some(value) = flag_value(&args[1..], "--request-id")? {
        arguments.insert("request_id".to_string(), json!(value));
    }
    if let Some(value) = flag_value(&args[1..], "--wait-ms")? {
        arguments.insert(
            "wait_ms".to_string(),
            json!(parse_u64_flag("--wait-ms", &value)?),
        );
    }
    prepare_search_arguments(tool, &mut arguments)?;
    let result = CoreApi::new().invoke(tool, Value::Object(arguments), context)?;
    emit_result(result, true)
}

fn insert_search_indices(
    arguments: &mut Map<String, Value>,
    args: &[String],
) -> Result<(), CoreError> {
    if let Some(value) = flag_value(args, "--indices")? {
        let indices = value
            .split(',')
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .collect::<Vec<_>>();
        arguments.insert("indices".to_string(), json!(indices));
    }
    Ok(())
}

fn positional_values(args: &[String]) -> Vec<String> {
    let mut values = Vec::new();
    let mut index = 0;
    while index < args.len() {
        let value = &args[index];
        if value.starts_with("--") {
            if !matches!(value.as_str(), "--include-result") {
                index += 1;
            }
            index += 1;
            continue;
        }
        values.push(value.clone());
        index += 1;
    }
    values
}

fn prepare_search_arguments(
    tool: &str,
    arguments: &mut Map<String, Value>,
) -> Result<(), CoreError> {
    let cwd = std::env::current_dir().map_err(|error| {
        CoreError::invalid_args(format!("cannot resolve current directory: {error}"))
    })?;
    match tool {
        "search_names" | "search_content" => {
            let Some(scope) = arguments.get_mut("scope").and_then(Value::as_object_mut) else {
                return Ok(());
            };
            resolve_relative_roots(scope.get_mut("roots"), &cwd)?;
        }
        "search_rebuild" | "search_status" => {
            resolve_relative_roots(arguments.get_mut("roots"), &cwd)?;
        }
        _ => {}
    }
    Ok(())
}

fn resolve_relative_roots(
    value: Option<&mut Value>,
    cwd: &std::path::Path,
) -> Result<(), CoreError> {
    let Some(value) = value else {
        return Ok(());
    };
    let Some(values) = value.as_array_mut() else {
        return Ok(());
    };
    for value in values {
        let Some(text) = value.as_str() else {
            continue;
        };
        let path = std::path::Path::new(text);
        if !path.is_absolute() {
            *value = json!(cwd.join(path).to_string_lossy());
        }
    }
    Ok(())
}

fn run_updater(args: &[String], context: ExecutionContext) -> Result<(), CoreError> {
    match args.first().map(String::as_str) {
        None | Some("help") | Some("--help") | Some("-h") => {
            eprintln!(
                "usage: kite-cli updater <check|download|verify|install|status|cancel> [options]\n\
                 \n  check [--channel auto|stable|preview] [--target auto|windows-x86_64|macos-aarch64] [--timeout-ms N] [--no-notes]\n\
                 \n  download (--latest | --artifact-file PATH) [--resume auto|restart] [--no-wait]\n\
                 \n  verify PATH (--artifact-file PATH | --sha256 HASH --size N --target TARGET) [--no-wait]\n\
                 \n  install PATH --artifact-file PATH --confirmed-version VERSION [--no-wait]\n\
                 \n  status OPERATION_ID [--after-event-seq N] [--wait-ms N]\n\
                 \n  cancel OPERATION_ID [--wait-ms N]"
            );
            Ok(())
        }
        Some("check") => {
            let flags = &args[1..];
            let mut arguments = Map::new();
            if let Some(channel) = flag_value(flags, "--channel")? {
                arguments.insert("channel".to_string(), json!(channel));
            }
            if let Some(target) = flag_value(flags, "--target")? {
                arguments.insert("target".to_string(), json!(target));
            }
            if let Some(value) = flag_value(flags, "--timeout-ms")? {
                arguments.insert(
                    "timeout_ms".to_string(),
                    json!(parse_u64_flag("--timeout-ms", &value)?),
                );
            }
            if flags.iter().any(|arg| arg == "--no-notes") {
                arguments.insert("include_release_notes".to_string(), json!(false));
            }
            let result =
                CoreApi::new().invoke("updater_check", Value::Object(arguments), context)?;
            emit_result(result, true)
        }
        Some("download") => {
            let flags = &args[1..];
            let mut api = CoreApi::new();
            let artifact = if flags.iter().any(|arg| arg == "--latest") {
                let checked = api.invoke("updater_check", json!({}), context.clone())?;
                if checked.data["update_available"] != true {
                    return emit_result(checked, true);
                }
                checked.data["artifact"].clone()
            } else {
                read_updater_artifact_file(flags)?
            };
            let mut download = Map::new();
            download.insert("artifact".to_string(), artifact);
            if let Some(policy) = flag_value(flags, "--resume")? {
                download.insert("resume_policy".to_string(), json!(policy));
            }
            let no_wait = flags.iter().any(|arg| arg == "--no-wait");
            let result =
                api.invoke("updater_download", Value::Object(download), context.clone())?;
            emit_updater_result(&mut api, result, context, no_wait, false)
        }
        Some("verify") => {
            let path = args
                .get(1)
                .filter(|value| !value.starts_with("--"))
                .ok_or_else(|| CoreError::invalid_args("updater verify requires PATH"))?;
            let flags = &args[2..];
            let expected = if flags.iter().any(|arg| arg == "--artifact-file") {
                read_updater_artifact_file(flags)?
            } else {
                let sha256 = flag_value(flags, "--sha256")?.ok_or_else(|| {
                    CoreError::invalid_args("updater verify requires --sha256 or --artifact-file")
                })?;
                let size = flag_value(flags, "--size")?.ok_or_else(|| {
                    CoreError::invalid_args("updater verify requires --size or --artifact-file")
                })?;
                let target = flag_value(flags, "--target")?
                    .ok_or_else(|| CoreError::invalid_args("local verify requires --target"))?;
                json!({
                    "artifact_id": null,
                    "release_tag": null,
                    "version": null,
                    "channel": null,
                    "target": target,
                    "asset_name": std::path::Path::new(path).file_name().and_then(|name| name.to_str()).unwrap_or("artifact"),
                    "asset_url": null,
                    "size": parse_u64_flag("--size", &size)?,
                    "sha256": sha256,
                    "release_bound": false,
                })
            };
            let mut arguments = Map::new();
            arguments.insert("artifact_path".to_string(), json!(path));
            arguments.insert("expected".to_string(), expected);
            let no_wait = flags.iter().any(|arg| arg == "--no-wait");
            let mut api = CoreApi::new();
            let result = api.invoke("updater_verify", Value::Object(arguments), context.clone())?;
            emit_updater_result(&mut api, result, context, no_wait, false)
        }
        Some("install") => {
            let path = args
                .get(1)
                .filter(|value| !value.starts_with("--"))
                .ok_or_else(|| CoreError::invalid_args("updater install requires PATH"))?;
            let flags = &args[2..];
            let confirmed_version = flag_value(flags, "--confirmed-version")?.ok_or_else(|| {
                CoreError::invalid_args("updater install requires --confirmed-version")
            })?;
            let mut arguments = Map::new();
            arguments.insert("artifact_path".to_string(), json!(path));
            arguments.insert("artifact".to_string(), read_updater_artifact_file(flags)?);
            arguments.insert("confirmed_version".to_string(), json!(confirmed_version));
            arguments.insert("restart".to_string(), json!(true));
            if let Some(value) = flag_value(flags, "--wait-for-handoff-ms")? {
                arguments.insert(
                    "wait_for_handoff_ms".to_string(),
                    json!(parse_u64_flag("--wait-for-handoff-ms", &value)?),
                );
            }
            let no_wait = flags.iter().any(|arg| arg == "--no-wait");
            let mut api = CoreApi::new();
            let result =
                api.invoke("updater_install", Value::Object(arguments), context.clone())?;
            emit_updater_result(&mut api, result, context, no_wait, true)
        }
        Some("status") => {
            let operation_id = args
                .get(1)
                .filter(|value| !value.starts_with("--"))
                .ok_or_else(|| CoreError::invalid_args("updater status requires OPERATION_ID"))?;
            let flags = &args[2..];
            let mut arguments = Map::new();
            arguments.insert("operation_id".to_string(), json!(operation_id));
            if let Some(value) = flag_value(flags, "--after-event-seq")? {
                arguments.insert(
                    "after_event_seq".to_string(),
                    json!(parse_u64_flag("--after-event-seq", &value)?),
                );
            }
            if let Some(value) = flag_value(flags, "--wait-ms")? {
                arguments.insert(
                    "wait_ms".to_string(),
                    json!(parse_u64_flag("--wait-ms", &value)?),
                );
            }
            let result =
                CoreApi::new().invoke("updater_status", Value::Object(arguments), context)?;
            emit_result(result, true)
        }
        Some("cancel") => {
            let operation_id = args
                .get(1)
                .filter(|value| !value.starts_with("--"))
                .ok_or_else(|| CoreError::invalid_args("updater cancel requires OPERATION_ID"))?;
            let flags = &args[2..];
            let mut arguments = Map::new();
            arguments.insert("operation_id".to_string(), json!(operation_id));
            if let Some(value) = flag_value(flags, "--wait-ms")? {
                arguments.insert(
                    "wait_ms".to_string(),
                    json!(parse_u64_flag("--wait-ms", &value)?),
                );
            }
            let result =
                CoreApi::new().invoke("updater_cancel", Value::Object(arguments), context)?;
            emit_result(result, true)
        }
        Some(command) => Err(CoreError::invalid_args(format!(
            "unknown updater command: {command}"
        ))),
    }
}

fn read_updater_artifact_file(flags: &[String]) -> Result<Value, CoreError> {
    let path = flag_value(flags, "--artifact-file")?
        .ok_or_else(|| CoreError::invalid_args("--artifact-file is required"))?;
    let bytes = fs::read(&path)
        .map_err(|error| CoreError::new("io", format!("cannot read --artifact-file: {error}")))?;
    let value: Value = serde_json::from_slice(&bytes).map_err(|error| {
        CoreError::invalid_args(format!("invalid --artifact-file JSON: {error}"))
    })?;
    if value.get("artifact").is_some_and(Value::is_object) {
        Ok(value["artifact"].clone())
    } else {
        Ok(value)
    }
}

fn emit_updater_result(
    api: &mut CoreApi,
    mut result: CoreResult,
    context: ExecutionContext,
    no_wait: bool,
    install: bool,
) -> Result<(), CoreError> {
    if no_wait {
        return emit_result(result, true);
    }
    let operation_id = result.data["operation"]["operation_id"]
        .as_str()
        .ok_or_else(|| {
            CoreError::new(
                "updater_internal_error",
                "updater result has no operation_id",
            )
        })?
        .to_string();
    loop {
        let state = result.data["operation"]["state"]
            .as_str()
            .unwrap_or_default();
        if matches!(
            state,
            "succeeded" | "failed" | "cancelled" | "timed_out" | "handed_off"
        ) {
            break;
        }
        result = api.invoke(
            "updater_status",
            json!({
                "operation_id": operation_id,
                "after_event_seq": result.data["next_event_seq"],
                "wait_ms": 30_000,
            }),
            context.clone(),
        )?;
    }
    let terminal_error = if install && result.data["operation"]["state"] == "handed_off" {
        None
    } else {
        let error = result.data["operation"]["error"].clone();
        (!error.is_null()).then(|| {
            serde_json::from_value::<CoreError>(error).unwrap_or_else(|_| {
                CoreError::new("updater_internal_error", "invalid terminal updater error")
            })
        })
    };
    emit_result(result, true)?;
    if let Some(error) = terminal_error {
        return Err(error);
    }
    Ok(())
}

fn run_archive(args: &[String], context: ExecutionContext) -> Result<(), CoreError> {
    match args.first().map(String::as_str) {
        None | Some("help") | Some("--help") | Some("-h") => {
            eprintln!(
                "usage: kite-cli archive <list|create|extract|status|cancel> [options]\n\
                 \n  list SOURCE [--format zip|tar_gz] [--max-entries N] [--cursor CURSOR]\n\
                 \n  create SOURCE... (--destination PATH | --auto-destination) --format zip|tar_gz [--overwrite fail|replace|unique] [--no-wait]\n\
                 \n  extract SOURCE (--here | --destination DIR) [--format zip|tar_gz] [--overwrite fail|replace|unique] [--no-wait]\n\
                 \n  status OPERATION_ID [--after-event-seq N] [--wait-ms N]\n\
                 \n  cancel OPERATION_ID [--wait-ms N]"
            );
            Ok(())
        }
        Some("list") => run_archive_list(&args[1..], context),
        Some("create") => run_archive_create(&args[1..], context),
        Some("extract") => run_archive_extract(&args[1..], context),
        Some("status") => run_archive_status(&args[1..], context),
        Some("cancel") => run_archive_cancel(&args[1..], context),
        Some(command) => Err(CoreError::invalid_args(format!(
            "unknown archive command: {command}"
        ))),
    }
}

fn run_archive_list(args: &[String], context: ExecutionContext) -> Result<(), CoreError> {
    let source = args
        .first()
        .filter(|arg| !arg.starts_with("--"))
        .ok_or_else(|| CoreError::invalid_args("archive list requires SOURCE"))?;
    let mut arguments = Map::new();
    arguments.insert("source".to_string(), json!(source));
    insert_archive_common_flags(&mut arguments, args, true)?;
    let result = start_and_wait_archive("archive_list", arguments, context, false)?;
    emit_result(result, true)
}

fn run_archive_create(args: &[String], context: ExecutionContext) -> Result<(), CoreError> {
    let mut sources = Vec::new();
    let mut index = 0;
    while index < args.len() && !args[index].starts_with("--") {
        sources.push(args[index].clone());
        index += 1;
    }
    if sources.is_empty() {
        return Err(CoreError::invalid_args(
            "archive create requires one or more SOURCE paths",
        ));
    }
    let flags = &args[index..];
    let destination = flag_value(flags, "--destination")?;
    let auto_destination = flags.iter().any(|arg| arg == "--auto-destination");
    match (destination.as_deref(), auto_destination) {
        (Some(_), false) => {}
        (None, true) => {}
        (Some(_), true) => {
            return Err(CoreError::invalid_args(
                "--destination and --auto-destination are mutually exclusive",
            ));
        }
        (None, false) => {
            return Err(CoreError::invalid_args(
                "archive create requires --destination or --auto-destination",
            ));
        }
    }
    let format = flag_value(flags, "--format")?
        .ok_or_else(|| CoreError::invalid_args("archive create requires --format"))?;
    let mut arguments = Map::new();
    arguments.insert("sources".to_string(), json!(sources));
    arguments.insert("format".to_string(), json!(format));
    if let Some(destination) = destination {
        arguments.insert("destination_mode".to_string(), json!("exact"));
        arguments.insert("destination".to_string(), json!(destination));
    } else {
        arguments.insert("destination_mode".to_string(), json!("auto"));
    }
    insert_archive_create_flags(&mut arguments, flags)?;
    let no_wait = flags.iter().any(|arg| arg == "--no-wait");
    let result = start_and_wait_archive("archive_create", arguments, context, no_wait)?;
    emit_result(result, true)
}

fn run_archive_extract(args: &[String], context: ExecutionContext) -> Result<(), CoreError> {
    let source = args
        .first()
        .filter(|arg| !arg.starts_with("--"))
        .ok_or_else(|| CoreError::invalid_args("archive extract requires SOURCE"))?;
    let flags = &args[1..];
    let here = flags.iter().any(|arg| arg == "--here");
    let destination = flag_value(flags, "--destination")?;
    let mut arguments = Map::new();
    arguments.insert("source".to_string(), json!(source));
    match (here, destination) {
        (true, None) => {
            arguments.insert("destination_mode".to_string(), json!("auto_folder"));
        }
        (false, Some(destination)) => {
            arguments.insert("destination_mode".to_string(), json!("explicit_directory"));
            arguments.insert("destination_directory".to_string(), json!(destination));
        }
        (true, Some(_)) => {
            return Err(CoreError::invalid_args(
                "--here and --destination are mutually exclusive",
            ));
        }
        (false, None) => {
            return Err(CoreError::invalid_args(
                "archive extract requires --here or --destination",
            ));
        }
    }
    insert_archive_common_flags(&mut arguments, flags, false)?;
    let no_wait = flags.iter().any(|arg| arg == "--no-wait");
    let result = start_and_wait_archive("archive_extract", arguments, context, no_wait)?;
    emit_result(result, true)
}

fn run_archive_status(args: &[String], context: ExecutionContext) -> Result<(), CoreError> {
    let operation_id = args
        .first()
        .filter(|arg| !arg.starts_with("--"))
        .ok_or_else(|| CoreError::invalid_args("archive status requires OPERATION_ID"))?;
    let mut arguments = Map::new();
    arguments.insert("operation_id".to_string(), json!(operation_id));
    if let Some(value) = flag_value(&args[1..], "--after-event-seq")? {
        arguments.insert(
            "after_event_seq".to_string(),
            json!(parse_u64_flag("--after-event-seq", &value)?),
        );
    }
    if let Some(value) = flag_value(&args[1..], "--wait-ms")? {
        arguments.insert(
            "wait_ms".to_string(),
            json!(parse_u64_flag("--wait-ms", &value)?),
        );
    }
    let result = CoreApi::new().invoke("archive_status", Value::Object(arguments), context)?;
    emit_result(result, true)
}

fn run_archive_cancel(args: &[String], context: ExecutionContext) -> Result<(), CoreError> {
    let operation_id = args
        .first()
        .filter(|arg| !arg.starts_with("--"))
        .ok_or_else(|| CoreError::invalid_args("archive cancel requires OPERATION_ID"))?;
    let mut arguments = Map::new();
    arguments.insert("operation_id".to_string(), json!(operation_id));
    if let Some(value) = flag_value(&args[1..], "--wait-ms")? {
        arguments.insert(
            "wait_ms".to_string(),
            json!(parse_u64_flag("--wait-ms", &value)?),
        );
    }
    let result = CoreApi::new().invoke("archive_cancel", Value::Object(arguments), context)?;
    emit_result(result, true)
}

fn insert_archive_common_flags(
    arguments: &mut Map<String, Value>,
    args: &[String],
    list: bool,
) -> Result<(), CoreError> {
    if let Some(value) = flag_value(args, "--format")? {
        arguments.insert("format".to_string(), json!(value));
    }
    if let Some(value) = flag_value(args, "--overwrite")? {
        arguments.insert("overwrite".to_string(), json!(value));
    }
    if let Some(value) = flag_value(args, "--wait-ms")? {
        arguments.insert(
            "wait_ms".to_string(),
            json!(parse_u64_flag("--wait-ms", &value)?),
        );
    }
    if let Some(value) = flag_value(args, "--operation-timeout-ms")? {
        arguments.insert(
            "operation_timeout_ms".to_string(),
            json!(parse_u64_flag("--operation-timeout-ms", &value)?),
        );
    }
    if list {
        if let Some(value) = flag_value(args, "--max-entries")? {
            arguments.insert(
                "max_entries".to_string(),
                json!(parse_u64_flag("--max-entries", &value)?),
            );
        }
        if let Some(value) = flag_value(args, "--cursor")? {
            arguments.insert("cursor".to_string(), json!(value));
        }
        if let Some(value) = flag_value(args, "--entry-path-prefix")? {
            arguments.insert("entry_path_prefix".to_string(), json!(value));
        }
    }
    if args.iter().any(|arg| arg == "--exclude-hidden") {
        arguments.insert("include_hidden".to_string(), json!(false));
    }
    if args.iter().any(|arg| arg == "--no-preserve-times") {
        arguments.insert("preserve_times".to_string(), json!(false));
    }
    Ok(())
}

fn insert_archive_create_flags(
    arguments: &mut Map<String, Value>,
    args: &[String],
) -> Result<(), CoreError> {
    if let Some(value) = flag_value(args, "--path-mode")? {
        arguments.insert("path_mode".to_string(), json!(value));
    }
    insert_archive_common_flags(arguments, args, false)
}

fn start_and_wait_archive(
    tool: &str,
    mut arguments: Map<String, Value>,
    context: ExecutionContext,
    no_wait: bool,
) -> Result<CoreResult, CoreError> {
    arguments.insert("wait_ms".to_string(), json!(0));
    let mut api = CoreApi::new();
    let mut result = api.invoke(tool, Value::Object(arguments), context.clone())?;
    let operation_id = result
        .data
        .get("operation")
        .and_then(|operation| operation.get("operation_id"))
        .and_then(Value::as_str)
        .ok_or_else(|| CoreError::new("archive_internal_error", "missing operation_id"))?
        .to_string();
    if no_wait || archive_state(&result.data).is_some_and(is_terminal_state) {
        return finish_archive_result(result);
    }
    loop {
        result = api.invoke(
            "archive_status",
            json!({
                "operation_id": operation_id,
                "after_event_seq": 0,
                "wait_ms": 30_000,
            }),
            context.clone(),
        )?;
        if archive_state(&result.data).is_some_and(is_terminal_state) {
            return finish_archive_result(result);
        }
    }
}

fn finish_archive_result(result: CoreResult) -> Result<CoreResult, CoreError> {
    let operation = result.data.get("operation").unwrap_or(&Value::Null);
    let state = operation
        .get("state")
        .and_then(Value::as_str)
        .unwrap_or_default();
    if matches!(state, "failed" | "cancelled" | "timed_out") {
        let error = operation.get("error").cloned().ok_or_else(|| {
            CoreError::new(
                "archive_internal_error",
                "terminal archive operation has no error",
            )
        })?;
        let error = serde_json::from_value::<CoreError>(error)
            .map_err(|error| CoreError::new("archive_internal_error", error.to_string()))?;
        return Err(error);
    }
    Ok(result)
}

fn run_git(args: &[String], context: ExecutionContext) -> Result<(), CoreError> {
    run_vcs_family("git", args, context)
}

fn run_svn(args: &[String], context: ExecutionContext) -> Result<(), CoreError> {
    run_vcs_family("svn", args, context)
}

fn run_vcs(args: &[String], context: ExecutionContext) -> Result<(), CoreError> {
    match args.first().map(String::as_str) {
        Some("status") => run_vcs_operation_status(&args[1..], context),
        Some("cancel") => run_vcs_operation_cancel(&args[1..], context),
        _ => Err(CoreError::invalid_args(
            "usage: kite-cli vcs <status OPERATION_ID|cancel OPERATION_ID> [--wait-ms N]",
        )),
    }
}

fn run_vcs_family(
    family: &str,
    args: &[String],
    context: ExecutionContext,
) -> Result<(), CoreError> {
    let command = args.first().map(String::as_str).ok_or_else(|| {
        CoreError::invalid_args(format!("usage: kite-cli {family} <command> ..."))
    })?;
    let repository = args
        .get(1)
        .filter(|value| !value.starts_with("--"))
        .ok_or_else(|| {
            CoreError::invalid_args(format!("{family} {command} requires REPOSITORY"))
        })?;
    let flags = &args[2..];
    let tool = format!("{family}_{}", command.replace('-', "_"));
    let mut arguments = Map::new();
    arguments.insert("schema_version".to_string(), json!(1));
    arguments.insert("repository".to_string(), json!(repository));
    let read_only = matches!(command, "status" | "diff" | "history");
    let mut no_wait = false;

    match (family, command) {
        ("git", "status") => {
            insert_vcs_scope(&mut arguments, flags)?;
            if flags.iter().any(|arg| arg == "--include-ignored") {
                arguments.insert("include_ignored".to_string(), json!(true));
            }
        }
        ("git", "diff") => {
            insert_vcs_scope(&mut arguments, flags)?;
            if flags.iter().any(|arg| arg == "--staged") {
                arguments.insert(
                    "compare".to_string(),
                    json!({"old": {"kind": "treeish", "revision": "HEAD"}, "new": {"kind": "index"}}),
                );
            } else if flags.iter().any(|arg| arg == "--unstaged") {
                arguments.insert(
                    "compare".to_string(),
                    json!({"old": {"kind": "index"}, "new": {"kind": "worktree"}}),
                );
            }
        }
        ("git", "history") => {
            insert_vcs_scope(&mut arguments, flags)?;
            if let Some(limit) = flag_value(flags, "--limit")? {
                arguments.insert(
                    "limit".to_string(),
                    json!(parse_u64_flag("--limit", &limit)?),
                );
            }
            if let Some(cursor) = flag_value(flags, "--cursor")? {
                arguments.insert("cursor".to_string(), json!(cursor));
            }
        }
        ("git", "stage") | ("git", "unstage") => {
            let paths = flag_values(flags, "--path")?;
            if paths.is_empty() {
                return Err(CoreError::invalid_args(format!(
                    "git {command} requires --path PATH"
                )));
            }
            let targets = paths
                .into_iter()
                .map(|path| json!({"path": path, "selection": {"kind": "all"}}))
                .collect::<Vec<_>>();
            arguments.insert("targets".to_string(), json!(targets));
        }
        ("git", "commit") => {
            arguments.insert(
                "message".to_string(),
                json!(
                    flag_value(flags, "--message")?.ok_or_else(|| CoreError::invalid_args(
                        "git commit requires --message TEXT"
                    ))?
                ),
            );
            insert_true_flags(
                &mut arguments,
                flags,
                &[("--amend", "amend"), ("--signoff", "signoff")],
            );
            if flags.iter().any(|arg| arg == "--no-hooks") {
                arguments.insert("skip_hooks".to_string(), json!(true));
            }
        }
        ("git", "fetch") => {
            if let Some(remote) = flag_value(flags, "--remote")? {
                arguments.insert("remote".to_string(), json!(remote));
            }
            insert_true_flags(
                &mut arguments,
                flags,
                &[
                    ("--all-remotes", "all_remotes"),
                    ("--prune", "prune"),
                    ("--tags", "include_tags"),
                ],
            );
            no_wait = flags.iter().any(|arg| arg == "--no-wait");
        }
        ("git", "pull") => {
            if let Some(strategy) = flag_value(flags, "--strategy")? {
                arguments.insert("strategy".to_string(), json!(strategy.replace('-', "_")));
            }
            if flags.iter().any(|arg| arg == "--no-auto-stash") {
                arguments.insert("auto_stash".to_string(), json!(false));
            }
            if let Some(remote) = flag_value(flags, "--remote")? {
                arguments.insert("remote".to_string(), json!(remote));
            }
            if let Some(branch) = flag_value(flags, "--branch")? {
                arguments.insert("branch".to_string(), json!(branch));
            }
            no_wait = flags.iter().any(|arg| arg == "--no-wait");
        }
        ("git", "push") => {
            if let Some(remote) = flag_value(flags, "--remote")? {
                arguments.insert("remote".to_string(), json!(remote));
            }
            if let Some(branch) = flag_value(flags, "--branch")? {
                arguments.insert("branch".to_string(), json!(branch));
            }
            insert_true_flags(
                &mut arguments,
                flags,
                &[
                    ("--tags", "include_tags"),
                    ("--force-with-lease", "force_with_lease"),
                    ("--set-upstream", "set_upstream"),
                ],
            );
            no_wait = flags.iter().any(|arg| arg == "--no-wait");
        }
        ("git", "clean") => {
            insert_vcs_scope(&mut arguments, flags)?;
            if flags.iter().any(|arg| arg == "--include-ignored") {
                arguments.insert("include_ignored".to_string(), json!(true));
            }
            no_wait = flags.iter().any(|arg| arg == "--no-wait");
        }
        ("svn", "status") => insert_vcs_scope(&mut arguments, flags)?,
        ("svn", "diff") => {
            insert_vcs_scope(&mut arguments, flags)?;
            if let Some(revision) = flag_value(flags, "--revision")? {
                arguments.insert(
                    "compare".to_string(),
                    json!({"old": {"kind": "number", "value": parse_u64_flag("--revision", &revision)?},
                        "new": {"kind": "worktree"}}),
                );
            }
        }
        ("svn", "history") => {
            insert_vcs_scope(&mut arguments, flags)?;
            if let Some(limit) = flag_value(flags, "--limit")? {
                arguments.insert(
                    "limit".to_string(),
                    json!(parse_u64_flag("--limit", &limit)?),
                );
            }
        }
        ("svn", "add") => insert_required_svn_scope(&mut arguments, flags, command)?,
        ("svn", "revert") => insert_required_svn_scope(&mut arguments, flags, command)?,
        ("svn", "commit") => {
            insert_required_svn_scope(&mut arguments, flags, command)?;
            arguments.insert(
                "message".to_string(),
                json!(
                    flag_value(flags, "--message")?.ok_or_else(|| CoreError::invalid_args(
                        "svn commit requires --message TEXT"
                    ))?
                ),
            );
        }
        ("svn", "update") => {
            insert_vcs_scope(&mut arguments, flags)?;
            if let Some(revision) = flag_value(flags, "--revision")? {
                arguments.insert(
                    "revision".to_string(),
                    json!({"kind": "number", "value": parse_u64_flag("--revision", &revision)?}),
                );
            }
        }
        ("svn", "cleanup") => {}
        ("svn", "lock") => {
            insert_required_svn_scope(&mut arguments, flags, command)?;
            if let Some(comment) = flag_value(flags, "--comment")? {
                arguments.insert("comment".to_string(), json!(comment));
            }
        }
        ("svn", "unlock") => {
            insert_required_svn_scope(&mut arguments, flags, command)?;
            if flags.iter().any(|arg| arg == "--break-lock") {
                arguments.insert("break_lock".to_string(), json!(true));
            }
        }
        _ => {
            return Err(CoreError::invalid_args(format!(
                "unknown {family} command: {command}"
            )));
        }
    }

    let mut context = context;
    let mut api = CoreApi::new();
    if read_only {
        let result = api.invoke(&tool, Value::Object(arguments), context)?;
        return emit_result(result, true);
    }
    ensure_vcs_idempotency_key(&mut context);
    let (value, terminal_error) =
        run_vcs_to_terminal(&mut api, &tool, Value::Object(arguments), context, no_wait)?;
    emit_value(value, true)?;
    if let Some(error) = terminal_error {
        return Err(error);
    }
    Ok(())
}

fn ensure_vcs_idempotency_key(context: &mut ExecutionContext) {
    if context.idempotency_key.as_deref().is_none_or(str::is_empty) {
        context.idempotency_key = Some(format!(
            "kite-cli-vcs-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        ));
    }
}
fn insert_vcs_scope(arguments: &mut Map<String, Value>, flags: &[String]) -> Result<(), CoreError> {
    let paths = flag_values(flags, "--path")?;
    if !paths.is_empty() {
        arguments.insert(
            "scope".to_string(),
            json!({"kind": "paths", "paths": paths}),
        );
    }
    Ok(())
}

fn insert_required_svn_scope(
    arguments: &mut Map<String, Value>,
    flags: &[String],
    command: &str,
) -> Result<(), CoreError> {
    let paths = flag_values(flags, "--path")?;
    if paths.is_empty() {
        return Err(CoreError::invalid_args(format!(
            "svn {command} requires at least one --path PATH"
        )));
    }
    arguments.insert(
        "scope".to_string(),
        json!({"kind": "paths", "paths": paths}),
    );
    Ok(())
}

fn insert_true_flags(arguments: &mut Map<String, Value>, args: &[String], flags: &[(&str, &str)]) {
    for (flag, key) in flags {
        if args.iter().any(|arg| arg == flag) {
            arguments.insert((*key).to_string(), json!(true));
        }
    }
}

fn run_vcs_to_terminal(
    api: &mut CoreApi,
    tool: &str,
    arguments: Value,
    context: ExecutionContext,
    no_wait: bool,
) -> Result<(Value, Option<CoreError>), CoreError> {
    let started = api.invoke(tool, arguments, context.clone())?;
    let operation_id = started.data["operation"]["operation_id"]
        .as_str()
        .ok_or_else(|| CoreError::new("vcs_internal_error", "operation id is missing"))?
        .to_string();
    if no_wait {
        return Ok((started.data, None));
    }
    let mut value;
    loop {
        let status = api.invoke(
            "vcs_operation_status",
            json!({"operation_id": operation_id, "wait_ms": 30000, "include_events": true}),
            ExecutionContext {
                trace_id: context.trace_id.clone(),
                ..ExecutionContext::default()
            },
        )?;
        value = status.data;
        let state = value["operation"]["state"].as_str().unwrap_or("failed");
        if is_terminal_state(state) {
            let terminal_error = if state == "succeeded" {
                None
            } else {
                let error_value = value["operation"]["error"].clone();
                if error_value.is_null() {
                    Some(CoreError::new(
                        "vcs_operation_failed",
                        format!("VCS operation finished in state {state}"),
                    ))
                } else {
                    serde_json::from_value(error_value).ok().or_else(|| {
                        Some(CoreError::new(
                            "vcs_operation_failed",
                            format!("VCS operation finished in state {state}"),
                        ))
                    })
                }
            };
            return Ok((value, terminal_error));
        }
    }
}

fn run_vcs_operation_status(args: &[String], context: ExecutionContext) -> Result<(), CoreError> {
    let operation_id = args
        .first()
        .ok_or_else(|| CoreError::invalid_args("vcs status requires OPERATION_ID"))?;
    let wait_ms = flag_value(args, "--wait-ms")?
        .map(|value| parse_u64_flag("--wait-ms", &value))
        .transpose()?
        .unwrap_or(0);
    let result = CoreApi::new().invoke(
        "vcs_operation_status",
        json!({"operation_id": operation_id, "wait_ms": wait_ms, "include_events": true}),
        context,
    )?;
    emit_result(result, true)
}

fn run_vcs_operation_cancel(args: &[String], context: ExecutionContext) -> Result<(), CoreError> {
    let operation_id = args
        .first()
        .ok_or_else(|| CoreError::invalid_args("vcs cancel requires OPERATION_ID"))?;
    let wait_ms = flag_value(args, "--wait-ms")?
        .map(|value| parse_u64_flag("--wait-ms", &value))
        .transpose()?
        .unwrap_or(5000);
    let result = CoreApi::new().invoke(
        "vcs_operation_cancel",
        json!({"operation_id": operation_id, "wait_ms": wait_ms}),
        context,
    )?;
    emit_result(result, true)
}
fn archive_state(data: &Value) -> Option<&str> {
    data.get("operation")
        .and_then(|operation| operation.get("state"))
        .and_then(Value::as_str)
}

fn is_terminal_state(state: &str) -> bool {
    matches!(
        state,
        "succeeded" | "partial" | "failed" | "cancelled" | "timed_out"
    )
}

fn parse_u64_flag(flag: &str, value: &str) -> Result<u64, CoreError> {
    value
        .parse::<u64>()
        .map_err(|error| CoreError::invalid_args(format!("invalid {flag}: {error}")))
}

fn flag_values(args: &[String], flag: &str) -> Result<Vec<String>, CoreError> {
    let mut values = Vec::new();
    let mut index = 0;
    while index < args.len() {
        if args[index] == flag {
            index += 1;
            let value = args
                .get(index)
                .ok_or_else(|| CoreError::invalid_args(format!("{flag} requires a value")))?;
            values.push(value.clone());
        }
        index += 1;
    }
    Ok(values)
}

fn run_recording(args: &[String], context: ExecutionContext) -> Result<(), CoreError> {
    match args.first().map(String::as_str) {
        Some("gif") => run_recording_gif(&args[1..], context),
        None | Some("help") | Some("--help") | Some("-h") => {
            eprintln!(
                "usage: kite-cli recording gif --frames PATH --output PATH [--fps N] [--duration-ms N]\n\
                 \n  --frames PATH       JSON array or an object with frames, path, and timestampMs\n\
                 \n  --output PATH       GIF file or directory destination\n\
                 \n  --max-width N       default 1920\n\
                 \n  --max-height N      default 1080\n\
                 \n  --max-bytes N       default 52428800\n\
                 \n  --max-frames N      default derived from fps and duration"
            );
            Ok(())
        }
        Some(command) => Err(CoreError::invalid_args(format!(
            "unknown recording command: {command}"
        ))),
    }
}

fn run_recording_gif(args: &[String], context: ExecutionContext) -> Result<(), CoreError> {
    let frames_path = flag_value(args, "--frames")?
        .or(flag_value(args, "--frames-file")?)
        .ok_or_else(|| CoreError::invalid_args("recording gif requires --frames PATH"))?;
    let raw = fs::read_to_string(&frames_path)
        .map_err(|error| CoreError::new("io", format!("cannot read frames file: {error}")))?;
    let frames_value = serde_json::from_str::<Value>(&raw)
        .map_err(|error| CoreError::invalid_args(format!("invalid frames JSON: {error}")))?;
    let base = fs::canonicalize(&frames_path)
        .ok()
        .and_then(|path| path.parent().map(std::path::Path::to_path_buf))
        .or_else(|| std::env::current_dir().ok())
        .unwrap_or_default();
    let fixture_frames = normalize_fixture_frame_paths(frames_value, &base)?;
    let mut arguments = Map::new();
    arguments.insert("action".to_string(), json!("start"));
    arguments.insert("fixtureFrames".to_string(), fixture_frames);
    if let Some(output) = flag_value(args, "--output")? {
        arguments.insert("outputPath".to_string(), json!(output));
    }
    for (flag, key) in [
        ("--fps", "fps"),
        ("--duration-ms", "durationMs"),
        ("--max-width", "maxWidth"),
        ("--max-height", "maxHeight"),
        ("--max-bytes", "maxBytes"),
        ("--max-frames", "maxFrames"),
    ] {
        if let Some(value) = flag_value(args, flag)? {
            let parsed = value
                .parse::<u64>()
                .map_err(|error| CoreError::invalid_args(format!("invalid {flag}: {error}")))?;
            arguments.insert(key.to_string(), json!(parsed));
        }
    }
    if args.iter().any(|arg| arg == "--include-cursor") {
        arguments.insert("includeCursor".to_string(), json!(true));
    }
    let mut api = CoreApi::new();
    let result = api.invoke("recording.gif", Value::Object(arguments), context)?;
    let state = result
        .data
        .get("state")
        .and_then(Value::as_str)
        .unwrap_or("finished");
    if matches!(state, "finished" | "cancelled" | "failed") {
        return emit_result(result, true);
    }
    let operation_id = result
        .data
        .get("operationId")
        .and_then(Value::as_str)
        .ok_or_else(|| CoreError::new("serialization", "recording result has no operationId"))?
        .to_string();
    loop {
        std::thread::sleep(std::time::Duration::from_millis(100));
        let status = api.invoke(
            "recording.gif",
            json!({ "action": "status", "operationId": operation_id }),
            ExecutionContext::default(),
        )?;
        let state = status
            .data
            .get("state")
            .and_then(Value::as_str)
            .unwrap_or_default();
        if matches!(state, "finished" | "cancelled" | "failed") {
            return emit_result(status, true);
        }
    }
}

fn normalize_fixture_frame_paths(value: Value, base: &std::path::Path) -> Result<Value, CoreError> {
    let frames = match value {
        Value::Array(frames) => frames,
        Value::Object(mut object) => object
            .remove("frames")
            .and_then(|value| value.as_array().cloned())
            .ok_or_else(|| {
                CoreError::invalid_args("frames JSON object must contain frames array")
            })?,
        _ => {
            return Err(CoreError::invalid_args(
                "frames JSON must be an array or an object with frames",
            ));
        }
    };
    let mut normalized = Vec::with_capacity(frames.len());
    for mut frame in frames {
        let object = frame
            .as_object_mut()
            .ok_or_else(|| CoreError::invalid_args("each fixture frame must be a JSON object"))?;
        let path = object
            .get("path")
            .and_then(Value::as_str)
            .ok_or_else(|| CoreError::invalid_args("fixture frame requires path"))?;
        let path = std::path::Path::new(path);
        let absolute = if path.is_absolute() {
            path.to_path_buf()
        } else {
            base.join(path)
        };
        object.insert(
            "path".to_string(),
            json!(
                dunce::canonicalize(&absolute)
                    .unwrap_or(absolute)
                    .to_string_lossy()
            ),
        );
        normalized.push(frame);
    }
    Ok(Value::Array(normalized))
}

fn flag_value(args: &[String], flag: &str) -> Result<Option<String>, CoreError> {
    let Some(index) = args.iter().position(|arg| arg == flag) else {
        return Ok(None);
    };
    let value = args
        .get(index + 1)
        .ok_or_else(|| CoreError::invalid_args(format!("{flag} requires a value")))?;
    Ok(Some(value.clone()))
}

fn required_flag_arg<'a>(
    args: &'a [String],
    index: usize,
    flag: &str,
) -> Result<&'a str, CoreError> {
    args.get(index)
        .map(String::as_str)
        .ok_or_else(|| CoreError::invalid_args(format!("{flag} requires a value")))
}

fn emit_result(value: CoreResult, pretty: bool) -> Result<(), CoreError> {
    if pretty {
        serde_json::to_writer_pretty(io::stdout(), &value)
    } else {
        serde_json::to_writer(io::stdout(), &value)
    }
    .map_err(|error| CoreError::new("serialization", error.to_string()))?;
    writeln!(io::stdout()).map_err(|error| CoreError::new("io", error.to_string()))
}

fn emit_value(value: Value, pretty: bool) -> Result<(), CoreError> {
    if pretty {
        serde_json::to_writer_pretty(io::stdout(), &value)
    } else {
        serde_json::to_writer(io::stdout(), &value)
    }
    .map_err(|error| CoreError::new("serialization", error.to_string()))?;
    writeln!(io::stdout()).map_err(|error| CoreError::new("io", error.to_string()))
}

fn print_help() {
    eprintln!(
        "kite-cli - Kite Core API terminal adapter\n\n\
         Global options:\n\
           --trace-id ID\n\
           --actor ID\n\
           --idempotency-key KEY\n\
           --deadline-ms N\n\
           --read-only\n\
           --confirm\n\n\
         Usage:\n\
           kite-cli list-tools [--compact]\n\
           kite-cli call <tool> [--args JSON | --args-file PATH] [--json] [--compact]\n\
           kite-cli batch\n\
           kite-cli agent profiles\n\
           kite-cli agent test [--profile ID]\n\
           kite-cli agent run --prompt TEXT [--profile ID] [--cwd DIR] [--context PATH]... [--timeout-ms N]\n\
           kite-cli agent diagnostics\n\
           kite-cli files list [PATH]\n\
           kite-cli files stat PATH\n\
           kite-cli files read PATH [--max-bytes N] [--truncate]\n\
           kite-cli archive list SOURCE [options]\n\
           kite-cli archive create SOURCE... (--destination PATH | --auto-destination) --format zip|tar_gz [options]\n\
           kite-cli archive extract SOURCE (--here | --destination DIR) [options]\n\
           kite-cli archive status OPERATION_ID [options]\n\
           kite-cli archive cancel OPERATION_ID [options]\n\
           kite-cli preview inspect PATH [options]\n\
           kite-cli document save SOURCE --content-file PATH [options]\n\
           kite-cli git <status|diff|history|stage|unstage|commit|fetch|pull|push|clean> REPOSITORY [options]\n\
           kite-cli svn <status|diff|history|add|revert|commit|update|cleanup|lock|unlock> REPOSITORY [options]\n\
           kite-cli vcs status|cancel OPERATION_ID [--wait-ms N]\n\
           kite-cli state\n\n\
         Use '--prompt -' to read a prompt from stdin. Batch mode reads one JSON object per line\n\
         with shape {{\"tool\":\"...\",\"arguments\":{{...}},\"context\":{{...}}}}."
    );
}
