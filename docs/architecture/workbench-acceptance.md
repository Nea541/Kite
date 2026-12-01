# Kite Workbench 双平台验收

- 状态：#252 验收记录
- 验收日期：2026-12-01
- 集成基线：`e7bc89b`（Core）、`71f9ec9`（Windows）、`7ca6b3d`（macOS）、`33965d6`（合并）
- 权威规范：[Workbench 架构](workbench.md)
- 范围：Files / Git / Documents 三模式、会话 v2、文档路由与生命周期

本文记录当前集成分支的验收结论，不替代架构规范。状态定义如下：

- **PASS**：本轮 Windows 验收通过，且实现路径与本表一致。
- **PENDING**：源码已合入，但尚未完成 macOS 26 / Xcode 工具链、CI 编译或运行时验收。
- **ExternalOpen**：Kite 不接管内容，直接交给系统默认程序。

## 总体结论

**Windows 本轮验收通过。** 主窗口已收敛为固定三项 Workbench 模式；Files 保留既有目录页签；Git 内嵌工作区可弹出并共享 Changes/Diff 客户端状态；Documents 承载 Markdown、文本、图片和 XMind 文档页签；DOCX/XLSX 与未知格式降级到系统程序。会话 v1 到 v2 的迁移、去重、上限和损坏保护在 Core 中已有测试。

**macOS 状态为 PENDING。** 对应 Shell、Documents、Git 承载视图和文档路由源码已经合入，但当前集成环境没有 macOS 26 / Xcode 工具链，也没有本工作树对应的 macOS CI 或实机记录。因此本文不声称 macOS 编译通过、运行通过或视觉验收通过。

## 证据状态

| 范围 | 状态 | 证据与边界 |
|---|---|---|
| Core Workbench 模型 | PASS | `src/workbench.rs`：稳定模式 ID、文档去重、活动页签、关闭相邻页签规则 |
| EditorProvider 路由 | PASS | `src/document.rs`：扩展名、MIME、内容探测、未知格式兜底 |
| 会话 v1 -> v2 | PASS | `src/session.rs` 单元测试覆盖迁移、活动页签重映射、Git 视图保留、重复路径和上限 |
| Windows Workbench Shell | PASS | `src/tabs.rs`：三模式、上下文条、模式切换、窗口关闭持久化 |
| Windows Documents | PASS | `src/documents_workspace.rs`：文档页签、脏状态关闭提示、保存事件 |
| Windows Git 嵌入/弹出 | PASS | `src/git_workspace.rs`、`src/git_client_window.rs`：仓库实例复用、共享 Changes/Diff 实体 |
| macOS Workbench 源码 | PENDING | `KiteWorkbenchShell.swift` 等已合入；未执行 `swiftc` 编译、CI 或实机生命周期验收 |
| macOS Documents / Git | PENDING | 源码路径存在；共享模型、关闭窗口和外部修改行为尚未完成运行时确认 |

## 平台功能矩阵

| 能力 | Windows | macOS | 验收要点 |
|---|---|---|---|
| 固定三模式 | PASS | PENDING | Files / Git / Documents 顺序固定，模式页签不可关闭 |
| 模式上下文条 | PASS | PENDING | 显示当前模式与路径/仓库/文档摘要 |
| 模式切换保留状态 | PASS | PENDING | 切换只改变可见性；Files 目录页签、Documents 视图、Git scope 不重建 |
| Files 工作区 | PASS | PENDING | 保留既有目录页签、分栏导航和预览入口；内部页签独立于模式页签 |
| Git 内嵌工作区 | PASS | PENDING | Changes / Diff / Log / Graph 入口按仓库复用 |
| Git 弹出窗口 | PASS（Changes/Diff） | PENDING | Windows 弹出宿主与内嵌宿主共享 `GitClientWindow` 实体；Log/Graph 状态保持在嵌入工作区 |
| Documents 工作区 | PASS | PENDING | 文档页签常驻，提供空状态、脏标记和关闭入口 |
| 文档恢复 | PASS | PENDING | v2 恢复模式、目录页签、文档页签和 Git 布局 |
| 未识别格式 | PASS | PENDING | 不创建 Kite 文档页签，交给系统默认程序 |
| 文档关闭保护 | PASS（单页签） | PENDING | 脏文档提示“继续编辑 / 放弃修改 / 保存并关闭” |
| 工作区关闭保护 | PASS（Windows 流程） | PENDING | 窗口关闭时先处理脏文档；需完成 macOS 终止流程验收 |

Windows 的键盘入口当前为 `Ctrl+Shift+1/2/3` 切换模式；macOS 菜单为 `Command+1/2/3`。两者均复用文档级 `Ctrl+S` / `Command+S`、`Ctrl+W` / `Command+W` 等既有保存和页签命令。

## Markdown / Mindmap / DOCX / XLSX 路由

| Provider | 扩展名 | 核心能力 | Windows | macOS | 状态 |
|---|---|---|---|---|---|
| `markdown` | `.md` `.markdown` `.mdx` `.mk` | BasicEdit，8 MiB 上限 | `PreviewWindow` 内嵌编辑与实时预览 | `TextEditorWindowView` 内嵌编辑与实时预览 | Windows PASS；macOS PENDING |
| `xmind` | `.xmind`（验收范围） | LosslessEdit | `MindmapWindow` 内嵌，写穿式保存 | `KiteMindmapEditorView` 内嵌，自动保存 | Windows PASS；macOS PENDING |
| `docx` | `.docx` | ExternalOpen | 系统默认程序打开，不创建页签 | `NSWorkspace` 打开，不创建页签 | Windows PASS；macOS PENDING |
| `xlsx` | `.xlsx` | ExternalOpen | 系统默认程序打开，不创建页签 | `NSWorkspace` 打开，不创建页签 | Windows PASS；macOS PENDING |
| `external` | 未命中格式 | ExternalOpen | 系统默认程序打开 | 系统默认程序打开 | Windows PASS；macOS PENDING |

路由规则：

1. Core `EditorRegistry` 先按最长扩展名匹配，再尝试 MIME 和最多 4 KiB 的内容探测，最后回退到 `external`。
2. Windows `DocumentsWorkspace` 只把 `markdown`、`text`、`image` 和 `xmind` 创建为页签；其余 Provider 直接外部打开。
3. macOS `KiteWorkbenchDocumentRoute` 只把 `markdown`/`text` 映射到文本编辑器、`xmind` 映射到 Mindmap；其余格式外部打开。
4. DOCX/XLSX 当前不承诺应用内编辑、完整渲染或 round-trip 保真。
5. 同一路径重复打开只激活已有文档页签，不创建副本。

## Git 嵌入与弹出

### Windows

- 每个窗口以规范化仓库根为键维护一个 `GitWorkspace`；重复进入同一仓库激活已有实例。
- `GitWorkspace` 同时持有 Changes/Diff 客户端实体和 Log/Graph 历史实体；模式切换不重建。
- “弹出”视图复用同一 `Entity<GitClientWindow>`，不复制变更列表、Diff 缓存或控制台状态。
- 弹出窗口按仓库登记句柄，重复打开优先激活已有窗口。
- Git 布局、控制台状态和最近视图通过 `GitClientWindowSessionDto` 写回会话。

### macOS

- `KiteGitWorkspace` 已内嵌 Changes/Diff 与 Git Log 两个承载视图。
- 现有“打开 Git 客户端”菜单仍进入独立 `KiteGitClientWindowController` 路径。
- Workbench 内嵌 Git 与独立 Git 客户端是否共享同一状态对象尚未完成编译和运行时确认，因此本项为 PENDING；不得据此宣称 macOS 弹出 Git 已完成模型共享验收。
- 会话中的 `popped_out` / `popout_frame` 尚未成为当前 DTO 字段，弹出窗口 frame 恢复不在本轮已验证范围。

## Workbench 会话 v1 -> v2

当前 v2 文件使用 `schema_version = 2`，并保留：

- `tabs` / `active_tab`：Files 工作区目录页签兼容字段。
- `workbench_tabs` / `active_workbench_tab`：Files、Git、Documents 三模式及 Documents 文档页签。
- `git_client_windows`：Git 布局、控制台状态和最近视图兼容字段。

迁移与校验行为：

| 场景 | 行为 | 状态 |
|---|---|---|
| v1 读取 | 新建固定三模式；Files 页签原序迁移；活动模式回到 Files；Documents 为空 | PASS |
| v1 Git 窗口 | 转为 Git 客户端布局；`details` 归一为 `log`，`diff` 保持 `diff` | PASS |
| v1 活动页签 | 过滤无效路径后按新索引重映射 | PASS |
| v2 恢复 | 恢复活动模式、Files 页签、Documents 页签和 Git 布局 | PASS（Windows） / PENDING（macOS） |
| 重复路径 | 同一窗口内按规范化路径去重，保留第一个 | PASS |
| 越界页签 | 活动页签夹取到有效范围 | PASS |
| 未知版本 | 不加载、不覆盖原文件 | PASS |
| 损坏 JSON | 尝试 `.json.bak`；仍失败时以默认工作区启动，不覆盖原文件 | PASS |
| 保存 | 临时文件 + 原子替换，失败不破坏当前运行状态 | PASS |

未纳入本轮已验证范围：

- macOS 旧 `KiteMindmapOpenDocuments.v1` UserDefaults 文档并入 v2 的迁移步骤。
- v2 弹出 Git 窗口的 `popped_out` 标记与 frame 恢复。
- 多窗口 Workbench 的完整端到端恢复矩阵。

## Dirty / Save / Close

| 事件 | Windows | macOS | 状态 |
|---|---|---|---|
| dirty 来源 | Markdown/文本由 `PreviewWindow` 缓冲区判断；XMind 写穿式编辑后保持 clean | 文本由 `TextEditorDocumentModel.isDirty`；XMind `hasUnsavedChanges` 主要表示内联编辑 | Windows PASS；macOS PENDING |
| 保存 | 文本调用 `TextDocument::save`，使用 `expected_sha256`；失败保留缓冲区和 dirty | 文本调用 `saveTextDocument` 并传 `expectedSha256`；XMind 调用原子保存 | Windows PASS；macOS PENDING |
| dirty 页签标记 | Documents 页签和窗口标题显示 `●` | Documents 页签显示脏点，文本编辑区显示“未保存” | Windows PASS；macOS PENDING |
| 另存为 | Documents 统一 `Ctrl+Shift+S`；保留当前 Provider/扩展名，拒绝覆盖已打开目标，文本与 XMind 均支持 | 文本与 XMind 有 Save As 路径 | Windows PASS；macOS PENDING |
| 关闭单个 dirty 文档 | 弹窗提供继续编辑、放弃修改、保存并关闭；保存失败保持 dirty | Workbench 文档页签提供 Save / Don't Save / Cancel | Windows PASS；macOS PENDING |
| 关闭窗口 | 先尝试关闭首个 dirty 文档；逐项处理后重新执行窗口关闭 | 尚未验证应用终止时是否覆盖全部 Workbench dirty 文档 | Windows PASS（流程存在）；macOS PENDING |
| DOCX/XLSX 关闭 | 由外部应用负责 | 由外部应用负责 | PASS（路由边界） |

## 外部修改

当前实现的共同安全线是：保存前重新计算文件内容哈希，与最近一次成功加载/保存的基线比较；不一致时拒绝覆盖。

| Provider | Windows | macOS | 验收结论 |
|---|---|---|---|
| Markdown / 文本 | 保存时哈希冲突检测；冲突对话框支持重新加载、覆盖磁盘或保留当前修改；不承诺统一实时 watcher、自动重载或常驻横幅 | 保存时哈希冲突检测；未发现 Workbench 内统一实时重载路径 | Windows PASS（保存保护与冲突恢复）；实时监听为残留 |
| XMind | 写穿式保存使用源 SHA-256；外部变化时拒绝覆盖 | 模型支持外部变化检测与“重新载入”横幅；但 Workbench 内嵌视图的定时检查仍需运行验证 | Windows PASS（保存保护）；macOS PENDING |
| DOCX/XLSX | 不接管内容，不适用文档缓冲区外部修改检测 | 同左 | 路由层 PASS |
| 删除/移动 | 现有文档视图加载失败时提示错误；统一 `Missing` 状态机尚未完整落地 | 恢复时跳过不存在文档；统一 `Missing` 状态机尚未完整落地 | 残留 |

## 测试命令

以下命令用于复验当前分支。2026-12-01 Windows 验证结果：`cargo fmt --check` 通过；Windows UI 单测 100 passed / 0 failed / 4 ignored；Core 聚焦测试 `document` 9、`session` 12、`workbench` 5 全部通过。macOS 结果仍以 CI 与 `verify.sh` 为准。

### Core / Windows

```powershell
cargo fmt --all -- --check
cargo test --locked --lib
cargo test --locked --features windows-ui
cargo clippy --locked --all-targets --features windows-ui -- -D warnings
```

聚焦 Workbench 验收：

```powershell
cargo test --locked --lib workbench
cargo test --locked --lib document
cargo test --locked --lib session
```

仓库完整的 Windows CI 入口还包括：

```powershell
cargo clippy --locked --all-targets --features windows-ui,agent-fixture,mindmap-acceptance -- -D warnings
```

### macOS

需要 macOS 26 / Xcode 26 与 Xcode Command Line Tools：

```bash
bash apps/macos/verify.sh
```

只做应用构建：

```bash
bash apps/macos/build.sh
```

`verify.sh` 覆盖 Rust 格式与测试、macOS Swift smoke tests、Mindmap 生命周期 smoke 和最终 `Kite.app` 构建。其通过结果尚未在本工作树中取得。

### 文档检查

```bash
git diff --check
```

## 已知残留

1. macOS Workbench Shell、Documents、Git 模型共享、窗口关闭和实机可访问性仍待 macOS 工具链/CI 验收。
2. Windows Markdown/文本当前是保存时冲突保护与冲突恢复，不是统一的外部修改 watcher、自动重载或常驻横幅。
3. 关闭多份 dirty 文档时需要逐项处理后再关闭窗口。
4. macOS Workbench 内嵌 Git 与独立 Git 窗口的共享模型、以及旧 XMind 会话迁移尚未完成验证。
5. 统一 `Missing`、只读叠加状态和保存失败可重试 UI 尚未覆盖所有 Provider；发布说明不得声称完整文档状态机已落地。
