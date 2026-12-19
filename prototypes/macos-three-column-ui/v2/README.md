# Kite Interaction V2 · HTML Demo 边界模型

这是 Interaction V2 的信息架构与交互骨架 Demo，不是视觉稿，也不是生产实现。

完整职责边界与治理规则见 [`../BOUNDARY_CONTRACT.md`](../BOUNDARY_CONTRACT.md)。当前只读契约版本：`boundary-v4`，结构对齐当前 `apps/macos/Sources` 生产实现。

## 运行

```bash
cd prototypes/macos-three-column-ui
python3 -m http.server 8777 --bind 127.0.0.1
```

打开：

- 主 Demo：<http://127.0.0.1:8777/v2/>
- 交接契约：<http://127.0.0.1:8777/v2/?contract=1>
- Slot 标注：<http://127.0.0.1:8777/v2/?annotate=1>
- Inspector Agent：<http://127.0.0.1:8777/v2/?inspectorTab=agent>

## 已对齐的当前生产结构

### 主窗口

- `ContentView`：Sidebar + File Workspace 两列根结构；
- `KiteSidebar`：位置 / 收藏 / 磁盘 / 设置，不再包含工作区或独立窗口入口；
- `KiteTabBarHeader`：文件会话标签页与新建标签页入口；
- `KiteRecentDirectoryCurtain`：新建标签页时在文件工作区上方展开；
- `KiteExtensionWorkspaceView`：位于标签栏下方、主内容左侧的可收起暂存列；
- `ContentView.toolbar`：导航岛、Open 菜单、检查器开关、Extension 开关、更多菜单、当前目录搜索；
- 独立 Path Bar：位于工具栏下方、Column Browser 上方；
- `KiteColumnBrowser`：始终为分栏浏览，活动列支持详细信息、排序/筛选/分组/列显示规则；
- `KiteRightPaneHeader / KiteRightPaneTabs`：Inspector 只有 **预览 / Agent** 两种模式，没有独立 Details 页；
- `KitePreviewPane / KiteMultiSelectionPreviewPane / KitePreviewEmptyPane`：预览按空选择 / 单选 / 多选切换；
- `KiteAgentPane + KiteAgentChatSurface`：含目录作用域条、Transcript、空会话/消息/运行活动/权限请求/错误横幅、发送队列、上下文 Chips、Prompt 编辑器，以及模型、推理、访问权限、快速/计划、搜索、发送/停止控件；
- `ContentView.statusBar`：主状态、项目数、选择数、容量、更新/Git 进度、Git/SVN 徽标。

### 编辑器与独立窗口

- **Documents**：`KiteWorkbenchShell` / `KiteDocumentsWorkspace`，可在 Files / Git / Documents 模式间切换；Documents 内同时承载 Markdown 文档与 XMind 标签；
- **XMind / Mindmap**：独立 `KiteMindmapStandaloneWindowView`，包含文件树导航、文档标签、工具栏、画布、大纲/格式/语义检查器；`?window=xmindWindow` 与 `?window=mindmapWindow` 均可打开；
- **Preview / 编辑器**：`KitePreviewWindowView`，支持图片、文本/代码、Markdown 多标签与预览/编辑工具条；
- **Mindmap 转换**：`KiteMindmapImportWindow`，检查源文件、转换选项、主题预览、警告并生成 `.xmind`；
- **Git**：`EditorNavigatorShell` + `Changes & Diff / Git Log` 分段；Changes 包含变更列表、Diff、提交 Dock、控制台；Git Log 包含筛选工具条、Refs 侧栏、Graph、Commit 详情；
- **Document**：`EditorNavigatorShell` + 文档标签、路径头、工具条、源码/实时/分栏/预览、检查器/Agent 切换、状态栏；
- **Agent**：`EditorNavigatorShell` + 工作区、会话、Chat 三栏；
- **Mindmap**：文件树导航 + 文档标签、工具条、路径、画布、大纲/格式/语义检查器、状态栏；
- **Directory Properties**：导航 + 布局切换、资源图例、Treemap/类型列、缩放控件、选择检查器、Worth a Look、动作区、状态栏。

## 交接能力

顶栏“交接契约”或 `?contract=1` 会打开 Demo-only 契约弹窗，展示：

1. **Slot Manifest**：slot 名称、所属区域、可折叠/可隐藏、最小/最大尺寸约束、需覆盖边界态；
2. **Component Mapping**：`data-component` → 当前 macOS 生产组件 → 核心职责（不含 CSS）；
3. **State Matrix**：各槽位需覆盖的 Initial / Loading / Empty / Error / NoPermission / PartialData；
4. **Entry / Exit Gates**：Demo 评审准入、Demo 交接准出、Coding 验收准入；
5. **最小评审走查链路**；
6. **防劣化与治理**：生命周期、命名隔离、变更同步。

所有槽位与交接对象会汇总到只读对象 `window.KiteDemoContract`，包含：

- `slotManifest`
- `componentMapping`
- `stateMatrix`
- `ownership`
- `gates`
- `reviewWalkthrough`
- `governance`

## 契约约定

| 标记 | 含义 |
| --- | --- |
| `data-slot` | 稳定语义槽位，不作为视觉选择器。 |
| `data-component` | 期望挂载的正式组件名称。 |
| `data-mount="replace"` | 生产组件替换整个占位节点。 |
| `data-mount="layout"` | Demo 负责的结构容器，正式 Coding 在内部挂载组件。 |
| `data-mount="demo-only"` | 仅用于 Review / Demo，不进入产品。 |
| `data-region` | 槽位所属布局区域。 |
| `data-collapsible` / `data-hideable` | 槽位是否允许折叠 / 隐藏。 |
| `data-size-min` / `data-size-max` | 粗粒度骨架尺寸约束，不是 Design Token。 |
| `data-required-states` | 正式 Coding 需要覆盖的边界态。 |
| `id` | 稳定脚本、文档与挂载引用。 |
| HTML `SLOT` / `STATE MATRIX` 注释 | 可读交接契约；不实现真实边界态 UI。 |

## 粗粒度状态

可直接组合查询参数：

- `?annotate=1`
- `?contract=1`
- `?sidebar=expanded|collapsed`
- `?extension=expanded|collapsed`
- `?inspector=open|closed`
- `?inspectorTab=preview|agent`
- `?selection=empty|single|multi`
- `?columnDetails=expanded|collapsed`（默认 `collapsed`，与当前 `columnDetailsVisible` 默认值一致）
- `?curtain=open|closed`
- `?tab=design-system|kite`
- `?window=documentsWindow|xmindWindow|documentWindow|previewWindow|mindmapImportWindow|gitWindow|agentWindow|propertyWindow`

窗口内还提供对应的粗状态切换：Document 模式与 Inspector、Git Changes/Log、Property 布局、Mindmap 大纲/格式/语义检查器。

状态只切换结构占位，不模拟真实文件、Agent、Git、Document、Mindmap 或属性数据。

## 禁止复制的内容

本 Demo 的灰阶、边框、线框排版仅用于诊断结构。正式 Coding 不应继承：

- 圆角、阴影、色板、品牌视觉；
- 字号与行高微调；
- 图标库与动效参数；
- 组件内部私有样式；
- 生产业务逻辑或接口模拟。
