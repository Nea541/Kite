# Kite Interaction V2 · HTML Demo 边界模型

这是当前 macOS 生产实现的信息架构与交互骨架 Demo，不是视觉稿，也不是生产实现。

完整职责边界、交接契约与治理规则见 [`BOUNDARY_CONTRACT.md`](./BOUNDARY_CONTRACT.md)。V2 契约版本为 `boundary-v4`，结构对齐当前 `apps/macos/Sources`。

## 版本

| 版本 | 状态 | 入口 |
| --- | --- | --- |
| Interaction V1 | 冻结历史存档 / Review Build 15 | [`v1/`](./v1/) |
| Interaction V2 | 当前边界模型 / macOS 最新实现对齐 | [`v2/`](./v2/) |
| Document Layout Lab | 独立 Documents 窗口布局实验 | [`document-layout-lab/`](./document-layout-lab/) |
| Production V2 | macOS 生产实现，视觉与状态验收基准 | `apps/macos/` |

根入口 `index.html` 会保留查询参数与 hash 并跳转到 V2。版本来源见 [`VERSIONS.md`](./VERSIONS.md)。

## 运行

```bash
cd prototypes/macos-three-column-ui
python3 -m http.server 8777 --bind 127.0.0.1
```

打开：

- 根入口：<http://127.0.0.1:8777/>
- 主 Demo：<http://127.0.0.1:8777/v2/>
- 交接契约：<http://127.0.0.1:8777/v2/?contract=1>
- Inspector Agent：<http://127.0.0.1:8777/v2/?inspectorTab=agent>
- V1 历史存档：<http://127.0.0.1:8777/v1/>

V1/V2 均为单文件、无外部运行依赖。

## 在线 Demo

- Interaction V2：<https://nea541.github.io/Kite/>
- 交接契约：<https://nea541.github.io/Kite/v2/?contract=1>
- Document Layout Lab：<https://nea541.github.io/Kite/document-layout-lab/>

GitHub Pages 由 `.github/workflows/pages.yml` 发布。

## 当前对齐范围

主窗口对齐 `ContentView / KiteSidebar / KiteExtensionWorkspaceView / KiteColumnBrowser / KiteRightPaneHeader / KitePreviewPane / KiteAgentPane`：

- Sidebar：位置 / 收藏 / 磁盘 / 设置；
- 文件标签栏与 Recent Directory Curtain；
- 位于标签栏下方的暂存 Extension 列；
- 导航岛、Open 菜单、Inspector/Extension 开关、更多菜单与当前目录搜索；
- 独立 Path Bar；
- 始终为分栏浏览的 `KiteColumnBrowser`，活动列支持详细信息与列规则；
- Inspector 只有“预览 / Agent”两态；
- 预览按空选择 / 单选 / 多选切换；
- Agent Inspector 包含目录作用域、Transcript、运行活动、权限请求、错误横幅、发送队列、上下文附件、Prompt、模型/推理/权限/模式/搜索/发送控件；
- 状态栏包含项目数、选择数、容量、更新/Git 进度与 VCS 徽标。

编辑器与独立窗口对齐当前生产实现：

- **Documents 工作区**：Files / Git / Documents 模式；Documents 内包含 Markdown 与 XMind 文档标签，Markdown 支持源码/实时预览，XMind 进入 Mindmap 编辑画布与检查器；
- **XMind / Mindmap**：独立窗口支持 XMind 画布、文档标签、工具栏、大纲/格式/语义检查器；
- **Preview / 编辑器**：图片、文本/代码、Markdown 多标签，含保存/撤销/查找、并排预览与图片缩放；
- **Mindmap 转换**：源文件检查、转换选项、主题预览、警告与生成 `.xmind`；
- **Git**：Changes & Diff / Git Log；
- **Document**：文档标签、路径、工具条、源码/实时/分栏/预览、检查器/Agent；
- **Agent**：工作区 / 会话 / Chat 三栏；
- **Directory Properties**：布局切换、图例、Treemap/类型列、缩放、选择检查器、Worth a Look、动作区。

## 关键比例

以下尺寸直接对应当前生产实现，避免 Demo 因等比例缩放而失真：

| 区域 | 当前实现 |
| --- | --- |
| Sidebar | 218pt 固定宽度，行高 36pt |
| Extension Workspace | 176–232pt，理想宽度 204pt |
| 文件标签栏 / 工具栏 / 路径栏 / 状态栏 | 36 / 40 / 30 / 24pt |
| 常规分栏 | 274pt |
| 活动列详细信息 | 默认关闭；展开时标准宽度约 416pt，范围 250–640pt |
| Preview / Agent Right Pane | 240–360pt |
| Preview 预览表面 | 208pt 高 |
| Editor Navigator | 默认理想宽度 300pt；Agent 窗口 220pt |
| Agent 独立窗口 | 工作区列 208pt、会话列 236pt、Chat 最小 520pt |
| Git Changes | 变更列 300–460pt（理想 360pt），提交 Dock 330×132pt，Log 侧栏理想 224pt |
| Document Inspector | 292pt |
| Directory Properties Inspector | 252–310pt（理想 276pt） |

## 查询参数

- `?annotate=1`：显示 Slot 边界标注
- `?contract=1`：打开交接契约
- `?sidebar=expanded|collapsed`
- `?extension=expanded|collapsed`
- `?inspector=open|closed`
- `?inspectorTab=preview|agent`
- `?selection=empty|single|multi`
- `?columnDetails=expanded|collapsed`
- `?curtain=open|closed`
- `?tab=design-system|kite`
- `?window=documentsWindow|xmindWindow|documentWindow|previewWindow|mindmapImportWindow|gitWindow|agentWindow|propertyWindow`

窗口内还支持对应粗状态切换，例如 Document 模式、Document Inspector 的检查器/Agent、Git Changes/Log、Directory Properties 块状堆叠/类型列、Mindmap 大纲/格式/语义。

## 边界

- 不连接真实文件系统、Git 仓库、Agent 或 XMind 文件；
- 不实现生产级业务逻辑、接口联调、完整状态机、ARIA/焦点矩阵、性能与埋点；
- 不承担圆角、阴影、色板、品牌视觉、字号/行高、图标库、动效或组件私有样式；
- 灰阶、边框和等宽信息只用于诊断结构，禁止直接复制到业务工程；
- `preview-*.png` 为旧 Review Build 历史截图，当前验收以在线 Demo、Slot 标注和交接契约弹窗为准。
