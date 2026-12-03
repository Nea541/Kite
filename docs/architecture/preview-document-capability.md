# Kite 预览与文档编辑能力契约

- 状态：Core API、CLI、MCP 与 Windows/macOS 现有内容宿主已迁移；独立 Preview/Edit 宿主由 #271/#315 跟踪
- 父任务：[Issue #276](https://github.com/wyz541/Kite/issues/276)
- 能力任务：[Issue #304](https://github.com/wyz541/Kite/issues/304)
- Preview/Edit 宿主：[Issue #271](https://github.com/wyz541/Kite/issues/271)
- Workbench 模型：[Issue #245](https://github.com/wyz541/Kite/issues/245)
- Markdown Provider：[Issue #250](https://github.com/wyz541/Kite/issues/250)
- 上位约束：[能力契约与 CLI 验收](capability-contract.md)
- Core API：[Kite Core API 与多端外壳](core-api.md)
- 会话边界：[设置、会话与导航能力契约](settings-session-capability.md)
- Workbench 规范：[Kite Workbench 架构](workbench.md)
- 跨平台边界：[Kite 跨平台架构](platforms.md)
- UI 边界审计：[UI 能力边界审计](ui-capability-boundary-audit.md)

## #323 Workbench 收口补充

- `document_providers_list` 是 Provider 能力声明的只读事实源，返回 `provider_id`、扩展名/MIME、`document_kind`、`view_kind`、`EditorCapabilities` 与稳定 capability schema。
- `document_resolve` 只解析单一路径的 Provider 和路由，不创建文档会话；用于 Workbench 打开前路由，不替代 `document_open`。
- `document_open` 返回权威 `document_id`、`provider_id`、`view_kind`、`capabilities`、`revision` 和内容 hash；Workbench 会话只持久化 path/provider hint，恢复后必须重新 open/status。
- 六个既有文档写/查询能力不变；新增两个只读能力仅消除 UI 私有格式表，不引入平行文档状态机。
- `CORE_API_CONTRACT_VERSION=10`。同一临时 fixture 覆盖 providers → resolve → open → session save/restore → status(dirty) → save → close。

## 结论

图片、纯文本、代码和 Markdown 的预览、打开、保存、关闭、外部修改检测与恢复必须收敛为同一组 UI 无关的 Core API 能力。

当前实现见 `src/document_capability.rs`、`tests/core_api_document.rs` 和 Core API 契约快照。Windows 内容域由 #328 迁移，macOS 现有 Quick Preview、TextEditorWindow 和 Workbench Documents 由 #322 迁移；独立 Preview/Edit 宿主、图片缩放和平移、窗口/Tab/Markdown 布局恢复仍由 #271/#315 跟踪。

`kite-cli`、`kite-mcp`、Windows GPUI 和 macOS SwiftUI 只能把用户或自动化意图转换为能力请求，并展示同一份文档描述、provider 能力、revision、dirty 状态、外部修改结果、冲突和恢复选项。UI 不得继续自行判断格式、自行实现保存冲突规则、自行保留第二份 dirty 状态机或绕过 Core 直接写文档。

```text
EditorRegistry / text_editor / image decoder / markdown model
                         │
                         ▼
 preview_inspect  document_open  document_status
 document_save    document_recover  document_close
                         │
           ┌─────────────┼──────────────┐
           ▼             ▼              ▼
       kite-cli       kite-mcp    Windows / macOS UI
```

### 规范能力标识

| Capability id | 用户意图 | 只读 | destructive hint | 幂等语义 | 可取消 | 确认 | `changed` |
| --- | --- | --- | --- | --- | --- | --- | --- |
| `preview_inspect` | 无会话地检查文件格式、能力、元数据和有界预览 | 是 | 否 | 天然幂等 | 否 | 否 | 总是 `false` |
| `document_open` | 打开可编辑或只读文档会话，并按规范化路径去重 | 否 | 否 | 同一路径重复打开返回同一会话；未命名文档按幂等 key 去重 | 否 | 否 | 新建会话时为 `true`，复用或外部降级时为 `false` |
| `document_save` | 保存当前文档，或另存为、在确认后覆盖外部修改 | 否 | 条件性 | 写调用必须提供幂等 key | 否 | 覆盖外部修改和覆盖既有目标时 | 文件字节或文档路径实际变化时为 `true` |
| `document_close` | 关闭文档会话；dirty 文档默认拒绝，显式丢弃需确认 | 否 | 条件性 | 写调用必须提供幂等 key | 否 | 仅 `dirty_policy=discard` 且 dirty 时 | 会话从未关闭变为关闭时为 `true` |
| `document_status` | 查询会话快照、dirty、外部修改、缺失和可恢复动作 | 是 | 否 | 天然幂等 | 否 | 否 | 总是 `false` |
| `document_recover` | 重新加载磁盘内容、保留当前工作副本或重新绑定缺失路径 | 否 | 条件性 | 写调用必须提供幂等 key | 否 | 丢弃 dirty 缓冲区时 | 会话状态实际变化时为 `true` |

补充规则：

1. 上述六个名称是唯一规范 id。不得新增 `preview_get`、`document_read`、`editor_save`、`document_external_change` 或平台私有的等价公共工具。
2. `document_status` 是 external-change/status 的唯一权威入口。外部修改不是独立错误工具；它以状态和稳定错误码表达。
3. `document_recover` 只处理文档会话状态，不替代 `document_save`。重新加载和保留工作副本不写文件；另存为必须调用 `document_save(mode=save_as)`。
4. `document_save`、`document_recover`、`document_close` 的 CLI/MCP 写调用必须提供非空 `idempotency_key`。replay 返回首次结果，并设置 `idempotent_replay=true`、`changed=false`。
5. `document_open` 对有路径文档天然按规范化路径幂等；未命名文档必须提供幂等 key，防止重复创建。
6. `document_close` 成功后可保留短时 tombstone 供同一幂等 key replay；新的 close 请求对已关闭会话返回 `document_not_found`。
7. 文档会话是进程范围的。一次性 CLI 进程退出后，`document_id` 不再有效；需要跨调用完成打开和保存时使用同一 `kite-cli batch` 进程或友好命令的进程内编排。
8. 真实内容只存在于显式调用结果和原生编辑缓冲区中。Core 文档会话保存路径、baseline、revision、hash 和状态，不持久化编辑内容。

## 能力范围

### `preview_inspect`

`preview_inspect` 是无状态只读能力，用于 Files 预览栏、快速查看、独立只读预览和自动化检查。它不创建文档会话、不产生 dirty、不监听后续修改。

它必须完成：

- 解析 provider 与能力。
- 返回图片、文本、代码或 Markdown 的有界预览。
- 返回大小、mtime、内容 hash、格式、编码和截断信息。
- 对未知格式返回 `external` 降级，不把未知格式误判为 Markdown。
- 对图片解码、文本读取和 Markdown 预览应用固定资源上限。

### `document_open`

`document_open` 创建进程内文档会话，用于 Documents 工作区、独立 Preview/Edit 窗口、MCP 长驻会话和 CLI batch。

它必须完成：

- 通过 `EditorRegistry` 解析 provider。
- 为既有路径提供稳定身份并按规范化路径去重。
- 返回只读或可编辑能力、基线 hash、磁盘 hash 和初始 revision。
- 对只读图片、Markdown、代码、纯文本和外部降级返回一致描述。
- 对同一路径的 Workbench Tab、弹窗和其它窗口复用同一 `document_id`。

### `document_save`

`document_save` 是唯一会写文档内容的普通能力。它必须完成：

- 校验逻辑内容 hash、目标路径、provider 能力、只读状态和当前磁盘基线。
- 在写入前重新计算磁盘 hash，检测外部修改。
- 以固定格式保留 BOM、行尾和 provider 已声明的编码语义。
- 使用同目录临时文件、flush/sync 和平台原子替换。
- 返回新 revision、磁盘 hash、逻辑内容 hash、实际 `changed` 和恢复信息。
- 保存失败时不得覆盖旧主文件或回滚原生编辑器中的用户输入。

### `document_status`

`document_status` 是只读快照能力。它必须：

- 计算 `dirty = working_copy_sha256 != baseline.logical_sha256`。
- 比较当前磁盘 hash 与 `baseline.disk_sha256`，识别外部修改和文件缺失。
- 返回 `read_only`、`dirty`、`external_changed` 和 `save_failed` 等叠加状态。
- 返回当前适用的恢复动作，不执行恢复。
- 不返回文档正文或图片像素。

### `document_recover`

`document_recover` 把用户选择应用到文档会话：

- `reload_from_disk`：丢弃工作副本，读取当前磁盘内容，重置 baseline。
- `keep_working_copy`：确认保留本地缓冲区，允许后续显式覆盖外部文件。
- `rebind_path`：把 Missing 文档显式绑定到用户选择的现有文件路径。

`save_failed` 的恢复不是新 action。调用方应重试 `document_save`，或使用 `document_save(mode=save_as)`。

### `document_close`

`document_close` 只关闭文档会话，不保存文件。

- 干净会话直接关闭。
- dirty 会话默认返回 `document_dirty`，调用方必须先保存或显式选择丢弃。
- `dirty_policy=discard` 且会话 dirty 时必须提供 `confirmed=true`。
- “保存并关闭”由调用方先执行 `document_save`，再执行 `document_close`；不得在 close 内偷偷保存或合并另一套保存规则。

## 通用约定

### 路径与身份

1. 普通文件路径使用 UTF-8 字符串。UI 必须传绝对路径；CLI 可使用 `working_directory` 解析相对路径；MCP 必须传绝对路径或显式 `working_directory`。
2. Core 路径规范化遵循平台规则：Windows 大小写不敏感；macOS 默认保留大小写；符号链接与 junction 不跟随到文档范围之外。
3. Windows Shell 命名空间路径不属于本能力。调用方必须走系统打开路径，或返回 `document_path_invalid`。
4. `document_id` 是会话身份。既有路径默认使用规范化路径派生的稳定 id；未命名文档由 Core 生成 `doc_` id。
5. `document_save(mode=save_as)` 成功后保持 `document_id` 不变，只更新路径、display name、provider 和磁盘基线。
6. 同一进程内，规范化绝对路径最多对应一个活动文档会话。再次 open 同一路径只返回已有会话。
7. `document_id` 不跨进程恢复。Workbench 会话保存路径、provider id 和安全 view state，不保存活动 `document_id` 作为跨重启事实。
8. 路径比较、`save_as` 目标已打开检查和 rebind 去重必须使用同一平台路径适配器。

### 三类 revision 与 fingerprint

文档契约区分三种不透明或可验证标识：

| 字段 | 形状 | 用途 |
| --- | --- | --- |
| `revision` | `rev_` 前缀的不透明字符串 | 文档会话状态版本；用于 `expected_revision` 并发控制 |
| `baseline.logical_sha256` | 64 位小写十六进制 SHA-256 | 比较工作副本是否 dirty |
| `baseline.disk_sha256` | 64 位小写十六进制 SHA-256 | 比较磁盘文件是否被外部修改 |

规则：

- `revision` 在创建会话、成功保存、成功另存为、重新加载、保留外部修改和 rebind 后推进。
- 状态查询、未变化 save、幂等 replay 和失败调用不得推进 revision。
- 无实际变化的 `document_save` 返回当前 revision 和 `changed=false`。
- `logical_sha256` 计算规范化后的 UTF-8 文本：LF 行尾、不含 BOM。它不受 Windows/macOS 行尾保存策略影响。
- `disk_sha256` 计算实际文件字节。文本 CRLF/BOM、图片编码和文档包字节差异都会反映在该 hash 中。
- 外部修改检测始终比较 `disk_sha256`，不能只看 mtime 或大小。
- `change_token` 是外部修改快照的短期 token。它对同一 `document_id`、expected disk hash 和 current disk hash 必须稳定；任一输入变化时生成新 token，不替代 revision。

### 文档描述与能力

所有能力返回同一 `DocumentDescriptor` 和 `EditorCapabilities`：

```json
{
  "document_id": "document-2e6e3b5c8c2f63a9d31f64e7",
  "path": "/work/Kite/README.md",
  "display_name": "README.md",
  "document_kind": "markdown",
  "content_class": "markdown",
  "language": "markdown",
  "provider_id": "markdown",
  "matched": "extension",
  "capabilities": {
    "level": "basic_edit",
    "can_edit": true,
    "can_save_as": true,
    "can_export": true,
    "reload_on_external_change": true,
    "max_inline_bytes": 8388608
  }
}
```

字段约束：

| 字段 | 类型 | 语义 |
| --- | --- | --- |
| `document_id` | string | 进程内文档会话身份；同一路径复用 |
| `path` | string/null | 规范化路径；未命名文档为 null |
| `display_name` | string | 仅用于显示和安全恢复，不是身份 |
| `document_kind` | enum | `markdown` / `text` / `image` / `mindmap` / `docx` / `xlsx` / `unknown` |
| `content_class` | enum | `markdown` / `code` / `plain_text` / `image` / `mindmap` / `external` |
| `language` | string | Source language token，例如 `rust`、`markdown`、`text` |
| `provider_id` | string | 稳定 Provider id：`markdown`、`text`、`image`、`xmind`、`docx`、`xlsx`、`external` |
| `matched` | enum | `extension` / `mime` / `probe` / `provider_hint` / `fallback` |
| `capabilities.level` | enum | `preview` / `basic_edit` / `lossless_edit` / `external_open` |
| `capabilities.can_edit` | boolean | Provider 是否允许应用内编辑 |
| `capabilities.can_save_as` | boolean | Provider 是否允许另存为 |
| `capabilities.can_export` | boolean | Provider 是否声明导出能力；P3.2 不新增导出工具 |
| `capabilities.reload_on_external_change` | boolean | 干净文档是否可由 UI 通过 `document_recover` 自动重新加载 |
| `capabilities.max_inline_bytes` | integer/null | Provider 可内联处理的源文件最大字节 |

能力约束：

- `level=preview` 或 `external_open` 时 `can_edit=false`。
- UI 只能依据 `capabilities` 显示或禁用编辑、保存和另存为入口。
- Provider 能力与实际按钮不一致时，必须修正注册表或 UI，不得在渲染层硬编码例外。
- `content_class=code` 使用 `provider_id=text` 和具体 `language`；不为每种语言创建 capability 或 Provider。
- `content_class=external` 时不得创建应用内文档页签作为 P0 行为；返回系统外部打开建议。
- `docx`、`xlsx` 在 P3.2 是 `external_open`。不得把包内 XML 编辑暴露成完整 Office 编辑。

### 格式与能力检测

解析顺序固定为：

1. 校验路径存在、是普通文件、大小未超过检测上限。
2. 规范化路径，并生成 `document_kind=unknown` 的初始 descriptor。
3. 精确、大小写不敏感的最长扩展名匹配 Provider，命中后返回 `matched=extension`。
4. 扩展名未命中且调用方提供 MIME 时，按注册表 MIME 匹配，返回 `matched=mime`。
5. 显式、可信的 `provider_hint` 仅用于 Workbench 会话恢复；Provider 仍存在且路径类别兼容时返回 `matched=provider_hint`。否则重新探测并返回 warning。
6. 扩展名和 MIME 都未命中时，最多读取 4 KiB：
   - 已知图片魔数先识别为 `image`；
   - 合法 UTF-8、无 NUL、无已知二进制魔数识别为 `text`；
   - 其余返回 `external`。
7. 任何失败或未知格式返回内置 `external` Provider，不返回打开失败；输出 `outcome=external_required` 或 `preview.mode=external`。
8. 内容探测永远不得把未知文件猜成 Markdown。Markdown 只来自扩展名、MIME 或可信 provider hint。

内容类别规则：

| 用户类别 | 典型 Provider | 判定 | 编辑 | 预览 |
| --- | --- | --- | --- | --- |
| Markdown | `markdown` | `.md`、`.markdown`、`.mdx`、`.mk` 或 Markdown MIME | 是 | GFM 语义预览或源码 |
| 代码 | `text` | 已知代码扩展名，`language != text` | 是 | 带语言 token 的文本预览 |
| 纯文本 | `text` | 文本扩展名、已知文本文件名或 UTF-8 探测 | 是 | 文本预览 |
| 图片 | `image` | 扩展名或图片魔数 | 否 | 图片元数据和可选有界预览 |
| Mindmap | `xmind` | `.xmind` 等已注册扩展名 | 由 #251 跟踪 | 只读或有界预览；不属于 P3.2 编辑 DoD |
| External | `external` | 未命中或不可安全内联 | 否 | `mode=external`，由 UI 建议系统打开 |

图片格式规则：

- P3.2 必须支持解码 `png`、`jpg`、`jpeg`、`gif`、`webp`、`bmp`、`ico`。
- 动画 GIF/WebP 默认只解码首帧并返回 `animated=true`、`frame_count`（可取得时）。
- 单文件最大 64 MiB；源宽或高最大 32768；解码分配上限 256 MiB。
- 默认预览框最大 1920x1440，保持比例且不放大。
- `tif`、`tiff`、`avif` 可以按扩展名识别为图片，但未完成跨平台解码验收前必须返回 `preview.mode=unsupported`，不得崩溃或误走文本 Provider。
- SVG 继续由注册表的文本 Provider 管理，不得作为可编辑 raster image。只有已验收的安全 SVG 渲染路径可提供图片外观预览。

文本规则：

- 可编辑文档要求 UTF-8；允许 UTF-8 BOM。非 UTF-8、含 NUL 或超过 Provider 内联上限时拒绝编辑并给出外部打开或只读降级建议。
- 读取时保留 `line_ending` 和 `has_bom` 元数据；逻辑缓冲区统一为 LF、无 BOM。
- 保存时默认恢复打开时检测到的行尾和 BOM，调用方不能通过 UI 隐式改变。
- 代码语言由共享 `language_for_path` 语义产生；未知语言使用 `text`，但仍可编辑。
- Markdown 预览使用安全的 GFM 语义，不执行脚本、事件处理器或不安全 HTML。

### 文档会话状态

`document_open` 返回并维护以下快照：

```json
{
  "document_id": "document-2e6e3b5c8c2f63a9d31f64e7",
  "revision": "rev_01JABCDEFDOCUMENT",
  "lifecycle": "open",
  "read_only": false,
  "dirty": false,
  "external_changed": false,
  "save_failed": false,
  "external_change_acknowledged": false,
  "baseline": {
    "logical_sha256": "0e09a76258d16a2eaf9aaa64d4ed56acb4b87e7147b7f5495670ecc888db0e65",
    "disk_sha256": "8ab2a3ae27f7fe85c01a52a76e20982e9d219e94119379cde39aa77b18b76ca7",
    "byte_len": 17,
    "modified_at_unix_ms": 1764561600000
  },
  "disk": {
    "exists": true,
    "disk_sha256": "8ab2a3ae27f7fe85c01a52a76e20982e9d219e94119379cde39aa77b18b76ca7",
    "byte_len": 17,
    "modified_at_unix_ms": 1764561600000
  },
  "working_copy_sha256": "0e09a76258d16a2eaf9aaa64d4ed56acb4b87e7147b7f5495670ecc888db0e65",
  "external_change": null,
  "recovery_options": [],
  "warnings": []
}
```

状态字段：

| 字段 | 语义 |
| --- | --- |
| `lifecycle` | `open` 或 `closed`；查询已关闭 tombstone 时可为 `closed` |
| `read_only` | 叠加状态，可由 Provider、`mode=preview` 或文件系统只读导致 |
| `dirty` | 工作副本逻辑 hash 与 baseline 不同；没有工作副本观测时保持最近已知值 |
| `external_changed` | 当前磁盘 hash 与 baseline disk hash 不同，或文件缺失 |
| `save_failed` | 最近一次保存失败；下一次 save/recover 成功可清除 |
| `external_change_acknowledged` | 用户已确认保留工作副本；允许随后显式覆盖外部修改，不代表外部修改已消失 |
| `baseline` | 最近一次成功打开、保存或重新加载后的逻辑与磁盘基线 |
| `disk` | 最近一次状态检查的磁盘 fingerprint |
| `working_copy_sha256` | 最近一次 open/save/recover/status 调用传入或产生的工作副本逻辑 hash |
| `external_change` | 外部修改详情和 `change_token`；无修改时为 null |
| `recovery_options` | 当前可调用的恢复 action 和所需确认 |

工作副本规则：

- Core 不持有原生文本缓冲区。UI 在收到 native change 事件后，必须防抖调用 `document_status` 并传入 `working_copy_sha256`。
- CLI 可以通过 `content_sha256` 计算同一逻辑 hash，不需要暴露正文。
- `document_save` 请求中的 `content` 和 `content_sha256` 必须一致；Core 不信任调用方声明的 dirty。
- 保存期间继续编辑时，保存结果只声明已持久化请求中的内容 hash。调用方必须再次调用 `document_status` 判断后续缓冲区是否仍 dirty。
- 图片和外部 Provider 没有工作副本，`dirty=false`。

状态转换：

```text
无会话 --document_open--> open(clean)
open --working_copy_sha256 改变--> dirty
dirty --document_save 成功--> open(clean)
open/dirty --document_status 检测磁盘变化--> external_changed
open/dirty --document_save 失败--> save_failed
external_changed --document_recover(reload_from_disk)--> open(clean)
external_changed --document_recover(keep_working_copy)--> dirty + overwrite authorized
external_changed --document_save(save_as)--> open(clean, new path)
open/dirty --文件删除或移动--> Missing
Missing --document_recover(rebind_path)--> open 或 external_changed
任意 open 状态 --document_close(clean)--> closed
dirty --document_close(discard + confirmed)--> closed
```

`read_only` 是叠加状态，可与上述任一 open 状态共存。`document_save(mode=save)` 对 `read_only=true` 返回 `document_read_only`；如果 Provider 声明 `can_save_as=true`，仍可显式另存到可写目标。

## `preview_inspect`

### 输入

```json
{
  "path": "/work/Kite/docs/architecture/preview-document-capability.md",
  "working_directory": null,
  "mime_hint": "text/markdown",
  "include_content": true,
  "max_text_chars": 6000,
  "max_image_width": 1920,
  "max_image_height": 1440,
  "include_image_data": false
}
```

| 字段 | 类型 | 默认值 | 约束 |
| --- | --- | --- | --- |
| `path` | string | 必填 | 绝对路径；CLI 可配合 `working_directory` |
| `working_directory` | string/null | null | CLI/MCP 解析相对路径使用；UI 必须为 null 或绝对目录 |
| `mime_hint` | string/null | null | 仅扩展名未命中时参与解析 |
| `include_content` | boolean | `true` | 是否返回文本或 Markdown 预览内容 |
| `max_text_chars` | integer | `6000` | `1..65536` |
| `max_image_width` | integer | `1920` | `1..8192` |
| `max_image_height` | integer | `1440` | `1..8192` |
| `include_image_data` | boolean | `false` | 为 true 时返回有界 PNG 预览 base64 |

### 成功 `data`

```json
{
  "path": "/work/Kite/README.md",
  "document": {
    "document_id": "document-2e6e3b5c8c2f63a9d31f64e7",
    "path": "/work/Kite/README.md",
    "display_name": "README.md",
    "document_kind": "markdown",
    "content_class": "markdown",
    "language": "markdown",
    "provider_id": "markdown",
    "matched": "extension",
    "capabilities": {
      "level": "basic_edit",
      "can_edit": true,
      "can_save_as": true,
      "can_export": true,
      "reload_on_external_change": true,
      "max_inline_bytes": 8388608
    }
  },
  "file": {
    "byte_len": 29,
    "modified_at_unix_ms": 1764561600000,
    "disk_sha256": "c1a3b9f800f02b730505f76fdd94b260535812dd77a3c58f749af0a887277477"
  },
  "preview": {
    "mode": "markdown",
    "content": {
      "text": "# Kite\n\nCapability contract.\n",
      "encoding": "utf-8",
      "decoding": "strict",
      "line_ending": "lf",
      "has_bom": false,
      "chars_returned": 29,
      "bytes_read": 29,
      "truncated": false
    }
  },
  "warnings": []
}
```

图片示例：

```json
{
  "path": "/work/Kite/assets/logo.png",
  "document": {
    "document_id": "document-4cbe5f7cc48d7f73e3a21ce5",
    "path": "/work/Kite/assets/logo.png",
    "display_name": "logo.png",
    "document_kind": "image",
    "content_class": "image",
    "language": "image",
    "provider_id": "image",
    "matched": "extension",
    "capabilities": {
      "level": "preview",
      "can_edit": false,
      "can_save_as": false,
      "can_export": false,
      "reload_on_external_change": true,
      "max_inline_bytes": 268435456
    }
  },
  "file": {
    "byte_len": 18342,
    "modified_at_unix_ms": 1764561600000,
    "disk_sha256": "7ee07c7ed9091e3733e53b496dd47e6f39c848f4ca9e54f85ca939d66f340ea4"
  },
  "preview": {
    "mode": "image",
    "image": {
      "format": "png",
      "source_width": 1024,
      "source_height": 512,
      "preview_width": 1024,
      "preview_height": 512,
      "has_alpha": true,
      "animated": false,
      "frame_count": 1,
      "data_png_base64": null
    }
  },
  "warnings": []
}
```

外部降级示例：

```json
{
  "path": "/work/Kite/build/payload.zzz",
  "document": {
    "document_id": "document-9b5f0b16b66fea5f5aa18665",
    "path": "/work/Kite/build/payload.zzz",
    "display_name": "payload.zzz",
    "document_kind": "unknown",
    "content_class": "external",
    "language": "unknown",
    "provider_id": "external",
    "matched": "fallback",
    "capabilities": {
      "level": "external_open",
      "can_edit": false,
      "can_save_as": false,
      "can_export": false,
      "reload_on_external_change": false,
      "max_inline_bytes": null
    }
  },
  "file": {
    "byte_len": 4096,
    "modified_at_unix_ms": 1764561600000,
    "disk_sha256": "fa5bd837bf3bdf4d10eb670ff6ef73893f8594194cc51e8cf6f76ab5e50af33e"
  },
  "preview": {
    "mode": "external",
    "reason": "unsupported_format"
  },
  "warnings": []
}
```

### 语义

- `preview_inspect` 不创建 `document_id` 会话，返回的 `document_id` 是路径派生身份，可用于展示和后续 open 对照，不代表会话已存在。
- 文本预览默认读取文件头部 64 KiB，再返回最多 `max_text_chars` 个字符。`truncated=true` 时必须保留明确的截断元数据。
- `.log` 文件默认读取尾部 64 KiB，并保持最后 `max_text_chars` 字符；`source=tail` 由实现设置在 content 中。
- Markdown 返回安全的 GFM 语义信息。UI 可以使用共享 renderer，也可以使用原生 Markdown 视图；不得改变标题、链接、表格、任务列表和代码块语义。
- `include_image_data=true` 时返回 PNG base64，最长边受 `max_image_width`、`max_image_height` 限制。PNG 输出最大 8 MiB；超限返回 `document_preview_too_large`。
- 图片数据只用于明确请求的预览。Core、CLI 和 MCP 日志不得记录 base64、文本片段或图片 hash 以外的正文。
- `preview_inspect` 不修改访问时间以外的文件元数据，不创建缓存文件，不推进任何 revision。
- `CoreResult.changed=false`、`recovery_point=null`。允许在 `--read-only` 模式调用。

## `document_open`

### 输入

既有文件：

```json
{
  "path": "/work/Kite/README.md",
  "mode": "edit",
  "mime_hint": null,
  "provider_hint": "markdown",
  "include_content": true
}
```

未命名文档：

```json
{
  "path": null,
  "mode": "edit",
  "mime_hint": null,
  "provider_hint": "markdown",
  "include_content": true,
  "untitled": {
    "display_name": "Untitled.md",
    "content_class": "markdown",
    "language": "markdown",
    "initial_content": ""
  }
}
```

| 字段 | 类型 | 默认值 | 约束 |
| --- | --- | --- | --- |
| `path` | string/null | 必填 | 既有文件为绝对路径；未命名文档为 null |
| `mode` | `preview` / `edit` | `preview` | `edit` 要求 Provider `can_edit=true` |
| `mime_hint` | string/null | null | 仅扩展名未命中时使用 |
| `provider_hint` | string/null | null | 会话恢复提示；失效时重新探测并 warning |
| `include_content` | boolean | `true` | 是否返回正文或图片描述的可编辑内容 |
| `untitled.display_name` | string | 必填 | 未命名文档显示名，必须带稳定扩展名或显式 Provider hint |
| `untitled.content_class` | enum | 必填 | 仅允许 `markdown`、`code`、`plain_text` |
| `untitled.language` | string | 必填 | 新建文档语言 token |
| `untitled.initial_content` | string | `""` | 未命名文档初始逻辑文本；不得含 NUL |

### 成功 `data`

```json
{
  "outcome": "opened",
  "document": {
    "document_id": "document-2e6e3b5c8c2f63a9d31f64e7",
    "path": "/work/Kite/README.md",
    "display_name": "README.md",
    "document_kind": "markdown",
    "content_class": "markdown",
    "language": "markdown",
    "provider_id": "markdown",
    "matched": "provider_hint",
    "capabilities": {
      "level": "basic_edit",
      "can_edit": true,
      "can_save_as": true,
      "can_export": true,
      "reload_on_external_change": true,
      "max_inline_bytes": 8388608
    }
  },
  "state": {
    "document_id": "document-2e6e3b5c8c2f63a9d31f64e7",
    "revision": "rev_01JABCDEFDOCUMENT",
    "lifecycle": "open",
    "read_only": false,
    "dirty": false,
    "external_changed": false,
    "save_failed": false,
    "external_change_acknowledged": false,
    "baseline": {
      "logical_sha256": "0e09a76258d16a2eaf9aaa64d4ed56acb4b87e7147b7f5495670ecc888db0e65",
      "disk_sha256": "c1a3b9f800f02b730505f76fdd94b260535812dd77a3c58f749af0a887277477",
      "byte_len": 29,
      "modified_at_unix_ms": 1764561600000
    },
    "disk": {
      "exists": true,
      "disk_sha256": "c1a3b9f800f02b730505f76fdd94b260535812dd77a3c58f749af0a887277477",
      "byte_len": 29,
      "modified_at_unix_ms": 1764561600000
    },
    "working_copy_sha256": "0e09a76258d16a2eaf9aaa64d4ed56acb4b87e7147b7f5495670ecc888db0e65",
    "external_change": null,
    "recovery_options": [],
    "warnings": []
  },
  "content": {
    "kind": "text",
    "text": "# Kite\n\nCapability contract.\n",
    "encoding": "utf-8",
    "line_ending": "lf",
    "has_bom": false,
    "logical_sha256": "0e09a76258d16a2eaf9aaa64d4ed56acb4b87e7147b7f5495670ecc888db0e65",
    "byte_len": 29,
    "truncated": false
  }
}
```

外部 Provider：

```json
{
  "outcome": "external_required",
  "document": {
    "document_id": "document-9b5f0b16b66fea5f5aa18665",
    "path": "/work/Kite/build/payload.zzz",
    "display_name": "payload.zzz",
    "document_kind": "unknown",
    "content_class": "external",
    "language": "unknown",
    "provider_id": "external",
    "matched": "fallback",
    "capabilities": {
      "level": "external_open",
      "can_edit": false,
      "can_save_as": false,
      "can_export": false,
      "reload_on_external_change": false,
      "max_inline_bytes": null
    }
  },
  "state": null,
  "content": null
}
```

### 语义

- `outcome` 取值 `opened`、`already_open`、`external_required`。只有 `opened` 新建会话；`already_open` 返回已有会话；`external_required` 不创建会话。
- 同一规范化路径再次打开时，不得读取磁盘覆盖已有 dirty 缓冲区。返回已有会话和最新状态；如果检测到外部修改，同时返回 `external_changed=true` 和 recovery 选项。
- 未命名文档必须有非空 `idempotency_key`。同一 key replay 返回同一未命名文档；不同 key 会创建不同 `document_id`。
- `mode=edit` 且 Provider `can_edit=false` 时返回 `document_read_only`，恢复建议使用 `mode=preview`。
- `mode=preview` 对可编辑文档创建只读会话，但仍使用同一路径身份。之后同一路径 `mode=edit` open 可以提升同一会话的只读叠加状态；不得创建第二个并存的文档实例。
- 文件系统不可写但 Provider 可编辑时，允许以 `read_only=true` 打开并报告 warning。另存为是否可用仍由 `can_save_as` 和权限决定。
- `content` 在 `include_content=false` 或外部 Provider 时为 null。文本和 Markdown 的 `content.kind=text`；图片的 `content.kind=image` 只返回格式、宽高、透明和帧信息，不返回像素。
- 打开已内联图片文档不解码整张图片；图片显示仍需调用 `preview_inspect(include_image_data=true)` 或平台安全图片加载器。
- 打开失败不得留下可查询的半初始化文档会话。
- `provider_hint` 不存在时重新解析，并在 `state.warnings` 返回 `document_provider_re_resolved`。
- 新会话 `CoreResult.changed=true`；reuse、provider hint 变化和外部降级为 `false`。`CoreResult.recovery_point=document_id`。

## `document_status`

### 输入

```json
{
  "document_id": "document-2e6e3b5c8c2f63a9d31f64e7",
  "working_copy_sha256": "0e09a76258d16a2eaf9aaa64d4ed56acb4b87e7147b7f5495670ecc888db0e65",
  "check_external": true
}
```

| 字段 | 类型 | 默认值 | 约束 |
| --- | --- | --- | --- |
| `document_id` | string | 必填 | 活动或短时 tombstone 文档 id |
| `working_copy_sha256` | string/null | 必填（可编辑） | 规范化 UTF-8 逻辑工作副本 SHA-256；只读/图片文档可为 null |
| `check_external` | boolean | `true` | true 时重新读取磁盘 fingerprint；false 只返回会话快照 |

### 成功 `data`

```json
{
  "document": {
    "document_id": "document-2e6e3b5c8c2f63a9d31f64e7",
    "path": "/work/Kite/README.md",
    "display_name": "README.md",
    "document_kind": "markdown",
    "content_class": "markdown",
    "language": "markdown",
    "provider_id": "markdown",
    "matched": "extension",
    "capabilities": {
      "level": "basic_edit",
      "can_edit": true,
      "can_save_as": true,
      "can_export": true,
      "reload_on_external_change": true,
      "max_inline_bytes": 8388608
    }
  },
  "state": {
    "document_id": "document-2e6e3b5c8c2f63a9d31f64e7",
    "revision": "rev_01JABCDEFDOCUMENT",
    "lifecycle": "open",
    "read_only": false,
    "dirty": true,
    "external_changed": true,
    "save_failed": false,
    "external_change_acknowledged": false,
    "baseline": {
      "logical_sha256": "0e09a76258d16a2eaf9aaa64d4ed56acb4b87e7147b7f5495670ecc888db0e65",
      "disk_sha256": "c1a3b9f800f02b730505f76fdd94b260535812dd77a3c58f749af0a887277477",
      "byte_len": 29,
      "modified_at_unix_ms": 1764561600000
    },
    "disk": {
      "exists": true,
      "disk_sha256": "0ba4c3fbc3c4f041f2fca94230d88676cc6fa9a15c8f12b8cf4e54f9ee8c85e7",
      "byte_len": 31,
      "modified_at_unix_ms": 1764561605000
    },
    "working_copy_sha256": "8f51e0b4ce5e6af62dc0e3986f2ae5c2c7c9e5e81fbb544b620aa6a0aab72033",
    "external_change": {
      "kind": "content_changed",
      "expected_disk_sha256": "c1a3b9f800f02b730505f76fdd94b260535812dd77a3c58f749af0a887277477",
      "current_disk_sha256": "0ba4c3fbc3c4f041f2fca94230d88676cc6fa9a15c8f12b8cf4e54f9ee8c85e7",
      "expected_byte_len": 27,
      "current_byte_len": 31,
      "change_token": "ext_01JABCDEFCHANGE",
      "detected_at_unix_ms": 1764561606000
    },
    "recovery_options": [
      "reload_from_disk",
      "keep_working_copy",
      "save_as"
    ],
    "warnings": []
  }
}
```

文件缺失：

```json
{
  "document": {
    "document_id": "document-2e6e3b5c8c2f63a9d31f64e7",
    "path": "/work/Kite/README.md",
    "display_name": "README.md",
    "document_kind": "markdown",
    "content_class": "markdown",
    "language": "markdown",
    "provider_id": "markdown",
    "matched": "extension",
    "capabilities": {
      "level": "basic_edit",
      "can_edit": true,
      "can_save_as": true,
      "can_export": true,
      "reload_on_external_change": true,
      "max_inline_bytes": 8388608
    }
  },
  "state": {
    "document_id": "document-2e6e3b5c8c2f63a9d31f64e7",
    "revision": "rev_01JABCDEFDOCUMENT2",
    "lifecycle": "open",
    "read_only": false,
    "dirty": true,
    "external_changed": true,
    "save_failed": false,
    "external_change_acknowledged": false,
    "baseline": {
      "logical_sha256": "0e09a76258d16a2eaf9aaa64d4ed56acb4b87e7147b7f5495670ecc888db0e65",
      "disk_sha256": "c1a3b9f800f02b730505f76fdd94b260535812dd77a3c58f749af0a887277477",
      "byte_len": 29,
      "modified_at_unix_ms": 1764561600000
    },
    "disk": {
      "exists": false,
      "disk_sha256": null,
      "byte_len": null,
      "modified_at_unix_ms": null
    },
    "working_copy_sha256": "8f51e0b4ce5e6af62dc0e3986f2ae5c2c7c9e5e81fbb544b620aa6a0aab72033",
    "external_change": {
      "kind": "missing",
      "expected_disk_sha256": "c1a3b9f800f02b730505f76fdd94b260535812dd77a3c58f749af0a887277477",
      "current_disk_sha256": null,
      "expected_byte_len": 27,
      "current_byte_len": null,
      "change_token": "ext_01JABCDEFMISSING",
      "detected_at_unix_ms": 1764561607000
    },
    "recovery_options": [
      "rebind_path",
      "save_as"
    ],
    "warnings": []
  }
}
```

### 语义

- `document_status` 永远只读，不更新 baseline、不清除 `save_failed`、不重载 content，`CoreResult.changed=false`。
- `check_external=true` 时读取当前文件大小、mtime 和完整 `disk_sha256`。完整 hash 受 Provider 文件大小上限约束；图片使用文件字节 hash，不解码。
- 可编辑文档调用 `document_status` 时必须提供 `working_copy_sha256`；只读、图片和 external 文档可为 null。UI 必须在 native change 事件后防抖更新，例如 100–250 ms；键盘输入本身不是 Core 业务状态。
- 干净文档发生外部修改时返回 `external_changed=true`，但不自动改 baseline。UI 可以依据 `capabilities.reload_on_external_change=true` 自动调用 `document_recover(reload_from_disk)`，因为是否可自动重载来自 Core 能力。
- dirty 文档发生外部修改时返回 `recovery_options`，UI 展示重新加载、保留当前更改或另存为。
- 文件删除和移动都表现为 `external_change.kind=missing`。本能力不扫描磁盘猜测移动目标；用户必须 `rebind_path`。
- `change_token` 每次磁盘 fingerprint 变化时变化。任何使用 token 的恢复请求若发现磁盘再次变化，返回 `document_change_token_stale`。
- 状态查询不创建 watcher、不订阅文件系统。跨平台 watcher 可以在后续 P3 独立能力中定义，不能改变本状态契约。

## `document_save`

### 输入

```json
{
  "document_id": "document-2e6e3b5c8c2f63a9d31f64e7",
  "expected_revision": "rev_01JABCDEFDOCUMENT",
  "mode": "save",
  "destination_path": null,
  "content": "# Kite\n\nUpdated capability contract.\n",
  "content_sha256": "da7c1d72f020d3fa85b29c00b8cb59932707bb7d7aa65c5b6a12cce6be177f6d",
  "change_token": null,
  "expected_target_disk_sha256": null,
  "overwrite": false
}
```

另存为：

```json
{
  "document_id": "document-2e6e3b5c8c2f63a9d31f64e7",
  "expected_revision": "rev_01JABCDEFDOCUMENT",
  "mode": "save_as",
  "destination_path": "/work/Kite/docs/README-copy.md",
  "content": "# Kite\n\nUpdated capability contract.\n",
  "content_sha256": "da7c1d72f020d3fa85b29c00b8cb59932707bb7d7aa65c5b6a12cce6be177f6d",
  "change_token": null,
  "expected_target_disk_sha256": null,
  "overwrite": false
}
```

| 字段 | 类型 | 默认值 | 约束 |
| --- | --- | --- | --- |
| `document_id` | string | 必填 | 活动文档会话；closed tombstone 不可保存 |
| `expected_revision` | string | 必填 | 必须匹配当前 `state.revision` |
| `mode` | `save` / `save_as` / `overwrite_external` | `save` | `overwrite_external` 同时要求 `confirmed=true` |
| `destination_path` | string/null | null | 仅 `save_as` 必填；必须由 Core 重新解析 Provider |
| `content` | string | 必填 | 规范化逻辑文本；不得含 NUL；不得用于图片或 external Provider |
| `content_sha256` | string | 必填 | `content` 的 UTF-8 LF/无 BOM SHA-256；不匹配返回 `document_content_hash_mismatch` |
| `overwrite` | boolean | `false` | `save_as` 目标存在时必须为 true 且 `confirmed=true` |
| `change_token` | string/null | null | `overwrite_external` 必填；必须匹配最新 `document_status` token |
| `expected_target_disk_sha256` | string/null | null | `save_as` 覆盖已有目标时必填；目标 fingerprint 变化则拒绝 |

### 成功 `data`

```json
{
  "saved": true,
  "mode": "save",
  "document": {
    "document_id": "document-2e6e3b5c8c2f63a9d31f64e7",
    "path": "/work/Kite/README.md",
    "display_name": "README.md",
    "document_kind": "markdown",
    "content_class": "markdown",
    "language": "markdown",
    "provider_id": "markdown",
    "matched": "extension",
    "capabilities": {
      "level": "basic_edit",
      "can_edit": true,
      "can_save_as": true,
      "can_export": true,
      "reload_on_external_change": true,
      "max_inline_bytes": 8388608
    }
  },
  "revision": "rev_01JABCDEFDOCUMENT2",
  "content_sha256": "da7c1d72f020d3fa85b29c00b8cb59932707bb7d7aa65c5b6a12cce6be177f6d",
  "disk": {
    "exists": true,
    "disk_sha256": "3a4bfb0ee3f61d4288a517a3a5f8a87dbca2098499ee89e2aa0fb96419d09ed1",
    "byte_len": 37,
    "modified_at_unix_ms": 1764561609000
  },
  "warnings": [],
  "recovery": {
    "kind": "none",
    "retryable": false,
    "next_action": null
  }
}
```

### 保存模式

| 模式 | 目标 | 外部修改检查 | 目标存在 | 确认 |
| --- | --- | --- | --- | --- |
| `save` | 当前 `document.path` | 必须匹配 `baseline.disk_sha256` | 必须存在；Missing 返回 `document_missing` | 否 |
| `save_as` | `destination_path` | 不要求目标曾是当前 baseline | `overwrite=false` 时拒绝；`overwrite=true` 需要确认 | 覆盖时是 |
| `overwrite_external` | 当前 `document.path` | 允许与 baseline 不同，但必须使用最新状态中的 recovery 授权 | 必须存在 | 是 |

### 语义

- `document_save` 必须先校验 `expected_revision`、逻辑 `content_sha256`、Provider `can_edit`、源路径可写性和目标路径安全。
- 文本保存顺序：规范化 LF 文本 -> 校验 NUL -> 按 baseline 行尾与 BOM 编码 -> 同目录临时文件 -> flush/sync -> 原子替换 -> 重新读取并计算 fingerprint -> 推进 revision。
- `save_as` 必须保持当前 Provider 类型。目标扩展名解析到不同 Provider 时返回 `document_provider_mismatch`，不得静默转换格式。目标路径与当前路径规范化后相同时按 `save` 处理。
- `save_as` 目标已经被同一进程内任何文档会话打开时返回 `document_save_target_open`，包括干净文档。调用方必须选择另一路径或先显式关闭目标会话；Core 不静默合并两份文档身份。
- 目标已存在但 `overwrite=false` 返回 `document_save_target_exists`，不得截断目标。`overwrite=true` 时必须使用 `expected_target_disk_sha256` 校验目标未在确认后变化；目标缺失或 hash 不匹配返回 `document_target_changed`。
- 正常保存发现磁盘 hash 与 baseline 不同，返回 `document_external_change_detected`，不得覆盖。状态会话保留 dirty 和 `external_changed=true`，并提供 `change_token`。
- 用户选择保留当前更改后，调用方仍必须显式调用 `document_save(mode=overwrite_external)`，提供当前 `change_token` 和 `confirmed=true`。该模式重新读取当前磁盘 hash；若 token 或 fingerprint 又变化，返回新的外部修改冲突。
- 保存内容编码后的字节与当前磁盘字节完全相同，并且路径未变化时，不执行无意义替换，返回 `saved=false`、当前 revision、`changed=false`。
- `CoreResult.changed=true` 仅在文件内容、路径或可观察磁盘状态实际变化时为真。revision 写入失败或幂等 replay 都为 `false`。
- 保存失败必须保持旧主文件和备份可恢复，保留会话 dirty 与 `save_failed=true`，不得在错误 message 中回显正文。
- 成功保存清除 `external_changed`、`external_change_acknowledged`、`save_failed` 和 `change_token`，更新 baseline 与工作副本 hash，`state.dirty=false`。
- `CoreResult.recovery_point=document_id`。结果 data 中的 `recovery` 只描述下一步，不包含平台文案。
- 写调用必须提供幂等 key。replay 返回首次成功结果，`idempotent_replay=true`、`changed=false`。

### 图片与外部 Provider

- `document_save` 不支持图片、Mindmap P3.2 外编辑或 external Provider；返回 `document_read_only` 或 `document_provider_mismatch`。
- 图片导出、图片格式转换和 office 文档写回属于未来能力，不得复用 `document_save` 偷偷实现。

## `document_recover`

### 输入

```json
{
  "document_id": "document-2e6e3b5c8c2f63a9d31f64e7",
  "expected_revision": "rev_01JABCDEFDOCUMENT2",
  "action": "reload_from_disk",
  "change_token": "ext_01JABCDEFCHANGE",
  "working_copy_sha256": "8f51e0b4ce5e6af62dc0e3986f2ae5c2c7c9e5e81fbb544b620aa6a0aab72033",
  "path": null,
  "include_content": true
}
```

可用 action：

| action | 用途 | `change_token` | 需要 path | dirty 时确认 | 写文件 |
| --- | --- | --- | --- | --- | --- |
| `reload_from_disk` | 丢弃工作副本，采用当前磁盘内容 | 外部修改或 missing 时必填 | 否 | 是 | 否 |
| `keep_working_copy` | 确认保留当前工作副本，允许后续覆盖 | 外部修改时必填 | 否 | 否 | 否 |
| `rebind_path` | 把 Missing 文档绑定到用户选择的现有文件 | missing 时必填 | 是 | 否 | 否 |

重新绑定示例：

```json
{
  "document_id": "document-2e6e3b5c8c2f63a9d31f64e7",
  "expected_revision": "rev_01JABCDEFDOCUMENT2",
  "action": "rebind_path",
  "change_token": "ext_01JABCDEFMISSING",
  "working_copy_sha256": "8f51e0b4ce5e6af62dc0e3986f2ae5c2c7c9e5e81fbb544b620aa6a0aab72033",
  "path": "/work/Kite/archive/README.md",
  "include_content": true
}
```

| 字段 | 类型 | 默认值 | 约束 |
| --- | --- | --- | --- |
| `document_id` | string | 必填 | 活动文档会话 |
| `expected_revision` | string | 必填 | 必须匹配当前 revision |
| `action` | enum | 必填 | 上表三种 action |
| `change_token` | string/null | null | 与 `document_status` 返回 token 精确匹配 |
| `working_copy_sha256` | string/null | 必填（可编辑） | 用于判断 reload 是否会丢弃 dirty 内容；只读文档可为 null |
| `path` | string/null | null | 仅 `rebind_path` 必填 |
| `include_content` | boolean | `true` | reload/rebind 后是否返回新的逻辑文本 |

### 成功 `data`

```json
{
  "action": "reload_from_disk",
  "document": {
    "document_id": "document-2e6e3b5c8c2f63a9d31f64e7",
    "path": "/work/Kite/README.md",
    "display_name": "README.md",
    "document_kind": "markdown",
    "content_class": "markdown",
    "language": "markdown",
    "provider_id": "markdown",
    "matched": "extension",
    "capabilities": {
      "level": "basic_edit",
      "can_edit": true,
      "can_save_as": true,
      "can_export": true,
      "reload_on_external_change": true,
      "max_inline_bytes": 8388608
    }
  },
  "state": {
    "document_id": "document-2e6e3b5c8c2f63a9d31f64e7",
    "revision": "rev_01JABCDEFDOCUMENT3",
    "lifecycle": "open",
    "read_only": false,
    "dirty": false,
    "external_changed": false,
    "save_failed": false,
    "external_change_acknowledged": false,
    "baseline": {
      "logical_sha256": "0ba4c3fbc3c4f041f2fca94230d88676cc6fa9a15c8f12b8cf4e54f9ee8c85e7",
      "disk_sha256": "0ba4c3fbc3c4f041f2fca94230d88676cc6fa9a15c8f12b8cf4e54f9ee8c85e7",
      "byte_len": 31,
      "modified_at_unix_ms": 1764561605000
    },
    "disk": {
      "exists": true,
      "disk_sha256": "0ba4c3fbc3c4f041f2fca94230d88676cc6fa9a15c8f12b8cf4e54f9ee8c85e7",
      "byte_len": 31,
      "modified_at_unix_ms": 1764561605000
    },
    "working_copy_sha256": "0ba4c3fbc3c4f041f2fca94230d88676cc6fa9a15c8f12b8cf4e54f9ee8c85e7",
    "external_change": null,
    "recovery_options": [],
    "warnings": []
  },
  "content": {
    "kind": "text",
    "text": "# Kite\n\nExternal update accepted.\n",
    "encoding": "utf-8",
    "line_ending": "lf",
    "has_bom": false,
    "logical_sha256": "0ba4c3fbc3c4f041f2fca94230d88676cc6fa9a15c8f12b8cf4e54f9ee8c85e7",
    "byte_len": 31,
    "truncated": false
  }
}
```

### 语义

- `reload_from_disk` 必须重新读取并校验当前磁盘 fingerprint；token 不匹配返回 `document_change_token_stale`。若工作副本 hash 与 baseline 不同，缺少 `confirmed=true` 返回 `confirmation_required`。
- `reload_from_disk` 成功后以磁盘内容替换 baseline 和工作副本观测值，清除 external/save_failed，推进 revision。它不写文件。
- `keep_working_copy` 不清除 dirty，也不把外部内容合并进缓冲区。它记录 `external_change_acknowledged=true`，允许随后 `document_save(mode=overwrite_external)`；如果磁盘在保存前再次变化，仍必须再次确认。
- `keep_working_copy` 成功推进 revision，`CoreResult.changed=true`，因为会话授权状态发生变化；不返回正文。
- `rebind_path` 只接受现有普通文件。目标已被另一活动文档占据时返回 `document_save_target_open`。保存 `document_id` 不变。
- `rebind_path` 后如果目标 disk hash 与当前 baseline 相同，只更新路径并保持工作副本；如果不同，返回 `external_changed=true` 和新 token，由调用方继续选择 reload 或 keep。
- Missing 文档的 `save_as` 直接走 `document_save(mode=save_as)`，不要求先 rebind。
- `save_failed` 不属于 recover action；状态返回 `recovery_options=["retry_save","save_as"]`，调用方重试 save 或另存为。
- 每次非 replay 成功恢复推进 revision。写调用必须提供幂等 key，replay `changed=false`。

## `document_close`

### 输入

```json
{
  "document_id": "document-2e6e3b5c8c2f63a9d31f64e7",
  "expected_revision": "rev_01JABCDEFDOCUMENT3",
  "working_copy_sha256": "0ba4c3fbc3c4f041f2fca94230d88676cc6fa9a15c8f12b8cf4e54f9ee8c85e7",
  "dirty_policy": "error"
}
```

显式丢弃：

```json
{
  "document_id": "document-2e6e3b5c8c2f63a9d31f64e7",
  "expected_revision": "rev_01JABCDEFDOCUMENT3",
  "working_copy_sha256": "8f51e0b4ce5e6af62dc0e3986f2ae5c2c7c9e5e81fbb544b620aa6a0aab72033",
  "dirty_policy": "discard"
}
```

| 字段 | 类型 | 默认值 | 约束 |
| --- | --- | --- | --- |
| `document_id` | string | 必填 | 活动文档会话 |
| `expected_revision` | string | 必填 | 必须匹配当前 revision |
| `working_copy_sha256` | string/null | 必填（可编辑） | 用于重新判断 dirty；只读文档可为 null |
| `dirty_policy` | `error` / `discard` | `error` | `discard` 且 dirty 时必须 `confirmed=true` |

### 成功 `data`

```json
{
  "closed": true,
  "document_id": "document-2e6e3b5c8c2f63a9d31f64e7",
  "revision": "rev_01JABCDEFDOCUMENT4",
  "discarded_dirty": false,
  "warnings": []
}
```

### 语义

- close 不检查 Provider 的编辑能力；预览会话和图片会话同样可以关闭。
- 干净会话直接关闭，推进 revision，移除活动 registry 条目，并设置 `CoreResult.changed=true`。
- dirty 且 `dirty_policy=error` 返回 `document_dirty`，会话保持打开，错误 details 包含当前 revision、dirty 和 recovery options。
- dirty 且 `dirty_policy=discard` 但缺少确认时返回 `confirmation_required`；有确认时关闭并返回 `discarded_dirty=true`。
- external_changed 本身不阻止关闭；是否丢失修改仍由 working copy 与 baseline 的 dirty 比较决定。
- External Provider 没有会话，不能调用 close。
- 写调用必须提供幂等 key。成功 close 保留短时 tombstone 供 replay；过期后同一 close key 不再保证可 replay，调用方应把它视为一次性操作。
- 多窗口共享同一 `document_id`。关闭一个宿主只释放该宿主的 UI 引用，不直接调用 `document_close`；仅当最后一个宿主释放时，UI 调用 `document_close`。宿主引用计数是 UI-only 呈现生命周期，不持久化、不影响 dirty，也不进入 `SessionDocument`。

## 只读、破坏性、幂等、确认与取消

| Capability | 只读模式 | `readOnlyHint` | `destructiveHint` | 幂等 key | 动态确认 | 超时 / 取消 |
| --- | --- | --- | --- | --- | --- | --- |
| `preview_inspect` | 允许 | true | false | 不需要 | 否 | 受 deadline 限制；不提供 cancel |
| `document_open` | 拒绝 | false | false | 未命名文档必须；既有路径可选 | 否 | 受 deadline 限制；不提供 cancel |
| `document_save` | 拒绝 | false | false | 必须 | `save_as` 覆盖、`overwrite_external` | 受 deadline 限制；不提供 cancel |
| `document_close` | 拒绝 | false | false | 必须 | `dirty_policy=discard` 且 dirty | 受 deadline 限制；不提供 cancel |
| `document_status` | 允许 | true | false | 不需要 | 否 | 受 deadline 限制；不提供 cancel |
| `document_recover` | 拒绝 | false | false | 必须 | `reload_from_disk` 丢弃 dirty | 受 deadline 限制；不提供 cancel |

### 只读模式

- `kite-cli --read-only` 和 `kite-mcp --read-only` 只允许 `preview_inspect`、`document_status`。
- 只读模式必须在任何会话创建、文件写入、目录创建、临时文件创建之前拒绝写能力。
- `document_status` 可以读取磁盘 hash，但不能刷新 baseline、写入缓存或修复路径。
- `preview_inspect` 不创建文档会话。允许只读查看一个文件不代表允许 `document_open`。

### 破坏性

`document_save` 和 `document_close` 的静态 `destructiveHint=false`，因为普通保存和干净关闭不是高危操作。实现必须在 dispatch 内对以下分支执行动态确认：

- `document_save(mode=overwrite_external)`。
- `document_save(mode=save_as, overwrite=true)` 且目标存在。
- `document_close(dirty_policy=discard)` 且 document dirty。
- `document_recover(reload_from_disk)` 且 working copy dirty。

缺少 `ExecutionContext.confirmed=true` 时，必须在产生任何副作用前返回 `confirmation_required`。错误 details 只包含 capability、分支原因、document id 和 path hash，不回显正文。

### 幂等

- `document_save`、`document_close`、`document_recover` 必须依据完整的规范化参数和 `document_id` 形成请求 fingerprint。
- 同一幂等 key 和相同参数 replay 返回首次成功结果，`changed=false`，`idempotent_replay=true`。
- 同一 key 被不同工具或不同参数复用，返回 `idempotency_conflict`。
- 保存失败不缓存为成功 replay。调用方用新 key 重试。
- `document_open` 对既有路径按路径天然去重。未命名 open 如果没有幂等 key，返回 `idempotency_key_required`。
- `preview_inspect` 和 `document_status` 天然幂等，不需要 key。

### 超时与取消

预览和文档编辑在 P3.2 是有界本地操作，不新增 operation registry、`document_operation_status` 或 `document_operation_cancel`：

- 文本编辑上限 8 MiB。
- 文档包整体上限 64 MiB，包内可编辑内容上限 8 MiB。
- 图片源文件上限 64 MiB，解码分配上限 256 MiB。
- Markdown 实时预览由 UI 在 256 KiB 以上暂停；预览语义不阻塞完整编辑和保存。
- deadline 到期返回 `timeout`，退出码 7。已开始的原子写若无法在 deadline 内完成，仍必须在后台安全结束或恢复到旧主文件；不得留下截断主文件。
- 若未来增加超大图片/文档流式处理或跨卷写回，必须另立长任务契约，提供 operation id、事件、状态和取消，不能静默改变这六个能力为异步。

## 敏感内容、日志与隐私边界

文档正文属于调用方数据，默认不进入诊断。

禁止进入以下位置：

- `trace`、`tracing`、stdout/stderr 诊断、崩溃报告、遥测事件和性能采样标签。
- CLI 错误 JSON、MCP 工具错误、平台日志、系统通知和审计摘要。
- idempotency key、request fingerprint、revision、change token、临时文件名或缓存键。
- Workbench `SessionDocument`、`window-state.json`、`ui.json`、Recent Items 或平台 UserDefaults。
- 文档保存的临时文件之外的位置。

允许记录的元数据：

- `document_id`、`provider_id`、`content_class`、`language`。
- 逻辑和磁盘 SHA-256。
- 字节数、字符数、行数、是否截断。
- 稳定错误码、Core error kind、duration bucket、是否 replay。
- 路径仅用于本地诊断时也必须遵循平台隐私策略；遥测默认只记录路径 hash 或 basename。

CLI/MCP 输出规则：

- 正文只在调用方显式请求 `include_content=true` 时返回，且输出到成功的 stdout/structuredContent。
- 保存正文必须通过 `--content-file`、`--args-file` 或进程内 UI 缓冲区传入；禁止把正文作为 shell argv 记录进通用 CLI 历史。
- `document_save` 的成功结果不返回保存后的正文，只返回 hash、revision、长度和恢复信息。
- `document_status` 永远不返回正文。
- 图片 base64 只在 `include_image_data=true` 时返回，不能进入日志、错误 details 或 MCP content 的摘要文案。
- Markdown 渲染必须阻止脚本、事件处理器、危险 URL scheme 和不安全 HTML；预览不能成为执行文档内容的入口。

临时文件与原子写：

- 临时文件必须位于目标文件同一目录，名称不可包含正文或用户文件名以外的新敏感信息。
- 临时文件必须使用目标平台的私有默认权限，写入失败和进程退出时尽力清理。
- 正常保存不得把内容写到系统临时目录后再跨卷移动，避免泄漏和原子性丢失。
- 保存成功后只保留平台原子写实现需要的备份；备份不得进入调试日志或长期缓存。
- Core 内存中的幂等缓存和文档会话不写持久化正文。CLI 一次性进程退出、MCP/UI 进程结束后正文由操作系统回收。

## 稳定错误码

所有错误使用统一 `CoreError`，业务错误必须给出稳定 `code`、`kind`、`retryable`、`recovery`，不得只返回平台原始错误字符串。

| code | kind | CLI exit | retryable | 恢复建议 |
| --- | --- | ---: | --- | --- |
| `document_not_found` | not_found | 4 | 否 | 重新 open 路径或结束已关闭会话 |
| `document_path_invalid` | invalid_input | 2 | 否 | 使用普通绝对文件路径；Shell 命名空间走系统打开 |
| `document_is_directory` | invalid_input | 2 | 否 | 选择文件而不是目录 |
| `document_too_large` | invalid_input | 2 | 否 | 使用外部程序或提高 Provider 明确上限 |
| `document_encoding_unsupported` | external | 6 | 否 | 转换为 UTF-8 或使用外部编辑器 |
| `document_binary_unsupported` | external | 6 | 否 | 使用系统外部打开 |
| `document_preview_decode_failed` | external | 6 | 是 | 重试读取或使用外部图片查看器 |
| `document_preview_too_large` | invalid_input | 2 | 否 | 降低预览尺寸或关闭 image data |
| `document_provider_unavailable` | external | 6 | 是 | 重新 open 让注册表重新解析 |
| `document_provider_mismatch` | conflict | 5 | 否 | 保持原 Provider；另存为匹配扩展名 |
| `document_read_only` | forbidden | 3 | 否 | 使用 preview 或 save_as 到可写目标 |
| `document_revision_conflict` | conflict | 5 | 是 | 重新 document_status 后使用新 revision |
| `document_external_change_detected` | conflict | 5 | 是 | 重新加载、保留并确认覆盖或另存为 |
| `document_change_token_stale` | conflict | 5 | 是 | 重新 document_status 获取新 token |
| `document_dirty` | conflict | 5 | 否 | 保存后关闭或显式确认丢弃 |
| `document_save_target_exists` | conflict | 5 | 否 | 更换目标或显式 overwrite+confirm |
| `document_save_target_open` | conflict | 5 | 否 | 先关闭目标文档或选择另一路径 |
| `document_target_changed` | conflict | 5 | 是 | 重新检查目标并再次确认覆盖 |
| `document_save_failed` | external | 6 | 是 | 检查权限、磁盘空间、锁和 Provider 编码 |
| `document_content_hash_mismatch` | invalid_input | 2 | 否 | 重新计算 content_sha256 |
| `document_invalid_content` | invalid_input | 2 | 否 | 修复 NUL、XML/JSON 或 Provider 校验错误 |
| `document_recovery_not_applicable` | conflict | 5 | 否 | 重新 status 并选择当前 recovery option |
| `document_missing` | not_found | 4 | 是 | rebind_path 或 save_as |
| `read_only_mode` | forbidden | 3 | 否 | 获得写授权后重试 |
| `confirmation_required` | forbidden | 3 | 否 | 使用 confirmed 执行上下文重试同一分支 |
| `idempotency_key_required` | invalid_input | 2 | 否 | 提供非空幂等 key |
| `idempotency_conflict` | conflict | 5 | 否 | 使用新 key 或恢复首次请求参数 |
| `timeout` | timeout | 7 | 是 | 增加 deadline 或使用外部程序 |
| `cancelled` | cancelled | 130 | 是 | 重新发起请求 |

错误 details 允许返回：

- `document_id`、`provider_id`、mode、action。
- expected/current revision 和 hash。
- expected/current byte length。
- dirty/external_changed/save_failed 布尔值。
- recovery options。

错误 details 禁止返回：

- 文档正文、差异片段、图片 base64、工作副本。
- 原始系统调用输出中含有正文的完整字符串。
- 凭据、URL query、Authorization header 或 cookie。

## `CoreResult` 映射

| capability | `data` | `state` | `changed` | `recovery_point` |
| --- | --- | --- | --- | --- |
| `preview_inspect` | preview + document + file | null | false | null |
| `document_open` | outcome + document + content | 文档状态快照 | 新建会话 true；复用/外部 false | 新会话为 `document_id` |
| `document_save` | saved + revision + disk + recovery | 保存后文档状态快照 | 文件/路径实际变化 true；no-op/replay false | `document_id` |
| `document_status` | document + state | 同一文档状态快照 | false | null |
| `document_recover` | action + document + state + optional content | 恢复后文档状态快照 | 会话状态实际变化 true；replay false | `document_id` |
| `document_close` | closed + revision + discarded_dirty | 关闭状态快照或 null | 会话实际关闭 true；replay false | null |

`state` 中的文档快照与 `data.state` 使用同一形状。调用方不得从 `readOnlyHint` 推断 `changed`；例如 `document_open` 是写会话能力但复用已有文档时 `changed=false`。

## CLI 契约与示例

`kite-cli` 只调用 Core API。通用 `kite-cli call` 和 `kite-cli batch` 是强制基线；友好子命令只是参数糖和进程内编排，不得包含第二套格式判断、保存校验或恢复状态机。

### 通用调用

```bash
# 只读检查 Markdown
kite-cli --read-only call preview_inspect \
  --args '{"path":"/work/Kite/README.md","include_content":true,"max_text_chars":2000}'

# 只读检查图片元数据
kite-cli --read-only call preview_inspect \
  --args '{"path":"/work/Kite/assets/logo.png","include_image_data":false}'

# 长驻 batch 中打开、查询和保存
kite-cli batch
```

`batch` stdin 使用 JSONL；同一进程内保留 `document_id`、revision 和幂等缓存：

```text
{"tool":"document_open","arguments":{"path":"/work/Kite/README.md","mode":"edit","include_content":true},"context":{"traceId":"doc-open-1"}}
{"tool":"document_status","arguments":{"document_id":"document-2e6e3b5c8c2f63a9d31f64e7","working_copy_sha256":"da7c1d72f020d3fa85b29c00b8cb59932707bb7d7aa65c5b6a12cce6be177f6d"},"context":{"traceId":"doc-status-1"}}
{"tool":"document_save","arguments":{"document_id":"document-2e6e3b5c8c2f63a9d31f64e7","expected_revision":"rev_01JABCDEFDOCUMENT","mode":"save","destination_path":null,"content":"# Kite\n\nUpdated capability contract.\n","content_sha256":"da7c1d72f020d3fa85b29c00b8cb59932707bb7d7aa65c5b6a12cce6be177f6d","overwrite":false},"context":{"traceId":"doc-save-1","idempotencyKey":"doc-save-1"}}
{"tool":"document_close","arguments":{"document_id":"document-2e6e3b5c8c2f63a9d31f64e7","expected_revision":"rev_01JABCDEFDOCUMENT2","working_copy_sha256":"da7c1d72f020d3fa85b29c00b8cb59932707bb7d7aa65c5b6a12cce6be177f6d","dirty_policy":"error"},"context":{"traceId":"doc-close-1","idempotencyKey":"doc-close-1"}}
```

### 友好命令

以下命令是允许的进程内糖。它们必须在同一 CLI 进程中调用同一 Core API；不能直接调用 `TextDocument`、`preview::read_text_preview` 或 `load_image_preview`：

```bash
kite-cli --read-only preview inspect /work/Kite/README.md \
  --include-content --max-text-chars 2000

kite-cli --idempotency-key save-001 document save /work/Kite/README.md \
  --content-file /work/Kite/.fixtures/README.next.md \
  --expected-disk-sha256 c1a3b9f800f02b730505f76fdd94b260535812dd77a3c58f749af0a887277477

kite-cli --idempotency-key save-as-001 document save /work/Kite/README.md \
  --content-file /work/Kite/.fixtures/README.next.md \
  --mode save-as --destination /work/Kite/README-copy.md
```

`document save` 糖的固定顺序：

1. 读取 `--expected-disk-sha256` 时只作为额外前置校验。
2. 调用 `document_open(mode=edit, include_content=false)`。
3. 读取 `--content-file`，计算逻辑 `content_sha256`。
4. 调用 `document_save`。
5. 保存成功后调用 `document_close`。保存失败时不执行 close，并以同一结构化错误退出。
6. 进程退出后不承诺恢复 `document_id`。

### 成功输出

```json
{
  "trace_id": "preview-001",
  "data": {
    "path": "/work/Kite/README.md",
    "document": {
      "document_id": "document-2e6e3b5c8c2f63a9d31f64e7",
      "path": "/work/Kite/README.md",
      "display_name": "README.md",
      "document_kind": "markdown",
      "content_class": "markdown",
      "language": "markdown",
      "provider_id": "markdown",
      "matched": "extension",
      "capabilities": {
        "level": "basic_edit",
        "can_edit": true,
        "can_save_as": true,
        "can_export": true,
        "reload_on_external_change": true,
        "max_inline_bytes": 8388608
      }
    },
    "file": {
      "byte_len": 29,
      "modified_at_unix_ms": 1764561600000,
      "disk_sha256": "c1a3b9f800f02b730505f76fdd94b260535812dd77a3c58f749af0a887277477"
    },
    "preview": {
      "mode": "markdown",
      "content": {
        "text": "# Kite\n\nCapability contract.\n",
        "encoding": "utf-8",
        "decoding": "strict",
        "line_ending": "lf",
        "has_bom": false,
        "chars_returned": 29,
        "bytes_read": 29,
        "truncated": false
      }
    },
    "warnings": []
  },
  "state": null,
  "changed": false,
  "idempotent_replay": false
}
```

### 外部修改错误

```json
{
  "kind": "conflict",
  "code": "document_external_change_detected",
  "message": "document changed on disk since it was opened",
  "retryable": true,
  "recovery": "Call document_status, then reload, keep the working copy, or save as a new path.",
  "details": {
    "document_id": "document-2e6e3b5c8c2f63a9d31f64e7",
    "expected_disk_sha256": "c1a3b9f800f02b730505f76fdd94b260535812dd77a3c58f749af0a887277477",
    "current_disk_sha256": "0ba4c3fbc3c4f041f2fca94230d88676cc6fa9a15c8f12b8cf4e54f9ee8c85e7",
    "recovery_options": [
      "reload_from_disk",
      "keep_working_copy",
      "save_as"
    ]
  }
}
```

stderr 输出以上 JSON，退出码 `5`。不得把本地或磁盘正文放入 message、recovery 或 details。

### dirty close 错误

```json
{
  "kind": "conflict",
  "code": "document_dirty",
  "message": "document has unsaved changes",
  "retryable": false,
  "recovery": "Save the document, or request dirty_policy=discard with explicit confirmation.",
  "details": {
    "document_id": "document-2e6e3b5c8c2f63a9d31f64e7",
    "revision": "rev_01JABCDEFDOCUMENT3",
    "dirty": true,
    "recovery_options": [
      "save",
      "discard_and_close"
    ]
  }
}
```

退出码 `5`。

### 只读拒绝

```bash
kite-cli --read-only call document_save \
  --args '{"document_id":"document-2e6e3b5c8c2f63a9d31f64e7","expected_revision":"rev_01JABCDEFDOCUMENT","mode":"save","content":"x","content_sha256":"2d711642b726b04401627ca9fbac32f5c8530fb1903cc4db02258717921a4881","overwrite":false}'
```

```json
{
  "kind": "forbidden",
  "code": "read_only_mode",
  "message": "document_save changes state and is unavailable in read-only mode",
  "retryable": false,
  "recovery": "Retry without read-only mode after obtaining write authorization."
}
```

退出码 `3`。

### 确认丢弃

```bash
kite-cli --idempotency-key close-discard-1 --confirm call document_close \
  --args '{"document_id":"document-2e6e3b5c8c2f63a9d31f64e7","expected_revision":"rev_01JABCDEFDOCUMENT3","working_copy_sha256":"8f51e0b4ce5e6af62dc0e3986f2ae5c2c7c9e5e81fbb544b620aa6a0aab72033","dirty_policy":"discard"}'
```

成功时 stdout 返回 `CoreResult`，其中 `data.closed=true`、`data.discarded_dirty=true`、`changed=true`。

## MCP 暴露期望

### Tools

`kite-mcp tools/list` 必须从 `CoreApi::tool_specs()` 自动暴露六个工具：

| MCP tool | readOnlyHint | destructiveHint | idempotentHint | 说明 |
| --- | --- | --- | --- | --- |
| `preview_inspect` | true | false | true | 无状态预览和格式检查 |
| `document_open` | false | false | true | 创建或复用进程内文档会话 |
| `document_save` | false | false | true | 保存、另存为、确认后覆盖 |
| `document_close` | false | false | true | 关闭会话；dynamic confirm |
| `document_status` | true | false | true | dirty、external change 和恢复选项 |
| `document_recover` | false | false | true | 显式恢复 action |

要求：

- 六个工具使用封闭输入 Schema，未知字段拒绝。
- Schema、描述、annotations 与 Core registry 完全一致；不得在 MCP 维护第二份工具清单。
- 写工具的 `_meta` 必须支持 `idempotencyKey`，覆盖/丢弃分支必须支持 `confirmed=true`，并继续强制服务级 `--read-only`。
- `tools/call` 的错误使用 `isError=true`，`structuredContent.error` 保留 kind/code/retryable/recovery/details。
- 文档正文只允许出现在 `structuredContent.data.content` 或 `structuredContent.data.preview.content`。面向模型的短文本 `content[0].text` 必须使用摘要，不得再次复制正文或图片 base64。
- 不在 MCP Resources 中暴露活动文档缓冲区或任意文件内容。本契约不新增文档 Resource。
- 由于文档会话是进程范围的，MCP 客户端必须在同一 MCP server 进程内完成 open/status/save/recover/close。服务重启后旧 `document_id` 返回 `document_not_found`。

### `preview_inspect` 调用示例

```json
{
  "jsonrpc": "2.0",
  "id": 42,
  "method": "tools/call",
  "params": {
    "name": "preview_inspect",
    "arguments": {
      "path": "/work/Kite/README.md",
      "include_content": false,
      "max_text_chars": 2000
    },
    "_meta": {
      "traceId": "mcp-preview-42"
    }
  }
}
```

成功响应：

```json
{
  "jsonrpc": "2.0",
  "id": 42,
  "result": {
    "content": [
      {
        "type": "text",
        "text": "Inspected README.md as markdown (basic_edit), 27 bytes."
      }
    ],
    "structuredContent": {
      "trace_id": "mcp-preview-42",
      "data": {
        "path": "/work/Kite/README.md",
        "document": {
          "document_id": "document-2e6e3b5c8c2f63a9d31f64e7",
          "path": "/work/Kite/README.md",
          "display_name": "README.md",
          "document_kind": "markdown",
          "content_class": "markdown",
          "language": "markdown",
          "provider_id": "markdown",
          "matched": "extension",
          "capabilities": {
            "level": "basic_edit",
            "can_edit": true,
            "can_save_as": true,
            "can_export": true,
            "reload_on_external_change": true,
            "max_inline_bytes": 8388608
          }
        },
        "file": {
          "byte_len": 29,
          "modified_at_unix_ms": 1764561600000,
          "disk_sha256": "c1a3b9f800f02b730505f76fdd94b260535812dd77a3c58f749af0a887277477"
        },
        "preview": {
          "mode": "markdown"
        },
        "warnings": []
      },
      "state": null,
      "changed": false,
      "idempotent_replay": false
    },
    "isError": false
  }
}
```

### `document_save` 确认示例

```json
{
  "jsonrpc": "2.0",
  "id": 43,
  "method": "tools/call",
  "params": {
    "name": "document_save",
    "arguments": {
      "document_id": "document-2e6e3b5c8c2f63a9d31f64e7",
      "expected_revision": "rev_01JABCDEFDOCUMENT",
      "mode": "overwrite_external",
      "destination_path": null,
      "content": "# Kite\n\nUpdated capability contract.\n",
      "content_sha256": "da7c1d72f020d3fa85b29c00b8cb59932707bb7d7aa65c5b6a12cce6be177f6d",
      "change_token": "ext_01JABCDEFCHANGE",
      "expected_target_disk_sha256": null,
      "overwrite": false
    },
    "_meta": {
      "traceId": "mcp-save-43",
      "idempotencyKey": "mcp-save-43",
      "confirmed": true
    }
  }
}
```

缺少 `confirmed=true` 时返回 `isError=true` 和 `confirmation_required`，不得写文件。

## Windows 与 macOS UI 映射

UI 只保留原生编辑缓冲区、输入法、选择、布局、滚动、Markdown 渲染视图、窗口和确认文案。文档格式识别、能力、dirty、保存冲突、外部修改和恢复动作全部来自 Core API。

### Windows GPUI

| 用户入口 / 现状 | 当前路径 | 目标 capability |
| --- | --- | --- |
| Files 预览栏格式判断与内容读取 | `src/app.rs` 的 `is_image_preview_entry`、`is_text_preview_entry`、`is_editor_preview_entry`、`read_text_preview`、`load_image_preview` 调用 | `preview_inspect` |
| 独立 Preview/Editor 内容视图 | `src/preview_window.rs` 的 `PreviewKind`、`TextDocument`、`dirty`、save、conflict、reload | `document_open` / `document_status` / `document_save` / `document_recover` / `document_close` |
| Documents 工作区、页签和冲突弹窗 | `src/documents_workspace.rs` 的路径去重、`ConflictPrompt`、close prompt、save-as 校验 | 只编排同一组文档能力；不得复制 conflict/dirty 规则 |
| 文档格式注册 | `src/document.rs` 的 `EditorRegistry` | Core 内部 Provider 事实源；UI 只读返回的 descriptor/capabilities |
| 文本/包内 XML 读写 | `src/text_editor.rs` | Core 领域适配器；UI 不得直接调用 |
| Markdown 渲染和编辑器 buffer | `src/preview_window.rs` 中的 `EditorState` / `TextViewState`、150 ms debounce | UI-only 呈现；正文由 native buffer 持有 |

Windows 迁移要求：

- `src/app.rs` 的 preview 常量和扩展名判定改为读取 `preview_inspect` 的 document/capabilities，不保留第四份格式表。
- `src/preview_window.rs` 不再直接持有 `TextDocument` 作为业务事实。它保留 gpui-kit editor buffer；open/status/save/recover/close 通过 `CoreClient` 强类型请求。
- `src/documents_workspace.rs` 的 `ConflictPrompt` 只根据 `document_status` 的 `external_change` 和 `recovery_options` 渲染按钮；不得通过字符串匹配领域错误来推断冲突。
- `dirty` dot、窗口标题和关闭按钮读取 `document_status`。native change 后防抖计算 logical hash 并查询状态。
- 打开同一路径必须调用 Core 并激活同一 `document_id`，不得依赖 `PreviewWindow` 实例或 UI 路径表去重。
- 文本保存不再调用 `TextDocument::save`；`document_save` 内部复用同一原子写与编码逻辑。
- `save_as` 对话框只选择目标；Provider 兼容、目标已打开、覆盖确认由 Core 判定并返回。
- 外部修改 watcher 可以作为 UI 触发源；检测、token 和 recovery 仍由 `document_status` / `document_recover` 决定。

### macOS SwiftUI + AppKit

| 用户入口 / 现状 | 当前路径 | 目标 capability |
| --- | --- | --- |
| Files 右侧预览与编辑按钮 | `apps/macos/Sources/KitePreviewPane.swift` 的 Quick Look、`isEditableTextFile`、`isMarkdownFile` | `preview_inspect` |
| 文本编辑窗口 | `apps/macos/Sources/TextEditorWindow.swift` 的 `TextEditorDocumentModel`、`core.openTextDocument`、`core.saveTextDocument`、`isDirty` | `document_open` / `document_status` / `document_save` / `document_recover` / `document_close` |
| 按路径去重 | `TextEditorWindowController.controllers` | Core `document_id`；窗口控制器只维护宿主引用 |
| 编辑能力 predicate | `apps/macos/Sources/KitePlatform.swift` 的 `isMarkdownFile` / `isEditableTextFile` | 移除或改为展示层快捷判断；最终以 Core capabilities 为准 |
| 工作区文件树打开 | `apps/macos/Sources/WorkspaceEditorWindow.swift` | 调 `document_open` 后再进入 Documents/Preview 宿主 |
| Quick Look 和 Markdown WKWebView | `KiteQuickLookPreview`、`LiveMarkdownPreview` | UI-only 渲染；不得成为业务格式判断 |

macOS 迁移要求：

- `TextEditorDocumentModel` 不再直接持有 `TextDocumentDto` 作为业务状态机，也不直接调用 `openTextDocument` / `saveTextDocument`。它持有 `NSTextView` 缓冲区和 Core 返回的 `document_id`、revision、baseline、capabilities。
- `isDirty` 由 `document_status` 的 `state.dirty` 驱动。NSTextView didChange 只触发防抖 status 查询；保存后再次 status 确认当前缓冲区是否仍 dirty。
- `windowShouldClose` 只渲染 Save / Don't Save / Cancel。Save 调用 `document_save`；Don't Save 调用 `document_recover` 不需要，直接 `document_close(dirty_policy=discard, confirmed=true)`；取消保持会话。
- `TextEditorWindowController` 的路径去重改为 `document_id` 去重。Workbench Tab、独立窗口和 Quick Preview 的编辑入口共享同一 Core 会话。
- `KitePlatform` 不再维护可编辑扩展名数组。Quick Look 和系统外部打开保留为 external Provider 的 UI 降级。
- Markdown 源码/预览/并排布局是 UI 状态；接入 #250 后存入安全 view state，不进入文档正文或 dirty 定义。

### UI-only 例外

以下状态和动作不需要独立 Core capability：

- GPUI `EditorState`、AppKit `NSTextView`、选择、光标、Undo/Redo 栈和 IME。
- 滚动位置、折行、行号、空白字符显示、Markdown 布局切换和预览渲染。
- 窗口尺寸、位置、材质、动画、焦点、菜单和快捷键。
- 保存/丢弃/取消确认框和错误文案。
- 宿主引用计数和激活哪一窗口。
- Quick Look 作为 external Provider 的平台呈现。

例外不得继续拥有：

- 扩展名/MIME/provider 判定。
- dirty、external change、revision、conflict 或 recovery 规则。
- 直接文件读写、路径去重、保存格式选择或内容 hash 校验。

## Workbench #245 / #250 集成

### #245 Document 模型消费方式

#245 负责 Workbench Tab、DocumentTab、EditorProvider 注册表和会话 v2 envelope；本契约负责文档生命周期能力。

边界：

1. `DocumentTab` 只持久化稳定文档身份所需字段：`document_id`（运行时）、`path`、`display_name`、`provider_id`、`content_class`、`language` 和安全 `view_state`。
2. `document_id` 不跨进程恢复；会话恢复以 `path` + `provider_id` 为提示重新调用 `document_open`，获取新的进程内 `document_id` 和 revision。
3. 不持久化正文、dirty、baseline hash、working copy hash、change token、save_failed 或 external-changed 标志。重启后以磁盘事实重新打开和检测。
4. 同一路径在 Workbench Tab、弹出窗口和 Quick Preview 编辑入口中必须通过 `document_open` 返回同一个 `document_id`。
5. #245 的 `DocumentState` 可以是 UI 展示枚举，但必须从 `document_status` 的 `lifecycle/read_only/dirty/external_changed/save_failed` 派生，不得自行维护冲突状态。
6. 未知 Provider 和 provider hint 失效时，`document_open` 返回 `external_required`，Workbench 不创建应用内 Tab，并按平台统一提示“使用系统程序打开”。
7. 文档被移动/删除后，`document_status` 返回 `external_change.kind=missing`。Workbench 可保留 Tab 作为恢复宿主，但不得猜测新路径；用户选择路径后调用 `document_recover(rebind_path)`。
8. 多宿主关闭：关闭 Tab 或弹窗只释放 UI 引用；最后一个引用释放时调用 `document_close`。宿主引用计数不进入 SessionDocument。

推荐恢复顺序：

```text
settings_get
  -> session_restore
  -> 遍历 Documents Tab
  -> document_open(path, provider_hint, mode)
  -> document_status(check_external=true)
  -> 如需自动重载且 clean，document_recover(reload_from_disk)
  -> 构建 Workbench UI
```

### #250 Markdown Provider

Markdown 是第一个通用 Document Provider，不是新的顶层 Workspace 或 Tab 类型：

- 扩展名和 MIME 以 `EditorRegistry` 的 `markdown` Provider 为准。
- 打开、保存、另存为、外部修改和关闭全部调用本契约能力。
- 源码、实时预览和并排布局是 Provider view state。
- Markdown 保存沿用 `text_editor` 的 BOM、行尾、8 MiB 上限、UTF-8 校验和原子写语义，但入口必须是 `document_save`。
- 大于 256 KiB 时暂停实时预览是 UI 渲染策略；文档仍可编辑和保存。
- `#250` 不得新增 `MarkdownTab`、独立 Markdown 保存函数或第二套外部修改轮询状态机。

### Session 文档消费

- `SessionDocument` 只保存恢复身份，不保存文档正文或 dirty。
- `session_restore` 只做路径存在性和类型修复，不打开文档，不计算文档 hash。
- `document_open` 在恢复后负责 Provider 重新解析、能力和外部修改检测。
- 关闭 Workbench 窗口时必须先让每个 dirty 文档执行 save/discard/cancel；取消则中止窗口关闭。
- 关闭最后一个文档宿主后才更新工作区 Documents Tab 集合并保存会话。

## 确定性临时 fixture 矩阵

所有 fixture 使用系统临时目录下的独立根目录，并注入固定时钟、revision 生成器和测试路径适配器。禁止读取真实主目录、真实 Recent Items、系统剪贴板或用户配置。

| ID | 能力 | Fixture / 操作 | 必须断言 |
| --- | --- | --- | --- |
| PREV-01 | `preview_inspect` | 1 KiB UTF-8 纯文本 | `content_class=plain_text`，正文、长度和 hash 正确 |
| PREV-02 | `preview_inspect` | `.rs` 代码文件 | `content_class=code`、`language=rust` |
| PREV-03 | `preview_inspect` | `.md` 文件，含 GFM 表格、任务和代码块 | `mode=markdown`，不执行脚本，parse/truncation 元数据正确 |
| PREV-04 | `preview_inspect` | 70 KiB 文本，`max_text_chars=100` | `truncated=true`，读取不超过 64 KiB，字符数有界 |
| PREV-05 | `preview_inspect` | `.log` 超过 64 KiB | 只保留尾部窗口，含最新行，不含最旧行 |
| PREV-06 | `preview_inspect` | 已知 PNG，请求 200x200 image data | 保持比例、不放大、PNG base64 有界 |
| PREV-07 | `preview_inspect` | 损坏 PNG | `document_preview_decode_failed`，无部分图片 |
| PREV-08 | `preview_inspect` | 无扩展名 UTF-8 文件 | 识别为 text；不得识别为 Markdown |
| PREV-09 | `preview_inspect` | 无扩展名 PNG 魔数文件 | 识别为 image，不误走 text |
| PREV-10 | `preview_inspect` | 未知二进制 `.zzz` | `external`，`matched=fallback`，不是错误 |
| DOC-01 | `document_open` | BOM + CRLF Markdown | baseline 逻辑 hash 正确，`line_ending=crlf`、`has_bom=true` |
| DOC-02 | `document_save` | 修改上例并保存 | 保留 BOM/CRLF，revision 推进，`changed=true` |
| DOC-03 | `document_save` | 原内容重复保存 | `changed=false`，revision 不变，不刷新 mtime |
| DOC-04 | `document_open` | 同一路径两次、第二次 dirty | 返回同一 `document_id`，不覆盖工作副本 |
| DOC-05 | `document_open` | 未命名 Markdown | 返回 null path，需要幂等 key，首次保存为 save_as |
| DOC-06 | `document_status` | 工作副本 hash 改变 | `dirty=true`；恢复 baseline hash 后 `dirty=false` |
| DOC-07 | `document_save` | 旧 `expected_revision` | `document_revision_conflict`，磁盘不变 |
| DOC-08 | `document_save` | 打开后磁盘内容被替换 | `document_external_change_detected`，保留 dirty |
| DOC-09 | `document_recover` | dirty + reload 无确认/有确认 | 无确认 `confirmation_required`；确认后采用磁盘 body |
| DOC-10 | `document_save` | keep working copy 后 overwrite_external | 无确认失败；确认后覆盖并清除 external 状态 |
| DOC-11 | `document_save` | 目标只读/权限不足/磁盘错误 | `document_save_failed`，旧文件可读，dirty 保持 |
| DOC-12 | `document_close` | dirty + discard 无确认/有确认 | 前者失败且会话存在，后者关闭并丢弃 |
| DOC-13 | `document_status` | 删除当前文件 | `external_change.kind=missing`，recovery 含 rebind/save_as |
| DOC-14 | `document_recover` | rebind 到目标文件 | `document_id` 不变、路径更新；hash 不同则继续报告 external |
| DOC-15 | `document_save` | save_as 到已打开目标 | `document_save_target_open`，两会话均不改变 |
| DOC-16 | `document_save` | save_as 已存在目标、overwrite=false | `document_save_target_exists`，目标字节不变 |
| DOC-17 | `document_open` | UTF-8 非法/含 NUL | `document_encoding_unsupported`，不打开可编辑会话 |
| DOC-18 | `document_open` | 大于 8 MiB 文本 | `document_too_large`，不截断后编辑 |
| DOC-19 | `document_open` | `image.png`, `mode=edit` | `document_read_only`，建议 preview |
| DOC-20 | 所有写能力 | `read_only=true` | 在任何会话或写入副作用前 `read_only_mode` |
| DOC-21 | 所有写能力 | 同一幂等 key replay | `idempotent_replay=true`，`changed=false`，不重复写 |
| DOC-22 | 日志/隐私 | 正文含 unique sentinel，执行 open/save/error | 所有日志、trace、错误和 session 中无 sentinel |
| CLI-01 | CLI | preview/open/save/status/recover/close 成功和错误路径 | stdout/stderr/退出码符合契约 |
| CLI-02 | CLI 友好命令 | `document save --content-file` | 同一进程调用 open/save/close，无私有文件写逻辑 |
| MCP-01 | MCP | `tools/list` 和六个 `tools/call` | Schema、annotations、read-only 和 `_meta` 一致 |
| MCP-02 | MCP | include_content=false | `content[0].text` 和 structuredContent 都不含正文 |
| UI-01 | UI 映射 | Windows/macOS 打开同一文件 | 同一 provider、content_class、document_id 规则 |
| UI-02 | UI 映射 | 编辑、dirty、保存冲突、关闭 | UI 只调用同一能力，不新增直接 text_editor/preview FFI |

fixture 固定规则：

- 测试时钟使用固定值 `1764561600000` 或可注入 clock；revision 只断言变化/未变化，不断言具体随机值。
- 文件 hash 使用固定 fixture 字节计算；不得依赖换行、locale 或默认编码。
- Windows 清理临时文件允许有限重试；不得因为句柄延迟而跳过断言。
- 图片 fixture 使用仓库内或代码生成的确定字节，不依赖网络。
- 平台路径 fixture 分别注入 Windows 与 macOS 规则；逻辑断言一致。
- 日志断言使用 unique sentinel，覆盖成功、错误、幂等 replay 和 confirmation failure。

## Definition of Done

### 本契约 PR

- [x] 定义六个稳定 capability id 和分组。
- [x] 定义预览、文档描述、能力、content class 和格式检测语义。
- [x] 定义 logical/disk hash、revision、dirty、external change、conflict 和 save 语义。
- [x] 定义 preview/open/save/status/recover/close 的 JSON 输入输出。
- [x] 定义只读、destructive、幂等、确认、deadline 和取消边界。
- [x] 定义敏感内容、日志和隐私边界。
- [x] 定义稳定错误码和 CLI 成功/失败示例。
- [x] 定义 MCP 暴露与 Windows/macOS UI 映射。
- [x] 定义 #245 / #250 Workbench 集成。
- [x] 定义确定性临时 fixture 矩阵和非目标。

### 后续实现 Issue/PR

- [x] `preview_inspect`、`document_open/save/close/status/recover` 进入 Core API registry。
- [x] 输入 Schema、annotations、描述和 closed schema 进入契约快照；提升 `CORE_API_CONTRACT_VERSION`。
- [x] `kite-cli list-tools`、`kite-cli batch` 与 `kite-mcp tools/list` 自动暴露同一注册表。
- [x] CLI 友好命令只编排 Core API，可在无 UI 环境完成 preview 和 save 主路径。
- [x] Core 测试覆盖文本、代码、Markdown、图片、BOM/CRLF、dirty、revision、外部修改、missing、rebind/reload、冲突、内容限制、幂等和确认。
- [x] MCP 测试覆盖 Schema 漂移、read-only、`_meta`、结构化错误和正文摘要脱敏。
- [ ] Windows Files 预览、独立 Preview/Editor 和 Documents 工作区调用同一能力。
- [x] macOS Quick Preview、TextEditorWindow 和 Workbench Documents 调用同一能力。
- [x] 已迁移 UI 删除重复格式断言、dirty 状态机、直接 `text_editor` / preview FFI 保存路径。
- [ ] UI 边界基线收缩 preview/text_editor/TextEditorWindow/KitePreviewPane 指纹。
- [ ] #245 完成 DocumentTab、Provider 恢复和同路径共享 `document_id` 的双平台验收。
- [ ] #250 完成 Markdown 源码/预览/保存/外部修改的 Workbench 验收。
- [x] 能力迁移矩阵更新为 Core API/CLI/MCP 已实现，并附实现测试证据。
- [ ] #304 在契约、实现、CLI/MCP 和双平台迁移全部完成后关闭。

## 非目标

- 不实现 PDF、DOCX、XLSX、PPTX 的完整编辑、渲染或 round-trip。
- 不实现图片编辑、裁剪、格式转换或动画播放；P3.2 只预览首帧。
- 不实现协作编辑、多人冲突合并、CRDT、文件锁服务或云同步。
- 不实现跨进程文档会话、后台文档 daemon、实时文件 watcher 或跨进程事件推送。
- 不实现自动保存策略、崩溃时未保存正文恢复、版本历史或本地备份浏览器。
- 不把语法高亮、Markdown 布局、行号、滚动、查找替换和 Undo/Redo 变成 CLI 业务能力。
- 不新增 `document_read`、`document_update_buffer`、`document_watch` 或 `document_export` 等并行公共能力；需要时另立契约。
- 不让 CLI 或 MCP 通过启动 GUI、拖拽、文件选择器或系统确认框来完成主路径。
- 不把正文、差异片段、图片 base64 或敏感路径写入日志、会话或诊断。
- 不承诺单写者文件的绝对 TOCTOU 免疫；必须在保存前重新 hash，并在平台能力允许时使用文件身份/原子替换保护，剩余竞态作为已知限制记录。

## 待后续实现确认的非阻塞事项

1. Workbench 与弹窗的宿主引用计数由 UI shell 维护，Core 只接收“最后一个宿主释放”后的 close；若未来需要跨窗口强一致引用，需新增 Core resource ownership 契约。
2. 文件 watcher 是实现层的触发优化，不是本契约能力。轮询间隔、FS event debounce 和平台 watcher 限额由实现 PR 记录性能证据。
3. revision 字符串生成器和 change token 生成器只要求不透明、不可碰撞且可注入测试，不限定 ULID/UUID/HMAC 实现。
4. 图片 base64 是否作为两个 UI 的最终共享预览传输格式，可在实现 PR 用平台渲染基准验证；若改变，Core 返回的图片元数据、尺寸上限和隐私边界不得改变。
5. 同路径干净文档被 `save_as` 目标占用时，本契约选择稳定失败而不是隐式合并；若未来支持“目标页签接管”，必须另立迁移与状态合并契约。

## 验收

```bash
# 所有本地 Markdown 链接可解析；外部链接只检查格式
python - <<'PY'
from pathlib import Path
import re
root = Path('.')
doc = Path('docs/architecture/preview-document-capability.md')
text = doc.read_text(encoding='utf-8')
missing = []
for target in re.findall(r'\[[^\]]+\]\(([^)]+)\)', text):
    if target.startswith(('http://', 'https://', '#')):
        continue
    path = (doc.parent / target.split('#', 1)[0]).resolve()
    if not path.exists():
        missing.append(str(path))
if missing:
    raise SystemExit('missing links:\n' + '\n'.join(missing))
print('local links ok')
PY

# 所有 fenced JSON 示例可解析
python - <<'PY'
from pathlib import Path
import json, re
path = Path('docs/architecture/preview-document-capability.md')
text = path.read_text(encoding='utf-8')
blocks = re.findall(r'```json\n(.*?)\n```', text, re.S)
for index, block in enumerate(blocks, 1):
    json.loads(block)
print(f'{len(blocks)} JSON examples parsed')
PY

git diff --check
```

平台实现还需要 Windows/macOS 临时 fixture 证据；截图、录屏和 UI 自动化不能替代 Core API、CLI、MCP 和跨平台映射验收。

实现 PR 的已知限制：文档会话与幂等缓存均为进程范围；保存失败分支使用稳定错误和旧文件保留语义，但权限、磁盘满和锁竞争的平台差异仍由后续平台 fixture 补充；Windows/macOS 现有内容宿主已迁移到这六个 capability，独立 Preview/Edit 宿主仍属 #271/#315。
