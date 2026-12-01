# 搜索能力契约

- 状态：契约已定义；Core API、CLI 与 MCP 已形成垂直切片，双平台 UI 迁移待实现
- Issue：[#280](https://github.com/wyz541/Kite/issues/280)
- 父 Issue：[#275](https://github.com/wyz541/Kite/issues/275)
- 上位约束：[能力契约与 CLI 验收](capability-contract.md)
- Core API：[Kite Core API 与多端外壳](core-api.md)
- 现有实现背景：[全局名称与内容搜索](content-search.md)
- 上位原则：[Kite 项目宪法](../design/manifesto.md)

## 结论

Kite 拥有搜索能力及其业务语义。Kensaku CLI、Kensaku daemon、Tantivy、Everything、Windows Search、Spotlight、`mdfind` 和文件遍历都只是内部 provider；它们不是 Kite 能力的事实源。

同一组 `search_*` capability 必须同时服务于：

1. `kite-cli` 的无 UI 回归与自动化。
2. `kite-mcp` 的自动发现与调用。
3. Windows GPUI 和 macOS SwiftUI 的全局搜索与分栏搜索。
4. 未来 Web、移动端或其他 shell。

```text
UI scope adapter / CLI arguments / MCP arguments
                    │
                    ▼
           search_* capabilities
    schema + normalization + filters + errors
                    │
        ┌───────────┼────────────┐
        ▼           ▼            ▼
   name index   content index  live fallback
        │           │            │
        └───────────┴────────────┘
                    │
             normalized results
```

UI 可以把“当前文件夹”“收藏文件夹”“本地磁盘”等用户意图解析为根目录集合，但不得自行实现第二套搜索状态机、排名、去重、过滤或取消规则。

## 能力清单

| 能力标识 | 用户意图 | 只读 | 破坏性 | 幂等 | 可取消 | `changed` |
| --- | --- | --- | --- | --- | --- | --- |
| `search_status` | 查询索引、覆盖率和请求状态 | 是 | 否 | 是 | 否 | 总是 `false` |
| `search_rebuild` | 准备、增量更新或完整重建派生索引 | 否 | 否，仅限派生索引 | 是 | 是 | 新请求或索引状态实际推进时为 `true` |
| `search_names` | 按文件名搜索文件或文件夹 | 是 | 否 | 是 | 是 | 总是 `false` |
| `search_content` | 按文件内容搜索文本匹配 | 是 | 否 | 是 | 是 | 总是 `false` |
| `search_events` | 读取请求进度和终态事件 | 是 | 否 | 是 | 否 | 总是 `false` |
| `search_cancel` | 取消一个仍在运行的搜索或重建请求 | 否 | 否 | 是 | 否 | 活跃请求实际进入取消时为 `true` |

`search_rebuild` 只修改 Kite 可重新生成的派生索引，不修改用户文件、收藏、设置或其他业务数据，因此不要求破坏性确认。`mode=full` 可以清空选中根目录的派生索引后再扫描，但必须保留可恢复语义。

`search_cancel` 不是只读能力，因为它改变活跃请求的生命周期。`kite-cli --read-only` 和 `kite-mcp --read-only` 必须拒绝该能力。只读调用方应使用 deadline、进程信号或同步调用的超时来停止等待。

## 公共 Schema 约定

所有能力使用 `schema_version = 1`。时间均为 Unix 毫秒；路径为绝对路径；JSON 字段使用 `snake_case`；枚举值使用稳定的小写 ASCII 标识。

Core API 返回统一 `CoreResult`，本文件中的示例描述 `arguments` 和 `CoreResult.data`。CLI 和 MCP 不得添加仅属于自己的搜索字段。

```json
{
  "trace_id": "trace-search-001",
  "data": {},
  "state": null,
  "changed": false,
  "idempotent_replay": false,
  "recovery_point": null
}
```

公共对象：

| 对象 | 字段 | 语义 |
| --- | --- | --- |
| `scope` | `roots` | 非空字符串数组；CLI 先相对当前工作目录解析，Core API 只接收绝对路径 |
| `filters` | `kind` | `all`、`folders`、`documents`、`source_code`、`markdown`、`images`、`media` |
| `filters` | `modified_within_seconds` | `null` 或正整数；Core API 在请求受理时转换为固定 `modified_after_unix_ms` |
| `progress` | `phase` | `queued`、`discovering`、`scanning`、`extracting`、`committing`、`paused`、`cancelling`、`ready`、`error` |
| `progress` | `processed` / `total` | 非负整数或 `null`；`total` 未知时 `indeterminate=true` |
| `progress` | `unit` | `files`、`bytes`、`documents` |
| `coverage` | `state` | `complete`、`partial`、`unavailable` |
| `execution` | `state` | `queued`、`running`、`completed`、`cancelled`；失败走 `CoreError` |
| `execution` | `result` | 终态结果；运行中为 `null` |
| `execution` | `request_id` | 调用方可提供唯一 ASCII id；省略时由 Core API 生成，仅在当前进程有效 |
| `execution` | `latest_event_sequence` | 本次执行已经产生的最新事件序号；`0` 表示尚无事件 |

## 确定性范围与根目录语义

1. UI 先把用户范围解析为显式根目录；Core API 不接受“收藏”“磁盘”等平台菜单概念。
2. Core API 保留调用方传入的根目录顺序；对每个根目录做绝对化、词法规范化和可解析时的文件系统规范化。
3. Windows 路径去重不区分大小写并统一分隔符；macOS/Linux 保留大小写，按平台路径身份去重。
4. 空根目录被忽略。若一个根目录被另一个更浅的已选根目录包含，则删除较深根目录。
5. 输出 `effective_scope.roots` 为最终根目录顺序；所有结果只出现一次。
6. 结果中的 `root` 必须是最浅的最终选中根目录，且结果路径必须位于该根目录之下。
7. 不存在、不是目录或不可访问的根目录写入 `coverage.roots`。部分根有效时继续搜索并令 `partial=true`；全部无效时返回 `SEARCH_SCOPE_EMPTY` 或对应根目录错误。
8. 隐藏项、默认生成目录、Kite 自身索引目录和符号链接始终跳过。v1 不允许通过参数改变这些安全默认值。
9. `kind=folders` 只返回目录；其他类别只返回普通文件。扩展名映射以 `src/search_filters.rs` 的稳定类别为基线。
10. 修改时间过滤在最终结果上限之前执行；同一请求内只计算一次时间阈值，并回显在 `effective_filters.modified_after_unix_ms`。

默认排除目录：

- 隐藏项与隐藏目录。
- `.git`、`.svn`、`.hg`。
- `node_modules`、`target`、`build`、`dist`、`.cache`。
- macOS 系统目录和 `Library`。
- Windows `Windows`、`Program Files`、`Program Files (x86)`、`ProgramData`、回收站和系统卷信息。
- Kite 的 `name-index-*`、`search-index-*` 和应用数据目录。

## 查询匹配与排序

### 名称搜索

- `query_mode=literal`：默认 Unicode 大小写不敏感的子串匹配；精确名称或精确文件主名优先。
- `query_mode=regex`：Rust 正则；非法表达式必须在开始扫描前失败。
- 名称搜索不读取文件正文。

稳定排序键：

1. 匹配等级：名称或主名精确 > 前缀 > 分隔词精确 > 子串。
2. 目录优先于文件。
3. 开发路径质量：`trunk`、`main`、`master`、`develop`、`src` 等优先；发布、构建、缓存和归档路径降权。
4. 路径组件数更少优先。
5. 修改时间更新优先。
6. 小写名称字典序。
7. 原始路径字典序作为最终并列键。

### 内容搜索

- `query_mode=literal`：默认 Unicode 大小写不敏感的文本子串匹配；索引只负责候选，最终结果必须从当前文件内容再次验证。
- `query_mode=regex`：Rust 正则；非法表达式必须在搜索前失败。
- 只支持 UTF-8 和 ASCII 文本；不解析 PDF、Office、压缩包或 OCR。
- 内容结果稳定排序：匹配行数降序 > 开发路径质量降序 > 修改时间降序 > 相对路径字典序。

## 索引搜索不是独立公共能力

名称索引、平台名称索引、内容索引和实时遍历都是 `search_names` / `search_content` 的内部 provider。

- 调用方只表达查询、范围、过滤、结果上限和等待策略，不选择 Tantivy、Kensaku、Everything、Windows Search 或 Spotlight。
- `search_status` 的 provider 字段只用于诊断 coverage，不改变结果 Schema。
- `search_names` 可以在完整名称索引就绪时直接查询索引；coverage 不足时可按 Kite 规则使用平台加速器或 live walk 补齐。
- `search_content` 可以用内容索引生成候选，但最终匹配必须实时验证。
- 不允许新增 `search_names_indexed`、`search_content_indexed` 或 `kensaku_search` 等平行公共能力。

## 结果上限与截断

| 维度 | v1 上限 | 默认值 | 规则 |
| --- | ---: | ---: | --- |
| 名称结果 | 1000 项 | 1000 | `limit` 必须为 `1..=1000` |
| 内容结果 | 50 个文件 | 50 | `max_files` 必须为 `1..=50` |
| 每个内容文件片段 | 3 条 | 3 | 固定，调用方不可扩大 |
| 片段字符数 | 400 | 400 | 固定，超出时裁剪并标记 |
| 每文件匹配统计 | 10000 行 | 10000 | 达到上限后 `match_count` 为统计下界 |
| 单文件内容大小 | 8 MiB | 8 MiB | 超过时跳过 |
| 内容索引文件数 | 250000 | 250000 | 达到后覆盖率不得声称完整 |

- `truncated=true` 仅表示至少有一个符合过滤条件的结果维度因上限而未输出，不能因为“结果数恰好等于 limit”而置真。
- 过滤器必须在 limit 之前生效，不能让未过滤结果挤掉已过滤结果。
- `truncation_reasons` 只能包含：`result_limit`、`snippet_limit`、`snippet_length`、`match_count_limit`、`candidate_limit`、`provider_output_limit`。
- `partial=true` 表示结果可能遗漏，原因包括索引未完成、provider 失败、根目录被跳过或 deadline 截止；它与 `truncated` 相互独立。
- v1 不提供跨快照稳定分页。索引变化会使 offset/cursor 失去确定性；调用方应缩窄范围、增加过滤条件或接受当前截断结果。

## `search_status`

用途：读取索引状态、覆盖率、活跃请求，或按 `request_id` 读取单个请求的进度与终态结果。

请求 arguments：

```json
{
  "roots": ["/Users/example/Projects/Kite"],
  "indices": ["name", "content"],
  "request_id": null,
  "include_request_result": false
}
```

成功 `data`：

```json
{
  "schema_version": 1,
  "observed_at_unix_ms": 1764561600000,
  "state": "indexing",
  "indices": {
    "name": {
      "state": "ready",
      "coverage": "complete",
      "providers": ["name_index"],
      "roots": ["/Users/example/Projects/Kite"],
      "documents": 18420,
      "generation": "name-17",
      "progress": {
        "phase": "ready",
        "processed": 18420,
        "total": 18420,
        "unit": "documents",
        "indeterminate": false
      }
    },
    "content": {
      "state": "indexing",
      "coverage": "partial",
      "providers": ["content_index", "live_preview"],
      "roots": ["/Users/example/Projects/Kite"],
      "documents": 2310,
      "generation": "content-8",
      "progress": {
        "phase": "extracting",
        "processed": 2310,
        "total": null,
        "unit": "documents",
        "indeterminate": true
      }
    }
  },
  "active_requests": ["search-req-01JABCDEF"],
  "request": null
}
```

- `indices` 只返回请求选择的索引；省略时返回 `name` 和 `content`。
- `roots` 省略时只返回全局状态；提供时按根目录聚合到最近的已索引祖先。
- `request_id` 非空时，`request` 返回对应 `SearchExecution`。`include_request_result=false` 时 `request.result=null`；终态且为 `true` 时可返回完整搜索结果。
- 请求状态是进程内的；索引状态可跨进程持久化。

## `search_rebuild`

用途：准备、增量更新或完整重建派生索引。它不改变用户文件。

请求 arguments：

```json
{
  "roots": ["/Users/example/Projects/Kite"],
  "request_id": "search-req-batch-rebuild",
  "indices": ["name", "content"],
  "mode": "incremental",
  "wait_ms": 0
}
```

成功 `data`：

```json
{
  "schema_version": 1,
  "request_id": "search-req-batch-rebuild",
  "operation": "rebuild",
  "state": "running",
  "deduplicated": false,
  "result": null,
  "progress": {
    "phase": "scanning",
    "processed": 1280,
    "total": null,
    "unit": "files",
    "indeterminate": true
  },
  "recovery_point": "name-index-v3:name-18;content-search-v2:content-9",
  "latest_event_sequence": 0
}
```

- `request_id` 可选；若由调用方提供，必须唯一。同一 id 可用于 `search_events`、`search_status` 和 `search_cancel`。
- `mode=incremental`：默认值；扫描变化并保留已有派生索引。
- `mode=full`：仅对选中根目录删除派生索引文档后重建；用户文件不受影响。
- `wait_ms` 范围为 `0..=30000`。设为 `0` 时立即返回已受理请求；大于 `0` 时最多等待该时长。
- 等价请求已在运行时应返回同一 `request_id`，设置 `deduplicated=true`，不得启动第二个 writer。
- 同一索引目录必须单 writer。不同进程争用同一索引时返回 `SEARCH_INDEX_BUSY`，不得并发写入。
- 进程重启后原请求不可恢复；`mode=incremental` 应优先从 manifest、USN 游标或等价恢复点继续校准，无法证明覆盖时退化为 `mode=full`。
- `recovery_point` 是诊断与恢复提示，不是可跨进程使用的任务句柄。

## `search_names`

用途：按文件名搜索文件或文件夹。

请求 arguments：

```json
{
  "request_id": "search-req-batch-name",
  "scope": {
    "roots": ["/Users/example/Projects/Kite"]
  },
  "query": "README",
  "query_mode": "literal",
  "case_sensitive": false,
  "filters": {
    "kind": "all",
    "modified_within_seconds": null
  },
  "limit": 1000,
  "wait_ms": 30000
}
```

成功 `data`：

```json
{
  "schema_version": 1,
  "request_id": "search-req-batch-name",
  "operation": "names",
  "state": "completed",
  "deduplicated": false,
  "progress": {
    "phase": "ready",
    "processed": 18420,
    "total": 18420,
    "unit": "documents",
    "indeterminate": false
  },
  "result": {
    "query": "README",
    "query_mode": "literal",
    "effective_scope": {
      "roots": ["/Users/example/Projects/Kite"]
    },
    "effective_filters": {
      "kind": "all",
      "modified_after_unix_ms": null
    },
    "entries": [
      {
        "path": "/Users/example/Projects/Kite/README.md",
        "root": "/Users/example/Projects/Kite",
        "relative_path": "README.md",
        "name": "README.md",
        "kind": "file",
        "extension": "md",
        "size_bytes": 18234,
        "modified_at_unix_ms": 1764558000000,
        "match": {
          "kind": "stem_exact",
          "rank": 4
        }
      }
    ],
    "returned": 1,
    "limit": 1000,
    "truncated": false,
    "truncation_reasons": [],
    "partial": false,
    "coverage": {
      "complete": true,
      "roots": [
        {
          "root": "/Users/example/Projects/Kite",
          "state": "complete",
          "providers": ["name_index"]
        }
      ]
    },
    "duration_ms": 18
  },
  "latest_event_sequence": 3
}
```

- `request_id` 可选；若由调用方提供，必须唯一。重复 id 对应不同输入时返回 `SEARCH_REQUEST_ID_CONFLICT`。
- `state=running` 时 `result=null`，后续通过 `search_status` 或 `search_events` 等待终态。
- `query` 为空、只含空白或非法 regex 时必须失败，不得返回“空查询成功”。
- 名称结果不得由 UI 重新去重或重新排名；UI 可按相同的 `kind + name` 做纯展示折叠。

## `search_content`

用途：搜索文本文件内容，返回文件级匹配、匹配行和片段。

请求 arguments：

```json
{
  "request_id": "search-req-batch-content",
  "scope": {
    "roots": ["/Users/example/Projects/Kite"]
  },
  "query": "capability contract",
  "query_mode": "literal",
  "case_sensitive": false,
  "filters": {
    "kind": "markdown",
    "modified_within_seconds": 604800
  },
  "max_files": 50,
  "wait_ms": 30000
}
```

成功 `data`：

```json
{
  "schema_version": 1,
  "request_id": "search-req-batch-content",
  "operation": "content",
  "state": "completed",
  "deduplicated": false,
  "progress": {
    "phase": "ready",
    "processed": 2310,
    "total": 2310,
    "unit": "documents",
    "indeterminate": false
  },
  "result": {
    "query": "capability contract",
    "query_mode": "literal",
    "effective_scope": {
      "roots": ["/Users/example/Projects/Kite"]
    },
    "effective_filters": {
      "kind": "markdown",
      "modified_after_unix_ms": 1763956800000
    },
    "files": [
      {
        "path": "/Users/example/Projects/Kite/docs/architecture/capability-contract.md",
        "root": "/Users/example/Projects/Kite",
        "relative_path": "docs/architecture/capability-contract.md",
        "name": "capability-contract.md",
        "size_bytes": 18234,
        "modified_at_unix_ms": 1764558000000,
        "match_count": 7,
        "match_count_exact": true,
        "snippets": [
          {
            "line_number": 12,
            "column_start": 1,
            "column_end": 20,
            "text": "capability contract is defined..."
          }
        ]
      }
    ],
    "returned_files": 1,
    "total_matches": 7,
    "limits": {
      "max_files": 50,
      "snippets_per_file": 3,
      "snippet_chars": 400,
      "matches_counted_per_file": 10000,
      "max_file_bytes": 8388608
    },
    "truncated": false,
    "truncation_reasons": [],
    "partial": false,
    "coverage": {
      "complete": true,
      "roots": [
        {
          "root": "/Users/example/Projects/Kite",
          "state": "complete",
          "providers": ["content_index"]
        }
      ]
    },
    "duration_ms": 42
  },
  "latest_event_sequence": 5
}
```

- `request_id` 可选；若由调用方提供，必须唯一。
- `kind=folders` 与内容搜索不兼容，返回空 `files`，不报错。
- `total_matches` 只汇总本次返回文件的 `match_count`，不是全盘总匹配数。
- `match_count` 达到 10000 时 `match_count_exact=false`，并加入 `match_count_limit` 截断原因。
- `snippets` 最多 3 条；`text` 最多 400 字符；`column_start`/`column_end` 为 1-based Unicode 字符列，未知时为 `null`。
- 索引只生成候选。最终返回前必须检查路径仍存在、是普通文件、大小不超过 8 MiB，并从当前内容重新验证匹配。

## `search_events`

用途：按递增序号读取请求进度和终态事件，可长轮询。

请求 arguments：

```json
{
  "request_id": "search-req-01JABCDEF",
  "after_sequence": 0,
  "limit": 100,
  "wait_ms": 5000
}
```

成功 `data`：

```json
{
  "schema_version": 1,
  "request_id": "search-req-01JABCDEF",
  "events": [
    {
      "sequence": 1,
      "at_unix_ms": 1764561600100,
      "kind": "search_progress",
      "state": "running",
      "progress": {
        "phase": "scanning",
        "processed": 320,
        "total": null,
        "unit": "files",
        "indeterminate": true
      }
    }
  ],
  "next_sequence": 1,
  "terminal": false,
  "gap": false
}
```

事件 `kind`：`index_queued`、`index_started`、`index_progress`、`search_started`、`search_progress`、`completed`、`cancelled`、`failed`。终态事件只出现一次。

- `after_sequence` 是排他游标；返回事件的 `sequence` 严格递增。
- `wait_ms` 范围为 `0..=30000`。有事件立即返回；无事件时最多等待该时长。
- 事件缓冲至少保留至终态后 120 秒，并最多保留 1024 条。游标早于最旧事件时返回 `SEARCH_EVENT_CURSOR_EXPIRED`，调用方改用 `search_status`。
- 事件和游标只在当前 Core 进程内有效。进程重启后序号重置。

## `search_cancel`

用途：取消一个活跃搜索或重建请求。

请求 arguments：

```json
{
  "request_id": "search-req-01JABCDEF"
}
```

成功 `data`：

```json
{
  "schema_version": 1,
  "request_id": "search-req-01JABCDEF",
  "state": "cancelling",
  "cancelled": true,
  "terminal": false
}
```

- 活跃请求：返回 `cancelling`，设置 `cancelled=true`，`CoreResult.changed=true`。
- 已终态请求：返回其当前终态，设置 `cancelled=false`，`CoreResult.changed=false`。重复取消是幂等的。
- 不存在的请求：返回 `SEARCH_REQUEST_NOT_FOUND`。
- 取消只停止后续工作。已提交的派生索引段按正常中断语义保留；后续 `search_rebuild` 必须能校准并清理过期文档。
- 不得用取消删除索引、用户文件或事件历史。

## 只读、破坏性、幂等与取消语义

| 能力 | `CoreResult.changed` | 幂等规则 | 取消规则 |
| --- | --- | --- | --- |
| `search_status` | `false` | 同一状态快照可重复读取 | 不可取消 |
| `search_rebuild` | 新请求受理、索引推进或提交时为 `true`；等价去重时为 `false` | 同 `idempotency_key` 返回首次成功结果；等价活跃请求合并 | 可取消；已提交索引段保留 |
| `search_names` | `false` | 只读；不写业务状态 | 可通过 `request_id` 取消 |
| `search_content` | `false` | 只读；不写业务状态 | 可通过 `request_id` 取消 |
| `search_events` | `false` | 按游标重复读取返回相同有序事件 | 不可取消 |
| `search_cancel` | 活跃请求实际进入取消时为 `true` | 重复取消收敛到同一终态 | 自身不可再取消 |

- `search_names` 和 `search_content` 不得隐式重建索引。索引准备必须通过 `search_rebuild`，避免只读调用产生持久副作用。
- 搜索索引属于可重建派生状态；`search_rebuild` 的 `mode=full` 不是用户数据破坏性操作，但失败或取消后状态必须显式为 `partial` 或 `error`。
- `search_rebuild` 必须使用单 writer。已有等价请求时返回同一请求；同一索引被其他 writer 占用时返回 `SEARCH_INDEX_BUSY`。
- 取消是协作式的。命令返回 `cancelling` 后，工作线程必须在安全检查点停止；不得谎报立即完成。
- 只读 `search_names` / `search_content` 请求仍只能通过非只读 `search_cancel` 取消；纯只读部署使用 deadline 或进程信号停止等待。
- 退出、崩溃或取消后，下一次启动必须通过 manifest、索引 generation 或等价机制判断 coverage，不得把未知状态报告为 `complete`。

## Kensaku 依赖边界

Kensaku CLI 是内部实现依赖，不是 Kite 的搜索能力事实源。

- `search_*` 的能力标识、JSON Schema、错误码、进度事件和 UI 映射均由 Kite 定义。
- Kensaku CLI 的参数、退出码、输出结构、超时、daemon 路径和日志不是公共契约。
- 公共状态中的 provider 只能使用 Kite 定义的稳定标识：`name_index`、`system_name_index`、`live_walk`、`content_index`、`live_preview`。
- 不得在公共 JSON 中出现 `kensaku_*` 字段，不得新增依赖 Kensaku 的 CLI 子命令或 MCP 工具。
- Kensaku 缺失、超时或输出损坏时，必须映射为 Kite 错误码或回退到 Kite 允许的 live fallback，不得把第三方 stderr 直接透传给 UI/MCP。
- 未来可以替换 Kensaku、平台索引或内置 Tantivy provider，而无需改变搜索 capability Schema。

当前 `main` 使用 Kite 内置名称/内容索引和平台加速器；历史上曾使用 Kensaku daemon/CLI。无论内部选型如何，本契约保持不变。

## 稳定错误码

| 错误码 | `CoreErrorKind` | CLI 退出码 | 可重试 | 恢复建议 |
| --- | --- | ---: | --- | --- |
| `SEARCH_INVALID_QUERY` | `invalid_input` | 2 | 否 | 输入非空查询 |
| `SEARCH_INVALID_REGEX` | `invalid_input` | 2 | 否 | 修正正则或改用 `literal` |
| `SEARCH_INVALID_FILTER` | `invalid_input` | 2 | 否 | 使用文档列出的 kind/modified 值 |
| `SEARCH_INVALID_LIMIT` | `invalid_input` | 2 | 否 | 名称 1..1000；内容 1..50 |
| `SEARCH_SCOPE_EMPTY` | `invalid_input` | 2 | 否 | 选择至少一个有效根目录 |
| `SEARCH_ROOT_NOT_FOUND` | `not_found` | 4 | 否 | 重新选择路径或恢复磁盘 |
| `SEARCH_ROOT_NOT_DIRECTORY` | `invalid_input` | 2 | 否 | 改用目录根 |
| `SEARCH_ROOT_ACCESS_DENIED` | `forbidden` | 3 | 否 | 授予权限或更换根目录 |
| `SEARCH_INDEX_UNAVAILABLE` | `external` | 6 | 是 | 调用 `search_rebuild` 或使用 live fallback |
| `SEARCH_INDEX_CORRUPT` | `external` | 6 | 否 | 执行 `mode=full` 重建派生索引 |
| `SEARCH_INDEX_BUSY` | `conflict` | 5 | 是 | 等待现有 writer 完成或复用其 request id |
| `SEARCH_INDEX_WRITE_FAILED` | `external` | 6 | 是 | 释放磁盘空间、修复权限后重建 |
| `SEARCH_PROVIDER_TIMEOUT` | `timeout` | 7 | 是 | 缩窄范围、重试或使用已有部分结果 |
| `SEARCH_DEADLINE_EXCEEDED` | `timeout` | 7 | 是 | 增大 deadline 或缩窄查询 |
| `SEARCH_CANCELLED` | `cancelled` | 130 | 否 | 重新发起请求 |
| `SEARCH_EVENT_CURSOR_EXPIRED` | `conflict` | 5 | 否 | 改用 `search_status` 获取最新状态 |
| `SEARCH_REQUEST_NOT_FOUND` | `not_found` | 4 | 否 | 使用仍存活的 request id 或新建请求 |
| `SEARCH_REQUEST_ID_CONFLICT` | `conflict` | 5 | 否 | 使用唯一 request id 或省略该字段 |
| `SEARCH_PROVIDER_OUTPUT_LIMIT` | `external` | 6 | 否 | 缩窄范围或过滤条件 |
| `read_only_violation` | `forbidden` | 3 | 否 | 移除 `--read-only` 后执行重建或取消 |

错误 `details` 应包含：

```json
{
  "roots": ["/Users/example/Projects/Kite"],
  "indices": ["name", "content"],
  "request_id": "search-req-01JABCDEF",
  "provider": "content_index"
}
```

`message` 只用于诊断，不是 UI 文案来源。UI 根据 `kind`、`code` 和 `recovery` 展示重试、确认或路径修复入口。

## CLI 契约

通用入口：

```bash
kite-cli call search_status --args '{"roots":["/tmp/kite-search-fixture"],"indices":["name","content"]}'
kite-cli call search_rebuild --args '{"roots":["/tmp/kite-search-fixture"],"indices":["name","content"],"mode":"incremental","wait_ms":0}'
kite-cli call search_names --args '{"scope":{"roots":["/tmp/kite-search-fixture"]},"query":"needle","query_mode":"literal","case_sensitive":false,"filters":{"kind":"all","modified_within_seconds":null},"limit":1000,"wait_ms":30000}'
kite-cli call search_content --args '{"scope":{"roots":["/tmp/kite-search-fixture"]},"query":"needle","query_mode":"literal","case_sensitive":false,"filters":{"kind":"all","modified_within_seconds":null},"max_files":50,"wait_ms":30000}'
kite-cli call search_events --args '{"request_id":"search-req-01JABCDEF","after_sequence":0,"limit":100,"wait_ms":5000}'
kite-cli call search_cancel --args '{"request_id":"search-req-01JABCDEF"}'
```

只读成功示例：

```bash
kite-cli --read-only call search_names \
  --args '{"scope":{"roots":["/tmp/kite-search-fixture"]},"query":"needle","query_mode":"literal","case_sensitive":false,"filters":{"kind":"all","modified_within_seconds":null},"limit":1000,"wait_ms":30000}'
```

只读模式拒绝重建：

```bash
kite-cli --read-only call search_rebuild \
  --args '{"roots":["/tmp/kite-search-fixture"],"indices":["name","content"],"mode":"incremental","wait_ms":0}'
```

stderr 结构：

```json
{
  "kind": "forbidden",
  "code": "read_only_violation",
  "message": "search_rebuild is not allowed in read-only mode",
  "retryable": false,
  "recovery": "Run without --read-only"
}
```

退出码为 `3`。

错误参数示例：

```bash
kite-cli --read-only call search_content \
  --args '{"scope":{"roots":["/tmp/kite-search-fixture"]},"query":"[","query_mode":"regex","case_sensitive":false,"filters":{"kind":"all","modified_within_seconds":null},"max_files":50,"wait_ms":30000}'
```

stderr：

```json
{
  "kind": "invalid_input",
  "code": "SEARCH_INVALID_REGEX",
  "message": "invalid regular expression",
  "retryable": false,
  "recovery": "Fix the regular expression or use query_mode=literal"
}
```

退出码为 `2`。

取消示例：

```bash
kite-cli call search_cancel \
  --args '{"request_id":"search-req-01JABCDEF"}'
```

成功返回 `state=cancelling` 或已终态；重复调用不得再次产生副作用。

长驻 CLI batch 的异步取消示例：

```jsonl
{"tool":"search_rebuild","arguments":{"request_id":"search-req-batch-01","roots":["/tmp/kite-search-fixture"],"indices":["name","content"],"mode":"incremental","wait_ms":0}}
{"tool":"search_events","arguments":{"request_id":"search-req-batch-01","after_sequence":0,"limit":100,"wait_ms":5000}}
{"tool":"search_cancel","arguments":{"request_id":"search-req-batch-01"}}
```

同一 batch 进程保持 request id、事件缓冲和取消能力；这是 v1 中无 UI 异步取消的推荐形态。

友好子命令 `kite-cli search status|rebuild|names|content|events|cancel` 只能做参数糖，必须构造与 `call search_*` 相同的 arguments 和 `ExecutionContext`。名称、Schema、错误和 `changed` 语义不得分叉。

## MCP 暴露要求

- `search_status`、`search_rebuild`、`search_names`、`search_content`、`search_events`、`search_cancel` 必须由 Core API 注册表自动出现在 `tools/list`。
- 每个工具的 input schema 与本文件的 arguments 完全一致；不得维护第二份 MCP 工具清单。
- 成功响应同时返回 `content` 和 `structuredContent`；`structuredContent` 使用同一 `CoreResult.data`。
- 业务错误返回 `isError=true`，并放入 `structuredContent.error`，保留 `kind`、`code`、`retryable`、`recovery`、`details`。
- `_meta` 映射到 `ExecutionContext`：`traceId`、`deadlineUnixMs`、`idempotencyKey`、`readOnly`、`confirmed`。
- 长任务可在 MCP 进度 token 下发送 `notifications/progress`，但 `search_status` 和 `search_events` 仍是权威进度来源。
- `kite-mcp --read-only` 必须允许 `search_status`、`search_names`、`search_content`、`search_events`，拒绝 `search_rebuild` 和 `search_cancel`。
- MCP 不得暴露 Kensaku 专用工具、资源或依赖其原始输出。

## Windows 与 macOS UI 映射

| 平台入口 | 当前职责 | 目标 capability |
| --- | --- | --- |
| `src/global_search_window.rs` 全局搜索窗口 | 模式、范围、过滤器、加载与结果展示 | `search_status`、`search_names`、`search_content`、`search_events`、`search_cancel` |
| `src/global_search_window.rs` `start_search` | 当前直接调用名称/内容领域服务 | 改为 `CoreClient` 调用同一 capability |
| `src/app.rs` 分栏搜索 | 当前直接调用目录搜索 | `search_names`，同一根目录、过滤、排序与截断语义 |
| `src/ffi.rs` | UniFFI 适配层 | 只构造 Core 请求和转换结果，不实现搜索规则 |
| `apps/macos/Sources/KiteModel.swift` `submitGlobalSearch` / `submitContentGlobalSearch` | 当前直接调用 UniFFI 搜索方法 | 改为 `SearchStatus`、`SearchNames`、`SearchContent`、`SearchEvents`、`SearchCancel` Core 请求 |
| `apps/macos/Sources/KiteModel.swift` 取消与索引准备方法 | 当前分别取消目录搜索、内容搜索和准备索引 | 统一为同一 `request_id` 的 `search_cancel` 和 `search_rebuild` |
| `apps/macos/Sources/KiteGlobalSearchWindow.swift` | 搜索窗口布局与交互 | 只展示 capability 状态、结果、错误和恢复动作 |
| `apps/macos/Sources/KiteColumnBrowser.swift` | 名称/内容结果渲染 | 保留展示折叠和选择，不重新排名、去重或过滤 |
| `apps/macos/Sources/KiteSearchScopeControl.swift` | 范围菜单 | 解析为显式根目录；不拥有搜索业务状态 |

UI 只负责：

- 用户意图与范围选择。
- 输入防抖、焦点、键盘和窗口状态。
- 加载、空、部分、截断、错误和取消提示。
- 结果选择、展开、打开和可访问性。
- 把 Core 返回的 `state`、`progress`、`coverage` 映射为视觉状态。

UI 不得：

- 自己维护一套索引覆盖或重建状态机。
- 自己重排结果或复制过滤扩展名表。
- 通过直接调用 `global_name_search`、`content_search`、`indexed_search` 或 Kensaku 绕过 Core API。
- 把“UI 能显示结果”当作搜索能力已经迁移完成。

## 跨进程与会话限制

1. 活跃搜索、活跃重建、事件缓冲和 `request_id` 注册表都是 Core 进程内状态。
2. 索引本身可以跨进程持久化；活跃任务不能跨进程恢复为可取消任务。
3. 一次性 `kite-cli` 进程退出后，其未完成请求立即失效。`wait_ms=0` 后退出不会留下可远程取消的后台任务。
4. 需要异步启动、轮询、取消的 CLI 工作流必须使用同一个长驻 `kite-cli batch` 进程，或未来新增常驻控制面。
5. `kite-mcp` 和 UI 是长驻进程，可在后续工具调用中复用 request id、事件游标和取消能力。
6. 不同进程的 `search_cancel` 不得猜测或复用其他进程的 request id。索引锁冲突应返回 `SEARCH_INDEX_BUSY`。
7. 事件序号在进程重启后从 1 重新开始；旧游标不能跨进程复用。
8. 进程崩溃后，`search_status` 必须从持久索引重新推导 coverage；不得报告旧的 `running` 请求。
9. `search_rebuild` 的中断状态由索引 generation/manifest 判定；下一次重建必须执行校准和过期文档清理。
10. v1 不提供远程、多用户或跨机器搜索会话。

```text
一次性 CLI 进程：
  search_names(wait_ms=0) -> request_id -> 进程退出 -> request 丢失

长驻 CLI batch / MCP / UI：
  search_names(wait_ms=0) -> request_id
  search_events(request_id) / search_status(request_id)
  search_cancel(request_id) -> cancelling -> cancelled
```

## 确定性 fixture 矩阵

所有 fixture 必须创建在测试临时目录，不读取真实用户主目录、真实磁盘索引或外部 Kensaku 数据。

| Fixture | 场景 | 必验结果 |
| --- | --- | --- |
| `NAME-BASIC-01` | 两个根目录、文件与目录混合、大小写不同的名称 | 根目录顺序稳定；结果并集正确；路径按文档排序 |
| `NAME-RANK-01` | 精确名称、主名精确、前缀、分词、子串、`trunk` 与 `dist` 路径 | 排名键完全符合文档；最终兄弟项按路径字典序稳定 |
| `NAME-FILTER-01` | 扩展名类别 + 24 小时/7 天/30 天修改时间 | 过滤在 limit 前生效；`effective_filters` 使用固定阈值 |
| `NAME-LIMIT-01` | 恰好 1000 个匹配与 1001 个匹配 | 恰好 1000 时 `truncated=false`；1001 时 `true` 且原因为 `result_limit` |
| `NAME-DEDUP-01` | 父根与子根同时传入、大小写和分隔符变体 | 子根被剪枝；重复路径只出现一次；`root` 为最终根 |
| `NAME-SKIP-01` | 隐藏目录、`.git`、`node_modules`、符号链接、生成目录 | 全部跳过；有效根只返回允许项 |
| `NAME-ROOT-01` | 一个有效根 + 一个不存在根；全部根无效 | 部分根有效时 `partial=true` 且列出 coverage；全部无效时稳定错误 |
| `CONTENT-BASIC-01` | UTF-8 ASCII、中文、CRLF/LF、空文件 | 行号、列号、片段文本和匹配数准确 |
| `CONTENT-LIMIT-01` | 51 个匹配文件、每文件 4 条以上匹配、超长行 | 只返回 50 个文件；片段最多 3 条；片段最多 400 字符；截断原因正确 |
| `CONTENT-COUNT-01` | 单文件超过 10000 条匹配 | `match_count=10000`、`match_count_exact=false`、`match_count_limit` |
| `CONTENT-SKIP-01` | 二进制、非 UTF-8、8 MiB 边界、符号链接、云占位文件 | 只索引和验证允许文本；边界大小行为明确 |
| `CONTENT-FILTER-01` | 过滤后结果少于未过滤结果，且超过文件上限 | 过滤先于上限；未过滤项不得挤占结果 |
| `CONTENT-REGEX-01` | 合法 regex、非法 regex、大小写选项 | 合法结果与 literal 一致；非法在扫描前失败 |
| `INDEX-01` | `incremental`、`full`、重启恢复、过期文档 | `search_status` 状态推进；重启后 coverage 正确；full 后无幽灵结果 |
| `INDEX-02` | 两个进程同时重建同一索引 | 一个 writer 成功；另一个返回 `SEARCH_INDEX_BUSY`，无索引损坏 |
| `EVENTS-01` | 长搜索/重建产生进度、终态和事件缺口 | 序号严格递增；游标幂等；缺口返回 cursor expired；终态唯一 |
| `CANCEL-01` | 取消运行中搜索、取消运行中重建、重复取消、已终态取消 | 进入 `cancelling/cancelled`；不改用户文件；重复调用无额外副作用 |
| `IDEMPOTENCY-01` | 相同 rebuild key、等价活跃 rebuild | replay 返回缓存结果；等价活跃请求返回同一 request id |
| `READONLY-01` | `--read-only` 下 status/names/content/events 与 rebuild/cancel | 只读能力成功；状态变更能力返回 `read_only_violation` |
| `MCP-01` | `tools/list`、`tools/call`、read-only server、错误映射 | 注册表一致；structuredContent 一致；不暴露 Kensaku 字段 |
| `UI-PARITY-01` | Windows/macOS 对同一 fixture 执行同范围、同过滤、同查询 | 返回顺序、截断、partial、coverage 和错误码一致 |

fixture 固定规则：

- 文件内容必须显式写入 UTF-8 字节，不依赖平台默认编码。
- 修改时间通过测试 API 固定，不依赖运行时时钟。
- 排序使用原始路径字典序作为最终并列键。
- 每个 fixture 结束后删除临时目录；Windows 文件句柄需可重试清理。
- 测试不得要求网络、Kensaku 安装、Everything、Spotlight 或系统索引可用。
- provider 可用性测试必须使用可控 fake 或依赖注入，不访问真实全盘。

## 当前实现状态（Core API/CLI/MCP）

本实现新增 `src/search_capability.rs`，由 Core API 统一分发六个能力：

- 名称与内容查询使用确定性 live walk，并复用现有 `fs`/过滤/排序基础能力；Kensaku CLI 不是公共入口。
- `search_rebuild` 建立进程内名称和内容候选目录，完整重建后查询标记为 `name_index` / `content_index`。
- 活跃请求、事件游标、索引 generation 和取消状态都是进程级；跨进程持久索引接入仍属于后续运行时工作。
- Windows/macOS UI 尚未迁移到这些能力，P4 基线不得因此放宽。

## Definition of Done

### 本契约 PR

- [x] 定义六个稳定 capability id。
- [x] 定义输入/输出 JSON、范围、过滤、排名和截断语义。
- [x] 定义只读、破坏性、幂等、取消与 `changed` 语义。
- [x] 定义长任务状态、进度和事件游标。
- [x] 定义稳定错误码与恢复建议。
- [x] 明确 Kensaku CLI 只是内部 provider。
- [x] 定义 CLI、MCP、Windows/macOS UI 映射。
- [x] 定义确定性 fixture 矩阵、非目标和跨进程限制。

### 后续实现 Issue/PR

- [x] `search_status`、`search_rebuild`、`search_names`、`search_content`、`search_events`、`search_cancel` 进入 Core API registry。
- [x] Core API 的输入 Schema、注解和契约快照与本文一致。
- [x] `kite-cli list-tools --compact` 和 `kite-mcp tools/list` 自动暴露六个能力。
- [x] CLI 无 UI 成功、空结果、错误、只读、事件和取消路径全部通过。
- [x] MCP `tools/call` 返回相同 `structuredContent`，错误映射稳定。
- [ ] Windows 和 macOS 全局搜索及分栏搜索都通过同一 capability。
- [ ] UI 不再直接调用 `global_name_search`、`content_search`、`indexed_search` 或 Kensaku。
- [ ] fixture 矩阵在 Windows 与 macOS 上可重复通过。
- [ ] P4 UI 边界基线只减不增，并移除搜索域的直接依赖指纹。
- [x] `capability-contract.md` 迁移矩阵从“契约已定义”更新为“Core API/CLI/MCP 垂直切片已实现，UI 迁移待完成”。

## 非目标

- 不要求统一 Tantivy、Kensaku、Everything、Windows Search 或 Spotlight 的内部实现。
- 不把索引格式、索引文件版本或 provider 配置变成公共契约。
- 不提供跨索引快照的 offset/cursor 分页。
- 不在 v1 提供跨进程后台任务控制面。
- 不解析 PDF、Office、压缩包、图片 OCR 或媒体元数据。
- 不跟随符号链接，不索引云占位文件。
- 不保证文件系统持续变化时的稳定快照。
- 不把 UI 排名、折叠、动画或布局写入 capability 结果。
- 不要求 CLI 或 MCP 成为新的业务事实源。
- 不因本契约改变 Kensaku 或 Tantivy 的内部线程、缓存和资源策略。

## 验收

```bash
# 所有本地 Markdown 链接可解析
# 使用仓库或 CI 的链接检查器；若当前仓库没有常驻脚本，使用等价的一次性本地脚本覆盖本文件、README 和能力矩阵。

# 所有 JSON 示例可解析
python3 - <<'PY'
import json
import pathlib
import re
text = pathlib.Path("docs/architecture/search-capability.md").read_text(encoding="utf-8")
for index, block in enumerate(re.findall(r"```json\n(.*?)\n```", text, re.S), 1):
    json.loads(block)
print(f"validated {index} JSON blocks")
PY

# 无空白错误
git diff --check
```

实现 PR 还必须补充：

```bash
cargo test --locked --test core_api_contract
cargo test --locked --test core_api_cli --test core_api_mcp
cargo fmt --all -- --check
```

若仓库没有 `check-doc-links.py`，使用等价的一次性本地脚本执行同一检查；不得跳过链接和 JSON 校验。
