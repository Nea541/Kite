# Kite macOS Interaction V2 生产集成

- 状态：Implemented；自动化门禁通过，等待真机 VoiceOver / IME 人工验收
- Feature：[#355](https://github.com/wyz541/Kite/issues/355)
- Integration gate：[#363](https://github.com/wyz541/Kite/issues/363)
- Accepted interaction source：[#354](https://github.com/wyz541/Kite/discussions/354)
- Runtime target：`apps/macos/`

## 版本边界

| Version | Role | Runtime source |
| --- | --- | --- |
| Interaction V1 | 冻结交互历史，仅用于回顾与差异审查 | `prototypes/macos-three-column-ui/v1/` |
| Interaction V2 | 已验收的交互规范与可交互原型 | `prototypes/macos-three-column-ui/v2/` |
| Production V2 | macOS 生产接线与组件验证 | `apps/macos/Sources/` |

V1/V2 原型不参与生产构建。生产实现的权威来源是 `apps/macos/Sources`，交互行为以 V2 原型和 `macos-ui-refactor-rfc.md` 为准。

## 主窗口映射

| V2 Region | Production component |
| --- | --- |
| Navigation Sidebar | `KiteSidebar`，占满窗口左侧整列 |
| Extension Workspace | `KiteExtensionWorkspaceView` / `KiteExtensionWorkspaceModel` |
| File Session Tabs | `KiteModel.tabs` + `KiteMainWorkbenchV2Coordinator` |
| Recent-directory Curtain | `KiteRecentDirectoryCurtain` / `KiteFileSessionTabStore` |
| File Workspace | `KiteColumnBrowser` |
| Inspector | `KitePreviewPane` / `KiteAgentPane` |
| Path Bar | `ContentView.pathBar`，固定位于工具栏与内容画布之间 |
| Status Bar | `ContentView.statusBar`，位于文件工作区底部 |

V2 主窗口的行为约束：

- 标签页栏位于工具栏上方，工具栏与路径栏严格分行。
- 新建标签页先打开居中挂帘；没有选中结果时不创建标签页。
- 挂帘搜索空白时优先当前目录；输入后异步检索已挂载卷并在列表中过滤。
- 文件结果创建其父目录标签页并选中文件；目录结果创建目录标签页。
- Extension Workspace 位于 Navigation Sidebar 与 File Workspace 之间，可独立收起。
- 当前选择可加入暂存区；复制/移动使用当前标签页目录作为目标。
- Inspector 可整体收起，关闭后文件画布获得完整宽度。
- 每个文件标签保留独立的目录前进/后退历史。
- `Command+1…9`、`Command+Tab`、`Command+Shift+Tab` 由文件会话标签页处理；Control+Tab 保留可靠兼容别名。

## 独立窗口映射

| Tool | Navigation | Tool workspace |
| --- | --- | --- |
| Document | `EditorNavigatorShell`（`KiteDocumentNavigatorWindowController`） | `TextEditorWindowView` 四模式 Markdown 工作区 |
| Git | `EditorNavigatorShell`（Git Client / Log 共用） | Changes / Log 工作区与底部提交 + Diff Dock |
| Mindmap | `EditorNavigatorShell`（`KiteMindmapWindowController`） | Canvas + 右侧 Outline / Inspector |
| Agent | `EditorNavigatorShell` | 目录 Session Rail + Chat |
| Directory Properties | `EditorNavigatorShell` | Nested Treemap + Selection Inspector |

Document 布局已在 [`Document Layout Lab`](../../prototypes/macos-three-column-ui/document-layout-lab/) 验证并回写生产实现：窗口标题栏承载完整文件路径，导航区使用 File Tree Toolbar，检查器支持与主窗口共享 `KiteAgentPanelModel` 的 Agent 标签，并在文件切换时保留面板状态和同步上下文。

统一窗口路由由 `EditorWindowRouteCoordinator` 和 `KiteInteractionV2Integration` 提供。重复打开同一 canonical path 会聚焦已有窗口；Document/Mindmap 以文件路径区分实例，Git/Agent/Directory Properties 以工作目录区分实例。Document 在共享 Navigator 中选择文件时在现有窗口内切换；Agent 在不同目录之间使用独立窗口与独立会话状态。

主窗口已移除 Files / Git / Documents 顶层模式切换，只保留 V2 文件工作台。Git、Document、Mindmap、Agent 与 Directory Properties 均从主窗口操作入口打开为独立窗口。

## 验证门禁

`apps/macos/verify.sh` 包含以下 V2 smoke：

- `run-editor-navigator-smoke.sh`
- `run-file-session-tabs-smoke.sh`
- `run-extension-workspace-smoke.sh`
- `run-kite-document-presentation-smoke.sh`
- `run-kite-document-state-smoke.sh`
- `run-kite-inspector-metadata-smoke.sh`
- `run-kite-tab-context-menu-smoke.sh`
- `run-agent-workspace-smoke.sh`
- `run-directory-properties-smoke.sh`
- `run-context-menu-plan-smoke.sh`
- `run-workbench-shell-smoke.sh`
- `run-interaction-v2-demo-smoke.sh`

`run-interaction-v2-demo-smoke.sh` 使用系统 Chrome/CDP，自动验证 V1 hash manifest、root→V2 query/hash、三视口主窗口与五个独立窗口、布局标注、键盘、dirty-state、live Markdown、Reduce Motion、Reduce Transparency、Chrome AX tree 和 Agent IME composition guard。

生产集成还要求完整 `apps/macos/build.sh` 构建通过。构建环境缺少 Rust 工具链时应视为验证未完成，而不是以 Swift typecheck 代替发布构建。

## 仍需人工验收

- IME 输入与光标保持：Document 实时 Markdown 画布、Agent composer、Curtain 搜索框。
- VoiceOver 顺序、选中状态、折叠/展开状态与快捷键提示。
- macOS 26 Liquid Glass 与浅/深色原生外观；Demo 的 Reduce Motion / Reduce Transparency CSS 计算值已由 `run-interaction-v2-demo-smoke.sh` 自动验证。
- `Command+Tab` 与系统应用切换冲突时的真机路由结果；Control+Tab 保留为可靠兼容路径。
- 全盘搜索的大目录性能与取消行为。
- 原生 SwiftUI 窗口矩阵截图归档与 VoiceOver 朗读顺序。
