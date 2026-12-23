# Kite Core API 与多端外壳

- 状态：全局架构约束已采纳
- 决策：[Issue #259](https://github.com/wyz541/Kite/issues/259)
- 来源：[Discussion #258](https://github.com/wyz541/Kite/discussions/258)
- 完整规范：[能力契约与 CLI 验收](capability-contract.md)

## 结论

Kite 的业务规则、状态机和副作用必须收敛到 UI 无关的 Core API。GUI、CLI 和 MCP 只负责输入适配、调用编排、输出渲染和协议错误映射。

这是适用于所有已有和未来业务能力的全局约束，不是 Agent 专属方案。每项能力先定义契约，再同时接入 CLI、MCP 和 UI。UI 可用不等于能力完成；能力必须能由 `kite-cli` 在无 UI 环境执行并通过可重复回归测试。

```text
业务核心
  Agent / Files / Search / Git / Settings / ...
              │
              ▼
Core API
  ExecutionContext / typed errors / idempotency / state changes
              │
     ┌────────┼────────┐
     ▼        ▼        ▼
  UI shell  kite-cli  kite-mcp
  GPUI/Swift CLI      JSON-RPC
```

任何核心状态变更都必须经过 Core API。UI、CLI 和 MCP 不得绕过分发层直接推进 Agent session、写业务文件或维护第二套状态机。

## 分层

### 1. 业务核心

现有领域模块是业务核心：Agent runtime、profile store、session restore、文件读取、搜索、Git、设置等。

职责：

- 执行具体业务规则、状态机、持久化和外部依赖调用。
- 不包含 CLI 参数解析、MCP 消息、GPUI/SwiftUI 视图状态。
- 出错时返回可分类的领域错误，不渲染终端或界面文案。

### 2. Core API

入口：`CoreApi::invoke(tool, arguments, ExecutionContext)`。

职责：

- 校验工具是否存在、执行上下文是否允许调用。
- 在只读模式下拒绝一切状态变更工具。
- 对标记为 destructive 的工具要求显式确认。
- 合并任务 deadline，限制长耗时调用。
- 识别 idempotency key，重复请求返回原结果而不重复副作用。
- 调用业务核心，生成统一 `CoreResult`。
- 将领域错误映射为 `CoreErrorKind`、稳定错误码、恢复建议和可重试标记。

兼容入口 `CoreApi::execute()` 仅用于受信任的进程内调用，会自动设置 `confirmed=true`。

UI 和同进程客户端优先使用强类型入口：

```rust
let result = core_api.invoke_request(
    CoreRequest::AgentSessionPrompt {
        session_id,
        prompt,
        context_paths: None,
        wait_ready_ms: None,
    },
    context,
)?;
```

### 3. CLI shell（强制契约面）

入口：`kite-cli`。

CLI 是能力契约的可执行验收面，不是 UI 的替代品，也不是第二套业务实现。

职责：

- 解析子命令、长/短选项、位置参数和全局选项。
- 读取环境变量、配置文件与当前目录。
- 合并配置优先级并构造 `ExecutionContext`。
- 调用 Core API；不直接调用 AgentRuntime 或修改业务状态。
- 正常结果写 stdout，错误和诊断写 stderr。
- 将错误类型映射为稳定退出码：

| 错误类型 | 退出码 |
|---|---:|
| 成功 | 0 |
| Internal | 1 |
| InvalidInput | 2 |
| Unauthorized / Forbidden | 3 |
| NotFound | 4 |
| Conflict / PreconditionFailed | 5 |
| External | 6 |
| Timeout | 7 |
| Cancelled | 130 |

`kite-cli batch` 在同一进程中保持 Core API 与 Agent session 状态，适合非交互脚本。CLI 不跨进程保存隐式 session。

### 4. MCP shell

入口：`kite-mcp`。

职责：

- 暴露 Tools、Resources、Prompts。
- 将 MCP 参数与 `_meta` 转换为 `ExecutionContext`。
- Tools：可执行动作与查询能力。
- Resources：只读的 profile、诊断和 app state 快照。
- Prompts：标准化多步 Agent 调试与验收入口。
- 返回 `content` 和 `structuredContent`；工具业务错误使用 `isError: true`。
- 对超大文本裁剪或分页，不倾倒原始长堆栈。
- `--read-only` 是服务级强制模式，客户端不能通过 `_meta` 关闭。

当前 Resources：

- `kite://agent/profiles`
- `kite://agent/diagnostics`
- `kite://app/state`

当前 Prompts：

- `agent_debug`
- `agent_acceptance`

### 5. UI shell

Windows GPUI、macOS SwiftUI 和未来 Web/移动端是同一 Core API 能力的原生调用方。

UI shell 只负责：

- 点击、键盘、表单、拖拽和焦点。
- 主题、布局、动画和无障碍。
- 加载态、空状态、错误提示和确认弹窗。
- 将用户操作转换为 Core API 请求，并展示 CoreResult。

长任务同样必须通过 Core API 暴露，并支持无 UI 的 CLI 验收与恢复。例如 `capture.long` 的 manifest、帧、取消标记、重叠检测、拼接和失败保留均由 Core 持有，UI 只显示进度和发送停止/重试操作。

UI 不得：

- 复制 Core API 的业务校验或状态机。
- 将长期业务状态只保存在组件内存。
- 通过直接写 store/runtime 绕过 Core API。
- 在渲染层硬编码领域规则分支。

当前 Windows Agent 面板已通过 `CoreClient` 与 `CoreRequest` 调用 Core API，组件只保留展示状态和交互状态；不再直接持有 `AgentRuntime`。下一阶段按同样方式迁移文件、Git、搜索和设置页面：

```rust
let result = core_client.invoke_request(request)?;
```

macOS 通过 `KiteCore.invokeCapability(tool, argumentsJson, context...)` 提交协议形状请求，并由 Swift `KiteCapabilityClient` 投影展示 DTO。该入口保留同一个 `CoreClient`，因此 operation registry、搜索 request、revision 与幂等缓存不会因每个窗口或每次点击而重建。后续只能扩展这一能力边界，不再把业务状态机复制进 SwiftUI。

上述规则适用于所有业务能力。纯布局、动画、材质、焦点和输入法等 UI-only 能力可以保留在 shell 中，但不得拥有独立业务规则、持久状态或文件副作用。

## 执行上下文

```rust
pub struct ExecutionContext {
    pub actor: Option<String>,
    pub trace_id: String,
    pub deadline_unix_ms: Option<u64>,
    pub idempotency_key: Option<String>,
    pub read_only: bool,
    pub confirmed: bool,
}
```

- `actor`：调用方身份，供权限判断和审计使用。
- `trace_id`：每个请求必须带全链路追踪标识。
- `deadline_unix_ms`：Core API 将剩余时间传给 Agent wait/prompt。
- `idempotency_key`：同一 key 只能对应一个工具；重复调用返回原结果。
- `read_only`：服务级或请求级只读模式。
- `confirmed`：高危操作的显式确认。

环境变量默认值：

- `KITE_ACTOR`
- `KITE_TRACE_ID`
- `KITE_READ_ONLY`
- `KITE_CONFIRM`

命令行优先于环境变量，环境变量优先于内置默认值。

## 结果契约

```rust
pub struct CoreResult {
    pub trace_id: String,
    pub data: Value,
    pub state: Option<Value>,
    pub changed: bool,
    pub idempotent_replay: bool,
    pub recovery_point: Option<String>,
}
```

- `data`：领域结果，不包含 UI 文案。
- `state`：最新业务状态（如 Agent runtime snapshot）。
- `changed`：本次成功调用是否改变了业务或可观察状态。它由能力分发结果显式返回，不从 `readOnlyHint` 推断；只读查询为 `false`，幂等 replay 也为 `false`。
- `idempotent_replay`：是否来自幂等缓存。Replay 返回首次调用缓存的 `data`、`state`、`trace_id` 和恢复点，但不会再次执行副作用，因此不得再次声称 `changed=true`。
- `recovery_point`：部分生效或长任务可恢复的位置，例如 Agent session id。

`readOnlyHint` / `destructiveHint` / `idempotentHint` 是权限与调用策略元数据，不替代实际执行结果。`CoreApi` 在 dispatch 内为每个能力生成显式 `DispatchOutcome { data, changed }`；例如 `agent_session_start`、`agent_session_prompt`、`agent_session_close` 成功时为 `changed=true`，`files_stat`、`files_list`、`agent_session_status` 为 `false`。`agent_session_events` 与 `agent_session_wait` 仅在本次确实取走事件时返回 `changed=true`。

该修正本身不改变 `CoreResult` 的 JSON 字段、工具注册表或输入 Schema；后续注册表变更按能力域推进契约版本。Windows 高级 Git/SVN、Agent/工具/Settings/Favorites、Mindmap 文档/导入，以及 Capture/Preview/Pin/CaptureHistory 合并后，当前 `CORE_API_CONTRACT_VERSION=17`：版本 `17` 为 updater 增加 `auto`/`preview` 发布通道与 preview artifact identity；版本 `16` 为 Mindmap canonical content 增加附件资源读取与恢复日志操作。工具数量以 `tool_specs()` 与提交快照为准。

## 错误契约

```rust
pub struct CoreError {
    pub kind: CoreErrorKind,
    pub code: String,
    pub message: String,
    pub retryable: bool,
    pub recovery: Option<String>,
    pub details: Option<Value>,
}
```

- 参数错误、业务前置条件、权限、外部依赖、超时和取消必须可区分。
- `recovery` 提供下一步动作，而不是原始堆栈。
- CLI 将 `kind` 映射为退出码。
- MCP 将错误放入 `structuredContent.error` 和 `isError: true`。
- UI 将 `kind/code` 映射为字段错误、确认框、重试入口或不可恢复提示。

## 已迁移能力

当前 Core API 已注册：

- Profile/Conversation：`agent_profiles_list`、`agent_profile_save`、`agent_profile_delete`、`agent_profile_duplicate`、`agent_profile_set_default`、`agent_profile_presets`、`agent_profile_from_preset`、`agent_profile_new`、`agent_connection_test`、`agent_conversation_restore`、`agent_conversation_save`。
- Session：`agent_session_start`、`agent_session_prompt`、`agent_session_status`、`agent_session_events`、`agent_session_wait`、`agent_session_cancel`、`agent_session_permission`、`agent_session_close`。
- One-shot：`agent_run`。
- Diagnostics：`agent_diagnostics`。
- Data：`files_list`、`files_stat`、`files_read_text`、`files_create`、`files_open`、`favorites_list`、`favorites_add`、`favorites_remove`、`app_state`。
- Archive：`archive_list`、`archive_create`、`archive_extract`、`archive_status`、`archive_cancel`。
- Files write：`files_copy`、`files_move`、`files_delete`、`files_rename`、`files_operation_status`、`files_operation_cancel`。
- Search：`search_status`、`search_rebuild`、`search_names`、`search_content`、`search_events`、`search_cancel`。
- Tools：`tool_definitions`、`tool_catalog`、`tool_invoke`。
- Git/SVN status、变更、历史与远程：`git_status`、`git_diff`、`git_history`、`git_stage`、`git_unstage`、`git_commit`、`git_fetch`、`git_pull`、`git_push`、`git_clean`、`svn_status`、`svn_diff`、`svn_history`、`svn_add`、`svn_revert`、`svn_commit`、`svn_update`、`svn_cleanup`、`svn_lock`、`svn_unlock`、`vcs_operation_status`、`vcs_operation_cancel`。
- Git 高级窗口：`git_branch_snapshot`、`git_compare_branches`、`git_checkout`、`git_branch_create`、`git_branch_rename`、`git_branch_delete`、`git_remote_branch_delete`、`git_branch_set_upstream`、`git_tag_create`、`git_tag_delete`、`git_tag_push`、`git_tag_delete_remote`、`git_worktree_create`、`git_operation_control`、`git_operation_status`。
- Git 历史、提交与 Diff：`git_graph_context`、`git_log`、`git_commit_state`、`git_commit_check`、`git_commit_details`、`git_commit_tree`、`git_diff_document`。
- Git Rebase/Stash/序列操作：`git_rebase_plan`、`git_rebase_status`、`git_rebase_start`、`git_rebase_control`、`git_rebase_fixup_worktree`、`git_stash_list`、`git_stash_diff`、`git_stash_save`、`git_stash_apply`、`git_stash_pop`、`git_stash_drop`、`git_stash_clear`、`git_stash_branch`、`git_reset`、`git_revert`、`git_revert_continue`、`git_revert_abort`、`git_cherry_pick`、`git_cherry_pick_continue`、`git_cherry_pick_skip`、`git_cherry_pick_abort`。
- Preview/Document：`preview_inspect`、`document_providers_list`、`document_resolve`、`document_open`、`document_save`、`document_status`、`document_recover`、`document_close`。Provider 目录、`view_kind` 和能力声明与文档会话共用同一注册表；会话为进程范围，支持 revision、逻辑/磁盘 hash、dirty、外部修改、原子保存、恢复和敏感正文输出边界。

所有入口使用同一个命令注册表和同一组 Schema。

## CLI 示例

```bash
# 只读查询
kite-cli --read-only files stat Cargo.toml

# 带追踪与幂等 key 的查询
kite-cli --trace-id debug-42 --idempotency-key read-cargo-1 \
  call files_stat --args '{"path":"Cargo.toml"}'

# 真实 Agent 一次闭环
kite-cli --trace-id agent-42 \
  agent run \
  --profile claude-acp-local \
  --cwd C:/KiteAgentAcceptance/workspace \
  --context C:/KiteAgentAcceptance/workspace/hello.md \
  --prompt "Summarize hello.md. Do not modify files." \
  --timeout-ms 120000

# 高危操作必须显式确认
kite-cli --confirm call agent_session_close \
  --args '{"session_id":"..."}'

# 归档能力：CLI 糖与 generic call 共用同一 Core API
kite-cli --confirm archive create ./sample \
  --destination ./sample.zip --format zip --overwrite fail
kite-cli --read-only archive list ./sample.zip --format zip --max-entries 100
kite-cli --confirm archive extract ./sample.zip --here --overwrite unique

# 文件操作能力：CLI 糖与 generic call 共用同一 Core API
kite-cli files copy ./src/a.txt --destination ./out --conflict-policy error
kite-cli --confirm files delete ./tmp --permanent
kite-cli files rename ./out/a.txt --name b.txt

# 搜索能力：同一注册表驱动 CLI、MCP 与后续 UI
kite-cli --read-only search names needle --root . --kind markdown --limit 50
kite-cli --read-only search content 'capability contract' --root . --max-files 20
kite-cli search rebuild . --indices name,content --mode incremental --wait-ms 30000

# 预览与文档能力：预览无会话；保存糖在同一 CLI 进程中 open/save/close
kite-cli --read-only preview inspect ./README.md --max-text-chars 2000
kite-cli --idempotency-key doc-save-1 document save ./README.md   --content-file ./.fixtures/README.next.md
kite-cli --idempotency-key doc-save-as-1 document save ./README.md   --content-file ./.fixtures/README.next.md   --mode save-as --destination ./README-copy.md
```

JSONL batch：

```json
{"tool":"agent_session_start","arguments":{}}
{"tool":"agent_session_prompt","arguments":{"session_id":"...","prompt":"inspect README"}}
{"tool":"agent_session_wait","arguments":{"session_id":"...","timeout_ms":120000}}
{"tool":"agent_session_close","arguments":{"session_id":"..."},"context":{"confirmed":true}}
```

## MCP 示例

```json
{
  "mcpServers": {
    "kite": {
      "command": "D:/path/to/kite-mcp.exe",
      "args": ["--read-only"],
      "env": {
        "KITE_AGENT_PROFILE_PATH": "C:/Users/<name>/AppData/Roaming/Kite/agent.json"
      }
    }
  }
}
```

Agents 可通过 `tools/list`、`resources/list`、`prompts/list` 发现能力；高危工具调用需在 `_meta` 中提供：

```json
{
  "name": "agent_session_close",
  "arguments": { "session_id": "..." },
  "_meta": { "confirmed": true, "traceId": "agent-42" }
}
```

## 契约快照

`CORE_API_CONTRACT_VERSION` 标识注册表契约版本。
`contract_snapshot()` 输出版本化的 `tools` 注册表，CLI、MCP 和 UI 必须从该注册表发现能力。

归档 capability 加入后版本为 `2`；文件操作 capability 加入后版本为 `3`；搜索 capability 加入后版本为 `4`；设置/会话/导航 capability 加入后版本为 `5`；Git/SVN capability 加入后版本为 `6`；预览/文档 capability 加入后版本为 `7`；updater capability 加入后版本为 `8`；Workbench/EditorProvider provider 路由加入后版本为 `9`；Windows 高级 Git/SVN 与 Agent/文件 Shell/工具 capability 合并后版本为 `10`；Mindmap canonical content/import 为版本 `11`；Capture/Preview/Pin/CaptureHistory 为版本 `15`；Mindmap 附件资源与恢复日志操作加入后当前版本为 `16`。后续任何工具名称、Schema、描述或 annotations 变化都必须再次评审并更新快照。

`tests/core_api_contract.rs` 校验：

- 快照与 `tool_specs()` 一致。
- 每项能力有名称、描述、封闭输入 Schema 和布尔注解。
- `kite-cli list-tools --compact` 与 `kite-mcp tools/list` 暴露同一注册表。

能力名称、输入 Schema、注解或描述变化会触发漂移检查。
显式变更时先评审差异，再更新 `CORE_API_CONTRACT_VERSION` 和快照。CI 设置 `CI=true` 时，快照测试会拒绝 `UPDATE_CORE_API_SNAPSHOT=1`；只有本地评审后的显式更新可以写入：

```bash
# macOS / Linux
KITE_UPDATE_CAPABILITY_SNAPSHOT=1 cargo test --locked --test core_api_contract contract_snapshot_matches_committed_snapshot
```

```powershell
# Windows PowerShell
$env:KITE_UPDATE_CAPABILITY_SNAPSHOT='1'
cargo test --locked --test core_api_contract contract_snapshot_matches_committed_snapshot
Remove-Item Env:KITE_UPDATE_CAPABILITY_SNAPSHOT
```

## 迁移规则

1. 先按 `capability-contract.md` 声明能力标识、输入、输出、副作用、错误和恢复语义。
2. 新业务能力进入 UI 无关的领域模块。
3. 在 `tool_specs()` 注册工具、Schema、只读与 destructive 属性。
4. 通过 `kite-cli` 完成无 UI 成功路径和临时 fixture 回归测试。
5. 在 CLI/MCP 自动暴露，不写第二套业务逻辑。
6. UI shell 接入同一个 Core API；UI 仅保留展示状态。
7. 对长耗时能力提供状态查询、事件、取消和恢复点。
8. 对写操作提供幂等标识、确认语义和结构化错误。

## 迁移状态与边界

已形成 Core API 垂直切片的能力：

- Agent profile、连接测试和 session 生命周期。
- Agent 诊断和 one-shot 运行。
- 文件 list、stat 和文本读取。
- 归档 list/create/extract/status/cancel 的 Core API、CLI、MCP 与 Windows/macOS UI 已迁移。
- 文件 copy/move/delete/rename/status/cancel 的 Core API、CLI、MCP 与 Windows/macOS UI 已迁移；设备/Shell 命名空间仍为系统原生例外。
- 搜索 status/rebuild/names/content/events/cancel 的 Core API、CLI、MCP 与 Windows/macOS UI 已迁移。
- 设置/会话/导航的 `settings_*`、`session_*`、`navigation_resolve`、`window_state_*` Core API、CLI、MCP 与 Windows/macOS UI 已迁移。
- Git/SVN 的 status、diff、history、stage、commit、fetch/pull/push、clean 与 SVN 写路径已进入 Core API；Windows 高级窗口的 branch/tag/worktree、commit details/tree、rebase、stash、reset/revert/cherry-pick、structured diff 已迁移到 canonical `git_*` 能力；macOS 高级 Git/SVN UI 与 `app.rs` 最终收口仍待完成，line selection 与 VCS menu 仍保留为明确 residual。
- 截图、标注、OCR、长截图、GIF、Pin、CaptureHistory 与 Preview/Edit 的 Core API、CLI 与 MCP 垂直切片；Windows/macOS capture UI 和独立多 Tab Preview/Edit 宿主已接入，macOS 原生后端仍待实机验收。
- preview/document 与 Workbench/EditorProvider 的 provider 路由、会话、保存、恢复和关闭已进入双平台 UI；Windows/macOS Mindmap 内容、导入、资源与恢复路径均通过 canonical capability。
- updater 的 `updater_check/download/verify/install/status/cancel` Core API、CLI、MCP 与 Windows/macOS UI 已迁移；真实 macOS replacement/Gatekeeper/rollback 仍需物理机验收。
- app state 快照。

仍在迁移中的业务域：

- Agent review 原子多文件 apply/audit、权限与 reconfirm；Windows Agent profile/session/settings 已进入 canonical capability。
- 截图/录制、独立 Preview/Edit、Pin 与 CaptureHistory 的双端实机、权限和恢复验收。
- Git/SVN 高级操作与 VCS menu revalidation/control。
- 右键菜单的 VCS snapshot/revalidation/control；普通 tool catalog/invoke 已接入 canonical capability。
- 设备/Shell 命名空间以外的残余 `fs` 与兼容 re-export 债务。

当前边界不改变全局目标。迁移完成前，现有 UI 直接依赖和领域模块调用不能被视为新功能的实现范例。

后续新增或重构能力必须遵守本文件的 seam，不允许在 CLI、MCP 或 UI 中复制业务状态机或领域规则。迁移矩阵和 UI-only 例外见 [能力契约与 CLI 验收](capability-contract.md)。


## 验收

```bash
cargo test --locked --lib core_api::tests
cargo test --locked --test core_api_contract
cargo test --locked --test core_api_files
cargo test --locked --test core_api_search
cargo test --locked --test core_api_document
cargo test --locked --test core_api_settings
cargo test --locked --test core_api_session
cargo test --locked --test core_api_workbench
cargo test --locked --test core_api_vcs
cargo test --locked --test core_api_updater
cargo test --locked --test core_api_cli --test core_api_mcp --test core_api_ffi --test core_api_workbench --test core_api_session --test core_api_agent
cargo test --locked --test agent_redaction
cargo test --locked --features windows-ui --bin kite-explorer
cargo clippy --locked --all-targets -- -D warnings
cargo fmt --all -- --check
```

## 能力目录与契约快照

`tool_specs()` 是 CLI、MCP 与 UI 共用的唯一能力目录。跨平台契约测试位于：

- `tests/core_api_contract.rs`：固化工具顺序、输入 Schema、readOnly/destructive 注解、错误退出码、deadline、取消和 recovery point 元数据。
- `tests/core_api_cli.rs`：验证 `list-tools`、通用 `call`、友好命令参数糖、stdout/stderr 和退出码。
- `tests/core_api_mcp.rs`：验证 MCP `tools/list` 与注册表一致，以及工具错误、只读和 deadline 的协议内错误映射。
- `tests/fixtures/core_api_contract.json`：唯一确定性快照。

CI 在 Linux、Windows 和 macOS 上运行同一组契约测试。有意变更注册表后，使用以下命令重新生成快照并提交：

PowerShell：

```powershell
$env:KITE_UPDATE_CAPABILITY_SNAPSHOT = "1"
cargo test --locked --test core_api_contract contract_snapshot_matches_committed_snapshot -- --exact
Remove-Item Env:KITE_UPDATE_CAPABILITY_SNAPSHOT
```

POSIX shell：

```bash
KITE_UPDATE_CAPABILITY_SNAPSHOT=1 \
  cargo test --locked --test core_api_contract contract_snapshot_matches_committed_snapshot -- --exact
```

正常 CI 运行不得设置该环境变量；否则测试会更新快照而不是检查漂移。
