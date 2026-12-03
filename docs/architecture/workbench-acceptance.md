# Kite Workbench 双平台验收

- 状态：#252 验收记录；macOS Mindmap 的统一文档生命周期与 #251 候选行为验证已通过，Windows Mindmap 能力迁移仍由 #251 跟踪。
- 首轮验收：2026-12-01，识别 macOS 发布阻断
- macOS 复验：2026-12-01，修复后通过 P0 功能验收
- macOS 最终签收：2026-12-02，shell、只读文档、Git 性能和完整门禁通过
- 原始合并基线：`aeca8af54dffa3e3d153ec44f95f30ea9a34c804`（PR #260）
- 首轮复验基线：`94df409477cd212a5380d6f6c6c7e9a875f083cd`
- 最终签收基线：`ebd58fc`（PR #325 合并后的 `origin/main`）
- 权威规范：[Workbench 架构](workbench.md)
- 范围：Files / Git / Documents 三模式、会话 v2、文档路由与生命周期

状态定义：

- **PASS**：自动化与 macOS 真机证据均支持该结论。
- **PARTIAL**：主路径可用，但仍有明确边界或平台差异。
- **FAIL**：源码或真机行为与验收条件直接冲突。
- **UNVERIFIED**：没有足够证据，不能签收。

## 总体结论

**macOS P0 最终验收通过；#248 已达到关闭条件。Windows 维持既有 PASS。**
首轮发现的发布阻断已修复并完成第二轮真机复验，本轮继续补齐：

- 隐藏工作区不再接收键盘输入。
- Files 和系统打开入口会把 Markdown/text/XMind 送入 Workbench Documents。
- 主窗口关闭和 `Command+Q` 使用统一 dirty 文档保护。
- Save As 阻止同窗口重复路径，并刷新文档身份。
- Markdown 与内嵌 XMind 均有外部修改检测和恢复路径。
- Git 弹出窗口与内嵌工作区共享 branch scope、section、selected commit、diff、filter、console 和 commit draft。
- v1 session 在真机中迁移为 v2，重复目录页签的活动索引正确重映射。
- Shell 上下文条补齐项目、仓库、分支、ahead/behind、Git scope、当前文档与 dirty/read-only 状态。
- 跨 Files / Git / Documents 切换恢复主响应者和字段编辑器焦点。
- Markdown/文本只读文件以不可编辑状态打开，文档页签、上下文条和编辑器同步显示锁/只读。
- 只读文档的 Save As 统一经过 Workbench 冲突检查；真机验证可创建不存在的新副本、源文件 hash 不变、页签路径与文档身份刷新。
- Workbench 按窗口注册文档 workspace；双窗口下一个窗口保持 dirty 时，`Command+Q` 会阻塞并逐项处理，不再只看最后注册窗口。
- 菜单和键盘命令只认当前 key Workbench；Git 弹窗为 key window 时，`Command+W` 关闭弹窗且保留后台文档页签。
- 延迟焦点恢复/释放只在焦点仍停在交接 sink 或离开视图 responder 时执行，不会抢走用户快速点击的新控件。
- Git HEAD 的 branch、detached、ahead/behind 只由同一份 `GitHeadSummaryDto` 刷新，scope 更新不再用旧 Log 缓存覆写。
- ACP HTTP 探针夹具改为读完请求/正文后再响应，修复未读请求体导致的 TCP reset 路径。
- `apps/macos/verify.sh` 完整通过，包括 Rust、Clippy、15 项 macOS smoke 和 release App 构建。

#248 的 macOS 范围可以关闭；#245、#246、#249、#250、#251 的 macOS 验收面已完成。#244、#252 与 #247 继续作为跨平台/Windows 发布签收记录，不阻塞本 PR 的 macOS 交付。

## #323 capability 收口复验

复验基线：`1ad46da`（`origin/main`，PR #329 / #322 合并后）

| 验收项 | 状态 | 证据 |
|---|---|---|
| Provider 能力声明进入统一 schema | PASS | `document_providers_list` 返回 provider、`view_kind`、`EditorCapabilities` 与 capability schema |
| 单路径 Provider 路由进入统一 capability | PASS | `document_resolve` 返回 `provider_id/view_kind/capabilities/external_required`；macOS Workbench 删除 UI 私有 Provider 路由枚举 |
| Workbench 会话只通过 `session_*` | PASS（Core） | `core_api_workbench` 覆盖 `session_save → session_restore` 的 Documents Tab 身份/Provider 保持 |
| 文档生命周期只通过 `document_*` | PASS（Core） | 同一 fixture 覆盖 `document_open → status(dirty) → save → close` |
| CLI/Core/MCP 共用 fixture | PASS | 真实 `kite-cli`、`kite-mcp` 与直接 `CoreApi` 均调用 `document_providers_list` / `document_resolve` / Workbench session/document 流程 |
| Windows/macOS Workbench 最终内容宿主 | PARTIAL | macOS Preview/TextEditor/Mindmap 已接入 `document_*`；Windows Mindmap 的直接领域 FFI 收口仍由 #251 跟踪 |
| #245–#252 关闭条件 | NOT MET | Core/UI 验收尚未同时完成，本 PR 不关闭这些 Issue |

固定 fixture 顺序：

```text
document_providers_list
  -> document_resolve(path, provider_hint)
  -> document_open(path, mode=edit)
  -> session_save(session v2 with documents workspace)
  -> session_restore(mode=strict)
  -> document_open(same path) == same document_id
  -> document_status(working_copy_sha256) => dirty=true
  -> document_save(expected_revision, content_sha256) => dirty=false
  -> document_close(expected_revision, dirty_policy=error)
```

该 fixture 同时校验 `document_revision_conflict` 与 `session_revision_conflict` 的稳定错误码。`kite-cli` 验证跨进程 session 持久化，`kite-mcp` 验证同一服务进程内的 open/status/save/session/close 编排；剩余 Mindmap 内容宿主不得因此被误报为完成。

## 2026-12-03 整合复验

基线：`fd2c2f3`（PR #334 后 `origin/main`）。

| 门禁 | 结果 | 说明 |
|---|---|---|
| Core Workbench/Document/Session/Settings | PASS | `core_api_document` 11/11；`core_api_workbench` 3/3；`core_api_session` 1/1；`core_api_settings` 11/11 |
| Rust library | PASS | 503 passed / 0 failed / 8 ignored；使用隔离 `HOME` 避免本机常驻 Kite 实例占用内容索引锁 |
| macOS smoke | PASS | Workbench shell、Git shared model、Document state、Mindmap lifecycle/router |
| macOS App / verify | PASS | `apps/macos/verify.sh` 完成 15 项 smoke、Clippy 与 Release `Kite.app` 构建 |
| Windows GPUI 生产目标 | PASS（交叉编译） | `cargo xwin clippy --target x86_64-pc-windows-msvc --features windows-ui --bin kite-explorer -- -D warnings` |
| Windows GPUI interaction tests | PARTIAL | 新增可选 workflow dispatch 测试入口；本地交叉测试二进制在 rustc 宏展开阶段遇到 SIGBUS，仍需 Windows runner/真机结果 |

本轮同时修复了 macOS `/var` ↔ `/private/var` 规范路径断言、只读源文件 Save As 后仍保持只读的缺陷、Windows 多 dirty 文档关闭只处理首个文档的问题，以及 Windows Git 弹窗复制状态的问题。

## 证据

| 范围 | 状态 | 证据 |
|---|---|---|
| Core Workbench 模型 | PASS | `workbench::tests` 6/6 |
| EditorRegistry 内置路由与动态注册 | PASS | `document::tests` 11/11 |
| 会话 v1 -> v2 | PASS | `session::tests` 11/11；macOS 真机实际重写 v2 |
| Content Search 稳定性 | PASS | 启动握手 + Condvar 等待；聚焦测试 9/9 |
| Rust 完整测试 | PASS | 507 total：499 passed / 0 failed / 8 ignored |
| Clippy | PASS | `cargo clippy --locked --all-targets -- -D warnings` |
| macOS Workbench shell | PASS | `WorkbenchShellSmoke` |
| Git shared workspace | PASS | `KiteGitWorkspaceRegistrySmoke` + 真机 popout |
| Document external-change state | PASS | `KiteDocumentStateSmoke` + 真机 Markdown/XMind |
| macOS 完整门禁 | PASS | `bash apps/macos/verify.sh` |
| Release App | PASS | `apps/macos/build/Kite.app`，arm64，ad-hoc signed |
| ACP HTTP 探针稳定性 | PASS | 聚焦测试连续 20/20 轮通过 |
| 大仓库 Git Graph | PASS | 100k commit：repository 31ms、directory 34ms；10k-file scope 30ms |
| 只读文档真机状态 | PASS | `chmod 444` Markdown：禁编辑、禁原地保存、页签锁、上下文 Read-only、Save As 可用 |
| 只读 Save As | PASS | 创建不存在副本成功；源文件保持 `444` 且 SHA-256 不变；页签/会话切换到副本；已打开目标被拒绝 |
| 多窗口 dirty 保护 | PASS | 第二窗口为 key window 时，第一窗口 dirty 文档仍阻塞 `Command+Q` |
| Key-window 命令隔离 | PASS | Git 弹窗为 key window 时，`Command+W` 关闭弹窗，后台 Workbench 文档页签保留 |
| 延迟焦点保护 | PASS | `WorkbenchShellSmoke` 覆盖 restore/release 不抢占用户新 responder |

## 平台功能矩阵

| 能力 | Windows | macOS | 结论 |
|---|---|---|---|
| 固定 Files / Git / Documents 三模式 | PASS | PASS | 模式 Tab 固定且不可关闭 |
| 上下文条 | PASS | PASS | 位于模式栏下；显示模式、路径、活动文档、dirty |
| 模式切换保留状态 | PASS | PASS | dirty 文档、Git branch scope 保持 |
| 隐藏工作区输入隔离 | PASS | PASS | 切到 Git 后输入不会污染隐藏 Markdown 或 Files 搜索 |
| Files 工作区 | PASS | PASS | 分栏、侧栏、路径输入、预览、选择无回归 |
| Files 打开文档 | PASS | PASS | Markdown/text/XMind 进入 Documents |
| 系统 Open With | PASS | PASS | LaunchServices 文本文件进入 Documents |
| Git 内嵌 | PASS | PASS | Changes/Diff、Log/Graph、branch scope 和真实历史 |
| Git 弹出 | PASS（Changes/Diff） | PASS | popout 显示同一 section、scope、selected commit 和 diff 实体 |
| Documents 文档 Tab | PASS | PASS | 稳定 identifier、标题、dirty/clean 状态和关闭入口 |
| Markdown 编辑/预览 | PASS | PASS | 源码编辑、实时预览、保存、dirty 和关闭保护 |
| XMind Provider | PASS | PASS（Core 生命周期） | Workbench 内嵌；macOS 写穿后 `document_save` 对账，外部修改/恢复/关闭走统一 capability；Windows 仍待迁移 |
| DOCX/XLSX | ExternalOpen | ExternalOpen | 不创建 Kite 文档 Tab，交给系统程序 |
| 未知格式 | ExternalOpen | ExternalOpen | 安全降级 |
| 单文档关闭保护 | PASS | PASS | Save / Don't Save / Cancel |
| 主窗口关闭保护 | PASS | PASS | 逐项处理 dirty 文档，Cancel 中止 |
| `Command+Q` 保护 | PASS | PASS | 与主窗口关闭共用同一关闭计划 |
| Save As 同路径保护 | PASS | PASS | 目标已被其他 Tab 打开时拒绝覆盖并激活现有 Tab；原路径保存走哈希校验 |
| 同文件路径身份 | PASS | PASS | canonical path + device/inode 联合去重，覆盖 symlink 与 hardlink；自动回归使用真实 hardlink fixture |
| Markdown 外部修改 | PASS | PASS | 重新载入 / 保留当前内容 / 另存为，覆盖被拒绝 |
| XMind 外部修改 | PASS | PASS | 内嵌视图 1.25 秒轮询，重载提示生效 |
| 文本/Markdown 只读 | UNVERIFIED | PASS | macOS 打开即只读并禁用编辑；Windows 只读态不在本轮 macOS 签收范围 |
| 只读 Save As 与冲突检查 | UNVERIFIED | PASS | 新副本可创建；源文件不变；已打开目标、同路径和会话身份按 Workbench 规则处理 |
| v1 -> v2 会话迁移 | PASS | PASS | 真机迁移且活动重复页签映射正确 |
| 可访问性 | PASS | PARTIAL | 稳定 ID、selected trait、dirty label 已补；SwiftUI 无公开原生 tab/tablist role |

## #323 能力矩阵

| 能力 | Windows | macOS | 当前结论 |
|---|---|---|---|
| Workbench 会话 `session_*` | PASS（既有 adapter） | PASS（既有 capability client） | 统一事实源已建立 |
| Provider 目录与能力声明 | PASS（`document_providers_list`） | PASS（`document_providers_list`） | Core/CLI/MCP 同注册表 |
| Provider 路由 | PASS（`document_resolve`） | PASS（`document_resolve`） | UI 私有枚举已删除 |
| 文档 open/status/save/recover/close | PASS（Markdown/Text） | PASS（Markdown/Text/XMind） | macOS Mindmap 已接入；Windows Mindmap 归 #251 |
| CLI/MCP capability fixture | PASS | PASS | 真实 `kite-cli` / `kite-mcp` + `tests/core_api_workbench.rs` |
| UI boundary `src/tabs.rs` | PASS | PASS | 删除 6 个直接依赖键、12 个调用；无新增基线 |

## #251 macOS 候选验收（2026-12-03）

- **静态边界**：`check-ui-boundary.py` 通过；#251 macOS 例外 `3 → 0`，Windows 保持 5 条。此结果不表示功能验收或全局 release-ready。
- **候选行为**：本提交的 `apps/macos/verify.sh` 运行 release 构建和 `MindmapDocumentHostSmoke`。宿主测试通过真实导入模型与 Workbench router 打开 Documents 页签，验证无宿主时输出保留、双 Sheet 隔离、格式/undo/redo 冲突不改盘、reload 取消/确认进入真实 Core 流程、另存为与关闭。真实 Core/CLI/MCP 另测契约对齐、来源哈希、提交竞争及重放不写盘。可用本提交 SHA 重跑；未实际点击原生确认框，也不替换下方历史真机截图证据。
- **发布门禁**：全局仍阻断；保留 Windows #251 和其他能力债，不据此更改总体 release-ready 状态。

## macOS 真机证据

环境：

| 项目 | 值 |
|---|---|
| macOS | 27.0.1（26A434） |
| 架构 | arm64 |
| Xcode | 27.2（27B52） |
| Swift | 6.4.2 |
| Rust | 1.99.1 |

### Documents 与上下文条

![macOS Workbench Documents](../images/acceptance/workbench-macos-20261201-r2/documents.jpg)

- 模式栏、上下文条、文档栏与状态栏层级清楚。
- 模式控件和文档 Tab 均有稳定 accessibility identifier。
- dirty 文档 label 会变为 `unsaved changes`，上下文条同步显示 `Unsaved`。

### Git 共享弹出窗口

![macOS shared Git popout](../images/acceptance/workbench-macos-20261201-r2/git-popout.jpg)

真机验证：

1. 内嵌 Git 切到 `Git Log`。
2. 弹出独立 Git 窗口。
3. popout 直接打开 `Git Log`，显示相同 branch、filter、selected commit 与提交详情。
4. 关闭/reopen 不创建第二份 repository workspace。

### 只读文档

![macOS Workbench read-only document](../images/acceptance/workbench-macos-20261202-readonly/read-only.jpg)

- 通过 LaunchServices 打开 `chmod 444` 的 Markdown 文件。
- 文档页签显示锁，上下文条显示 `Read-only`。
- 保存、撤销、重做和替换不可用；查找仍可用。
- “另存为…”保留为唯一的安全编辑路径。
- 真机另存为到不存在的 `readonly-copy2.md` 成功；源文件仍为 `chmod 444` 且 SHA-256 不变，副本可编辑，页签路径与会话同步更新。
- 另存为到已在另一页签打开的路径会停在 Workbench 冲突错误，不写入文件。

### XMind 外部修改

![macOS XMind external change](../images/acceptance/workbench-macos-20261201-r2/xmind-external.jpg)

- 在 Workbench 内嵌 XMind 时从磁盘替换同一 `.xmind`。
- 1.25 秒内显示“文件已在 Kite 外被修改。继续编辑会被拒绝，请先重新载入。”
- 提供重新载入入口，不静默覆盖。

## 自动化门禁

```bash
export PATH="$HOME/.rustup/toolchains/stable-aarch64-apple-darwin/bin:$PATH"
bash apps/macos/verify.sh
```

验收结果：

- `cargo fmt --all -- --check`：PASS
- `cargo test --locked --lib`：**499 passed / 0 failed / 8 ignored**（507 total）
- `cargo clippy --locked --all-targets -- -D warnings`：PASS
- macOS smoke：15 项全部 PASS
  - Directory watcher
  - File drag provider
  - Agent permission presentation
  - Context-menu plan
  - **Workbench shell**
  - **Git workspace shared model**
  - **Document external-change state**
  - Open With catalog
  - Tool registry
  - Mindmap tree parity
  - Mindmap export
  - Mindmap editor lifecycle/router
  - Mindmap path identity
  - Mindmap window session
  - Mindmap Core scene layout
- ACP HTTP 聚焦测试：20/20 轮 PASS
- 大仓库 Git Graph 基准：100k commit repository 31ms、directory 34ms；10k-file scope 30ms
- Release App build：PASS

构建仍会输出既有 `rust-objcopy` / `libLLVM.dylib` 工具链 warning，以及 macOS 27 拖拽 API 弃用 warning；二者不阻塞构建或签名。

## 修复提交

| Commit | 内容 |
|---|---|
| `f5a7846` | Core 文档身份、Mindmap dirty、v1 页签重映射、Provider 注册 |
| `7eda356` | Markdown/XMind 外部修改检测与恢复动作 |
| `6237393` | macOS Git 共享 workspace/popout |
| `212db86` | 文件打开路由、窗口 dirty 保护、Save As、上下文条、AX |
| `8553ba8` | Clippy、Content Search 就绪握手、VCS 菜单懒加载、CI 门禁 |
| `71ced51` | 隐藏工作区焦点隔离、reopen 处理、新增 smoke 纳入 verify |
| `fc59d15` | rebase 到 settings/search capability 主线后清理 Clippy |
| `514ad08` | rebase 到 Git/SVN capability 主线后清理 Clippy |
| 本轮追加 | macOS shell 上下文与焦点恢复、只读文档状态、ACP HTTP 夹具竞态修复 |

## 已知限制

1. SwiftUI 当前公开 API 没有原生 `tab` / `tablist` accessibility role；验收保留普通 button role，但补齐了 identifier、selected、dirty/clean 语义，未伪造 role。
2. Git popout 共享语义状态，但 split ratio、滚动位置、侧栏折叠和窗口焦点仍是宿主局部状态；split ratio 继续使用既有硬编码 session 值。
3. 旧独立 XMind 窗口仍保留菜单入口；Files 与 LaunchServices 打开已统一进入 Workbench Documents。
4. dirty 文本缓冲区不跨应用重启持久化；退出前由统一 dirty 保护负责保存或明确放弃。
5. DOCX/XLSX 只验证外部打开路由，不承诺应用内编辑或 round-trip 保真。
6. 多份同 bundle identifier 的测试 App 同时存在时，LaunchServices reopen 仍可能触发额外 WindowGroup 窗口；生产单副本安装不适用于该测试夹具，但最终发布前应再做一次单副本确认。
7. Files 会话恢复仍会在 `makeTab` 路径执行 VCS discovery；上下文菜单初始化已改为懒加载，但整个启动路径尚未完全去除同步 VCS 工作。
8. macOS Mindmap 的结构/样式编辑和撤销/重做先在内存应用，再调用 `document_save` 校验后写盘；Windows 的直接调用仍由 #251 跟踪。
9. Windows Mindmap 仍使用写穿式领域调用，尚未接入与 macOS 相同的 `document_status/recover/close` 生命周期。
10. Markdown `view_state` 尚未持久化；当前切换 Tab 不会销毁活动视图，但应用重启后的光标与滚动位置恢复仍待补。
11. 顶层模式栏的统一 `+` 菜单尚未双平台落地；Documents 内部入口和 Windows 快捷键已存在，完整交互仍由 #252 跟踪。
