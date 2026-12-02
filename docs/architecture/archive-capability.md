# Kite 归档能力契约（ZIP / TAR.GZ）

- 状态：Core API / CLI / MCP 与 Windows/macOS 归档 UI 已实现
- 实现 Issue：[#281](https://github.com/wyz541/Kite/issues/281)
- 父 Issue：[#276](https://github.com/wyz541/Kite/issues/276)
- 上位约束：[能力契约与 CLI 验收](capability-contract.md)、[Core API 与多端外壳](core-api.md)
- 相关文档：[右键菜单架构](context-menu.md)、[跨平台架构](platforms.md)

## 1. 决策摘要

ZIP 与 TAR.GZ 的查看、创建和解压是 Kite 的业务能力，不是 Windows GPUI、macOS SwiftUI 或系统归档工具的私有实现。

```text
archive 领域实现
  ZIP/TAR.GZ 解析、校验、写入、提取、取消和清理
                         │
                         ▼
                    Core API
   archive_list / archive_create / archive_extract
             archive_status / archive_cancel
        ┌────────────────┼────────────────┐
        ▼                ▼                ▼
    kite-cli          kite-mcp      Windows / macOS UI
```

强制规则：

1. 上表中的五个名称是唯一规范的归档 capability id。
2. `archive_create`、`archive_extract` 和 `archive_list` 都创建同一形态的 operation；调用方可用 operation id 查询进度、事件、部分结果和最终结果。
3. Windows/macOS 的右键菜单、进度窗口和取消按钮只映射到这些 capability，不直接调用 `src/archive.rs`。
4. CLI 是归档能力的无 UI 验收面；MCP 从同一 Core API 注册表机械暴露；UI 是同一能力的原生调用方。
5. 任何外部归档程序都不是 Kite 归档能力的实现或事实源。WinRAR、7-Zip、系统 `tar`/`zip`、macOS `ditto` 和 PowerShell `Expand-Archive` 即使被“打开方式/在工具中打开”启动，也不属于本契约。

Core API、CLI、MCP 与 Windows/macOS UI 均已按本契约落地；两端 UI 只提交 source/destination/format/overwrite 意图并渲染 operation snapshot。

### 1.1 当前实现状态（P3.1）

- 五个规范 capability 已进入 `CoreApi` 的单一 `tool_specs()` 注册表，`CORE_API_CONTRACT_VERSION=2`。
- `src/archive_capability.rs` 提供进程范围 operation registry、ZIP/TAR.GZ 全量预检、staging/commit、稳定错误、进度事件、取消、超时和恢复信息。
- `kite-cli archive list|create|extract|status|cancel` 是该能力的无 UI 验收面；generic `kite-cli call` 仍可直接调用同一 Schema。
- `kite-mcp` 从同一 `tool_specs()` 自动暴露五个工具，不维护第二份归档工具表。
- 回归入口：`cargo test --locked --test core_api_archive`。
- Windows 归档 UI 由 #328 迁移，macOS 归档 UI 由 #322 迁移；本契约不修改 P2 文件操作域。

## 2. 规范能力标识

| Capability id | 用户意图 | 副作用 | 读模式 | destructive hint | idempotent hint |
| --- | --- | --- | --- | --- | --- |
| `archive_list` | 读取归档摘要与条目清单 | 无文件系统变更 | 允许 | `false` | `true` |
| `archive_create` | 从文件或目录创建一个 ZIP/TAR.GZ | 创建或替换目标归档 | 拒绝 | `true` | `false` |
| `archive_extract` | 将 ZIP/TAR.GZ 校验并解压到目标目录 | 创建、合并或替换目标目录内容 | 拒绝 | `true` | `false` |
| `archive_status` | 查询 operation、增量事件、部分结果和最终结果 | 无文件系统变更 | 允许 | `false` | `true` |
| `archive_cancel` | 请求取消运行中的归档 operation | 改变 operation 状态并触发安全清理 | 拒绝 | `false` | `true` |

补充规则：

- Core 注册表只接受上述名称，不接受 `archive_compress`、`archive_extract_here` 或 `archive_extract_to` 等第二套业务名称。
- 既有右键 action id（如 `archive.compress.zip`）属于 UI 意图标识，继续保留；它们映射到同一个 capability，不进入 Core API 注册表。
- `archive_create` 和 `archive_extract` 因 Schema 允许 `overwrite=replace`，统一标记为 `destructiveHint=true`。Core 调用必须带 `confirmed=true`；UI 中用户显式执行归档动作即视为确认，若会替换已有数据还必须增加二次确认。
- 带 `idempotency_key` 重试创建/解压时，Core 返回原 operation，不创建第二个任务。不同参数复用同一 key 返回 `idempotency_conflict`。若原 operation 已失败/取消，同 key 重放仍返回原终态；需要真正重做时使用新 key。
- `archive_cancel` 以 `operation_id` 本身幂等；重复取消不得产生第二次清理或新的业务副作用。

## 3. 共享 operation 契约

### 3.1 状态、阶段和 JSON 约定

Core 的输入输出字段使用 `snake_case`，路径是 UTF-8 字符串。相对路径相对 Core 进程当前工作目录解析；UI 必须传绝对路径。

Operation state：

| state | 含义 | 终态 |
| --- | --- | --- |
| `queued` | operation 已创建，尚未开始工作 | 否 |
| `running` | 正在读取、校验、写入或提交 | 否 |
| `cancelling` | 已收到取消请求，等待安全检查点 | 否 |
| `succeeded` | 已完成并提交最终结果 | 是 |
| `failed` | 因错误终止 | 是 |
| `cancelled` | 在安全点取消完成 | 是 |
| `timed_out` | 超过 `operation_timeout_ms`，已停止并清理 | 是 |

Phase：

| phase | `archive_list` | `archive_create` | `archive_extract` |
| --- | --- | --- | --- |
| `preparing` | 创建 operation | 创建 operation | 创建 operation |
| `validating` | 校验格式、路径和限额 | 校验源、目标、格式和冲突 | 校验归档、路径、链接和冲突 |
| `scanning` | 扫描 central directory / TAR entries | 扫描源树并计算工作总量 | 校验全部条目并生成提交计划 |
| `working` | 生成当前页条目 | 写 staging 归档 | 写 staging 目录 |
| `finalizing` | 生成摘要 | 完成 ZIP/TAR.GZ 尾部 | 校验 staging 结果 |
| `committing` | 不适用 | 原子发布最终归档 | 提交到最终目标目录 |
| `cleanup` | 不适用 | 清理 staging 和锁 | 清理 staging、备份和锁 |

UI 只根据 `state`、`phase` 和 `progress` 渲染文案；不得根据 capability 名称再实现一套阶段推进规则。

### 3.2 Operation snapshot

所有 start/status/cancel 调用都把同一个 operation envelope 作为 `CoreResult.data` 返回：

```json
{
  "operation": {
    "operation_id": "arop_01JABCDEF0123456789012345",
    "tool": "archive_create",
    "state": "running",
    "phase": "working",
    "trace_id": "kite-1234-456-7",
    "created_at_unix_ms": 1764552000000,
    "started_at_unix_ms": 1764552000020,
    "updated_at_unix_ms": 1764552004200,
    "finished_at_unix_ms": null,
    "cancel_requested": false,
    "progress": {
      "completed_entries": 12,
      "total_entries": 40,
      "processed_bytes": 8192,
      "total_bytes": 65536,
      "bytes_unit": "source_payload",
      "current_path": "sample/nested/data.txt",
      "indeterminate": false
    },
    "partial": {
      "as_of_event_seq": 7,
      "completed_entries": 12,
      "failed_entries": 0,
      "processed_bytes": 8192,
      "committed_paths": [],
      "staging_paths": [".sample.kite-arop_01JABCDEF0123456789012345.zip"],
      "residual_paths": [],
      "entries": []
    },
    "result": null,
    "error": null,
    "warnings": [],
    "recovery": {
      "kind": "retry",
      "safe_to_retry": true,
      "resume_supported": false,
      "staging_path": ".sample.kite-arop_01JABCDEF0123456789012345.zip",
      "last_committed_entry": null,
      "guidance": "取消或失败后可安全重试；实现不得复用未完成归档。"
    }
  },
  "events": [],
  "next_event_seq": 8,
  "events_truncated": false
}
```

`progress.processed_bytes` / `total_bytes` 的单位由 `bytes_unit` 明确：

- `archive_create`：`source_payload`，表示已读取的源文件负载字节和扫描所得总负载字节。
- `archive_extract`：`extracted_payload`，表示已写入 staging 的解压后字节和归档声明/扫描所得总字节。
- `archive_list`：`archive_input`，表示已读取的压缩归档字节；若流式扫描无法预知总量则为 `null`。

`indeterminate=true` 时百分比不可计算。调用方不得用 `processed_bytes / total_bytes` 自行猜测其他阶段的百分比。

### 3.3 进度事件

事件是 operation 的增量观察面，不替代 snapshot。`seq` 从 1 开始，在同一 operation 内严格递增。

| event type | 作用 | 必带字段 |
| --- | --- | --- |
| `started` | operation 开始 | `seq`, `at_unix_ms` |
| `phase_changed` | 进入新 phase | `phase` |
| `progress` | 有界、合并后的进度更新 | `phase`, `progress` |
| `warning` | 可继续但需要暴露的问题 | `code`, `details` |
| `cancellation_requested` | 取消已受理 | 无 |
| `cleanup_completed` | staging/备份清理结果 | `clean` |
| `completed` | 成功终态 | `result` |
| `failed` | 失败终态 | `error` |
| `cancelled` | 取消终态 | `partial` |
| `timed_out` | 超时终态 | `error`, `partial` |

```json
{
  "seq": 7,
  "at_unix_ms": 1764552004200,
  "type": "progress",
  "phase": "working",
  "progress": {
    "completed_entries": 12,
    "total_entries": 40,
    "processed_bytes": 8192,
    "total_bytes": 65536,
    "bytes_unit": "source_payload",
    "current_path": "sample/nested/data.txt",
    "indeterminate": false
  }
}
```

事件生成规则：

- 进度事件最多每 100 ms 合并一次；开始、phase 变化、取消、warning 和终态必须立即记录。
- `archive_status` 返回 `after_event_seq` 之后的事件，并给出 `next_event_seq`。
- 保留策略至少包含最近 1024 条事件以及全部生命周期、warning 和终态事件。旧进度被裁剪时返回 `events_truncated=true`，不得静默丢失终态。
- `archive_status` 是唯一事件读取入口，不为归档增加第二套 `archive_events` 能力。

### 3.4 等待、超时与进程范围

三个字段语义必须分开：

| 字段 | 所属 | 含义 |
| --- | --- | --- |
| `wait_ms` | 请求参数 | 调用最多等待多久后返回当前 snapshot；不终止 operation，范围 `0..30000`，默认 `0` |
| `operation_timeout_ms` | start 请求参数 | operation 的总工作时间预算；超时后进入 `timed_out` 并清理 |
| `ExecutionContext.deadline_unix_ms` | Core 通用上下文 | 当前请求到期的绝对时间；只限制本次 RPC/等待 |

默认 operation timeout：

- `archive_create`：24 小时。
- `archive_extract`：24 小时。
- `archive_list`：5 分钟。
- 最大可配置值：7 天。调用方只能调低部署上限，不能突破系统上限。

CLI、MCP、UI 的默认等待策略不同，但不得改变业务语义：

- CLI 友好子命令默认轮询到终态；`--no-wait` 返回运行中 snapshot。
- MCP 默认 `wait_ms=0`，客户端用 `archive_status` 长轮询。
- UI 默认 `wait_ms=0`，打开进度窗口后轮询 `archive_status`。
- `kite-cli call <tool>` 按输入中的 `wait_ms` 执行，不偷偷改成另一套完成规则。

Operation registry 属于启动它的 Core 进程。终态记录在进程存活期间至少保留 24 小时；桌面 App、MCP server 和 `kite-cli batch` 可在此期间查询。一次性 `kite-cli` 命令默认等待到终态，因此不承诺跨进程恢复运行中的工作。跨进程持久 operation journal 不属于本契约首版。

## 4. Capability Schema

### 4.1 `archive_list`

用途：只读检查归档摘要和条目，不解压到文件系统。

输入：

| 字段 | 类型 | 必填 | 默认 | 约束 |
| --- | --- | --- | --- | --- |
| `source` | `string` | 是 | - | 普通归档文件路径 |
| `format` | `"zip" \| "tar_gz"` | 否 | 由扩展名推断 | `.tgz` 推断为 `tar_gz` |
| `entry_path_prefix` | `string` | 否 | `""` | 安全相对路径前缀；空表示全部 |
| `max_entries` | `integer` | 否 | `1000` | `1..5000` |
| `cursor` | `string \| null` | 否 | `null` | 上一页返回的不透明游标 |
| `wait_ms` | `integer` | 否 | `0` | `0..30000` |
| `operation_timeout_ms` | `integer` | 否 | `300000` | `1..604800000` |
| `limits` | `object \| null` | 否 | 系统默认 | 见 6.5；只能调低 |

输出 `CoreResult.data.operation.result`：

```json
{
  "source": "C:/work/sample.zip",
  "format": "zip",
  "archive_bytes": 1234,
  "entry_count": 4,
  "matched_entry_count": 4,
  "total_uncompressed_bytes": 42,
  "entries": [
    {
      "path": "sample/",
      "kind": "directory",
      "size": 0,
      "compressed_size": 0,
      "modified_at_unix_ms": 1704067200000,
      "unix_mode": 493,
      "crc32": null
    },
    {
      "path": "sample/hello.txt",
      "kind": "file",
      "size": 6,
      "compressed_size": 6,
      "modified_at_unix_ms": 1704067200000,
      "unix_mode": 420,
      "crc32": 3631738463
    }
  ],
  "next_cursor": null,
  "truncated": false,
  "warnings": []
}
```

Entry 输出字段：

| 字段 | 类型 | 说明 |
| --- | --- | --- |
| `path` | `string` | 归档内规范相对路径；目录以 `/` 结尾 |
| `kind` | `"file" \| "directory"` | 首版仅允许这两类 |
| `size` | `integer` | 解压后字节数 |
| `compressed_size` | `integer \| null` | ZIP 可用；TAR.GZ 无逐条压缩大小时为 `null` |
| `modified_at_unix_ms` | `integer \| null` | 条目 mtime；不可用时为 `null` |
| `unix_mode` | `integer \| null` | 权限位；非 Unix 元数据时为 `null` |
| `crc32` | `integer \| null` | ZIP CRC；其他格式为 `null` |

规则：

- `archive_list` 不创建目录、不写临时文件、不解压文件。
- 返回前必须完成安全路径、链接类型、重复项、限额和格式校验；列出一个不可安全解压的归档不是成功。
- `cursor` 绑定 source 的规范路径、文件大小和修改时间。source 变化后旧 cursor 返回 `archive_cursor_stale`。
- `entry_path_prefix` 只过滤结果，不改变全归档安全校验。

### 4.2 `archive_create`

输入：

| 字段 | 类型 | 必填 | 默认 | 约束 |
| --- | --- | --- | --- | --- |
| `sources` | `string[]` | 是 | - | 非空；文件或目录；不得是根目录 |
| `destination_mode` | `"auto" \| "exact"` | 否 | `exact` | `auto` 只允许一个 source |
| `destination` | `string \| null` | 条件 | `null` | `exact` 时必填；`auto` 时必须为空 |
| `format` | `"zip" \| "tar_gz"` | 是 | - | 必须与目标扩展名一致 |
| `path_mode` | `"basename" \| "common_parent"` | 否 | `basename` | 决定归档内顶层路径 |
| `include_hidden` | `boolean` | 否 | `true` | 隐藏项仍受链接和特殊文件拒绝规则约束 |
| `overwrite` | `"fail" \| "replace" \| "unique"` | 否 | `fail` | 见 5.3 |
| `preserve_times` | `boolean` | 否 | `true` | 不支持时在 warning 中说明 |
| `wait_ms` | `integer` | 否 | `0` | `0..30000` |
| `operation_timeout_ms` | `integer` | 否 | `86400000` | `1..604800000` |
| `limits` | `object \| null` | 否 | 系统默认 | 见 6.5；只能调低 |

输出 `operation.result`：

```json
{
  "destination": "C:/work/sample.zip",
  "format": "zip",
  "top_level_entries": ["sample"],
  "entry_count": 5,
  "file_count": 4,
  "directory_count": 1,
  "source_bytes": 42,
  "archive_bytes": 1234,
  "replaced_existing": false
}
```

规则：

- 写入先落到目标同目录的 Kite-owned staging 文件，成功后一次发布。失败、取消或超时不得留下半个可被误认为成功的归档。
- `overwrite=replace` 时只有 staging 完整且校验通过才替换旧归档；失败时旧归档保持原样。
- `overwrite=unique` 从 `name.zip` 开始依次选择 `name (1).zip`、`name (2).zip`；解析后的真实 `destination` 必须在结果中返回。
- `auto` 目标规则：单文件用去扩展名后的文件名，目录用目录名；扩展名为 `.zip` 或 `.tar.gz`；应用 overwrite 策略。
- 多 source 无法生成无歧义的 `common_parent` 时返回 `archive_source_layout_invalid`，不得静默挑选公共前缀。
- ZIP 条目顺序按规范化路径排序；TAR.GZ 同样排序。这样 fixture 和进度可回归。

### 4.3 `archive_extract`

输入：

| 字段 | 类型 | 必填 | 默认 | 约束 |
| --- | --- | --- | --- | --- |
| `source` | `string` | 是 | - | 普通归档文件路径 |
| `format` | `"zip" \| "tar_gz"` | 否 | 由扩展名推断 | `.tgz` 推断为 `tar_gz` |
| `destination_mode` | `"auto_folder" \| "explicit_directory"` | 是 | - | 对应“解压到当前文件夹”/“解压到…” |
| `destination_directory` | `string \| null` | 条件 | `null` | `explicit_directory` 时必填 |
| `overwrite` | `"fail" \| "replace" \| "unique"` | 否 | `fail` | `unique` 只允许 `auto_folder` |
| `preserve_times` | `boolean` | 否 | `true` | 不支持时在 warning 中说明 |
| `wait_ms` | `integer` | 否 | `0` | `0..30000` |
| `operation_timeout_ms` | `integer` | 否 | `86400000` | `1..604800000` |
| `limits` | `object \| null` | 否 | 系统默认 | 见 6.5；只能调低 |

输出 `operation.result`：

```json
{
  "source": "C:/work/sample.zip",
  "destination_directory": "C:/work/sample",
  "format": "zip",
  "created_directories": 2,
  "extracted_files": 4,
  "extracted_bytes": 42,
  "replaced_files": 0,
  "preserved_unrelated_files": true
}
```

`destination_mode=auto_folder` 规则：

- 从归档文件名去掉 `.zip`、`.tar.gz` 或 `.tgz` 得到文件夹名。
- 在 source 所在目录创建该文件夹；`unique` 产生 `name (1)`、`name (2)`。
- 目标是独立目录时，使用 sibling staging 目录并在成功后整体 rename 发布。

`destination_mode=explicit_directory` 规则：

- 条目直接落在所选目录下，保留归档中的相对路径。
- `fail`：若任何条目将碰撞，整次 operation 在写最终目标前失败。
- `replace`：只替换发生碰撞的文件；不删除目录中与归档无关的现有项。
- 显式目标不存在时按 `create_dir_all` 语义创建，但父目录必须可写。

### 4.4 `archive_status`

输入：

| 字段 | 类型 | 必填 | 默认 | 约束 |
| --- | --- | --- | --- | --- |
| `operation_id` | `string` | 是 | - | `arop_` 前缀的不透明 id |
| `after_event_seq` | `integer` | 否 | `0` | 只返回更大的 seq |
| `wait_ms` | `integer` | 否 | `0` | `0..30000`；用于长轮询 |
| `include_events` | `boolean` | 否 | `true` | `false` 时只返回 snapshot |

输出：与 3.2 相同的 operation envelope。若 operation 已到终态，`archive_status` 本身仍是成功的只读查询；业务失败放在 `operation.error`，并由 `operation.state` 表示。

### 4.5 `archive_cancel`

输入：

| 字段 | 类型 | 必填 | 默认 | 约束 |
| --- | --- | --- | --- | --- |
| `operation_id` | `string` | 是 | - | 运行中或保留期内的 operation |
| `wait_ms` | `integer` | 否 | `5000` | `0..30000`；等待进入安全取消点或终态 |

输出：与 3.2 相同的 operation envelope，并在 `CoreResult.data` 中额外包含：

```json
{
  "operation": {},
  "events": [],
  "cancel_result": "requested",
  "already_terminal": false
}
```

`CoreResult.changed` 是 envelope 外的通用字段：首次受理取消为 `true`，重复取消或已终态为 `false`。

`cancel_result`：

- `requested`：首次受理取消。
- `already_cancelling`：此前已请求，当前未终结。
- `already_terminal`：operation 已成功、失败、取消或超时；返回原终态，不制造新终态。
- 若取消与最终提交竞争，最终状态以实际提交边界为准：提交前观察到取消则 `cancelled`，提交已完成则 `succeeded`。

## 5. Source、Destination、Format 与 Overwrite 语义

### 5.1 路径和源输入

- `archive_create.sources` 必须全部存在且可读。目录会递归展开；文件作为普通文件读取。
- 不允许把文件系统根、盘符根、UNC share 根作为 source；返回 `archive_source_root_unsupported`。
- Source 中出现符号链接、Windows reparse point/junction、special file、socket、FIFO 或设备文件时拒绝整个创建 operation。硬链接源按其普通文件内容读取，不保留硬链接关系。
- Source 在扫描后发生变化时，若大小或类型不再匹配，返回 `archive_source_changed`。仅在内容变化但可继续时记录 warning；不得把不稳定快照报告为确定性 fixture 通过。
- 目标归档不得位于任一 source 目录内部；否则返回 `archive_destination_inside_source`，防止归档写入自身扫描树。
- 归档内顶层名默认保留 source 的 basename。多个 source 的 basename 冲突时返回 `archive_source_name_collision`。
- `path_mode=common_parent` 仅在所有 source 位于同一公共父目录且有稳定相对路径时允许；否则返回 `archive_source_layout_invalid`。

### 5.2 Format 规则

规范值只有：

| 规范值 | 扩展名 | 内容 |
| --- | --- | --- |
| `zip` | `.zip` | ZIP，支持 ZIP64、deflate 和 store |
| `tar_gz` | `.tar.gz`、`.tgz` | POSIX TAR 经 Gzip 压缩 |

- `format` 省略时只按文件名扩展名推断；不根据任意文件内容猜测。
- 显式 `format` 与扩展名冲突时返回 `archive_format_mismatch`。
- `archive_create` 的 destination 扩展名必须与 `format` 匹配；不自动改名。
- `tar`、`gz`、`7z`、`rar`、加密 ZIP、分卷/多卷 ZIP、sparse TAR 等不属于首版能力，返回 `archive_format_unsupported` 或 `archive_entry_unsupported`。

### 5.3 Overwrite 与冲突矩阵

| Capability / 模式 | `fail` | `replace` | `unique` |
| --- | --- | --- | --- |
| `archive_create` | 目标存在即 `archive_destination_conflict`；不写 staging | staging 成功后替换目标文件；需要确认 | 自动选择首个不存在的同级名称 |
| `archive_extract` / `auto_folder` | 目标文件夹存在即冲突 | 替换整个自动文件夹；需要确认 | 自动选择 `name (n)` |
| `archive_extract` / `explicit_directory` | 任一目标项存在即冲突 | 仅替换碰撞文件；无关文件保留；需要确认 | 无效参数 |

冲突必须在写入最终目标前完成预检。`replace` 不得通过“先删除旧目标再开始写”实现：

- `archive_create`：旧归档保持不变，直到新 staging 完整校验并成功 rename。
- `archive_extract/auto_folder`：旧文件夹在成功前保持不变；平台不支持原子目录替换时使用备份 + 回滚。
- `archive_extract/explicit_directory`：逐文件原子替换；失败时返回已提交路径和剩余路径，不能声称整体成功。

`unique` 的命名从无后缀开始，依次尝试 `Name (1)`、`Name (2)`。名称选择和实际路径必须由 Core 完成，CLI/UI 不得复制计数器。

### 5.4 大小写、Unicode 与跨平台名称

为了让 macOS 创建的归档在 Windows 上可安全解压，采用 Kite 级别的可移植规则：

- 归档内部统一使用 `/` 分隔；反斜杠先规范化为 `/` 再校验。
- 路径按 NFC 规范化后比较，但输出保留原始可解码名称。
- Windows/macOS 两端都检测 case-insensitive 与 Unicode-normalization 碰撞，例如 `Readme.txt` 与 `README.txt`、等价组合字符。
- Windows 保留设备名（`CON`、`PRN`、`AUX`、`NUL`、`COM1`…`COM9`、`LPT1`…`LPT9`，含扩展名）和尾随点/空格在两端都拒绝。
- 路径包含 NUL、控制字符、`:`、空组件或超过 `max_path_bytes` 时拒绝。
- ZIP 名称优先使用 UTF-8 flag / Unicode Path extra；无 UTF-8 flag 时沿用 Kite 既有兼容策略：优先 UTF-8，必要时仅在 CP437 明显 mojibake 且 GBK 恢复出 CJK 时使用 GBK。无法稳定解码时返回 `archive_path_encoding_unsupported`，不得写入猜测路径。
- TAR.GZ 路径必须是有效 UTF-8；无效路径返回 `archive_path_encoding_unsupported`。

## 6. 归档路径与链接安全

### 6.1 全量预检

`archive_list` 与 `archive_extract` 必须先遍历并验证全部目标条目，再返回列表或写任何最终目标。预检至少检查：

1. 格式和归档结构可解析。
2. 每个路径是相对路径，不含 `..`、根组件、盘符或 UNC 前缀。
3. 规范化后的路径不重复，且不存在文件/目录前缀碰撞。
4. 每个条目类型是普通文件或目录。
5. 符号链接、硬链接、reparse point 等链接类型由支持范围处理或拒绝。
6. 解压后的目标仍位于目标目录 canonical root 内。
7. 资源限额未超限。
8. 目标冲突策略可安全执行。

任何一项失败都必须在写最终目标前返回结构化错误。不得先解出一部分再报告“归档不安全”。

### 6.2 链接策略

首版 `archive_create` 与 `archive_extract` 都采用 `link_policy=reject`：

- 创建时遇到源树中的 symlink、junction、reparse point 返回 `archive_symlink_unsupported`。
- 解压时遇到 ZIP symlink、TAR symlink 或 hardlink 返回 `archive_symlink_unsupported`。
- 不跟随链接目标，不把绝对链接目标、`..` 链接目标或外部目录内容写进归档/目标目录。
- 不支持在目标目录中穿过已有 symlink/junction 写入文件；返回 `archive_destination_unsafe`。
- 对已有普通文件/目录，只允许在明确 overwrite 规则下替换；不修改无关项。

未来若支持链接，必须新增明确策略、测试和错误码；不能由平台 UI 私自决定“跟随”或“跳过”。

### 6.3 目标根约束

- `archive_extract` 的 canonical destination root 必须在开始提交前确定。
- 每个父目录在创建前检查 `symlink_metadata` / reparse point，确保不会通过目标目录内的链接逃逸。
- 最终文件使用 create-new 或明确的 atomic replace；不使用可能跟随目标链接的普通 open。
- Windows 对目标路径做 reserved-name、尾随点/空格和 device-path 检查；macOS 也执行同一规则以保证双平台一致。
- 如果目标路径本身不是目录，返回 `archive_destination_invalid`。

### 6.4 Staging 与提交点

- 创建：staging 文件与目标同目录，名称包含 operation id；成功完成 central directory / TAR footer 后 rename 发布。
- 解压：staging 目录位于目标父目录下，不进入 source archive 所在目录的扫描范围；完成后按 5.3 提交。
- 取消、超时和失败都要在安全点清理 staging；清理失败不掩盖主结果，但必须返回 `archive_cleanup_failed` warning 和 `residual_paths`。
- staging 只允许 Kite 当前 operation 使用；不得把残留 staging 当作可恢复的正式归档。

### 6.5 资源限额

默认 deployment ceiling 如下；输入 `limits` 只能调低：

| 限制 | 默认 |
| --- | --- |
| `max_entries` | `100000` |
| `max_uncompressed_bytes` | `137438953472`（128 GiB） |
| `max_path_bytes` | `16384` |
| `max_compression_ratio` | `1000`（仅解压，已知大小时检查） |

超限必须在写最终目标前返回 `archive_limit_exceeded`，`details` 至少包含 `limit`、`actual`、`entry_path`（适用时）。压缩归档写入时同样受 `max_entries` 和 `max_uncompressed_bytes` 约束。

## 7. 只读、破坏性、幂等与取消语义

### 7.1 Capability 行为矩阵

| 行为 | `archive_list` | `archive_create` | `archive_extract` | `archive_status` | `archive_cancel` |
| --- | --- | --- | --- | --- | --- |
| `CoreResult.changed` | `false` | 受理任务时为 `true` | 受理任务时为 `true` | `false` | 首次受理时为 `true`，否则 `false` |
| 文件系统副作用 | 无 | staging + 最终归档 | staging + 最终目录内容 | 无 | 只清理 Kite-owned staging / 停止工作 |
| `read_only` 模式 | 允许 | `read_only_mode` | `read_only_mode` | 允许 | `read_only_mode` |
| 需要 `confirmed` | 否 | 是 | 是 | 否 | 否 |
| 可取消 | 是 | 是 | 是 | 不适用 | operation 本身幂等 |
| 成功可安全重试 | 是 | 需 idempotency key | 需 idempotency key | 是 | 是 |

确认和只读规则由 Core API 统一执行，CLI/MCP/UI 不得通过自己的分支绕过：

- `kite-cli --read-only call archive_list ...` 成功。
- `kite-cli --read-only call archive_create ...` 返回 `read_only_mode`，退出码 3。
- `kite-cli --confirm` 是写操作的显式用户确认；缺少时返回 `confirmation_required`，退出码 3。
- UI 的菜单点击只能生成一次能力请求；替换已有归档/目录时，UI 追加“确认替换”对话框，但不重新实现覆盖规则。

### 7.2 取消语义

- `archive_cancel` 只设置取消标志并等待安全检查点，不强杀线程、不直接删除用户文件。
- `archive_list` 在扫描条目之间检查取消。
- `archive_create` 在扫描文件、复制 chunk、完成归档前后检查；取消时清理 staging，不发布目标。
- `archive_extract` 在预检、解压到 staging、提交每个条目之间检查；取消发生在提交前则目标保持不变，发生在提交中则返回准确的 `committed_paths`。
- 已进入不可中断的单次系统调用时，取消在调用返回后生效。
- `archive_cancel` 返回 `cancelling` 表示已受理；返回 `succeeded`/`failed`/`cancelled`/`timed_out` 表示终态竞争已有结果。

### 7.3 超时语义

- `operation_timeout_ms` 到期后，后台 worker 设置取消标志并进入 `timed_out`，`operation.error.code` 为 `archive_timeout`，与用户取消共用清理路径。
- 请求的 `deadline_unix_ms` 到期只终止本次等待；如果 operation 已创建，错误 `details` 必须包含 `operation_id` 和当前 snapshot，便于调用方继续查询。
- `archive_status` 的 `wait_ms` 不改变 `operation_timeout_ms`。
- 超时终态不得报告 `succeeded`，即使 staging 中已有可读数据。

### 7.4 部分结果

| capability | 取消/失败时可返回的部分结果 |
| --- | --- |
| `archive_list` | 已安全扫描的摘要与条目；`truncated=true` |
| `archive_create` | 已完成条目/字节、staging 路径；`result=null` |
| `archive_extract` | 已提交路径、未提交路径、staging 路径、替换数量；不把未完成文件算成功 |

部分结果只用于恢复和诊断，不等同于正式成功结果。任何 `partial` 都带 `as_of_event_seq`，调用方不得按字段存在与否推断操作已提交。

### 7.5 恢复点

`CoreResult.recovery_point` 对五个 capability 都返回 `operation_id`；`operation.recovery` 给出可执行恢复信息：

- `kind=retry`：staging 已清理或可安全丢弃，重复原请求即可。
- `kind=cleanup`：终态已确定但残留 staging/备份，按 `residual_paths` 清理后再重试。
- `kind=resume_commit`：解压提交阶段中断；根据 `last_committed_entry` 和 `committed_paths` 决定跳过、替换或换目标目录。
- `resume_supported`：首版创建与解压都返回 `false`。ZIP/TAR.GZ 不支持从半个压缩流继续；恢复是“安全重试”而非字节级续写。
- 恢复不得自动删除用户已有文件；`replace` 恢复仍必须重新确认。

## 8. Core、CLI 与平台边界

### 8.1 Core

- 归档领域实现只负责 ZIP/TAR.GZ 的真实规则、路径校验、staging、取消和统计。
- `CoreApi` 负责注册表、Schema、`read_only`、`confirmed`、deadline、idempotency key、operation registry 和错误映射。
- Operation registry 与 `archive` 领域共享 operation id，不另造 UI task id。
- 输出不得包含平台文案；UI 文案由状态、phase 和错误 code 映射。

### 8.2 CLI

CLI 只做参数适配、输出格式和等待编排：

- stdout 只写 JSON 成功/进度/最终结果。
- stderr 只写结构化错误和诊断。
- 退出码沿用 [Core API 与多端外壳](core-api.md) 的通用映射。
- 友好子命令可以轮询 `archive_status`，但不得自己判断路径冲突、覆盖策略或归档格式。
- `kite-cli batch` 内保持同一 Core 进程，因此可先启动再查询/取消。

### 8.3 平台层

Windows 与 macOS 的差异只允许存在于：

- 原生路径选择器、菜单呈现、窗口和动画。
- 文件系统权限/锁的领域映射。
- 平台特定的 staging/rename 实现细节。

不得在平台层出现独立的覆盖、取消、进度或错误状态机。

### 8.4 外部工具边界

以下程序不是 `archive_*` 的事实源、依赖或回退：

- WinRAR、7-Zip、Bandizip、macOS Archive Utility、`ditto`、`tar`、`zip`、`unzip`、PowerShell `Expand-Archive`。
- 它们的可用性不改变 capability 是否可用；其错误字符串不映射为 Kite 归档错误。
- “在工具中打开”只能走 tool registry 的 `open.in` 路径，属于 UI/工具启动能力，不进入 `archive_create` / `archive_extract`。
- 更新器的 ZIP 解压属于后续 updater capability，不应把其 helper 当作本契约的共享实现；本契约实现也不得偷偷调用该 helper 完成用户归档动作。

## 9. 稳定错误码与恢复建议

错误使用现有 `CoreError { kind, code, message, retryable, recovery, details }`。业务 code 稳定；`message` 和 `recovery` 可以本地化，但不得替代 code。`details` 只放结构化字段，例如 `path`、`entry_path`、`operation_id`、`expected`、`actual`、`limit`。

实现必须使用下表显式映射 `CoreErrorKind`，不能依赖当前按 code 子串推断 kind 的兜底逻辑，否则 `archive_unsafe_path` 等 code 可能被误归类为 External。

| Code | CoreErrorKind | CLI exit | retryable | 恢复建议 |
| --- | --- | ---: | --- | --- |
| `invalid_arguments` | InvalidInput | 2 | 否 | 修正字段/枚举/范围后重试 |
| `archive_internal_error` | Internal | 1 | 否 | 收集 trace_id 和 operation_id，报告实现缺陷 |
| `read_only_mode` | Forbidden | 3 | 否 | 获得写授权并移除只读模式 |
| `confirmation_required` | Forbidden | 3 | 否 | 由用户确认后用 `confirmed=true` 重试 |
| `idempotency_conflict` | Conflict | 5 | 否 | 换新 key，或使用同一 key 重发完全相同请求 |
| `archive_source_not_found` | NotFound | 4 | 否 | 重新选择已存在的 source |
| `archive_source_not_file` | InvalidInput | 2 | 否 | 对解压/列表选择普通归档文件 |
| `archive_source_unreadable` | Forbidden | 3 | 否 | 检查读权限、锁、云占位状态 |
| `archive_source_root_unsupported` | InvalidInput | 2 | 否 | 选择根目录下的具体文件或目录 |
| `archive_source_layout_invalid` | InvalidInput | 2 | 否 | 改用 `basename` 或提供可确定公共父目录 |
| `archive_source_name_collision` | InvalidInput | 2 | 否 | 改名或拆分 source |
| `archive_source_changed` | Conflict | 5 | 是 | 等待 source 稳定后用新 idempotency key 重新发起 |
| `archive_format_unsupported` | InvalidInput | 2 | 否 | 使用 ZIP 或 TAR.GZ |
| `archive_format_mismatch` | InvalidInput | 2 | 否 | 使 `format` 与目标扩展名一致 |
| `archive_destination_invalid` | InvalidInput | 2 | 否 | 选择普通文件/目录作为目标 |
| `archive_destination_inside_source` | InvalidInput | 2 | 否 | 把目标移到 source 树之外 |
| `archive_destination_conflict` | Conflict | 5 | 是 | 改 `fail` 为 `replace`/`unique`，或换目标 |
| `archive_destination_locked` | Conflict | 5 | 是 | 关闭占用目标的应用后重试 |
| `archive_destination_unsafe` | InvalidInput | 2 | 否 | 选择不含符号链接/junction 的目标目录 |
| `archive_unsafe_path` | InvalidInput | 2 | 否 | 拒绝该归档；不要尝试提取 |
| `archive_path_collision` | InvalidInput | 2 | 否 | 拒绝重复、大小写或文件/目录前缀碰撞的归档 |
| `archive_symlink_unsupported` | InvalidInput | 2 | 否 | 移除外链/链接条目或改用普通文件 |
| `archive_path_encoding_unsupported` | InvalidInput | 2 | 否 | 重新生成 UTF-8 路径归档 |
| `archive_path_not_utf8` | InvalidInput | 2 | 否 | 将 API 输入路径规范化为 UTF-8 |
| `archive_duplicate_entry` | InvalidInput | 2 | 否 | 重新打包，去除重复条目 |
| `archive_entry_unsupported` | InvalidInput | 2 | 否 | 去除设备、FIFO、sparse、加密等条目 |
| `archive_encrypted_unsupported` | InvalidInput | 2 | 否 | 使用未加密归档；首版不接收密码 |
| `archive_corrupt` | InvalidInput | 2 | 否 | 重新下载或重新生成归档 |
| `archive_limit_exceeded` | InvalidInput | 2 | 否 | 降低条目/字节数，或在系统授权上限内调整 limits |
| `archive_cursor_stale` | Conflict | 5 | 是 | 丢弃旧 cursor，从新的 `archive_list` 重新开始 |
| `archive_operation_not_found` | NotFound | 4 | 否 | 检查 operation_id；跨进程 operation 不受支持 |
| `archive_io_error` | External | 6 | 是 | 检查磁盘空间/权限/路径后重试 |
| `archive_cleanup_failed` | External | 6 | 是 | 按 `residual_paths` 清理 staging/备份后重试 |
| `archive_partial_commit` | External | 6 | 否 | 检查 `committed_paths`，用 `replace` 或换目录完成恢复 |
| `archive_timeout` | Timeout | 7 | 是 | 增加 timeout，或拆分工作后重试 |
| `archive_cancelled` | Cancelled | 130 | 是 | 重新发起需要的工作；先检查 partial 路径 |

额外规则：

- `archive_status` 查询一个已失败 operation 时仍返回成功响应；调用方读取 `operation.state` / `operation.error`。这样 MCP/批量脚本可以稳定取得失败详情，而不丢失 operation id。
- 终态 `failed` 的案件中，若已有文件提交，必须同时返回 `archive_partial_commit`，并附 `committed_paths`、`staging_paths` 和 `residual_paths`；不得只返回一个泛化的 `archive_io_error`。
- `archive_cleanup_failed` 不得覆盖成功/已取消的主终态；作为 `warnings[]` 和 `recovery.kind=cleanup` 返回。仅当它成为主错误时才按表中退出码 6 处理。
- 任何非预期 panic/序列化错误映射为 `Internal` 和稳定 `archive_internal_error`，由 CLI 退出码 1 处理；不能把堆栈或平台错误字符串当业务 code。

## 10. CLI 契约与示例

目标 CLI 糖（后续实现；不改变 Core 业务）：

```text
kite-cli archive list <source> [--format zip|tar_gz] [--max-entries N] [--cursor CURSOR]
kite-cli archive create <source>... [--destination PATH | --auto-destination]
    --format zip|tar_gz [--overwrite fail|replace|unique] [--no-wait]
kite-cli archive extract <source> --here|--destination DIR
    [--format zip|tar_gz] [--overwrite fail|replace|unique] [--no-wait]
kite-cli archive status <operation-id> [--after-event-seq N] [--wait-ms N]
kite-cli archive cancel <operation-id> [--wait-ms N]
```

`kite-cli call <tool> --args '<json>'` 始终是基线；上述子命令只做参数糖、等待和错误退出码映射。

友好 create/list/extract 子命令若观察到终态失败，按 `operation.error.kind` 使用通用退出码；`--no-wait` 成功受理即退出 0。`archive_status` 查询成功即退出 0，即使被查询 operation 已失败；脚本读取 `operation.error` 决定下一步。

### 10.1 成功：创建、列表、解压

```bash
# 创建 ZIP（写操作必须确认）
kite-cli --confirm archive create ./sample \
  --destination ./sample.zip \
  --format zip \
  --overwrite fail

# 列表（只读）
kite-cli --read-only archive list ./sample.zip --format zip --max-entries 100

# 解压到自动创建的同级文件夹
kite-cli --confirm archive extract ./sample.zip --here --overwrite unique
```

stdout 示例（最终快照）：

```json
{
  "trace_id": "cli-1",
  "data": {
    "operation": {
      "operation_id": "arop_01JABCDEF0123456789012345",
      "tool": "archive_create",
      "state": "succeeded",
      "phase": "cleanup",
      "result": {
        "destination": "/work/sample.zip",
        "format": "zip",
        "entry_count": 5,
        "file_count": 4,
        "directory_count": 1,
        "source_bytes": 42,
        "archive_bytes": 1234,
        "replaced_existing": false
      },
      "error": null
    },
    "events": [{ "seq": 9, "type": "completed", "at_unix_ms": 1764552005000 }],
    "next_event_seq": 10,
    "events_truncated": false
  },
  "changed": true,
  "idempotent_replay": false,
  "recovery_point": "arop_01JABCDEF0123456789012345"
}
```

### 10.2 冲突错误

```bash
kite-cli --confirm archive create ./sample \
  --destination ./sample.zip --format zip --overwrite fail
# exit: 5
```

stderr：

```json
{
  "kind": "Conflict",
  "code": "archive_destination_conflict",
  "message": "destination already exists",
  "retryable": true,
  "recovery": "Choose overwrite=replace or overwrite=unique, or select another destination.",
  "details": {
    "path": "/work/sample.zip",
    "existing_kind": "file"
  }
}
```

### 10.3 只读模式

```bash
# 允许
kite-cli --read-only archive list ./sample.zip
# exit: 0

# 拒绝
kite-cli --read-only archive extract ./sample.zip --here
# exit: 3
# stderr.code: read_only_mode
```

### 10.4 确认

```bash
# 缺少确认
kite-cli archive extract ./sample.zip --destination ./out --overwrite replace
# exit: 3, stderr.code: confirmation_required

# 用户确认替换后
kite-cli --confirm archive extract ./sample.zip \
  --destination ./out --overwrite replace
```

### 10.5 取消与超时

```bash
# 不等待启动任务
kite-cli --confirm archive create ./large-tree \
  --destination ./large-tree.tar.gz --format tar_gz --no-wait
# stdout 给出 operation_id

# operation_id 必须来自同一长生命周期 Core；在 batch/脚本中查询或取消
kite-cli archive status arop_01JABCDEF0123456789012345 \
  --after-event-seq 0 --wait-ms 30000
kite-cli archive cancel arop_01JABCDEF0123456789012345 --wait-ms 30000
```

取消终态：

```json
{
  "state": "cancelled",
  "error": { "kind": "Cancelled", "code": "archive_cancelled" },
  "partial": {
    "completed_entries": 120,
    "failed_entries": 0,
    "processed_bytes": 4096,
    "committed_paths": [],
    "staging_paths": [],
    "residual_paths": []
  }
}
```

如果友好子命令正在等待该 operation 并以取消终态结束，退出码为 130；`archive cancel` 本身只要成功受理或返回已终态就退出 0，由 JSON 的 `cancel_result` 和 operation state 表达结果。

## 11. MCP 暴露期望

五个 capability 必须由同一个 `tool_specs()` 注册表自动出现在 MCP `tools/list`，不得维护第二份 MCP 工具表。

| Tool | `readOnlyHint` | `destructiveHint` | `idempotentHint` | `openWorldHint` |
| --- | --- | --- | --- | --- |
| `archive_list` | `true` | `false` | `true` | `false` |
| `archive_create` | `false` | `true` | `false` | `false` |
| `archive_extract` | `false` | `true` | `false` | `false` |
| `archive_status` | `true` | `false` | `true` | `false` |
| `archive_cancel` | `false` | `false` | `true` | `false` |

MCP 协议行为：

- `tools/call archive_create` / `archive_extract` 必须带 `_meta.confirmed=true`；服务级 `--read-only` 不可被 `_meta` 覆盖。
- 启动请求成功受理时 `isError=false`，即使 operation 可能在之后失败。返回 `structuredContent` 的 operation envelope。
- `archive_status` 是长轮询接口；建议 `wait_ms=30000`，客户端按 `next_event_seq` 读取增量事件。
- 终态业务失败通过 `structuredContent.operation.error` 表达；`archive_status` 查询本身仍成功。只有协议错误或无法查询 operation 时才返回 `isError=true`。
- MCP 不新增归档 Resources；operation snapshot 通过工具响应读取。若未来需要 resource，必须从同一个 operation registry 投影，不能成为第二事实源。
- `tools/list` 必须显示五个名称、封闭 object Schema 和上述 annotations；CI 快照必须更新 `CORE_API_CONTRACT_VERSION`。

## 12. Windows / macOS UI 映射

同一 action id 必须映射到同一 capability：

| UI action id | Windows GPUI | macOS SwiftUI/AppKit | Canonical capability |
| --- | --- | --- | --- |
| `archive.compress.zip` | 右键菜单 “ZIP (.zip)” | `KiteContextMenu` 菜单项 | `archive_create`, `format=zip`, `destination_mode=auto`, `overwrite=unique` |
| `archive.compress.tar-gz` | 右键菜单 “TAR.GZ (.tar.gz)” | `KiteContextMenu` 菜单项 | `archive_create`, `format=tar_gz`, `destination_mode=auto`, `overwrite=unique` |
| `archive.extract-here` | 右键菜单 “解压到当前文件夹” | `KiteContextMenu` 菜单项 | `archive_extract`, `destination_mode=auto_folder`, `overwrite=unique` |
| `archive.extract-to` | 目录选择器后执行 | 目录选择器后执行 | `archive_extract`, `destination_mode=explicit_directory`, selected destination |
| 进度窗口“取消” | `archive_progress_window` | `KiteArchiveProgressWindow` | `archive_cancel` |
| 进度刷新 | GPUI operation poller | SwiftUI timeline poller | `archive_status`, `after_event_seq` |

UI 通过进程内 `CoreClient`（Windows）或 UniFFI Core 客户端（macOS）调用能力，不启动 CLI 子进程。进度窗口只消费 operation snapshot/events，不保存第二套业务状态。

### 12.1 Windows

- Action 定义当前位于 `src/context_menu_model.rs`，分发位于 `src/actions.rs` / `src/app.rs`。
- `src/app.rs` 当前直接调用 `archive::compress_with_progress`、`archive::extract_with_progress` 和 `archive::extract_here_with_progress`；迁移后必须改为 `CoreClient` 发起 `archive_create` / `archive_extract`，再用 `archive_status` 驱动 `src/archive_progress_window.rs`。
- `archive_progress_window` 只接收 operation snapshot/events；取消按钮调用 `archive_cancel`。不得再让窗口自己保存业务完成状态。
- 目标/目录选择器仍属 UI shell；选择结果作为 capability 参数提交。

### 12.2 macOS

- `KiteContextMenu.swift` 当前将 `archive.*` action 交给 `KiteModel.compress` / `extract`。
- `KiteModel.swift` 当前直接调用 UniFFI `compressPathWithProgress` / `extractArchiveWithProgress`；迁移后必须通过这些 FFI 调用同一 Core capability，而不是在 Swift 中判断格式、冲突或路径安全。
- `KiteArchiveProgressWindow.swift` 当前轮询 `ArchiveProgressMonitor` snapshot；迁移后轮询 `archive_status`，显示同一 phase/progress，并把取消按钮映射到 `archive_cancel`。
- macOS 的 `KitePlatform.archiveFormat` 可以用于菜单可用性提示，但最终格式解析和错误必须由 Core 给出；不能在 Swift 中绕过 `archive_format_mismatch`。

### 12.3 UI-only 例外

以下保持在 UI shell，不进入 capability 业务状态机：

- 菜单布局、图标、键盘、焦点、实时预览。
- “压缩”“解压”进度窗口的标题、颜色、动画、字体、布局。
- 原生文件/目录选择器的呈现。
- 系统“打开方式/在工具中打开”的工具选择。
- 屏幕阅读器标签和可访问性表达。

这些例外不得直接读写归档文件或决定覆盖/取消/恢复语义。

## 13. 确定性 fixture 矩阵与 Definition of Done

### 13.1 Fixture 规范

固定 source tree（后续实现 PR 创建）：

```text
tests/fixtures/archive/source-v1/
  hello.txt                  # bytes: "hello\n"
  empty.txt                  # zero bytes
  nested/data.txt            # bytes: "data\n"
  empty-dir/
  unicode/你好.txt            # UTF-8
```

固定元数据：

- 内容 SHA-256 写入 fixture manifest。
- 条目顺序按规范化相对路径排序。
- `modified_at_unix_ms=1704067200000`（2024-01-01T00:00:00Z）。
- 普通文件 mode `0644`，目录 mode `0755`（TAR/Unix 元数据可用时）。
- gzip header 的 mtime 固定为 0；ZIP 不写入随机器时间/主机波动而变化的额外字段。
- 断言优先使用规范化 entry manifest（path、kind、size、payload SHA-256、mode、normalized mtime）；ZIP/TAR.GZ 原始字节哈希只在固定工具链和固定元数据策略下作为补充 golden。

至少提供：

- `sample-v1.zip`：UTF-8 路径、目录、空文件、嵌套文件。
- `sample-v1.tar.gz`：相同内容，用于交叉 round-trip。
- `unsafe-traversal.zip`：包含 `../escape.txt`。
- `unsafe-traversal.tar.gz`：包含 `../escape.txt`。
- `unsafe-symlink.zip`、`unsafe-symlink.tar.gz`：包含 symlink/hardlink 条目。
- `duplicate-path.zip`、`duplicate-path.tar.gz`：包含重复或大小写碰撞条目。
- `encrypted-v1.zip`：加密条目（应拒绝）。
- `corrupt-v1.zip`、`corrupt-v1.tar.gz`：截断 central directory/gzip stream。
- `legacy-gbk.zip`、`unicode-path-extra.zip`：固定原始名称字节，验证解码和碰撞。

### 13.2 回归矩阵

| # | 场景 | 输入 | 期望 |
| ---: | --- | --- | --- |
| 1 | ZIP 创建/list/extract round-trip | `source-v1` | 路径、内容、空目录、统计一致 |
| 2 | TAR.GZ 创建/list/extract round-trip | `source-v1` | 与 ZIP 语义一致 |
| 3 | ZIP list 分页 | `sample-v1.zip`，`max_entries=2` | `truncated=true`，cursor 可取下一页且不重复 |
| 4 | TAR.GZ list 压缩输入进度 | `sample-v1.tar.gz`，`wait_ms=0` 后轮询 status | 收到 operation/phase/bytes 事件，终态成功 |
| 5 | 创建冲突 `fail` | 目标已存在 | `archive_destination_conflict`，旧目标未变 |
| 6 | 创建 `replace` 失败回滚 | 目标已存在，staging 写入失败 | 返回错误，旧目标字节不变 |
| 7 | 创建 `unique` | 目标已存在 | 返回 `name (1)` 等真实路径 |
| 8 | 解压到 auto folder 冲突 | 同名文件夹存在 | `fail` 冲突；`unique` 新目录 |
| 9 | 显式目录 merge | 已有无关文件 | 成功时无关文件保留；碰撞按策略处理 |
| 10 | 取消 create | 可控制 chunk/entry 的 fixture | state=`cancelled`，目标不存在，staging 清理或列出 residual |
| 11 | 取消 extract 提交中 | 可控制提交条目的 fixture | partial 准确，未提交路径不报告为成功 |
| 12 | operation timeout | 1 ms 或 fake clock + 大 fixture | state=`timed_out`，`archive_timeout`，清理完成 |
| 13 | 路径遍历 | `unsafe-traversal.*` | `archive_unsafe_path`，目标目录无任何条目 |
| 14 | symlink/hardlink | `unsafe-symlink.*` | `archive_symlink_unsupported`，目标目录不变 |
| 15 | 重复/大小写碰撞 | `duplicate-path.*` | `archive_duplicate_entry` 或 `archive_path_collision` |
| 16 | ZIP 名称解码 | `legacy-gbk.zip`、`unicode-path-extra.zip` | 只输出安全、可解释名称；碰撞可拒绝 |
| 17 | 大小/条目限额 | 超 `max_entries` / `max_uncompressed_bytes` | `archive_limit_exceeded`，不写最终目标 |
| 18 | read-only / confirm | CLI 调用五个 capability | 只读允许 list/status；写操作返回 `read_only_mode`/`confirmation_required` |
| 19 | CLI 错误路径 | 冲突、损坏、取消、超时 | stdout 无成功结果，stderr 有稳定 code，exit code 对齐 9 节 |
| 20 | MCP 注册表 | `tools/list` + 五个 `tools/call` | 名称、Schema、annotations 一致；数据和错误形状一致 |
| 21 | UI 映射静态检查 | Windows/macOS action 定义 | 四个右键 action 和取消均映射到同一 capability id |
| 22 | 外部工具隔离 | 无 WinRAR/7-Zip/系统归档工具环境 | 归档 fixture 仍全部通过 |

### 13.3 Definition of Done

以下全部满足后，Issue #281 才能从契约进入“已实现”状态：

- [x] 五个 capability 已进入 `tool_specs()`，Schema 为封闭 object，`CORE_API_CONTRACT_VERSION` 和快照已更新。
- [ ] `src/archive.rs` 不再直接暴露为 UI 的事实源；业务规则只经 Core API 调用。
- [x] CLI 在无 UI 环境完成 create、list、extract，并覆盖冲突、只读、确认、取消和超时；临时 fixture 回归位于 `tests/core_api_archive.rs`。
- [ ] ZIP 与 TAR.GZ 的确定性 fixtures 在 Windows/macOS 双平台 CI 上通过；当前实现 PR 已在 Windows 本地验证，等待双平台 CI 证据。
- [x] 路径遍历、ZIP symlink、重复路径、限额和 staging 清理测试通过。
- [x] `archive_status` snapshot、partial、timeout 和 operation registry 字段有回归测试。
- [x] `kite-mcp tools/list` 和 `tools/call` 暴露同一注册表；annotations 与本节一致。
- [x] Windows 右键 action 和 macOS 右键 action 都使用同一 capability id；进度窗口的取消按钮可用。
- [x] 直接 UI 调用 `archive::compress_with_progress` / `extract_with_progress` 的路径已移除；平台选择器/动画仍只在 UI shell。
- [x] 迁移矩阵将“压缩/解压”更新为完整已迁移。
- [x] 不依赖 WinRAR、7-Zip、系统 `tar`/`zip`、`ditto` 或 `Expand-Archive` 完成能力主路径。

## 14. 非目标与外部工具边界

首版明确不做：

- RAR、7z、LZH、CAB、DMG、ISO、单文件 `.gz`、未压缩 `.tar`、分卷/多卷和自解压归档。
- 加密、密码、证书、压缩包内编辑、重命名、删除、追加。
- symlink、hardlink、junction、reparse point、设备文件、FIFO、socket、sparse 条目的创建或恢复。
- ACL、xattr、resource fork、Windows alternate data stream、完整时间戳/权限保真。
- 断点续写半个 ZIP/TAR.GZ 流；首版恢复是安全重试和提交阶段 partial 恢复。
- 自动调用外部归档程序、自动安装工具、解析外部工具日志或把外部工具当作 fallback。
- 纯 UI 的动画、布局、菜单视觉和系统文件选择器进入 Core API。
- 在未完成 Windows/macOS 验收前宣称“归档能力已迁移”。

外部工具只可通过现有 tool registry 的 `open.in` / “打开方式”启动。它们打开的是用户文件，不是 Kite 能力的执行路径；其成功/失败、进度和恢复语义不属于 `archive_*`。

## 15. 实施拆分建议

后续实现按以下垂直切片拆 PR，避免再次形成 UI-only 归档路径：

1. Core registry + shared operation/error DTO + `archive_list`（只读最小闭环）。
2. `archive_create` staging/commit + cancellation/timeout + ZIP/TAR.GZ fixtures。
3. `archive_extract` 全量预检、staging、冲突和 recovery。
4. CLI 五个 capability 与退出码/只读/确认/取消回归。
5. MCP registry/annotations/长轮询验收。
6. Windows GPUI 与 macOS SwiftUI 映射、进度窗口和取消按钮验收。

每一步必须先通过 Core/CLI 契约测试，再接入 UI；UI 截图不能替代 CLI 和 fixture 证据。
