<p align="center">
  <img src="assets/kite-icon-master.png" width="132" alt="Kite icon">
</p>

<h1 align="center">Kite</h1>

<p align="center">
  <strong>为 Windows 与 macOS 打造的原生分栏文件管理器</strong>
</p>

<p align="center">
  在一处查看目录层级、文件内容、预览和操作，减少窗口切换与路径迷路。
</p>

<p align="center">
  <a href="https://github.com/wyz541/kite/releases/latest"><img src="https://img.shields.io/github/v/release/wyz541/kite?style=flat-square&label=release" alt="Latest release"></a>
  <a href="https://github.com/wyz541/kite/actions/workflows/ci.yml"><img src="https://img.shields.io/github/actions/workflow/status/wyz541/kite/ci.yml?branch=main&style=flat-square&label=CI" alt="CI status"></a>
  <img src="https://img.shields.io/badge/Windows-x64-0078D4?style=flat-square&logo=windows11&logoColor=white" alt="Windows x64">
  <img src="https://img.shields.io/badge/macOS-arm64-000000?style=flat-square&logo=apple&logoColor=white" alt="macOS arm64">
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-MIT-2F81F7?style=flat-square" alt="MIT License"></a>
</p>

<p align="center">
  <a href="https://github.com/wyz541/kite/releases/latest"><strong>下载最新版本</strong></a>
  ·
  <a href="docs/architecture/platforms.md">平台说明</a>
  ·
  <a href="docs/design/manifesto.md">设计原则</a>
</p>

---

## Kite 是什么

Kite 是一款本地优先的原生文件管理器。
它以分栏导航为核心，把目录层级、文件列表、内容预览、属性信息和常用操作放在同一个工作区。

Kite 适合需要频繁移动文件的开发者、设计人员和经常整理大量文件的桌面用户。
它不要求用户记住完整路径，也不要求用户通过多个窗口维持上下文。

> 看见路径，理解位置，然后直接行动。

## 产品预览

下图来自 macOS 实机运行。
示例使用只读合成目录。
截图展示完整 Kite 窗口和侧边栏。
侧边栏只显示合成收藏。

<p align="center">
  <a href="docs/images/kite-product-preview-sidebar.png">
    <img src="docs/images/kite-product-preview-sidebar.png" alt="Kite macOS 完整窗口：侧边栏、四栏文件浏览和图片预览" width="100%">
  </a>
</p>

公开截图遵守[截图隐私规则](docs/SCREENSHOT_POLICY.md)。

## 下载

请从 [GitHub Releases](https://github.com/wyz541/kite/releases/latest) 下载最新版本。

| 平台 | 发布包 | 系统要求 |
| --- | --- | --- |
| Windows x64 | `Kite-vX.Y.Z-windows-x64.zip` 或 `Kite.exe` | Windows 10 / 11 |
| macOS Apple Silicon | `Kite-vX.Y.Z-macOS-arm64.zip` | macOS 13 或更新版本 |

macOS 26 及更新版本使用 Liquid Glass 导航外壳。
macOS 13 到 15 自动使用标准材质。

## 为什么选择 Kite

### 分栏让你保留上下文

选中文件夹后，下一级目录出现在右侧。
上级目录继续可见，当前路径和选择关系保持清晰。
窗口变窄时，栏目进入横向滚动区域，不丢失已加载的层级。

### 每个平台都保留熟悉的操作方式

Windows 和 macOS 都提供符合系统习惯的窗口、菜单和快捷操作。
文件复制、粘贴、预览和打开方式直接使用系统能力。
常用操作逻辑一致，切换平台时也能快速上手。

### 文件和操作放在一起

Kite 支持复制、剪切、粘贴、重命名、新建、回收站和“拷贝到…”操作。
分栏视图支持批量选择。批量操作覆盖复制、剪切和删除。
Windows 可与 Explorer 共享文件剪贴板。
macOS 可与 Finder 共享文件剪贴板。

### 工作中需要的上下文直接可见

在文件列表旁查看属性、图片、纯文本、Markdown 和代码预览。
在 Git 或 SVN 工作区查看状态徽标并执行常用操作。
详细模式显示日期、类型和大小。

## 功能

### 导航

- 多栏文件夹导航，栏数由窗口宽度决定。
- 页签、返回、前进、上一级和可编辑面包屑。
- 侧边栏快速访问、收藏、设备和磁盘入口。
- 会话恢复，包括页签、路径和视图模式。
- Windows 和 macOS 提供结构一致的设置窗口。
- 设置中提供 Agent 配置页，支持添加、编辑、复制、删除、默认 Agent 和连接测试。
- Agent 密钥只保存到 Windows 凭据管理器或 macOS 钥匙串，普通配置仅保存 `keychain://` 引用。
- 分栏监听目录变化，自动刷新新增、删除和重命名项目。
- macOS 和 Windows 支持分栏排序方向切换。
- 详细信息模式下，点击名称、日期、类型或大小表头排序，再次点击切换方向。
- 支持文件类型筛选、分组和显示规则重置。
- macOS 和 Windows 支持分栏递归搜索。
- 两端通过独立全局搜索窗口搜索文件名或文件内容。
- 分栏视图支持直接输入字符搜索最后操作的分栏。
- 名称和内容模式支持当前文件夹、收藏文件夹和本地磁盘。
- macOS 使用系统根卷名称作为范围名称，并搜索 `/`；Windows 提供“网络卷”范围。
- 多磁盘范围只在按 Enter 或点击搜索后执行，避免输入时重复扫描。
- 无可用根目录的范围会禁用；Windows 网络范围支持当前 UNC 路径和网络收藏。
- 名称结果按匹配精度和开发路径排序，同名结果可折叠。
- 内容结果显示行号和上下文，并高亮匹配文字。
- Windows 使用 `Ctrl+Shift+F` 打开全局搜索窗口。
- macOS 使用 `Command+Shift+F` 打开全局搜索窗口。
- 内容结果包含文件信息、匹配行号和匹配片段。
- 两端提供详细信息列开关和列宽预设。

### 文件管理

- 新建文件、新建文件夹、重命名和移到回收站。
- 复制、剪切和粘贴文件或文件夹。
- 在分栏视图中批量复制、剪切和删除项目。
- Windows 使用 Ctrl 点击切换选择，Shift 点击选择范围。
- macOS 使用 Command 点击切换选择，Shift 点击选择范围。
- 将文件或文件夹拷贝到指定目录。
- 右键菜单支持 ZIP 和 TAR.GZ 压缩、解压。
- 与系统文件剪贴板互通。
- 复制冲突自动生成唯一名称，不静默覆盖。
- 拒绝将文件夹复制到自身内部。
- Windows 提供系统原生右键菜单和第三方扩展入口。
- Windows 支持 WPD/MTP 设备内的复制、新建、重命名和删除。
- macOS 支持已挂载便携卷的文件系统操作。

### 预览与编辑

- 图片、文本、TXT、Markdown 和代码预览。
- 主窗口统一使用 Files / Git / Documents 三种 Workbench 模式；Documents 以文档页签承载 Markdown、文本、图片和 Mindmap。
- Windows 提供独立预览窗口和内置文本编辑器。
- macOS 提供系统快速预览、原生预览卡和内置文本编辑器。
- Markdown（`.md`、`.markdown`、`.mdx`、`.mk`）在独立编辑窗口中支持边编辑、边预览。
- `macOS` 提供独立 XMind Mindmap 编辑器窗口，直接读取和原子保存现代 `.xmind` 文件。
- Mindmap 支持图结构、连线样式、markers、TODO、日期和字体格式编辑。
- Mindmap 可将 Markdown、DOCX、TXT、HTML、OPML 转换为新的 `.xmind`，正文可按句号、分号拆分并保留原段落备注。
- 预览信息支持选择和复制。
- 文本编辑器支持未保存状态保护和外部修改冲突检测。

### 截图、OCR 与轻量录屏

- Windows 支持系统级冻结帧截图遮罩，可选择区域、窗口或显示器，并在独立编辑器中完成裁剪、图形、文字、马赛克、模糊和撤销/重做。
- 截图、标注、本地 OCR、长截图、GIF、剪贴板/保存/分享与独立 Preview/Edit 均进入同一 Core API；CLI、MCP 和双端 UI 使用同一 capability id。
- Windows headless 截图、本地 OCR、负坐标虚拟桌面和长驻 MCP 进程内的实时 GIF 已在本轮验收；Windows 桌面交互和全局 DPI 矩阵仍需发布前手测。
- OCR 使用 Windows.Media.Ocr 或 macOS Vision 本地能力，不上传图片，也不提供翻译。
- macOS ScreenCaptureKit、菜单栏、Carbon 快捷键和截图编辑器源码已合入，但尚未完成 Xcode、TCC 和 macOS 实机验收。

### 开发者工作流

- 显示 Git 和 SVN 文件状态。
- 管理 Git 本地/远程分支、标签、上游、比较和 worktree。
- 工作区有未提交更改时，Git 检出会要求取消或先 stash 再恢复。
- 在应用内查看提交历史、提交图、引用、提交详情、变更文件和文件历史。
- Git Graph / Git Log 支持仓库、目录和文件 scope；目录 scope 递归包含子目录，并保留 merge 拓扑。
- Fork 式 Git Workspace 按仓库复用单一窗口，底部提供提交、变更和文件树三个详情 tab。
- Git Workspace 与独立 Diff 窗口复用同一差异组件，支持统一/并排 Diff 与 scope 跳转。
- 文件夹显示子项目中优先级最高的状态。
- 右键菜单支持 Git 和 SVN 常用操作。
- Git 提交流程支持 amend、Signed-off-by、GPG/SSH 签名、跳过 hooks、指定作者、提交模板和提交后推送。
- 支持远程管理、Fetch、三种 Pull 策略、推送预览和推送被拒绝后的恢复。
- 支持可取消的浅克隆、完整克隆和当前目录 Git 初始化。
- Git 提交历史不再依赖 TortoiseGit；Windows 仍可调用 TortoiseGit、TortoiseSVN 和系统扩展。
- 独立 Git 客户端窗口采用变更 / 差异两段布局，并提供可折叠 Git 控制台。
- Windows 使用 `Ctrl+Shift+G`、macOS 使用 `Command+Shift+G` 打开 Git 客户端。
- 窗口记住大小和控制台展开状态；F1 显示当前窗口的完整快捷键表。
- 变更支持文件、hunk 与行级暂存、取消暂存和丢弃，并显示冲突及 CRLF 警告。
- rebase、merge、cherry-pick 和 revert 状态横幅提供继续、跳过或中止；bisect 提供结束并重置。
- Windows 搜索和文件读取在后台执行，界面不会等待磁盘响应。

### Agent 集成

- 设置中的“Agent”页面可添加预设、选择默认 Agent、测试连接和删除配置。
- 内置 Claude Code 与 Codex 的 ACP 预设；预设只填写接入元数据，不覆盖 Agent 原生认证或配置。
- 右键菜单提供“使用 Agent”子菜单，可携带当前文件、目录或多选上下文打开 Agent 窗口。
- Agent 窗口显示模型、工作目录、固定上下文、权限摘要和连接状态。
- 支持 ACP / JSON-RPC over stdio、流式回答、停止、重试、复制结果和长输出保护。
- Agent 返回的结构化文件修改先进入只读 diff 审核；应用前重新校验文件哈希，外部修改后必须重新确认。
- 可选恢复 Agent、工作目录、上下文、对话草稿和独立窗口大小；路径失效时给出可恢复提示，不阻塞 Kite 启动。
- Agent 诊断区显示配置路径、日志位置、连接测试结果和脱敏后的最近错误。
- P0 默认只读；Agent 请求写入、命令执行或其他高风险操作时由用户显式确认。
- 提供 UI 无关的 Core API；Windows Agent 面板、`kite-cli` 与 `kite-mcp` 都通过同一接口调用 Agent 业务能力。

### Core API 与多端接入

- `kite-cli agent run` 可在终端完成真实 ACP Agent 的启动、提示、流式事件和关闭。
- `kite-cli batch` 以 JSONL 保持长期 Agent session，适合脚本和回归测试。
- `kite-cli archive list|create|extract|status|cancel` 可通过同一 Core API 完成 ZIP/TAR.GZ 的只读检查、创建、解压、进度查询和取消。
- `kite-cli files copy|move|delete|rename|status|cancel` 通过同一 Core API 完成文件操作、冲突策略、进度查询、协作式取消和逐项恢复结果；Windows/macOS 普通文件路径已迁移，设备/Shell 命名空间保留为系统原生例外。
- `kite-cli search status|rebuild|names|content|events|cancel` 与 `kite-mcp` 共用同一注册表，提供确定性名称/内容搜索、索引重建、过滤、截断、事件和协作式取消；Windows/macOS UI 已迁移。
- `kite-cli call settings_get|settings_update|settings_reset|session_get|session_save|session_restore|navigation_resolve|window_state_get|window_state_update` 通过同一 Core API 完成设置迁移、会话恢复、路径修复和窗口几何能力；Windows/macOS UI 已迁移。
- `preview_inspect` 与 `document_open|document_save|document_status|document_recover|document_close` 通过同一 Core API 提供有界预览、revision、dirty、外部修改、原子保存和恢复；`kite-cli preview inspect` / `kite-cli document save` 与 MCP 共用注册表，双平台现有内容宿主已迁移。
- `kite-cli git|svn ...` 与 `kite-cli call git_*|svn_*|vcs_operation_*` 共用同一 Core API，提供仓库状态、diff/history、Git index/提交/同步、SVN 写操作、进度事件、确认、幂等和取消；已支持路径已进入双平台 UI，高级 Git 操作仍是 release blocker。
- `kite-mcp` 通过 stdio MCP 暴露 Tools、Resources 和 Prompts，并支持只读模式与高危操作确认。
- 详细架构和命令见 [Core API 与多端外壳](docs/architecture/core-api.md)。

### 原生平台集成

- Windows：Explorer 文件剪贴板、回收站、系统右键菜单和默认文件夹打开方式。
- macOS：Finder 文件剪贴板、系统快速预览、分享菜单、默认应用关联和文件查看器配置。
- 浅色与深色主题。
- 收藏配置跨启动保留。
- 更新包使用 SHA-256 校验；更新失败时恢复旧版本。

## 平台支持

| 能力 | Windows | macOS |
| --- | --- | --- |
| 界面体验 | 符合 Windows 习惯 | 符合 macOS 习惯 |
| 分栏导航 | 已支持 | 已支持 |
| 页签与会话恢复 | 已支持 | 已支持 |
| Workbench Files/Git/Documents 三模式 | 已支持（自动化和交叉编译通过，Windows 真机交互待 #252） | 已支持（P0 功能与真机验收通过） |
| 详细信息列 | 已支持 | 已支持 |
| 分栏排序方向 | 已支持 | 已支持 |
| 分栏排序字段、筛选和分组 | 已支持 | 已支持 |
| 分栏递归搜索 | 已支持 | 已支持 |
| 分栏键盘搜索 | 已支持 | 已支持 |
| 分栏目录变化自动刷新 | 已支持 | 已支持 |
| 独立全局搜索窗口 | 已支持 | 已支持 |
| 全局文件内容搜索 | 已支持 | 已支持 |
| 分栏批量选择 | 已支持 | 已支持 |
| 批量复制、剪切和删除 | 已支持 | 已支持 |
| ZIP、TAR.GZ 压缩与解压 | 已支持 | 已支持 |
| 自定义详细信息列 | 已支持 | 已支持 |
| 列宽预设与布局恢复 | 已支持 | 已支持 |
| 文件预览 | 内置预览 | 系统快速预览 |
| 独立图片/文本/代码/Markdown Preview/Edit | Core 与 Windows 源码已接入；桌面交互待手测 | 源码已合入，待 Xcode 与实机验证 |
| 系统截图与截图编辑 | Headless 捕获/负坐标/窗口截图通过；遮罩与编辑器待桌面手测 | 源码已合入，待 Xcode/TCC/实机验证 |
| 长截图 | Core、CLI fixture、取消与恢复测试通过；实机滚动待手测 | 源码已合入，待 macOS runtime |
| GIF 录屏 | Core 与长驻 MCP 实时 WGC 录制通过；UI 控制待手测 | 源码已合入，待 ScreenCaptureKit runtime |
| 本地 OCR | Windows 本地引擎已实测；桌面交互待手测 | 源码已合入，待 Vision runtime |
| 预览 Git 状态 | 已支持 | 已支持 |
| Agent 栏/窗口上下文准备 | 已支持 | 已支持 |
| Git 分支与标签 | 已支持 | 已支持 |
| 提交历史与提交图 | 已支持 | 已支持 |
| 目录/文件级 Git Graph / Log scope | 已支持 | 已支持 |
| Git Workspace 三 tab 与内嵌 Diff | 已支持 | 已支持 |
| Git 客户端 | 已支持 | 已支持 |
| Git 提交 | 已支持 | 已支持 |
| Git 客户端变更与行级暂存 | 已支持 | 已支持 |
| Git Stash、Reset、Revert 与 Cherry-pick | 已支持 | 已支持 |
| Git 远程、Fetch/Pull/Push、克隆与初始化 | 已支持 | 已支持 |
| Diff 查看器 | 已支持 | 已支持 |
| Agent 会话核心 | 已支持 | 已支持 |
| Agent 设置与预设 | 已支持 | 已支持 |
| Agent 右键入口 | 已支持 | 已支持 |
| Agent 对话与任务控制 | 已支持 | 已支持 |
| Agent 会话恢复 | 已支持 | 已支持 |
| Agent 诊断与脱敏日志 | 已支持 | 已支持 |
| Agent diff 审核与文件写入 | 已支持 | 已支持 |
| Agent 权限确认 | 已支持 | 已支持 |
| Agent 配置管理 | 已支持 | 已支持 |
| Agent 连接测试与钥匙串凭据 | 已支持 | 已支持 |
| 文本编辑器 | 内置编辑器 | 内置编辑器（Workbench） |
| 文件剪贴板 | Explorer | Finder |
| 设备浏览与写入 | USB、WPD、MTP | USB、磁盘卷 |
| 默认文件夹打开方式 | 已支持 | 受 macOS 版本限制 |

### 能力契约迁移矩阵

| 能力 | Capability IDs | CLI | MCP | Windows UI | macOS UI | 状态 |
| --- | --- | --- | --- | --- | --- | --- |
| Agent session/profile | `agent_profiles_list`, `agent_connection_test`, `agent_session_*` | 已覆盖 | 已覆盖 | 已迁移（adapter） | 部分迁移 | release-blocking |
| Files read/list | `files_list`, `files_stat`, `files_read_text` | 已覆盖 | 已覆盖 | 已迁移（Shell 例外除外） | 部分迁移 | release-blocking |
| Files write | `files_copy`, `files_move`, `files_delete`, `files_rename`, `files_operation_*` | 已覆盖 | 已覆盖 | 已迁移 | 已迁移 | 已迁移 |
| Search | `search_status`, `search_rebuild`, `search_names`, `search_content`, `search_events`, `search_cancel` | 已覆盖 | 已覆盖 | 已迁移 | 已迁移 | 已迁移 |
| Settings/session/navigation | `settings_*`, `session_*`, `navigation_resolve`, `window_state_*` | 已覆盖 | 已覆盖 | 已迁移 | 已迁移 | 已迁移 |
| Archive | `archive_list`, `archive_create`, `archive_extract`, `archive_status`, `archive_cancel` | 已覆盖 | 已覆盖 | 已迁移 | 已迁移 | 已迁移 |
| Preview/Document | `preview_inspect`, `document_providers_list`, `document_resolve`, `document_*` | 已覆盖 | 已覆盖 | 已迁移 | 已迁移 | 已迁移 |
| Workbench/EditorProvider | `session_*`, `document_providers_list`, `document_resolve`, `document_*` | 已覆盖 | 已覆盖 | 已迁移 | 已迁移 | 已迁移 |
| Updater | `updater_check`, `updater_download`, `updater_verify`, `updater_install`, `updater_status`, `updater_cancel` | 已覆盖 | 已覆盖 | 已迁移 | 已迁移 | 已迁移 |
| Git/SVN supported operations | `git_status`, `git_diff`, `git_history`, `git_stage`, `git_unstage`, `git_commit`, `git_fetch`, `git_pull`, `git_push`, `git_clean`, `svn_*`, `vcs_operation_*` | 已覆盖 | 已覆盖 | 已迁移 | 已迁移 | 已迁移 |
| Git advanced operations | `git_*`（branch/tag/worktree、commit details/tree、stash/rebase、reset/revert/cherry-pick、structured diff 等） | 已覆盖 | 已覆盖 | `git_*` + adapter | 直接 FFI | release-blocking |
| Agent settings/diagnostics | `agent_profiles_list`, `agent_connection_test`, `agent_diagnostics` | 已覆盖 | 已覆盖 | 已迁移（adapter） | 直接 FFI | release-blocking |
| Agent review writes | `document_*` (save-as only); multi-file apply 未覆盖 | 部分覆盖 | 部分覆盖 | parse/save-as adapter；原子 apply 仍高风险 | 直接 FFI | release-blocking |
| Mindmap provider lifecycle | `document_*`, `mindmap_content`, `mindmap_import_*` | Core registry | Core registry | Core API | 直接 FFI | release-blocking |
| Context-menu VCS/tool catalog | `tool_*`, `vcs_menu_*` | 已覆盖 | 已覆盖 | capability + native menu 例外 | 直接 FFI | release-blocking |
| Devices/Shell namespace | - | 不适用 | 不适用 | 系统原生 | 系统原生 | system-native例外 |
| UI layout/focus/motion | - | 不适用 | 不适用 | UI-only | UI-only | ui-only |

macOS 默认文件查看器的行为随系统版本变化。
详细边界见 [默认文件管理器架构](docs/architecture/default-file-manager.md)。

## 当前限制

Kite 仍处于 `0.6.x` 活跃开发阶段。

- v0.6.99 的 capability release gate 仍被高级 Git、Agent session/settings/review、Mindmap provider 和 context-menu/tool catalog 业务债阻断；详见 [v0.6.99 release notes](docs/RELEASE_NOTES_v0.6.99.md)。
- UI boundary 当前为 160 个 fingerprint / 191 次调用，其中 106 个 fingerprint / 116 次调用是 release-blocking business debt；Windows business-debt 为 0，剩余债务均在 macOS。

- Windows 提供 x64 构建，macOS 提供 Apple Silicon 构建。
- Workbench 的 Windows 路径已通过自动化、交叉编译和 CI 构建；Windows 真机交互/截图与最终双平台发布签收仍按 #252 记录。macOS 已完成 P0 功能、文档生命周期、共享 Git 状态和真机验收。
- Windows 截图的 headless 捕获、负坐标区域和长驻 MCP GIF 已验证；遮罩鼠标/键盘/焦点、托盘、全局热键、100/150/200% 混合 DPI、受保护窗口和长截图自动滚动仍需桌面手测。
- macOS ScreenCaptureKit、Vision OCR、NSSharingServicePicker、Carbon 热键、Accessibility 长截图和独立 Preview/Edit 尚无本轮 Xcode/TCC/实机证据。
- Workbench 中 DOCX/XLSX 与未知格式按 ExternalOpen 交给系统程序；Markdown/文本与 XMind 使用 1.25 秒外部变更轮询，保存时再校验内容哈希。
- 分栏视图支持批量选择。列表视图仍只保留一个当前行。
- 文件名搜索最多显示 1000 个结果。
- 内容搜索最多显示 50 个文件。
- 内容搜索首次使用会在后台建立本地索引。
- 内容搜索只索引 UTF-8 和 ASCII 文本。
- 内容搜索不解析 PDF、Word、Excel 或压缩包。
- 内容搜索默认跳过隐藏项、构建目录、依赖目录和超过 8 MiB 的文件。
- WPD/MTP 删除操作不会进入回收站。
- Windows 禁止重命名或删除 WPD/MTP 设备根目录。
- WPD/MTP 写入速度取决于设备和系统连接。
- WPD/MTP 项目复制使用 Kite 内部剪贴板。
- Windows WPD/MTP 设备内递归搜索尚未支持。
- macOS 便携设备必须挂载为可写卷。
- 复制操作不支持符号链接。
- 自定义布局提供列显示开关和三个列宽预设。拖动列顺序仍未实现。
- Kite 不内置模型运行时，也不自动下载 Agent；用户需先安装并完成 Agent 原生认证。
- Agent 命令继承的权限由外部进程和操作系统决定。Kite 不宣称能沙箱化任意 CLI 进程。
- Agent 默认只读；Kite 会在权限请求阶段拒绝写入、命令和网络授权，且不会自动应用文件修改或执行 Agent 建议的 shell 命令。
- `ConfirmWrites` 只开放 Profile 已声明的对应能力；`AgentManaged` 会明确说明 Kite 未强制限制，能力声明不构成沙箱。
- Agent 会话保存在本机，恢复前会检查路径；缺失路径不会阻止 Kite 启动。
- Kite 只会应用用户在 diff 审核中明确确认的文件修改；不会自动提交 Git 或执行 Agent 建议的命令。
- 本期不做多 Agent 并行对比、云同步或团队共享 Agent 配置。

## 后续方向

- 增加列表视图批量选择。
- 增加便携设备操作进度窗口。
- 增加拖动列顺序和自由列宽。
- 增加跨平台文件操作回归测试。
- 完成 Workbench 双平台最终发布签收与 Windows 实机复核。
- 继续完善 Windows 与 macOS 的功能矩阵。

## 安装与更新

打开 `Kite > 检查更新…`，或在“Kite 设置”的“更新”页中执行同一操作。
自动更新开启时，客户端会在启动后及每小时计划检查，并按“跟随当前 / 稳定版 / 预览版”通道自动下载；关闭后只响应手动检查。
“设置 > 更新”支持配置更新专用下载路线：`https://` 镜像前缀或 `host:port` HTTP 代理；路线失败会自动回退 GitHub 直连，并在界面显示回退原因。
Windows 在按流量计费网络上暂停自动下载并保留手动下载；自动下载失败会按 1 分钟、10 分钟、1 小时渐进重试，最多 4 次。
检查结果显示在原有“更新”页中，不再额外弹出更新窗口。
“更新”页显示版本信息、下载路线状态、功能摘要、发布说明、下载按钮和下载进度，并隐藏验证、构建和安装等内部发布内容。
Windows 更新助手会结束现有 Kite 进程。
下载完成后，Kite 校验 SHA-256，再替换当前版本。
更新失败时，安装器恢复旧版本。

Windows 更新诊断日志位于 `%LOCALAPPDATA%\Kite\updates\update.log`。
macOS 更新诊断日志位于 `~/Library/Application Support/Kite/updates/update.log`。

## 从源码构建

### Windows

需要稳定版 Rust、Visual Studio 2022 C++ 生成工具和 Windows SDK。

```powershell
cargo run --features windows-ui
```

打开指定目录：

```powershell
cargo run --features windows-ui -- "C:\Work\Project"
```

生成发布包：

```powershell
.\build.ps1
```

输出：

- `dist\Kite.exe`
- `dist\Kite-v<version>-windows-x64.zip`
- `dist\SHA256SUMS.txt`

在 macOS 上做 GPUI 界面本地预览（不依赖 Windows 虚拟机）：

```bash
cargo run --locked --features gpui-preview --bin kite-explorer
```

该预览复用 Windows GPUI 前端与 Core API，仅将 Windows Shell、系统原生菜单、截图和 Explorer 注册等宿主集成替换为兼容提示；正式 macOS 应用仍使用 SwiftUI/AppKit。

### macOS

需要稳定版 Rust、Xcode 26 或更新版本和 Xcode Command Line Tools。

```bash
bash apps/macos/build.sh
```

输出：`apps/macos/build/Kite.app`

### 验证

```powershell
python .github/scripts/check-ui-boundary.py
cargo fmt --all -- --check
cargo test --locked --lib
cargo test --locked --test core_api_contract
cargo test --locked --test core_api_files
cargo test --locked --test core_api_search
cargo test --locked --test core_api_vcs
cargo test --locked --test core_api_updater
cargo test --locked --test core_api_cli --test core_api_mcp --test core_api_agent
cargo test --locked --features windows-ui
cargo clippy --locked --all-targets --features windows-ui -- -D warnings
```

## 架构

```text
Rust domain modules
  files · search · VCS · session · settings · archive · Agent
                              │
                              ▼
                          Core API
          capability registry · schemas · errors
          ┌───────────────┼────────────────┬──────────────┐
          ▼               ▼                ▼              ▼
    Windows GPUI    macOS SwiftUI/AppKit   kite-cli      kite-mcp
```

- Rust Core 负责文件读取、搜索、排序、会话、收藏、归档、更新和 VCS 等领域规则。
- Core API 是能力的唯一分发层，统一 Schema、执行上下文、结果、错误和恢复语义。
- Windows 前端负责 GPUI 界面、Windows Shell、原生菜单、系统剪贴板和 Explorer 集成。
- macOS 前端负责 SwiftUI 界面、AppKit 窗口、系统剪贴板、Quick Look 和 Finder 集成。
- `kite-cli` 是每项业务能力的强制无 UI 验收面；`kite-mcp` 从同一注册表提供自动化适配。
- 两端不共享 UI 渲染器，只共享经过类型化的 Core API 能力。
- P4 静态门禁冻结 UI 直接领域依赖，只允许在能力迁移后收缩基线。

更多设计说明见 [能力契约](docs/architecture/capability-contract.md)、[UI 能力边界审计](docs/architecture/ui-capability-boundary-audit.md)、[平台边界](docs/architecture/platforms.md) 和 [项目宪法](docs/design/manifesto.md)。

## 文档

- [项目宪法与设计原则](docs/design/manifesto.md)
- [平台边界](docs/architecture/platforms.md)
- [Workbench 架构](docs/architecture/workbench.md)
- [Workbench 双平台验收](docs/architecture/workbench-acceptance.md)
- [右键菜单架构](docs/architecture/context-menu.md)
- [Agent 集成架构](docs/architecture/agent-integration.md)
- [Core API 与多端外壳](docs/architecture/core-api.md)
- [能力契约与 CLI 验收](docs/architecture/capability-contract.md)
- [文件操作能力契约](docs/architecture/file-operations-capability.md)
- [Git/SVN 能力契约](docs/architecture/git-svn-capability.md)
- [UI 能力边界审计](docs/architecture/ui-capability-boundary-audit.md)
- [Agent 表面架构](docs/architecture/agent-surface.md)
- [归档能力契约](docs/architecture/archive-capability.md)
- [默认文件管理器](docs/architecture/default-file-manager.md)
- [文件操作任务矩阵](docs/architecture/file-operations.md)
- [更新器架构](docs/architecture/updater.md)
- [更新器能力契约](docs/architecture/updater-capability.md)
- [收藏架构](docs/architecture/favorites.md)
- [macOS 分栏显示规则](docs/architecture/macos-column-rules.md)
- [macOS 分栏搜索](docs/architecture/macos-column-search.md)
- [搜索能力契约](docs/architecture/search-capability.md)
- [设置、会话与导航能力契约](docs/architecture/settings-session-capability.md)
- [预览与文档编辑能力契约](docs/architecture/preview-document-capability.md)
- [全局文件内容搜索](docs/architecture/content-search.md)
- [分栏自动刷新](docs/architecture/auto-refresh.md)
- [图标系统](docs/design/icon-system.md)
- [搜索实现调研](docs/RUST_SEARCH_ENGINE_RESEARCH.md)
- [文本编辑器调研](docs/TEXT_EDITOR_RESEARCH.md)
- [Mindmap XMind Core](docs/architecture/mindmap-xmind.md)
- [Mindmap 快捷键映射](docs/architecture/mindmap-shortcuts.md)
- [Mindmap XMind 格式兼容性审计](docs/architecture/mindmap-xmind-format-audit.md)
- [Mindmap markers 与 TODO](docs/architecture/mindmap-markers-todo.md)
- [Mindmap 日期与主题样式](docs/architecture/mindmap-topic-style-date.md)
- [Mindmap macOS 格式 UI](docs/architecture/mindmap-macos-format-ui.md)
- [Mindmap 文档转换语料](docs/architecture/mindmap-import-corpus.md)
- [发布对齐检查](docs/architecture/release-parity.md)
- [性能基线与比较方法](docs/performance/README.md)
- [Capture / Preview Core Contract](docs/architecture/capture-core.md)
- [Capture / Preview 双平台验收](docs/architecture/capture-acceptance.md)
- [macOS Capture Slice](docs/architecture/macos-capture.md)
- [长截图架构](docs/architecture/long-capture.md)
- [截图隐私规则](docs/SCREENSHOT_POLICY.md)

## 参与贡献

欢迎提交 Issue 和 Pull Request。

提交 PR 前：

1. 说明改动属于业务能力、UI-only 呈现，还是外部系统集成。
2. 业务能力先说明 Core API 契约、`kite-cli` 无 UI 验收和 UI 映射。
3. 说明改动影响 Windows、macOS，还是两端，并补上平台对齐说明。
4. 运行格式检查、UI 能力边界检查、测试和 Clippy。
5. UI 改动附带清晰的验证结果；UI 截图不能替代能力契约测试。
6. UI-only 例外需说明为何不拥有业务规则和独立验收方式。

[提交 Issue](https://github.com/wyz541/kite/issues) · [查看 Pull Requests](https://github.com/wyz541/kite/pulls)

## 许可证

Kite 使用 MIT License。
见 [LICENSE](LICENSE)。
