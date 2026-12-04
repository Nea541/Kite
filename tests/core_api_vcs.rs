use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

use kite_core::core_api::{CoreApi, CoreRequest, ExecutionContext};
use serde_json::{Value, json};

fn temporary_root(label: &str) -> PathBuf {
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let root = std::env::temp_dir().join(format!(
        "kite-core-vcs-{label}-{}-{nonce}",
        std::process::id()
    ));
    fs::create_dir_all(&root).expect("create temporary root");
    root
}

fn command(program: &str, cwd: &Path, args: &[&str]) -> String {
    let output = Command::new(program)
        .current_dir(cwd)
        .args(args)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("HOME", cwd)
        .env("GIT_TERMINAL_PROMPT", "0")
        .output()
        .unwrap_or_else(|error| panic!("run {program} {args:?}: {error}"));
    assert!(
        output.status.success(),
        "{program} {args:?} failed\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn git(repo: &Path, args: &[&str]) -> String {
    command("git", repo, args)
}

fn init_git_repo(label: &str) -> PathBuf {
    let root = temporary_root(label);
    git(&root, &["init", "-b", "main"]);
    git(&root, &["config", "user.name", "Kite Fixture"]);
    git(&root, &["config", "user.email", "fixture@example.com"]);
    git(&root, &["config", "core.autocrlf", "false"]);
    git(&root, &["config", "commit.gpgsign", "false"]);
    fs::write(root.join("hello.txt"), b"hello\n").expect("write hello");
    git(&root, &["add", "hello.txt"]);
    git(&root, &["commit", "-m", "initial"]);
    root
}

fn write_context(key: &str, confirmed: bool) -> ExecutionContext {
    ExecutionContext {
        trace_id: format!("vcs-test-{key}"),
        idempotency_key: Some(key.to_string()),
        confirmed,
        ..ExecutionContext::default()
    }
}

fn read_context() -> ExecutionContext {
    ExecutionContext {
        read_only: true,
        confirmed: true,
        ..ExecutionContext::default()
    }
}

fn operation_id(result: &kite_core::core_api::CoreResult) -> String {
    result.data["operation"]["operation_id"]
        .as_str()
        .expect("operation id")
        .to_string()
}

fn wait(api: &mut CoreApi, id: &str) -> Value {
    api.invoke(
        "vcs_operation_status",
        json!({"schema_version": 1, "operation_id": id, "wait_ms": 30_000, "include_events": true}),
        ExecutionContext {
            trace_id: "vcs-test-wait".to_string(),
            ..ExecutionContext::default()
        },
    )
    .expect("operation status")
    .data
}

fn wait_terminal(api: &mut CoreApi, id: &str) -> Value {
    let snapshot = wait(api, id);
    assert!(
        matches!(
            snapshot["operation"]["state"].as_str(),
            Some("succeeded" | "partial" | "failed" | "cancelled" | "timed_out")
        ),
        "{snapshot}"
    );
    snapshot
}

#[test]
fn git_status_diff_history_stage_unstage_and_commit_are_deterministic() {
    let repo = init_git_repo("git-core");
    fs::write(repo.join("hello.txt"), b"hello\nworld\n").expect("modify tracked file");
    fs::write(repo.join("new.txt"), b"new\n").expect("write untracked file");
    fs::write(repo.join("ignored.log"), b"ignored\n").expect("write ignored file");
    fs::write(repo.join(".gitignore"), b"*.log\n").expect("write gitignore");

    let mut api = CoreApi::new();
    let status = api
        .invoke(
            "git_status",
            json!({"repository": repo, "include_ignored": true}),
            read_context(),
        )
        .expect("git status")
        .data;
    assert_eq!(status["repository"]["head"]["kind"], "branch");
    assert_eq!(status["changes"]["unstaged"][0]["path"], "hello.txt");
    assert!(
        status["changes"]["untracked"]
            .as_array()
            .unwrap()
            .iter()
            .any(|entry| entry["path"] == "new.txt")
    );
    assert!(
        status["changes"]["ignored"]
            .as_array()
            .unwrap()
            .iter()
            .any(|entry| entry["path"] == "ignored.log")
    );

    let diff = api
        .invoke(
            "git_diff",
            json!({"repository": repo, "scope": {"kind": "paths", "paths": ["hello.txt"]}}),
            read_context(),
        )
        .expect("git diff")
        .data;
    assert_eq!(diff["files"][0]["path"], "hello.txt");
    assert!(diff["files"][0]["selection_token"].as_str().is_some());
    assert!(diff["totals"]["added_lines"].as_u64().unwrap_or(0) >= 1);
    let diff_lines = diff["files"][0]["hunks"][0]["lines"]
        .as_array()
        .expect("diff lines");
    assert!(
        diff_lines
            .iter()
            .any(|line| { line["kind"] == "added" && line["new_line"].as_u64().is_some() })
    );

    let staged = api
        .invoke(
            "git_stage",
            json!({"repository": repo, "targets": [{"path": "hello.txt", "selection": {"kind": "all"}}]}),
            write_context("git-stage", true),
        )
        .expect("git stage");
    let staged_snapshot = wait_terminal(&mut api, &operation_id(&staged));
    assert_eq!(
        staged_snapshot["operation"]["state"], "succeeded",
        "{staged_snapshot}"
    );
    assert_eq!(
        staged_snapshot["operation"]["result"]["applied_targets"][0],
        "hello.txt"
    );

    let committed = api
        .invoke(
            "git_commit",
            json!({"repository": repo, "message": "fixture update"}),
            write_context("git-commit", false),
        )
        .expect("git commit");
    let commit_snapshot = wait_terminal(&mut api, &operation_id(&committed));
    assert_eq!(
        commit_snapshot["operation"]["state"], "succeeded",
        "{commit_snapshot}"
    );
    assert!(
        commit_snapshot["operation"]["result"]["hash"]
            .as_str()
            .is_some()
    );

    let history = api
        .invoke(
            "git_history",
            json!({"repository": repo, "limit": 10, "include_graph": true}),
            read_context(),
        )
        .expect("git history")
        .data;
    assert_eq!(history["commits"][0]["subject"], "fixture update");
    assert!(history["loaded_count"].as_u64().unwrap_or(0) >= 2);

    let unstage = api
        .invoke(
            "git_unstage",
            json!({"repository": repo, "targets": [{"path": "hello.txt", "selection": {"kind": "all"}}]}),
            write_context("git-unstage", true),
        )
        .expect("git unstage");
    let unstage_snapshot = wait_terminal(&mut api, &operation_id(&unstage));
    assert_eq!(
        unstage_snapshot["operation"]["state"], "succeeded",
        "{unstage_snapshot}"
    );

    fs::remove_dir_all(repo).expect("cleanup");
}

#[test]
fn confirmation_idempotency_and_partial_selection_fail_closed() {
    let repo = init_git_repo("git-guards");
    fs::write(repo.join("hello.txt"), b"changed\n").expect("modify file");
    let mut api = CoreApi::new();

    let unconfirmed = api
        .invoke(
            "git_clean",
            json!({"repository": repo, "scope": {"kind": "paths", "paths": ["hello.txt"]}}),
            write_context("clean-unconfirmed", false),
        )
        .expect_err("clean must require confirmation");
    assert_eq!(unconfirmed.code, "confirmation_required");
    assert_eq!(
        fs::read_to_string(repo.join("hello.txt")).unwrap(),
        "changed\n"
    );

    let arguments = json!({
        "repository": repo,
        "targets": [{"path": "hello.txt", "selection": {"kind": "hunks", "selection_token": "gdiff_demo", "hunks": [0]}}]
    });
    let partial = api
        .invoke(
            "git_stage",
            arguments.clone(),
            write_context("partial-stage", true),
        )
        .expect("start partial stage");
    let snapshot = wait_terminal(&mut api, &operation_id(&partial));
    assert_eq!(snapshot["operation"]["state"], "failed", "{snapshot}");
    assert_eq!(
        snapshot["operation"]["error"]["code"],
        "git_partial_selection_unsupported"
    );

    let first = api
        .invoke(
            "git_stage",
            json!({"repository": repo, "targets": [{"path": "hello.txt", "selection": {"kind": "all"}}]}),
            write_context("idempotent-stage", true),
        )
        .expect("stage once");
    let first_id = operation_id(&first);
    let replay = api
        .invoke(
            "git_stage",
            json!({"repository": repo, "targets": [{"path": "hello.txt", "selection": {"kind": "all"}}]}),
            write_context("idempotent-stage", true),
        )
        .expect("idempotent replay");
    assert!(replay.idempotent_replay);
    assert_eq!(operation_id(&replay), first_id);
    let _ = wait_terminal(&mut api, &first_id);

    let conflict = api
        .invoke(
            "git_stage",
            json!({"repository": repo, "targets": [{"path": "other.txt", "selection": {"kind": "all"}}]}),
            write_context("idempotent-stage", true),
        )
        .expect_err("different request with same key");
    assert_eq!(conflict.code, "idempotency_conflict");

    fs::remove_dir_all(repo).expect("cleanup");
}

#[test]
fn git_clean_is_scoped_and_requires_confirmation() {
    let repo = init_git_repo("git-clean");
    fs::create_dir_all(repo.join("scratch")).expect("scratch dir");
    fs::write(repo.join("scratch").join("tmp.txt"), b"delete\n").expect("write scratch file");
    fs::write(repo.join("keep.txt"), b"keep\n").expect("write keep file");
    let mut api = CoreApi::new();

    let clean = api
        .invoke(
            "git_clean",
            json!({"repository": repo, "scope": {"kind": "directory", "path": "scratch"}}),
            write_context("clean-confirmed", true),
        )
        .expect("clean scratch");
    let snapshot = wait_terminal(&mut api, &operation_id(&clean));
    assert_eq!(snapshot["operation"]["state"], "succeeded", "{snapshot}");
    assert!(!repo.join("scratch").join("tmp.txt").exists());
    assert!(repo.join("keep.txt").exists());
    assert_eq!(snapshot["operation"]["result"]["included_ignored"], false);

    fs::remove_dir_all(repo).expect("cleanup");
}

#[test]
fn git_fetch_push_and_pull_use_a_local_bare_remote() {
    let root = temporary_root("git-remote");
    let remote = root.join("remote.git");
    command("git", &root, &["init", "--bare", remote.to_str().unwrap()]);
    let repo = root.join("work");
    fs::create_dir(&repo).expect("create worktree");
    git(&repo, &["init", "-b", "main"]);
    git(&repo, &["config", "user.name", "Kite Fixture"]);
    git(&repo, &["config", "user.email", "fixture@example.com"]);
    fs::write(repo.join("remote.txt"), b"one\n").expect("write file");
    git(&repo, &["add", "remote.txt"]);
    git(&repo, &["commit", "-m", "remote fixture"]);
    git(
        &repo,
        &["remote", "add", "origin", remote.to_str().unwrap()],
    );

    let mut api = CoreApi::new();
    let push = api
        .invoke(
            "git_push",
            json!({"repository": repo, "remote": "origin", "branch": "main", "set_upstream": true}),
            write_context("remote-push", true),
        )
        .expect("push fixture");
    let push_snapshot = wait_terminal(&mut api, &operation_id(&push));
    assert_eq!(
        push_snapshot["operation"]["state"], "succeeded",
        "{push_snapshot}"
    );

    let fetch = api
        .invoke(
            "git_fetch",
            json!({"repository": repo, "remote": "origin", "prune": true}),
            write_context("remote-fetch", true),
        )
        .expect("fetch fixture");
    let fetch_snapshot = wait_terminal(&mut api, &operation_id(&fetch));
    assert_eq!(
        fetch_snapshot["operation"]["state"], "succeeded",
        "{fetch_snapshot}"
    );
    assert!(
        fetch_snapshot["operation"]["result"]["remotes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|value| value == "origin")
    );

    let pull = api
        .invoke(
            "git_pull",
            json!({"repository": repo, "strategy": "fast_forward_only", "auto_stash": true, "remote": "origin", "branch": "main"}),
            write_context("remote-pull", true),
        )
        .expect("pull fixture");
    let pull_snapshot = wait_terminal(&mut api, &operation_id(&pull));
    assert_eq!(
        pull_snapshot["operation"]["state"], "succeeded",
        "{pull_snapshot}"
    );

    fs::remove_dir_all(root).expect("cleanup");
}

#[test]
fn svn_status_diff_history_add_commit_update_cleanup_lock_and_unlock() {
    let root = temporary_root("svn-core");
    let repository = root.join("repo");
    command("svnadmin", &root, &["create", repository.to_str().unwrap()]);
    let repo_url = url::Url::from_directory_path(&repository).expect("repository file URL");
    let trunk_url = repo_url.join("trunk").expect("trunk URL");
    command(
        "svn",
        &root,
        &[
            "mkdir",
            trunk_url.as_str(),
            "-m",
            "create trunk",
            "--non-interactive",
        ],
    );
    let wc = root.join("wc");
    command(
        "svn",
        &root,
        &[
            "checkout",
            trunk_url.as_str(),
            wc.to_str().unwrap(),
            "--non-interactive",
        ],
    );
    fs::write(wc.join("main.txt"), b"one\n").expect("write svn file");
    command("svn", &wc, &["add", "main.txt", "--non-interactive"]);

    let mut api = CoreApi::new();
    let status = api
        .invoke(
            "svn_status",
            json!({"repository": wc, "scope": {"kind": "paths", "paths": ["main.txt"]}}),
            read_context(),
        )
        .expect("svn status")
        .data;
    assert_eq!(status["changes"][0]["item_status"], "added");
    assert_eq!(status["working_copy"]["url"], trunk_url.as_str());

    let commit = api
        .invoke(
            "svn_commit",
            json!({"repository": wc, "scope": {"kind": "paths", "paths": ["main.txt"]},
                "message": "initial svn fixture"}),
            write_context("svn-commit", true),
        )
        .expect("svn commit");
    let commit_snapshot = wait_terminal(&mut api, &operation_id(&commit));
    assert_eq!(
        commit_snapshot["operation"]["state"], "succeeded",
        "{commit_snapshot}"
    );
    assert!(
        commit_snapshot["operation"]["result"]["revision"]
            .as_u64()
            .unwrap_or(0)
            >= 2
    );

    let history = api
        .invoke(
            "svn_history",
            json!({"repository": wc, "limit": 10, "include_changed_paths": true}),
            read_context(),
        )
        .expect("svn history")
        .data;
    assert!(
        history["revisions"]
            .as_array()
            .unwrap()
            .iter()
            .any(|entry| entry["message"] == "initial svn fixture")
    );

    fs::write(wc.join("main.txt"), b"one\ntwo\n").expect("modify svn file");
    let diff = api
        .invoke(
            "svn_diff",
            json!({"repository": wc, "scope": {"kind": "paths", "paths": ["main.txt"]}}),
            read_context(),
        )
        .expect("svn diff")
        .data;
    assert_eq!(diff["files"][0]["path"], "main.txt");

    let lock = api
        .invoke(
            "svn_lock",
            json!({"repository": wc, "scope": {"kind": "paths", "paths": ["main.txt"]}, "comment": "fixture"}),
            write_context("svn-lock", true),
        )
        .expect("svn lock");
    let lock_snapshot = wait_terminal(&mut api, &operation_id(&lock));
    assert_eq!(
        lock_snapshot["operation"]["state"], "succeeded",
        "{lock_snapshot}"
    );

    let unlock = api
        .invoke(
            "svn_unlock",
            json!({"repository": wc, "scope": {"kind": "paths", "paths": ["main.txt"]}}),
            write_context("svn-unlock", true),
        )
        .expect("svn unlock");
    let unlock_snapshot = wait_terminal(&mut api, &operation_id(&unlock));
    assert_eq!(
        unlock_snapshot["operation"]["state"], "succeeded",
        "{unlock_snapshot}"
    );

    let cleanup = api
        .invoke(
            "svn_cleanup",
            json!({"repository": wc}),
            write_context("svn-cleanup", true),
        )
        .expect("svn cleanup");
    let cleanup_snapshot = wait_terminal(&mut api, &operation_id(&cleanup));
    assert_eq!(
        cleanup_snapshot["operation"]["state"], "succeeded",
        "{cleanup_snapshot}"
    );

    let wc2 = root.join("wc2");
    command(
        "svn",
        &root,
        &[
            "checkout",
            trunk_url.as_str(),
            wc2.to_str().unwrap(),
            "--non-interactive",
        ],
    );
    fs::write(wc2.join("main.txt"), b"one\ntwo\nthree\n").expect("modify second svn wc");
    let commit2 = api
        .invoke(
            "svn_commit",
            json!({"repository": wc2, "scope": {"kind": "paths", "paths": ["main.txt"]},
                "message": "second svn fixture"}),
            write_context("svn-commit-2", true),
        )
        .expect("svn commit 2");
    let commit2_snapshot = wait_terminal(&mut api, &operation_id(&commit2));
    assert_eq!(
        commit2_snapshot["operation"]["state"], "succeeded",
        "{commit2_snapshot}"
    );

    let update = api
        .invoke(
            "svn_update",
            json!({"repository": wc, "scope": {"kind": "repository"}, "ignore_externals": true,
                "conflict_policy": "postpone"}),
            write_context("svn-update", true),
        )
        .expect("svn update");
    let update_snapshot = wait_terminal(&mut api, &operation_id(&update));
    assert_eq!(
        update_snapshot["operation"]["state"], "succeeded",
        "{update_snapshot}"
    );

    fs::remove_dir_all(root).expect("cleanup");
}

#[test]
fn git_advanced_windows_capabilities_cover_branches_history_stash_and_rebase() {
    let repo = init_git_repo("git-advanced");
    fs::write(repo.join("hello.txt"), b"hello\nsecond\n").expect("second change");
    git(&repo, &["add", "hello.txt"]);
    git(&repo, &["commit", "-m", "second"]);
    let mut api = CoreApi::new();

    let snapshot = api
        .invoke(
            "git_branch_snapshot",
            json!({"repository": repo}),
            read_context(),
        )
        .expect("branch snapshot")
        .data;
    assert_eq!(snapshot["head_branch"], "main");
    assert!(
        snapshot["local_branches"]
            .as_array()
            .unwrap()
            .iter()
            .any(|branch| branch["name"] == "main")
    );

    let state = api
        .invoke(
            "git_commit_state",
            json!({"repository": repo}),
            read_context(),
        )
        .expect("commit state")
        .data;
    assert_eq!(state["branch"], "main");
    assert!(state["identity_configured"].as_bool().unwrap());

    let history = api
        .invoke(
            "git_log",
            json!({"repository": repo, "scope": {"kind": "repository"}, "limit": 10}),
            read_context(),
        )
        .expect("git log")
        .data;
    let first_hash = history["commits"][0]["hash"]
        .as_str()
        .expect("history hash")
        .to_string();
    assert_eq!(history["commits"][0]["subject"], "second");

    let details = api
        .invoke(
            "git_commit_details",
            json!({"repository": repo, "scope": {"kind": "repository"}, "commit": first_hash}),
            read_context(),
        )
        .expect("commit details")
        .data;
    assert_eq!(details["commit"]["subject"], "second");
    let tree = api
        .invoke(
            "git_commit_tree",
            json!({"repository": repo, "scope": {"kind": "repository"}, "commit": details["commit"]["hash"]}),
            read_context(),
        )
        .expect("commit tree")
        .data;
    assert!(
        tree.as_array()
            .unwrap()
            .iter()
            .any(|entry| entry["path"] == "hello.txt")
    );

    fs::write(repo.join("hello.txt"), b"hello\nsecond\nworktree\n").expect("worktree change");
    let diff = api
        .invoke(
            "git_diff_document",
            json!({
                "repository": repo,
                "path": "hello.txt",
                "old": {"revision": "HEAD"},
                "new": "working_tree"
            }),
            read_context(),
        )
        .expect("diff document")
        .data;
    assert_eq!(diff["relative_path"], "hello.txt");
    assert!(!diff["rows"].as_array().unwrap().is_empty());

    let stash = api
        .invoke(
            "git_stash_save",
            json!({"repository": repo, "message": "advanced fixture", "include_untracked": true}),
            write_context("git-advanced-stash", true),
        )
        .expect("stash save");
    let stash_snapshot = wait_terminal(&mut api, &operation_id(&stash));
    assert_eq!(
        stash_snapshot["operation"]["state"], "succeeded",
        "{stash_snapshot}"
    );

    let stashes = api
        .invoke(
            "git_stash_list",
            json!({"repository": repo}),
            read_context(),
        )
        .expect("stash list")
        .data;
    assert_eq!(stashes[0]["message"], "On main: advanced fixture");
    let stash_diff = api
        .invoke(
            "git_stash_diff",
            json!({"repository": repo, "index": 0}),
            read_context(),
        )
        .expect("stash diff")
        .data;
    assert!(stash_diff.as_array().is_some_and(|lines| !lines.is_empty()));

    let unconfirmed_drop = api
        .invoke(
            "git_stash_drop",
            json!({"repository": repo, "index": 0}),
            write_context("git-advanced-drop-unconfirmed", false),
        )
        .expect_err("stash drop requires confirmation");
    assert_eq!(unconfirmed_drop.code, "confirmation_required");

    let pop = api
        .invoke(
            "git_stash_pop",
            json!({"repository": repo, "index": 0}),
            write_context("git-advanced-pop", true),
        )
        .expect("stash pop");
    let pop_snapshot = wait_terminal(&mut api, &operation_id(&pop));
    assert_eq!(
        pop_snapshot["operation"]["state"], "succeeded",
        "{pop_snapshot}"
    );

    git(&repo, &["checkout", "--", "hello.txt"]);
    let created = api
        .invoke(
            "git_branch_create",
            json!({"repository": repo, "name": "feature", "start_point": "HEAD"}),
            write_context("git-advanced-branch-create", true),
        )
        .expect("branch create");
    assert_eq!(
        wait_terminal(&mut api, &operation_id(&created))["operation"]["state"],
        "succeeded"
    );
    let checkout = api
        .invoke(
            "git_checkout",
            json!({"repository": repo, "target": "feature", "kind": "local_branch"}),
            write_context("git-advanced-checkout", true),
        )
        .expect("checkout feature");
    assert_eq!(
        wait_terminal(&mut api, &operation_id(&checkout))["operation"]["state"],
        "succeeded"
    );

    let plan = api
        .invoke(
            "git_rebase_plan",
            json!({"repository": repo}),
            read_context(),
        )
        .expect("rebase plan")
        .data;
    let todo = plan["commits"]
        .as_array()
        .expect("plan commits")
        .iter()
        .map(|commit| json!({"commit": commit["hash"], "action": "Pick", "message": null}))
        .collect::<Vec<_>>();
    let spec = json!({
        "upstream": plan["upstream"],
        "onto": plan["onto"],
        "options": {
            "update_refs": false,
            "autosquash": false,
            "preserve_merges": false,
            "allow_rewrite_pushed": false
        },
        "todo": todo
    });
    let unconfirmed_rebase = api
        .invoke(
            "git_rebase_start",
            json!({"repository": repo, "spec": spec}),
            write_context("git-advanced-rebase-unconfirmed", false),
        )
        .expect_err("rebase start requires confirmation");
    assert_eq!(unconfirmed_rebase.code, "confirmation_required");

    let rebase = api
        .invoke(
            "git_rebase_start",
            json!({"repository": repo, "spec": spec}),
            write_context("git-advanced-rebase", true),
        )
        .expect("rebase start");
    let rebase_snapshot = wait_terminal(&mut api, &operation_id(&rebase));
    assert_eq!(
        rebase_snapshot["operation"]["state"], "succeeded",
        "{rebase_snapshot}"
    );
    assert!(rebase_snapshot["events"].as_array().is_some_and(|events| {
        events
            .iter()
            .any(|event| event["type"] == "progress" || event["type"] == "phase_changed")
    }));

    let cancel_after_finish = api
        .invoke(
            "vcs_operation_cancel",
            json!({
                "operation_id": operation_id(&rebase),
                "reason": "fixture terminal cancellation",
                "wait_ms": 1000
            }),
            write_context("git-advanced-cancel-terminal", false),
        )
        .expect("cancel terminal operation")
        .data;
    assert_eq!(cancel_after_finish["already_terminal"], true);
    assert_eq!(cancel_after_finish["cancel_result"], "already_terminal");

    fs::remove_dir_all(repo).expect("cleanup");
}

#[test]
fn vcs_menu_actions_are_bound_to_the_snapshot_revision() {
    let repo = init_git_repo("vcs-menu-revision");
    let mut api = CoreApi::new();
    let path = repo.to_string_lossy().into_owned();
    let snapshot = api
        .invoke(
            "vcs_menu_snapshot",
            json!({
                "schema_version": 1,
                "target_paths": [path],
                "working_directory": repo
            }),
            read_context(),
        )
        .expect("VCS menu snapshot")
        .data;
    assert_eq!(snapshot["schema_version"], 1);
    assert_eq!(snapshot["repositories"][0]["tool"], "git");
    let revision = snapshot["repositories"][0]["state_revision"]
        .as_str()
        .expect("repository revision")
        .to_string();

    let revalidated = api
        .invoke(
            "vcs_menu_revalidate",
            json!({
                "schema_version": 1,
                "path": repo,
                "tool": "git",
                "expected_state_revision": revision
            }),
            read_context(),
        )
        .expect("fresh VCS menu revision")
        .data;
    assert_eq!(revalidated["valid"], true);
    assert_eq!(revalidated["state_revision"], revision);

    let unconfirmed_control = api
        .invoke(
            "vcs_menu_control",
            json!({
                "schema_version": 1,
                "path": repo,
                "tool": "git",
                "control": "abort",
                "expected_state_revision": revision
            }),
            write_context("vcs-menu-control-unconfirmed", false),
        )
        .expect_err("VCS menu control requires confirmation");
    assert_eq!(unconfirmed_control.code, "confirmation_required");

    fs::write(repo.join("hello.txt"), b"changed after snapshot\n").expect("mutate worktree");
    let stale = api
        .invoke(
            "vcs_menu_revalidate",
            json!({
                "schema_version": 1,
                "path": repo,
                "tool": "git",
                "expected_state_revision": revision
            }),
            read_context(),
        )
        .expect_err("stale revision must fail closed");
    assert_eq!(stale.code, "vcs_state_stale");
    let stale_details = stale.details.as_deref().expect("stale revision details");
    assert_ne!(
        stale_details["actual_state_revision"],
        stale_details["expected_state_revision"]
    );

    let stale_control = api
        .invoke(
            "vcs_menu_control",
            json!({
                "schema_version": 1,
                "path": repo,
                "tool": "git",
                "control": "abort",
                "expected_state_revision": revision
            }),
            write_context("vcs-menu-control-stale", true),
        )
        .expect_err("stale control must not dispatch a mutation");
    assert_eq!(stale_control.code, "vcs_state_stale");

    fs::remove_dir_all(repo).expect("cleanup");
}

#[test]
fn typed_core_request_serializes_vcs_capability_ids() {
    let request = CoreRequest::GitStatus {
        schema_version: Some(1),
        repository: ".".to_string(),
        scope: None,
        include_ignored: Some(false),
        include_untracked: Some(true),
        include_gitlinks: Some(true),
    };
    let (tool, arguments) = request.into_parts();
    assert_eq!(tool, "git_status");
    assert_eq!(arguments["repository"], ".");

    let request = CoreRequest::VcsMenuSnapshot {
        schema_version: Some(1),
        target_paths: vec![".".to_string()],
        working_directory: ".".to_string(),
    };
    let (tool, arguments) = request.into_parts();
    assert_eq!(tool, "vcs_menu_snapshot");
    assert_eq!(arguments["target_paths"][0], ".");

    let request = CoreRequest::VcsMenuRevalidate {
        schema_version: Some(1),
        path: ".".to_string(),
        tool: "git".to_string(),
        expected_state_revision: "revision".to_string(),
    };
    let (tool, arguments) = request.into_parts();
    assert_eq!(tool, "vcs_menu_revalidate");
    assert_eq!(arguments["expected_state_revision"], "revision");

    let request = CoreRequest::VcsMenuControl {
        schema_version: Some(1),
        path: ".".to_string(),
        tool: "git".to_string(),
        control: "abort".to_string(),
        expected_state_revision: "revision".to_string(),
    };
    let (tool, arguments) = request.into_parts();
    assert_eq!(tool, "vcs_menu_control");
    assert_eq!(arguments["control"], "abort");

    let request = CoreRequest::VcsOperationCancel {
        schema_version: Some(1),
        operation_id: "vcop_demo".to_string(),
        reason: Some("test".to_string()),
        wait_ms: Some(100),
    };
    let value = serde_json::to_value(request).expect("serialize CoreRequest");
    assert_eq!(value["tool"], "vcs_operation_cancel");
    assert_eq!(value["arguments"]["operation_id"], "vcop_demo");

    let mut api = CoreApi::new();
    let error = api
        .invoke(
            "vcs_operation_cancel",
            json!({"schema_version": 1, "operation_id": "missing"}),
            write_context("vcs-cancel-missing", false),
        )
        .expect_err("missing operation must be reported after schema validation");
    assert_eq!(error.code, "vcs_operation_not_found");
}
