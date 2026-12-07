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

本文新增 macOS UI 投影层需要固定的交互契约：命中对象、作用域提示、视觉层级、指针/键盘状态、菜单位置、可访问性和验收方法。

## 1. 设计原则

1. **对象先于动作。** 菜单回答的第一件事不是“有哪些功能”，而是“这条命令将作用于谁”。
2. **作用域必须可验证。** 同一位置的空白、文件夹、文件、多选、磁盘和 Agent 目录是不同目标，禁止复用同一套动作树。
3. **右键不破坏上下文。** 打开菜单不改变文件选择、预览对象、导航历史、滚动位置或目录加载状态；菜单使用打开瞬间冻结的目标集。
4. **高频动作直接可达。** 每个对象最多保留 8–10 个根级高频动作；低频动作进入有明确任务名的子菜单，不使用“更多/其他”垃圾桶。
5. **能力驱动而不是对象猜测。** 永久不适用隐藏；临时不可用保留并解释；未知外部能力交给 `system.native-menu`。
6. **危险动作慢下来。** 删除、批量丢弃、覆盖、清理等动作固定在危险组末尾，必须确认，并尽可能提供撤销。
7. **键盘、指针、VoiceOver 同权。** 鼠标可完成的一切，键盘和辅助功能必须能完成，且使用同一 `ActionId`。
8. **视觉区分不能只靠颜色。** 类型胶囊、作用域文案、主操作和动作结构共同表达差异。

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

右键未选中项不修改视觉选择，是为了避免菜单因鼠标按下而改写工作集、Inspector 或后续批量命令。菜单的 header 和 scope strip 必须承担目标澄清责任。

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
│ [图标] 对象名称                 [类型] │  Header：身份
│        路径 / 类型 · 大小 / N 个项目   │
├──────────────────────────────────────┤
│ ● 作用域  当前文件夹        并非已选文件 │  Scope strip：目标
├──────────────────────────────────────┤
│ + 新建文件夹                    ⇧⌘N   │  Primary safe action
│  粘贴到此处                      ⌘V   │
│  重新载入                        ⌘R   │
├──────────────────────────────────────┤
│   排序方式                       ›    │  命名任务组
│   分组方式                       ›    │
│   在 Agent 中打开此文件夹         ⌥⌘A  │
├──────────────────────────────────────┤
│   目录属性…                      ⌘I   │
│   在 Finder 中显示                    │
├──────────────────────────────────────┤
│   移到废纸篓                     ⌘⌫   │  Destructive，固定最后
└──────────────────────────────────────┘
```

### 3.2 视觉规格

| 项目 | 建议值 | 约束 |
|---|---|---|
| 菜单宽度 | 264–300 pt，默认 276 pt | 长路径截断，不靠加宽堆信息 |
| 外边距 | 6 pt | 与 macOS 原生菜单密度接近 |
| Header 高度 | 44–50 pt | 图标 26–28 pt；最多两行文本 |
| 类型胶囊 | 高 18 pt，圆角全胶囊 | 8.5–9 pt 字；类型文字不能省略 |
| Scope strip | 高 24 pt | 必须出现在所有对象化菜单 |
| 根级行高 | 30 pt | 点击目标不得低于 24 pt |
| 分割线 | 1 pt，上下各 4 pt | 只分语义组，不做装饰 |
| 图标 | 13–14 pt | 与文字左对齐；同组图标风格一致 |
| 快捷键 | 8.5–9 pt 等宽 | 右对齐；不可用时仍显示可执行命令的快捷键 |
| 危险色 | 语义红 | 仅用于文字/图标，不铺满整行背景 |
| 圆角 | 14 pt | 不使用卡片套卡片 |
| 入场 | 120–160 ms fade + 0.98 → 1 scale | Reduce Motion 时无缩放/位移动画 |

### 3.3 信息层级

- **Header 回答“是谁”。** 图标、名称、路径/类型/数量；不重复快捷键。
- **Scope strip 回答“作用于谁”。** 用于区分已选、命中、背景、多选和设置目标。
- **直接动作回答“最可能要做什么”。** 每类对象一个 safe primary，占据首组。
- **任务子菜单回答“完整的专业能力”。** 子菜单标题必须可预测，如“打开方式”“压缩”“Agent”“Git”“系统”。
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

## 4. 对象动作矩阵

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
- Scope strip 通过菜单 `aria-label`/accessibility help 表达，如“文件夹背景上下文菜单，作用域为当前文件夹，不改变已选文件”。
- 类型徽章不能是唯一差异表达；读屏顺序为：对象名称 → 类型 → 作用域 → 菜单项。
- 对比度满足 macOS 高对比模式；减少透明度、Increase Contrast、Reduce Motion 下保持结构与可点击区域不变。

## 7. 实现边界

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

## 8. Demo 与生产实现的边界

当前静态 Demo 已展示：

- 文件夹背景、文件夹、文件、磁盘、Agent 目录五类菜单；
- 作用域徽章与作用域提示条；
- 背景菜单与文件菜单的动作差异；
- 点击定位、边缘翻转、快捷键提示和危险动作末尾；
- 背景菜单不执行文件专属动作；
- 右键未选中项时菜单显示“命中文件/不改变选择”，视觉选择保持不变。

仍需在原生实现中验收：

- 多选与混合选择；
- 动态禁用原因和 VoiceOver 读取；
- Open With / Open In / Compare With 的真实工具发现；
- Git/SVN 状态快照与执行前复核；
- 长菜单滚动、子菜单翻转和多显示器坐标；
- Reduce Motion、高对比度与 UI 首帧延迟。

## 9. 验收清单

### 语义

- [x] 背景菜单不含 Entity 动作。
- [x] 文件菜单不含目录容器动作。
- [x] 磁盘菜单不含文件/文件夹动作。
- [x] 危险动作固定在末尾，并通过语义色区分。
- [ ] 多选只显示全目标安全动作。
- [x] 右键未选中项不改变视觉选择，但菜单目标为该命中项。

### 视觉

- [x] 所有菜单有 Header、类型徽章和 Scope strip。
- [x] 菜单在 1280×800 视口内不越界。
- [x] 分组分隔与主操作层级清楚。
- [ ] 高对比、浅色、Reduce Motion 三种投影均通过截图复核。

### 键盘与可访问性

- [ ] Arrow、Left、Right、Home、End、Escape、Return 全覆盖。
- [ ] 禁用原因可被 VoiceOver 读取。
- [ ] 菜单关闭后焦点回到触发元素。
- [ ] 子菜单边缘翻转和长菜单滚动可键盘到达。

### 工程

- [ ] 根级和叶子动作全部来自稳定 `ActionId`。
- [ ] 每个对象上下文有 Composer golden fixture。
- [ ] 分发前重新校验目标存在性、类型和 `state_revision`。
- [ ] 菜单打开不触发 Selection、Preview、Navigation 变更。
