# Kite Workbench 架构

- 状态：P0 规范；macOS Mindmap 已接入 `document_*`、`mindmap_content` 和 `mindmap_import_*`；Windows Mindmap 适配仍由 #251 跟踪
- 总 Issue：[#244](https://github.com/wyz541/Kite/issues/244)
- 设计讨论：[#192](https://github.com/wyz541/Kite/discussions/192)
- Core：[#245](https://github.com/wyz541/Kite/issues/245)
- 交互规范：[#246](https://github.com/wyz541/Kite/issues/246)
- Windows：[#247](https://github.com/wyz541/Kite/issues/247)
- macOS：[#248](https://github.com/wyz541/Kite/issues/248)
- Git：[#249](https://github.com/wyz541/Kite/issues/249)
- Markdown：[#250](https://github.com/wyz541/Kite/issues/250)
- Mindmap 与 DOCX/XLSX：[#251](https://github.com/wyz541/Kite/issues/251)
- 双平台验收：[#252](https://github.com/wyz541/Kite/issues/252)

本文件是 Workbench 的权威规范。`platforms.md` 只描述平台分层；具体交互、模型和会话语义以本文件为准。实现与本文冲突时，先改本文再改代码。

## 结论

Kite 不再为每个能力维护独立主窗口。主窗口是一个 Workbench Shell，固定提供三个顶层工作区模式：

```text
WorkbenchTab           顶层模式，数量固定：Files / Git / Documents
├── FilesWorkspace     现有分栏文件管理器，保留自身目录页签
├── GitWorkspace       Fork 式 Git 工作区，可弹出为独立窗口
└── DocumentsWorkspace 通用文档宿主，内部是文档页签
    └── DocumentTab[]
        └── EditorProvider（Markdown / Mindmap / DOCX / XLSX / External）
```

核心原则：

> 页签管理工作区和文档实例，Provider 管理格式能力。

- 新增文件格式只注册 `EditorProvider`，不新增顶层模式，不修改 `WorkbenchTab` 主模型。
- 新增工作区模式（本迭代没有）才修改 `WorkbenchTabKind`。
- 顶层模式页签与内部页签是两层，不混用视觉和快捷键。
- 一个窗口承载一个项目上下文；需要处理另一个无关项目时新开窗口。
- 未知格式必须降级到“外部程序打开”，不得打开失败或静默误判格式。

## 分层与边界

### Core（Rust，UI 无关）

Core 负责可跨平台复用的语义与状态：

- `WorkbenchTabKind`、`WorkbenchTab`、`DocumentTab`、`DocumentDescriptor`、`DocumentKind`。
- `EditorProviderId`、`EditorViewKind`、`EditorCapabilities`、`EditorRegistry` 与解析打分。
- Workbench 会话 v2 的序列化、校验、上限和 v1 迁移，统一通过 `session_get/save/restore`。
- 文档打开、保存、脏状态、外部修改、恢复和关闭，统一通过 `document_*` capability。
- `document_providers_list` 与 `document_resolve` 暴露统一 Provider 能力声明和路由结果。
- 通过 UniFFI / `KiteCapabilityClient` 暴露协议形状能力入口，不新增领域形状 window bridge。

Core 不包含：

- GPUI / SwiftUI 视图、窗口、焦点、滚动句柄。
- 编辑器文本缓冲区（Windows 由 `gpui-kit` 编辑器持有，macOS 由 `NSTextView` 持有）。
- 平台菜单、快捷键注册和视觉 token。
- Git 后端实现（继续复用既有 `GitService`、`git::log`、`diff`）。

### UI 外壳

| 层 | Windows（GPUI） | macOS（SwiftUI + AppKit） |
|---|---|---|
| Workbench Shell | `KiteWindow` 改造为 Shell | 新 `KiteWorkbenchShellView` |
| 顶层模式页签 | GPUI 分段控件 | SwiftUI 自定义页签 + Liquid Glass |
| Files 工作区 | 现有 `KiteApp` 作为嵌套视图 | 现有 `ContentView` 分栏视图 |
| Git 工作区 | 共享 `Entity<GitWorkspaceModel>` | 共享 `GitWorkspaceModel: ObservableObject` |
| Documents 工作区 | 新文档宿主 + Provider 视图 | 新文档宿主 + Provider 视图 |
| Web/系统能力 | Win32、Shell | AppKit、NSWorkspace、Quick Look |

两端共享 DTO 和状态机，不共享渲染器。UI 不得自行推断某个格式是否可编辑，必须读取 Provider 能力声明。

### 权威数据流

```text
用户操作
  → Workbench Shell（模式页签 / 文档页签 / 原生焦点）
  → document_providers_list / document_resolve（Provider 与 view_kind）
  → document_open/status/save/recover/close（文档生命周期）
  → Provider 原生缓冲区（GPUI / NSTextView / Mindmap 视图）
  → session_get/save/restore（只持久化恢复身份）
```

会话、打开、保存、dirty、冲突和恢复语义只在 Core capability 判定。UI 只渲染 CoreResult 并提交用户意图。

## 信息架构

### 顶层模式页签

- 固定三项，顺序固定：`Files`、`Git`、`Documents`。
- 表示工作区模式，不表示文件格式。
- P0 每个模式在一个窗口内只有一个实例，不可关闭、不可隐藏。
- 首次启动默认激活 `Files`；会话恢复时恢复上次激活模式。
- 切换模式不重建未激活工作区；滚动、选择、焦点和 Git scope 保持。
- 各工作区按需懒加载，首次进入后常驻，直到窗口关闭。

模式页签的视觉必须与文档页签可区分：

| | 模式页签 | 内部页签 |
|---|---|---|
| 位置 | 标题栏下第一行 | 工作区内容顶部 |
| 形态 | 分段控件 / 固定标签 | 可滚动页签条，可关闭 |
| 关闭 | 不可关闭 | 可关闭（Git 无内部页签） |
| 脏状态 | 不显示 | 文档页签显示 `●` |
| 数量 | 恒为 3 | 动态 |

### 内部页签

- `Files` 工作区保留现有目录页签（`KiteApp` 实例），快捷键与行为不回归。
- `Git` 工作区没有内部页签；一个窗口内每个仓库一个 Git 工作区实例。
- `Documents` 工作区使用文档页签，每个页签对应一个 `DocumentTab`。
- 文档页签始终可见（即使只有一个文档），因为脏状态和关闭入口依赖它。

### 一个窗口一个项目（P0）

`ProjectContext` 是窗口级身份：

```rust
pub struct ProjectContext {
    pub root: String,           // 项目根目录，窗口身份
    pub display_name: String,   // 通常为目录名
    pub repository: Option<String>, // 派生：当前 Git 仓库根，可变化
}
```

规则：

1. 窗口创建时确定 `root`：启动参数目录、`Open Project`、或会话恢复值。
2. `root` 决定 Documents 的相对路径基准、会话身份和默认恢复目录。
3. Files 工作区仍可浏览任意目录（兼容现有目录页签），但导航不会静默改写 `root`。
4. 在已有项目的窗口里打开另一个目录作为项目：新建窗口；若该目录已经是某个窗口的项目，先激活那个窗口。
5. Git 仓库从 Files 当前目录或显式入口发现。仓库可以位于 `root` 之外；它是上下文附属信息，不是窗口身份。
6. 同时处理多个无关项目时新开窗口，不在同一个窗口混合文档和仓库身份。

### 上下文可见性

任何时候用户都应能回答：当前项目、当前仓库、当前 scope、当前文档。

顶部上下文条（三种模式共用，字段按可用性显示）：

| 字段 | 内容 | 何时显示 |
|---|---|---|
| 项目 | 项目名 + 根路径（悬停/点击展开完整路径） | 始终 |
| 仓库 | 仓库目录名 | 处于 Git 仓库时 |
| 分支 | 分支名或分离 HEAD 短哈希，ahead/behind | 处于 Git 仓库时 |
| Scope chip | `仓库 / 目录名 / 文件名`，带清除按钮 | Git 有非仓库 scope 时 |
| 文档 | 相对项目根的路径 + 只读/外部修改徽标 | Documents 模式 |
| 脏状态 | `●` | 文档未保存时 |

窗口标题：

```text
Files:      Kite — <项目名> — <当前目录相对路径>
Git:        Kite — <项目名> — Git — <仓库名>/<分支>
Documents:  Kite — <项目名> — <文档名>●（有未保存修改时）
```

macOS 使用窗口标题，不额外使用 subtitle 取代标题。Windows 保持原生标题栏和系统菜单。

### `+` 菜单

模式页签右侧的统一新建入口：

- `新建文档`：默认 Markdown，进入 `Documents`。
- `打开文档…`：文件选择器，按扩展名解析 Provider。
- `打开文件夹…`：新建窗口并设为项目根。
- `打开仓库…`：选择仓库目录，新建窗口或激活已有窗口，进入 `Git`。

## Core 模型

### WorkbenchTab

```rust
pub enum WorkbenchTabKind { Files, Git, Documents }

pub struct WorkbenchTab {
    pub id: String,             // 稳定标识；P0 为 "files"/"git"/"documents"
    pub kind: WorkbenchTabKind,
    pub title: String,          // 本地化显示名
    pub closable: bool,         // P0 恒为 false
    pub documents: Vec<DocumentTab>,
    pub active_document_tab: Option<String>,
}
```

- 身份稳定：会话、快捷键和焦点恢复都按 `kind` 定位，不按数组下标。
- 图标不是 Core DTO 字段；两端按 `kind` 映射到各自图标系统，避免把资源路径写进会话。
- 项目上下文属于窗口/session，而不是复制到每个 `WorkbenchTab`；当前项目根、仓库和 Git scope 由宿主上下文条读取同一份状态。
- 不把文档、格式或文件类型写进 `WorkbenchTabKind`。

### DocumentTab 与 DocumentDescriptor

```rust
pub struct DocumentDescriptor {
    pub document_id: String,        // 页签身份，跨保存/另存为保持
    pub path: Option<String>,       // None = 未命名新文档
    pub display_name: String,
    pub kind: DocumentKind,         // 格式族，来自扩展名/MIME 提示
}

pub struct DocumentTab {
    pub document_id: String,        // 运行时 document_open 身份
    pub path: String,
    pub provider_id: String,
    pub view_state: Option<String>, // Provider 自定义的滚动/光标 JSON
}
```

规则：

- 同一窗口内，规范化绝对路径最多对应一个 `DocumentTab`。再次打开同一路径只激活已有页签。
- 会话只持久化 `path`、`provider_id` 和安全 `view_state`。`document_id`、revision、正文、dirty、baseline、change token 和 recovery 状态不跨进程持久化。
- 恢复顺序固定为 `session_restore → document_open → document_status`；路径和 Provider 提示只用于重新解析，不能代替 `document_open`。
- `dirty`、只读、外部修改、保存失败和恢复按钮由 `document_status.state` 派生。UI 可缓存最近一次展示快照，但不得自行计算或持久化第二套状态机。
- `view_state` 是不透明字符串，Core 不解释；用于恢复滚动、光标、折叠状态。
- `document_id` 由 `document_open` 返回；同一路径跨 Workbench Tab、弹窗和预览编辑入口共享该身份。

### DocumentKind

```rust
pub enum DocumentKind {
    Markdown,
    Mindmap,
    Docx,
    Xlsx,
    Text,
    Unknown,
}
```

- `DocumentKind` 只表示格式族，不表示能力。
- 能力由 `EditorCapabilities` 决定；同一个 `DocumentKind` 可以有不同的 Provider 实现。
- 未识别扩展名进入 `Unknown`，不猜测为 Markdown 或文本。

### EditorProviderId 与 EditorCapabilities

```rust
pub struct EditorProviderId(pub String); // 稳定字符串：markdown / xmind / docx / xlsx / external

pub enum EditorCapabilityLevel {
    Preview,       // 应用内只读渲染
    BasicEdit,     // 应用内编辑，保存可能规范化格式
    LosslessEdit,  // 应用内编辑，未识别内容必须原样保留
    ExternalOpen,  // 不接管内容，交给系统关联程序
}

pub struct EditorCapabilities {
    pub level: EditorCapabilityLevel,
    pub can_edit: bool,
    pub can_save_as: bool,
    pub can_export: bool,
    pub reload_on_external_change: bool, // 干净文档能否自动重载
    pub max_inline_bytes: Option<u64>,   // 超过后降级
}
```

- `level` 与布尔能力必须一致：`Preview`/`ExternalOpen` 时 `can_edit=false`。
- Provider 声明的能力是 UI 的唯一依据。UI 不得根据扩展名自行开启编辑按钮。
- 能力变化（例如版本升级后 Provider 缺失或降级）必须在文档页签上提示，不得静默改行为。

### EditorRegistry 解析

```rust
pub struct EditorProviderDescriptor {
    pub id: EditorProviderId,
    pub display_name: String,
    pub extensions: Vec<String>,      // 小写，带点
    pub mime_types: Vec<String>,
    pub capabilities: EditorCapabilities,
    pub priority: i32,                // 越大越优先
    pub document_kind: DocumentKind,
    pub view_kind: EditorViewKind,    // text / image / mindmap / external
}

pub struct EditorResolution {
    pub descriptor: DocumentDescriptor,
    pub provider_id: EditorProviderId,
    pub view_kind: EditorViewKind,
    pub capabilities: EditorCapabilities,
    pub matched: MatchReason,         // Extension / Mime / Probe / Fallback
}
```

`document_providers_list` 是能力声明事实源，返回同形状的 providers、能力布尔值和 capability schema；`document_resolve` 对单个路径返回同一 `provider_id/view_kind/capabilities`。平台 UI 不得维护额外格式表，也不得把 `view_kind` 反推成新的业务 Provider 枚举。

解析顺序与打分：

| 信号 | 分值 | 说明 |
|---|---:|---|
| 精确扩展名 | 100 | 大小写不敏感，取最长匹配 |
| MIME 提示 | 80 | 来自系统打开事件或文件选择器 |
| 内容探测 | 40 | 仅 Provider 声明 `probe` 且扩展名未命中时；最多读取 4 KiB |
| Provider `priority` | 附加 | 同分时高优先 |
| 能力等级 | 附加 | 同分时 `LosslessEdit > BasicEdit > Preview` |
| 注册顺序 | 兜底 | 以上仍相同则先注册者胜 |

规则：

1. 探测不得解析整个文件，不得阻塞 UI 线程；失败按未命中处理。
2. 未命中任何 Provider 时返回内置 `external` Provider（`ExternalOpen`），不是错误。
3. 显式用户覆盖（Open with）不在 P0；后续作为注册表之上的偏好层实现。
4. 会话恢复时按 `provider_id` 优先匹配；ID 不存在则按扩展名重新解析，并记录一次降级提示。

现状收敛：编辑器判定目前分散在 `src/plugins.rs`（Markdown 插件清单）、`src/preview_window.rs`（kind 选择）、`src/text_editor.rs`（`is_text_path` / `is_packaged_document_path` 等谓词）和 `src/app.rs`（预览入口）。#245 必须把这些收敛为一个 `EditorRegistry::resolve` 入口：`plugins.rs` 的内置插件清单作为 Markdown 扩展名与能力的输入，`text_editor` 的谓词作为兜底探测，不允许再出现第四份格式判断。出现在两个 Provider 之间的歧义（例如 `.md` 同时被文本和 Markdown 接受）以注册表优先级一次决定。

平台 Provider 视图必须与 Core 能力表对齐：

- Windows 视图注册在 `src/` 的编辑器注册表；缺失视图时降级到 `external`。
- macOS 视图注册在 `KiteEditorRegistry`；缺失视图时同样降级。
- 降级必须提示“无法在 Kite 内打开，已交给系统程序”，不得静默外部打开。

## Session 与 document capability 收口（#323）

| 状态 | 唯一事实源 | UI 责任 |
|---|---|---|
| Workbench 模式、活动文档、路径和 Provider ID | `session_get/save/restore` | 收集当前 Tab 意图、调用、展示修复/警告 |
| Provider 目录、`view_kind`、能力等级 | `document_providers_list` / `document_resolve` / `document_open` | 选择原生视图、禁用不可用动作、显示空/只读状态 |
| 正文缓冲区、光标、选择、Undo/Redo | 平台编辑控件 | GPUI EditorState / NSTextView / Mindmap 视图 |
| revision、dirty、外部修改、保存失败、恢复选项 | `document_status` | 页签 `●`、窗口标题、横幅、确认框 |
| 保存、另存为、覆盖外部修改 | `document_save` | 仅提交内容哈希、revision 和用户确认 |
| 重新载入、保留工作副本、重绑路径 | `document_recover` | 将用户选择映射到 `action` |
| 关闭文档会话 | `document_close` | 最后一个宿主释放时提交 `dirty_policy` |

禁止事项：

- 直接调用 `EditorRegistry::probe_path` 作为 Workbench 路由事实源。
- 在 UI 中保存 revision、baseline hash、change token 或 dirty 规则。
- 通过 `TextDocument` / Mindmap save API 绕过 `document_save`。
- 在恢复时把旧 `document_id` 当成跨进程有效身份。

当前代码状态：

- Core、CLI、MCP 已有统一 provider/session/document 契约与 `core_api_workbench` 固定 fixture。
- Windows/macOS Workbench host 已使用 `session_*`，Provider 路由已改为 `document_resolve` 的 `view_kind`，不再保留 UI 私有 Provider 路由表。
- Windows Preview/Document 与 macOS TextEditor/Workbench 文档宿主已接入 `document_*`。macOS Mindmap 先在 `mindmap_content` 中生成工作副本，再由 `document_save` 检查 revision、内容哈希与外部修改后写盘；状态、恢复和关闭也统一走 `document_*`。导入走 `mindmap_import_*`，并将输出交给 Workbench Documents；Windows 对应收口仍由 #251 跟踪。
- `src/tabs.rs` 的 6 个 `workbench` 直接依赖键、12 个调用已迁到 `windows_capability_ui` 的 DTO 边界，没有保留无说明例外。

## 格式能力矩阵

| Provider | 扩展名 | P0 等级 | 保存 | 另存为 | 外部修改 | 说明 |
|---|---|---|---|---|---|---|
| `markdown` | `.md` `.markdown` `.mdx` `.mk` | BasicEdit | 是 | 是 | 脏时提示，干净时自动重载 | 源码编辑 + 实时预览 |
| `xmind` | `.xmind` | LosslessEdit | 是（Provider 写穿后 `document_save` 对账） | 是 | 拒绝覆盖，提示重载 | 复用既有 XMind 容器与迁移能力 |
| `docx` | `.docx` | ExternalOpen（可升级 Preview） | 否 | 否 | 只读重载 | 只有能完整渲染的 Provider 才可声明 Preview |
| `xlsx` | `.xlsx` | ExternalOpen（可升级 Preview） | 否 | 否 | 只读重载 | 同上 |
| `external` | `*` | ExternalOpen | 否 | 否 | 不适用 | 所有未命中格式的兜底 |

能力等级的实际含义：

- `Preview`：应用内只读渲染，不写回文件；编辑相关命令禁用并说明原因。
- `BasicEdit`：应用内编辑；保存允许规范化文本（编码、行尾、格式化）。
- `LosslessEdit`：应用内编辑；任何 Provider 不认识的格式内容必须原样保留（Mindmap 的硬约束）。
- `ExternalOpen`：Kite 不持有内容缓冲；`Open` 交给系统，`Save` 不可用。

Markdown 限制：

- 编辑上限沿用 `text_editor::MAX_TEXT_FILE_BYTES`（8 MiB）；超过上限时提供 Preview 或 ExternalOpen，不静默截断。
- 保存复用 `text_editor::save_text_document` 的乐观并发契约：调用方传入 `expected_sha256`，Core 在写入前重新计算文件哈希，不一致时拒绝保存。Workbench 不得另写一套哈希或原子写逻辑。
- 保存保留 BOM 与检测到的行尾；写入使用临时文件 + 原子替换，失败保留原内容和 dirty 状态。
- 外部修改检测与保存使用内容哈希比对，不只看 mtime。
- Markdown 身份与扩展名以现有 `src/plugins.rs` 的 `kite.markdown` 内置插件清单为准（`md|markdown|mdx|mk`）；Workbench 只在其上增加保存、外部修改等文档能力，不维护第二份扩展名表。

两端的编辑视图已有可复用基础：

- Windows：`src/preview_window.rs` 已有 dirty、关闭保护和 `gpui-kit` 编辑器；Markdown 预览已有 `TextViewState::markdown` 与 150 ms 防抖路径。
- macOS：`TextEditorWindow` 已有 `NSTextView`、`isDirty`、三按钮关闭提示，以及 `WKWebView` + `renderLiveMarkdown` 的实时预览。Workbench 把该内容视图嵌入 `Documents`，不重写编辑器。


Mindmap 规则：

- 作为普通 Provider 接入 `Documents`，不再新增 Mindmap 顶层模式。
- Provider 内部自动保存可以保留；保存成功后必须报告 `dirty=false`。
- 外部修改保护沿用现有 Core 不变量：外部内容变化后拒绝覆盖，要求用户重载或另存为。
- 现有 XMind 8 只读解析和现代包迁移继续作为 Provider 内部行为，不暴露为顶层格式。
- 迁移现状：
  - macOS `KiteMindmapEditorView` 已持有本地文档 session；写穿保存后调用 `document_save` 对账，外部修改、恢复和关闭分别走 `document_status`、`document_recover`、`document_close`，页签 dirty/read-only/Save As 来自 Core capability。
  - Windows `MindmapWindow` 仍是写穿式编辑，结构修改直接调用 `edit_mindmap_document`；统一文档生命周期、外部修改和关闭保护仍需按 macOS 路径补齐。
  - 两端都保留“每次编辑已持久化”的 Provider 行为；额外的 `document_save` 对账用于保证 revision、baseline 和外部修改状态一致。

DOCX/XLSX 规则：

- P0 不承诺编辑，不承诺 round-trip 保真。
- 当且仅当 Provider 能在不修改文件的前提下渲染整个文档时，才能声明 `Preview`；否则必须是 `ExternalOpen`。
- 能力声明必须与实际按钮一致：只读时隐藏或禁用保存/另存为，并显示只读徽标。
- `text_editor::open_editable` 能打开 DOCX/PPTX/XLSX 包内的 `word/document.xml` 等原始条目，但这是“编辑包内 XML”，不是文档编辑。`docx`/`xlsx` Provider 不得把该能力暴露为可编辑文档，避免以局部 XML 写回损坏文件。

## 页签生命周期

### 模式页签

| 事件 | 行为 |
|---|---|
| 窗口创建 | 创建三个模式页签；按会话恢复激活项，否则激活 Files |
| 首次切换 | 懒加载对应工作区；加载失败显示空状态，不回退到错误目录 |
| 再次切换 | 复用已加载工作区，保留滚动、选择、焦点、Git scope |
| 关闭 | 不允许；窗口关闭时统一保存会话 |
| 恢复 | 按 `active_mode` 恢复；内容缺失时显示空状态 |

### 文档页签状态机

```text
Opened ──编辑──> Opened(dirty)
Opened ──外部修改且干净──> Opened（自动重载）
Opened(dirty) ──外部修改──> ExternalChanged
Opened(dirty) ──保存成功──> Opened
Opened(dirty) ──保存失败──> SaveFailed（保持 dirty）
Opened ──文件删除/移动──> Missing
Missing ──另存为──> Opened
Missing ──重新加载──> Missing（不存在）或 Opened
ReadOnly 是叠加状态，可与以上状态共存
```

### 打开

入口：

1. Files 双击文件或回车。
2. Files 右键 `在 Documents 中打开`。
3. `+` 菜单：新建文档 / 打开文档。
4. 系统 `Open with Kite` / 拖入文件。
5. 会话恢复。

规则：

- 已打开路径 → 激活已有页签，不创建副本。macOS 现有 `TextEditorWindowController` / `KiteMindmapWindowController` 已按路径去重；Windows `PreviewWindow` 没有去重，#250 必须在 Workbench 文档层统一为一路径一页签，而不是依赖窗口各自判断。
- 未识别格式 → `external` Provider：直接调用系统默认程序，不创建文档页签；或创建 ExternalOpen 页签并显示“已交给系统程序”，二选一由平台保持一致性：P0 统一“不创建页签”。
- Provider 视图加载失败 → 页签显示错误状态，提供“用系统程序打开”和“关闭”。
- 打开大文件超过 `max_inline_bytes` → 降级提示，不阻塞 UI。

### 编辑与 dirty

- dirty 由 Provider 计算：缓冲区与最近一次成功加载/保存的内容不一致。
- dirty 同步到：文档页签 `●`、窗口标题 `●`、状态栏。
- 切换页签不得丢失缓冲区；页面切换只改变可见性，不销毁 Provider 视图（或必须可从模型无损重建）。
- Undo/Redo、查找替换属于 Provider 能力；能力未声明时禁用命令。

### 保存

- Windows `Ctrl+S`，macOS `Command+S`。
- 保存前检查：路径存在、可写、外部内容未变化（与基线哈希一致）。
- 保存成功：更新基线哈希与 mtime，`dirty=false`，清除 `SaveFailed`。
- 保存失败：保留缓冲区与 `dirty`，显示可重试错误；不得回滚用户输入。
- 保存路径被移动或删除：进入 `Missing`，`保存` 等同于在确认后重建原路径（父目录存在时），否则转另存为。

### 另存为

- Windows `Ctrl+Shift+S`，macOS `Command+Shift+S`。
- 成功后才更新 `descriptor.path` 与会话；失败保持原路径。
- 目标路径已存在：先确认覆盖。
- 目标路径已在同一窗口打开：
  - 目标页签干净：保存后目标页签成为当前文档，源页签关闭，保证一路径一页签。
  - 目标页签脏：阻止另存为并提示先处理目标页签，避免静默覆盖未保存内容。

### 关闭

| 状态 | 行为 |
|---|---|
| 干净 | 立即关闭，激活相邻页签（原顺序：右侧优先，否则左侧） |
| dirty | 三选一：保存 / 不保存 / 取消 |
| 保存中 | 等待保存结果；失败则回到 dirty 提示 |
| 外部已修改 | 先处理外部修改（重载 / 保留 / 另存为），再进入 dirty 关闭流程 |
| Missing | 允许直接关闭；若 dirty，提示内容将丢失 |

关闭最后一个文档页签时停留在 `Documents` 空状态，不自动切换模式。关闭窗口时若存在 dirty 文档，统一列出并请求保存；取消则中止关闭。

### 外部修改

- 监听范围：已打开文档 + 可见 Files 分栏（复用现有目录监听）。
- 判定：文件系统事件防抖后，读取大小/mtime 并计算内容哈希，与基线比较。
- 干净文档：自动重载，尽量保留光标和滚动位置。
- 脏文档：横幅提示，三个动作：
  - `重新加载`：丢弃缓冲区，载入磁盘内容。
  - `保留我的更改`：继续编辑；保存前必须再次确认覆盖。
  - `另存为…`：保存到新路径。
- 删除/移动：进入 `Missing`；提供 `另存为…`、`定位…`（选择新路径后按另存为处理）、`关闭`。
- 只读：显示徽标，禁用编辑和保存，另存为可用。
- 网络盘或监听不可用的路径：允许手动 `重新加载`，行为与自动检测一致。

实现边界：现有 `file_watcher::DirectoryWatcher` 只接受目录路径（`set_paths` 过滤 `is_dir()`），并且当前每个 Files 页签各有一个 watcher。文档级监听有两条可选路径，需在 #245 固定其一：

1. 复用父目录 watcher，按目标文件名过滤事件（改动小，但一个目录内多文档共享）。
2. 新增文件级 watch API（语义清晰，但需处理文件替换、重命名导致句柄失效）。

无论哪种，外部修改的最终判定都必须重新读取文件并比较内容哈希，不能只信事件。

## Workbench 会话 v2

### 目标

- 保存项目、模式、内部页签、文档路径、Provider、Git scope 和弹出窗口布局。
- v1 会话无损迁移到 v2。
- 损坏或未知版本不覆盖原文件。

### 结构

```rust
pub struct WorkbenchSessionDto {
    pub schema_version: u32,          // 2
    pub active_window: u32,
    pub windows: Vec<WorkbenchWindowDto>,
}

pub struct WorkbenchWindowDto {
    pub project_root: String,
    pub active_mode: String,          // files / git / documents
    pub files: FilesWorkspaceDto,
    pub git: GitWorkspaceSetDto,
    pub documents: DocumentsWorkspaceDto,
}

pub struct FilesWorkspaceDto {
    pub active_tab: u32,
    pub tabs: Vec<SessionTabDto>,     // 复用 v1 的目录页签 DTO
}

pub struct DocumentsWorkspaceDto {
    pub active_tab: u32,
    pub tabs: Vec<DocumentTabDto>,
}

pub struct DocumentTabDto {
    pub document_id: String,
    pub path: String,
    pub provider_id: String,
    pub view_state: Option<String>,
}

pub struct GitWorkspaceSetDto {
    pub active_repository_root: Option<String>,
    pub workspaces: Vec<GitWorkspaceDto>,
}

pub struct GitWorkspaceDto {
    pub repository_root: String,
    pub scope_kind: String,           // repository / directory / file
    pub scope_path: Option<String>,   // 仓库相对路径
    pub selected_commit: Option<String>,
    pub filter: Option<String>,
    pub layout: GitWorkspaceLayoutDto,
    pub last_view: String,            // changes / diff / log / graph
    pub popped_out: bool,
    pub popout_frame: Option<WindowFrameDto>,
}

pub struct GitWorkspaceLayoutDto {
    pub width: u32,                   // 760..3840，沿用 v1 夹取
    pub height: u32,                  // 520..2160
    pub changes_ratio_bp: u16,        // 1400..4200
    pub details_ratio_bp: u16,        // 1600..4600，且 changes + details ≤ 7400
    pub console_ratio_bp: u16,        // 1200..4500
    pub console_expanded: bool,
}

pub struct WindowFrameDto {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}
```

- `last_view` 的规范值是 `changes` / `diff` / `log` / `graph`。v1 的 `details` 迁移为 `log`；v1 写入的 `diff` 必须保持为 `diff`（现有归一化会把它错误映射为 `log`，v2 迁移时修复）。
- 现有 Windows 与 macOS 都只读取 `width`/`height`，比例、控制台状态和 `last_view` 写入后从不生效。v2 恢复时必须全部读回，否则“恢复 Git 布局”是假功能。


JSON 使用 snake_case；UniFFI 在 Swift 侧生成 camelCase，字段含义一致。

P0 不保存未保存缓冲区内容，也不保存 Back/Forward 历史、预览展开状态等纯 UI 细节。

### 上限与校验

沿用并扩充 v1 限制：

| 项 | 上限 |
|---|---:|
| 会话文件大小 | 2 MiB |
| 窗口数 | 8 |
| 每个 Files 工作区目录页签 | 64 |
| 每个 Documents 工作区文档页签 | 64 |
| 每个窗口 Git 工作区 | 32 |
| 弹出窗口 | 每个仓库最多 1 个 |

校验规则：

- `project_root` 为空或不存在：窗口回落到最近存在的父目录；仍不存在则跳过该窗口。
- 文档路径不存在：保留页签身份但标记 `Missing`（P0 允许丢弃无内容页签，避免恢复僵尸页签；实现必须在 Core 测试中固定取舍）。
- 未知 `provider_id`：按扩展名重新解析；仍失败则 `external`。
- `active_tab` 越界：夹取到有效范围；空工作区为 0。
- 重复路径：同一窗口内按规范化绝对路径去重，保留第一个。
- 未知字段：忽略，不报错；未知 `schema_version` 见下。

### v1 → v2 迁移

v1 结构：`SessionStateDto { schema_version: 1, active_tab, tabs, git_client_windows }`。

迁移步骤（`session::load_workbench_session` 内部完成）：

1. 读取 `session.json`，只解析 `schema_version` 做分派。v1 读取继续沿用现有的 `.json` → `.json.bak` 回退。
2. v1：
   - 新建一个窗口，`project_root` 取活动目录页签的目录；无效则取第一个有效页签；仍无效则取默认目录。
   - 所有有效目录页签写入 `files.tabs`，保留顺序；`active_tab` 按过滤后的索引重映射。
   - `git_client_windows` 逐项转为 `git.workspaces`，保留布局比例和 `last_view`；`popped_out=false`，不自动弹出窗口。
   - `last_view` 归一化：`details` → `log`；`diff` 保持 `diff`（修复现有写入 `"diff"` 被错误折叠为 `"log"` 的缺陷）；未知值 → `changes`。
   - `documents` 为空。
3. macOS 额外步骤：读取 `UserDefaults` 的 `KiteMindmapOpenDocuments.v1`，把仍存在的 `.xmind` 路径并入 `documents.tabs`（`provider_id=xmind`），保留活动文档。首次成功写入 v2 后停止写该遗留键，但不要立即删除，保留一个发布周期。
4. 校验并写入 `schema_version=2`。
5. 只有保存成功后才视为迁移完成；保存失败保留 v1 文件，下次重试。
6. 迁移不删除原始字段，不做有损重写：无法映射的项丢弃前必须记录到诊断日志。

现有 v1 字段的已知死数据（迁移时不要继续传递）：

- `SessionTabDto.view_mode` 与 `show_path_bar` 在 macOS 始终写入常量、从不读回。v2 恢复必须从 DTO 取值或明确移除，不能继续硬编码。
- macOS 的 `KiteModel.saveSession` 目前手工镜像 `schemaVersion=1` 并透传 `gitClientWindows`；迁移到 v2 后由 Core DTO 驱动，禁止在 Swift 侧复制版本常量。

行为差异说明：v1 的目录页签在外层；v2 的目录页签位于 `Files` 工作区内部。用户可见行为保持“重启后目录页签与活动页签恢复”。

### 版本与失败策略

- `schema_version > 2`：不加载、不覆盖、本次运行不写会话（避免降级破坏）。
- JSON 损坏：不覆盖原文件；以默认工作区启动，并在设置/诊断中提示会话损坏。
- 单窗口校验失败：跳过该窗口，其他窗口照常恢复。
- 保存使用原子写；失败不影响当前运行状态。

### FFI

新增：

```text
KiteCore.load_workbench_session() -> WorkbenchSessionDto?
KiteCore.save_workbench_session(state: WorkbenchSessionDto) -> Result<(), KiteError>
KiteCore.resolve_editor(path: String, mime_hint: String?, probe: Data?) -> EditorResolution
```

- 现有 `load_session` / `save_session` 保留一个发布周期作为兼容入口，内部走 v2；之后标记废弃。
- `load_git_client_window_state` / `save_git_client_window_state` 由 `GitWorkspaceDto` 取代；过渡期保留。
- DTO 中不出现 GPUI、SwiftUI、AppKit 类型。
- 解析结果只含 ID、能力和原因，不返回视图对象。

## Git 工作区

### 一个仓库一个实例

- 键：`canonical repository root`。
- 每个 Workbench 内维护 `Map<RepositoryRoot, GitWorkspaceModel>`。
- 嵌入页签和独立窗口是同一模型的两个宿主，不复制状态。
- 同一仓库再次打开只激活现有实例；主窗口 `Git` 模式显示该实例。
- 不同窗口各自持有 Workbench；同一仓库在两个窗口出现时，单实例启动流程应激活已有项目窗口，而不是创建第二个 Workbench。

### 共享状态

`GitWorkspaceModel` 持有：

- 仓库状态快照（分支、upstream、ahead/behind、进行中的操作）。
- 活动 scope：`Repository` / `Directory(path)` / `File(path)`。
- 选中提交、Diff 端点、筛选条件、当前视图（Graph / Log / Diff）。
- 布局：左侧导航、提交图、底部面板和 Diff 比例，控制台展开状态。
- 后台任务与控制台快照（读取共享 `GitService`）。

规则：

- 所有状态变更通过模型；嵌入视图和弹出视图只发送动作和渲染快照。
- 弹出窗口关闭后状态保留在模型中，嵌入页签继续显示同一 scope 和选中提交。
- 切换 `Files` / `Git` / `Documents` 不重建模型，选中提交、Diff 和 scope 保持。
- 从 Files 当前目录/文件打开 Git：直接把 scope 设为 `Directory` / `File`；scope chip 可清除并回到仓库级。
- 非仓库目录：模型进入 `Unavailable`，显示空状态和 `打开仓库` / `初始化仓库` 入口，不运行历史查询。
- 每个仓库只创建一个仓库监听器（`watch_repository`）和一个图表分页会话。

### 弹出窗口

- 入口：Git 工作区顶部 `在独立窗口打开`；窗口关闭时回到嵌入页签。
- 弹出窗口复用同一模型，不注册第二份仓库监听、不复制 Diff 缓存。
- 会话记录 `popped_out` 与窗口 frame；恢复时先创建模型，再按标记创建宿主。
- 弹出窗口使用平台原生窗口：Windows 独立 GPUI 窗口，macOS `NSWindowController`。
- 不允许同时存在两个弹出宿主指向同一仓库。

### 现状与改造点

Windows：

- 当前状态全部保存在 `GitClientWindow` 实体里（变更列表、选中项、diff、筛选、控制台、分栏比例），没有可共享的模型。
- `OPEN_WINDOWS: HashMap<String, AnyWindowHandle>` 以仓库路径为键登记窗口句柄；再次打开只激活窗口，但无法把状态交给嵌入视图。
- 拆分步骤：抽出 `GitWorkspaceModel`；`OPEN_WINDOWS` 改为按仓库登记模型与可选宿主；关闭持久化从窗口移到 Workbench Shell；保留 `key_context("GitClient")`，否则 `Ctrl+Shift+R/F/P/K` 等绑定失效。
- 快捷键归属：嵌入与弹出同时存在时，按键交给当前焦点宿主；不得两边同时响应。

macOS：

- `KiteGitClientWindowController` 按规范化仓库根去重；状态在 `KiteGitClientWindowView` 的 `@State` 中，视图是 `private`。
- 窗口打开时只读回宽高；`changesRatioBp`/`detailsRatioBp`/`consoleRatioBp`/`consoleExpanded`/`lastView` 在关闭时硬编码写入，从未生效。
- 拆分步骤：把状态移入 `GitWorkspaceModel: ObservableObject`；把视图改为 `internal` 以便 Workbench 托管；`.sheet`、快捷键面板和 `.task(id:)` 留在内容视图，不依赖窗口生命周期。
- 一个 Swift 模块由 `swiftc` 直接编译，没有模块边界；共享模型必须声明为 `internal`，不能留在其他文件的 `private` 作用域。

## 双平台外壳

### macOS 视觉基准

macOS 是实现与视觉基准：

- 模式页签位于标题栏下第一行，使用 Liquid Glass（macOS 26+）或标准材质（13–15）。
- 上下文条紧随其后，单行、可截断、悬停显示完整路径。
- 文档页签条位于内容区顶部，与模式页签在材质和间距上分层。
- 状态栏显示保存状态、编码/行尾、Git 分支等模式相关字段。
- 保持原生菜单、Quick Look、Services、NSWorkspace、窗口标签和 `Command` 快捷键。
- 空状态使用同一套文案层级：标题、一句说明、主操作按钮。

现有 `ContentView` 是 Files 工作区：`KiteModel.tabs`（`BrowserTab`）和 `tabBarHeader` 的目录页签条原样保留，成为 Files 的内部页签。Workbench 在它之上增加模式行和上下文条，不重写分栏浏览器。

视觉实现约束：

- 保留 `KiteTheme.trafficLightInset`（72 pt）与 `windowChromeHeight`（52 pt）；模式行不得压到交通灯区域。
- 继续使用 `KiteGlassLevel` / `kiteGlass` / `KiteGlassBackdrop`，模式页签与上下文条复用现有材质层级，不新增第三套表面。
- 窗口保持隐藏标题栏、透明 titlebar、`fullSizeContentView`；Workbench 不引入 `NSDocument` 或新的窗口框架。


### Windows 结构对齐

- 保留原生标题栏、系统菜单、最小化/最大化行为和 `Ctrl` 快捷键。
- 不复制 macOS 材质；使用 Kite 主题 token。
- 信息层级必须一致：模式页签行、上下文条、内部页签条、内容、状态栏。
- 空状态、错误文案语义、只读/外部修改提示与 macOS 一致，仅本地化措辞可不同。
- 不引入第三种渲染器；Windows 继续使用 GPUI，macOS 继续使用 SwiftUI/AppKit。

### 快捷键

| 动作 | Windows | macOS |
|---|---|---|
| 切换模式 | `Ctrl+1/2/3` | `Command+1/2/3` |
| 下一个内部页签 | `Ctrl+Tab` | `Control+Tab` |
| 上一个内部页签 | `Ctrl+Shift+Tab` | `Control+Shift+Tab` |
| 新建 Files 目录页签 | `Ctrl+T` | `Command+T` |
| 新建文档 | `Ctrl+N` | `Command+N` |
| 打开文档 | `Ctrl+O` | `Command+O` |
| 保存 | `Ctrl+S` | `Command+S` |
| 另存为 | `Ctrl+Shift+S` | `Command+Shift+S` |
| 关闭内部页签 | `Ctrl+W` | `Command+W` |
| 关闭窗口 | `Alt+F4` | `Command+Shift+W` |

- Files 工作区内部保留现有目录页签快捷键语义；Workbench 不劫持未激活工作区的按键。
- macOS `Command+W` 在 Documents 中关闭文档页签；无文档页签时按系统行为关闭窗口。
- 可访问性：模式页签暴露 tablist/tab 角色；文档页签的辅助标签包含标题、脏状态和只读状态。

## 实现落点

以下是目标模块划分，文件名可微调，分层不可变。

### Core

```text
src/workbench/mod.rs         WorkbenchTab / DocumentTab / ProjectContext
src/workbench/registry.rs    EditorProviderDescriptor / EditorRegistry / 解析打分
src/workbench/session.rs     WorkbenchSessionDto / v1 迁移 / 校验
src/workbench/documents.rs   文档状态机与去重规则
src/session.rs               v1 结构与兼容入口
src/ffi.rs                   新 DTO 与会话/解析导出
```

### Windows

```text
src/tabs.rs                  Workbench Shell；模式页签 + 内部页签宿主
src/app.rs                   KiteApp 收敛为 Files 工作区
src/git_client_window.rs     拆分 GitWorkspaceModel 与弹出宿主
src/mindmap_window.rs        Provider 视图接入 Documents
新增 documents_workspace.rs  文档页签、关闭确认、外部修改横幅
新增 editor_views.rs         EditorProviderId → GPUI 视图注册
新增 markdown_view.rs        Markdown 编辑 + 预览
```

### macOS

```text
KiteWorkbenchShell.swift     模式页签、上下文条、模式切换
KiteDocumentsWorkspace.swift 文档页签、状态机 UI、外部修改横幅
KiteEditorRegistry.swift     EditorProviderId → SwiftUI 视图注册
KiteMarkdownDocument.swift   Markdown Provider（复用 TextEditorWindow 内容视图）
KiteGitClientWindow.swift    拆分 GitWorkspaceModel 与弹出宿主
KiteMindmapWindow.swift      Provider 视图接入 Documents
```

macOS 注意：

- 现有可复用视图多为 `private`（`KiteGitClientWindowView`、`KiteMindmapEditorView`、`MindmapEditorModel`、`TextEditorWindowView`）。Workbench 托管要求把它们提升为 `internal`，或移动到独立文件，不能靠 `NSHostingController` 重新包一层窗口。
- `TextEditorWindow.swift` 已包含 `NSTextView`、行号、查找、`isDirty` 和 Markdown 分栏预览；Markdown Provider 应嵌入该内容视图，删除其独立窗口注册，不再维护第二套保存逻辑。
- `KiteMindmapWindow.swift` 目前同时使用 `NSWindow` 原生页签和窗口内自绘页签条；接入 Documents 后只保留 Workbench 文档页签，原生 tab group 与 `KiteMindmapOpenDocuments.v1` 退场。

### 迁移顺序

1. #245 Core 模型、注册表和会话 v2（可独立测试，无 UI）。
2. #246 交互规范冻结本文对应章节。
3. #247 / #248 双平台 Shell，先接 Files，再接 Documents 空状态。
4. #249 Git 嵌入与弹出共享模型。
5. #250 Markdown Provider 打通文档生命周期。
6. #251 Mindmap 迁移，DOCX/XLSX 能力降级。
7. #252 双平台验收矩阵。

## 验收与测试

Core 测试（#245、#252）：

- 注册表：扩展名、MIME、探测、同分优先、未知格式兜底。
- 能力降级：视图缺失、Provider 缺失、文件超限。
- 会话 v1 迁移：路径有效/失效、活动页签重映射、Git 窗口转换。
- 会话 v2：越界夹取、重复路径去重、未知版本不覆盖、损坏 JSON。
- 文档状态机：脏保存失败、外部修改、缺失路径、另存为冲突。
- Git：同仓库单实例、弹出与嵌入共享状态、scope 清除。

Windows UI 测试：

- 模式切换不重建工作区；滚动、选择、焦点保持。
- 文档打开、切换、脏关闭、另存为、外部修改横幅。
- 旧会话迁移后可正常打开。

macOS：

- 同语义的 SwiftUI 生命周期测试。
- 模式页签与文档页签视觉分层、可访问性标签。
- 弹出 Git 窗口与嵌入页签共享状态。

双平台验收以 #252 的功能矩阵为准；进入发布说明前必须列出已知限制（DOCX/XLSX 能力、崩溃恢复边界）。

## 非目标

- 不重做 Git 后端；继续复用 `GitService`、`git::log` 和 `diff`。
- 不承诺 DOCX/XLSX 首版完整保真编辑或 round-trip。
- 不把每种文件格式变成新的顶层 `WorkbenchTab` 变体。
- 不引入第三套 UI 渲染器；Windows GPUI 与 macOS SwiftUI 各自实现。
- 不把 GPUI/SwiftUI/AppKit 类型放进共享 Rust Core。
- P0 不支持同一窗口混合多个项目上下文。
- P0 不支持跨窗口同步同一文档的 dirty 状态或多窗口同时编辑同一文档。
- P0 不保存未保存缓冲区内容；崩溃恢复依赖 Provider 自身（Mindmap 自动保存除外）。
- P0 不做文档弹出窗口；规则先固定为“若实现，必须共享同一 `DocumentTab` 模型”。
- 不做协同编辑、CRDT、实时多光标。

## 未决问题

实现开始前需要确认的设计点，按影响排序：

1. **DOCX/XLSX Preview 可行性**：是否在 #251 引入只读渲染器；若没有，矩阵保持 `ExternalOpen`，并在发布说明中明确。
2. **恢复时缺失文档页签**：是保留 `Missing` 页签还是直接丢弃。本文允许 P0 丢弃无内容页签以减少僵尸状态，但不得丢弃 dirty 恢复数据（P0 本就不保存缓冲区）。
3. **Mindmap 自动保存与 dirty 语义**：Provider 每次结构修改自动保存时，页签是否短暂显示 `●`。建议显示到保存完成，以避免用户误以为已持久化。
4. **跨窗口同仓库**：Windows 目前没有单实例转发通道（仅读取 `argv[1]`），macOS 有 `KiteOpenRequestRouter`。P0 若不新增 Windows 转发，“同一仓库只开一个 Workbench”只能靠用户行为保证；需要在 #247 明确是否实现命名互斥/窗口激活，或接受跨窗口重复实例。`GitWorkspaceModel` 的去重只在单个 Workbench 内成立。
5. **Files 目录页签越出项目根**：P0 允许浏览，但 scope 与项目身份分离；需要在 UI 上避免用户误以为项目根已改变。
6. **未知版本会话的写入策略**：本文选择“本次运行不写会话”，需要产品确认是否接受退出时不保存新布局。
7. **Markdown 编辑上限**：8 MiB 是建议值，需与 `text_editor` 现有校验和性能基线对齐。
8. **文档弹出窗口**：P0 不做，但 #246 要求先定义共享规则；本文已给出模型级规则，交互细节待后续 Issue。
