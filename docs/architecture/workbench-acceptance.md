# Kite Workbench 双平台验收

- 状态：#252 验收记录
- 首轮验收日期：2026-12-01
- macOS 复验基线：`aeca8af54dffa3e3d153ec44f95f30ea9a34c804`（PR #260 merge commit）
- 权威规范：[Workbench 架构](workbench.md)
- 范围：Files / Git / Documents 三模式、会话 v2、文档路由与生命周期

本文记录当前基线的验收结论，不替代架构规范。状态定义：

- **PASS**：既有自动化与 macOS 真机行为均支持该结论。
- **PARTIAL**：主路径可用，但存在明确验收缺口。
- **FAIL**：源码或真机行为与验收条件直接冲突。
- **UNVERIFIED**：本轮没有足够证据，不能签收。

## 总体结论

**Windows 本轮维持 PASS。macOS 构建成功，但功能、视觉与生命周期验收未通过，因此 #252 不可关闭。**

macOS 侧已验证可构建、可启动，并完成 Files / Git / Documents 三模式、Markdown 编辑、dirty 标记、单文档关闭确认、Git 内嵌与弹出、外部修改保存保护的实机取证。当前仍存在发布阻断：

1. 隐藏工作区会继续接收键盘输入。实测在 Git 模式键入字符，修改了隐藏的 Markdown 文档。
2. Files 的文件打开入口绕过 Workbench Documents。实测双击 Markdown 启动了 GenOffice；从 Files 打开 XMind 启动了外部 Xmind。
3. macOS Git 弹出窗口没有共享内嵌 Git 的 branch scope、提交选择或 Log/Graph 状态。
4. 主窗口关闭与 `Command+Q` 没有全局 dirty 保护；单文档关闭保护不能替代窗口级保护。
5. Markdown 保存冲突只显示状态文本，没有“重新加载 / 保留当前内容 / 另存为”恢复交互；内嵌 XMind 没有启动外部修改轮询。
6. `apps/macos/verify.sh` 在当前稳定 Rust 上确定性 Clippy 失败，12 项 macOS smoke 和最终 release build 未由该脚本完成；`build.sh` 单独执行成功。

## 证据状态

| 范围 | 状态 | 证据与边界 |
|---|---|---|
| Core Workbench 模型 | PASS | `workbench::tests` 5/5；固定三模式、文档去重、活动文档和相邻关闭规则通过 |
| EditorRegistry 内置路由 | PASS | `document::tests` 6/6；扩展名、MIME、内容探测和 ExternalOpen 通过 |
| Provider 动态注册 | FAIL / GAP | `EditorRegistry` 只有 `builtin()` 和查询方法，没有公开运行时注册 API |
| 会话 v1 -> v2 常规迁移 | PASS | `session::tests` 10/10；常规迁移、损坏备份和 v2 round-trip 通过 |
| 会话边界 | FAIL | v1 重复活动页签会重映射到错误存活页签；另存为后 `document_id` 与路径身份冲突 |
| macOS release app build | PASS | `bash apps/macos/build.sh` 成功生成 `apps/macos/build/Kite.app` |
| `apps/macos/verify.sh` | FAIL | `cargo clippy -- -D warnings` 28 个 error，脚本在 smoke / release build 前退出 |
| macOS Workbench 实机 | PARTIAL | 三模式、Documents、Git 内嵌与弹出均有截图；见下方阻断项 |
| 窗口级 dirty 保护 | FAIL | 源码无 `windowShouldClose` / `applicationShouldTerminate` 的 Workbench dirty 汇总路径 |
| 可访问性语义 | FAIL | 模式控件在 AX 中暴露为普通按钮，不是 tab/tablist；文档 tab 标签不含 dirty/readonly |

## 平台功能矩阵

| 能力 | Windows | macOS | 验收结论 |
|---|---|---|---|
| 固定三模式 | PASS | PASS（视觉/AX） | Files / Git / Documents 固定显示且不可关闭 |
| 模式上下文条 | PASS | FAIL | 实机上下文条位于窗口底部，规范要求位于模式页签下第一行 |
| 模式切换保留状态 | PASS | PARTIAL | dirty 文档与 Git branch scope 可保留；隐藏工作区仍获得键盘焦点 |
| Files 工作区 | PASS | PASS（视觉） | 分栏、侧栏、预览和路径导航正常；但文件打开绕过 Documents |
| Git 内嵌工作区 | PASS | PASS（视觉） | Changes & Diff、Log/Graph、branch scope 和提交图可显示 |
| Git 弹出窗口 | PASS（Changes/Diff） | FAIL | 弹出窗口存在，但不共享 branch scope、选中提交、Log/Graph 状态或布局 |
| Documents 工作区 | PASS | PASS（基础） | Markdown / XMind 文档 tab、dirty 点和单 tab 关闭确认正常 |
| 文档恢复 | PASS | PARTIAL | 模式、路径、Provider 和活动文档可恢复；Git scope、选中提交、diff 和 `view_state` 未持久化 |
| Markdown Provider | PASS | PARTIAL | 编辑、实时预览、保存、dirty 与关闭确认可用；外部修改恢复交互与终止保护缺失 |
| XMind Provider | PARTIAL | PARTIAL | Workbench 内可嵌入；但 Files/系统打开仍走旧独立窗口，内嵌外部修改轮询未启动 |
| DOCX/XLSX | ExternalOpen | ExternalOpen（源码） | 路由表声明外部打开，本轮未启动 Word/Excel 做破坏性写回验证 |
| 未知格式 | ExternalOpen | ExternalOpen（源码） | 不创建 Kite 文档 tab |
| 窗口关闭保护 | PASS（Windows 流程） | FAIL | macOS 主窗口关闭与退出不枚举 dirty 文档 |
| 可访问性 | PASS | FAIL | 缺少 tab/tablist 语义、稳定 identifier 和 dirty/readonly AX 标签 |

## macOS 真机证据

验收环境：

| 项目 | 值 |
|---|---|
| macOS | 27.0.1（26A434） |
| 架构 | arm64 |
| Xcode | 27.2（27B52） |
| Swift | 6.4.2 |
| Rust | 1.99.1 |
| 基线 | `aeca8af54dffa3e3d153ec44f95f30ea9a34c804` |

截图存放于 `docs/images/acceptance/workbench-macos-20261201/`。

实机启动边界：合并代码会在 `KiteContextMenuView.init` 中同步调用 `loadVcsMenuSnapshot`，即使菜单未打开也会触发 VCS 子进程。当前环境中原生 `git rev-parse` 在 LaunchServices 子进程里阻塞于 `getcwd`，导致主窗口迟迟无法出现；验收时使用固定工作目录的原生 git wrapper 才进入 UI。该同步初始化本身应视为启动性能缺陷，不能用验收 wrapper 掩盖。

### Files

![macOS Files 工作区](../images/acceptance/workbench-macos-20261201/files.jpg)

- 三模式、Files 内部 chrome、侧栏、分栏和预览正常。
- 模式行视觉清楚，但底部 context bar 不能满足规范。
- 实测从 Files 双击 `workbench-notes.md` 启动了 GenOffice，而不是 Workbench Documents。
- 实测从 Files 打开 `.xmind` 启动了外部 Xmind，而不是 Workbench Documents。

### Documents dirty 与关闭保护

![macOS Documents dirty 状态](../images/acceptance/workbench-macos-20261201/documents-dirty.jpg)

![macOS 单文档关闭确认](../images/acceptance/workbench-macos-20261201/documents-close-dialog.jpg)

- Markdown 源码编辑与实时预览正常。
- dirty 状态、文档 tab 圆点、状态栏“未保存”和窗口内 Close/Save/Don't Save/Cancel 正常。
- 单文档关闭保护不代表窗口级保护；退出应用与关闭主窗口仍需独立验收。

### 外部修改冲突

![macOS Markdown 外部修改保存保护](../images/acceptance/workbench-macos-20261201/documents-external-conflict.jpg)

- 本地编辑后从终端改写同一文件，`Command+S` 被拒绝覆盖。
- dirty 状态保留，状态栏显示“文件已在 Kite 外被修改。请重新打开后再保存。”
- 但只有文本提示，没有规范要求的重新加载、保留当前内容或另存为操作，也没有可恢复的选择对话框。

### Git 内嵌与弹出

![macOS Git 内嵌工作区](../images/acceptance/workbench-macos-20261201/git.jpg)

![macOS Git 弹出窗口](../images/acceptance/workbench-macos-20261201/git-popout.jpg)

- 使用真实仓库验证：内嵌 Git 显示 branch scope、提交图和 400 个提交历史。
- Files / Git 切换后 `分支 · main` scope 保持。
- 弹出窗口可打开，但只承载 Changes & Diff；没有 branch scope、选中提交、Log/Graph 状态。
- 这证明弹出宿主和主 Workbench 没有共享完整 `GitWorkspaceModel`。

## Core 与构建结果

### Core 测试

```bash
export PATH=/Users/wyz/.rustup/toolchains/stable-aarch64-apple-darwin/bin:$PATH
cargo test --locked --lib
```

- 第二轮完整结果：**487 passed / 0 failed / 8 ignored**。
- 聚焦结果：
  - `workbench::tests::`：5 passed。
  - `document::tests::`：6 passed（排除同名前缀的 mindmap tests）。
  - `session::tests::`：10 passed（排除 mindmap tests）。
  - `text_editor::tests::`：9 passed。
- 第一轮完整执行曾出现 5 个 Content Search 时序失败，状态停在 `Idle / indexed_files: 0`；单独复跑通过，需继续消除固定 8 秒等待的时序脆弱性。
- 两个额外探针复现了：
  - 另存为后仍保留旧 `document_id`，重新打开源文件会被错误去重。
  - v1 session `[one, one, two]`、`active_tab=1` 时迁移为 `[one, two]`，活动 tab 错误落到 `two`。

### macOS 构建

```bash
export PATH=/Users/wyz/.rustup/toolchains/stable-aarch64-apple-darwin/bin:$PATH
bash apps/macos/build.sh
```

- release app 构建成功。
- 构建期间出现 `rust-objcopy` 找不到 `libLLVM.dylib` 的 non-fatal warning；最终 app 生成并完成 ad-hoc codesign。
- `verify.sh` 未能完成：
  - `cargo fmt` 通过。
  - Core tests 第二轮通过。
  - Clippy 确定性失败 28 项，分布为 `result_large_err` 22、`needless_option_as_deref` 3、`chunks_exact_to_as_chunks` 1、`unnecessary_lazy_evaluations` 1、`if_same_then_else` 1。
  - 由于 `set -euo pipefail`，12 项 macOS smoke 与脚本内 release build 未执行。
  - 相关位置包括 `src/files_capability.rs`、`src/archive_capability.rs`、`src/core_api.rs`。

当前 CI 未覆盖该本地 `verify.sh` 门禁，因此“合并前 CI 通过”不能替代 macOS 本地验收。

## 发布阻断项与 Issue 映射

### #245 Core

- `EditorRegistry` 没有运行时 Provider 注册 API。
- `WorkbenchTab` 没有显式项目上下文、仓库、scope 或图标模型。
- 另存为后的 `document_id` 没有重算，路径身份与实例身份冲突。
- v1 重复活动页签迁移存在错误重映射。

### #246 / #248 Shell 与交互

- 上下文条在底部，字段只有模式、`model.currentPath` 和 `Workbench v2`。
- 模式控件 AX role 是按钮，不是 tab/tablist；文档 tab 不含 dirty/readonly AX 标签。
- 模式与文档隐藏后没有显式 resign first responder。实测 Git 模式键入字符修改了隐藏 Markdown。
- 顶层内容使用常驻 ZStack，所谓惰性加载会提前创建 Git/Documents。

### #249 Git

- 内嵌 Git 可显示真实 scope 和历史。
- 弹出 Git 只承载 Changes/Diff，没有共享 branch scope、选中提交、Log/Graph 状态或布局。
- v2 session DTO 没有 Git scope、selected commit 或 selected diff path。

### #250 Markdown

- Files、工具栏、预览和系统 Open with 仍走 `NSWorkspace.open`，不进入 Workbench Documents。
- 主窗口关闭与 `Command+Q` 没有 dirty 汇总保护。
- 外部修改能阻止覆盖并保留 dirty，但缺少三选一恢复交互。
- Save As 不检查目标是否已被同窗口另一个 tab 打开，可产生重复路径实例。

### #251 Mindmap / Office 边界

- `.xmind` 可以由 Documents `+` 路径嵌入，但 Files 与系统打开仍进入旧独立窗口，形成双轨。
- 内嵌 `MindmapEditorModel` 没有启动窗口控制器中的 1.25 秒外部修改轮询。
- 内嵌 Mindmap 头部的“打开”和“另存为”仍调用旧窗口全局路由，可能 no-op 或作用到错误窗口。
- DOCX/XLSX 的外部打开能力声明与 Core 路由一致，但未做真实 Office round-trip 验证。

### #252 双平台验收

在以下条件修复并有 macOS 留证前，不关闭 #244–#252：

1. dirty Markdown 在主窗口关闭和 `Command+Q` 时被统一拦截。
2. Files/系统打开 Markdown、XMind 进入 Workbench Documents。
3. Git 弹出与内嵌共享同一 scope、selected commit、diff 和 Log/Graph 状态。
4. Save As 阻止或合并同路径文档实例。
5. Markdown 外部修改提供重新加载/保留/另存为；内嵌 Xmind 启动外部修改监控。
6. 模式与文档切换显式管理 first responder。
7. 模式 tab 和文档 tab 暴露正确的 AX role/label/dirty/readonly。
8. 上下文条移到规范位置并显示项目、仓库、分支、scope 和当前文档。
9. 旧 `KiteMindmapOpenDocuments.v1` 双轨完成迁移或隔离。
10. `verify.sh` 在当前锁定工具链下通过，并接入 macOS CI。

## 当前状态

- Windows：PASS。
- macOS：**FAIL**（基础能力可运行，发布验收未通过）。
- #244–#252：继续 OPEN。
