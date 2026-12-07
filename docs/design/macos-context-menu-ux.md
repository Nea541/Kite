# Kite macOS 右键菜单交互规范（#354 UI Refactor Draft）

- 状态：Draft，供 [#354](https://github.com/wyz541/Kite/discussions/354) Review
- 平台：macOS 优先
- 关联 RFC：[macOS UI 交互重构](macos-ui-refactor-rfc.md)
- 语义与安全基线：[Kite 上下文菜单规范 v1](../architecture/context-menu-spec.md)
- 实现架构：[上下文菜单架构 v1](../architecture/context-menu.md)
- 静态 Demo：[macos-three-column-ui](../../prototypes/macos-three-column-ui/index.html)

## 0. 范围与关系

本文不是重新定义一套右键菜单，而是把已有的 Context Menu Composer、`TargetSet`、`ActionId`、风险和 Composer 不变量投影到新的 macOS 三栏主窗口。

以下内容继续以 [`context-menu-spec.md`](../architecture/context-menu-spec.md) 为权威：

- 动作身份与跨平台语义；
- `ContextSnapshot`、`TargetSet`、`CapabilitySnapshot`；
- 可见性、风险、去重、排序和动作分发；
- `open.default`、`open.with`、`open.in`、`compare.with` 的边界；
- Git/SVN 状态机与原生扩展平面。

本文新增 macOS UI 投影层需要固定的交互契约：命中对象、不可见作用域语义、视觉层级、指针/键盘状态、菜单位置、可访问性和验收方法。

## 1. 设计原则

1. **对象先于动作。** 菜单回答的第一件事不是“有哪些功能”，而是“这条命令将作用于谁”。
2. **作用域必须可验证。** 同一位置的空白、文件夹、文件、多选、磁盘和 Agent 目录是不同目标，禁止复用同一套动作树。
3. **右键不破坏上下文。** 打开菜单不改变文件选择、预览对象、导航历史、滚动位置或目录加载状态；菜单使用打开瞬间冻结的目标集。
4. **高频动作必须在根级。** 菜单长度不是优化目标；打开、预览、复制、剪切、粘贴、重命名、暂存架、拷贝路径、定位、Agent、删除等日常动作必须一级直达。子菜单只承载低频、高级、变体或外部能力，禁止以“菜单更短”为理由降级核心操作。
5. **能力驱动而不是对象猜测。** 永久不适用隐藏；临时不可用保留并解释；未知外部能力交给 `system.native-menu`。
6. **危险动作慢下来。** 删除、批量丢弃、覆盖、清理等动作固定在危险组末尾，必须确认，并尽可能提供撤销。
7. **键盘、指针、VoiceOver 同权。** 鼠标可完成的一切，键盘和辅助功能必须能完成，且使用同一 `ActionId`。
8. **视觉区分不能只靠颜色，也不重复对象身份。** 右键命中项已在列表中可见，菜单不再绘制对象 Header、类型胶囊或作用域条；对象与作用域通过动作集合和不可见 `aria-label` 表达。

## 2. 目标模型与选择语义

### 2.1 四种对象关系

| 关系 | 示例 | 菜单目标是 | 是否允许 Entity 动作 |
|---|---|---|---|
| Container / Background | 文件列表空白处、分栏末列空白处 | 当前文件夹或栏容器 | 否 |
| Entity | 单个文件、文件夹、压缩包、磁盘 | 命中对象 | 是 |
| Selection | 多选集合 | 冻结的有序目标集合 | 仅允许集合安全动作 |
| Session / Namespace | Agent 目录、搜索结果、设备命名空间 | 对应路径或命名空间对象 | 按 Surface allowlist |

背景菜单的 `TargetSet.cardinality = 0`。当前目录只存在于 `container`，不得伪造为一个可重命名/可删除的 Entity。

### 2.2 右键与选择的关系

| 场景 | 菜单逻辑目标 | 当前视觉选择 | 规则 |
|---|---|---|---|
| 右键已选中的单项 | 该选择 | 保持不变 | 菜单显示“已选文件”，可执行单项动作 |
| 右键未选中的单项 | 被命中的单项 | 保持不变 | 菜单显示“命中文件”，并明确“不改变选择” |
| 右键多选中的任一项 | 整个冻结选择集 | 保持不变 | 只显示集合安全动作，标题显示 `N 个项目` |
| 右键目录空白 | 当前容器 | 保持不变 | 显示“文件夹背景 / 并非已选文件” |
| 右键目录行 | 该目录 Entity | 保持不变 | 显示“文件夹”作用域 |
| 右键磁盘 | 该卷 Entity | 保持不变 | 显示容量、挂载与推出动作 |
| 右键 Agent 目录 | 该路径会话对象 | 保持不变 | 显示新建会话、设为当前目录等会话动作 |

右键未选中项不修改视觉选择，是为了避免菜单因鼠标按下而改写工作集、Inspector 或后续批量命令。目标澄清由动作集合、不可见 `aria-label` 与必要的动作文案承担，不再增加重复的视觉 Header/Scope 条。

### 2.3 多选规则

- 冻结可见顺序，批量动作不得依赖 Set/字典的随机遍历顺序。
- 动作必须通过“所有目标支持”检查；部分支持默认隐藏，只有操作允许部分执行时才显示并明确数量。
- `rename`、`properties`、`favorite.add` 等单目标动作不得泄漏到多选菜单。
- 混合文件/文件夹选择只保留共同安全动作，例如复制、剪切、复制到、定位、移入废纸篓。
- 恰好两个文件且有差异工具时，显示 `compare.with`。
- 删除 `N` 项时风险从 medium 提升到 high，菜单文案和确认对话框都显示数量。

## 3. 菜单结构

### 3.1 解剖

```text
┌──────────────────────────────────────┐
│ + 新建文件夹                    ⇧⌘N   │  Primary safe action
│  粘贴到此处                      ⌘V   │
│  重新载入                        ⌘R   │
├──────────────────────────────────────┤
│   排序方式                       ›    │  命名任务组
│   分组方式                       ›    │
│   用 Agent 分析此文件夹           ⌥⌘A  │
├──────────────────────────────────────┤
│   在 Finder 中显示                    │
├──────────────────────────────────────┤
│   移到废纸篓                     ⌘⌫   │  Destructive，固定最后
└──────────────────────────────────────┘
```

不在菜单内重复显示文件名、路径、大小、类型胶囊或“作用域”条。这些信息已经在被点击的文件行、路径栏、Inspector 与菜单 accessibility label 中存在。

### 3.2 视觉规格

| 项目 | 建议值 | 约束 |
|---|---|---|
| 菜单宽度 | 264–300 pt，默认 276 pt | 长路径截断，不靠加宽堆信息 |
| 外边距 | 6 pt | 与 macOS 原生菜单密度接近 |
| 首个可视元素 | 主安全动作或首个动作分组 | 不放置对象 Header、类型胶囊或作用域条 |
| 根级行高 | 30 pt | 点击目标不得低于 24 pt |
| 分割线 | 1 pt，上下各 4 pt | 只分语义组，不做装饰 |
| 图标 | 13–14 pt | 与文字左对齐；同组图标风格一致 |
| 快捷键 | 8.5–9 pt 等宽 | 右对齐；不可用时仍显示可执行命令的快捷键 |
| 危险色 | 语义红 | 仅用于文字/图标，不铺满整行背景 |
| 圆角 | 14 pt | 不使用卡片套卡片 |
| 入场 | 120–160 ms fade + 0.98 → 1 scale | Reduce Motion 时无缩放/位移动画 |

### 3.3 信息层级

- **列表行已经回答“是谁”。** 菜单不重复文件名、路径、大小或类型；这些只在 `aria-label` 或诊断信息中保留。
- **直接动作回答“最可能要做什么”。** 每类对象一个 safe primary，是菜单首个可视元素。
- **任务子菜单回答“完整的专业能力”。** 二级菜单必须是当前对象的完整能力投影，而不是固定摘要：完整兼容应用、完整工具列表、完整整理动作、完整 Agent/Git 动作和禁用原因都必须可达。子菜单标题必须可预测，如“打开方式”“更多整理”“Agent”“Git”“系统”。
- **危险组回答“什么会破坏状态”。** 固定在最后，并与安全动作有清晰分隔。

### 3.4 根级顺序

macOS 投影遵循语义组顺序，但允许在组内提升 macOS 高频动作：

```text
G00  状态/刷新（macOS 背景菜单可将刷新降为次级）
G10  Open & Launch
G20  Transfer / Paste
G30  Create & Organize
G40  Archive
G50  Agent & Tools
G60  Git / SVN
G70  System / Reveal / Properties
G90  Destructive
G99  OS Native Plane
```

- 背景菜单的主操作是 `file.new-folder`；Finder 通常自动刷新，所以 `navigation.refresh` 显示但排在新建/粘贴之后。
- 文件夹菜单的主操作是 `open.default`；新建、粘贴属于目录内容操作，放在后续任务组。
- 文件菜单的主操作是 `open.default`；快速预览、打开方式和编辑器跟随其后。
- 磁盘菜单的主操作是 `open.default`；容量分析、挂载/推出属于磁盘特有组。
- 不按点击频率动态重排根级动作；最近使用只影响 `open.with` 和 `open.in` 的子菜单顺序。


### 3.5 一级动作保障（Frequency-first）

一级菜单按“少点一次”的价值排序，而不是按菜单长度排序。

| 对象 | 必须一级直达的高频动作 |
|---|---|
| 文件 | 打开、快速查看、Document/Mindmap 编辑、Agent 分析、复制、剪切、重命名、加入暂存架、拷贝路径、Finder、废纸篓 |
| 文件夹 | 打开、新标签页、新建文件夹、粘贴、复制、剪切、重命名、加入暂存架、拷贝路径、Agent 总结、Finder、废纸篓 |
| 文件夹背景 | 新建文件夹、新建文件、粘贴、刷新、排序、分组、视图选项、Agent 分析 |
| 多选 | 打开 N 项、快速查看、复制、剪切、拷贝路径、加入暂存架、Finder、Agent 分析、删除 |
| 磁盘 | 打开、新标签页、Agent、容量与简介、拷贝路径、Finder、推出/断开 |
| Agent 目录 | 新建会话、设为当前目录、主窗口打开、拷贝路径、属性、Finder |

低频/高级能力示例：打开方式、Open In、复制到、收藏、压缩/解压、Git/SVN 高级动作、分享、系统服务、诊断。

硬性验收：

- 高频动作若只能通过子菜单访问，验收失败。
- 不允许把“复制、剪切、粘贴、重命名、暂存架、拷贝路径、Finder、删除”整体塞进“文件操作”子菜单。
- 允许根菜单更长，但必须用分组、标题、图标和分隔线保持可扫描性。
- 高频一级项与小众一级项的视觉权重必须区分，主操作仍只保留一个。

## 4. 对象动作矩阵

完整 Canonical Action × 对象矩阵见 [Appendix A](#appendix-a-完整能力矩阵)。本节保留主窗口设计摘要；Appendix A 是评审与实现使用的完整动作清单。

### 4.1 目录空白 / 文件夹背景

**目标：** 当前 container，`cardinality = 0`。

| 分组 | 动作 |
|---|---|
| 首要 | `file.new-folder` |
| 内容 | `clipboard.paste`、`file.new-file`、`navigation.refresh` |
| 浏览 | `view.sort`、`view.group`、`view.show-options` |
| Agent | 在当前文件夹开始会话、总结文件夹、审查变更 |
| 检查 | 目录属性、在 Finder 中显示 |
| 禁止 | `open.default`、`open.quick-look`、`file.rename`、`file.move-to-trash`、`system.properties` |

背景菜单必须让用户看到“文件夹背景 / 当前文件夹 / 并非已选文件”，防止把动作误解为针对当前高亮文件。

### 4.2 单个文件夹

**目标：** 文件夹 Entity，同时拥有自己的 container 能力。

| 分组 | 动作 |
|---|---|
| 首要 | `open.default` |
| 启动 | `open.in`、在新标签页打开、在新窗口/新栏打开 |
| 内容 | `clipboard.paste`、`file.new-folder`、`file.new-file` |
| 整理 | `clipboard.copy`、`clipboard.cut`、`file.rename`、`favorite.add` |
| 压缩 | ZIP、TAR.GZ |
| Agent | `agent.ask`、`agent.summarize-folder` |
| 检查 | 目录属性、Finder |
| 危险 | `file.move-to-trash` |
| 禁止 | `open.with`、`compare.with`、解压 |

### 4.3 单个文件

**目标：** 单个文件 Entity。

| 分组 | 动作 |
|---|---|
| 首要 | `open.default` |
| 预览 | `open.quick-look`、`open.with`、`open.in` |
| 编辑器 | Document、Mindmap 或文件类型对应的已验证编辑器 |
| Agent | `agent.ask`、`agent.explain-file`；文本可加入上下文而不自动发送 |
| 整理 | 复制、剪切、复制到、复制路径、重命名、暂存架、收藏 |
| 压缩 | ZIP、TAR.GZ；压缩包显示解压 |
| 系统 | 显示简介、Finder、分享 |
| 危险 | `file.move-to-trash` |
| 禁止 | 新建目录、粘贴、批量重命名、进入文件夹容器 |

### 4.4 多选

| 条件 | 根级动作 |
|---|---|
| 所有目标均为文件 | 打开、快速预览、复制、剪切、复制到、复制路径、分享、定位 |
| 恰好两个文件 | 比较方式… |
| 所有目标可压缩 | 压缩为 ZIP / TAR.GZ |
| 同一仓库且全部支持 | Git 状态、加入/撤销暂存、差异、丢弃 |
| 全部位于同一 Agent 作用域 | 加入 Agent 会话、询问所选项目 |
| 任意本地目标 | 原生菜单 |

多选标题显示 `N 个项目`，但危险动作只有在所有目标都支持时才显示。单选专有动作必须隐藏，而不是禁用。

### 4.5 磁盘 / 网络卷

| 分组 | 动作 |
|---|---|
| 首要 | 打开 |
| 启动 | 新标签页、新窗口、Agent |
| 检查 | 磁盘容量、挂载状态、文件系统、权限 |
| 系统 | 拷贝设备路径、Finder |
| 危险 | 推出磁盘；网络卷显示断开连接 |
| 禁止 | 收藏、重命名、移到废纸篓、新建文件夹、粘贴、压缩 |

卷是 Namespace，不是普通文件夹。网络卷离线时保留“重新连接”并可禁用依赖动作，原因显示 `REMOTE_OFFLINE`。

### 4.6 Agent 目录导航

| 分组 | 动作 |
|---|---|
| 首要 | 在此目录新建 Agent 会话 |
| 会话 | 设为当前会话目录、查看该目录会话 |
| 路径 | 在主窗口中打开、拷贝路径 |
| 检查 | 目录属性、Finder |
| 禁止 | 文件打开、重命名、压缩、废纸篓 |

该菜单的高频语义是“会话作用域”，不是“文件操作”。

## 5. 动态状态与反馈

### 5.1 隐藏与禁用

| 状态 | 处理 |
|---|---|
| 类型永远不适用 | 隐藏 |
| 当前不可用但相关 | 保留并禁用，提供稳定原因 |
| 用户主动隐藏 | 隐藏，诊断模式可展示 |
| 可选工具未安装 | 隐藏工具项，保留打开方式/打开在入口 |
| 加载中 | 保留动作，禁用并显示加载状态 |
| 目标执行前消失 | 取消执行，提示“目标已移动或删除” |

至少覆盖以下原因：`TARGET_LOADING`、`TARGET_MISSING`、`PERMISSION_DENIED`、`FILE_BUSY`、`NO_UPSTREAM`、`OPERATION_IN_PROGRESS`、`REMOTE_OFFLINE`、`NATIVE_PLANE_UNAVAILABLE`。

### 5.2 菜单项状态

- `enabled`：可执行，具有 hover/focus/pressed 状态。
- `disabled`：保留标签、图标和原因；键盘仍可聚焦读取原因。
- `checked`：用于排序字段、分组方式、收藏、显示选项。
- `busy`：展示进度/进行中，不允许重复触发。
- `destructive`：语义红 + 在危险组 + 必须确认。
- `external`：标注“由系统或外部工具执行”，避免 Kite 责任边界混淆。

### 5.3 执行反馈

- 菜单在分发前关闭，焦点恢复到触发元素。
- 读取类动作：Toast 仅确认结果，不阻塞后续操作。
- 写入类动作：显示进行中、成功或失败；失败必须可追踪到对象。
- 危险类动作：确认对话框显示对象数量、不可逆性和撤销能力。
- 菜单冻结目标在分发前重新校验存在性、类型和 VCS `state_revision`；状态变化时安全取消。

## 6. 指针、键盘与辅助功能

### 6.1 指针

- 右键在 pointer-down 时冻结命中目标，在 context-menu 事件时渲染。
- 根菜单不得覆盖点击点所在的选中行；优先向右下展开，遇到屏幕边缘翻转。
- 安全边距 8 pt；菜单超出视口时先反向定位，再限制高度并滚动。
- 子菜单默认右侧展开；右侧空间不足时向左展开。
- hover 仅切换高亮，不执行；子菜单延迟 120–180 ms 打开，避免指针穿越误开。
- 菜单打开期间滚动父视图时，菜单跟随锚点或关闭；不得漂浮到无关内容上。

### 6.2 键盘

- `Escape`：关闭最深层菜单；连续按 Escape 逐层退出。
- `↑ / ↓`：移动当前项，跳过不可见项，不跳过禁用项的解释语义。
- `→`：进入子菜单；`←`：返回父菜单。
- `Return / Space`：执行当前项；危险项进入确认。
- 首字符导航：按可见标签首字符循环定位。
- `Home / End`：首个/最后可操作项。
- 菜单关闭后焦点回到触发它的列表行、侧栏项或控件。

### 6.3 VoiceOver 与可访问性

- 每个根项、子菜单和禁用项必须有非空可访问标签。
- 禁用项必须包含用户可读原因；不得只暴露 `disabled` 状态。
- 对象与作用域通过菜单 `aria-label`/accessibility help 表达，如“文件夹背景上下文菜单，作用域为当前文件夹，不改变已选文件”；不再额外绘制可见 Scope 条。
- 类型徽章不能是唯一差异表达；读屏顺序为：对象名称 → 类型 → 作用域 → 菜单项。
- 对比度满足 macOS 高对比模式；减少透明度、Increase Contrast、Reduce Motion 下保持结构与可点击区域不变。

### 6.4 修饰键动态语义

修饰键不是隐藏的第二个菜单，而是当前动作的明确变体。菜单打开期间按住/释放 Shift、Option 时，标签、可访问说明和最终执行语义必须同步切换。

| 基础动作 | 修饰键 | 变体文案 | 变体语义 |
|---|---|---|---|
| 拷贝路径 | `Shift` | 复制相对路径 | 复制相对于当前容器/工作区的路径 |
| 打开（文件夹/磁盘） | `Shift` | 在新标签页中打开 | 使用新浏览标签承载目标 |
| 用 Agent 总结/分析 | `Option` | 用新会话总结/分析 | 创建新的路径会话而不是复用当前会话 |
| 在 Finder 中显示 | `Option` | 在终端中打开 | 把当前容器或目标交给 Terminal |
| 获取当前远程 | `Shift` | 获取全部远程 | 从 `git.fetch-current` 切换为 `git.fetch-all` |

规则：

- 有变体的动作显示 `⇧` / `⌥` 提示，按住时使用当前菜单强调色。
- 变体必须在 keydown/keyup 时即时更新，不关闭菜单、不改变焦点。
- 点击时读取当前修饰键状态，执行对应 `ActionId`；截图或鼠标悬停不能缓存旧语义。
- `aria-label`、`aria-description` 和可见标签必须同时变化。
- 有一定破坏性的变体不得仅靠修饰键静默执行，仍必须经过原有确认。
- 修饰键变体不是新的一级菜单项，避免重复菜单和布局跳动。

## 7. 系统原生菜单兼容

### 7.1 双平面边界

macOS 不存在与 Windows `IContextMenu` 等价的开放 Finder 右键菜单。因此 macOS 的 `system.native-menu` 不得宣称“完整复制 Finder 菜单”，而应打开 **系统实际提供的原生能力平面**：

- AppKit Services / Quick Actions；
- 其他经过能力验证的 AppKit / 系统扩展入口。

Kite 自己的高频动作仍由 Plane A（语义菜单）提供。Plane B 只负责系统扩展和 Kite 无法稳定建模的外部能力，不复制 Finder、TortoiseGit 或第三方扩展的命令树。`open.with` 仍由 Kite 通过 LaunchServices 建模，`system.share` 仍由独立的 `NSSharingServicePicker` 动作承载，二者都不放进 `system.native-menu`。

`system.native-menu` 保持稳定 `ActionId`，平台可见文案统一为“更多选项”。它必须是根级最后一项，右箭头进入由 OS/扩展提供的完整原生菜单；不可用时保留禁用态并返回 `NATIVE_PLANE_UNAVAILABLE`。

### 7.2 NativeMenuBridge 契约

macOS 投影需要一个主线程隔离的桥接接口：

```swift
@MainActor
struct NativeMenuPresentation {
    let targetURLs: [URL]
    let containerURL: URL?
    let surface: String
    let anchorRect: NSRect?
    let focusToken: UUID
}

@MainActor
protocol NativeMenuBridge {
    func availability(for request: NativeMenuPresentation) -> NativePlaneAvailability
    func present(_ request: NativeMenuPresentation) -> NativeMenuPresentResult
}
```

约束：

- `availability` 只能读取主线程缓存；不得在此处启动 Finder、AppleScript、LaunchServices 枚举或同步进程。
- `present` 必须在主线程执行，且从父菜单 action 返回后的下一轮 main run loop 再打开，避免嵌套菜单事件循环。
- 无指针锚点时，使用当前键盘焦点行的 `anchorRect`，不能复用最后鼠标位置。
- 展示失败不能 crash；回写可读错误并记录 `NativeMenuPresentResult.failed`。
- 菜单关闭后恢复 `focusToken` 对应的列表行或侧栏项。

### 7.3 选择集如何交给系统服务

Services 依赖 responder chain 和 pasteboard 类型协商。不能只弹出 `NSApp.servicesMenu` 就假设系统知道 Kite 当前选择。

推荐实现：

1. 在窗口层安装一个 `NSViewRepresentable` 的 `NativeServicesResponder`；
2. 展开系统服务前，把蕴含冻结 `TargetSet` 的 responder 临时置为 first responder；
3. responder 实现 `validRequestor(forSendType:returnType:)` 与 `NSServicesMenuRequestor` 的 selection read/write；
4. 单项、多选、背景容器分别输出 file URL 数组、目录 URL 或明确的空选择；
5. 菜单关闭后恢复原 first responder。

禁止为了适配 Services 直接覆盖用户的通用剪贴板。若某服务只能通过 pasteboard 工作，必须使用隔离 pasteboard，并在完整调用结束后恢复原内容与 change count。

### 7.4 与 Open With / Share 的关系

- `open.with` 不是原生菜单：Kite 通过 LaunchServices 构建、排序并执行应用选择；仍然可以调用系统的“选择其他应用…”。
- `system.share` 不嵌入 `system.native-menu`：分享是独立 ActionId，使用 `NSSharingServicePicker`。
- “更多选项”子菜单是独立的 OS Plane，可以包含与 Kite 语义动作同名的系统条目；这些重复只允许存在于该子菜单内部，不得重新摊平到 Kite 根菜单。
- 原生菜单中的动作如果由外部执行，帮助文本必须标注来源，不能让用户误认为 Kite 保证其行为或撤销能力。

### 7.5 原生菜单状态

| 状态 | 菜单表现 |
|---|---|
| 原生平面可用 | “更多选项”可点击，固定最后一项 |
| Services 为空 | 保留禁用项，原因 `NATIVE_PLANE_UNAVAILABLE` |
| 当前 responder 无目标 | 保留禁用项，原因 `NO_NATIVE_SELECTION` |
| 系统平面仍在刷新 | 使用缓存可用性；不得阻塞菜单打开 |
| 原生弹出失败 | Kite 菜单已关闭，显示非阻塞错误，焦点恢复 |

## 8. 性能预算与线程模型

### 8.1 交互性能预算

以 M 系列 Mac、Release 构建、100 个可见项目及 1–100 个选中目标为基线：

| 指标 | P50 | P95 | P99 / 硬边界 |
|---|---:|---:|---:|
| pointer-down 视觉反馈 | ≤8 ms | ≤16 ms | ≤33 ms |
| 冻结内存目标快照 | ≤1 ms | ≤2 ms | ≤5 ms |
| `ContextMenuComposer` 生成计划 | ≤2 ms | ≤5 ms | ≤10 ms |
| Kite 根菜单可交互 | ≤50 ms | ≤90 ms | P99 ≤150 ms；250 ms 进入安全回退 |
| 菜单打开期间主线程连续阻塞 | 0 | <8 ms | 禁止 >16 ms |
| 缓存命中的原生平面可用性检查 | <0.5 ms | ≤1 ms | ≤2 ms |
| 首次 VCS 富化 | — | ≤150 ms | 超时显示加载/禁用，不阻塞根菜单 |
| 子菜单展开 | ≤30 ms | ≤70 ms | ≤120 ms |

关键原则：**先显示核心菜单，再补充慢信息。** Git/SVN、Open With、工具发现、Services 等动态数据不得进入打开菜单前的同步关键路径。

### 8.2 打开菜单的时间线

```text
T0  pointer-down
    MainActor: 记录命中行、焦点 token，读取当前选择 ID，只做内存快照

T0 + ≤2 ms
    ContextMenuCapabilityStore: 返回已有 capability/selection revision

T0 + ≤5 ms
    ContextMenuComposer: 纯 DTO 计算 MenuPlan

T0 + ≤50 ms（P95 ≤90 ms）
    MainActor: SwiftUI / AppKit 投影菜单，键盘可交互

T0 之后
    Secondary actor: 按需刷新 VCS、工具目录、LaunchServices、原生平面可用性
    MainActor: 仅接收 Sendable、带 revision 的结果；过期结果丢弃
```

任何 Provider 超过 50 ms 仍未返回，根菜单必须使用：

- 已缓存结果；
- “正在载入…”禁用项；
- 或完全省略该动态组。

禁止用转圈阻塞整个菜单，禁止为了补齐 Git 子菜单而延迟右键响应。

### 8.3 MainActor 与后台 Actor 划分

| 执行域 | 允许做 | 禁止做 |
|---|---|---|
| `MainActor` | UI 状态、命中快照、MenuPlan 投影、NSMenu/SwiftUI、焦点恢复 | 文件 stat、LaunchServices 枚举、VCS 命令、工具进程、网络、sleep |
| `ContextMenuCapabilityStore` actor | fileExists、可读写/可删除能力、类型探测、缓存 | 持有 NSView、NSMenu、SwiftUI state |
| `VcsSnapshotActor` | Git/SVN 快照、状态 revision、超时 | 回调中直接改 UI |
| `ToolCatalogActor` | 工具发现、应用关联、策略排序 | 启动第三方进程 |
| `ContextMenuComposer` executor | 纯 DTO 的过滤、去重、排序、分组与计划校验 | UI 对象、磁盘 I/O、进程等待 |
| `ActionExecutor` actor | 执行前复核、进程/argv、写操作、反馈事件 | 跨线程持有 UI 对象 |

规则：

- 所有跨 actor DTO 必须 `Sendable`；`NSMenu`、`NSView`、SwiftUI `@State` 不得进入后台。
- 后台结果回到 `MainActor` 时必须携带 `menuSessionID`、`selectionRevision`、`capabilityEpoch` 与 `vcsRevision`；不匹配即丢弃。
- 菜单关闭只取消“菜单富化任务”，不得取消已经提交的写操作。
- 快速连续右键使用 generation/token 合并任务；旧菜单的结果不得注入新菜单。
- 禁止 `DispatchQueue.main.sync`、在 MainActor 上 `waitUntilExit`、`sleep` 或同步网络调用。
- QoS：菜单打开后的富化使用 `.userInitiated`；目录/选择变化后的预取使用 `.utility`；VCS/工具子进程最多 2 个并发，避免右键高峰抢占主交互。
- 如果 Composer 当前通过 FFI 或共享锁调用 Rust，必须在专用串行 executor 上执行；MainActor 只接收最终 `MenuPlan`。

### 8.4 当前实现必须消除的同步热点

菜单打开前不得在 MainActor 上直接执行：

- `FileManager.fileExists` / `isReadableFile`；
- `KitePlatform.canModify`，尤其是网络卷和不可达挂载点；
- LaunchServices 应用枚举；
- 工具目录重扫；
- Git/SVN 子进程；
- Rust/FFI 的类型、文档或能力解析；
- 原生 Services 菜单的完整遍历；
- 大目录的逐目标 stat 或类型探测。

这些能力应在目录加载、选择变化或菜单关闭后的后台任务中预取，并以 `path + revision + TTL` 缓存。右键只读取缓存。

### 8.5 缓存与失效

| 数据 | 建议 TTL / 失效条件 |
|---|---|
| 目标类型与 ACL 能力 | 选择 revision；目录刷新；文件 mtime/flag 变化 |
| Open With 应用目录 | 60 s；应用安装/卸载通知；LaunchServices 变化 |
| 工具目录 | 会话内；设置修改、工具失效 |
| VCS 快照 | 2 s 可用旧值；写操作后主动失效；`state_revision` 变化 |
| 原生 Services 可用性 | 会话缓存；Services 菜单变化通知后失效 |
| 文件图标 | UTI/类型级缓存；不在菜单打开时解码大图标 |

网络卷、离线卷和超时路径必须使用明确的 stale 状态，不得把“不可访问”误判为“不可创建/不可删除”的永久能力。

### 8.6 动作执行线程

```text
Menu item selected
    → MainActor: close menu, freeze action payload, restore focus
    → ActionExecutor: validate target + type + revision
    → actor / detached task: perform filesystem / VCS / process work
    → MainActor: publish progress / success / failure
```

- 打开、定位、分享：可在轻量目标复核后直接进入系统 UI。
- 重命名、压缩、复制、删除：先异步复核，再执行。
- Git/SVN 写操作：必须在后台复核 `state_revision` 后执行。
- 失败与超时只更新操作反馈，不得把用户重新拉回已关闭的菜单。
- 每个执行任务拥有独立 ID；菜单 session 关闭不影响 action task，但用户取消时显式取消对应任务。

### 8.7 性能观测

必须用 `os_signpost` 和 XCTest performance tests 记录：

- `contextmenu.snapshot`
- `contextmenu.capability_cache`
- `contextmenu.compose`
- `contextmenu.render`
- `contextmenu.hydrate`
- `contextmenu.native_probe`
- `contextmenu.action_validate`
- `contextmenu.action_execute`

基准矩阵至少包含：

- 1 / 10 / 100 选中目标；
- 本地 SSD、不可达网络卷、已知离线卷；
- Git clean / dirty / conflicted / rebase in progress；
- Open With 缓存命中 / 冷启动 / LaunchServices 慢响应；
- Services 可用 / 空 / 动态变化；
- 连续右键 20 次、快速打开/关闭、菜单打开时目录刷新；
- VoiceOver 与键盘遍历下的主线程帧时间。

## 9. 实现边界


macOS 投影继续使用现有 Composer：

```text
ContextSnapshot（冻结目标/能力/仓库状态）
    → ActionProvider[]
    → ContextMenuComposer
    → MenuPlan
    → SwiftUI / AppKit 菜单投影
    → ActionDispatcher（执行前复核）
```

UI 层不得自行拼接业务动作。对象菜单、工具栏、菜单栏和命令面板必须复用同一 `ActionId` 与 Command Bus。新增“在新窗口打开”“Agent 审查所选文件”等入口只能扩展 Provider 和动作目录，不得复制业务处理。

### 9.1 Action 属性目录

菜单文案、图标、快捷键、风险、修饰键变体和可访问描述必须由同一个 Action Descriptor 目录提供，视图只按 `ActionId` 引用。禁止为同一动作在不同对象上另写“磁盘容量与简介”“目录属性”“文件简介”等近似文案。

- `system.properties` 在所有对象上统一显示为“显示属性…”，图标固定为 information/property 图标，快捷键固定为 `⌘I`。
- 动态数量、文件名等只允许通过描述符的参数覆盖，不改变动作身份、图标和快捷键。
- 修饰键变体也属于描述符，不允许只在渲染函数中改一个字符串。
- “分享”与“属性”可以组成同一个命名子菜单，但子菜单内的 Action Descriptor 仍保持独立。

右键菜单的 `ContextMenuTarget` 至少覆盖：

```text
folderBackground(containerID)
folder(folderID)
file(fileID)
selection(selectionID)
volume(volumeID)
agentFolder(folderID)
searchResult(resultID)
deviceItem(namespaceID)
```

## 10. Demo 与生产实现的边界

Review Build 21 已展示：

- 文件夹背景、文件夹、文件、多选、磁盘、Agent 目录六类主对象菜单；
- 搜索结果、侧栏位置、侧栏收藏、预览画布、标签栏和路径栏六类辅助 Surface；
- 根级任务子菜单、hover/点击/键盘展开、左右翻转和内部滚动；
- `Command/Ctrl` 多选与 `Shift` 范围选择、批量 Inspector 和批量状态；
- 临时不可用动作的 `aria-disabled`、原因码、焦点与阻止执行；
- `Shift` / `Option` 按住期间即时切换标签与执行语义，并显示 `⇧` / `⌥` 变体提示；
- `system.native-menu` 统一显示为“更多选项”并固定最后；二级菜单完整展示系统原生能力，模拟 AppKit 冻结目标与 main run loop 约束；
- 右键未选中项时显示“命中文件/不改变选择”，视觉选择保持不变；
- 菜单打开时在状态栏显示本次 `Context ready` 测量值。

仍需在原生实现中验收：

- 真实 AppKit Services / responder chain / Quick Actions；
- VoiceOver 完整朗读与原生 NSMenu 键盘行为；
- Open With / Open In / Compare With 的真实工具发现；
- Git/SVN 状态快照与执行前复核；
- 原生多显示器坐标、真实长菜单滚动和系统高对比模式；
- 生产构建的 os_signpost 基线与线程阻塞预算。

## 11. 验收清单

### 语义

- [x] 背景菜单不含 Entity 动作。
- [x] 六类对象的核心高频动作均在一级菜单，不依赖子菜单。
- [x] 文件菜单不含目录容器动作。
- [x] 磁盘菜单不含文件/文件夹动作。
- [x] 危险动作固定在末尾，并通过语义色区分。
- [x] 多选只显示全目标安全动作。
- [x] 右键未选中项不改变视觉选择，但菜单目标为该命中项。

### 视觉

- [x] 菜单不重复显示对象 Header、类型徽章或作用域条。
- [x] 菜单在 1280×800 视口内不越界。
- [x] 分组分隔与主操作层级清楚。
- [x] 二级菜单展示当前对象完整能力，不以固定摘要代替完整列表。
- [x] Open With / Open In 的合法应用与工具在当前 Demo 中完整枚举。
- [ ] 高对比、浅色、Reduce Motion 三种投影均通过截图复核。

### 键盘与可访问性

- [ ] Arrow、Left、Right、Home、End、Escape、Return 全覆盖。
- [ ] 禁用原因可被 VoiceOver 读取。
- [ ] 菜单关闭后焦点回到触发元素。
- [x] Shift 按住时“拷贝路径”即时变为“复制相对路径”，释放后恢复。
- [x] 修饰键变体点击时执行当前语义，而非基础 ActionId。
- [ ] 子菜单边缘翻转和长菜单滚动可键盘到达。

### 工程

- [ ] 根级和叶子动作全部来自稳定 `ActionId`。
- [x] 文案、图标、快捷键和修饰键变体来自统一 Action Descriptor。
- [x] `system.properties` 在文件、文件夹、磁盘、背景和 Agent 目录中统一为“显示属性… / ⌘I”。
- [ ] 每个对象上下文有 Composer golden fixture。
- [ ] 分发前重新校验目标存在性、类型和 `state_revision`。
- [ ] 菜单打开不触发 Selection、Preview、Navigation 变更。

### 系统原生菜单

- [ ] `system.native-menu` 在所有受支持上下文存在、可解释且固定为最后根项。
- [ ] Services 不可用、目标无有效选择、原生弹出失败分别返回稳定原因。
- [ ] 多选通过 responder chain 提供完整冻结选择集，不依赖通用剪贴板副作用。
- [ ] 无指针锚点时使用键盘焦点行的锚点，菜单关闭后恢复 first responder。
- [ ] 原生菜单从父菜单 action 返回后的下一轮 main run loop 展示，无嵌套事件循环崩溃。

### 性能与线程

- [ ] MainActor 上菜单打开路径没有文件 stat、LaunchServices、VCS、网络或进程等待。
- [ ] 根菜单可交互 P95 ≤90 ms；二次富化不阻塞根菜单。
- [ ] MainActor 连续阻塞 P99 <8 ms，硬边界不超过 16 ms。
- [ ] 过期富化结果通过 `menuSessionID` / revision 丢弃，不注入新菜单。
- [ ] 菜单关闭取消富化任务，但不取消已提交的动作执行。
- [ ] os_signpost 覆盖 snapshot、compose、render、hydrate、native probe 和 action validate。
- [ ] 本地 SSD、离线网络卷、慢 VCS、空 Services、连续右键压力矩阵通过。

## Appendix A · 完整能力矩阵

以下矩阵同时覆盖 Kite Canonical Action 与 macOS UI 投影。`[新]` 表示本轮 macOS UI 结构中需要新增并先并入 Canonical 动作目录的 ActionId，不能由视图层临时拼接。

图例：

- `★` 当前对象的主安全动作
- `●` 根级直接动作
- `○` 条件动作：类型或能力不适用时隐藏；临时不可用时保留并显示原因
- `—` 当前对象不得出现
- `N/L/M/H/X` = 无风险 / 低 / 中 / 高 / 外部未知
- `D` = Review Build 15 Demo 已展示

### 3.1 导航与打开

| ActionId · 菜单文案 · 风险 · 条件 | 背景 | 文件 | 文件夹 | 多选 | 磁盘 | Agent 目录 |
|---|:---:|:---:|:---:|:---:|:---:|:---:|
| `navigation.refresh` 刷新 · N · 容器可刷新 | ●D | — | ● | — | ○ | — |
| `navigation.open-parent` 打开所在文件夹 · N · 搜索结果 | — | — | — | — | — | — |
| `navigation.edit-path` 编辑路径 · N · 工具栏/路径 Surface | — | — | — | — | — | — |
| `tab.new` 新建页签 · L · Workspace Surface | — | — | — | — | — | — |
| `tab.close` 关闭页签 · L · Workspace Surface | — | — | — | — | — | — |
| `open.default` 打开 · L · 目标存在且可激活 | — | ★D | ★D | ○ | ★D | ● |
| `open.with` 打开方式… · L · 单文件/全部文件 | — | ●D | — | ○ | — | — |
| `open.in` 在工具中打开 · L · 工具声明支持目标形态 | ● | ●D | ● | ● | — | — |
| `open.quick-look` 快速查看 · N · 可读取 | — | ●D | ● | ○ | — | — |
| `compare.with` 比较… · L · 单文件或恰好两个文件 | — | ○ | — | ○ | — | — |
| `[新] tab.open-target` 在新标签页中打开 · L · 目标可作为浏览位置 | — | — | ●D | — | ●D | — |
| `[新] view.sort` 排序方式 · N · 浏览容器 | ●D | — | — | — | — | — |
| `[新] view.group` 分组方式 · N · 浏览容器 | ●D | — | — | — | — | — |
| `[新] view.options` 显示视图选项… · N · 浏览容器 | ○ | — | — | — | — | — |

### 3.2 剪贴板与路径

| ActionId · 菜单文案 · 风险 · 条件 | 背景 | 文件 | 文件夹 | 多选 | 磁盘 | Agent 目录 |
|---|:---:|:---:|:---:|:---:|:---:|:---:|
| `clipboard.copy` 复制 · L · 文件对象可复制 | — | ● | ● | ● | — | — |
| `clipboard.cut` 剪切 · L · 目标可移动 | — | ● | ● | ● | — | — |
| `clipboard.paste` 粘贴到此处 · M · 容器可写 | ●D | — | ● | — | — | — |
| `clipboard.copy-to` 复制到… · M · 选择集可复制 | — | ● | ● | ● | — | — |
| `clipboard.copy-path` 拷贝路径 · N · 路径可表示 | — | ●D | ●D | ● | ●D | ●D |

### 3.3 文件、收藏与暂存架

| ActionId · 菜单文案 · 风险 · 条件 | 背景 | 文件 | 文件夹 | 多选 | 磁盘 | Agent 目录 |
|---|:---:|:---:|:---:|:---:|:---:|:---:|
| `file.new-folder` 新建文件夹 · M · 容器可写 | ★D | — | ● | — | — | — |
| `file.new-file` 新建文件 · M · 容器可写 | ○ | — | ○ | — | — | — |
| `file.rename` 重命名… · M · 单项且可写 | — | ●D | ●D | — | — | — |
| `file.move-to-trash` 移到废纸篓 · M→H · 本地可写 | — | ●D | ●D | ○ | — | — |
| `favorite.add` 添加到收藏 · L · 可收藏 | ○ | ● | ●D | — | — | — |
| `favorite.remove` 从收藏移除 · L · 收藏条目 | — | — | — | — | — | — |
| `[新] shelf.add` 加入暂存架 · L · 可选择目标 | — | ●D | ●D | ○ | — | — |
| `[新] shelf.remove` 移出暂存架 · L · 当前在暂存架 | — | — | — | — | — | — |

### 3.4 压缩包

| ActionId · 菜单文案 · 风险 · 条件 | 背景 | 文件 | 文件夹 | 多选 | 磁盘 | Agent 目录 |
|---|:---:|:---:|:---:|:---:|:---:|:---:|
| `archive.compress.zip` 压缩为 ZIP · M · 全部目标可压缩 | ○ | ○ | ○ | ○ | — | — |
| `archive.compress.tar-gz` 压缩为 TAR.GZ · M · 全部目标可压缩 | ○ | ○ | ○ | ○ | — | — |
| `archive.extract-here` 解压到当前文件夹 · M · 受支持压缩包 | — | ○ | — | — | — | — |
| `archive.extract-to` 解压到… · M · 受支持压缩包 | — | ○ | — | — | — | — |

### 3.5 Agent

| ActionId · 菜单文案 · 风险 · 条件 | 背景 | 文件 | 文件夹 | 多选 | 磁盘 | Agent 目录 |
|---|:---:|:---:|:---:|:---:|:---:|:---:|
| `agent.ask` 询问 Agent… · N · Agent 已配置 | ○ | ●D | ●D | ○ | ○ | — |
| `agent.explain-file` 解释此文件… · N · 文本文件 | — | ○ | — | — | — | — |
| `agent.summarize-folder` 总结此文件夹… · N · 目录/有界集合 | ○ | — | ●D | — | ○ | — |
| `agent.review-changes` 审查选中变更… · N · VCS 可用 | ○ | ○ | ○ | ○ | — | — |
| `agent.generate-commit-message` 生成提交说明… · N · VCS 可用 | ○ | ○ | ○ | ○ | — | — |
| `agent.configure` 配置 Agent… · N · 设置可用 | ● | ○ | ○ | ○ | — | — |
| `[新] agent.session.new` 在此目录新建会话 · N · 路径可访问 | — | — | — | — | — | ★D |
| `[新] agent.session.activate` 设为当前会话目录 · N · 路径可访问 | — | — | — | — | — | ●D |

### 3.6 Git

| ActionId · 菜单文案 · 风险 · 条件 | 背景 | 文件 | 文件夹 | 多选 | 磁盘 | Agent 目录 |
|---|:---:|:---:|:---:|:---:|:---:|:---:|
| `git.add` 暂存 · M · worktree 内且可添加 | — | ○ | ○ | ○ | — | — |
| `git.unstage` 取消暂存 · M · 有暂存内容 | — | ○ | ○ | ○ | — | — |
| `git.commit` 提交… · M · 暂存区非空且无冲突 | ○ | — | ○ | — | — | — |
| `git.pull` 拉取… · M · clean、有上游、在线、无进行中操作 | ○ | — | ○ | — | — | — |
| `git.push` 推送… · M · 有上游、ahead>0、在线 | ○ | — | ○ | — | — | — |
| `git.fetch-current` 获取当前远程 · L · 在线 | ○ | — | ○ | — | — | — |
| `git.fetch-all` 获取全部远程 · L · 在线 | ○ | — | ○ | — | — | — |
| `git.remotes.manage` 管理远程… · M · 仓库存在 | ○ | — | ○ | — | — | — |
| `git.clone` 克隆仓库… · M · 非仓库可写容器、在线 | ○ | — | ○ | — | — | — |
| `git.init` 初始化仓库 · M · 非仓库可写容器 | ○ | — | ○ | — | — | — |
| `git.diff` 显示差异 · L · 有可比较内容 | ○ | ○ | ○ | ○ | — | — |
| `git.log` 查看历史 · N · 目标位于仓库 | ○ | ○ | ○ | — | — | — |
| `git.rebase.interactive` 交互式 Rebase… · H · clean、无进行中操作 | ○ | — | ○ | — | — | — |
| `git.discard` 放弃更改… · H · 已跟踪且有变更 | — | ○ | ○ | ○ | — | — |
| `git.clean-untracked` 清理未跟踪文件… · H · 存在未跟踪项 | ○ | — | ○ | — | — | — |
| `git.conflict.resolve` 解决冲突… · M · 存在冲突 | ○ | ○ | ○ | ○ | — | — |
| `git.operation.continue` 继续操作… · M · 操作可继续且冲突已解决 | ○ | — | ○ | — | — | — |
| `git.operation.skip` 跳过当前步骤… · H · 当前操作支持 skip | ○ | — | ○ | — | — | — |
| `git.operation.abort` 中止操作… · H · 当前操作支持 abort | ○ | — | ○ | — | — | — |

### 3.7 SVN

| ActionId · 菜单文案 · 风险 · 条件 | 背景 | 文件 | 文件夹 | 多选 | 磁盘 | Agent 目录 |
|---|:---:|:---:|:---:|:---:|:---:|:---:|
| `svn.update` 更新 · M · 工作副本正常、在线 | ○ | — | ○ | — | — | — |
| `svn.add` 添加 · M · 未版本化路径 | — | ○ | ○ | ○ | — | — |
| `svn.commit` 提交… · M · 有可提交变更 | ○ | — | ○ | — | — | — |
| `svn.lock` 锁定 · M · 目标可锁定 | — | ○ | ○ | ○ | — | — |
| `svn.unlock` 解锁 · M · 目标已锁定 | — | ○ | ○ | ○ | — | — |
| `svn.diff` 显示差异 · L · 有可比较内容 | ○ | ○ | ○ | ○ | — | — |
| `svn.log` 显示日志 · N · 工作副本存在 | ○ | ○ | ○ | — | — | — |
| `svn.revert` 还原… · H · 有可还原变更 | — | ○ | ○ | ○ | — | — |
| `svn.cleanup` 清理工作副本 · M · 锁或中断状态可提升 | ○ | — | ○ | — | — | — |

### 3.8 系统、磁盘与原生平面

| ActionId · 菜单文案 · 风险 · 条件 | 背景 | 文件 | 文件夹 | 多选 | 磁盘 | Agent 目录 |
|---|:---:|:---:|:---:|:---:|:---:|:---:|
| `system.reveal` 在 Finder 中显示 · L · 本地路径存在 | ●D | ●D | ●D | ● | ●D | ●D |
| `system.share` 分享… · L · 本地目标可分享 | ● | ● | ● | ● | — | — |
| `system.properties` 显示属性… · N · 单项或容器详情 | ○ | ●D | ●D | — | ●D | ●D |
| `device.delete` 删除设备项目 · H · 命名空间声明可删除 | — | — | — | — | — | — |
| `system.native-menu` 更多选项 · X · 完整原生平面可用 | ● | ● | ● | ● | ● | ● |
| `[新] volume.eject` 推出磁盘 · H · 可卸载卷 | — | — | — | — | ●D | — |
| `[新] volume.disconnect` 断开连接 · H · 网络卷 | — | — | — | — | ○D | — |
| `[新] volume.mount` 挂载/连接 · M · 未挂载卷 | — | — | — | — | ○ | — |

### 3.9 辅助 Surface 矩阵

| Surface | 允许 | 必须禁止 |
|---|---|---|
| 搜索结果 | `open.default`、`open.with`、`open.in`、`open.quick-look`、`navigation.open-parent`、`clipboard.copy-path`、`system.reveal`、`system.native-menu` | 新建、粘贴、重命名、删除、压缩、Git/SVN 写操作 |
| 侧栏位置 | `open.default`、`open.in`、`favorite.add`、`system.reveal`、`system.properties`、`system.native-menu` | 文件内容写操作、压缩、VCS 批量动作 |
| 侧栏收藏目录/文件 | `open.default`、目录 `open.in`、`clipboard.copy-path`、`favorite.remove`、`system.reveal`、`system.properties`、`system.native-menu` | 重命名、删除、粘贴、压缩、内容级 VCS |
| 侧栏卷/设备 | `open.default`、`system.reveal`、`system.properties`、`system.native-menu`；提案 `volume.eject/disconnect/mount` | 收藏、重命名、粘贴、压缩、废纸篓 |
| 预览更多菜单 | 与当前预览目标相同的文件动作、压缩/解压、Agent、文件级 VCS、系统动作、删除 | `navigation.refresh`、`clipboard.paste`、`file.new-folder`、`file.new-file`、目录容器动作 |
| 设备子项 | `open.default`、条件 `clipboard.copy`、条件 `clipboard.copy-path`、条件 `device.delete`、`system.properties`、`system.native-menu` | `open.with`、`open.in`、`compare.with`、普通文件语义、Git/SVN |
| 设备容器 | `navigation.refresh`、条件 `open.default`、条件 `clipboard.paste`、条件新建、`system.native-menu` | 普通文件路径假设、Git/SVN、重命名、回收站 |
| 标签栏 / 路径栏 | `tab.new`、`tab.close`、`navigation.edit-path` 及其辅助变体 | 文件内容写操作、压缩、Agent、VCS 写操作 |

### 3.10 矩阵补充说明

- `system.properties` 在文件夹背景上使用 `container_fallback = true`，用于打开当前目录属性窗口；该投影需同步补入 Canonical 矩阵。
- `agent.ask`/`agent.summarize-folder` 在磁盘列表示“卷根作为有界目录工作区”的 macOS 提案，必须显式限制索引范围并提供取消。
- `view.*`、`tab.open-target`、`shelf.*`、`volume.*`、`agent.session.*` 是当前 macOS UI 需要的新稳定动作，不能以临时菜单文字代替。
- 未出现的动作不是“禁用”，而是当前对象永久不适用；临时不可用动作必须保留禁用态和原因。
