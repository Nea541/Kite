# Kite 文件操作能力契约

- 状态：P2.1 Core API/CLI/MCP 已实现；Windows/macOS UI 迁移待后续
- 父任务：[Issue #275](https://github.com/wyz541/Kite/issues/275)
- 能力实现：[Issue #279](https://github.com/wyz541/Kite/issues/279)
- 任务模型来源：[Issue #242](https://github.com/wyz541/Kite/issues/242)
- 上位约束：[能力契约与 CLI 验收](capability-contract.md)
- 相关文档：[Core API](core-api.md)、[跨平台架构](platforms.md)、[文件操作任务矩阵](file-operations.md)

## 结论

文件复制、移动、删除、重命名以及任务状态/取消必须收敛为同一组 UI 无关的 Core API 能力。

`kite-cli`、`kite-mcp`、Windows GPUI 和 macOS SwiftUI 只负责把输入转换为能力请求，并展示同一份状态、进度、逐项结果、错误码和恢复建议。任何界面都不得继续维护独立的文件操作状态机、冲突命名规则、取消状态或部分失败汇总规则。

本文件定义 P2.1 的契约。Core API/CLI/MCP 垂直切片由 `src/files_capability.rs` 与 `tests/core_api_files.rs` 实现；Windows/macOS UI 迁移和平台后端 E2E 继续由 #279/#242 与 P4 跟踪。

## 当前实现

- 统一注册表：`src/files_capability.rs`，进程内 operation 保留 15 分钟。
- 六个 capability 已进入 `CORE_API_CONTRACT_VERSION = 3` 的注册表、CLI 和 MCP 自动发现面。
- 开始能力要求幂等 key；CLI 自动生成并在等待终态后返回同一 `FilesOperationSnapshot`。
- `tests/core_api_files.rs` 覆盖复制/移动/重命名、冲突策略、replace 确认、只读、删除确认、取消、状态轮询、幂等 replay、部分失败、CLI 与 MCP。
- UI 不得自行实现第二套文件操作状态机；双平台迁移仍是后续 PR。

## 与 #242 的关系

#242 定义了统一文件操作任务矩阵，要求预扫描、进度、取消、逐项结果和部分失败语义。本文件消费该任务模型，并把它细化为稳定的 Core API capability id、JSON 输入/输出、CLI/MCP 映射和回归矩阵。

| Capability | 与 #242 的关系 | 是否长任务 | 可取消 |
| --- | --- | --- | --- |
| `files_copy` | 扩展 #242：`kind=copy`，复用扫描、字节进度、逐项结果和取消语义 | 是 | 是，协作式 |
| `files_move` | 扩展 #242：`kind=move`，同卷快速 rename，跨卷 copy + verify + source delete | 是 | 是，协作式 |
| `files_delete` | 扩展 #242：`kind=delete`，以 `mode=trash/permanent` 取代分散的 dialogs 和平台调用 | 是 | 是，协作式 |
| `files_rename` | 消费 #242 的逐项结果和错误形状；重命名是同一父目录内的快速操作 | 否 | 否 |
| `files_operation_status` | 扩展 #242：暴露可轮询的权威任务快照和逐项结果 | 否 | 不适用 |
| `files_operation_cancel` | 扩展 #242：把统一取消令牌暴露为能力 | 否 | 幂等请求 |

#242 仍负责跟踪所有平台后端、进度窗口、设备命名空间和失败矩阵的最终落地；本文件只固定能力契约。#279 负责按本契约完成实现、CLI 回归和双平台迁移。

## 通用语义

### 路径与工作目录

1. Core API 文件系统路径使用字符串。CLI 适配器可以展开用户 shell 的 `~`，但 Core API 不依赖 shell 展开规则。
2. `working_directory` 可选，提供时必须解析为绝对目录。相对路径先按 `working_directory` 解析；未提供时，仅 CLI 可以默认使用进程当前目录。UI 必须传绝对路径；MCP 必须传绝对路径或显式 `working_directory`，不得隐式使用服务进程当前目录。
3. `destination` 用于 copy/move，且必须是已经存在的目录。来源 basename 由 Core API 保留；调用方不能自行拼接目标名。
4. `files_rename` 只允许在同一父目录内改名。跨目录移动必须调用 `files_move`。`new_name` 必须是单个文件名，不得包含路径分隔符、`.` 或 `..`。
5. 普通文件系统路径在检查前进行平台感知的规范化和大小写规则处理。输出中的 `source`、`destination` 和 `current_*` 是 Core API 实际解析后的路径；唯一命名由 Core API 决定，调用方必须使用返回路径。
6. Windows Shell 命名空间路径（例如 WPD/MTP 设备项）不属于普通文件系统路径。它们不得相对 `working_directory` 解析，且必须使用平台 Shell 后端。设备根目录禁止重命名和删除。
7. 路径中出现 NUL、无法解析的相对路径、根目录作为来源、目标不是目录、或来源/目标不符合平台名称规则时，必须在产生任何文件副作用前失败。

### 目标与路径安全

实现必须至少执行以下检查：

- 拒绝把目录复制或移动到自身内部；检查使用规范化后的来源与目标祖先关系，并遵循 Windows 大小写不敏感和 macOS 常见大小写不敏感卷规则。
- 拒绝来源根目录和 `files_rename` 的根目录。
- 拒绝重复来源。按规范化路径去重并保留首次出现顺序。
- 递归复制和跨卷移动不得跟随符号链接、junction 或其他 reparse point；树内遇到此类项目时返回 `symlink_unsupported`。
- 同卷移动、重命名和删除可以把链接本身作为项目处理，但不得遍历链接目标。
- 冲突检测和唯一名称分配不得只依赖 `exists()`。创建目标时必须使用原子创建、原生 replace/rename API 或等价机制，缩小 TOCTOU 竞态窗口。
- `replace` 前必须比较预扫描时记录的目标指纹（至少有类型、大小和修改时间；平台可用时增加文件 id）。目标在确认后发生变化时返回 `target_changed`，不得覆盖。
- 任何后端都不得静默降级为不同语义。无法提供取消、替换或路径安全检查时，返回明确错误。

### 操作、项目与结果

一个 operation 对应一次 `files_copy`、`files_move`、`files_delete` 或 `files_rename` 请求。

一个 item 对应一个用户选择的顶层来源路径。目录内部的嵌套文件是实现工作单元，不单独扩展顶层 item 数量；进度可以报告嵌套字节/项目数。

- copy/move/delete 在通过全局参数和路径校验后创建 `operation_id`，并异步执行。
- `files_rename` 是快速路径，可以同步完成；输出仍是同一个 operation snapshot，便于 UI 和日志复用。
- 每项失败默认不阻止后续顶层项目继续执行；取消则停止调度后续项目。
- 全局错误（例如目标目录不存在、工作目录无效、只读模式）在创建 operation 前返回 `CoreError`。
- 顶层项目的结果是权威结果；最后一个 progress 快照不能把失败或取消的任务显示为完成。

### 状态与阶段

`operation.state`：

- `accepted`：已接受，尚未开始扫描。
- `scanning`：统计项目数、字节数和冲突。
- `running`：正在执行主要工作。
- `cancelling`：已收到取消请求，等待当前协作检查点。
- `completed`：没有 failed/cancelled 项目；允许 `skipped` 项目。
- `partial`：至少一个项目完成或跳过，同时至少一个项目失败。
- `failed`：没有项目完成或跳过，且至少一个项目失败。
- `cancelled`：取消请求被观察并终止调度。

`operation.phase`：

- `queued`
- `scanning`
- `transferring`
- `deleting_source`
- `recycling`
- `deleting`
- `renaming`
- `finishing`

阶段变化必须立即发送事件；字节/项目进度可以节流，但最终状态不得丢事件。

`item.status`：

- `pending`
- `running`
- `completed`
- `skipped`
- `failed`
- `cancelled`

`item.effect` 用于表达真实副作用：

- `none`：没有改变文件系统。
- `partial`：只改变了部分内容或只完成了多阶段操作的一部分。
- `complete`：该项目的预期副作用已经完成。
- `unknown`：后端无法可靠报告，例如系统调用被强制中断。

## 通用 JSON 对象

### 操作快照

所有开始能力、`files_operation_status` 和 `files_operation_cancel` 的 `data` 使用同一 `FilesOperationSnapshot` 形状：

```json
{
  "operation_id": "op_01J0KITE4FILES",
  "kind": "copy",
  "state": "running",
  "phase": "transferring",
  "cancel_requested": false,
  "created_at_unix_ms": 1760000000000,
  "started_at_unix_ms": 1760000000010,
  "updated_at_unix_ms": 1760000001550,
  "finished_at_unix_ms": null,
  "totals": {
    "sources": 2,
    "items": 12,
    "bytes": 73400320
  },
  "progress": {
    "completed_items": 4,
    "completed_bytes": 10485760,
    "current_source": "/work/src/archive",
    "current_destination": "/work/dst/archive",
    "indeterminate": false
  },
  "summary": {
    "completed": 1,
    "skipped": 0,
    "failed": 1,
    "cancelled": 0,
    "conflicts": 0,
    "copied": 1,
    "moved": 0,
    "deleted": 0,
    "renamed": 0
  },
  "items": [
    {
      "source": "/work/src/a.txt",
      "destination": "/work/dst/a.txt",
      "status": "completed",
      "effect": "complete",
      "reason": null,
      "error": null
    },
    {
      "source": "/work/src/c.txt",
      "destination": "/work/dst/c.txt",
      "status": "failed",
      "effect": "none",
      "reason": null,
      "error": {
        "code": "permission_denied",
        "kind": "forbidden",
        "message": "Access is denied.",
        "retryable": false,
        "recovery": "修复目标目录权限后，用新的幂等 key 重试失败项目。",
        "details": {
          "path": "/work/dst/c.txt"
        }
      }
    }
  ],
  "items_next_offset": null,
  "recovery": {
    "retryable_sources": [],
    "completed_sources": ["/work/src/a.txt"],
    "resumable": false
  }
}
```

字段约束：

| 字段 | 类型 | 说明 |
| --- | --- | --- |
| `operation_id` | string | `op_` 前缀的进程内唯一 id |
| `kind` | `copy` / `move` / `delete` / `rename` | 操作类型 |
| `state` | 上述 state enum | 聚合状态 |
| `phase` | 上述 phase enum | 当前细阶段 |
| `cancel_requested` | boolean | 是否已经收到取消请求 |
| `created_at_unix_ms` | integer | 创建时间 |
| `started_at_unix_ms` | integer/null | 首次开始时间 |
| `updated_at_unix_ms` | integer | 最近快照时间 |
| `finished_at_unix_ms` | integer/null | 终态时间 |
| `totals.sources` | integer | 去重后的顶层来源数 |
| `totals.items` | integer/null | 扫描到的工作单元数（含目录内项目）；扫描前可为 null |
| `totals.bytes` | integer/null | 已知总字节；无法统计时为 null |
| `progress.completed_items` | integer | 已完成或终止处理的工作单元数，必须单调不减 |
| `progress.completed_bytes` | integer | 已处理字节，必须单调不减 |
| `progress.current_source` | string/null | 当前来源 |
| `progress.current_destination` | string/null | 当前解析目标 |
| `progress.indeterminate` | boolean | 后端无法提供确定百分比时为 true |
| `summary.completed` | integer | `item.status=completed` 数量 |
| `summary.skipped` | integer | `item.status=skipped` 数量 |
| `summary.failed` | integer | `item.status=failed` 数量 |
| `summary.cancelled` | integer | `item.status=cancelled` 数量 |
| `summary.conflicts` | integer | 发生过 conflict 错误或冲突解析的 item 数 |
| `summary.copied` / `moved` / `deleted` / `renamed` | integer | 各操作完成的顶层项目数；其他类型保持 0 |
| `items` | array | 顶层项目结果；可用分页字段裁剪 |
| `items_next_offset` | integer/null | 还有更多项目时给出下一页 offset |
| `recovery.retryable_sources` | string[] | 建议用新 operation 重试的来源 |
| `recovery.completed_sources` | string[] | 已经完成、不得重复执行的来源 |
| `recovery.resumable` | boolean | P2.1 固定为 false；跨进程恢复不属于本契约 |

`CoreResult.recovery_point` 填 `operation_id`。`CoreResult.state` 填同一 operation snapshot 的精简状态。`CoreResult.changed` 只在本次调用已实际改变文件系统时为 true；启动异步 operation 的 accepted 响应本身为 false。

### 操作事件

事件是进度通道，状态查询是权威快照。事件可以合并高频进度，但阶段变化、item 终止和 operation 终止事件不得丢失。

```json
{
  "event_id": "evt_00000042",
  "event": "files.operation.progress",
  "operation_id": "op_01J0KITE4FILES",
  "sequence": 42,
  "trace_id": "kite-trace-1",
  "occurred_at_unix_ms": 1760000001550,
  "kind": "copy",
  "state": "running",
  "phase": "transferring",
  "progress": {
    "completed_items": 4,
    "completed_bytes": 10485760,
    "current_source": "/work/src/archive",
    "current_destination": "/work/dst/archive",
    "indeterminate": false
  }
}
```

稳定事件名：

- `files.operation.accepted`
- `files.operation.started`
- `files.operation.progress`
- `files.operation.item_finished`
- `files.operation.cancel_requested`
- `files.operation.finished`

`sequence` 在同一 operation 内单调递增。`files.operation.progress` 建议最多每秒 20 次；`files.operation.item_finished` 和 `files.operation.finished` 必须每次发送。进程内 UI 通过 Core 事件订阅消费；CLI 可把事件写成 JSONL；MCP 在存在 progress token 时映射为 `notifications/progress`。

## Capability 输入 Schema

### `files_copy`

用户意图：把一组文件或目录复制到目标目录。

```json
{
  "type": "object",
  "additionalProperties": false,
  "required": ["sources", "destination"],
  "properties": {
    "sources": {
      "type": "array",
      "minItems": 1,
      "items": { "type": "string", "minLength": 1 }
    },
    "destination": { "type": "string", "minLength": 1 },
    "working_directory": { "type": "string" },
    "recursive": { "type": "boolean", "default": true },
    "conflict_policy": {
      "type": "string",
      "enum": ["error", "unique", "replace"],
      "default": "unique"
    }
  }
}
```

语义：

- `sources` 按规范化路径去重并保留首次出现顺序。
- `destination` 必须已存在且为目录。
- `recursive=false` 时遇到目录来源返回 item error `recursive_required`。
- 默认 `unique`，与当前 Kite “冲突自动生成唯一名称、不静默覆盖”的行为一致。
- 使用 `replace` 时，即使工具静态注解不是 destructive，也必须要求 `ExecutionContext.confirmed=true`；否则返回 `confirmation_required`。
- 输出为 `FilesOperationSnapshot`。新 operation 通常先返回 `state=accepted`。

### `files_move`

用户意图：把一组文件或目录移动到目标目录。

```json
{
  "type": "object",
  "additionalProperties": false,
  "required": ["sources", "destination"],
  "properties": {
    "sources": {
      "type": "array",
      "minItems": 1,
      "items": { "type": "string", "minLength": 1 }
    },
    "destination": { "type": "string", "minLength": 1 },
    "working_directory": { "type": "string" },
    "recursive": { "type": "boolean", "default": true },
    "conflict_policy": {
      "type": "string",
      "enum": ["error", "unique", "replace"],
      "default": "unique"
    }
  }
}
```

语义：

- 同一目录内移动是 `skipped`，原因 `already_at_destination`，不创建重复项。
- 同卷移动可以使用原子 rename 快速路径；跨卷移动必须先完整写目标并确认目标可用，再删除来源。
- 复制项目只有在所有写入关闭并 flush 后才能标记 `completed`。
- 跨卷移动中复制失败或取消时，来源必须保留；本次创建的部分目标必须清理。
- 删除来源前必须至少校验目标存在、文件大小匹配且所有写入已关闭；更强校验由后端声明。校验失败返回 `verification_failed`，保留来源并清理不可信目标。
- 目标完整但删除来源失败时，item 返回 `failed`、`effect=partial`、错误码 `source_remove_failed`，且 `details.target_complete=true`。恢复建议必须说明先验证目标，再单独处理来源。
- `replace` 的确认和路径安全规则与 `files_copy` 相同。

### `files_delete`

用户意图：把一组文件和目录移到系统回收站或永久删除。

```json
{
  "type": "object",
  "additionalProperties": false,
  "required": ["paths"],
  "properties": {
    "paths": {
      "type": "array",
      "minItems": 1,
      "items": { "type": "string", "minLength": 1 }
    },
    "working_directory": { "type": "string" },
    "mode": {
      "type": "string",
      "enum": ["trash", "permanent"],
      "default": "trash"
    },
    "recursive": { "type": "boolean", "default": true }
  }
}
```

语义：

- `files_delete` 始终是 destructive capability，必须 `ExecutionContext.confirmed=true`。`mode=permanent` 不得被平台 UI 默认选中。
- `mode=trash` 是普通文件系统的默认值。Windows Shell 设备命名空间不支持回收站时返回 `recycle_unavailable`，不得静默改成永久删除。
- `mode=permanent` 必须由用户明确选择；Windows WPD/MTP 设备删除映射到该模式。
- `recursive=false` 时遇到目录返回 item error `recursive_required`。
- 取消只能保证停止后续协作检查点。已经进入回收站或已经永久删除的项目不会回滚。
- 永久递归删除可能在单个顶层目录内部留下部分删除结果。此时 item 必须是 `failed` 或 `cancelled`，`effect=partial`，并明确说明该副作用不可恢复。

### `files_rename`

用户意图：在同一父目录内重命名一个项目。

```json
{
  "type": "object",
  "additionalProperties": false,
  "required": ["source", "new_name"],
  "properties": {
    "source": { "type": "string", "minLength": 1 },
    "new_name": { "type": "string", "minLength": 1 },
    "working_directory": { "type": "string" },
    "conflict_policy": {
      "type": "string",
      "enum": ["error", "unique", "replace"],
      "default": "error"
    }
  }
}
```

语义：

- `new_name` 只能是 basename；包含 `/`、`\`、`.`、`..` 或平台非法字符时返回 `invalid_file_name`。
- 新旧名称在平台规则下相同则返回 `state=completed`、`summary.skipped=1`、原因 `unchanged_name`，不产生额外副作用。
- 仅大小写变化的重命名必须走平台支持的 case-only rename 路径。
- 重命名是快速操作，不提供中途取消。输出仍是 terminal `FilesOperationSnapshot`，便于统一展示。
- 使用 `replace` 时必须 `ExecutionContext.confirmed=true`，且只允许 file-over-file 或 empty-directory-over-empty-directory。

### `files_operation_status`

用户意图：读取一个 operation 的权威快照，可短暂等待终态。

```json
{
  "type": "object",
  "additionalProperties": false,
  "required": ["operation_id"],
  "properties": {
    "operation_id": { "type": "string", "minLength": 1 },
    "wait_ms": { "type": "integer", "minimum": 0, "maximum": 300000, "default": 0 },
    "include_items": { "type": "boolean", "default": true },
    "item_offset": { "type": "integer", "minimum": 0, "default": 0 },
    "item_limit": { "type": "integer", "minimum": 1, "maximum": 200, "default": 100 }
  }
}
```

语义：

- `wait_ms=0` 立即返回当前快照。大于 0 时等待到终态或等待时间耗尽；等待时间耗尽不是错误，返回当前快照。
- `include_items=false` 只返回计数和 recovery，不返回 `items`。
- operation id 不存在或已超出保留期时返回 `operation_not_found`。
- 该能力只读、幂等，只读模式下仍可调用。

### `files_operation_cancel`

用户意图：请求取消一个长任务。

```json
{
  "type": "object",
  "additionalProperties": false,
  "required": ["operation_id"],
  "properties": {
    "operation_id": { "type": "string", "minLength": 1 },
    "reason": { "type": "string", "maxLength": 1024 }
  }
}
```

语义：

- 首次取消设置 `cancel_requested=true`，在安全检查点停止调度。
- 重复取消返回同一当前快照，不重复副作用，属于幂等控制请求。
- 已处于终态时返回当前终态快照，不报错、不回滚。
- `files_rename`、原生 OS 调用内部或不可中断后端可能返回 `operation_not_cancellable`；一旦返回该错误，UI 必须明确显示“当前步骤不可取消”，不能假装已取消。
- `files_operation_cancel` 本身改变任务控制状态，因此属于非只读能力；`--read-only` 模式拒绝调用。

## 冲突策略

| 策略 | 适用能力 | 行为 |
| --- | --- | --- |
| `error` | copy/move/rename | 冲突 item 返回 `target_exists`，目标保持原样；其他 item 默认继续执行 |
| `unique` | copy/move/rename | Core API 分配唯一名称后再写；实际目标写入 `item.destination` |
| `replace` | copy/move/rename | 仅在显式确认、类型匹配和目标指纹未变化时替换 |

唯一名称必须由一个 Core 分配器统一生成。P2.1 保留现有命名形状：`report.txt` 冲突依次尝试 `report - 副本.txt`、`report - 副本 (2).txt`；目录同样在 basename 后追加后缀。调用方不得自行生成名称或只根据输入预测结果。

`replace` 的安全限制：

- 不允许 file 替换 directory 或 directory 替换 file，返回 `target_kind_mismatch`。
- 不允许替换非空目录，返回 `target_not_empty`。
- 需要 `ExecutionContext.confirmed=true`；缺少确认时返回 `confirmation_required`。
- 目标指纹发生变化时返回 `target_changed`，不覆盖。
- 不得把目录合并伪装成 replace。
- 平台支持原子 replace 时优先使用；不支持时必须先写同目录临时项，再在可恢复窗口内交换。交换失败时尽可能恢复原目标，失败结果必须带 `effect=partial` 或 `unknown`。

## 只读、破坏性、幂等与取消

| Capability | 只读 | destructiveHint | 显式确认 | 幂等语义 | 取消 |
| --- | --- | --- | --- | --- | --- |
| `files_copy` | 否 | false；`replace` 分支条件破坏性 | 仅 replace | 要求非空 `idempotency_key`；同 key 返回原结果 | 协作式 |
| `files_move` | 否 | false；`replace` 分支条件破坏性 | 仅 replace | 要求非空 `idempotency_key` | 协作式 |
| `files_delete` | 否 | true | 始终要求 | 要求非空 `idempotency_key` | 协作式 |
| `files_rename` | 否 | false；`replace` 分支条件破坏性 | 仅 replace | 要求非空 `idempotency_key` | 不支持中途取消 |
| `files_operation_status` | 是 | false | 否 | 天然幂等 | 不适用 |
| `files_operation_cancel` | 否 | false | 否 | 重复请求幂等 | 取消本身 |

`ExecutionContext.idempotency_key` 是开始能力的必填条件。CLI 未提供时自动生成并打印；MCP 通过 `_meta.idempotencyKey` 提供。重复开始请求返回相同 `operation_id` 和原启动响应，`idempotent_replay=true`；需要最新状态时必须继续调用 `files_operation_status`。Core 进程重启后不保证幂等缓存存在，因此跨进程重试必须使用新的 operation 并先查询现状，不能假设自动去重。

任务快照在进程内至少保留到终态后 15 分钟；进程退出后不保证可查询。跨进程持久任务、后台 daemon 和重启后续跑不属于 P2.1。

## 部分失败与恢复

- 返回一个顶层 `item` 结果给每个去重后的输入来源。
- item 失败后继续处理其他顶层来源，除非全局错误、取消或资源耗尽迫使整个 operation 停止。
- `state=partial` 表示完成/跳过与失败并存；`state=failed` 表示没有任何项目完成或跳过。
- completed 项目不得因同 operation 中其他项目失败而被重新标记。
- copy 失败或取消必须清理本次创建的半成品；清理失败时 item 为 `failed`，`effect=partial`，错误码为 `cleanup_failed`。
- 跨卷 move 在目标完整前不得删除来源。
- cut 剪贴板只能保留未完成来源；成功来源必须从剪贴板移除。
- 删除取消保留已完成项的回收站/永久删除事实，并明确列出未处理项。
- `recovery.retryable_sources` 只包含建议重试的失败来源。重试通过新的 `files_copy` / `files_move` / `files_delete` operation 完成，不在 P2.1 中增加 `files_operation_retry` capability。
- 恢复建议必须是可执行动作，例如修复权限、释放磁盘空间、选择 unique/replace、或对新 operation 重试失败来源；不得只返回平台堆栈或“操作失败”。

## 稳定错误码

item 级错误放在 `item.error`；operation 开始前无法创建任务的错误使用 `CoreError`。同一错误码在不同外壳中保持语义一致。

表中的 CLI 退出码是直接 `CoreError` 的映射。operation 创建后的 item 错误通过终态聚合：`partial`/`failed` 统一退出 6，`cancelled` 退出 130；完整 item 错误仍在 stdout JSON 中保留。

| 错误码 | Core kind | 直接 CoreError 退出码 | 可重试 | 恢复建议 |
| --- | --- | ---: | --- | --- |
| `invalid_arguments` | invalid_input | 2 | 否 | 修正字段、路径或类型 |
| `invalid_file_name` | invalid_input | 2 | 否 | 使用平台允许的单个文件名 |
| `invalid_working_directory` | invalid_input | 2 | 否 | 提供存在且可访问的绝对目录 |
| `path_is_root` | invalid_input | 2 | 否 | 选择根目录下的具体项目 |
| `source_not_found` | not_found | 4 | 否 | 刷新来源或移除不存在项目 |
| `destination_not_found` | not_found | 4 | 否 | 选择存在的目标目录 |
| `operation_not_found` | not_found | 4 | 否 | 重新启动 operation 或确认保留期 |
| `read_only_mode` | forbidden | 3 | 否 | 获得写权限后关闭只读模式 |
| `confirmation_required` | forbidden | 3 | 否 | 展示风险后使用显式确认重试 |
| `permission_denied` | forbidden | 3 | 否 | 修复 ACL/权限或改选目标 |
| `target_exists` | conflict | 5 | 是 | 选择 unique、replace 或取消 |
| `target_changed` | conflict | 5 | 是 | 重新预扫描并再次确认 replace |
| `target_kind_mismatch` | precondition_failed | 5 | 否 | 使用兼容类型的目标或取消 replace |
| `target_not_empty` | precondition_failed | 5 | 否 | 选择新目录名，不执行目录合并 |
| `destination_inside_source` | conflict | 5 | 否 | 选择来源目录之外的目标 |
| `source_busy` | conflict | 5 | 是 | 关闭占用来源的程序后重试 |
| `destination_busy` | conflict | 5 | 是 | 关闭占用目标的程序后重试 |
| `unique_name_exhausted` | conflict | 5 | 否 | 清理冲突项或手动指定目标 |
| `operation_not_cancellable` | precondition_failed | 5 | 否 | 等待当前快速/不可中断步骤结束 |
| `recursive_required` | precondition_failed | 5 | 否 | 启用 recursive 或改选文件 |
| `symlink_unsupported` | precondition_failed | 5 | 否 | 移除链接或用平台工具单独处理 |
| `unsafe_replace` | precondition_failed | 5 | 否 | 取消 replace，改用 unique |
| `recycle_unavailable` | precondition_failed | 5 | 否 | 明确选择 permanent 或改用普通文件系统 |
| `shell_operation_unsupported` | precondition_failed | 5 | 否 | 使用支持该 Shell 操作的平台入口 |
| `disk_full` | external | 6 | 是 | 释放空间后对新 operation 重试失败来源 |
| `quota_exceeded` | external | 6 | 是 | 调整配额后重试 |
| `filesystem_io` | external | 6 | 视 details 而定 | 检查卷、设备和系统日志 |
| `source_remove_failed` | external | 6 | 是 | 先验证已经写完的目标，再处理来源 |
| `cleanup_failed` | external | 6 | 是 | 人工检查并删除本次半成品后再重试 |
| `verification_failed` | external | 6 | 是 | 删除不可信目标并重新复制；不得删除来源 |
| `shell_operation_failed` | external | 6 | 是 | 检查设备连接和 Shell 属性后重试 |
| `timeout` | timeout | 7 | 是 | 增加 deadline 或缩小批次 |
| `cancelled` | cancelled | 130 | 是 | 重新发起新的 operation |

终态映射：

- `state=completed`：CLI 退出 0。
- `state=cancelled`：CLI 退出 130。
- `state=partial` 或 `state=failed`：CLI 退出 6；stdout 仍保留完整快照，stderr 给出聚合错误和首个可操作恢复建议。
- `files_operation_status` 本身查询成功时退出 0，即使被查询 operation 处于 failed/cancelled。

## CLI 示例

基线始终是 `kite-cli call <capability>`；友好子命令只是调用糖。

独立 `kite-cli` 进程没有后台 daemon。因此开始能力在 Core 层异步执行，但 CLI 适配器必须在同一进程内启动 operation、轮询 `files_operation_status` 并等待终态后才退出。`--no-wait` 只允许用于已有长生命周期 Core host 的嵌入式/批处理场景，不能用于普通独立 CLI 调用。UI 和 MCP 使用同一 Core 层异步模型。

成功复制：

```bash
kite-cli --idempotency-key demo-copy-1 \
  call files_copy \
  --args '{"sources":["src/a.txt"],"destination":"out","working_directory":"/work/project","conflict_policy":"error"}'
```

友好命令是同一带等待行为的调用糖：

```bash
kite-cli --idempotency-key demo-copy-2 \
  files copy /work/project/src/a.txt --destination /work/project/out --conflict-policy error
```

成功时 stdout 返回终态 `FilesOperationSnapshot`，`state=completed`，退出码 0。

冲突错误：

```bash
kite-cli --idempotency-key demo-conflict \
  call files_copy \
  --args '{"sources":["/work/project/src/a.txt"],"destination":"/work/project/out","conflict_policy":"error"}'
```

冲突默认是 item 级结果：item 错误码为 `target_exists`，等待终态的 CLI 输出 `state=failed` 或 `state=partial`，并按 operation 终态退出 6。原目标不得被覆盖。

只读模式：

```bash
kite-cli --read-only call files_delete \
  --args '{"paths":["/work/project/tmp"],"mode":"trash"}'
```

stderr 返回 `read_only_mode`，退出 3；不得触碰文件。

显式确认删除：

```bash
kite-cli --confirm --idempotency-key demo-delete-1 \
  call files_delete \
  --args '{"paths":["/work/project/tmp"],"mode":"trash"}'
```

缺少 `--confirm` 时返回 `confirmation_required`，退出 3。

取消：

```bash
# 启动大文件复制并在 CLI 等待期间按 Ctrl-C。
kite-cli --idempotency-key demo-cancel-1 \
  files copy /work/big.bin --destination /work/out
```

CLI 收到 Ctrl-C 后必须依次：

1. 调用同一进程内的 `files_operation_cancel`。
2. 调用 `files_operation_status` 等待终态或达到取消等待上限。
3. 输出终态快照；`state=cancelled` 时退出 130。
4. 如果当前 OS 步骤不可中断，明确提示取消已请求但仍在等待，不得提前宣布成功取消。

MCP 和 UI 可以直接调用 `files_operation_cancel` / `files_operation_status`，因为它们持有长生命周期 Core 实例。独立 CLI 不得跨进程复用 operation id。

## MCP 暴露

`kite-mcp tools/list` 必须从同一 Core API 注册表暴露以下工具：

- `files_copy`
- `files_move`
- `files_delete`
- `files_rename`
- `files_operation_status`
- `files_operation_cancel`

要求：

- 输入 Schema 与本文件一致，不得在 MCP 适配器里添加私有业务字段或冲突规则。
- 开始工具返回 `structuredContent` 形式的 `FilesOperationSnapshot`；不要等待整个复制/移动/删除完成。
- `files_operation_status` 是推荐轮询入口；客户端提供 progress token 时，MCP 适配器还把 Core 事件映射为 `notifications/progress`。
- `files_delete` 必须要求 `_meta.confirmed=true`。copy/move/rename 使用 `replace` 时也必须要求该字段。
- 开始能力必须从 `_meta.idempotencyKey` 获取非空幂等 key；缺失时返回 `invalid_arguments`。
- trace 通过 `_meta.traceId` 映射到 `ExecutionContext.trace_id`。
- 业务错误使用 `isError: true`，并在 `structuredContent.error` 中返回同一 Core error code、kind、retryable 和 recovery。
- MCP `--read-only` 只能调用 `files_operation_status`；开始能力和 cancel 必须返回 `read_only_mode`。
- 不得维护第二份 MCP 工具清单、冲突策略或任务状态。

示例：

```json
{
  "name": "files_delete",
  "arguments": {
    "paths": ["/work/project/tmp"],
    "mode": "trash"
  },
  "_meta": {
    "confirmed": true,
    "traceId": "agent-cleanup-1",
    "idempotencyKey": "agent-cleanup-1-delete"
  }
}
```

## Windows 与 macOS UI 映射

| 用户入口 | Windows 当前路径 | macOS 当前路径 | 目标 capability |
| --- | --- | --- | --- |
| Copy To | `src/app.rs::copy_to_directory` / Shell Copy To | `KiteModel.copyTo` | `files_copy` |
| 粘贴复制 | `src/app.rs::paste_clipboard_into` | `KiteModel.pasteFiles` | `files_copy` |
| 拖放复制 | `src/app.rs::transfer_dropped_paths` | `KiteModel.transferPaths` | `files_copy` |
| 粘贴剪切、跨卷移动 | `src/app.rs::paste_clipboard_into` / `transfer_entry` | `KiteModel.pasteFiles` / `transferPaths` | `files_move` |
| 拖放移动 | `src/app.rs::transfer_dropped_paths` | `KiteModel.transferPaths` | `files_move` |
| 重命名 | `src/app.rs` rename handler / `fs::rename_entry` / `shell_fs::rename_item` | `KiteModel.rename` / `KitePlatform.rename` | `files_rename` |
| 移到回收站 | `src/app.rs::confirm_recycle_paths` / `fs::recycle_entry` | `KiteModel.moveToTrash` / `KitePlatform.moveToTrash` | `files_delete`，`mode=trash` |
| WPD/MTP 删除 | `src/app.rs::confirm_recycle_paths` / `shell_fs::delete_item` | 不适用 | `files_delete`，`mode=permanent` |
| 进度窗口 | `src/file_operation_window.rs` | `KiteFileOperationWindow.swift` | `files_operation_status` 事件/快照 |
| 取消按钮 | 进度窗口 cancellation | `FileOperationProgressMonitor.cancel` | `files_operation_cancel` |

平台内部实现约束：

- Windows Shell `IFileOperation`、WPD/MTP、本地 chunked copy 和 macOS `FileManager` 都是后端适配器，不拥有独立业务语义。
- Windows 与 macOS UI 只把用户意图转换为 capability 请求，并渲染返回的事件、快照、错误和恢复动作。
- 文件剪贴板读写、系统选择目录、确认弹窗的呈现属于 UI shell；剪贴板中的路径和 cut/copy 模式必须转换为同一 `files_copy` / `files_move` 请求。
- macOS `moveToTrash` 必须只有在 `files_delete` 能力返回 completed 后才刷新 UI；SwiftUI 不得直接调用 `FileManager.trashItem` 作为业务事实。
- Windows UI 不得继续在 `app.rs` 内逐个入口调用 `copy_entry`、`rename_entry`、`recycle_entry` 或 `shell_fs` 写操作；这些调用最终只能位于 Core 后端适配层。
- 进度窗口不得自行计算完成百分比、确定取消成功或重写部分失败汇总；它只展示 Core 快照和事件。
- Windows WPD/MTP 与 macOS 挂载卷的差异由后端能力检测处理，UI 不增加平台私有冲突或取消状态机。

## 确定性 fixture 矩阵

所有测试使用临时目录、可注入时钟和伪后端；不得依赖用户真实文件、网络、真实回收站内容或机器上是否存在第二块磁盘。

| ID | Capability | Fixture / 操作 | 必须断言 |
| --- | --- | --- | --- |
| F-01 | `files_copy` | 单文件复制到空目录 | 目标字节一致，`state=completed`，`summary.copied=1` |
| F-02 | `files_copy` | 空目录 + 多层嵌套文件/目录 | 目录结构/文件内容一致，items/bytes 进度最终等于扫描值 |
| F-03 | `files_copy` | 目标已存在，`conflict_policy=unique` | 原目标不变，输出实际唯一目标，`conflicts=1` |
| F-04 | `files_copy` | 目标已存在，`conflict_policy=error` | 原目标不变，item 为 `target_exists`，不静默覆盖 |
| F-05 | `files_copy` | 文件目标已存在，`replace` 且确认 | 目标内容更新，旧目标不可恢复路径符合平台语义 |
| F-06 | `files_copy` | `replace` 但未确认 | `confirmation_required`，无文件副作用 |
| F-07 | `files_copy` / `files_move` | 目标等于来源或位于来源内部 | `destination_inside_source` 或对应全局错误，无部分目标 |
| F-08 | `files_copy` | 来源树包含 symlink/junction | `symlink_unsupported`，不跟随链接，目标半成品清理 |
| F-09 | `files_move` | 同卷文件移动 | 走 rename 快速路径，来源消失、目标出现 |
| F-10 | `files_move` | 伪后端模拟 `CrossesDevices` | 先完成目标再删除来源，阶段包含 `deleting_source` |
| F-11 | `files_move` | 跨卷复制完成但 source removal 失败 | 目标和来源同时保留，item 为 `source_remove_failed`，`effect=partial` |
| F-12 | `files_copy` | 复制大文件时在 progress 回调取消 | 来源不变，部分目标被清理，终态 `cancelled` |
| F-13 | `files_move` | 跨卷复制中取消 | 来源完整保留，目标半成品被清理，终态 `cancelled` |
| F-14 | `files_delete` | 批量 trash 中途取消 | 已完成项仍可恢复，未完成项来源存在，快照逐项可区分 |
| F-15 | `files_delete` | `--read-only` 或无确认 | `read_only_mode` / `confirmation_required`，文件不变 |
| F-16 | `files_delete` | 伪 Windows Shell 设备，`permanent` | 不尝试回收站，调用 permanent 后端，设备根目录拒绝 |
| F-17 | `files_rename` | 文件/目录改名 | 父目录不变，返回实际新路径，`summary.renamed=1` |
| F-18 | `files_rename` | 新名称冲突 | 默认 `target_exists`，原目标不变；replace 仅确认后生效 |
| F-19 | `files_operation_status` | 同一 operation 连续查询 | 快照单调更新，支持 `wait_ms`，超时等待返回最新状态而非错误 |
| F-20 | `files_operation_cancel` | 对同一 operation 连续取消两次 | 第二次幂等，无额外副作用；终态不回滚 |
| F-21 | copy/move/delete | 一个来源失败、另一个来源成功 | 失败后仍继续，`state=partial`，逐项结果完整 |
| F-22 | copy/move/delete | 伪造 100 个进度事件且节流为 1 个 | 最后状态仍正确；阶段、item 终止和 operation 终止事件不丢 |
| F-23 | copy | 伪后端抛出 disk full、权限拒绝、quota exceeded | 稳定错误码、recovery、清理和重试建议正确 |
| F-24 | 所有路径能力 | Windows 大小写不同路径、macOS 大小写不敏感卷 | 同路径按平台规则去重/检测，不产生重复误操作 |
| F-25 | 所有开始能力 | 重复输入来源、无效 `working_directory`、MCP 无绝对路径 | 来源去重；无效工作目录和 MCP 隐式 cwd 被拒绝 |

fixture 中的时间、operation id 后缀、唯一名称序号和错误 details 应可规范化；测试不能依赖真实耗时。

## Definition of Done

实现 #279 时，以下全部满足才算完成：

- [x] `files_copy`、`files_move`、`files_delete`、`files_rename`、`files_operation_status`、`files_operation_cancel` 已在 Core API 注册表注册。
- [x] 每个能力有封闭输入 Schema、稳定输出形状、只读/破坏性/幂等注解和错误映射。
- [x] 开始能力要求幂等 key；重复 key 在同一 Core 进程内返回原结果。
- [x] `kite-cli` 可无 UI 完成成功、冲突、只读、确认、取消、部分失败和状态查询路径。
- [x] `kite-mcp tools/list`、Schema 和 `tools/call` 从同一注册表暴露全部能力，没有第二份工具清单。
- [ ] Windows 与 macOS UI 的所有文件复制、移动、删除、重命名、进度和取消入口都映射到上述 capability id。
- [ ] 进度窗口只消费 Core 快照/事件，不再自行实现文件操作业务状态机。
- [x] 临时目录 fixture 覆盖正常、冲突、确认、只读、取消、状态、幂等和可确定的部分失败语义；权限/空间不足/真实跨卷等硬件相关分支由后端专项继续补齐。
- [ ] Windows 和 macOS 至少各自通过本地 CLI/后端回归；模拟跨卷和 Shell 命名空间测试不依赖真实硬件。
- [x] 只读模式在任何文件副作用前拒绝写能力。
- [x] delete 和 replace 的确认在 Core API、CLI、MCP 一致；Windows/macOS UI 待迁移。
- [x] 失败、取消、部分成功和恢复建议已有逐项结构化证据；UI 渲染待迁移。
- [x] 能力迁移矩阵和本契约已更新；`docs/architecture/file-operations.md` 的平台 E2E 状态继续由 #242 跟踪。
- [ ] #242 的平台后端、双平台 E2E 和性能回归仍单独跟踪，不因本契约合并而关闭。

## 非目标

- 本实现 PR 不迁移 Swift/Windows UI，也不关闭 #279 或 #242。
- 不定义跨进程持久 operation daemon、重启后续跑或分布式任务队列。
- 不提供跨多个 operation 的事务、全局 undo 或自动回滚已进入回收站/已永久删除的数据。
- 不把目录合并伪装成 `replace`。
- 不实现符号链接复制、链接目标遍历、ACL/xattr/resource fork 的完整语义；元数据保留只按各后端明确声明的能力执行。
- 不改变压缩/解压、Agent file review、设备驱动或系统文件剪贴板的业务边界。
- 不让 UI 通过启动 CLI 子进程执行业务操作。
- 不为不可中断的系统调用承诺即时取消；取消是协作式且必须如实报告副作用。
- 不保证不可信网络文件系统上的原子性、目标指纹稳定性或跨设备事务。

## 待实现评审问题

以下问题不阻塞本契约合并，但实现 Issue 必须在进入对应阶段前明确：

1. 是否在未来引入持久 operation store；如果引入，`files_operation_status` 的保留期和恢复点需要重新定义。
2. 永久递归删除开始后是否在 UI 禁用取消，或继续允许取消并暴露不可恢复的部分删除结果。本契约要求后端如实报告，但没有替产品交互选定唯一方案。
3. 文件剪贴板中的未完成来源在多 operation 并发时如何合并写回；P2.1 要求正确保留未完成项，具体剪贴板串行化策略由实现评审决定。
4. 是否存在需要目录合并的合法产品场景；当前契约明确禁止把 merge 当作 replace。