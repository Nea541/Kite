# Kite Interaction V2 · macOS UI 重构 Demo · Review Build 44

这是 `docs/design/macos-ui-refactor-rfc.md` 的当前交互 V2 原型，关联讨论：<https://github.com/wyz541/Kite/discussions/354>。

## 版本

| 版本 | 状态 | 入口 |
| --- | --- | --- |
| Interaction V1 | 冻结历史存档 / Review Build 15 | [`v1/`](./v1/) |
| Interaction V2 | 当前迭代 / Review Build 44 | [`v2/`](./v2/) |
| Document Layout Lab | 独立 Documents 窗口布局实验 | [`document-layout-lab/`](./document-layout-lab/) |

根入口 `index.html` 会保留查询参数并跳转到 V2。版本来源与边界见 [`VERSIONS.md`](./VERSIONS.md)，macOS 生产接线见 [`macos-interaction-v2-production.md`](../../docs/design/macos-interaction-v2-production.md)。

## 运行

```bash
cd prototypes/macos-three-column-ui
python3 -m http.server 8777 --bind 127.0.0.1
```

打开 <http://127.0.0.1:8777/>，根入口会跳转到 V2；也可直接打开 <http://127.0.0.1:8777/v2/>。

V1 历史存档：<http://127.0.0.1:8777/v1/>。

V1/V2 均为单文件、无外部运行依赖。

## 在线 Demo

- Interaction V2：<https://nea541.github.io/Kite/>
- Document Layout Lab：<https://nea541.github.io/Kite/document-layout-lab/>

GitHub Pages 由 `.github/workflows/pages.yml` 在 `main` 分支更新后自动发布。

## 查询参数

- `?theme=light`：浅色外观
- `?glass=off`：不透明材质降级
- `?annotate=1`：显示导航、扩展区、文件工作区、检查器、标签页/工具栏、状态栏和独立窗口内部标注
- `?window=gitWindow`：启动后打开 Git 窗口
- `?window=documentWindow`：启动后打开 Document 窗口
- `?window=mindmapWindow`：启动后打开 Mindmap 窗口

## 覆盖的交互

- 主从架构：Sidebar / Extension Workspace / Content + Inspector。
- Toolbar 上方的独立文件标签页栏：新建、切换、关闭，并为每个标签页保留独立目录、搜索和选中文件。
- 新建标签页先展开居中的挂帘式浮层：搜索框保持输入焦点，顶部结果同时默认高亮；搜索为空时 `Enter` 打开当前目录，有内容时列表即时过滤，单行结果覆盖磁盘、目录和文件。
- Extension Workspace：位于 Sidebar 与 Workspace 之间，当前承载暂存工作区，并可独立收起；其他模块需有真实任务后再接入。
- 暂存模式支持跨目录收集、拖放、快捷键加入、批量复制/移动/清空；窄列中的文件名最多显示两行。
- 扩展区导航保持单一职责：顶部显示暂存工作区、数量和添加入口，右侧提供收起动作。
- 三种视图模式：详细信息树图、Kite 分栏、大图标网格。
- 分栏模式最后一列支持列内详细信息，可展开/收起名称、修改日期、类型和大小。
- 分栏视图支持 `Shift + 滚轮` 横向滑动，并在状态栏显示操作提示。
- 详细信息排序：名称、修改日期、类型、大小、创建日期、扩展名、属性，支持递增/递减。
- 分组：按类型、大小、修改日期、扩展名分组；组内继续应用当前排序，组头可折叠。
- Agent 对话：按当前路径创建会话，检查器与独立窗口共享同一状态。
- Agent 独立窗口采用“磁盘/目录导航 + 当前文件夹会话列表 + Chat 工作区”的三栏结构。
- 对象化右键菜单：文件夹背景、文件、文件夹、多选、磁盘、Agent 目录、搜索结果、侧栏位置/收藏、预览、标签页与路径栏均使用独立作用域。
- 右键菜单覆盖 Canonical Action 能力矩阵：打开方式、Open In、文件操作、压缩、Agent、Git/SVN 状态、系统动作、危险组与原生平面。
- 根级慢动作进入命名子菜单；二级菜单显示当前对象的完整能力，而不是固定摘要：完整兼容应用列表、完整工具列表、完整 Agent/Git 动作及禁用原因。
- 子菜单支持 hover、点击、键盘 `→ / ← / Esc`、视口翻转和内部滚动；1440×960 与 1280×800 下完整内容均可到达。
- 临时不可用动作保留 `aria-disabled`、可见原因码和焦点，不静默隐藏。
- 修饰键动态语义：菜单打开时按住 `Shift` 可把“拷贝路径”切换为“复制相对路径”；文件夹/磁盘“打开”切换为新标签页，`Option` 可把 Agent 切换为新会话、Finder 切换为 Terminal。
- 统一 Action Descriptor：文案、图标、快捷键、风险和修饰键变体只在 `CONTEXT_ACTION_ATTRIBUTES` 中定义，菜单通过稳定动作 ID 引用。
- 所有对象统一使用“显示属性… / ⌘I”，不再出现“磁盘容量与简介”“目录属性”“文件简介”等近似变体文案。
- 有变体的菜单项显示 `⇧` / `⌥` 提示；按住时标签、强调色、可访问说明与实际执行语义同步，释放后恢复。
- 多选支持 `Command/Ctrl` 反选、`Shift` 范围选择，状态栏与 Inspector 同步显示批量选择。
- 系统原生入口 `更多选项` 固定最后，展开完整 OS 原生能力菜单；实现层的目标冻结与 run loop 约束不在菜单中展示。
- 打开右键菜单后状态栏显示本次 demo 的 `Context ready` 时间，用于直观区分快速根菜单与异步能力富化。
- 右键不改变当前视觉选择；未选中项显示“命中文件/不改变选择”。交互细则见 [macOS 右键菜单交互规范](../../docs/design/macos-context-menu-ux.md)。
- 独立目录属性窗口：Nested Treemap、低认知文件类型分类（代码与构建、图片、文档、压缩包、应用程序、音频、其他）、紧凑 Selection 数据账本、微图表、Worth a Look 和可释放空间分析。
- Treemap 支持两种布局：默认 squarified 块状堆叠，以及共享统一 Y 轴容量刻度的类型列堆叠。
- Treemap 支持指针位置滚轮分层缩放：上滚放大所在范围，下滚返回上级；并提供缩放百分比和层级状态。
- Agent 能力：流式回答、停止、重新生成、编辑提问、复制、附件上下文、思考/搜索开关、模型切换和多会话。
- Agent 为静态交互模拟，不连接真实 API。
- Agent 独立窗口受视口约束，消息区内部滚动，不产生页面级溢出滚动。
- 紧凑密度：统一压缩窗口 chrome、侧栏、文件行、Inspector、暂存区和编辑器间距。
- Sidebar 显示用户、各个本地磁盘和网络盘，并显示占用比例与容量提示；底部只保留设置按钮。
- 路径合并到 Content 头部；项目数、选择数、可用空间和 Git 状态只在底部状态栏显示。
- 侧栏导航、文件选择、搜索筛选、列表与网格切换。
- Inspector 的 Preview / Details / Agent 模式；文件预览页显示类型、大小、创建时间、修改时间、位置和编码，并以 28×28 图标按钮提供“打开 / 打开方式 / 属性”。
- 文本与代码文件通过 Inspector 打开时进入对应 Document 标签，并同步共享 Editor Navigator 的活动文件。
- Inspector 的 Git 状态收敛为文件名行内徽标，仅表达版本状态；详细暂存语义放在 tooltip，占用一个独立状态分区。
- 路径胶囊、导航岛、动作岛和打开方式浮层。
- Git、Document、Mindmap、Agent 与 Directory Properties 独立窗口的打开、聚焦、拖动、缩放和关闭。
- 五个独立窗口复用同一 Editor Navigator：左侧统一显示位置、磁盘、文件夹和当前目录内容，并承载交通灯与窗口标题；工具差异只存在于右侧工作区。
- Document 左栏跟随当前文档所在目录，并高亮当前文件；切换 `README.md`、`window-routing.md` 或 `release-notes.txt` 时导航上下文同步更新。
- Git 窗口采用“共享导航栏 + Git 上下文栏 + 提交图 + 共享 Dock”；Branches、Changes、Stashes 位于右侧工作区二级栏。
- Mindmap 使用共享导航栏，Sheets 位于工作区标签栏，Outline 与 Topic Inspector 位于右侧检查器。
- Agent 使用共享导航栏，当前目录会话列表位于工作区二级栏；磁盘和文件夹选择仍可在统一导航中完成。
- Directory Properties 同样复用共享导航栏，Treemap 与 Selection/Worth a Look 检查器保留在右侧工作区。
- Document 是完整 Markdown 工作台：目录导航、源码 / 实时 / 分栏 / 预览四模式、格式命令、实时单画布编辑、双栏同步滚动、行号、自动换行、自动保存、统计、Preview Theme、Markdown Flavor 与导出入口。
- Document 工具栏右侧提供检查器折叠按钮；收起后编辑画布占满工作区，再次点击恢复配置、统计与导出面板。
- Document 工具栏采用专业编辑器分组：文字/行内/块级格式命令在左侧，视图模式与保存、导出、检查器动作集中在右侧；预览模式会禁用无效格式命令。
- Document 支持多文档切换，编辑内容、标题、状态与预览在当前 Demo 会话中保留。
- 文件双击路由：Markdown 进入 Document，`.xmind` 进入 Mindmap。
- 命令面板与键盘快捷键。
- 浅色/深色、玻璃/不透明、布局标注，以及 Reduce Motion、Reduce Transparency 自动降级。
- 右键文件菜单与 Demo 提示。

## 自动化验证

仓库内置零第三方依赖的 Chrome/CDP 校验器，需要 Node 22+（内置 `WebSocket`）和系统 Chrome / Chromium：

```bash
bash apps/macos/Tests/run-interaction-v2-demo-smoke.sh
```

覆盖 V1 source/hash freeze、root→V2 query/hash、1280×800 / 1440×960 / 1600×1020 三视口、五个独立窗口边界、布局标注、键盘、dirty-state、live Markdown、Reduce Motion、Reduce Transparency、Chrome AX tree 与 Agent IME composition guard。运行时会启动临时静态服务器和无头 Chrome，不写入 Demo 目录。

## 右键 Review 路径

- 文件列表空白：文件夹背景菜单。
- 文件行：单个文件/命中文件菜单；`Command/Ctrl` 多选后右键已选项：批量菜单。
- 文件夹行、磁盘、Agent 目录：各自对象菜单。
- 侧栏工作区/收藏/卷：Sidebar 专属菜单。
- 搜索结果、预览画布、标签栏、路径栏：对应辅助 Surface 菜单。
- 悬停带 `›` 的根项可展开二级任务菜单；支持 `→` 进入、`←` 返回、`Esc` 关闭。
- `更多选项` 固定为最后根项，二级菜单直接展示 macOS Native Plane 的可执行动作，不再插入内部目标冻结说明。

## 快捷键

| 快捷键 | 动作 |
|---|---|
| `Command/Ctrl + K` | 打开/关闭命令面板 |
| `Command/Ctrl + Shift + A` | 把当前选择加入暂存区 |
| `Command/Ctrl + Option + A` | 打开 Agent 独立窗口 |
| `Command/Ctrl + T` | 打开近期目录面板并新建标签页 |
| `Command/Ctrl + W` | 关闭当前文件标签页 |
| `Command/Ctrl + Tab` | 切换到下一个文件标签页 |
| `Command/Ctrl + Shift + Tab` | 切换到上一个文件标签页 |
| `Control + Tab` | 切换标签页（兼容别名） |
| `Shift + 滚轮` | 分栏视图左右滑动 |
| `Command/Ctrl + 1…9` | 切换到指定文件标签页 |
| `Command/Ctrl + Shift + G` | 打开 Git 独立窗口 |
| `Command/Ctrl + Shift + E` | 打开 Document 独立窗口 |
| `Command/Ctrl + Shift + M` | 打开 Mindmap 独立窗口 |
| `Command/Ctrl + Option + S` | 切换 Sidebar |
| `Command/Ctrl + Option + I` | 切换 Inspector |
| `↑ / ↓` | 切换文件选择 |
| `Enter` | 打开选中文件 |
| `Escape` | 关闭浮层、清除筛选或关闭当前独立窗口 |

## 边界

- 当前 Demo 数据是 Git 仓库，SVN 子菜单按上下文规则隐藏；设备/MTP 命名空间也因没有对应演示数据而不出现，二者仍保留在完整能力矩阵中作为生产验收项。
- 不连接真实文件系统、Git 仓库或 XMind 文件。
- 不实现真实保存、未保存确认、外部修改检测或窗口恢复。
- 展示的是信息架构和交互路由，不是 SwiftUI 生产实现。
- macOS 26 玻璃材质为 CSS 近似，不等同于 SwiftUI `GlassEffectContainer` 的系统效果。
- 正式实现仍需 SwiftUI 真机、VoiceOver、IME、Quick Look、拖放与性能验收。

## 预览

- `preview-main.png`：Interaction V2 主窗口
- `preview-v1-archive.png`：Interaction V1 历史存档
- `preview-shelf.png`：Sidebar 与 Workspace 之间的暂存扩展列
- `preview-tab-curtain.png`：新建标签页的近期目录挂帘
- `preview-details.png`：详细信息树图
- `preview-columns.png`：Kite 分栏视图
- `preview-icons.png`：大图标视图
- `preview-sort-menu.png`：排序方式菜单
- `preview-grouping.png`：分组与组内排序交集
- `preview-agent-inspector.png`：检查器内嵌 Agent 对话
- `preview-agent-window.png`：Agent 独立窗口 · 共享目录导航与路径会话
- `preview-context-directory.png`：目录右键菜单
- `preview-context-disk.png`：磁盘右键菜单
- `preview-context-file.png`：文件右键菜单与二级任务菜单
- `preview-context-multi.png`：多选右键菜单与批量能力
- `preview-context-submenu.png`：Git 子菜单与禁用原因
- `preview-context-open-with.png`：完整 LaunchServices 打开方式列表
- `preview-context-open-in.png`：完整 Tool Registry 工具列表
- `preview-context-modifiers.png`：按住 Shift 后“复制路径”变为“复制相对路径”
- `preview-context-native.png`：更多选项中的完整系统原生菜单
- `preview-context-workspace.png`：目录详情工作区右键菜单
- `preview-context-agent-nav.png`：Agent 目录导航右键菜单
- `preview-directory-properties.png`：目录属性窗口 · 共享目录导航与块状 Nested Treemap
- `preview-directory-properties-columns.png`：目录属性类型列模式
- `preview-directory-properties-zoom.png`：指针滚轮下钻后的分层预览
- `preview-git.png`：Git 独立窗口 · 共享目录导航
- `preview-document.png`：Document 独立窗口 · 实时单画布模式
- `preview-document-split.png`：Document 独立窗口 · 源码与预览分栏模式
- `preview-document-inspector-collapsed.png`：Document 独立窗口 · 检查器折叠状态
- `preview-mindmap.png`：Mindmap 独立窗口 · 共享目录导航
- `preview-command-palette.png`：命令面板
- `preview-main-light.png`：浅色主窗口
- `preview-layout-annotations.png`：Review Build 44 四区与窗口内部布局标注
- `preview-sidebar-collapsed.png`：Sidebar 收起状态
