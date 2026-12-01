# Kite Git/SVN 能力契约

- 状态：P2.4 契约已定义；Core API、CLI、MCP 首片已实现，双平台 UI 迁移待 P4
- 实现 Issue：[#290](https://github.com/wyz541/Kite/issues/290)
- 父 Issue：[#275](https://github.com/wyz541/Kite/issues/275)
- Git 专题：[#115](https://github.com/wyz541/Kite/issues/115)、[#129](https://github.com/wyz541/Kite/issues/129)、[#145](https://github.com/wyz541/Kite/issues/145)
- 上位约束：[能力契约与 CLI 验收](capability-contract.md)、[Core API 与多端外壳](core-api.md)
- 现有实现背景：[Git 客户端架构](git-client.md)、[右键菜单架构](context-menu.md)
- 上位原则：[Kite 项目宪法](../design/manifesto.md)

## 1. 结论

Git/SVN 的仓库发现、状态解释、路径作用域、索引语义、同步操作、冲突恢复、进度、取消和错误分类属于 Rust Core。Windows GPUI、macOS SwiftUI、`kite-cli` 与 `kite-mcp` 只负责适配输入、调用能力、展示同一份状态并映射同一组错误码。

```text
Git/SVN 领域实现
  git CLI / svn CLI / 仓库发现 / status / diff / index / commit / sync
                              │
                              ▼
                         Core API
  git_* / svn_* / vcs_operation_status / vcs_operation_cancel
                              │
             ┌────────────────┼────────────────┐
             ▼                ▼                ▼
         kite-cli          kite-mcp       Windows / macOS UI
```

强制规则：

1. 本文件第 3 节列出的 capability id 是 P2.4 唯一规范的 Git/SVN 能力名。
2. UI action id、CLI 子命令和平台方法名都只能映射到这些 capability，不得成为另一套业务事实源。
3. UI 不通过启动 `kite-cli` 子进程执行 Git/SVN 操作；Windows 使用进程内 `CoreClient`，macOS 使用同一 Core 的 UniFFI 能力客户端。
4. Git CLI 与 SVN CLI 是 Core 的用户配置兼容后端，不是公共能力接口。TortoiseGit、TortoiseSVN、gitk、Fork 或其他外部 GUI 只属于可选“在工具中打开”边界。
5. 所有产生业务或可观察状态变化的能力都必须声明副作用、确认、幂等、超时和取消语义。
6. 状态查询与变更操作分离。任何 UI 都不得根据按钮点击自行推断 index、worktree、SVN revision 或 operation state。
7. 跨仓库多选不得静默拆分执行。调用方必须先明确仓库与目标范围。
8. 本契约不关闭 #290；Core/CLI/MCP 首片已注册并有临时 fixture，双平台 UI 迁移与完整验收完成前仍保持 OPEN。

## 2. 适用范围

本契约覆盖 P2.4 首批高频能力：

- Git status、diff、history。
- Git stage、unstage、commit。
- Git fetch、pull、push、clean。
- SVN status、diff、history。
- SVN add、revert、commit、update、cleanup、lock、unlock。
- 两类 VCS 共用的长操作查询与取消。

Git 分支、remote 管理、tag、stash、reset、revert commit、cherry-pick、rebase、merge/conflict editor、blame、submodule 管理和 worktree 创建已有其他专题或现有服务；它们必须在后续按同样模板进入 Core API，但不在本文件虚构首批 Schema。现有 `git.discard` 属于已跟踪工作区丢弃，也不得误映射为 `git_clean`；后续应使用独立 `git_discard` capability。

## 3. 规范能力标识

### 3.1 Git

| Capability id | 用户意图 | 长操作 | 只读 | destructiveHint | 说明 |
| --- | --- | --- | --- | --- | --- |
| `git_status` | 读取仓库、worktree、分支、上游、index、worktree 和冲突状态 | 否 | 是 | `false` | Git 是 snapshot 权威来源 |
| `git_diff` | 比较 Git treeish、index、worktree 的指定范围 | 可取消长读 | 是 | `false` | 不执行 textconv/external diff |
| `git_history` | 分页读取仓库、目录或文件历史及提交图 | 可取消长读 | 是 | `false` | cursor 不透明 |
| `git_stage` | 暂存整路径、hunk 或行选择 | 是 | 否 | `false` | 需要 diff selection token |
| `git_unstage` | 从 index 移除整路径、hunk 或行选择 | 是 | 否 | `false` | 不改变 worktree 内容 |
| `git_commit` | 创建普通或 amend 提交 | 是 | 否 | 条件式 | `amend=true` 时需确认 |
| `git_fetch` | 获取远程 refs，不改变 worktree | 是 | 否 | `false` | 写本地 remote-tracking refs |
| `git_pull` | 获取并合并或变基到当前分支 | 是 | 否 | `false` | 可选 auto-stash |
| `git_push` | 推送提交或 tag 到远程 | 是 | 否 | 条件式 | 普通 push 与 force-with-lease 均需确认 |
| `git_clean` | 永久删除指定范围中的未跟踪项 | 是 | 否 | `true` | 必须确认 |

### 3.2 SVN

| Capability id | 用户意图 | 与 Git 的对应关系 | 长操作 | 只读 | destructiveHint |
| --- | --- | --- | --- | --- | --- |
| `svn_status` | 读取工作副本、URL、revision、item/property 状态、锁和冲突 | `git_status` 的 SVN 读取对应 | 否 | 是 | `false` |
| `svn_diff` | 比较工作副本、BASE、HEAD 或 revision 范围 | `git_diff` 的 SVN 读取对应 | 可取消长读 | 是 | `false` |
| `svn_history` | 分页读取 revision、作者、说明和变更路径 | `git_history` 的 SVN 读取对应 | 可取消长读 | 是 | `false` |
| `svn_add` | 把未版本化路径调度为下一次提交的新增项 | 近似 `git_stage`，但没有 index | 是 | 否 | `false` |
| `svn_revert` | 还原工作副本内容并取消未提交的调度项 | 近似 `git_unstage`/丢弃，但不是安全逆操作 | 是 | 否 | `true` |
| `svn_commit` | 把指定工作副本路径直接提交到仓库 | 同时承担 Git commit 与 push 的远程写入 | 是 | 否 | 条件式 |
| `svn_update` | 获取并合并仓库 revision 到工作副本 | 合并 `git_fetch` 与 `git_pull`，没有 fetch-only 等价 | 是 | 否 | `false` |
| `svn_cleanup` | 清理工作副本锁和未完成事务，不删除未跟踪文件 | 名称近似 `git_clean`，语义不同 | 是 | 否 | `false` |
| `svn_lock` | 对版本化路径加锁 | 无 Git 等价 | 是 | 否 | `false` |
| `svn_unlock` | 释放当前凭据拥有的锁，或显式 break lock | 无 Git 等价 | 是 | 否 | 条件式 |

SVN 明确不提供以下伪造别名：

- `svn_stage`、`svn_unstage`：SVN 没有 Git index。`svn_add` 只调度新增，`svn_revert` 还会丢弃内容，不能冒充 stage/unstage。
- `svn_fetch`、`svn_pull`、`svn_push`：SVN 没有独立的 fetch-only 或本地 commit + push 阶段。读取远程更新使用 `svn_update`，远程写入使用 `svn_commit`。
- `svn_clean`：`svn cleanup` 修复工作副本元数据，不删除未跟踪文件；使用名字相近的 `svn_clean` 会造成数据丢失误解。

### 3.3 共用 operation 能力

| Capability id | 用户意图 | 只读 | destructiveHint | 幂等 |
| --- | --- | --- | --- | --- |
| `vcs_operation_status` | 查询 operation 权威快照、增量事件、进度和终态 | 是 | `false` | 是 |
| `vcs_operation_cancel` | 请求取消 Git/SVN 长操作 | 否 | `false` | 是 |

`vcs_operation_status` 同时读取 snapshot 与 events。首版不增加独立的 `vcs_operation_events` capability，避免出现两个状态事实源。

## 4. 公共字段与路径语义

### 4.1 JSON 约定

- 所有 Schema 使用 `schema_version: 1`；省略时默认为 1，但写请求建议显式提供。
- 字段名为 `snake_case`；枚举值为稳定的小写 ASCII。
- 时间字段为 Unix 毫秒，以 `_unix_ms` 结尾；Git 原生命令的秒级 author/committer 时间在输出时转换为毫秒。
- 正常路径是 UTF-8 字符串。Core 内部可继续使用 `OsString` 调用命令。发现非 UTF-8 路径时，只读结果必须返回稳定的 `path_token`、`path_display`（lossy）和 `path_bytes_base64`，不能让整个仓库查询失败；写操作必须使用该 `path_token`，没有 token 的直接字符串输入返回 `vcs_path_not_utf8`。
- `repository` 是绝对路径；CLI 可以把相对参数解析为绝对路径。`scope.paths` 是相对仓库根目录的 POSIX 形式路径。
- 输出中的 `repository.root`、`repository.work_tree`、`repository.metadata_dir` 和 `repository.common_dir` 都是绝对路径。
- Core 返回机器可读 code、enum 和路径；UI 本地化文案，不解析错误 message。
- 主要文本上限由能力声明；达到上限时必须在结果中标记 `truncated=true`，不得静默裁剪后声称完整。

### 4.2 仓库解析

公共输入：

| 字段 | 类型 | 必填 | 语义 |
| --- | --- | --- | --- |
| `repository` | string | 是 | 指向仓库根、worktree 内文件或目录的绝对路径 |
| `scope` | object | 否 | 操作范围；默认 `{"kind":"repository"}` |
| `expected_state_revision` | string/null | 否 | 上一次 status/operation 返回的状态 revision；用于拒绝 stale write |

公共规则：

1. Core 从 `repository` 路径向上解析最近的 Git worktree 或 SVN working copy。
2. 不在 VCS 中返回 `vcs_not_repository`；路径不存在返回 `vcs_path_not_found`。
3. 输入指向 `.git`、`.svn`、bare repository、repository metadata 或 worktree 外部时返回 `vcs_invalid_repository_path`。
4. 一次请求只能属于一个仓库。目标的最近仓库不同则返回 `vcs_multiple_repositories`，调用方必须拆成多个请求。
5. 嵌套 Git repository 默认选择最近仓库。父仓库中的 submodule/gitlink 作为单个变更项处理，除非用户明确进入子模块。
6. SVN externals 默认不递归。`svn_update` 只有在 `ignore_externals=false` 且用户显式选择时才处理 externals。
7. UI 传入绝对 `repository`。CLI 可以使用当前目录解析相对参数。MCP 必须传绝对路径或同时提供绝对 `working_directory`。
8. Windows 按大小写不敏感和 `\`/`/` 等价比较路径；macOS 同时处理大小写不敏感卷与 Unicode 规范化。输出路径以 Core 解析后的规范形式为准。

### 4.3 Scope 模型

```json
{
  "kind": "paths",
  "paths": ["src/lib.rs", "docs/architecture"]
}
```

`scope.kind`：

| kind | 字段 | 语义 |
| --- | --- | --- |
| `repository` | 无 | 整个仓库/worktree |
| `directory` | `path` | 一个仓库相对目录及全部递归子项 |
| `paths` | `paths` | 去重后的仓库相对文件或目录列表 |

约束：

- `scope.paths` 非空，最多 10,000 项；超过时调用方必须分批或使用目录 scope。
- 绝对路径、空组件、`.`、`..`、NUL、越过仓库根或通过 symlink/junction 逃逸的路径返回 `vcs_path_outside_repository` 或 `vcs_invalid_path`。
- 对 read-only status/diff/history，已删除或重命名前的路径可以解析为其当前 pathspec 等价物；无法安全解析时返回 `vcs_path_not_found`。
- 对写操作，目录 scope 展开由 Core 完成；UI 不得自行生成 recursive file list。
- rename 输出同时包含 `path` 与 `old_path`；写操作只接受 Core 输出中的稳定路径身份。
- 对非 UTF-8 路径，公共路径引用允许使用 `{"path_token":"<opaque>"}` 替代直接字符串；token 由 Core 签发并绑定仓库与路径身份。

### 4.4 Git repository、worktree 与 index

`git_status` 和所有 Git 操作返回或使用以下仓库身份：

```json
{
  "vcs": "git",
  "root": "C:/work/Kite",
  "work_tree": "C:/work/Kite",
  "metadata_dir": "C:/work/Kite/.git/worktrees/feature",
  "common_dir": "C:/work/Kite/.git",
  "worktree_kind": "linked",
  "worktree_id": "feature",
  "head": {
    "kind": "branch",
    "name": "feature/vcs",
    "oid": "0123456789abcdef0123456789abcdef01234567",
    "short_oid": "0123456"
  },
  "upstream": "origin/feature/vcs",
  "ahead": 2,
  "behind": 1,
  "operation": null,
  "state_revision": "gitrev_01JABCDEF"
}
```

规则：

- linked worktree 的 `metadata_dir` 独立，`common_dir` 与主 worktree 共享。branch 和 index 操作只能作用于当前 worktree。
- `head.kind` 只能是 `branch`、`detached`、`unborn`。
- index 是 worktree 级状态，不是共享 common dir 的全局选择。stage/unstage/commit 的 `repository` 必须解析到发起选择的 worktree。
- Git 操作遵守用户 `core.autocrlf`、filters、hooks、签名、credential helper、submodule 和 line-ending 配置；Core 不自行改写这些配置。
- `state_revision` 来自一次 status snapshot 的稳定摘要。写请求提供旧 revision 且仓库相关状态已变化时返回 `vcs_state_stale`。
- Git 最低版本沿用 [Git 客户端架构](git-client.md) 的 `2.30.0`；低于版本返回 `vcs_version_unsupported`。

### 4.5 SVN working copy 语义

`svn_status` 返回：

- working copy root。
- repository URL、relative URL 与 revision。
- switched 路径、property modified、missing、obstructed、conflicted。
- item status 与 property status，二者分开。
- lock owner、lock token 存在性、cleanup-required 提示。

规则：

- SVN 没有 stage/index。状态中不得输出 `staged_count` 或伪造的 index 列。
- `svn_add` 调度新增项，但提交内容来自工作副本当前内容；不存在“只暂存部分内容”的语义。
- `svn_commit` 的 `scope.paths` 就是本次提交的路径集合。未列出的已修改路径不会被提交。
- `svn_revert` 丢弃指定路径的本地内容并取消未提交调度，必须确认。
- `svn_update` 既更新 revision 又可能修改工作副本。发生冲突时不得自动选择 ours/theirs。
- `svn_cleanup` 只修复工作副本事务或锁状态，不删除未版本化文件。

## 5. 副作用、确认与幂等

| Capability | readOnlyHint | destructiveHint | 确认规则 | 幂等策略 | 取消 |
| --- | --- | --- | --- | --- | --- |
| `git_status` | `true` | `false` | 不需要 | 天然幂等 | 否 |
| `git_diff` | `true` | `false` | 不需要 | 天然幂等 | 是 |
| `git_history` | `true` | `false` | 不需要 | 天然幂等 | 是 |
| `git_stage` | `false` | `false` | 不需要 | 建议 idempotency key；相同选择可安全重放 | 是 |
| `git_unstage` | `false` | `false` | 不需要 | 同上 | 是 |
| `git_commit` | `false` | 条件式 | `amend=true` 必须确认 | 必须 idempotency key | 是 |
| `git_fetch` | `false` | `false` | 不需要 | 必须 idempotency key | 是 |
| `git_pull` | `false` | `false` | 不需要 | 必须 idempotency key | 是 |
| `git_push` | `false` | 条件式 | 所有 push 必须确认；force-with-lease 额外显示目标 ref | 必须 idempotency key | 是 |
| `git_clean` | `false` | `true` | 始终必须确认 | 必须 idempotency key | 是 |
| `svn_status` | `true` | `false` | 不需要 | 天然幂等 | 否 |
| `svn_diff` | `true` | `false` | 不需要 | 天然幂等 | 是 |
| `svn_history` | `true` | `false` | 不需要 | 天然幂等 | 是 |
| `svn_add` | `false` | `false` | 不需要 | 建议 idempotency key | 是 |
| `svn_revert` | `false` | `true` | 始终必须确认 | 必须 idempotency key | 是 |
| `svn_commit` | `false` | 条件式 | 始终必须确认远程提交 | 必须 idempotency key | 是 |
| `svn_update` | `false` | `false` | 不需要 | 必须 idempotency key | 是 |
| `svn_cleanup` | `false` | `false` | 不需要 | 必须 idempotency key | 是 |
| `svn_lock` | `false` | `false` | 不需要 | 必须 idempotency key | 是 |
| `svn_unlock` | `false` | 条件式 | `break_lock=true` 必须确认 | 必须 idempotency key | 是 |
| `vcs_operation_status` | `true` | `false` | 不需要 | 天然幂等 | 否 |
| `vcs_operation_cancel` | `false` | `false` | 不需要 | 以 operation id 幂等 | 是 |

补充规则：

- `CoreResult.changed` 表示本次调用已经真实改变业务状态。只读调用为 `false`。启动异步 operation 但调用返回时尚未产生副作用为 `false`；等待到成功终态且确有仓库变化时为 `true`。
- `CoreResult.idempotent_replay=true` 时复用首次 operation/result，且 `changed=false`。
- 相同 `idempotency_key` 携带不同 capability 或不同规范化参数返回 `idempotency_conflict`。
- 确认由 Core API 执行。UI 的“继续/推送/删除”对话框只是用户确认来源，不能替代 Core API 的 `confirmed=true` 检查。
- stage、unstage、fetch、pull 不标记为 destructive；它们仍会改变 index、refs 或 worktree，因此 `readOnlyHint=false`。
- `git_commit(amend=true)` 会重写当前 HEAD，缺少确认时返回 `confirmation_required`。
- `git_push` 和 `svn_commit` 是远程可观察写入，缺少确认时返回 `confirmation_required`。
- `git_clean` 与 `svn_revert` 缺少确认时返回 `confirmation_required`，UI 必须在确认框中列出目标范围与不可撤销性质。

## 6. 长操作、进度、事件与取消

### 6.1 Operation id 与保留期

所有 variants 的 stage/unstage/commit/fetch/pull/push/clean 以及 SVN 写操作、`svn_update`、`svn_cleanup`、`svn_lock`、`svn_unlock` 都创建 operation。`git_diff` 与 `git_history` 在性能预算内可同步返回；超过调用方提供的长读预算时必须创建 operation 并以 snapshot 返回。所有 operation id 使用 `vcop_` 前缀：

```json
{
  "operation_id": "vcop_01JABCDEF0123456789012345"
}
```

Operation registry 属于创建它的 Core 进程：

- 终态记录至少保留 24 小时。
- 运行中 operation 不承诺跨进程恢复。
- 一次性 CLI 默认等待终态；需要启动后查询/取消时必须使用同一 `kite-cli batch` 或同一长生命周期 Core。
- 桌面 App、MCP server 与受信任进程内客户端共享各自 Core 进程内的 registry。

### 6.2 Operation snapshot

所有长操作的启动、`vcs_operation_status` 和 `vcs_operation_cancel` 返回同一个 envelope：

```json
{
  "operation": {
    "operation_id": "vcop_01JABCDEF0123456789012345",
    "tool": "git_pull",
    "vcs": "git",
    "repository_root": "C:/work/Kite",
    "state": "running",
    "phase": "fetching",
    "trace_id": "trace-vcs-001",
    "created_at_unix_ms": 1764552000000,
    "started_at_unix_ms": 1764552000020,
    "updated_at_unix_ms": 1764552004200,
    "finished_at_unix_ms": null,
    "cancel_requested": false,
    "progress": {
      "completed_units": 12,
      "total_units": 42,
      "unit": "objects",
      "processed_bytes": 8192,
      "total_bytes": null,
      "current_step": "Receiving objects",
      "current_path": null,
      "indeterminate": true,
      "percent": null
    },
    "partial": null,
    "result": null,
    "error": null,
    "warnings": [],
    "recovery": {
      "kind": "retry",
      "safe_to_retry": false,
      "resume_supported": false,
      "requires_manual_action": false,
      "operation_phase_hint": "fetch"
    }
  },
  "events": [],
  "next_event_seq": 1,
  "events_truncated": false
}
```

`operation.state`：

| state | 终态 | 语义 |
| --- | --- | --- |
| `queued` | 否 | 已创建，尚未开始执行 |
| `running` | 否 | 正在执行 |
| `cancelling` | 否 | 已收到取消请求，等待安全检查点 |
| `succeeded` | 是 | 已完成；可能 `changed=false` 表示幂等 no-op |
| `partial` | 是 | 有部分副作用成功，剩余失败或取消 |
| `failed` | 是 | 没有可报告的完整成功结果 |
| `cancelled` | 是 | 在可观测安全点取消 |
| `timed_out` | 是 | operation 总预算到期 |

`operation.phase` 由 capability 决定，稳定值包括：

`preparing`、`discovering`、`validating`、`reading`、`comparing`、`graphing`、`staging`、`unstaging`、`committing`、`fetching`、`pulling`、`merging`、`rebasing`、`pushing`、`cleaning`、`updating`、`reverting`、`locking`、`unlocking`、`finalizing`、`cleanup`。

能力阶段顺序：

| Capability | 主要 phases |
| --- | --- |
| `git_diff` / `svn_diff` | `preparing` → `validating` → `reading` → `comparing` → `finalizing` |
| `git_history` / `svn_history` | `preparing` → `discovering` → `reading` → `graphing`（Git）→ `finalizing` |
| `git_stage` / `git_unstage` | `preparing` → `validating` → `staging`/`unstaging` → `finalizing` |
| `git_commit` | `preparing` → `validating` → `committing` → `pushing`（可选）→ `finalizing` |
| `git_fetch` | `preparing` → `discovering` → `fetching` → `finalizing` |
| `git_pull` | `preparing` → `fetching` → `merging`/`rebasing` → `finalizing` |
| `git_push` | `preparing` → `validating` → `pushing` → `finalizing` |
| `git_clean` | `preparing` → `scanning` → `cleaning` → `finalizing` |
| `svn_add` / `svn_revert` | `preparing` → `validating` → `staging`/`reverting` → `finalizing` |
| `svn_commit` | `preparing` → `validating` → `committing` → `finalizing` |
| `svn_update` | `preparing` → `updating` → `merging`（若冲突）→ `finalizing` |
| `svn_cleanup` / `svn_lock` / `svn_unlock` | `preparing` → `validating` → 对应 phase → `finalizing` |

UI 只渲染 `state`、`phase`、`progress` 和 `warnings`。不得根据 capability 名在平台上实现另一套阶段推进器。

### 6.3 Progress

`progress` 字段：

| 字段 | 类型 | 语义 |
| --- | --- | --- |
| `completed_units` | integer/null | 已处理单位；单调不减 |
| `total_units` | integer/null | 已知总量；未知时 `null` |
| `unit` | string/null | `files`、`paths`、`commits`、`objects`、`bytes`、`revisions` 或 `steps` |
| `processed_bytes` | integer/null | 网络/对象字节；不可获得时为 `null` |
| `total_bytes` | integer/null | 已知总字节；不可获得时为 `null` |
| `current_step` | string/null | 稳定/脱敏程序步骤，不是本地化 UI 文案 |
| `current_path` | string/null | 当前仓库相对路径 |
| `indeterminate` | boolean | 是否无法计算确定百分比 |
| `percent` | number/null | `0.0..100.0`；只有非 indeterminate 且 total 已知时出现 |

解析 `git fetch --progress`、`git push --progress` 或 SVN 输出时，Core 只提取稳定进度和脱敏步骤。原始 stdout/stderr 只进入有上限的诊断事件，不作为进度事实源。

### 6.4 Events

事件在同一 operation 内 `seq` 从 1 严格递增：

| event type | 必带字段 | 语义 |
| --- | --- | --- |
| `started` | `seq`, `at_unix_ms`, `phase` | operation 开始 |
| `phase_changed` | `phase` | 进入新阶段 |
| `progress` | `phase`, `progress` | 合并后的有界进度 |
| `output` | `stream`, `text` | 脱敏诊断输出；可截断 |
| `warning` | `code`, `details` | 可继续的问题 |
| `credential_requested` | `credential_kind`, `request_id`, `prompt` | UI 可以承接凭据；不含秘密 |
| `cancellation_requested` | `at_unix_ms` | 已受理取消 |
| `completed` | `result` | 成功终态 |
| `failed` | `error` | 失败终态 |
| `cancelled` | `partial` | 取消终态 |
| `timed_out` | `error`, `partial` | 超时终态 |

```json
{
  "seq": 4,
  "type": "progress",
  "phase": "pushing",
  "at_unix_ms": 1764552004200,
  "progress": {
    "completed_units": 18,
    "total_units": 30,
    "unit": "objects",
    "processed_bytes": 40960,
    "total_bytes": null,
    "current_step": "Writing objects",
    "current_path": null,
    "indeterminate": true,
    "percent": null
  }
}
```

保留策略：

- 至少保留最近 1,024 条事件以及全部生命周期、warning、credential、终态事件。
- 高频进度最多每 100 ms 合并一次。
- phase 变化、取消、warning 和终态必须立即记录。
- `events_truncated=true` 表示旧 event 已裁剪；终态不得丢失。
- `vcs_operation_status` 使用 `after_event_seq` 返回增量，并返回 `next_event_seq`。
- 事件中的 URL 凭据、密码、token、SSH passphrase 和签名口令必须脱敏。

### 6.5 等待、deadline 与超时

| 字段 | 所属 | 语义 |
| --- | --- | --- |
| `wait_ms` | capability 参数 | 本次调用最多等待多久；不终止 operation，范围 `0..30000` |
| `operation_timeout_ms` | 启动参数 | operation 总工作预算；到期进入 `timed_out` |
| `ExecutionContext.deadline_unix_ms` | Core 通用上下文 | 只限制本次 RPC/等待；operation 可继续 |

默认 operation timeout：

| Capability | 默认 | 上限 |
| --- | ---: | ---: |
| `git_diff` / `svn_diff` | 120 秒 | 4 小时 |
| `git_history` / `svn_history` | 120 秒 | 4 小时 |
| `git_stage` / `git_unstage` | 5 分钟 | 1 小时 |
| `git_commit` | 10 分钟 | 4 小时 |
| `git_fetch` | 30 分钟 | 24 小时 |
| `git_pull` | 30 分钟 | 24 小时 |
| `git_push` | 30 分钟 | 24 小时 |
| `git_clean` | 1 小时 | 24 小时 |
| `svn_add` / `svn_revert` / `svn_cleanup` / `svn_lock` / `svn_unlock` | 10 分钟 | 4 小时 |
| `svn_commit` | 30 分钟 | 24 小时 |
| `svn_update` | 30 分钟 | 24 小时 |

等待策略：

- CLI 友好子命令默认轮询到终态；`--no-wait` 返回当前 snapshot。
- MCP 默认 `wait_ms=0`；客户端用 `vcs_operation_status` 长轮询。
- UI 发起后订阅/轮询 `vcs_operation_status`，默认每 100–250 ms 一次，终态立即停止。
- `wait_ms` 到期只结束本次等待，不是 operation 失败。

### 6.6 取消与未知结果

取消是协作式请求，不保证回滚已经发生的副作用：

- `git_diff`、`git_history`、`svn_diff`、`svn_history` 可以终止只读子进程。
- `git_stage`、`git_unstage` 在路径/选择单元之间停止；已应用的选择保留，返回准确 `applied_targets`。
- `git_commit` 在 hooks、签名和 commit 写入边界检查取消。若无法确认 commit 是否已创建，返回 `outcome_unknown=true`；调用方先执行 `git_status` 检查 HEAD，再决定是否重试。
- `git_fetch` 终止网络子进程；已完成 ref update 保留。重试必须重新读取 remote-tracking refs。
- `git_pull` 在 merge/rebase 或 auto-stash 恢复中断时返回 `partial`、当前 `HEAD`、是否仍有 stash 和恢复动作。不得自动删除保留的 stash。
- `git_push` 在 server 已接收但本地未确认的边界返回 `outcome_unknown=true`。force push 后禁止盲目重试；先 fetch/status 验证远端。
- `git_clean` 删除不可撤销，取消只停止后续删除。`partial.deleted_paths` 必须列出实际删除项。
- `svn_update`、`svn_commit` 取消后可能留下 working copy 事务状态；先 `svn_status`，必要时 `svn_cleanup`。
- `svn_revert` 取消时已还原路径保持还原状态；逐路径 partial 结果必须准确。

`recovery.kind` 固定枚举：

- `retry`
- `refresh_status`
- `configure_identity`
- `authenticate`
- `resolve_conflicts`
- `continue_operation`
- `abort_operation`
- `run_cleanup`
- `verify_remote`
- `inspect_partial_result`

## 7. Git capability Schema

### 7.1 `git_status`

请求：

```json
{
  "schema_version": 1,
  "repository": "C:/work/Kite",
  "scope": {
    "kind": "paths",
    "paths": ["src", "README.md"]
  },
  "include_ignored": false,
  "include_untracked": true,
  "include_gitlinks": true
}
```

输入字段：

| 字段 | 类型 | 必填 | 默认 | 约束 |
| --- | --- | --- | --- | --- |
| `repository` | string | 是 | - | 绝对路径 |
| `scope` | object | 否 | repository | 见 4.3 |
| `include_ignored` | boolean | 否 | `false` | UI 展开忽略项时才为 true |
| `include_untracked` | boolean | 否 | `true` | false 时不枚举未跟踪文件 |
| `include_gitlinks` | boolean | 否 | `true` | submodule/gitlink 作为单个项输出 |

成功 `data`：

```json
{
  "schema_version": 1,
  "repository": {
    "vcs": "git",
    "root": "C:/work/Kite",
    "work_tree": "C:/work/Kite",
    "metadata_dir": "C:/work/Kite/.git",
    "common_dir": "C:/work/Kite/.git",
    "worktree_kind": "main",
    "worktree_id": "main",
    "head": {
      "kind": "branch",
      "name": "main",
      "oid": "0123456789abcdef0123456789abcdef01234567",
      "short_oid": "0123456"
    },
    "upstream": "origin/main",
    "ahead": 1,
    "behind": 0,
    "operation": null,
    "state_revision": "gitrev_01JABCDEF"
  },
  "changes": {
    "staged": [
      {
        "path": "src/lib.rs",
        "old_path": null,
        "status": "modified",
        "mode": "100644",
        "submodule": false
      }
    ],
    "unstaged": [],
    "untracked": [],
    "conflicted": [],
    "ignored": []
  },
  "counts": {
    "staged": 1,
    "unstaged": 0,
    "untracked": 0,
    "conflicted": 0,
    "ignored": 0
  },
  "conflicts": [],
  "warnings": []
}
```

`changes` 分组：

- `staged`：HEAD → index 有变化。
- `unstaged`：index → worktree 有变化。
- `untracked`：未跟踪普通项。
- `conflicted`：index 有 unmerged entry。
- `ignored`：仅 `include_ignored=true` 时返回。

稳定状态值：

`modified`、`added`、`deleted`、`renamed`、`copied`、`type_changed`、`untracked`、`ignored`、`conflicted`、`missing`。

规则：

- 同一路径可同时出现在 staged 与 unstaged。
- rename 保留 `old_path`；目录状态由 UI 根据平铺项派生，但不得改变文件事实。
- diff 统计、最近 commit 等预览字段不塞进 status；由 `git_diff` / `git_history` 单独获取。
- 读取失败不返回空成功；必须给出结构化错误。

### 7.2 `git_diff`

请求：

```json
{
  "schema_version": 1,
  "repository": "C:/work/Kite",
  "scope": {
    "kind": "paths",
    "paths": ["src/core_api.rs"]
  },
  "compare": {
    "old": {"kind": "treeish", "revision": "HEAD"},
    "new": {"kind": "worktree"}
  },
  "context_lines": 3,
  "ignore_whitespace": false,
  "include_word_ranges": true,
  "max_bytes": 16777216,
  "max_lines": 20000,
  "wait_ms": 0
}
```

`compare.old` / `new` 可以是：

```json
{"kind": "treeish", "revision": "HEAD~2"}
```

```json
{"kind": "index"}
```

```json
{"kind": "worktree"}
```

```json
{"kind": "merge_base", "left": "main", "right": "feature/x"}
```

默认：

- 未提供 `compare` 时为 HEAD → worktree（unborn HEAD 使用空树）。
- staged diff 使用 HEAD → index。
- unstaged diff 使用 index → worktree。
- 两端都可为空树/不存在；Core 必须返回空 diff 而不是把 unborn HEAD 当作错误。

成功 `data`：

```json
{
  "schema_version": 1,
  "repository_root": "C:/work/Kite",
  "old": {
    "kind": "treeish",
    "revision": "HEAD",
    "resolved_oid": "0123456789abcdef0123456789abcdef01234567",
    "display": "HEAD"
  },
  "new": {
    "kind": "worktree",
    "resolved_oid": null,
    "display": "Working tree"
  },
  "files": [
    {
      "path": "src/core_api.rs",
      "old_path": null,
      "status": "modified",
      "binary": false,
      "truncated": false,
      "selection_token": "gdiff_01JABCDEF",
      "hunks": [
        {
          "index": 0,
          "header": "@@ -10,6 +10,8 @@",
          "old_start": 10,
          "old_count": 6,
          "new_start": 10,
          "new_count": 8,
          "lines": [
            {
              "kind": "context",
              "text": " fn sample() {",
              "old_line": 10,
              "new_line": 10,
              "word_ranges": []
            },
            {
              "kind": "added",
              "text": "     println!(\"hello\");",
              "old_line": null,
              "new_line": 11,
              "word_ranges": [[5, 12]]
            }
          ]
        }
      ]
    }
  ],
  "totals": {
    "files": 1,
    "added_lines": 2,
    "removed_lines": 0,
    "binary_files": 0,
    "truncated": false
  },
  "warnings": []
}
```

规则：

- `word_ranges` 是 UTF-16 code unit 半开区间，供两端统一着色。
- `max_bytes` / `max_lines` 只能调低 deployment ceiling；超限返回截断 diff 和 warning。
- 二进制文件只返回 `binary=true` 和统计，不把任意二进制塞进 JSON。
- `selection_token` 绑定该文件当前 old/new endpoint 与内容摘要；stage/unstage 部分选择必须原样传回。
- 默认禁止 external diff、textconv 和任意 Git config 中的可执行 diff 程序。
- 目录/文件已删除时仍可返回 diff；路径无法安全解析时返回 `vcs_path_not_found`。

### 7.3 `git_history`

请求：

```json
{
  "schema_version": 1,
  "repository": "C:/work/Kite",
  "scope": {
    "kind": "directory",
    "path": "src"
  },
  "filters": {
    "branch": "main",
    "author": null,
    "since": null,
    "until": null,
    "text": null,
    "regex": false,
    "hash": null
  },
  "include_graph": true,
  "limit": 200,
  "cursor": null,
  "wait_ms": 0
}
```

成功 `data`：

```json
{
  "schema_version": 1,
  "repository_root": "C:/work/Kite",
  "scope": {
    "kind": "directory",
    "path": "src"
  },
  "snapshot_head": "0123456789abcdef0123456789abcdef01234567",
  "commits": [
    {
      "hash": "abcdef0123456789abcdef0123456789abcdef01",
      "short_hash": "abcdef0",
      "parents": ["0123456789abcdef0123456789abcdef01234567"],
      "author": {
        "name": "Kite Developer",
        "email": "dev@example.com",
        "authored_at_unix_ms": 1764552000000
      },
      "committer": {
        "name": "Kite Developer",
        "email": "dev@example.com",
        "committed_at_unix_ms": 1764552000000
      },
      "subject": "docs: define VCS contract",
      "refs": [
        {
          "name": "main",
          "full_name": "refs/heads/main",
          "kind": "local_branch",
          "is_head": true
        }
      ],
      "graph": {
        "lane": 0,
        "lane_count": 1,
        "color_index": 0,
        "edges": []
      }
    }
  ],
  "has_more": false,
  "next_cursor": null,
  "loaded_count": 1,
  "warnings": []
}
```

规则：

- 默认顺序与 [Git 客户端架构](git-client.md) 一致，使用 Git 默认倒序并以父提交计算图；不得在 UI 重新布局。
- 目录 scope 使用递归路径；文件 scope 只包含该路径。两者都保留 merge 拓扑，目录使用 full-history 语义。
- cursor 不透明，绑定仓库、scope、filters、include_graph 与 snapshot head。任一状态失效返回 `vcs_cursor_stale`。
- empty history 是成功结果 `commits=[]`，不是错误；只有调用方明确要求单提交详情时才返回 `vcs_revision_not_found`。
- `limit` 默认 200，最大 1,000。
- `text` 与 `regex` 的组合规则由 Core 决定；regex 非法在查询前失败。

### 7.4 `git_stage` / `git_unstage`

两个 capability 共享目标选择 Schema，但 endpoint 不同：

- `git_stage`：从 worktree 选择内容写入 index。
- `git_unstage`：从 index 选择内容恢复到 HEAD 对应内容，不改变 worktree。

请求：

```json
{
  "schema_version": 1,
  "repository": "C:/work/Kite",
  "targets": [
    {
      "path": "src/core_api.rs",
      "old_path": null,
      "selection": {
        "kind": "lines",
        "selection_token": "gdiff_01JABCDEF",
        "lines": [
          {"hunk_index": 0, "old_line": null, "new_line": 11}
        ]
      }
    },
    {
      "path": "docs/architecture",
      "old_path": null,
      "selection": {"kind": "all"}
    }
  ],
  "expected_state_revision": "gitrev_01JABCDEF",
  "wait_ms": 0,
  "operation_timeout_ms": 300000
}
```

`selection`：

| kind | 必填字段 | 约束 |
| --- | --- | --- |
| `all` | 无 | 文件或目录的完整当前变化 |
| `hunks` | `selection_token`, `hunks` | 非空 hunk index 数组 |
| `lines` | `selection_token`, `lines` | 非空稳定行键；每项含 `hunk_index`、`old_line`、`new_line` |

规则：

- partial selection 只允许普通文件；目录、rename、submodule、二进制或截断 diff 只允许 `kind=all`，否则返回 `vcs_partial_selection_unsupported`。
- `selection_token` 必须来自当前 endpoint 的 `git_diff`；内容或 endpoint 改变时返回 `vcs_selection_stale`。
- 请求在产生副作用前验证所有 target 的路径、选择形状和 token；全部通过后才开始应用。
- 应用阶段按稳定顺序逐 target 执行。某 target 失败时停止后续调度并返回 `state=partial`、`applied_targets`、`failed_target` 和准确错误；不得把已应用 target 回滚成未知状态。
- `old_path` 用于 rename；stage/unstage 必须由 Core 自动扩展 rename 的另一侧路径。
- `expected_state_revision` 非空且与当前状态不同则返回 `vcs_state_stale`，调用方刷新 status/diff 后重试。
- 没有选中任何实际变化是成功 no-op：`state=succeeded`、`changed=false`、`result.applied_targets=[]`。

成功 `operation.result`：

```json
{
  "repository_root": "C:/work/Kite",
  "applied_targets": ["src/core_api.rs", "docs/architecture"],
  "skipped_targets": [],
  "state_revision": "gitrev_01JABCDEF-NEXT",
  "remaining_changes": {
    "staged": 1,
    "unstaged": 0,
    "untracked": 0,
    "conflicted": 0,
    "ignored": 0
  }
}
```

### 7.5 `git_commit`

请求：

```json
{
  "schema_version": 1,
  "repository": "C:/work/Kite",
  "message": "feat(vcs): wire shared capability",
  "amend": false,
  "signoff": true,
  "signing": "git_config",
  "skip_hooks": false,
  "author": null,
  "expected_head_oid": "0123456789abcdef0123456789abcdef01234567",
  "push_after": null,
  "wait_ms": 0,
  "operation_timeout_ms": 600000
}
```

`signing`：`git_config`、`enabled`、`disabled`。

`push_after` 可省略或为：

```json
{
  "remote": "origin",
  "branch": "feature/vcs",
  "include_tags": false,
  "force_with_lease": false,
  "up_to_commit": null,
  "set_upstream": false
}
```

规则：

- `message` 去除首尾空白后不得为空；标题超过 72 个 Unicode 字符只产生 warning，不阻止提交。
- 普通提交要求 index 有 staged changes；`amend=true` 要求 HEAD 已存在。
- 仍有 unmerged conflict、缺少 `user.name`/`user.email`、hook 失败或签名失败时禁止成功提交。
- `amend=true` 是历史改写，必须 `ExecutionContext.confirmed=true`。
- `expected_head_oid` 非空且与当前 HEAD 不同则返回 `vcs_state_stale`。
- `skip_hooks`、`signing=enabled` 和 `amend=true` 必须在结果 warnings 中明确回显。
- `push_after` 在 commit 成功后才执行。push 失败不回滚已创建 commit；operation 终态固定为 `state=partial`，保留 `operation.result` 中的 commit，设置 `operation.error.code=git_commit_created_push_failed`，并以 `recovery.kind=retry` 引导单独重试 push。
- 输出 `signed` 表示 Git 报告或调用配置决定的签名意图；无法验证签名时不得声称已验证。

成功 `operation.result`：

```json
{
  "hash": "abcdef0123456789abcdef0123456789abcdef01",
  "short_hash": "abcdef0",
  "subject": "feat(vcs): wire shared capability",
  "amended": false,
  "signing_mode": "git_config",
  "signed": true,
  "hook_output": null,
  "push": {
    "attempted": false,
    "succeeded": false,
    "remote": null,
    "branch": null,
    "error": null
  },
  "state_revision": "gitrev_01JABCDEF-NEXT"
}
```

### 7.6 `git_fetch`

请求：

```json
{
  "schema_version": 1,
  "repository": "C:/work/Kite",
  "remote": "origin",
  "all_remotes": false,
  "prune": true,
  "include_tags": false,
  "wait_ms": 0,
  "operation_timeout_ms": 1800000
}
```

规则：

- `remote` 与 `all_remotes=true` 互斥。
- 未指定 remote 且 `all_remotes=false` 时，Core 可使用仓库默认 fetch 行为；结果必须回显实际 remote 列表。
- fetch 不改变 worktree 或 index；它写 remote-tracking refs。
- 认证失败返回 `git_authentication_required`；取消返回 `vcs_cancelled`。
- 自动 fetch 只能使用本 capability 的只读/无交互配置模式，不得弹凭据窗口，也不得自动 pull。

成功 `operation.result`：

```json
{
  "remotes": ["origin"],
  "updated_refs": ["refs/remotes/origin/main"],
  "pruned_refs": [],
  "tags_updated": 0,
  "credential_used": false,
  "state_revision": "gitrev_01JABCDEF-NEXT"
}
```

### 7.7 `git_pull`

请求：

```json
{
  "schema_version": 1,
  "repository": "C:/work/Kite",
  "strategy": "rebase",
  "auto_stash": true,
  "remote": "origin",
  "branch": "main",
  "expected_head_oid": "0123456789abcdef0123456789abcdef01234567",
  "wait_ms": 0,
  "operation_timeout_ms": 1800000
}
```

`strategy`：`merge`、`rebase`、`fast_forward_only`。

规则：

- 默认 `auto_stash=true`，与现有 Kite 行为一致。
- `auto_stash=false` 且 worktree 有已跟踪未提交更改时返回 `git_working_tree_dirty`，不得偷偷覆盖。
- 未指定 remote/branch 时遵循 Git upstream；无 upstream 返回 `git_upstream_missing`。
- `expected_head_oid` stale 时拒绝开始。
- auto-stash 保存的未跟踪项必须在 pull 后尝试恢复；恢复冲突返回 `state=partial`、保留 stash selector，并要求用户解决。
- 冲突后不得自动 abort 或选择 ours/theirs。
- `fast_forward_only` 无法快进时返回 `git_not_fast_forward`，worktree 与 HEAD 保持不变。

成功 `operation.result`：

```json
{
  "remote": "origin",
  "branch": "main",
  "strategy": "rebase",
  "old_head_oid": "0123456789abcdef0123456789abcdef01234567",
  "new_head_oid": "abcdef0123456789abcdef0123456789abcdef01",
  "fast_forward": false,
  "auto_stashed": true,
  "stash_restored": true,
  "conflicts": [],
  "state_revision": "gitrev_01JABCDEF-NEXT"
}
```

### 7.8 `git_push`

请求：

```json
{
  "schema_version": 1,
  "repository": "C:/work/Kite",
  "remote": "origin",
  "branch": "feature/vcs",
  "include_tags": false,
  "force_with_lease": false,
  "up_to_commit": null,
  "set_upstream": true,
  "expected_local_oid": "abcdef0123456789abcdef0123456789abcdef01",
  "wait_ms": 0,
  "operation_timeout_ms": 1800000
}
```

规则：

- 普通 push 和 force-with-lease 都需要 `ExecutionContext.confirmed=true`。
- 未指定 remote/branch 时使用 upstream、`origin` 或当前 branch；无法确定时返回 `git_upstream_missing` 或 `vcs_invalid_arguments`。
- `force_with_lease=true` 只能映射到 `--force-with-lease=<ref>`，禁止裸 `--force`。
- 受保护分支（`main`、`master`、`trunk`、`release/*`、`hotfix/*` 及 Kite 配置保护的 branch）禁止 force push。
- `up_to_commit` 只接受完整或可解析 object id；输出实际 source oid。
- push rejected 返回 `git_push_rejected`，并提供 merge/rebase 后重试的 recovery；不得自动改写历史。
- cancel 后 server 已接收但本地未确认时返回 `outcome_unknown=true`。

成功 `operation.result`：

```json
{
  "remote": "origin",
  "branch": "feature/vcs",
  "source_oid": "abcdef0123456789abcdef0123456789abcdef01",
  "remote_ref": "refs/heads/feature/vcs",
  "up_to_commit": null,
  "force_with_lease": false,
  "tags_pushed": [],
  "upstream_set": true,
  "outcome_unknown": false,
  "state_revision": "gitrev_01JABCDEF-NEXT"
}
```

### 7.9 `git_clean`

请求：

```json
{
  "schema_version": 1,
  "repository": "C:/work/Kite",
  "scope": {
    "kind": "directory",
    "path": "scratch"
  },
  "include_ignored": false,
  "wait_ms": 0,
  "operation_timeout_ms": 3600000
}
```

规则：

- 始终 destructive，必须确认。
- 只删除 `git stash` 或其他 Git 状态之外的未跟踪文件/目录；默认不删除 ignored、不进入嵌套 repository，不跟随 symlink/junction/reparse point。
- `include_ignored=true` 是额外危险选项，确认文本必须单独列出 ignored 范围。
- 执行前用 dry-run 生成候选清单并计算大小；输出 candidate/path 数量，不把未知的 ignored 目录静默递归。
- 不在 scope 中的未跟踪项不受影响。
- `git_clean` 与 `git.discard` 不同：它不还原已跟踪文件，也不改变 index。
- 取消后已删除项不可恢复；partial 必须列出实际删除路径。

成功 `operation.result`：

```json
{
  "scope": {
    "kind": "directory",
    "path": "scratch"
  },
  "deleted_paths": ["scratch/tmp.txt"],
  "deleted_files": 1,
  "deleted_directories": 0,
  "deleted_bytes": 42,
  "included_ignored": false,
  "state_revision": "gitrev_01JABCDEF-NEXT"
}
```

## 8. SVN capability Schema

### 8.1 `svn_status`

请求：

```json
{
  "schema_version": 1,
  "repository": "C:/work/legacy",
  "scope": {"kind": "repository"},
  "include_unversioned": true,
  "include_ignored": false,
  "include_externals": false
}
```

成功 `data`：

```json
{
  "schema_version": 1,
  "working_copy": {
    "root": "C:/work/legacy",
    "url": "file:///C:/svn/repos/legacy/trunk",
    "relative_url": "^/trunk",
    "revision": 101,
    "repository_uuid": "f0e1d2c3-b4a5-6978-8796-a5b4c3d2e1f0",
    "cleanup_required": false,
    "state_revision": "svnrev_01JABCDEF"
  },
  "changes": [
    {
      "path": "src/main.c",
      "item_status": "modified",
      "property_status": "none",
      "revision": 99,
      "conflicted": false,
      "missing": false,
      "obstructed": false,
      "switched": false,
      "lock": null
    },
    {
      "path": "src/new.c",
      "item_status": "unversioned",
      "property_status": "none",
      "revision": null,
      "conflicted": false,
      "missing": false,
      "obstructed": false,
      "switched": false,
      "lock": null
    }
  ],
  "counts": {
    "modified": 1,
    "added": 0,
    "deleted": 0,
    "replaced": 0,
    "conflicted": 0,
    "missing": 0,
    "obstructed": 0,
    "unversioned": 1,
    "ignored": 0,
    "external": 0
  },
  "warnings": []
}
```

稳定 `item_status`：

`none`、`modified`、`added`、`deleted`、`replaced`、`conflicted`、`unversioned`、`missing`、`obstructed`、`ignored`、`external`、`incomplete`。

稳定 `property_status`：

`none`、`modified`、`conflicted`。

规则：

- SVN 没有 index；不得返回 staged/unstaged 分组。
- `lock` 只包含 owner/comment/created_at/token_present；锁 token 原值不得进入输出。
- 只读取本地工作副本；remote check 属于 future capability，不在 status 中偷偷联网。
- `include_externals` 默认 false；external 根作为单项输出，不递归。

### 8.2 `svn_diff`

请求：

```json
{
  "schema_version": 1,
  "repository": "C:/work/legacy",
  "scope": {"kind": "paths", "paths": ["src/main.c"]},
  "compare": {
    "old": {"kind": "base"},
    "new": {"kind": "worktree"}
  },
  "ignore_whitespace": false,
  "include_properties": true,
  "max_bytes": 16777216,
  "max_lines": 20000,
  "wait_ms": 0
}
```

Revision selector：

```json
{"kind": "number", "value": 100}
```

```json
{"kind": "head"}
```

```json
{"kind": "base"}
```

```json
{"kind": "worktree"}
```

成功 `data` 与 Git diff 的 `files/hunks/totals` 形状一致，并增加 SVN property diff：

```json
{
  "schema_version": 1,
  "working_copy_root": "C:/work/legacy",
  "old": {"kind": "base", "revision": 99, "display": "BASE"},
  "new": {"kind": "worktree", "revision": null, "display": "Working copy"},
  "files": [
    {
      "path": "src/main.c",
      "old_path": null,
      "status": "modified",
      "binary": false,
      "truncated": false,
      "hunks": [],
      "property_changes": [
        {"name": "svn:eol-style", "old_value": null, "new_value": "native"}
      ]
    }
  ],
  "totals": {
    "files": 1,
    "added_lines": 0,
    "removed_lines": 0,
    "binary_files": 0,
    "truncated": false
  },
  "warnings": []
}
```

规则：

- `compare.old` 与 `new` 必须组成合法 SVN revision 范围；同一 endpoint 返回空 diff。
- binary 文件只返回元数据，不返回正文。
- 不自动 resolve property conflict。
- `svn_diff` 不修改 working copy。

### 8.3 `svn_history`

请求：

```json
{
  "schema_version": 1,
  "repository": "C:/work/legacy",
  "scope": {"kind": "directory", "path": "src"},
  "revision_range": {
    "from": 1,
    "to": 101
  },
  "author": null,
  "limit": 100,
  "cursor": null,
  "include_changed_paths": true,
  "wait_ms": 0
}
```

成功 `data`：

```json
{
  "schema_version": 1,
  "working_copy_root": "C:/work/legacy",
  "url": "file:///C:/svn/repos/legacy/trunk",
  "latest_revision": 101,
  "revisions": [
    {
      "revision": 101,
      "author": "dev",
      "committed_at_unix_ms": 1764552000000,
      "message": "feat: update main",
      "changed_paths": [
        {
          "action": "modified",
          "kind": "file",
          "path": "/trunk/src/main.c",
          "copy_from_path": null,
          "copy_from_revision": null
        }
      ]
    }
  ],
  "has_more": false,
  "next_cursor": null
}
```

规则：

- cursor 绑定 URL、scope、revision range 和 latest revision；新提交或 ranges 变化时返回 `vcs_cursor_stale`。
- `limit` 默认 100，最大 1,000。
- `include_changed_paths=false` 可以减少输出，但仍保留 revision/message。
- 路径 scope 不改变 revision 的 repository URL 身份。

### 8.4 `svn_add`

请求：

```json
{
  "schema_version": 1,
  "repository": "C:/work/legacy",
  "scope": {"kind": "paths", "paths": ["src/new.c"]},
  "depth": "infinity",
  "no_ignore": false,
  "force": false,
  "wait_ms": 0,
  "operation_timeout_ms": 600000
}
```

规则：

- 只调度新增，不创建 Git 式 index，也不只暂存文件内容的某一部分。
- 已是版本化项时 Core 可以返回成功 no-op，或明确 warning，不得重复调度。
- `no_ignore=true` 只允许显式用户操作；默认尊重 `svn:ignore`。
- `force=true` 不能用于绕过 blocked/missing 状态，需先 `svn_status`。

成功 `operation.result`：

```json
{
  "scheduled_paths": ["src/new.c"],
  "already_versioned": [],
  "skipped_ignored": [],
  "state_revision": "svnrev_01JABCDEF-NEXT"
}
```

### 8.5 `svn_revert`

请求：

```json
{
  "schema_version": 1,
  "repository": "C:/work/legacy",
  "scope": {"kind": "paths", "paths": ["src/main.c"]},
  "depth": "infinity",
  "wait_ms": 0,
  "operation_timeout_ms": 600000
}
```

规则：

- 必须确认；会丢弃 working copy 内容并取消未提交调度。
- `depth=infinity` 只作用于已选 scope，Core 仍校验每一条路径。
- revert 不删除 unversioned 文件；如果目标是 unversioned，返回 `svn_not_versioned` 而不是扩展为文件删除。
- 逐路径结果必须准确；取消不承诺回滚已 revert 的路径。

成功 `operation.result`：

```json
{
  "reverted_paths": ["src/main.c"],
  "unscheduled_paths": [],
  "conflicted_paths_resolved": 0,
  "state_revision": "svnrev_01JABCDEF-NEXT"
}
```

### 8.6 `svn_commit`

请求：

```json
{
  "schema_version": 1,
  "repository": "C:/work/legacy",
  "scope": {"kind": "paths", "paths": ["src/main.c", "src/new.c"]},
  "message": "fix: update legacy source",
  "expected_working_copy_revision": 101,
  "include_unversioned": false,
  "wait_ms": 0,
  "operation_timeout_ms": 1800000
}
```

规则：

- 必须确认；这是远程仓库写入。
- scope.paths 是本次提交的精确路径集合，不自动提交未列出的修改。
- `include_unversioned=true` 不能绕过 `svn_add`；Core 必须拒绝或先返回 `svn_not_versioned`。
- out-of-date、conflict、locked by another user 或 cleanup-required 时不得提交。
- 成功结果必须返回新 revision、提交 URL 和实际提交路径。网络断开导致结果未知时返回 `outcome_unknown=true`，不要自动重试。

成功 `operation.result`：

```json
{
  "revision": 102,
  "url": "file:///C:/svn/repos/legacy/trunk",
  "committed_paths": ["src/main.c", "src/new.c"],
  "outcome_unknown": false,
  "state_revision": "svnrev_01JABCDEF-NEXT"
}
```

### 8.7 `svn_update`

请求：

```json
{
  "schema_version": 1,
  "repository": "C:/work/legacy",
  "scope": {"kind": "repository"},
  "revision": {"kind": "head"},
  "depth": "infinity",
  "ignore_externals": true,
  "force": false,
  "conflict_policy": "postpone",
  "wait_ms": 0,
  "operation_timeout_ms": 1800000
}
```

`conflict_policy` 首版只允许 `postpone`。自动选择 mine/theirs 属于后续独立能力。

规则：

- 既 fetch 又 merge，没有 fetch-only 变体。
- 发生 item/property/tree conflict 返回 `state=partial` 或 `svn_conflict`，保留冲突标记和部分更新 revision。
- `force=true` 只能解决 obstructed/unversioned 冲突的显式用户意图，不能静默覆盖未确认内容。
- externals 默认忽略；启用时必须单独确认其网络/路径范围。
- cancel 后先刷新 status；必要时调用 `svn_cleanup`。

成功 `operation.result`：

```json
{
  "old_revision": 99,
  "new_revision": 101,
  "updated_paths": ["src/main.c"],
  "added_paths": [],
  "deleted_paths": [],
  "conflicted_paths": [],
  "skipped_paths": [],
  "state_revision": "svnrev_01JABCDEF-NEXT"
}
```

### 8.8 `svn_cleanup`

请求：

```json
{
  "schema_version": 1,
  "repository": "C:/work/legacy",
  "remove_unversioned": false,
  "remove_ignored": false,
  "fix_recorded_timestamps": false,
  "vacuum_pristines": false,
  "wait_ms": 0,
  "operation_timeout_ms": 600000
}
```

规则：

- 默认只清理 working copy 事务/锁，不删除用户文件。
- `remove_unversioned` 和 `remove_ignored` 首版必须保持 false；否则应使用未来单独的文件删除能力，避免把 cleanup 变成 clean。
- 清理成功后返回清理前后可操作状态和发现的锁数量。

成功 `operation.result`：

```json
{
  "cleaned": true,
  "locks_removed": 0,
  "unversioned_removed": 0,
  "state_revision": "svnrev_01JABCDEF-NEXT"
}
```

### 8.9 `svn_lock` / `svn_unlock`

`svn_lock` 请求：

```json
{
  "schema_version": 1,
  "repository": "C:/work/legacy",
  "scope": {"kind": "paths", "paths": ["assets/logo.psd"]},
  "comment": "editing binary asset",
  "steal": false,
  "wait_ms": 0,
  "operation_timeout_ms": 600000
}
```

`svn_unlock` 请求：

```json
{
  "schema_version": 1,
  "repository": "C:/work/legacy",
  "scope": {"kind": "paths", "paths": ["assets/logo.psd"]},
  "break_lock": false,
  "wait_ms": 0,
  "operation_timeout_ms": 600000
}
```

规则：

- `steal=true` 或 `break_lock=true` 必须确认。
- 锁定不是本地副作用；需要网络 access，必须返回 auth/network 的稳定错误。
- 只返回 lock 摘要，不返回 token 原值。
- 已由当前用户持有同一锁时返回成功 no-op；由其他用户持有时返回 `svn_locked`。

成功 `operation.result`：

```json
{
  "locked_paths": ["assets/logo.psd"],
  "unlocked_paths": [],
  "stolen_paths": [],
  "state_revision": "svnrev_01JABCDEF-NEXT"
}
```

## 9. 共用 operation capability Schema

### 9.1 `vcs_operation_status`

请求：

```json
{
  "operation_id": "vcop_01JABCDEF0123456789012345",
  "after_event_seq": 0,
  "wait_ms": 0,
  "include_events": true
}
```

规则：

- 返回第 6.2 节 operation envelope。
- operation 已失败时，status 查询本身仍成功；调用方读取 `operation.state` 与 `operation.error`。
- `wait_ms` 最大 30,000；等待超时返回当前 snapshot。
- 未知或过期 operation 返回 `vcs_operation_not_found`。
- 只读模式允许调用。

### 9.2 `vcs_operation_cancel`

请求：

```json
{
  "operation_id": "vcop_01JABCDEF0123456789012345",
  "reason": "user requested cancellation",
  "wait_ms": 5000
}
```

返回完整 operation envelope，并叠加以下 cancel 字段：

```json
{
  "operation": {
    "operation_id": "vcop_01JABCDEF0123456789012345",
    "state": "cancelling",
    "cancel_requested": true
  },
  "cancel_result": "requested",
  "already_terminal": false
}
```

`cancel_result`：

- `requested`
- `already_cancelling`
- `already_terminal`

规则：

- 首次受理取消返回 `CoreResult.changed=true`；重复 cancel 或已终态返回 `false`。
- cancel 不删除 worktree 文件、不 abort merge/rebase、不回滚 commit。恢复动作由 operation `recovery` 给出。
- operation 已成功时 cancel 返回原终态，不制造 cancelled 状态。
- `--read-only` 拒绝调用 cancel。

## 10. 稳定错误码与恢复建议

错误使用现有 `CoreError { kind, code, message, retryable, recovery, details }`。`code` 稳定；`message` 与 `recovery` 可以本地化，但 UI 不得基于 message 分支。

### 10.1 公共错误

| Code | CoreErrorKind | CLI exit | retryable | 恢复建议 |
| --- | --- | ---: | --- | --- |
| `invalid_arguments` | InvalidInput | 2 | 否 | 修正字段、枚举或范围 |
| `vcs_internal_error` | Internal | 1 | 否 | 收集 trace_id/operation_id 并报告缺陷 |
| `read_only_mode` | Forbidden | 3 | 否 | 移除只读模式并获得写授权 |
| `confirmation_required` | Forbidden | 3 | 否 | 展示风险后以 `confirmed=true` 重试 |
| `idempotency_conflict` | Conflict | 5 | 否 | 使用新 key，或用同一 key 发送完全相同请求 |
| `vcs_tool_not_installed` | External | 6 | 是 | 安装 Git/SVN 并确保在 PATH 中 |
| `vcs_version_unsupported` | External | 6 | 是 | 升级 Git/SVN 到受支持版本 |
| `vcs_path_not_found` | NotFound | 4 | 否 | 刷新目录或选择存在的路径 |
| `vcs_not_repository` | NotFound | 4 | 否 | 选择 Git/SVN 工作区内部路径 |
| `vcs_invalid_repository_path` | InvalidInput | 2 | 否 | 不要选择 metadata、bare 或非 worktree 路径 |
| `vcs_multiple_repositories` | Conflict | 5 | 否 | 拆分请求，一次只操作一个仓库 |
| `vcs_path_outside_repository` | InvalidInput | 2 | 否 | 使用仓库相对 scope |
| `vcs_invalid_path` | InvalidInput | 2 | 否 | 移除 `..`、NUL、绝对 path 或非法组件 |
| `vcs_path_not_utf8` | InvalidInput | 2 | 否 | 规范化为 UTF-8 路径或改用平台支持的路径入口 |
| `vcs_scope_empty` | InvalidInput | 2 | 否 | 提供非空 scope |
| `vcs_state_stale` | Conflict | 5 | 是 | 重新读取 status/diff 后重试 |
| `vcs_cursor_stale` | Conflict | 5 | 是 | 丢弃旧 cursor，从第一页重新读取 |
| `repository_busy` | Conflict | 5 | 是 | 等待其他 Git/SVN 进程完成 |
| `repository_locked` | Conflict | 5 | 是 | 关闭占用进程；不要盲目删除 lock 文件 |
| `vcs_operation_not_found` | NotFound | 4 | 否 | 检查 operation_id 或确认保留期 |
| `vcs_operation_not_cancellable` | Conflict | 5 | 否 | 等待当前不可中断步骤结束 |
| `vcs_timeout` | Timeout | 7 | 是 | 增加 operation timeout 或缩小 scope |
| `vcs_cancelled` | Cancelled | 130 | 是 | 根据 partial/recovery 决定刷新或重试 |
| `vcs_io_error` | External | 6 | 是 | 检查磁盘、权限、文件锁和网络挂载 |
| `vcs_output_limit_exceeded` | External | 6 | 是 | 缩小 scope 或降低输出；避免完整诊断倾倒 |
| `vcs_network_unreachable` | External | 6 | 是 | 检查网络、代理和 remote URL |
| `vcs_authentication_required` | Forbidden | 3 | 是 | 配置 credential helper、SSH agent 或签名 agent |
| `vcs_credential_cancelled` | Cancelled | 130 | 是 | 重新发起并在需要时提供凭据 |
| `vcs_outcome_unknown` | External | 6 | 否 | 先刷新远端/仓库状态，确认已发生副作用后再重试 |

### 10.2 Git 错误

| Code | CoreErrorKind | CLI exit | retryable | 恢复建议 |
| --- | --- | ---: | --- | --- |
| `git_working_tree_dirty` | Conflict | 5 | 是 | 提交、stash 或启用 auto-stash 后重试 |
| `git_identity_missing` | PreconditionFailed | 5 | 否 | 配置 `user.name` 和 `user.email` |
| `git_nothing_staged` | InvalidInput | 2 | 否 | 先暂存内容 |
| `git_nothing_to_commit` | Conflict | 5 | 否 | 刷新 status；无变化时结束 |
| `git_conflict_unresolved` | Conflict | 5 | 否 | 解决全部 unmerged path 后重试 |
| `git_selection_empty` | InvalidInput | 2 | 否 | 选择至少一个 hunk/line |
| `git_selection_stale` | Conflict | 5 | 是 | 重新读取 diff 并重新选择 |
| `git_partial_selection_unsupported` | InvalidInput | 2 | 否 | 对当前文件使用整文件操作 |
| `git_hook_failed` | External | 6 | 是 | 查看 hook 输出并修复 hook 条件 |
| `git_signing_failed` | External | 6 | 是 | 修复 GPG/SSH signing/key 配置 |
| `git_commit_created_push_failed` | External | 6 | 是 | 保留 commit；修复 push 原因或重试 push |
| `git_remote_not_found` | NotFound | 4 | 否 | 选择已配置 remote |
| `git_upstream_missing` | NotFound | 4 | 否 | 设置 upstream 或显式 remote/branch |
| `git_push_rejected` | Conflict | 5 | 是 | fetch 后 merge/rebase，再重试 push |
| `git_protected_branch` | Forbidden | 3 | 否 | 取消 force push；改用未受保护分支 |
| `git_not_fast_forward` | Conflict | 5 | 是 | 选择 merge/rebase，或撤销本地冲突提交 |
| `git_force_with_lease_stale` | Conflict | 5 | 是 | fetch 并重新审核 force-with-lease 目标 |
| `git_clean_unsafe_target` | InvalidInput | 2 | 否 | 选择仓库内部普通路径，避免链接/根目录 |

### 10.3 SVN 错误

| Code | CoreErrorKind | CLI exit | retryable | 恢复建议 |
| --- | --- | ---: | --- | --- |
| `svn_not_versioned` | NotFound | 4 | 否 | 确认路径已版本化，或先执行 `svn_add` |
| `svn_cleanup_required` | Conflict | 5 | 是 | 执行 `svn_cleanup` 后重试 |
| `svn_out_of_date` | Conflict | 5 | 是 | `svn_update` 后重新审核提交 |
| `svn_conflict` | Conflict | 5 | 否 | 解决 item/property/tree conflict 后重试 |
| `svn_locked` | Conflict | 5 | 是 | 等待锁释放，或明确 break lock |
| `svn_locked_local` | Conflict | 5 | 是 | 运行 `svn_cleanup`，检查其他 SVN 进程 |
| `svn_obstructed` | Conflict | 5 | 是 | 清理阻塞路径后重试 |
| `svn_commit_rejected` | Conflict | 5 | 是 | 更新工作副本并重新提交 |
| `svn_authentication_required` | Forbidden | 3 | 是 | 配置 SVN 凭据/客户端配置 |
| `svn_url_mismatch` | Conflict | 5 | 否 | 刷新 working copy 或选择正确仓库 |
| `svn_property_conflict` | Conflict | 5 | 否 | 解决 property conflict 后重试 |
| `svn_incomplete_working_copy` | Conflict | 5 | 是 | 更新/清理 working copy 后重试 |

### 10.4 错误恢复规则

- operation 启动后的业务失败通过 `operation.error` 表达；`vcs_operation_status` 查询本身仍成功。
- 直接返回的 CoreError 用于启动前参数/仓库/确认/权限错误，以及同步能力失败。
- `git_push`、`svn_commit`、`git_clean` 的未知结果必须以 `vcs_outcome_unknown` 或 `operation.result.outcome_unknown=true` 明确呈现。
- 原始 stderr 只放入有界 `details.command_output`，不把平台文本映射为业务 code。
- UI 恢复按钮必须使用 `recovery.kind`，不得推断“重试一定安全”。

## 11. CLI 契约与示例

### 11.1 命令形态

通用基线始终是：

```bash
kite-cli call git_status --args '{"repository":"C:/work/Kite"}'
```

友好子命令只做参数适配、等待和退出码映射：

```text
kite-cli git status <repository> [--path PATH]... [--include-ignored]
kite-cli git diff <repository> [--path PATH]... [--staged|--unstaged] [--old REV --new ENDPOINT]
kite-cli git history <repository> [--path PATH] [--limit N] [--cursor CURSOR]
kite-cli git stage <repository> --path PATH [--lines JSON]
kite-cli git unstage <repository> --path PATH [--lines JSON]
kite-cli git commit <repository> --message TEXT [--amend] [--signoff]
kite-cli git fetch <repository> [--remote NAME|--all-remotes] [--prune] [--no-wait]
kite-cli git pull <repository> [--strategy merge|rebase|fast-forward-only] [--no-auto-stash]
kite-cli git push <repository> [--remote NAME] [--branch NAME] [--force-with-lease]
kite-cli git clean <repository> [--path PATH]... [--include-ignored]

kite-cli svn status <working-copy> [--path PATH]...
kite-cli svn diff <working-copy> [--path PATH]... [--revision N]
kite-cli svn history <working-copy> [--path PATH] [--limit N]
kite-cli svn add <working-copy> --path PATH
kite-cli svn revert <working-copy> --path PATH
kite-cli svn commit <working-copy> --path PATH --message TEXT
kite-cli svn update <working-copy> [--revision N]
kite-cli svn cleanup <working-copy>
kite-cli svn lock <working-copy> --path PATH
kite-cli svn unlock <working-copy> --path PATH

kite-cli vcs status <operation-id> [--after-event-seq N] [--wait-ms N]
kite-cli vcs cancel <operation-id> [--wait-ms N]
```

CLI 必须：

- 只调用 Core API，不直接调用 `src/vcs.rs`、`src/git*` 或 SVN 命令。
- stdout 只写 JSON 成功结果、progress snapshot 或最终 snapshot。
- stderr 只写结构化错误和诊断。
- 使用 [Core API 与多端外壳](core-api.md) 的退出码映射。
- 一次性命令默认等待 operation 终态；`--no-wait` 成功受理返回 0。
- 操作失败时保留 operation_id 与结构化错误；除非调用方要求 quiet，否则不丢掉失败上下文。

### 11.2 只读成功

```bash
kite-cli --read-only git status C:/work/Kite --path src --path README.md
```

stdout 示例：

```json
{
  "trace_id": "cli-vcs-001",
  "data": {
    "schema_version": 1,
    "repository": {
      "vcs": "git",
      "root": "C:/work/Kite",
      "work_tree": "C:/work/Kite",
      "metadata_dir": "C:/work/Kite/.git",
      "common_dir": "C:/work/Kite/.git",
      "worktree_kind": "main",
      "worktree_id": "main",
      "head": {
        "kind": "branch",
        "name": "main",
        "oid": "0123456789abcdef0123456789abcdef01234567",
        "short_oid": "0123456"
      },
      "upstream": "origin/main",
      "ahead": 0,
      "behind": 0,
      "operation": null,
      "state_revision": "gitrev_01JABCDEF"
    },
    "changes": {
      "staged": [],
      "unstaged": [],
      "untracked": [],
      "conflicted": [],
      "ignored": []
    },
    "counts": {
      "staged": 0,
      "unstaged": 0,
      "untracked": 0,
      "conflicted": 0,
      "ignored": 0
    },
    "conflicts": [],
    "warnings": []
  },
  "state": null,
  "changed": false,
  "idempotent_replay": false,
  "recovery_point": null
}
```

### 11.3 Diff 与 history

```bash
kite-cli --read-only git diff C:/work/Kite --path src/core_api.rs --unstaged
kite-cli --read-only git history C:/work/Kite --path src --limit 200
kite-cli --read-only svn history C:/work/legacy --path src --limit 100
```

### 11.4 Stage、unstage 与 commit

```bash
kite-cli git stage C:/work/Kite --path src/core_api.rs \
  --lines '[{"hunk_index":0,"old_line":null,"new_line":11}]'

kite-cli git unstage C:/work/Kite --path src/core_api.rs

kite-cli --confirm git commit C:/work/Kite \
  --message "feat(vcs): wire shared capability" \
  --amend
```

普通 commit 不需要 `--confirm`；`--amend` 需要。缺少确认时 exit 3，stderr.code=`confirmation_required`。

### 11.5 Fetch、pull 与 push

```bash
kite-cli git fetch C:/work/Kite --remote origin --prune
kite-cli git pull C:/work/Kite --strategy rebase

kite-cli --confirm git push C:/work/Kite \
  --remote origin \
  --branch feature/vcs
```

push 缺少确认：

```bash
kite-cli git push C:/work/Kite --remote origin --branch feature/vcs
# exit: 3
```

stderr：

```json
{
  "kind": "Forbidden",
  "code": "confirmation_required",
  "message": "Pushing changes requires explicit confirmation.",
  "retryable": false,
  "recovery": "Review the target remote and branch, then retry with confirmed=true.",
  "details": {
    "capability": "git_push",
    "remote": "origin",
    "branch": "feature/vcs"
  }
}
```

### 11.6 Destructive clean

```bash
kite-cli --confirm git clean C:/work/Kite --path scratch
```

只读模式拒绝：

```bash
kite-cli --read-only git clean C:/work/Kite --path scratch
# exit: 3
```

stderr.code=`read_only_mode`。

### 11.7 Push rejected

```bash
kite-cli --confirm git push C:/work/Kite --remote origin --branch feature/vcs
# exit: 5
```

stderr：

```json
{
  "kind": "Conflict",
  "code": "git_push_rejected",
  "message": "The remote rejected the push.",
  "retryable": true,
  "recovery": "Fetch and integrate the remote changes, then push again.",
  "details": {
    "capability": "git_push",
    "remote": "origin",
    "branch": "feature/vcs"
  }
}
```

### 11.8 SVN 示例

```bash
kite-cli --read-only svn status C:/work/legacy --path src
kite-cli --read-only svn diff C:/work/legacy --path src/main.c
kite-cli svn add C:/work/legacy --path src/new.c
kite-cli svn update C:/work/legacy
kite-cli --confirm svn revert C:/work/legacy --path src/main.c
kite-cli --confirm svn commit C:/work/legacy \
  --path src/main.c --path src/new.c \
  --message "fix: update legacy source"
kite-cli svn cleanup C:/work/legacy
kite-cli svn lock C:/work/legacy --path assets/logo.psd
kite-cli --confirm svn unlock C:/work/legacy --path assets/logo.psd --break-lock
```

### 11.9 取消与事件

跨进程一次性 CLI 不承诺能取消另一个进程的 operation。需要启动、观察和取消时使用同一 `kite-cli batch`：

```jsonl
{"tool":"git_pull","arguments":{"schema_version":1,"repository":"C:/work/Kite","strategy":"merge","auto_stash":true,"wait_ms":0,"operation_timeout_ms":1800000},"context":{"idempotencyKey":"pull-demo-1"}}
{"tool":"vcs_operation_status","arguments":{"operation_id":"vcop_demo","after_event_seq":0,"wait_ms":30000,"include_events":true}}
{"tool":"vcs_operation_cancel","arguments":{"operation_id":"vcop_demo","wait_ms":5000}}
```

取消受理不等于回滚。批量脚本必须读取 `operation.partial`、`operation.recovery` 和后续 `git_status`/`svn_status` 后决定下一步。

## 12. MCP 暴露期望

所有 capability 必须从同一个 `tool_specs()` 注册表自动出现在 MCP `tools/list`。MCP 不得维护第二份 Git/SVN 工具表。

| Tool | readOnlyHint | destructiveHint | idempotentHint | openWorldHint |
| --- | --- | --- | --- | --- |
| `git_status` | `true` | `false` | `true` | `false` |
| `git_diff` | `true` | `false` | `true` | `false` |
| `git_history` | `true` | `false` | `true` | `false` |
| `git_stage` | `false` | `false` | `true` | `false` |
| `git_unstage` | `false` | `false` | `true` | `false` |
| `git_commit` | `false` | `true` | `false` | `true` |
| `git_fetch` | `false` | `false` | `true` | `true` |
| `git_pull` | `false` | `false` | `false` | `true` |
| `git_push` | `false` | `true` | `false` | `true` |
| `git_clean` | `false` | `true` | `false` | `false` |
| `svn_status` | `true` | `false` | `true` | `false` |
| `svn_diff` | `true` | `false` | `true` | `true` |
| `svn_history` | `true` | `false` | `true` | `true` |
| `svn_add` | `false` | `false` | `true` | `false` |
| `svn_revert` | `false` | `true` | `true` | `false` |
| `svn_commit` | `false` | `true` | `false` | `true` |
| `svn_update` | `false` | `false` | `false` | `true` |
| `svn_cleanup` | `false` | `false` | `true` | `false` |
| `svn_lock` | `false` | `false` | `true` | `true` |
| `svn_unlock` | `false` | `true` | `true` | `true` |
| `vcs_operation_status` | `true` | `false` | `true` | `false` |
| `vcs_operation_cancel` | `false` | `false` | `true` | `false` |

说明：

- `git_commit` 的 `destructiveHint=true` 是因为 `amend=true` 可重写 HEAD；普通 commit 仍只在用户 action 下执行。缺少确认时只有 amend 分支失败。
- `git_fetch` / `git_pull` 的 `idempotentHint` 只表示调用方可用 idempotency key 安全重放请求；不表示 remote 状态永远相同。
- `svn_commit` 与 `git_push` 都写远程仓库，`destructiveHint=true` 并要求确认。
- `svn_revert` 与 `git_clean` 是本地不可撤销操作。

MCP 行为：

- `tools/list` 必须显示完整的封闭 `inputSchema`，`additionalProperties=false`。
- `kite-mcp --read-only` 不可被 `_meta` 覆盖；只读工具通过，写工具返回 `read_only_mode`。
- 需要确认的工具必须提供 `_meta.confirmed=true`；缺少时返回 `confirmation_required`。
- 写请求应携带 `_meta.idempotencyKey`。相同 key 的重放返回同一 operation/result。
- 启动长操作时 `isError=false`，`structuredContent` 放完整 operation envelope。
- `vcs_operation_status` 是长轮询接口；建议 `wait_ms=30000`，按 `next_event_seq` 读取增量 event。
- 有 MCP progress token 时，操作进度可以映射为 `notifications/progress`，但不得改变 operation snapshot 的事实。
- operation 终态失败使用 `structuredContent.operation.error`；只有协议/参数错误或无法查询 operation 才返回 `isError=true`。
- MCP 不新增 Git/SVN resources。snapshot 与 events 都从同一 operation registry 投影。
- 凭据、token、SSH passphrase、签名口令和 URL userinfo 不得出现在 MCP content、structuredContent、日志或 progress message 中。

## 13. TortoiseGit、TortoiseSVN 与外部 GUI 边界

TortoiseGit、TortoiseSVN、gitk、Fork、Sourcetree、GitHub Desktop、Visual Studio Git、TortoiseProc 兼容动作以及其他外部 GUI 不是 `git_*` / `svn_*` 的事实源、fallback 或依赖。

允许的边界：

- `open.in` / “在工具中打开”可以把当前仓库或文件交给外部程序。
- Windows 原生 shell 菜单可以保留 Tortoise 扩展，但其 action id 与呈现属于外部工具 shell 集成。
- macOS 可以通过 `open`、Services 或配置的外部工具启动同样程序。
- 外部程序的返回码、窗口状态、进度、日志和错误不映射为 Kite capability 结果。

禁止的边界：

- `git_history` 失败后不得回退到 TortoiseGitProc/gitk 才能算成功。
- `svn_history` 不得要求 TortoiseSVN。
- Git/SVN 状态、diff 或操作结果不得从外部 GUI 截图或窗口中读取。
- 外部 Git GUI 的安装与否不得改变 `git_status`、`git_diff`、`git_history`、`git_commit` 等能力的 Schema 或错误码。
- 外部工具不能绕过 Core API 执行 Kite 按钮所声明的业务动作。
- Tortoise 的 clean/revert/commit 菜单只能代表外部工具动作，不能被 Kite UI 用来实现同名能力。

现有 `open_vcs_log_window` 与 `TortoiseGitProc.exe`/`TortoiseProc.exe` 发现逻辑属于过渡 UI 集成。迁移后：

- Kite 自有 Log 使用 `git_history` / `svn_history`。
- “用 TortoiseGit 查看日志”是纯粹的 `open.in` action，不参与历史读取。
- 外部程序不可用时仅影响该 external action，不影响 Kite 历史能力。

## 14. Windows / macOS UI 映射

### 14.1 Action 映射

| UI action id / 入口 | Windows GPUI | macOS SwiftUI/AppKit | Canonical capability |
| --- | --- | --- | --- |
| 状态徽标、预览、菜单状态 | `load_vcs_snapshot`、`VcsMenuSnapshot` | `KiteColumnBrowser`、`KitePreviewPane`、context menu snapshot | `git_status` / `svn_status` |
| `git.diff` | 分栏菜单、Git Workspace 内置 Diff | `KiteDiffViewerWindow`、`KiteGitClientWindow` | `git_diff` |
| `git.log` | `src/git_log_window.rs` | `KiteGitLogWindow` | `git_history` |
| `git.add` | 右键菜单 / Git 变更视图 | `KiteContextMenu` / `KiteGitClientWindow` | `git_stage` |
| `git.unstage` | 右键菜单 / Git 变更视图 | `KiteContextMenu` / `KiteGitClientWindow` | `git_unstage` |
| `git.commit` | `src/git_commit_window.rs`、快速提交 | `KiteGitCommitSheet`、快速提交 | `git_commit` |
| `git.fetch-current` / `git.fetch-all` | 上下文菜单、Git 工具栏 | `KiteGitService.fetch` | `git_fetch` |
| `git.pull` | 上下文菜单、Git 工具栏 | `KiteGitService.pull` | `git_pull` |
| `git.push` | `open_git_push_dialog`、Git 工具栏 | `KiteGitPushView` / `KiteGitService.push` | `git_push` |
| `git.clean-untracked` | 上下文菜单确认后执行 | `KiteContextMenu` 确认后执行 | `git_clean` |
| `svn.update` | 上下文菜单 | `KiteContextMenu` | `svn_update` |
| `svn.add` | 上下文菜单 | `KiteContextMenu` | `svn_add` |
| `svn.commit` | 提交输入窗口 | `promptForCommitMessage` | `svn_commit` |
| `svn.diff` | 上下文菜单 | `KiteModel.openVcsDiff` | `svn_diff` |
| `svn.log` | 上下文菜单 | `KiteModel.openVcsLog` | `svn_history` |
| `svn.revert` | 确认后执行 | `KiteContextMenu` 确认后执行 | `svn_revert` |
| `svn.cleanup` | 上下文菜单 | `KiteContextMenu` | `svn_cleanup` |
| `svn.lock` / `svn.unlock` | 上下文菜单 | `KiteContextMenu` | `svn_lock` / `svn_unlock` |
| 操作状态、进度、取消 | 当前 Git progress monitor / status banner | 当前 `GitProgressMonitor` / progress UI | `vcs_operation_status` / `vcs_operation_cancel` |

`git.open-client`、窗口大小、菜单分组、图标、焦点、动画和平台确认 dialog 是 UI-only；它们不改变仓库语义。

### 14.2 Windows 迁移落点

当前直接路径：

- `src/app.rs::run_vcs_command`、`run_vcs_task`、`run_vcs_query_task`。
- `src/vcs.rs` 的 `run_vcs_operation`、`run_vcs_query`、`load_vcs_snapshot`。
- `src/git_client_window.rs`、`src/git_commit_window.rs`、`src/git_log_window.rs`。
- `src/git_changes.rs`、`src/git_ops.rs` 中的直接调用。
- `src/vcs_menu.rs` 中的仓库快照和 stale revision 校验。

迁移要求：

- 菜单只生成 capability request；所有写操作进入 `CoreClient`。
- 变更视图和 Diff 窗口消费 `git_status` / `git_diff` 返回的稳定选择键。
- Git progress monitor 替换为 `vcs_operation_status` 轮询/事件。
- SVN 菜单不得继续直接拼 `svn` 命令。
- UI 只保留展示状态与用户确认状态。

### 14.3 macOS 迁移落点

当前直接路径：

- `KiteContextMenu.swift` 的 `runVcsOperation`。
- `KiteGitService.swift` 的 fetch/pull/push/clone 和 FFI 调用。
- `KiteModel.swift` 的 `gitStageLines`、`gitUnstageLines`、`gitStagePaths`、`gitUnstagePaths`、`gitDiff`、`gitLogPage`、`runVcsOperation` 等。
- `KiteGitClientWindow.swift`、`KiteGitCommitSheet.swift`、`KiteGitLogWindow.swift`、`KiteDiffViewerWindow.swift`。

迁移要求：

- UniFFI 只暴露 capability request/envelope 和 typed DTO，不把 git CLI 输出形状直接泄露给 Swift。
- Swift 不实现 patch 生成、index 选择规则、SVN stage 假设或 push 安全规则。
- commit sheet 只负责 message/amend/signoff/signing 等输入与结果展示；身份、冲突和 staged validation 由 Core 返回。
- progress window/operation banner 只消费同一个 operation snapshot。
- 外部 Tortoise/gitk action 与 `git_history` 分离。

### 14.4 本批未迁移的现有 UI 动作

以下动作仍在迁移清单中，但不得因为 UI 可用就标记为能力完成：

- `git.discard`：后续独立 `git_discard`。
- Git reset、revert commit、cherry-pick、merge、rebase、stash。
- Git branch、remote 管理、tag、clone/init、worktree。
- SVN resolve、changelist、switch、merge。
- Tortoise/gitk 外部日志入口。

迁移期间这些路径必须记录在 UI boundary baseline 中，不能新增直接领域依赖。

## 15. 确定性临时仓库 fixture 矩阵

### 15.1 Fixture 原则

测试不得依赖用户现有仓库、用户 Git/SVN 配置、网络服务、Tortoise 或外部 GUI。

Git fixture：

- 每个测试创建独立临时目录。
- `git init -b main` 或显式建立固定 branch。
- 固定 `user.name=Kite Fixture`、`user.email=fixture@example.com`。
- 固定 author/committer date，例如 `2024-01-01T00:00:00Z`。
- 使用隔离 HOME/XDG 配置，设置 `core.autocrlf=false`、`commit.gpgsign=false`、`core.longpaths=true`（Windows）。
- 使用本地 bare repository 模拟 remote，通过 `file://` URL 或本地绝对路径访问。
- 测试推送拒绝时先推进 bare remote，再触发现有 push。
- 测试认证失败时使用一个不消耗真实凭据的受控 URL/在测试层注入 credential provider 失败，不使用真实站点。
- 所有命令 stdout/stderr 和 fixture manifest 保留规范化摘要，不保留随机路径/时间。

SVN fixture：

- 使用 `svnadmin create` 创建本地 repository。
- 使用 `file://` URL 创建 trunk/branches/tags。
- 固定 revision message、author、date；不依赖真实 SVN server。
- 使用隔离 SVN config/auth 目录。
- `svn status/diff/history` 和写操作都使用同一个 working copy fixture。
- 测试 lock 时使用第二个 working copy/user 视角；不要依赖在线主机。

环境缺失规则：

- fixture 需要的 Git/SVN 可执行文件必须在 CI 明确安装。
- 工具缺失导致 skip 时只能报告 `SKIPPED_ENVIRONMENT`，不能作为能力通过证据。
- Windows/macOS 必须分别跑同一 fixture manifest；平台路径差异通过 fixture adapter 处理，不复制业务断言。

### 15.2 Git fixture 场景

| # | Fixture | 初始状态 | 必测能力 | 期望 |
| ---: | --- | --- | --- | --- |
| G01 | `git-clean-root` | main、已提交文件、干净 worktree | `git_status` | 分支/HEAD/upstream/空 changes 准确 |
| G02 | `git-mixed-worktree` | 1 staged、1 unstaged、1 untracked、1 ignored | `git_status` | 四个组不混淆，counts 稳定 |
| G03 | `git-rename-delete` | rename、delete、copy | `git_status`、`git_diff` | `path`/`old_path` 与状态正确 |
| G04 | `git-conflict` | 两分支修改同一行并 merge 冲突 | `git_status`、`git_diff` | conflict 分组、无伪造 hunk、恢复建议正确 |
| G05 | `git-linked-worktree` | main + linked worktree 各自 index | `git_status`、`git_stage` | worktree_id/metadata_dir 独立，index 不串 |
| G06 | `git-nested-repositories` | 父仓库内嵌套 repo/submodule | `git_status` | 最近仓库解析；跨仓库请求失败 |
| G07 | `git-unborn-head` | 新 repo 尚无提交 | `git_status`、`git_diff` | unborn HEAD 明确，空树 diff 可用 |
| G08 | `git-merge-history` | 线性 + merge + branch refs | `git_history` | 提交顺序、parents、graph lane 稳定 |
| G09 | `git-history-pages` | 300+ 固定提交 | `git_history` | cursor 跨页无重复/丢项，stale cursor 报错 |
| G10 | `git-partial-selection` | 单文件多 hunk、多行修改 | `git_diff`、`git_stage`、`git_unstage` | token/行选择稳定，未选行不变 |
| G11 | `git-selection-conflict` | 打开 diff 后修改 worktree | `git_stage` | `git_selection_stale`，无副作用 |
| G12 | `git-binary-rename` | 二进制文件、rename | `git_diff`、`git_stage` | binary 只整文件操作，partial 拒绝 |
| G13 | `git-commit-hooks` | pre-commit 成功/失败 hook | `git_commit` | 成功/失败分类、输出有界 |
| G14 | `git-commit-signing` | 固定 signing 配置与失败 key | `git_commit` | 不伪装签名成功，错误可恢复 |
| G15 | `git-bare-remote` | local bare remote + tracking branch | `git_fetch`、`git_pull`、`git_push` | refs/worktree/remote 结果准确 |
| G16 | `git-pull-auto-stash` | dirty tracked + untracked | `git_pull` | auto-stash/restore，冲突时保留 stash |
| G17 | `git-push-rejected` | remote 先前进 | `git_push` | `git_push_rejected` + merge/rebase recovery |
| G18 | `git-protected-force` | main/release protected | `git_push` | force-with-lease 被拒绝；普通 push 不误判 |
| G19 | `git-clean-scope` | repo root、file scope、directory scope 未跟踪项 | `git_clean` | 只删除选中项，ignored 默认保留 |
| G20 | `git-clean-cancel` | 大量未跟踪项、可控 checkpoint | `git_clean` | cancelled/partial 准确，已删除项不可伪装回滚 |
| G21 | `git-operation-events` | 可控慢 fetch/push fixture | `vcs_operation_status` | progress 单调、phase/终态不丢、event cursor 正确 |
| G22 | `git-operation-timeout` | 可控慢网络/大 scope | 长操作 | state=`timed_out`，恢复建议正确 |
| G23 | `git-unicode-long-path` | Unicode 名称、长路径 | status/diff/stage | Windows/macOS 路径规则与 warning 稳定 |
| G24 | `git-non-utf8-path` | Unix 原始非 UTF-8 文件名 | status/diff | 不使整个仓库失败；使用 path token/明确 `vcs_path_not_utf8` |

### 15.3 SVN fixture 场景

| # | Fixture | 初始状态 | 必测能力 | 期望 |
| ---: | --- | --- | --- | --- |
| S01 | `svn-clean-working-copy` | trunk checkout、无修改 | `svn_status` | URL/revision/item status 准确 |
| S02 | `svn-mixed-status` | modified、added、deleted、unversioned、ignored、property changed | `svn_status` | item/property 分开，counts 稳定 |
| S03 | `svn-conflict` | 两个 working copy 修改同一文件后 update | `svn_update`、`svn_status` | conflict 保留，不自动 resolve |
| S04 | `svn-history` | 固定 revisions 与路径变化 | `svn_history` | revision、author、date、changed paths 准确 |
| S05 | `svn-history-pages` | 300+ revisions | `svn_history` | cursor 无重复/丢项，stale cursor 报错 |
| S06 | `svn-diff-revisions` | base/worktree/HEAD/revision range | `svn_diff` | endpoint、property diff、binary 行为稳定 |
| S07 | `svn-add-revert` | unversioned file/dir | `svn_add`、`svn_revert` | 调度/取消调度准确；revert 需确认 |
| S08 | `svn-commit` | 多条本地变更，仅选部分路径 | `svn_commit` | 只提交选中路径，返回新 revision |
| S09 | `svn-out-of-date` | commit 前 remote 已前进 | `svn_commit` | `svn_out_of_date`，不丢失本地修改 |
| S10 | `svn-cleanup-required` | 人为制造工作副本事务/锁状态 | `svn_cleanup` | 修复后 status 可用，不删除 unversioned |
| S11 | `svn-locks` | 两个凭据/working copy lock 同一路径 | `svn_lock`、`svn_unlock` | owner/lock/steal/break-lock 语义准确 |
| S12 | `svn-update-external` | 带 externals | `svn_update` | 默认忽略 external，显式选择时才更新 |
| S13 | `svn-operation-events` | 可控慢 update/commit | `vcs_operation_status` | revision/progress phase 与终态稳定 |
| S14 | `svn-auth-failure` | 受控失败 credential provider | `svn_update`/`svn_commit` | `svn_authentication_required`，无 secret 泄漏 |

### 15.4 横切 fixture

| # | Fixture / 测试 | 覆盖 |
| ---: | --- | --- |
| X01 | CLI 成功/错误/只读 | 每个 capability 的 stdout/stderr/exit code |
| X02 | Confirm | `git_commit amend`、`git_push`、`git_clean`、`svn_revert`、`svn_commit`、`svn_unlock break_lock` |
| X03 | Idempotency | 相同 key 返回同一 operation；不同参数返回 `idempotency_conflict` |
| X04 | Cancellation | status/events/cancel 竞争、终态不被覆盖 |
| X05 | MCP registry | tools/list Schema/annotations 与 Core snapshot 完全一致 |
| X06 | MCP call | 成功、错误、confirm、read-only、long poll |
| X07 | UI mapping | Windows/macOS action id 均映射到同一 capability |
| X08 | External tool isolation | 未安装 Tortoise/gitk 时核心能力全部通过 |
| X09 | Secret redaction | URL userinfo、token、passphrase、signing prompt 不出现在 stdout/events/console |
| X10 | Boundary gate | 迁移文件从 UI boundary baseline 中减少或保持，不新增直接依赖 |

## 16. Definition of Done

#290 只有同时满足以下条件才能关闭：

- [x] 规范 capability id、输入/输出、作用域、确认、幂等、事件和错误契约已定义。
- [x] TortoiseGit/TortoiseSVN/外部 GUI 边界已定义。
- [x] Windows/macOS UI action 到 capability 的映射已定义。
- [x] Git/SVN 临时 fixture 矩阵和外部工具隔离要求已定义。
- [x] 所有 capability 进入统一 `tool_specs()` 注册表，Schema 为封闭 object。
- [x] `CORE_API_CONTRACT_VERSION` 和 committed snapshot 按注册表变更更新（版本 6）。
- [x] `kite-cli` 在无 UI 环境完成首片 Git/SVN 成功路径，并覆盖只读、确认、结构化错误、operation snapshot/events 与幂等。
- [x] `git_status` 正确区分 repository/worktree/index/scope；linked worktree 路径解析复用 Git worktree 根。
- [ ] `git_diff`/`git_history` cursor 与 selection token stale 校验通过。
- [ ] `git_stage`/`git_unstage` 文件、目录、hunk、行级选择回归通过；二进制/rename 限制符合契约。
- [ ] `git_commit` 覆盖普通、amend、hook、signing、identity、冲突和可选 push。
- [x] `git_fetch`/`git_pull`/`git_push` 使用本地 bare remote fixture 通过；push/clean/amend 确认由 Core 强制。
- [x] `git_clean` 在 directory scope fixture 中不删除 scope 外项，ignored 默认保留，取消路径返回 partial。
- [ ] `svn_status/diff/history` 覆盖 item/property status、revision、URL、cursor 和 conflict。
- [ ] `svn_add/revert/commit/update/cleanup/lock/unlock` 覆盖本地 SVN repository fixture 和确认/错误路径。
- [x] operation registry 提供稳定 operation id、progress、phase、events、timeout、cancel、partial 和 recovery。
- [x] `kite-mcp tools/list` / `tools/call` 从同一 registry 暴露全部工具，annotations/structuredContent 行为一致。
- [ ] Windows GPUI 和 macOS SwiftUI 的覆盖动作都调用同一 capability，不再直接拼 Git/SVN 命令或复制状态机。
- [ ] UI boundary baseline 中相应 `git_*`、`vcs` 直接依赖已移除；未迁移动作仍保持显式基线。
- [x] TortoiseGit/TortoiseSVN/gitk/Fork 等外部 GUI 不参与能力主路径；核心 fixture 不依赖它们。
- [ ] Windows/macOS 双平台 CI 运行确定性 fixture；缺工具不得以 skip 冒充通过。
- [x] 能力迁移矩阵已更新为 Core/CLI/MCP 首片已实现，UI 迁移待 P4，并链接本文件。

## 17. 非目标

首版明确不做：

- 将 TortoiseGit、TortoiseSVN、gitk、Fork 或其他外部 GUI 作为能力实现、fallback 或测试 oracle。
- 为 SVN 伪造 Git index 语义或 `svn_stage`/`svn_push` 等不存在的概念。
- 用 `git_clean` 代替已跟踪文件 discard/revert，或用 `svn_cleanup` 删除未版本化文件。
- 自动 resolve Git/SVN 冲突、自动 abort merge/rebase、自动 stash pop 冲突恢复。
- 在 P2.4 内迁移 branch、remote CRUD、tag、stash、reset、revert commit、cherry-pick、rebase、merge editor、blame、submodule 管理、clone/init、worktree 创建。
- 跨进程 operation 恢复、daemon 化的 VCS 后台服务、重启后继续运行中的 fetch/pull/push。
- 把凭据、token、SSH passphrase、签名口令写入设置、日志、session、fixture manifest 或 MCP 输出。
- 让 CLI 交互式弹凭据。CLI 必须依赖 credential helper、SSH agent、签名 agent 或失败并给出稳定恢复建议。
- 任意 Git external diff/textconv、外部 patch 程序或 shell hook 替代 Core diff/patch 构造。
- 无上限返回完整 Git/SVN 输出；大 diff/大 history 必须分页或截断。
- 在纯 UI 中实现仓库发现、status 解析、index 规则、SVN item/property 状态、进度或取消状态机。
- 在双平台 UI 迁移和 fixture 证据完成前关闭 #290 或宣称 Git/SVN 能力已迁移。

## 18. 实施拆分建议

后续实现按垂直切片推进，每个 PR 都先通过 Core/CLI/fixture，再接 UI：

1. **P2.4a 只读闭环**：shared registry、operation/error DTO、`git_status`、`git_diff`、`git_history`、`svn_status`、`svn_diff`、`svn_history`。
2. **P2.4b Git index 与提交**：selection token、stage/unstage 整路径/hunk/行、commit state/commit、identity/conflict/hook/signing fixtures。
3. **P2.4c Git 同步与清理**：本地 bare remote、fetch/pull/push/progress/cancel/unknown outcome、clean preflight/partial。
4. **P2.4d SVN 写操作**：add/revert/commit/update/cleanup/lock/unlock、property conflict、cleanup-required 和 auth fixtures。
5. **P2.4e CLI/MCP**：所有 friendly subcommand、generic `call`、annotations、long poll、confirm/read-only/idempotency 回归。
6. **P2.4f 双平台 UI**：Windows `CoreClient`、macOS FFI capability client、progress/cancel 面板、context menu/action 映射，收缩 UI boundary baseline。
7. **P2.4g 验收**：Windows/macOS fixture、无外部 GUI 环境、能力迁移矩阵和 #290 checklist。

任何新增 Git/SVN 动作不得先写 UI 再补 Core。若必须临时例外，只能进入 UI-only/external tool 边界，不得声明为 Kite 已迁移业务能力。
