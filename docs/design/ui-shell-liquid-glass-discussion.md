# Kite UI Shell：Liquid Glass / Plico 皮层讨论稿

- 状态：待讨论（Draft）
- 范围：应用外壳的材料层级、导航皮层、内容边界与跨平台映射
- 不讨论：文件内容渲染、业务功能、Rust Core 边界
- 关联代码：`apps/macos/Sources/GlassSurface.swift`、`ContentView.swift`、`KiteSidebar.swift`、`KiteColumnBrowser.swift`、`KitePreviewPane.swift`
- 关联原则：`docs/design/manifesto.md`、`docs/architecture/platforms.md`
- 外部研究：Plico（`SunDoge/plico`，Rust + wgpu GUI framework）

## 一句话

玻璃不该包住内容；玻璃只该托住动作。

Kite 的 UI shell 应该是一层**可牵引的导航皮层**，不是给每个面板都套一层玻璃。

## 安全边界（2026-11-25 修正）

- **stable GPUI 是稳定的研发主干**，继续作为 Windows 生产外壳。
- **Plico 是独立实验分支/独立 crate**，不进入生产依赖，不共享生产窗口生命周期。
- 不切换默认外壳，不承诺从 GPUI 迁移到 Plico。
- 原型不实现文件操作、持久化、Agent、Git、设置或发布打包。
- 硬门槛全部通过后才开生产 ADR；未通过则归档为材质与 API 参考。

## Max Glass 原型覆盖（2026-11-25）

用户要求原型不再坚持“玻璃只用于功能层”的应用约束。`prototypes/plico-shell-windows/` 现在默认启用 **Max Glass** 实验模式：

- 列卡片、列头、Preview、状态栏、路径栏、选中行、导航项和操作按钮都使用 `LiquidGlass`；
- `--opaque` 仍保留为关闭玻璃的对照；
- 这不是生产外壳决策，stable GPUI 仍是生产主干；
- 生产方向与原型约束分离：原型尽量放大玻璃表现，生产是否采用仍由硬门槛决定。

## 为什么现在讨论

Kite 的 macOS 26 外壳已经把 Liquid Glass 用在页签栏、工具栏、侧边栏、分栏卡片、选中行、预览栏和状态栏上。

这版实现建立了品牌辨识度，也验证了玻璃材质在 Kite 中的可行性。
但它同时把 Liquid Glass 从「功能层」扩展成了「所有区域的默认外观」。

风险不是「玻璃不好看」，而是：

- 每个区域都在争夺注意力，文件内容不再是第一层。
- 相邻玻璃卡片会互相透出、互相着色，层级变得依赖模糊和阴影。
- 选中行使用玻璃后，状态和容器混在一起。
- 窗口背景的品牌渐变被玻璃反复采样，玻璃看起来像装饰，不像系统材料。
- 用户开启「降低透明度」「增强对比度」后，原本的空间关系可能消失。
- Windows 如果照抄 macOS 的玻璃效果，会得到一层假的 macOS，而不是 Kite 的 Windows 版本。

因此现在需要讨论的不是「要不要 Liquid Glass」，而是：

> Liquid Glass 在 Kite 的 UI shell 中应该覆盖多大面积、承担什么语义、用什么方式降级。

Plico 让这个问题多了一层技术选择：它已经用 Rust + wgpu 实现了 shader-backed 的 Liquid Glass、backdrop blur、scroll edge 和 interactive glass。玻璃不再只是 SwiftUI 的系统能力，也可以成为 Rust UI 框架自己控制的材质。于是产品材质策略和渲染技术栈必须分开讨论。

## 当前实现的结构

当前 macOS 外壳更接近 **Glass Islands**：

```text
窗口
├── 页签栏：玻璃岛
├── 工具栏：多个玻璃岛
│   ├── 侧边栏按钮
│   ├── 导航按钮
│   ├── 路径栏
│   └── 动作按钮
├── 侧边栏：玻璃岛
├── 分栏卡片：玻璃/材质卡片
│   ├── 选中行：玻璃选中态
│   └── 搜索结果：玻璃选中态
├── 预览栏：玻璃岛
└── 状态栏：玻璃岛
```

优点：

- 各块边界清楚，容易理解当前有哪些区域。
- 圆角、留白和浮起感形成比较完整的品牌语言。
- 侧边栏、预览和内容可以按块组合，适配不同窗口宽度。
- 在视觉上明显区别于传统资源管理器的平面列表。

问题：

- 玻璃使用面积过大，功能层和内容层没有稳定分离。
- 每个工具组单独做玻璃岛，视觉上像「很多小控制台」。
- 文件行不是容器，却使用了容器级的玻璃语言。
- 状态栏是低优先级信息，却和导航同级浮起。
- 品牌渐变位于所有玻璃下方，容易让每个表面都带上同一种橙色/深蓝色。
- 视觉层级越来越依赖阴影、圆角和描边，而这些恰好在减少透明度时最先失效。

## 设计判断

### 1. Liquid Glass 是功能层，不是皮肤

Liquid Glass 应该帮助用户区分「在内容上操作的控件」和「内容本身」。

它适合：

- 导航栏、工具栏、页签栏。
- 浮在内容上方的临时控件。
- 菜单、弹出面板、命令面板。
- 浮在照片或视频上的播放控件。

它不适合：

- 文件列表、搜索结果列表。
- 大块预览内容。
- 每一行选中态。
- 低优先级状态文字。
- 为装饰而存在的背景卡片。

### 2. 容器可以用玻璃，状态不应该用玻璃

选中、悬停、焦点、拖放目标都是**状态**。

状态首先应该通过以下方式表达：

- 强调色填充或描边。
- 行首/行尾指示条。
- 图标与文字对比度变化。
- 轻微的位移或层级变化。

玻璃是容器材质。把玻璃用在选中行上，会让「被选中的文件」看起来像一个新面板，而不是当前列表的一部分。

建议：

- 选中行使用强调色低透明度填充 + 明确焦点环。
- 悬停只使用极轻的 tonal fill。
- 拖放目标使用描边和局部高亮，不使用整行玻璃。
- 需要「浮动选中镜头」时，只在单一主内容区使用，不要每个分栏各来一个。

### 3. 一个视图只保留一个主要玻璃结构层

不是「一个控件一个玻璃岛」，而是「一个功能层一个连续表面」。

macOS 26 的系统组件会自动采用正确的材料语义。Kite 的自定义外壳应该尽量让玻璃成为**结构层**，而不是装饰层：

- 顶部导航区：一个连续的 regular glass 区域。
- 侧边栏：优先使用系统 sidebar material；如果必须使用 glass，也只作为结构层。
- 内容区：标准材质或接近不透明的表面。
- 浮层：菜单、popover、命令面板可以使用 glass。
- 状态栏：并入窗口底部结构，不单独做成玻璃胶囊。

## 方案比较

| 方案 | 做法 | 优点 | 风险 | 适用 |
| --- | --- | --- | --- | --- |
| A. Glass Islands（当前方向） | 每个面板独立玻璃岛 | 边界清楚，品牌感强 | 玻璃过量，层级依赖阴影，内容被容器化 | 可保留局部，不建议作为全局默认 |
| B. One Glass Shell | 整个窗口外壳是一圈连续玻璃，内容嵌在中间 | 非常统一，像原生应用 | 大面积玻璃影响可读性，侧边栏/预览都受影响 | macOS 可局部尝试，不适合全平台 |
| C. Function-first Glass（推荐） | 顶部导航为一个玻璃层；侧边栏用系统结构材质；内容不透明；浮层使用 glass | 内容优先，层级稳定，降级明确 | 需要重做现有 token，短期视觉变化明显 | macOS 26 主方向，macOS 13–15 同结构降级 |
| D. Plico shader-backed shell | 使用 Plico 的 `LiquidGlass`、backdrop blur、scroll edge 与 WGSL effect 渲染多个玻璃面 | 有现成的 wgpu 玻璃材质与交互反馈，可跨平台复用同一套 Rust 材质语义 | 是应用内 shader 玻璃，不是 macOS 原生玻璃；完整采用会替换 UI shell 技术栈；框架仍处于 alpha | **独立实验分支**；GPUI 是稳定研发主干，不进入生产迁移 |

### 推荐结论

产品结构采用 **C**，技术实现先采用现有平台原生路径：

- macOS 26：Function-first Glass，使用 SwiftUI / AppKit 的原生 Liquid Glass 与系统材料。
- macOS 13–15：同样的结构与间距，使用系统标准材质，不伪造折射。
- Windows：stable GPUI 保持研发主干；Plico 作为独立实验分支，探索 shader-backed glass 对齐 macOS。
- Plico：作为独立实验分支；不共享生产窗口生命周期，不替换 GPUI 主干，不承诺迁移。macOS 仍保持 SwiftUI / AppKit 原生 Liquid Glass。

```text
共享结构
├── 顶部导航层
│   ├── 页签
│   ├── 后退/前进（如果平台支持）
│   ├── 路径
│   └── 当前视图动作
├── 侧边栏结构层
├── 内容层
│   ├── 分栏列表
│   └── 预览
└── 底部状态层
```

平台只改变材质和系统控件，不改变区域职责、操作位置和阅读顺序。

## 推荐的 macOS 26 皮层

### 顶部导航层

- 页签栏和工具栏合并成一个连续的 regular glass 导航带。
- 页签仍可横向滚动，但不再作为独立玻璃岛浮在工具栏上方。
- 路径栏是导航层内部的控制，不再额外套一层玻璃。
- 工具组之间使用间距和分隔，而不是每组建一个玻璃容器。
- 顶部只保留一个 tinted 强调动作；不要同时给搜索、收藏、复制、粘贴都上色。
- 使用 scroll edge effect 处理内容滚动到导航层下方的关系，不给每个列表加独立玻璃底。

### 侧边栏

- 优先使用系统 sidebar material 或其语义等价物。
- 侧边栏是结构层，不是浮层；不要和工具栏使用完全相同的高光。
- 选中项使用系统 sidebar selection 语义，不用玻璃。
- 当窗口变窄时，侧边栏折叠为覆盖式抽屉；不要在窄窗口里保留两层玻璃叠在一起。

### 内容层

- 分栏列表使用标准背景或接近不透明的控制背景。
- 分栏卡片可以保留轻微材质和边界，但不使用 Liquid Glass。
- 选中和悬停只改变行内状态，不创建新的玻璃容器。
- 文件图标、文件名、大小、日期和 VCS 标记必须优先于装饰。

### 预览层

- 预览栏整体是内容层，使用标准材质或控制背景。
- 只有预览图片/视频/PDF 上的浮动操作条可以使用 clear glass。
- clear glass 覆盖明亮内容时，必须有足够的暗化层和对比度。
- 预览栏本身不要使用 regular glass 作为默认底板。

### 状态栏

- 状态栏并入窗口底部的结构层，不单独做成玻璃胶囊。
- 只显示一个可读的状态摘要；详细诊断通过点击或悬停展开。
- 错误状态通过图标 + 文本 + 颜色共同表达，不依赖红色。
- 不要占用底部关键操作位置；macOS 底部边缘容易被窗口拖拽和屏幕边缘遮挡。

## Plico 作为 wgpu UI framework

Plico 是一个基于 wgpu 的 Rust GUI framework，不是视觉皮肤，也不是一个具体的 Islands 主题。

它提供的相关能力包括：

- renderer-independent 的声明式 Rust UI API，以及独立的 desktop host。
- `LiquidGlass` 材质：frost、tint、refraction、saturation、bevel、clarity。
- `Regular` / `Clear` 预设，以及随 surface 尺寸变化的 clarity。
- `Elevation` 接触/环境双层阴影预设。
- `BackdropBlur`、四方向 `ScrollEdge` 和可组合的 WGSL effect。
- 背景面积预滤波、Gaussian blur、连续圆角、裁剪与 damage 追踪。
- 交互玻璃的 hover / press 反馈、reduced-motion 与 opaque fallback。

原生系统材质与 Plico shader 材质的差异：

| 维度 | macOS 原生 Liquid Glass | Plico shader-backed glass |
| --- | --- | --- |
| 材质权威 | 操作系统 | 应用内 WGSL shader |
| 背景来源 | 系统合成与系统材料语义 | 当前窗口内已绘制内容的局部快照 |
| 外观适配 | 随系统版本、外观和辅助功能自动变化 | 由宿主显式传入主题、reduced-motion 与 fallback |
| 跨窗口/桌面采样 | 由系统能力决定 | 不支持，不能采样其他窗口或桌面 |
| 平台范围 | macOS | wgpu 覆盖的桌面平台，仍需真机验收 |
| 成熟度 | 系统能力 | alpha / 0.1.0 开发中 |
| 最适合的角色 | macOS 生产外壳 | 材质实验、参数验证、Windows 或统一 renderer 的候选 |

这些能力说明 Plico 很适合回答一个技术问题：

> 如果我们不依赖系统原生玻璃，纯 Rust + wgpu 能否做出足够稳定、足够克制的玻璃功能层？

但必须把边界说清楚：

- Plico 的玻璃目前依赖 wgpu WGSL backdrop path，不是系统 `NSGlassEffectView`。
- 它没有 OS compositor 集成，不能采样其他窗口或桌面。
- backdrop reader 需要有序的背景快照；Plico 文档明确建议只保留少量 chrome pane。
- 它处于 alpha / 0.1.0 开发阶段，APIs 仍在演进，crates 尚未发布。
- macOS / Windows 的原生外观、打包身份和真机验收仍未完成。
- 完整采用 Plico 会改变 Windows 外壳；需要 ADR 更新 `manifesto.md`。macOS 仍保持 SwiftUI / AppKit，不做 Plico 替换。

### Plico 采用评估

| 用法 | 可行性 | 建议 |
| --- | --- | --- |
| 作为材质语义与 API 设计参考 | 高 | 立即借鉴，尤其是 material + elevation + clarity + fallback |
| 作为玻璃参数实验的独立 Glass Bench | 高 | 推荐，先用 offscreen capture 验证，不接入生产 |
| 作为 Windows 独立实验分支 | 高 | 在独立 crate/branch 中验证；GPUI 稳定主干不受影响；通过硬门槛后再开 ADR |
| 作为 macOS UI shell 的替代渲染器 | 低 | 会丢失 SwiftUI / AppKit 与系统原生玻璃，不建议 |
| 作为两端统一 UI renderer | 低 | 与 `manifesto.md` 的 UI 权威边界冲突，需要单独 ADR |

### 可以借鉴的部分

- 把玻璃声明为语义材质，而不是让每个视图自己拼 shader。
- 把 `Regular` / `Clear`、clarity、interactive、fallback 作为统一参数。
- 把 elevation 定义为成对的接触阴影与环境阴影。
- 只保留少量 backdrop reader，避免每个文件行都读取背景。
- 明确把 reduced-motion、opaque fallback 和 damage 纳入材质契约。
- 让材质拥有背景，但把文字、布局和命中区域留给普通控件。

### 不应直接照搬的部分

- 不因为 Plico 能渲染玻璃，就把所有面板都做成玻璃。
- 不把 wgpu shader 玻璃称为 macOS 原生 Liquid Glass；需要区分「原生系统材质」和「应用内 shader 玻璃」。
- 不在没有平台验收和许可证审查的情况下把 Plico 引入生产依赖。
- 不为了跨平台统一材质而牺牲 macOS 的 SwiftUI / AppKit 权威边界。
- 不把性能测试中的 Linux / Vulkan 数据外推到 macOS。

## 跨平台规则

### macOS 26

- regular glass：导航、侧边栏结构（如果使用）、浮层。
- clear glass：只用于富媒体上的临时控件。
- 内容层使用标准材质。
- 使用系统强调色、系统文本色、系统选中色。
- 尊重 Reduce Transparency、Increase Contrast、Reduce Motion、Dark Mode。

### macOS 13–15

- 使用 `NSVisualEffectView` / SwiftUI `Material` 的语义级降级。
- 不手写模糊半径 + 透明度来「模拟 Liquid Glass」。
- 结构与 macOS 26 保持一致，材质差异不构成布局差异。
- 关闭透明度时保留边界和层级。

### Windows / GPUI

- 使用不透明或轻 tonal 的 shell 表面。
- 如果系统提供真实材料能力，再映射到对应语义；否则使用平面层级。
- 不做假的玻璃折射、彩色高光和大面积阴影。
- 保持与 macOS 相同的区域职责、工具栏分组、侧边栏组织和操作位置。
- 通过间距、字号、颜色和边界建立 Kite 识别度，而不是复制 macOS 玻璃。

### Plico Windows Experimental Branch

- 以 Plico 作为独立实验分支，GPUI 保持稳定研发主干。
- 先复现顶部导航带、侧边栏和媒体上的 clear floating control，再扩展到完整外壳。
- 用同一组亮色、暗色、高对比度、降低透明度、窄窗口和 DPI 场景对比 macOS 原生结果。
- 检查输入法、字体、焦点、命中区域、滚动、裁剪、阴影、GPU 资源峰值和 GPUI 稳定主干不受影响。
- 产物命名为「shader-backed glass」，明确它是 Windows 对齐 macOS 的实现，不冒充系统原生材质。

## 品牌与 Kite 的「线」

Kite 的视觉隐喻是线，不是玻璃。

玻璃可以负责提供浮在内容上的功能层，但 Kite 的身份不应该依赖玻璃本身的颜色或模糊。

建议保留：

- 克制的流动线/风迹，只出现在窗口背景的极低对比区域。
- 选中、焦点和主操作中的强调色。
- 路径的连续性、分栏的空间方向和状态的可见性。

建议减少：

- 每个玻璃表面都带品牌渐变。
- 大面积的彩色模糊圆斑。
- 每个面板都使用不同的高光、阴影和圆角。
- 用动画或材质替代导航反馈。

## 可访问性与性能底线

- 关闭 Reduce Transparency 后，仍能分辨导航、内容、选中和焦点。
- Increase Contrast 下，边界和文本对比度不下降。
- 不把颜色作为唯一状态通道；VCS、错误、选中和拖放都同时使用图标/文本/形状。
- 玻璃不用于每一行，避免滚动时逐行合成和离屏渲染。
- 分栏滚动时不得因为背景材质出现明显掉帧。
- 焦点环不能被玻璃、阴影或裁剪吃掉。
- 最窄窗口下，首层结构仍然可读；不得通过堆叠玻璃来保留所有区域。

## 需要拍板的问题

1. 顶部导航带是否接受从「多个玻璃岛」合并为一个连续玻璃层？
2. 侧边栏是否继续使用 Liquid Glass，还是改为系统 sidebar material？
3. 预览栏是否完全退出液态玻璃，只保留媒体上的 floating controls？
4. 选中行是否统一退出玻璃，改为强调色填充 + 焦点环？
5. 状态栏是否从浮动玻璃胶囊改为窗口结构的一部分？
6. Plico 是否作为独立实验分支，GPUI 保持稳定主干？
7. Plico 通过哪些硬门槛后，才允许进入生产 ADR？
8. Kite 的品牌识别是否从「玻璃品牌」收敛为「线 + 空间 + 可逆性」？
9. 第一阶段先改外壳，还是先建立 surface token 再逐块迁移？

## 建议的决策草案

> Kite 采用功能优先的 Liquid Glass：每个视图只保留一个主要玻璃结构层。导航、浮层和富媒体临时控件可以使用 Liquid Glass；文件列表、预览内容、选中行和状态栏退回内容层。macOS 使用 SwiftUI / AppKit 原生 Liquid Glass；Windows stable GPUI 保持研发主干，Plico 作为独立实验分支探索 shader-backed glass 对齐 macOS。

如果该方向被接受，建议把现有 `KiteGlassLevel` 从「视觉等级」改为「语义表面」：

```text
shell.navigation
shell.sidebar
content.base
content.raised
selection.primary
overlay.transient
media.control
```

每个平台分别把这些语义映射到自己的材质，而不是让视图直接选择 `.panel`、`.selection`、`.prominent`。

## 分期建议

### P0：建立讨论基线

- 确认本讨论稿的采用/否定结论。
- 截取当前 macOS 26、macOS 15 fallback、Windows GPUI 和 Plico 原型的同尺寸对照图。
- 标注每个玻璃区域的使用理由和替代方案。
- 记录 Reduce Transparency、Increase Contrast、窄窗口下的现状。

### P1：语义表面与顶部导航

- 建立 surface token，不在视图里直接写玻璃等级。
- 合并页签和工具栏为连续导航层。
- 去除路径栏、工具组之间的重复玻璃容器。
- 状态栏先退回结构层。

### P2：内容层去玻璃

- 选中行改为强调色填充 + 焦点环。
- 分栏卡片和预览栏改为标准/控制材质。
- 媒体上的 clear glass 只保留在真正覆盖内容的地方。
- 用视觉回归图验证亮/暗/高对比度/降低透明度。

### P3：Windows 对齐

- 以相同结构实现不透明/轻 tonal 外壳。
- 不用 GPUI 伪造 Liquid Glass。
- 校验工具栏分组、侧边栏、内容列和状态层与 macOS 的结构对应关系。
- 补一张「同一任务在两端的操作路径」对照表。

### P4：Plico Windows Experimental Branch

- 在独立分支/独立 crate 中验证 Plico shader glass，不接入生产 `Kite.exe`。
- 对比 Plico shader glass 与 macOS 原生 Liquid Glass 的层级、对比度、性能与降级表现。
- 覆盖亮/暗、高对比度、降低透明度、1x/2x DPI、窄窗口和滚动裁剪。
- 通过硬门槛后再开 ADR，决定是否进入生产；否则归档。

## 验收信号

- [ ] 关闭透明度后，导航、内容、选中和焦点仍能一眼区分。
- [ ] 一个视图里只有一个主要玻璃结构层。
- [ ] 文件行和搜索结果不再使用玻璃容器。
- [ ] 预览栏默认不再使用玻璃，只有媒体浮动控件可使用 clear glass。
- [ ] 状态栏不再作为独立玻璃胶囊浮在窗口底部。
- [ ] 亮色/暗色/高对比度/降低透明度四组外观都没有层级塌陷。
- [ ] 满列滚动时没有逐行材质或明显合成开销。
- [ ] Windows 端保持相同结构和操作位置，但使用平台适合的材质。
- [ ] 设计评审能回答：每一块玻璃为什么存在，而不是「因为它是 Liquid Glass」。
- [ ] Plico 作为独立实验分支时，GPUI 稳定主干可正常构建、发布和运行，不受 Plico 影响。
- [ ] Plico 的 shader glass 明确标注为应用内玻璃，不冒充 macOS 原生材质。

## 讨论结论（2026-11-25 方向修正）

- 结论：Windows stable GPUI 保持研发主干；Plico 作为独立实验分支探索 shader-backed glass 对齐 macOS，不进入生产迁移。
- 采纳范围：Max Glass 实验原型中的列卡片、列头、Preview、状态栏、路径栏、选中行、导航项、操作按钮，以及语义 material/elevation/fallback。
- 暂缓项：生产默认切换、完整输入法/无障碍/DPI/打包验收、许可证审查和性能基线；GPUI 主干不受影响。
- 责任人与后续 issue：#168 跟踪实现，#170 跟踪产品与硬门槛讨论。
- 视觉基准截图：`prototypes/plico-shell-windows/reports/regular-light.png`、`clear-light.png`、`regular-dark.png`、`clear-dark.png`、`regular-light-200.png`、`regular-dark-200.png`、`compact-dark.png`、`islands-light.png`、`islands-dark.png`、`opaque-light.png`、`narrow-light.png`、`narrow-dark.png`。
## 进一步讨论：五个决策问题

### 1. 是否把 Plico 保留为 Windows-only 实验外壳？

结论：**是，Plico 作为独立实验分支，GPUI 是稳定研发主干；不进入生产迁移。**

- 原型继续放在 `prototypes/plico-shell-windows/`，作为独立实验分支/独立 crate。
- 不共享生产窗口生命周期，不切换默认外壳。
- 目标是验证 Plico 能否作为 Windows 的 Liquid Glass 实验实现，并尽量对齐 macOS。
- 任一硬门槛未通过时归档为材质与 API 参考；全部通过后再开生产 ADR。

### 2. 如果 Plico 继续，原型是否坚持“功能层玻璃”？

结论：**是，这是不可退让的产品方向。**

- 玻璃只用于顶部导航、浮层、媒体上的临时控件，以及必要的结构层。
- 原型已删除该覆盖限制：文件行、搜索结果、预览内容和状态栏也应用 glass；生产方向仍可单独评估。
- 选中态使用强调色填充、焦点环和形状，不用玻璃容器表达。
- 一个视图只保留一个主要玻璃结构层；不把每个面板都做成玻璃岛。
- 这条规则同时来自 macOS HIG 和 Plico 自身的 backdrop reader 限制。

### 3. Windows 上，Plico 的表现力是否足以抵消 GPUI 的成熟度？

结论：**产品方向是对齐 macOS；Plico 是实验实现，不是迁移承诺。**

Plico 的优势是材质表达力和 wgpu 下的 shader 控制；GPUI 的优势是现有生产集成、窗口生命周期、输入法、无障碍、测试和维护经验。现有稳定 GPUI 外壳不支持 Liquid Glass，因此用 Plico 做独立实验来验证补齐能力的可行性；这不等于从 GPUI 迁移。

Plico 仍是 alpha / 0.1.0，crates 尚未发布，Windows 真机外观、打包身份和输入法验收未完成；完整替换 GPUI 会把“材质实验”升级为“重做 Windows 应用宿主”。

因此当前建议是：

- Plico 作为 Windows 主实现路径，用 shader-backed glass 对齐 macOS。
- GPUI 作为可切换 fallback，直到 Plico 通过硬门槛。
- 通过硬门槛后更新 ADR 和 `manifesto.md`，再把 fallback 切换为默认。

### 4. 进入生产前的硬门槛

| 门槛 | 通过标准 | 当前状态 |
| --- | --- | --- |
| 视觉 | 1920×1080 下 4 列浏览器 + 预览完整；1280 下 3 列可用；无裁切；Regular/Clear、亮/暗、高对比度、降低透明度都有稳定层级 | 原型已稳定输出 4 列 + Preview + 状态栏；Regular/Clear、亮/暗、200% DPI、1280 窄窗口和 opaque fallback 均有截图；高对比度与真实输入法仍待验证 |
| 性能 | 以当前 GPUI 为基线；1920×1080 下滚动/resize p95 ≤ 16.7ms，无 >50ms 长帧；启动和内存回归 ≤10%；无逐行 shader；通过 8 小时 soak | 尚未测量 |
| 输入法 | 中文、日文、韩文输入法在路径、搜索、重命名中支持 composition、候选窗、提交、取消和焦点恢复 | 尚未验证 |
| 无障碍 | Narrator、键盘全导航、焦点顺序、角色/标签、高对比度、Reduce Motion、Reduce Transparency 全部通过 | 尚未验证 |
| DPI | 100% / 125% / 150% / 200% 和混合 DPI 多显示器下无模糊、裁切、错位 | 尚未验证 |
| 打包 | Windows 10/11 x64、ZIP/安装器、签名、更新、单实例、文件关联和 Shell 集成可交付 | 原型只有独立 exe |
| 许可证 | Plico、第三方 shader 和字体/图标许可证兼容；NOTICE 和源码 pin 可审计 | 待法律与依赖审查 |
| 维护 | 固定 commit 可复现构建；上游 API 变化可跟踪；依赖体积、安全响应和补丁路径可接受 | alpha 风险较高 |
| 集成 | 与 GPUI 共存时事件循环、焦点、剪贴板、拖放和窗口状态不互相污染 | 尚未进入集成阶段 |

### 5. 即使不采用 Plico，是否值得映射 material / elevation / fallback 语义？

结论：**值得，而且应该做。**

Plico 最有价值的部分不是某个 shader，而是它把材质拆成了可讨论的语义：

```text
shell.navigation
shell.sidebar
content.base
content.raised
selection.primary
overlay.transient
media.control
```

对应参数包括 material、elevation、clarity、fallback、reduce_motion、reduce_transparency。即使 Plico 最终不采用，也应该把这组语义映射到现有 GPUI 设计 token，并用 Plico 原型作为对照测试夹具。

### 当前决策摘要

- Plico：Windows 独立实验分支；GPUI 是稳定研发主干。
- 原型方向：Max Glass，尽量放大 Plico 的 Liquid Glass 表现；生产方向仍按功能层玻璃评估。
- Windows 生产：stable GPUI 保持主干；Plico 不进入生产。
- 下一步：以 `prototypes/plico-shell-windows/reports/` 的 1920×1080 / 1280×800 / 200% 截图做视觉评审，再跑性能、输入法、无障碍、混合 DPI、打包、许可证和维护门槛。
- 通过全部硬门槛后再开生产 ADR；否则归档为参考实现。

### 2026-11-25 原型审阅结果

- 已用 Plico 离屏 wgpu capture 稳定生成 1920×1080 的 Regular/Clear、亮/暗、200% DPI、Compact、连续导航带、多玻璃岛、opaque fallback 和 1280×800 窄窗口截图。
- 首屏能同时看到侧边栏、连续导航带、4 列文件浏览、选中行、Preview 和底部状态栏；1280 宽窗口降为 3 列。
- Max Glass 原型中列卡片、列头、Preview、状态栏、路径栏、选中行、导航项和操作按钮都使用 glass；生产是否采用仍待硬门槛。
- Regular 与 Clear 的差异、暗色层级和 opaque fallback 已可审阅；高对比度、真实输入法、Narrator、混合 DPI 和性能仍需独立验收。
- 结论：Plico 的 shader-backed glass 表现力足以支撑继续做 Windows 独立实验，但尚不足以支持生产切换或 GPUI 迁移。下一步应保持 stable GPUI 主干不变，补齐硬门槛并开生产 ADR 讨论。

### 实现校正：玻璃表现偏弱的第一根因

本轮对照发现，Plico 的 `Layout` 是 consuming builder，没有 `Drop` 自动提交；childless 的背景层必须显式 `.end()` 或 `.children(...)`。原型最初把品牌光斑和预览线条写成 `column(...).background(...);`，这些节点没有进入声明树，导致玻璃只能采样近乎纯色的底图，看起来像平涂。

补齐 `.end()` 后，Plico 的 `LiquidGlass` 已能稳定显示 backdrop blur、tint、rim 和连续圆角；独立 `glass-bench-regular.png` 进一步证明底层 wgpu 材质具备明显的折射/模糊表现。因此当前问题首先是原型实现错误，不是 Plico 只有平涂能力。

这不改变生产结论：Plico 仍是实验外壳，stable GPUI 仍是生产主干；但它意味着后续视觉评审应基于修正后的背景层和材质参数，而不是之前的平涂截图。

## 历史教训：玻璃看起来像平涂，不一定是框架能力不足

### 症状

Plico 原型首轮截图中，侧边栏、导航带和 Preview 浮动控件看起来只是普通浅色面板；Regular / Clear 差异很弱，背景光斑没有进入玻璃采样，整体更像“半透明皮肤”而不是 Liquid Glass。

### 根因

Plico 的 `Layout` 是 consuming builder，没有 `Drop` 自动提交。childless 的背景层写成：

```rust
column(cx).background(color);
```

不会进入声明树，必须显式消费：

```rust
column(cx).background(color).end();
```

未提交的背景光斑使 `LiquidGlass` 只能采样近乎纯色的底图。材质 shader 本身没有失效；失效的是它前面的场景内容。

### 为什么容易漏掉

- Rust 编译器不会把“未消费的 builder”报成错误；
- 离屏 capture 仍然能成功输出 PNG，截图看起来“像是一个正常界面”；
- 玻璃参数本身较克制时，平涂和轻玻璃很难仅凭肉眼区分；
- 容易把“没有视觉变化”误判为框架只有平涂能力，而不是背景声明缺失。

### 修复与验证

- 所有 childless 背景层显式 `.end()`；
- 增加高对比背景的独立 `glass-bench-regular.png`，确认 backdrop blur、tint、rim 和连续圆角实际生效；
- 重新生成 Regular / Clear、亮 / 暗、200% DPI、islands、opaque fallback 和窄窗口截图；
- 在 README 中记录 consuming builder 的约束。

### 后续防线

1. 任何 childless `row` / `column` / `grid` 都必须显式 `.end()` 或 `.children(...)`。
2. 玻璃视觉回归必须使用高对比背景，不能只用浅色纯底。
3. 至少保留一张“单玻璃面板 + 高对比背景”的隔离基准图，避免把布局问题误判为材质能力。
4. 评审时先问“背景是否进入场景”，再问“材质参数是否足够强”。
5. 不因为一次平涂结果就得出 Plico 只能做平涂的结论；也不因为 shader 能出效果就跳过生产硬门槛。

### 结论

这次问题的第一根因是实现层的声明树遗漏，不是 Plico 底层只有平涂能力。Plico 的 shader-backed glass 能力已通过隔离 bench 验证；stable GPUI 仍是生产主干，Plico 仍是独立实验分支。
