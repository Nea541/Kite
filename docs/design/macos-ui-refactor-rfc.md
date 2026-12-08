# RFC：Kite macOS UI 交互重构

- 状态：Interaction V2 已通过原型验收，macOS 生产集成中
- 试行范围：macOS 优先
- 类型：交互架构重构
- GitHub Discussion：[#354](https://github.com/wyz541/Kite/discussions/354)
- 关联讨论：[#192 Workbench 总览](https://github.com/wyz541/Kite/discussions/192)、[#257 独立预览/编辑窗口](https://github.com/wyz541/Kite/discussions/257)、[#345 rust-glass 统一 GUI 试验](https://github.com/wyz541/Kite/discussions/345)
- 关联既有方案：[Mindmap 独立窗口 RFC](../mindmaps/mindmap-editor-rfc.md)、[Git 客户端架构](../architecture/git-client.md)
- macOS 右键菜单投影规范：[macOS Context Menu UX](macos-context-menu-ux.md)
- 静态 Demo V2：`prototypes/macos-three-column-ui/v2/index.html`
- 历史存档 V1：`prototypes/macos-three-column-ui/v1/index.html`（Review Build 15 / `4231706`）
- 生产集成映射：`docs/design/macos-interaction-v2-production.md`

## 一句话提案

Kite 主窗口收敛为一个纯粹的 macOS 三栏文件导航器，采用 **NavigationSplitView 主从结构 + 胶囊化控制 + 岛状功能分组 + 无边框延伸画布**；Git、文档、XMind 三个编辑器都作为独立窗口运行，主程序只提供打开、聚焦、恢复和关闭入口。

## 为什么现在调整

当前 macOS 实现同时存在两套心智模型：

1. `KiteWorkbenchShell` 把 `Files / Git / Documents` 作为顶层工作区 Tab；
2. Git、文档和 Mindmap 又分别拥有独立窗口；
3. 主窗口内部仍有页签栏、导航工具组、路径栏、动作栏、分栏画布、检查器和状态栏等多层 chrome。

这导致同一能力既可能是“主窗口里的 Tab”，也可能是“独立窗口”，窗口生命周期、焦点恢复、命令路由和未保存状态都需要同时适配两个宿主。界面看起来越来越像多个卡片套在一起，而不是一条连续的导航画布。

本 RFC 建议修订 #192 中“Git / Documents 作为顶层 WorkbenchTab”的部分：

- **保留**统一 Core、共享文档模型和原生窗口能力；
- **取消** Git / Documents 作为主窗口顶层模式；
- **统一** Git、文档、Mindmap 的独立窗口契约；
- **保留**文件浏览器的多会话能力，但不再让它和编辑器共用一层 Tab。

## 设计目标

1. 主窗口首先回答“我在哪里、这里有什么、下一步能做什么”。
2. 导航结构必须与 macOS 系统语义一致，而不是靠视觉卡片模拟层级。
3. 胶囊只承载动作、状态和短选择；岛只承载同一职责的控制组；内容画布不被切成一堆悬浮卡片。
4. 主窗口与编辑器窗口之间是 context handoff，不是 UI 嵌入。
5. 每个任务只有一个权威窗口；重复打开时聚焦已有窗口，不复制业务状态。
6. macOS 13–15 有完整降级；macOS 26 Liquid Glass 只增强层级，不改变结构。

## 非目标

- 本阶段不重构 Rust Core 的文件、Git、文档或 Mindmap 业务语义。
- 本阶段不同时改造 Windows GPUI；Windows 只共享信息架构结论，不共享渲染实现。
- 不强制把所有独立窗口改成无边框；编辑器仍保留标准 macOS 窗口行为和交通灯。
- 不承诺第一版删除所有文件会话 Tab；本次删除的是 Git / Documents 的顶层工作台 Tab。
- 不把 HTML Demo 当作生产实现，也不以截图代替真实焦点、IME、VoiceOver 和性能验收。

## 交互架构

### 1. 主窗口：主从视图 + 可收起扩展列

```text
┌────────────┬──────────────┬──────────────────────────────┬──────────────┐
│ ● ● ●      │ 暂存 3   + < │ [Design System ×] [Kite ×] + │ Inspector    │
│ Sidebar    │ Extension    ├──────────────────────────────┤ Preview      │
│            │              │ [导航]        [打开] [搜索]  │ Details      │
│ 工作区      │ 暂存文件列表  ├──────────────────────┬───────┤ Agent        │
│ 收藏        │              │ 文件列表 / 分栏画布   │ ...   │              │
│ 此电脑/网络 │              │                      │       │              │
│ 独立窗口    │ 复制 移动 清空│                      │       │              │
│ 设置        │              │ 状态栏               │       │              │
└────────────┴──────────────┴──────────────────────┴───────┴──────────────┘
```

三栏职责固定：

| 栏 | 职责 | 不承担 |
|---|---|---|
| Sidebar | 工作区、收藏、设备与网络、已打开编辑器、设置 | 暂存内容；展开无限层目录树；重复文件会话列表 |
| Extension Workspace | 暂存工作区；未来只接入具备独立任务的辅助模块 | 文件主浏览；第二套 Sidebar |
| Content | 当前目录文件列表；必要时内部横向承载多级文件分栏 | 编辑器宿主 |
| Detail | Preview / Details / Agent | 第二套文件导航 |

结构规则：

- Sidebar 是窗口级整列：从窗口顶部延伸到窗口底部，交通灯和窗口拖拽区位于 Sidebar 自己的标题区；Content、Inspector、控制岛和状态栏只占右侧工作区。
- 文件标签页位于 Workspace 最上方，与 Sidebar 标题区同高；Toolbar 位于标签页下方的独立行。
- 路径面包屑合并到 Content 头部同一行；不显示重复的内容标题或项目数量。项目数量只在底部状态栏显示。
- 文件标签页不能与 Toolbar 共用一行，只横跨右侧工作区，不覆盖 Sidebar。
- Sidebar 展开时，折叠按钮固定在 Sidebar 顶栏右侧，与交通灯同一行；收起后，Toolbar 左侧显示恢复按钮。
- 文件标签页只承载文件浏览会话；Git、Document、Mindmap 仍是独立窗口，不能混入主窗口标签页。
- 使用 SwiftUI `NavigationSplitView` 的三栏初始化器表达 sidebar / content / detail。
- Sidebar 与 Detail 的可见性使用 `NavigationSplitViewVisibility`，并可通过 `Command+Option+S` / `Command+Option+I` 切换。
- 窗口宽度不足时先收起 Detail，再收起 Sidebar；不把三栏压缩到无法阅读。
- Content 内部的多级文件分栏是一个连续画布，不再给每一级都套厚玻璃卡片。
- Extension Workspace 是 Sidebar 与 Content 之间的独立可收起列，宽度受限，并允许切换暂存、活动等辅助工作区。
- Extension Workspace 顶部使用单一工作区选择器展示当前模式，点击展开其他工作区；添加当前选择与收起动作保持同级，不占满导航宽度。暂存模式提供批量复制/移动/清空和拖放目标。
- 暂存列表中的文件名必须在窄列内最多换行两行，路径与类型保持单行。
- 文件标签页是文件会话的唯一权威入口。Sidebar 只保留收藏、设备与已打开编辑器；暂存内容位于 Extension Workspace，不复制标签页列表，避免出现两套导航、关闭和聚焦语义。
- 新建标签页先显示从标签栏下方展开的居中 Curtain Panel，宽度上限 520pt，不覆盖整个工作区；顶部固定搜索框，可搜索磁盘、目录和文件。
- Curtain 列表每项必须单行显示图标、名称、路径和类型/时间；当前聚焦目录固定置顶，其余近期目录按最近访问时间倒序排列。
- 搜索命中文件时，创建其所在目录的标签页并选中该文件；搜索命中目录时直接打开该目录标签页。
- 只有从 Curtain 选择目录后才创建标签页；`Command+T`、标签栏加号和上下文“新建标签页”共享同一入口。

### 2. 胶囊化与岛状分组

“胶囊化”和“岛状”是分组语法，不是全局圆角皮肤。

| 层级 | 用途 | 例子 |
|---|---|---|
| Capsule | 单一短动作、状态、筛选或路径片段 | 返回、前进、分支名、Git 状态、文件筛选 |
| Island | 2–5 个同职责控制组成的功能岛 | 导航岛、路径岛、搜索/视图岛、Git 操作岛 |
| Canvas | 主要内容和长时间阅读/编辑区域 | 文件列表、Diff、编辑器页面、Mindmap 画布 |
| Overlay | 暂时性任务 | 命令面板、打开方式、保存确认、搜索浮层 |

约束：

- 不为每一行、每一段文字或每个内容块添加玻璃与投影。
- 同一行最多出现一个主路径岛和两个动作岛；更多动作进入“更多”菜单。
- 搜索是主窗口最高频的全局筛选入口，固定在工具栏最右侧的独立搜索岛中。
- 文件路径不占用独立行，而是合并到 Content 画布头部；项目数量只在状态栏显示，不重复出现在内容标题中。
- 岛之间用间距和形状分组，不依赖边框；焦点、选择和拖放目标使用填充、描边与焦点环表达。
- macOS 26 使用 `GlassEffectContainer` 与 `glassEffect`；旧系统使用系统材质降级。
- 减少透明度、增强对比度和降低动态必须保持结构与操作位置不变。

### 3. 无边框延伸画布

- 主窗口继续使用隐藏标题栏与 full-size content，但交通灯和拖拽区域必须保留。
- Sidebar 必须贯穿窗口整列，并承载左上交通灯与拖拽区；不做“顶部工具栏横跨全宽，侧栏只从工具栏下方开始”的嵌套布局。
- 右侧 Workbench 内容从窗口边缘延伸到标题栏下方；只用 `safeAreaInset` 为顶部控制让位。
- Content 头部同一行显示路径面包屑、视图切换和排序动作；路径编辑继续支持双击与 `Command+L`。状态栏固定在窗口底部，承担项目数、选择数、容量和 VCS 状态。
- Inspector 预览页必须优先展示类型、大小、创建时间、修改时间、位置和编码；标签与状态只作为补充信息。
- Inspector 的 Git 状态以文件名行内徽标表达；完整暂存语义放在 tooltip，不单独占用一个检查器分区。类型和编码不得作为状态标签重复出现。
- 文件 Inspector 使用单行图标按钮组：打开、打开方式、属性均为 28×28 icon button；具体打开目标放入 tooltip / accessibility label。文本/代码文件的“打开”进入 Document，文件夹的“属性”进入目录属性窗口。
- Inspector 的“打开”不复制独立窗口内部 UI，只负责把当前文件与目录上下文交给对应工具。
- 在支持的 macOS 版本使用 `backgroundExtensionEffect`，让侧栏/画布背景自然延伸到窗口 chrome。
- 三栏之间使用细分隔线、留白和滚动边界区分；不使用“外层窗口卡片 + 栏目卡片 + 内容卡片”的多层容器。
- 状态信息放在底部边缘或轻量胶囊中，不另起一整条高对比工具栏。
- 工具栏只保留高频动作。低频动作进入菜单、命令面板或打开方式菜单。

## 侧栏设备信息

Sidebar 的“此电脑 / 网络”区域逐个显示：

- 当前用户目录；
- 各个本地磁盘的名称、占用比例、容量提示和占用条；
- 网络盘及连接状态；
- 点击任意设备行可导航到对应根目录。

Sidebar 底部不再重复显示单个磁盘容量胶囊，只保留“设置”按钮。磁盘容量属于设备列表的职责，设置按钮属于应用级操作，两者不混在同一行。

## 视图模式

Content 画布提供三种一等视图：

| 模式 | 结构 | 用途 |
|---|---|---|
| 详细信息 | 列表树图 | 显示层级、修改日期、类型和大小；目录可展开/折叠 |
| 分栏 | Kite 横向层级分栏 | 同时保留上级、当前和下级上下文；点击目录推进下一栏；最后一列支持列内详细信息 |
| 大图标 | 大尺寸图标网格 | 以视觉识别为主，适合图片、设计资产和少量文件 |

约束：

- 三种模式共享同一个当前选择、Inspector、搜索条件、暂存区和标签页状态。
- 切换视图不改变目录、不重建文件会话。
- 详细信息模式中的展开状态独立保存；分栏模式保留当前列路径。
- 分栏模式的最后一列是活动列，可通过列头按钮展开/收起“名称、修改日期、类型、大小”详细信息；展开时该列变宽，其他列继续保持紧凑。
- 分栏视图支持 `Shift + 滚轮` 将纵向滚轮增量转换为横向滚动；状态栏在分栏模式下显示操作提示。
- 有文件标签页时，视图模式属于文件浏览器会话，而不是独立编辑器状态。

## 排序与分组

详细信息视图提供两个相互独立、但可以组合的控制：

### 排序

- 名称
- 修改日期
- 类型
- 大小
- 创建日期
- 扩展名
- 属性

每个排序字段都支持递增和递减。排序在主内容区生效，并通过状态栏显示当前字段和方向。

### 分组

- 不分组
- 按类型
- 按大小
- 按修改日期
- 按扩展名

分组头显示组名、组内项目数和当前组内排序规则，并可折叠。演示中的分组模式会展平层级树以清楚展示分组结果；取消分组后恢复原始树结构。

### 分组与排序的交集

执行顺序固定为：

1. 按当前分组字段形成分组；
2. 分组之间按组名递增排列；
3. 每个分组内部继续应用当前排序字段和方向；
4. 状态栏同时显示“排序字段 + 方向 + 分组字段”；
5. 切换排序不会改变分组，切换分组不会重置排序。

因此“大小 ↓ + 按类型分组”表示：按类型分组，组内按大小递减排列，而不是先全局按大小排序再切组。

## Extension Workspace

主窗口在 Sidebar 与 Content 之间提供独立的 Extension Workspace，不再把暂存区放在 Sidebar：

- 扩展区是独立列，默认宽约 204pt，收起后释放全部宽度给 Workspace；
- 当前只承载暂存工作区；以后新增扩展模块必须有独立任务和状态，不展示空壳模式；
- 暂存模式支持跨目录拖放、通过 `Command/Ctrl + Shift + A` 收集当前选择、单项移除、复制全部、移动全部和清空；
- 暂存文件名在窄列内最多换行两行，来源目录与类型保持单行；
- 扩展区内容属于主窗口会话，不随文件标签页切换而丢失；
- 复制/移动目标使用当前标签页目录，并在执行前保持目标可见；
- 暂存区只保存引用和待执行动作，不复制业务状态。

## 右键菜单

右键菜单是核心高频交互，不做一套动作机械复用于所有对象。菜单按“对象身份 + 当前任务”组织，并共享同一套视觉语法。

### 目录

- 打开 / 在新标签页中打开
- 用 Agent 打开
- 添加到收藏 / 加入暂存区
- 重命名 / 拷贝路径
- 目录属性… / 在 Finder 中显示
- 移到废纸篓

### 磁盘

- 打开 / 在新标签页中打开 / 用 Agent 打开
- 磁盘容量…
- 拷贝路径 / 在 Finder 中显示
- 推出磁盘；网络盘对应“断开连接”
- 不提供收藏、重命名、移到废纸篓等不适用动作

### 文件

- 打开 / 快速预览 / 打开方式
- Document、Mindmap 等类型相关入口
- 在 Agent 中分析
- 加入暂存区 / 重命名 / 拷贝路径
- 显示简介… / 在 Finder 中显示
- 移到废纸篓

### 目录详情工作区

- 新建文件夹 / 粘贴 / 刷新
- 排序方式 / 分组方式
- 在 Agent 中打开此目录
- 目录属性… / 在 Finder 中显示

### Agent 目录导航

- 在此目录新建 Agent 会话
- 设为当前会话目录
- 在主窗口中打开
- 拷贝路径 / 目录属性… / 在 Finder 中显示

### 设计约束

- 第一项固定为最安全的主动作；
- 危险动作固定放在末尾并使用警示色；
- 不同类型对象不能出现语义不成立的动作；
- 同一动作在不同对象中保持相同名称、图标与快捷键；
- 菜单显示对象头、分组标题和快捷键，并使用稳定定位避免超出视口。
## 目录属性窗口

目录属性是独立窗口，采用 Nested Treemap，并提供两种布局模式：

### 块状堆叠

- 使用 squarified treemap，按面积比例紧密堆叠矩形；
- 尽量保持块接近方形，减少无意义的贯穿式长条；
- 嵌套边界继续表达父子层级；
- 默认使用此模式。

### 类型列

- 顶层资源类型形成等宽纵向列；
- 所有列共享当前视图的统一 Y 轴容量刻度；
- 每列高度按实际空间占用映射，较小类型不会填满整个列高；
- 每列内部按子项空间占用纵向堆叠；
- 网格刻度让用户直接比较全局类型占比，而不是只比较各列内部结构；
- 可作为块状模式的替代视图，而不是默认模式。

### 通用编码

- 面积映射占用空间；
- 嵌套边界表达父子层级；
- 颜色表达代码与构建、图片、文档、压缩包、应用程序、音频、其他等低认知文件类型；
- 斜纹叠加表示可释放或待复核内容；
- 左侧画布支持选中和双击下钻；
- 指针位于某个矩形上时，滚轮向上放大该范围、向下返回上级；
- 缩放状态显示百分比与当前层级；
- 提供放大、缩小、回到根目录按钮；
- 顶部面包屑支持返回上级；
- 右侧 Selection Inspector 使用容量摘要、占比条、紧凑数据账本和处置构成条，不使用四宫格卡片；
- Worth a Look 按可释放空间排序，直接定位最值得处理的节点；
- 提供 Finder、Agent 和清理建议动作入口。

Selection 区遵循“连续比较优先”：

- 大号容量数字与占比紧邻；
- 用细占比条表达当前选择在可见范围中的权重；
- 文件数、修改时间、层级等作为紧凑账本行；
- 用处置构成条同时表达可释放与需保留的空间；
- 分类和处置属性使用无卡片的内联标记。

属性窗口同时受视口约束，不产生页面级横向或纵向滚动。

## Agent 对话产品化

Agent 从“上下文说明卡”升级为真正的 Chat 对话界面，能力参考 [deepseek-ai/chat-demo](https://github.com/deepseek-ai/chat-demo)，但 UI 与交互由 Kite 自行实现。

### 会话模型

- 新会话以当前文件浏览路径作为 `session folder`；
- 同一路径可以保留一个或多个 Agent 会话；
- 切换文件标签页或目录时，检查器中的 Agent 自动切换到该路径最近的会话；
- 再次切回原路径时恢复原会话；
- 检查器内嵌 Agent 与独立 Agent 窗口共享同一个线程状态。

### Agent UI

检查器 Agent tab 和独立窗口共用同一套 Chat 状态，包含：

- 消息列表与流式回答；
- 停止生成、重新生成、编辑提问和复制回答；
- 当前路径、附加文件、当前选择上下文；
- 深度思考与智能搜索开关；
- 模型切换；
- 新建会话、切换会话和历史会话列表；
- 附件、语音入口等能力占位。

独立窗口使用三栏结构：

1. 左侧：本机磁盘与文件夹导航；
2. 中间：当前选中文件夹的 Agent 会话列表；
3. 右侧：Chat 工作区。

检查器使用紧凑的单列 Chat 布局。检查器与独立窗口共享同一会话状态，不复制业务数据。

Agent 窗口必须受当前视口约束：

- 普通窗口尺寸不超过可用屏幕区域；
- 最大化时保留窗口边距；
- 消息列表在 Chat 主区内部滚动；
- 输入区固定在 Chat 底部；
- 不允许窗口或页面因为消息增长产生横向/纵向溢出滚动。

### Demo 边界

- 静态 Demo 使用本地模拟流式回答，不连接真实 Agent / API。
- 不复制 chat-demo 的页面结构、样式或存储实现。
- 正式实现仍需接入 Kite Core 的 Agent 会话、流式事件、工具调用、权限确认与文件变更审阅。

## 独立编辑器窗口

### 窗口类别

| 窗口 | 实例键 | 默认布局 | 主程序入口 |
|---|---|---|---|
| Git | Repository ID | 共享 Editor Navigator / Git 上下文栏 / Graph / 共享底部 Dock | 工具栏 Git、右键、菜单、命令面板 |
| Document | Document ID 或文档工作区 | 共享 Editor Navigator / Editor Canvas / Properties + Outline | 双击文档、打开方式、文件菜单 |
| Mindmap | Document ID 或 XMind 工作区 | 共享 Editor Navigator / Canvas / Topic Inspector + Outline | 双击 `.xmind`、工具栏、右键、菜单 |
| Agent | Folder ID 或会话工作区 | 共享 Editor Navigator / Session Rail / Chat | 工具栏、右键、命令面板 |
| Directory Properties | Directory ID | 共享 Editor Navigator / Treemap / Selection 与 Worth a Look | 右键、命令面板 |

### 窗口骨架规则

- Git、Document、Mindmap、Agent、Directory Properties 复用同一个 Editor Navigator 组件，而不是各自维护一套左侧信息架构。
- Editor Navigator 统一承担：交通灯、窗口标题、位置路径、磁盘/网络位置、当前文件夹树、当前目录内容和导航刷新。
- Document 的 Navigator 上下文来自当前打开文档：显示其所在目录并高亮当前文件；切换文档时路径与高亮同步更新。
- 右侧 Workspace 独立承载工具标签页、工具栏、主画布和检查器，不再让全宽 Titlebar/Chrome 横跨左侧栏。
- Git 的 Branches、Changes、Stashes 位于 Workspace 二级栏；Document Outline 与 Mindmap Outline 位于右侧检查器；Agent Session Rail 位于 Chat 左侧。
- 窗口缩放或最大化只改变列宽和滚动区域，不改变共享导航与工具工作区的职责边界。

### Document / Markdown 工作台

Document 窗口不是阅读器外壳，而是完整的 Markdown 工作台：

- 左侧复用共享 Editor Navigator，显示当前文档所在目录、磁盘位置和同目录文件，并高亮当前文档；
- 中央提供四个互斥模式：源码、实时、分栏、预览；
- “实时”是单画布所见即所得编辑，不显示源码列或只读预览列；“分栏”才同时显示源码与预览；
- 四个模式共享同一 Markdown source，实时模式的 DOM 编辑结果会序列化回 source；
- 工具栏提供粗体、斜体、标题、链接、行内代码、列表、引用与任务列表命令；
- 预览实时渲染标题、列表、任务、引用、代码块、表格、链接和 frontmatter；
- 分栏模式支持编辑器与预览双向比例滚动同步，其他模式不启用双窗格滚动跟随；
- 右侧检查器提供实时大纲、Markdown Flavor、Preview Theme、同步滚动、行号、自动换行与自动保存；
- 工具栏右侧提供检查器折叠按钮；收起后画布占满工作区，配置状态不销毁，再次点击恢复；
- 工具栏左侧承载格式命令，右侧集中视图模式、保存状态、保存/导出与检查器动作；格式命令按文字、行内与块级分组，预览模式禁用编辑命令；
- 状态栏显示光标行列、字数、字符数、阅读时间、编码和行尾；
- 文档切换保留当前 Demo 会话中的 source、标题和状态；
- 导出入口覆盖 Markdown、HTML 与 PDF。

### 生命周期规则

1. 主窗口不包含 Git、文档或 Mindmap 的编辑 Tab。
2. 再次打开同一仓库/文档时，聚焦已有窗口，不创建第二份状态。
3. 编辑器关闭必须走自己的脏状态保护；主窗口关闭不隐式丢弃未保存内容。
4. 主窗口通过 Sidebar 的“窗口”区显示打开状态；点击只负责聚焦。
5. 编辑器窗口拥有自己的命令上下文。`Save`、`Find`、`Undo`、`Export` 必须作用于 focused scene，而不是猜当前主窗口。
6. 主窗口把当前目录、选中文件或仓库作为显式 context 传给编辑器；不得复制一套隐藏业务状态。
7. 应用恢复时，主窗口与编辑器窗口分别恢复；失效路径显示可修复状态，不阻塞启动。

### SwiftUI Scene 建议

```swift
@main
struct KiteMacApp: App {
    var body: some Scene {
        Window("Kite", id: "main") {
            KiteMainWindow()
        }
        .windowStyle(.hiddenTitleBar)

        WindowGroup("Git", id: "git", for: RepositoryID.self) { $repository in
            KiteGitWindow(repositoryID: repository)
        }

        WindowGroup("Document", id: "document", for: DocumentID.self) { $document in
            KiteDocumentWindow(documentID: document)
        }

        WindowGroup("Mindmap", id: "mindmap", for: DocumentID.self) { $document in
            KiteMindmapWindow(documentID: document)
        }
    }
}
```

打开入口统一通过 `@Environment(\.openWindow)`：

```swift
openWindow(id: "git", value: repositoryID)
openWindow(id: "document", value: documentID)
openWindow(id: "mindmap", value: documentID)
```

若现有 AppKit `NSWindowController` 在 restoration、close prompt、拖放或 Quick Look 上更成熟，第一阶段可保留控制器实现，但必须通过统一 `KiteWindowRouter` 暴露与 SwiftUI Scene 相同的语义。迁移窗口实现时不得同时维护两套打开状态。

主窗口结构建议：

```swift
NavigationSplitView(columnVisibility: $columnVisibility) {
    KiteSidebar()
} content: {
    KiteContentCanvas()
} detail: {
    KiteInspector()
}
.navigationSplitViewStyle(.balanced)
```

## 入口与命令

主程序统一提供以下入口，但只负责发起：

- 顶部“打开”胶囊：Git / 当前文档 / 当前 XMind；
- 文件双击：按 Core 能力路由到 Preview 或对应编辑器；
- 右键“打开方式… / 在 Git 中打开 / 用 Mindmap 编辑”；
- 菜单栏 `File`、`Git`、`Editor`、`Mindmap`；
- 命令面板；
- Sidebar “窗口”区的已打开编辑器；
- Finder / 系统“打开方式”事件。

建议快捷键：

| 动作 | 快捷键 |
|---|---|
| 打开 Git | `Command+Shift+G` |
| 打开文档工作区 | `Command+Shift+E` |
| 打开 Mindmap | `Command+Shift+M` |
| 显示/隐藏 Sidebar | `Command+Option+S` |
| 显示/隐藏 Inspector | `Command+Option+I` |
| 命令面板 | `Command+K` |

快捷键必须通过 SwiftUI Commands 与 focused scene 路由实现；不要继续扩张全局键盘监听器。

## 视觉规格

| Token | 紧凑密度建议 |
|---|---|
| 窗口圆角 | 系统窗口负责，不在内容内再造窗口卡片 |
| Sidebar 宽度 | 224–240 pt |
| Inspector 宽度 | 296–320 pt |
| Titlebar / Toolbar | 42–46 pt |
| 文件标签栏 | 42–46 pt，与 Sidebar 顶栏同高 |
| 文件行高 | 30–34 pt |
| 控制高度 | 26–30 pt |
| 状态栏 | 22–24 pt |
| 内容区头 | 38–42 pt |
| Island 圆角 | 12–16 pt，内部 Capsule 独立圆角 |
| 主内容内边距 | 0，列表/画布贴边；控制岛保留 6–10 pt 间距 |
| 分隔 | 0.5–1 pt 系统分隔色或留白 |
| 动效 | `snappy` 180–240 ms；尊重 Reduce Motion |
| 材质 | 功能性玻璃只用于控制岛与浮层；画布使用内容背景 |

紧凑密度不是缩小字号到不可读。正文、文件标题和关键状态需保持可读，可点击区域原则上不小于 26–28 pt。

## 状态与可访问性

- 选中、悬停、焦点、拖放目标、错误、Git 状态不得只靠颜色表达。
- VoiceOver 顺序：窗口 chrome → Sidebar → Content → Inspector → 状态。
- 每个工具按钮必须有 accessibility label、help 和稳定的键盘焦点环。
- 命令面板必须是真正的可键盘操作列表，支持上下键、Enter、Escape 和结果播报。
- 路径编辑、搜索、重命名必须继续使用原生 SwiftUI/AppKit 文本输入，保留中文、日文、韩文 IME。
- 窗口切换后焦点必须恢复到该窗口先前位置，而不是回到主窗口。

## 分阶段落地

| 阶段 | 内容 | 完成信号 |
|---|---|---|
| Slice 0 | HTML 交互 Demo + 本 RFC | 结构、窗口模型、快捷键和降级策略可评审 |
| Slice 1 | 主窗口改为三栏 NavigationSplitView | 文件浏览、选择、预览和 Command+L 无回归 |
| Slice 2 | 胶囊/岛状工具栏与延伸画布 | 1280、1440、1920 宽度无裁切；低透明度模式可用 |
| Slice 3 | 移除 Git / Documents 顶层 Tab | 主窗口不再嵌入 Git/文档编辑器 |
| Slice 4 | 统一 Git / Document / Mindmap 窗口路由 | 同 ID 去重聚焦、焦点恢复、脏关闭通过 |
| Slice 5 | 菜单、命令面板、Sidebar 窗口区 | 所有入口落到同一 Router |
| Slice 6 | macOS 真机验收 | VoiceOver、IME、Quick Look、拖放、性能门槛通过 |

## 验收用例

### 主窗口

- [ ] 启动后只出现一条导航带，不出现 Git / Documents 顶层 Tab。
- [ ] Sidebar、Extension Workspace、Content、Inspector 的职责和焦点顺序稳定。
- [ ] Extension Workspace 位于 Sidebar 与 Workspace 之间，展示暂存工作区并独立收起。
- [ ] 暂存窄列中的文件名最多换行两行，批量动作固定在扩展区底部。
- [ ] 1000 / 1280 / 1440 / 1920 宽度下自动收栏，不出现内容互相压盖。
- [ ] 点击文件夹推进文件画布；返回、前进、上级、Command+L 和搜索无回归。
- [ ] 选择文件只更新 Inspector，不在主窗口打开编辑器 Tab。
- [ ] Inspector 显示类型、大小、创建时间、修改时间、位置和编码，并为文件提供打开、打开方式、属性一级操作。
- [ ] 文本/代码文件从 Inspector 打开时创建或聚焦对应 Document 标签，不复用无关文档内容。
- [ ] 文件标签页栏位于 Toolbar 上方；路径合并到 Content 头部，不出现重复的内容标题、数量或独立路径栏。
- [ ] 文件标签页支持新建、切换和关闭；每个标签页保留自己的目录、筛选和选中文件。
- [ ] `Command+T` 打开近期目录 Curtain，选择目录后新建标签页；`Command+W` 关闭当前标签页。
- [ ] `Command+1…9` 直达指定标签页，`Command+Tab` / `Command+Shift+Tab` 正向/逆向循环切换。
- [ ] 关闭最后一个文件标签页时创建新的默认标签页，不关闭主窗口。
- [ ] 详细信息视图支持目录树展开/折叠，并显示日期、类型和大小列。
- [ ] 分栏视图支持逐级推进和横向滚动，并保留上级上下文。
- [ ] 分栏模式最后一列支持展开/收起名称、修改日期、类型和大小详情。
- [ ] 分栏视图支持 `Shift + 滚轮` 左右滑动，并在状态栏显示提示。
- [ ] 详细信息支持 7 种排序字段与递增/递减方向。
- [ ] 分组支持类型、大小、修改日期和扩展名，并可折叠组头。
- [ ] 分组与排序组合时，组间按组名递增，组内继续应用当前排序。
- [ ] 状态栏同时显示当前排序字段、方向和分组方式。
- [ ] Agent 以当前路径创建会话，并在切换路径后恢复对应会话。
- [ ] 检查器内嵌 Agent 与独立 Agent 窗口共享同一会话状态。
- [ ] Agent 对话支持流式回答、停止、重新生成、编辑、复制和附件上下文。
- [ ] Agent 支持多会话、思考/搜索开关与模型切换。
- [ ] Agent 普通与最大化窗口均不超出视口，消息滚动只发生在 Chat 内容区。
- [ ] Agent 独立窗口显示磁盘/目录导航、当前文件夹会话列表和 Chat 工作区三栏。
- [ ] 主侧栏、目录详情工作区和 Agent 目录导航均提供对象相关右键菜单。
- [ ] 目录属性窗口支持嵌套矩形树图、选中、下钻、返回和 Worth a Look。
- [ ] 属性窗口和右键菜单均不超出视口。
- [ ] Selection 使用占比条、数据账本和处置构成条，不以四宫格卡片承载指标。
- [ ] Nested Treemap 默认使用 squarified 块状堆叠，并提供带统一容量刻度的类型列模式。
- [ ] Treemap 支持指针位置滚轮缩放层级，并显示当前缩放比例和层级状态。
- [ ] 选择不同文件夹后只显示该文件夹的 Agent 会话。
- [ ] 大图标视图使用大尺寸图标网格。
- [ ] 三种视图共享选中文件、Inspector、搜索、暂存区和标签页状态。
- [ ] 减少透明度与增强对比度下仍能区分导航、内容、选中和焦点。
- [ ] 紧凑密度下无文字截断、行列碰撞或小于 26 pt 的主要可点击区域。

### 独立窗口

- [ ] Git、Document、Mindmap 都可从工具栏、菜单、右键或命令面板打开。
- [ ] 同一仓库/文档重复打开时聚焦已有窗口。
- [ ] 主窗口关闭后，编辑器窗口继续存在并保持自己的未保存状态。
- [ ] 编辑器窗口关闭触发独立脏状态确认。
- [ ] 编辑器重新打开后恢复窗口几何、选中上下文和滚动位置。
- [ ] `Save`、`Find`、`Undo`、`Export` 只作用于 focused editor。
- [ ] Document 的“实时”模式只显示一个可编辑渲染画布，不出现源码列或只读预览列。
- [ ] Document 的“分栏”模式同时显示 Markdown 源码与预览，并支持双向比例滚动同步。
- [ ] 实时模式的正文修改、任务勾选和格式命令会序列化回同一 Markdown source，且不因更新而重置光标。
- [ ] Document 检查器可由工具栏右侧按钮折叠/展开；折叠后画布扩展且不丢失配置状态。
- [ ] Git、Document、Mindmap、Agent、Directory Properties 复用同一 Editor Navigator 结构与交互语义。
- [ ] Document 打开不同文件时，左侧导航路径、当前目录内容和活动文件高亮同步更新。
- [ ] 工具专属内容不在共享导航栏中堆叠：Git 上下文、Document/Mindmap Outline、Agent Session 均位于右侧工作区。

### 性能与可访问性

- [ ] 三栏首帧与当前 Workbench shell 相比无超过 10% 的启动回归。
- [ ] 文件滚动、窗口缩放 p95 不高于 16.7 ms。
- [ ] VoiceOver 可读取三栏、岛状工具栏、文件行和窗口切换。
- [ ] 中英日韩 IME composition 在路径、搜索、重命名和编辑器中正确。
- [ ] Reduce Motion 下所有状态切换仍可理解。

## 待讨论决策

1. 主窗口是否固定为单实例 `Window`，还是允许 `WindowGroup` 打开多个文件管理器窗口？当前建议先单主窗口。
2. 文件会话固定由顶栏标签页承载；Sidebar 不再重复文件会话。
3. 文档编辑器按“一个文档一个窗口”还是“一个文档工作区窗口内多 Tab”？当前建议后者，与 Mindmap 独立窗口一致。
4. 是否在 Slice 1 就迁移到 SwiftUI Window scene，还是先保留 AppKit 窗口控制器并统一 Router？当前建议先 Router，再逐步迁移。
5. “更多动作”的边界：哪些动作必须常驻工具栏，哪些进入菜单/命令面板？

## 静态 Demo

Demo 文件：`prototypes/macos-three-column-ui/v2/index.html`

版本边界与入口：`prototypes/macos-three-column-ui/VERSIONS.md`；V1 为冻结历史存档，V2 为当前交互版本。

Demo 覆盖：

- 三栏主从结构；
- 导航岛、路径岛、动作岛和胶囊状态；
- 文件列表、网格切换、搜索、选择与 Inspector；
- Git、Document、Mindmap 三个独立窗口的打开、聚焦、关闭与窗口层叠；
- 命令面板；
- 浅色/深色、玻璃/不透明、Reduce Motion 与 Reduce Transparency；
- 布局标注按导航蓝、扩展橙、文件工作区绿、检查器紫区分主区域，并标注标签页、工具栏、内容画布、状态栏和独立窗口内部边界；
- macOS 键盘与快捷键提示。

自动校验：

```bash
bash apps/macos/Tests/run-interaction-v2-demo-smoke.sh
```

该脚本使用 Node 内置 HTTP/WebSocket 与系统 Chrome/CDP，验证 V1 hash freeze、路由、三视口布局矩阵、五个独立窗口边界、媒体偏好计算值、键盘、dirty-state、live Markdown、Chrome AX tree 与 Agent IME composition guard。

Demo 不连接真实文件、Git 或文档，不替代原生实现验收。

## 参考

- [NavigationSplitView](https://developer.apple.com/documentation/swiftui/navigationsplitview)
- [WindowGroup](https://developer.apple.com/documentation/swiftui/windowgroup)
- [Window](https://developer.apple.com/documentation/swiftui/window)
- [openWindow](https://developer.apple.com/documentation/swiftui/environmentvalues/openwindow)
- [GlassEffectContainer](https://developer.apple.com/documentation/swiftui/glasseffectcontainer)
- [backgroundExtensionEffect](https://developer.apple.com/documentation/swiftui/view/backgroundextensioneffect())
- [Human Interface Guidelines: Windows](https://developer.apple.com/design/human-interface-guidelines/windows)
- [Human Interface Guidelines: Split views](https://developer.apple.com/design/human-interface-guidelines/split-views)
- [Human Interface Guidelines: Toolbars](https://developer.apple.com/design/human-interface-guidelines/toolbars)
