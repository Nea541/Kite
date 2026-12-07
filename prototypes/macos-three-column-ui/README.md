# Kite macOS 三栏 UI 重构 Demo · Review Build 15

这是 `docs/design/macos-ui-refactor-rfc.md` 的静态交互原型，关联讨论：<https://github.com/wyz541/Kite/discussions/354>。

## 运行

```bash
cd prototypes/macos-three-column-ui
python3 -m http.server 8777 --bind 127.0.0.1
```

打开 <http://127.0.0.1:8777/>。

单文件、无外部依赖，也可以直接双击 `index.html` 打开。

## 查询参数

- `?theme=light`：浅色外观
- `?glass=off`：不透明材质降级
- `?annotate=1`：显示三栏、胶囊、岛与画布标注
- `?window=gitWindow`：启动后打开 Git 窗口
- `?window=documentWindow`：启动后打开 Document 窗口
- `?window=mindmapWindow`：启动后打开 Mindmap 窗口

## 覆盖的交互

- 三栏主从：Sidebar / Content / Inspector。
- Toolbar 上方的独立文件标签页栏：新建、切换、关闭，并为每个标签页保留独立目录、搜索和选中文件。
- Sidebar 暂存架：跨目录收集文件，支持拖放、快捷键加入、批量复制/移动/清空。
- 三种视图模式：详细信息树图、Kite 分栏、大图标网格。
- 分栏模式最后一列支持列内详细信息，可展开/收起名称、修改日期、类型和大小。
- 分栏视图支持 `Shift + 滚轮` 横向滑动，并在状态栏显示操作提示。
- 详细信息排序：名称、修改日期、类型、大小、创建日期、扩展名、属性，支持递增/递减。
- 分组：按类型、大小、修改日期、扩展名分组；组内继续应用当前排序，组头可折叠。
- Agent 对话：按当前路径创建会话，检查器与独立窗口共享同一状态。
- Agent 独立窗口采用“磁盘/目录导航 + 当前文件夹会话列表 + Chat 工作区”的三栏结构。
- 对象化右键菜单：目录、磁盘、文件分别使用不同动作结构；目录空白处右键明确显示“文件夹背景”作用域，并提供新建、粘贴、排序、分组，与已选文件菜单的打开、预览、编辑动作形成区分。右键不改变当前视觉选择；未选中项显示“命中文件/不改变选择”。交互细则见 [macOS 右键菜单交互规范](../../docs/design/macos-context-menu-ux.md)。另外覆盖目录工作区与 Agent 目录导航。
- 独立目录属性窗口：Nested Treemap、低认知文件类型分类（代码与构建、图片、文档、压缩包、应用程序、音频、其他）、紧凑 Selection 数据账本、微图表、Worth a Look 和可释放空间分析。
- Treemap 支持两种布局：默认 squarified 块状堆叠，以及共享统一 Y 轴容量刻度的类型列堆叠。
- Treemap 支持指针位置滚轮分层缩放：上滚放大所在范围，下滚返回上级；并提供缩放百分比和层级状态。
- Agent 能力：流式回答、停止、重新生成、编辑提问、复制、附件上下文、思考/搜索开关、模型切换和多会话。
- Agent 为静态交互模拟，不连接真实 API。
- Agent 独立窗口受视口约束，消息区内部滚动，不产生页面级溢出滚动。
- 紧凑密度：统一压缩窗口 chrome、侧栏、文件行、Inspector、暂存架和编辑器间距。
- Sidebar 显示用户、各个本地磁盘和网络盘，并显示占用比例与容量提示；底部只保留设置按钮。
- 路径合并到 Content 头部；项目数、选择数、可用空间和 Git 状态只在底部状态栏显示。
- 侧栏导航、文件选择、搜索筛选、列表与网格切换。
- Inspector 的 Preview / Details / Agent 模式。
- 路径胶囊、导航岛、动作岛和打开方式浮层。
- Git、Document、Mindmap 三个独立窗口的打开、聚焦、拖动、缩放和关闭。
- 文件双击路由：Markdown 进入 Document，`.xmind` 进入 Mindmap。
- 命令面板与键盘快捷键。
- 浅色/深色、玻璃/不透明、布局标注和 Reduce Motion 降级。
- 右键文件菜单与 Demo 提示。

## 快捷键

| 快捷键 | 动作 |
|---|---|
| `Command/Ctrl + K` | 打开/关闭命令面板 |
| `Command/Ctrl + Shift + A` | 把当前选择加入暂存架 |
| `Command/Ctrl + Option + A` | 打开 Agent 独立窗口 |
| `Command/Ctrl + T` | 新建文件标签页 |
| `Command/Ctrl + W` | 关闭当前文件标签页 |
| `Control + Tab` | 切换到下一个文件标签页 |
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

- 不连接真实文件系统、Git 仓库或 XMind 文件。
- 不实现真实保存、未保存确认、外部修改检测或窗口恢复。
- 展示的是信息架构和交互路由，不是 SwiftUI 生产实现。
- macOS 26 玻璃材质为 CSS 近似，不等同于 SwiftUI `GlassEffectContainer` 的系统效果。
- 正式实现仍需 SwiftUI 真机、VoiceOver、IME、Quick Look、拖放与性能验收。

## 预览

- `preview-main.png`：主窗口
- `preview-shelf.png`：跨标签页暂存架
- `preview-details.png`：详细信息树图
- `preview-columns.png`：Kite 分栏视图
- `preview-icons.png`：大图标视图
- `preview-sort-menu.png`：排序方式菜单
- `preview-grouping.png`：分组与组内排序交集
- `preview-agent-inspector.png`：检查器内嵌 Agent 对话
- `preview-agent-window.png`：Agent 独立窗口与路径会话
- `preview-context-directory.png`：目录右键菜单
- `preview-context-disk.png`：磁盘右键菜单
- `preview-context-file.png`：文件右键菜单
- `preview-context-workspace.png`：目录详情工作区右键菜单
- `preview-context-agent-nav.png`：Agent 目录导航右键菜单
- `preview-directory-properties.png`：目录属性块状 Nested Treemap
- `preview-directory-properties-columns.png`：目录属性类型列模式
- `preview-directory-properties-zoom.png`：指针滚轮下钻后的分层预览
- `preview-git.png`：Git 独立窗口
- `preview-document.png`：Document 独立窗口
- `preview-mindmap.png`：Mindmap 独立窗口
- `preview-command-palette.png`：命令面板
- `preview-main-light.png`：浅色主窗口
- `preview-layout-annotations.png`：布局标注
- `preview-sidebar-collapsed.png`：Sidebar 收起状态
