# UI 能力边界审计（P4，Windows/macOS 内容域已迁移）

- 状态：Windows 的搜索、设置/会话/navigation/window-state、普通文件操作、归档、Git/SVN 执行与高级远程适配、Capture/Preview/Document、Agent profile/conversation/settings/review parse、tool catalog/invoke 已迁移到 capability 或 `windows_capability_ui` adapter，Windows business-debt 已清零；macOS 的 Agent、高级 Git、内容域和平台集成仍有 release-blocking business debt
- 父 Issue：[#277](https://github.com/wyz541/Kite/issues/277)
- 迁移目标：[#275](https://github.com/wyz541/Kite/issues/275)、[#276](https://github.com/wyz541/Kite/issues/276)
- 基线来源：`079d472774349c7bbbad29210d2953404000fa5f`（P4 首片）
- 最近收缩：#340 Windows 高级 Git（540 → 424）；P4.8 Windows Agent/设置/文件 Shell/工具（424 → 300）；#251 macOS Mindmap（300 → 279）；#344 Windows app/context-menu/main 最终集成（含 capture main 基线 321 → 259）；#352 Windows 最后四条 business-debt 与 Agent review 审核 adapter 收口（218 → 160）
- 能力规范：[能力契约与 CLI 验收](capability-contract.md)
- 平台边界：[跨平台架构](platforms.md)
- 静态门禁：`.github/scripts/check-ui-boundary.py`
- 基线清单：`.github/scripts/ui-boundary-baseline.json`
- 机器可读例外：`.github/scripts/ui-boundary-exceptions.json`

## 结论

Kite 的双端 UI 还没有完成全部能力客户端迁移，但 Windows 与 macOS 的高频域已进入共享 Core API。macOS 现有 `KiteCapabilityClient` 是协议形状 facade：Swift 提交 capability id + JSON arguments，解析统一 `CoreResult`，并保留同一个 `CoreClient` 的 operation、搜索和幂等状态。UI 页面只保留展示 DTO 和 AppKit/SwiftUI 交互状态。

- Windows 有 32 个被审计的 UI 入口文件。
  其中 6 个仅保留 system-native 或 UI-only 直接指纹，不再有 release-blocking business-debt。
  `src/archive_progress_window.rs` 已没有直接领域指纹；归档创建、解压、状态轮询和取消均通过 `CoreClient` 的 `archive_create` / `archive_extract` / `archive_status` / `archive_cancel`。
  `src/file_operation_window.rs` 已没有直接领域指纹；普通本地文件复制、移动、回收站删除、重命名、进度和取消均通过 `CoreClient` 的 `files_*` 能力。
  `src/agent_panel.rs` 不再导入 `agent` 领域模块；profile、conversation、diagnostics 与 working-directory resolution 都经 `windows_capability_ui` 的 `agent_*` capability adapter。
- macOS 有 79 个被审计的 Swift 文件；#251 的 Mindmap、导入窗口和平台路由已无直接领域依赖。
  内容域已不再直接持有 Archive monitor、TextEditor session、Updater 进度或 document revision；这些路径经 `KiteCapabilityClient` 调用统一 `invokeCapability`。
- `KiteAgentPanel.swift` 仍直接创建和持有 `AgentRuntime`；`KiteAgentReviewWindow.swift` 仍保留原子 apply、权限、解析、重新审核和审计的直接 FFI 例外。这些是当前 P4 的最高风险例外，不能标记为已迁移。
- 静态门禁当前冻结 160 个直接依赖指纹、191 个调用。P4.6 将 macOS 内容域从 141 个指纹键、166 个调用收缩到 128 个指纹键、148 个调用；P4.7 删除 Workbench/EditorProvider 的 6 个指纹键、12 个调用；Git v10 将 Windows 高级 Git/SVN 窗口迁移到 capability；P4.8 再删除 Windows Agent/设置/普通文件/工具路径的 124 个指纹键、182 个调用；#251 删除 macOS Mindmap 的 21 个指纹键、29 个调用；#344 在 capture main 基线上删除 62 个指纹键、82 个调用；#352 删除 Windows 最后 58 个指纹键、106 个调用。通用 `invokeCapability` 与 `KiteCapabilityClient.swift` 作为客户端边界单独保护。
  此后新增文件、模块导入、路径调用或额外业务调用都会失败，直到评审后显式更新基线。

本审计证明的是“现状和回退防线”，不是“所有直接依赖已合规”。

## 机器可读例外与 Release Readiness

`.github/scripts/ui-boundary-exceptions.json` 是唯一的例外事实源。每个保留的 baseline fingerprint 必须且只能匹配一条规则；每条规则必须实际命中 baseline。业务债只能使用 `business-debt`，必须 `release_blocking=true` 并链接 owning issue；`ui-only` 与 `system-native` 不得被配置为 release blocker。

当前分类：

| 分类 | Fingerprint keys | 直接调用 | 是否允许发布 |
| --- | ---: | ---: | --- |
| `ui-only` | 34 | 51 | 允许 |
| `system-native` | 20 | 24 | 允许，需平台 shell 验收 |
| `business-debt` | 106 | 116 | 阻止发布（全部为 macOS） |

`python3 .github/scripts/check-ui-boundary.py` 是普通 PR 的 audit 模式：它验证 baseline、registry 完整性和无孤儿规则，明确输出 `Release readiness audit: BLOCKED`，但仍允许普通 PR 检查继续。发布流程必须运行：

```bash
python3 .github/scripts/check-ui-boundary.py --release-readiness --check-open-parity-prs
```

该模式在仍有 release-blocking fingerprint 或 open `parity:required` PR 时失败。不能通过把业务债改为 `ui-only`、把规则合并成一条大规则、删除 registry 校验或跳过 release gate 来获得绿色结果。


## P4.9 Windows app/context-menu/main 最终集成

#344 在不重写 Git v10、Agent/Files/Tools 和 Mindmap v11 的前提下完成 Windows 最后一层路由收口。

- `src/app.rs` 的设备发现、VCS status/head/path summary、自动 fetch 和 VCS menu action revalidation/control 改由 `windows_capability_ui` 的 capability adapter 调用；高级 clone、remote 管理、push preview、partial-clone 清理仍保留为 #275 的明确业务债，没有用错误能力别名伪装。
- 新增 canonical `vcs_menu_snapshot`、`vcs_menu_revalidate`、`vcs_menu_control`。snapshot 返回 repository/action 的精确 `state_revision`；revalidation 在 revision 变化时返回 `vcs_state_stale`；control 在派发 Git recovery 命令前再次校验 revision，并要求显式 confirmation。`core_api_vcs` 覆盖 fresh、stale、未确认和 stale-control fail-closed 路径。
- `src/context_menu/mod.rs` 的 VCS snapshot、Tool catalog、Mindmap import detection、archive detection 和 platform policy 均经 adapter/Core capability，不再直接依赖领域模块。
- `src/main.rs` 删除 16 个领域兼容 re-export，仅保留 `mindmap_ui_model` 供 #337 尚未接管的 Windows Mindmap 文件使用。`documents_workspace`、`preview_window` 与 `shell_fs` 改用 adapter 展示类型或显式 Core import。
- `windows_capability_ui` 将已迁移的 VCS/文件路由投影为 capability 结果；高级 clone/remote 管理仍为显式 #275 债务。VCS menu DTO 的序列化/反序列化契约由 `vcs_menu` 的 serde 类型承载。

P4.9 结果：

- UI boundary：main 合并 capture 后 `321 keys / 420 calls`，本 PR `259 keys / 338 calls`；删除 `62 keys / 82 calls`，无新增或计数增加。
- Exception registry：`68 → 38` 条规则；删除本切片完成迁移的 app/main/context-menu/VCS/table 孤儿规则。
- Core API contract：`CORE_API_CONTRACT_VERSION=16`；contract snapshot 增加 3 个 `vcs_menu_*` 工具。

保留的 Windows system-native 例外及验收：

| 边界 | 原因 | 验收 |
| --- | --- | --- |
| `src/shell_fs.rs` 的 `kite_core::fs` Shell 类型/排序依赖 | WPD/MTP、`IShellItem`、`IFileOperation` 和 Shell namespace 不能伪装成普通 `files_*` 语义 | Windows `ci:full` 覆盖设备枚举、list/copy/move/delete/rename gating、progress/cancel、stale device 与 unsupported-volume 错误 |
| `src/shell_fs.rs` 的 `kite_core::platform::paths_equal` | Shell namespace、UNC、大小写不敏感路径身份依赖 Windows 原生语义 | Windows `ci:full` 覆盖 UNC、大小写、namespace root 与 parent navigation |
| `src/context_menu/open_with_windows.rs` 的 Shell handler 枚举 | `SHAssocEnumHandlers` / `IAssocHandler` / 默认应用 handoff 是 OS 原生 discovery/launch | Windows `ci:full` 覆盖 handler 枚举、选择/默认应用启动、stale handler 拒绝；最近应用只经 `settings_*` |
| `src/context_menu/windows.rs` 原生菜单 | `IContextMenu(2/3)`、`TrackPopupMenuEx`、owner-draw 和 Win32 消息循环由 Shell 提供，无法表达为 portable capability | Windows `ci:full` 及 ignored native-menu smoke 覆盖 menu placement、submenu/owner-draw、command dispatch 与窗口生命周期 |

## P4.10 Windows 最后四条 business-debt 收口

#352 删除 `src/app.rs`、`src/capture_window.rs`、`src/preview_window.rs` 最后四条 Windows release-blocking 规则，不新增 Windows 例外。

- `src/app.rs` 的 Git fetch/pull/push/clone、push preview、commit file projection、remote 管理和 partial-clone 清理统一经 `windows_capability_ui` 的 Git adapter；Agent review JSON 解析也经 adapter。专用审核窗口的 audit 与 permission response 同样收敛到 adapter，UI 不再直接导入或调用 Git/Agent review 领域实现。
- `src/capture_window.rs` 与 `src/preview_window.rs` 只从 `capture_window_ui` / `preview_window_ui` 消费 UI 桥接类型，Preview session 的加载、保存和清理同样经 adapter；产品路径和交互状态不变。
- 这四个 adapter 中的高级 Git 动作仍是后续提升为跨平台独立 Core tool 的候选，但已不属于 Windows UI shell 业务债，也没有被伪装成 UI-only 或 system-native。
- 基线 `218 keys / 297 calls → 160 keys / 191 calls`，删除 58 个指纹键、106 个调用；其中四条 Windows business-debt 规则删除 52 keys / 100 calls，另删除 Agent review 审核窗口 6 个错分的 UI-only 指纹；exception registry `34 → 29` 条规则。
- Windows business-debt `52 keys / 100 calls → 0`；全局 release-blocking business-debt `158 keys / 216 calls → 106 keys / 116 calls`，剩余均在 macOS。

验证覆盖：fmt、Clippy all-targets、Windows feature Clippy、Windows GPUI 单测、Core lib、CLI/MCP/FFI/contract、Agent/Git/Files、Agent fixture session、UI boundary 与 `git diff --check`。Windows GPUI 的完整 `ci:full` 仍由 PR CI 执行。

## P4.8 Windows Agent、设置、文件 Shell 与工具收口

Windows GPUI 的 Agent、设置和工具路径只保留展示/交互状态；业务输入、持久化、catalog 匹配和外部进程参数组装由 Core API 或 `windows_capability_ui` 能力适配层完成。

- Agent：`agent_profiles_list/save/delete/duplicate/set_default`、`agent_profile_presets/from_preset/new`、`agent_connection_test`、`agent_diagnostics_clear`、`agent_conversation_restore/save`。`src/agent_panel.rs`、`src/settings_window.rs` 与 `src/app.rs` 不再构造 `AgentProfileStore`，也不再直接调用 profile/session persistence。
- Settings：Agent 设置继续经 `settings_*`/`agent_*` facade；Open With 最近应用从 UI 私有 `open-with-mru.json` 迁入 `settings.tools.recent_applications`，由 `settings_get/update` 原子持久化。
- Files：普通目录列表使用 `files_list`，新建文件/目录使用 `files_create`，默认应用打开使用 `files_open`；复制、移动、删除、重命名继续使用既有 `files_*` operation。WPD/设备与 Windows Shell namespace 仍由 `shell_fs` 提供系统原生语义。
- Favorites：收藏读取、添加和删除使用 `favorites_list/add/remove`，UI 不再直接读写 `favorites.json`。
- Tools：`tool_definitions`、`tool_catalog`、`tool_invoke` 成为唯一工具元数据、匹配和启动契约；Windows App Paths/PATH 与 Shell handler 枚举保留在原生 adapter，只提供 discovery 结果。菜单排序、分组和 submenu 渲染仍为 UI-only。

System-native 例外：

- Owner `platform-shell`；`src/context_menu/open_with_windows.rs` 的 `SHAssocEnumHandlers`/`IAssocHandler`/默认应用 handoff 仍直接调用 Windows Shell API。原因：这些 API 没有可移植 Core 文件语义。
- Owner `platform-shell`；`src/shell_fs.rs` 的 WPD/IShellItem/IFileOperation、目录枚举、Shell namespace 和 `sort_entries` 仍用于设备/虚拟 Shell 项目。原因：不能把设备命名空间伪装成普通文件系统能力。
- 例外 registry 要求对应 fingerprint 必须是 `system-native`、`release_blocking=false`，且匹配 Windows `ci:full` 的原生 handler、设备、取消/失败和 unsupported-volume smoke；Open With MRU 不得再写 UI 私有文件。

迁移结果与验证：

- P4 baseline：Git v10 后 `424 → 300`（删除 124 个指纹键、182 个调用，未新增 fingerprint；相对 P4 起点累计 `540 → 300`）。
- Core contract：`CORE_API_CONTRACT_VERSION=11`，143 个工具。
- 相关测试：`core_api_agent`、`core_api_favorites`、`core_api_files`、`core_api_tools`、`core_api_settings`、`core_api_cli`、`core_api_mcp`、`core_api_ffi`、`core_api_contract`。

app.rs 集成清单（本切片有意未重写）：

- 高级 Git/SVN：branch/rebase/stash/discard/reset/revert/cherry-pick/remote、push preview、VCS menu revalidation/control 继续由现有 Git 专用窗口与 `git_*`/`svn_*` 路径处理。
- Mindmap：`open_mindmap_path`、`open_mindmap_import_path`、Mindmap provider 生命周期和非普通文件格式继续由 #251/#276 路径处理。
- 文件：普通本地 list/create/open 已迁移；`shell_fs` 仅在 WPD、设备或 Shell namespace 分支保留。
- Capture、macOS UI、`src/main.rs` 最终 re-export 清理不在本切片范围。

## P4.6 macOS 内容域能力迁移

`KiteCapabilityClient.swift` 新增内容域 typed facade，但业务调用只走 `invokeCapability`。facade 保留 `CoreError.kind/code/retryable/recovery/details`，支持稳定幂等 key、显式 `confirmed`、operation `after_event_seq/wait_ms` 和 terminal error 投影。

- Archive：`KiteArchiveProgressWindow.swift` 不再创建 `ArchiveProgressMonitor`。创建、解压、状态轮询和取消分别使用 `archive_create` / `archive_extract` / `archive_status` / `archive_cancel`；`tar.gz` 映射为 `tar_gz`，保持自动唯一命名和显式目录拒绝覆盖语义。
- Preview：`KitePreviewPane.swift` 通过 `preview_inspect` 获取格式、文本/图片预览和 `EditorCapabilities`；编辑入口只由 Core `can_edit` 决定，不再复制扩展名判断。
- Document：`TextEditorWindow.swift` 和 `KiteDocumentsWorkspace.swift` 使用 `document_open/status/save/recover/close`。dirty、external-change、revision、read-only、BOM 和行尾均以 Core snapshot 为事实源；workbench 关闭 dirty Tab 时先保存或显式 discard，再关闭 Core session。save-as 的目标占用和覆盖确认由 Core 复核。
- Updater：`KiteModel` 使用共享 capability client 执行 `updater_check/download/verify/status/cancel/install`，不再创建新的 `KiteCore()` 或轮询全局下载进度。Core 新增 macOS app-bundle helper handoff，安装仍要求版本绑定确认和 `handed_off` 终态。
- Agent review：save-as、save-change-as 和草稿物化改为 untitled `document_open` + `document_save(save_as)` + `document_close`。跨文件原子 apply、reconfirm、parse、permission 和 audit 尚无等价 capability，保留为明确高风险直接 FFI 例外。

迁移结果：

- 删除 `ArchiveProgressMonitor`、`compressPathWithProgress`、`extractArchiveWithProgress`。
- 删除 TextEditor 的 `openTextDocument` / `saveTextDocument` 和 DocumentsWorkspace 的 `resolveEditor`。
- 删除 Updater 的 `checkForUpdate` / `downloadUpdate` / `downloadProgress`。
- 删除 Agent review 的 `agentMaterializeDraft` / `agentSaveAnswerAs` / `agentSaveChangeAs`。
- P4.6 macOS 内容域：基线 `558 → 546`，删除 12 个指纹键、17 个直接调用。
- P4.7 #323 Workbench：基线 `546 → 540`，删除 `src/tabs.rs` 的 6 个 `workbench` 指纹键、12 个调用；没有新增键。Workbench DTO 通过 `windows_capability_ui` 能力适配层消费。

- #251 macOS Mindmap：在 P4.8 的 `300` 基线上删除 21 个 macOS 指纹键（29 次基线调用），`300 → 279`；#251 macOS 例外 `3 → 0`，Windows 的 5 条规则不变。编辑先经 `mindmap_content` 在内存应用，再通过 `document_save` 校验 revision、内容哈希与磁盘状态；导入通过 `mindmap_import_inspect` / `mindmap_import_convert` 独立触发，不改变普通打开的 Provider 路由。

残余边界：

- Agent review 的原子多文件 apply 仍无 Core operation；不得用顺序 `document_save` 伪装原子性。
- `renderLiveMarkdown` 仍是 Markdown 渲染 helper，属于 UI-only 展示例外。
- macOS updater helper 的真实 app replacement、Gatekeeper、rollback 和重启后 journal 仍需要物理 macOS smoke。
- Workbench session/EditorProvider 路由和 DTO 边界已由 #323 统一；#251 Windows Mindmap 迁移仍待完成；本切片不实现 #271/#315 独立 Preview 宿主、图片缩放/平移或布局恢复。

验证覆盖：

- `cargo test --locked --test core_api_archive --test core_api_document --test core_api_updater --test core_api_contract --test core_api_ffi`
- `python .github/scripts/check-ui-boundary.py`
- `cargo fmt --all -- --check`
- macOS CI：`run-kite-capability-client-smoke.sh`、`cargo test --test core_api_updater`、`apps/macos/build.sh`

## P4.4 macOS 高频能力迁移

`apps/macos/Sources/KiteCapabilityClient.swift` 是 macOS binary 的 Core API 适配层。它把 capability id 和 JSON arguments 提交给 `KiteCore.invokeCapability`，解析统一 `CoreResult`，并将结果投影为现有 SwiftUI/AppKit 展示 DTO。Rust 侧 `KiteCore` 持有共享 `CoreClient`，因此搜索 request、files/VCS operation、settings/session revision 和 idempotency 不会被每个 Swift 调用重新创建。

- 文件：`filesList` 使用 `files_list`；普通复制、移动和回收站删除使用 `files_copy` / `files_move` / `files_delete`，进度与取消轮询 `files_operation_status` / `files_operation_cancel`。`KiteFileOperationWindow.swift` 已没有直接领域指纹。
- 搜索：列搜索、全局名称/内容搜索、索引重建与取消统一使用 `search_names` / `search_content` / `search_rebuild` / `search_cancel`。
- 设置与布局：恢复会话、外观、侧边栏、预览、列详情、日期/类型/大小列、列宽、Git 自动获取、分支收藏、受保护分支规则和列视图规则通过 `settings_get` / `settings_update` 读写；该切片移除了 SwiftUI 中对应 `@AppStorage` 的业务偏好事实源。
- 会话/导航/窗口：启动恢复与保存使用 `session_restore` / `session_save`，地址栏提交使用 `navigation_resolve`，Git 窗口几何使用 `window_state_get` / `window_state_update`。
- Git/SVN：仓库状态、文件 diff、整路径 stage/unstage、commit、fetch/pull/push、SVN add/revert/commit/update/cleanup/lock/unlock 及 diff/log 查询使用对应 `git_*` / `svn_*` capability。网络操作保留 `GIT_TERMINAL_PROMPT=0`，凭据由系统 credential helper / SSH agent 提供，不再在应用内维护第二套交互凭据流程。

迁移后的直接边界：

- `KiteModel.swift` 的直接领域调用从 110 个收缩到 67 个。
- `KiteGitService.swift` 的 fetch/pull/push 指纹删除，保留 clone、partial-clone、remote 管理、push preview 等尚未定义的独立 Git 能力。
- `KiteFileOperationWindow.swift` 的 copy/move/recycle 指纹全部删除。
- `KiteCapabilityClient.swift` 被加入 checker 保护清单；generic `invokeCapability` 被识别为客户端边界，而领域形状 UniFFI 方法仍会新增指纹。

残余边界：

- Git branch/rebase/stash/discard/line-selection、push preview、remote 管理和 clone/partial-clone 仍未纳入当前 VCS capability；UI 保留显式领域 FFI，不能用 `git_clean` 等错误别名伪装。
- Context menu 的 snapshot 组装、revision revalidation 和 operation continue/skip/abort 仍缺少 Core capability；动作执行中可映射的 add/unstage/commit/fetch/pull/push/clean/update/lock/unlock 已走 Core。
- `KiteToolPolicyStore` 仍使用 macOS UI-local `UserDefaults` 保存工具固定/隐藏/排序；工具目录本身属于后续 Agent/context-menu 能力域，不能把这次 settings 迁移误报为已完成。
- Archive、preview/document、updater、Agent review 和 Mindmap 属后续内容域切片。
- 当前没有 macOS 实机 UI 点击回归；本机为 Windows，已生成 UniFFI Swift bindings 并通过 tree-sitter 语法检查，运行时 Swift 编译与 smoke 由 `agent-ffi-smoke.yml` 的 macOS job 验证。

验证覆盖：

- `cargo test --locked --test core_api_search --test core_api_settings --test core_api_vcs --test core_api_contract --test core_api_ffi` 通过。
- `python .github/scripts/check-ui-boundary.py` 通过：32 个 Windows UI 文件、77 个 macOS UI 文件、319 个精确基线指纹。
- `cargo fmt --all -- --check` 与 `git diff --check` 通过。
- 新增 `KiteCapabilityClientSmoke.swift`，在 macOS CI 中编译生成的 UniFFI bindings，并通过 `files_list` 验证 capability facade 与共享 Core 客户端。

## P4.3 Windows 高频能力迁移

`src/windows_capability_ui.rs` 是 Windows binary 的 Core API 适配层：所有窗口共享一个进程内 `CoreClient`，通过 typed `CoreRequest` 读取或写入能力，并把 JSON 结果投影成 GPUI 展示模型。它不扫描桌面 UI 领域依赖，GPUI 文件只依赖这个适配层和纯呈现类型。

- 搜索：`src/global_search_window.rs` 只发送 `search_names`、`search_content`、`search_cancel` 和 `search_rebuild`。结果分组仍可做纯展示折叠，但匹配、排序、过滤、截断和覆盖率全部来自 Core。
- 设置：主窗口、设置窗口、表格排序和工具策略通过 `settings_get` / `settings_update` 读写 `ui.json`；UI 不再直接读取或写入领域偏好文件。
- 会话：页签与 Workbench 状态通过 `session_restore` / `session_save` 持久化；`navigation_resolve` 负责地址栏路径解析；Git 客户端几何通过 `window_state_get` / `window_state_update` 保存。
- Git/SVN：Git 客户端的 status/diff、fetch、pull、push、commit、stage、unstage/cancel 和右键菜单高频动作通过 `git_*` / `svn_*` / `vcs_operation_*` 执行。尚未定义 Core capability 的 branch/rebase/stash/discard/ignore 等动作保持显式缺口，不用错误能力别名伪装。

迁移后的直接边界：

- `src/global_search_window.rs` 的 15 个直接领域指纹全部删除。
- `src/app.rs` 删除 `ui_preferences`、`session`、legacy VCS operation/query 和部分 GitService 指纹。
- `src/tabs.rs` 删除 session 与 preferences 指纹。
- `src/git_client_window.rs` 只保留 Core 尚未定义的 Git recovery control 和 diff presentation endpoint 依赖。
- `src/context_menu/mod.rs` 仍用共享 VCS menu snapshot 组装菜单；菜单动作的实际执行已由 app 分发到 Core API。

残余边界：

- Git commit/branches/rebase/tools 窗口中的高级选项和未定义能力仍保留领域依赖；需要后续独立 capability，不得把 `git_clean` 当 `git_discard`，也不得伪造 stash/rebase 能力。
- 右键菜单仍直接构建菜单快照和工具目录；这属于待迁移的查询投影，不是动作执行事实源。
- Windows 设备/Shell 命名空间文件操作仍是平台边界。
- 本切片没有自动化 GPUI 桌面点击测试覆盖原生目录选择器、确认框和取消按钮；适配层请求映射与 JSON 投影有单元测试。

验证覆盖：

- `windows_capability_ui` 单元测试覆盖搜索过滤映射、设置文档投影和 repository-relative Git scope。
- `cargo test --locked --features windows-ui --bin kite-explorer`。
- Core 搜索、设置、VCS 契约回归。
- UI 边界检查在最新 main 上从 689 收缩到 621，删除 68 个 Windows 指纹，没有新增。

## P4.2 Windows 文件操作迁移

普通本地文件系统路径的 Windows UI 现在统一进入 `files_*` Core API：

- Copy To、粘贴复制、拖放复制：`files_copy`，使用 `conflict_policy=unique` 保留现有自动唯一命名语义。
- 粘贴剪切、拖放移动：`files_move`，包括跨卷时复制、校验和删除源的 Core 状态机。
- 本地删除/回收站：`files_delete`，使用 `mode=trash`；现有 Windows 确认对话框保留在 UI。
- 重命名：`files_rename`，使用 `conflict_policy=error` 保留同名冲突失败语义。
- 进度与取消：`src/file_operation_window.rs` 只发送 `files_operation_status` / `files_operation_cancel`，并渲染统一的 `FilesOperationSnapshot` 投影；不再导入 `file_operation`、`fs` 或持有第二套冲突、部分失败和取消状态机。
- 剪贴板收敛：UI 使用 Core 返回的 `recovery.completed_sources` 决定剪切剪贴板剩余项，不在 UI 推断哪些移动已完成。
- 错误展示：UI 使用 `summary.failed`、逐项 `error.code/message/recovery` 和最终 `state` 渲染部分失败、取消和失败，不重新计算聚合结果。

Windows 专有确认仍由 UI 负责：回收站确认、设备能力检查、Shell 目录选择器和输入校验不是新的文件操作状态机。

残余边界：

- Windows Shell 命名空间/便携设备路径不属于普通文件系统，仍由 `src/shell_fs.rs` 的平台 Shell 后端处理。Copy To、粘贴和删除在源或目标包含设备路径时保留 Shell 回退；混合设备与本地路径的批处理也归入该平台例外。
- 设备路径的复制、移动、删除和重命名仍使用 Shell 对话框或平台调用，不提供 `files_*` operation snapshot 进度；这需要后续单独扩展设备能力，不能伪造成普通文件系统语义。
- `src/app.rs` 仍直接依赖 `shell_fs` 进行设备能力探测，这是本切片明确保留的平台边界。
- 当前没有自动化 GPUI 桌面点击测试覆盖确认按钮、真实目录选择器、窗口隐藏后继续轮询和原生回收站。
- `files_*` operation registry 仍是进程级，窗口关闭不会跨进程恢复任务。
- 进度窗口请求最多 200 个逐项错误用于展示；聚合 summary 和 `recovery.completed_sources` 不受该展示上限影响。

验证覆盖：

- `file_operation_window` 单元测试校验 `files_copy` / `files_move` / `files_delete` / `files_rename` 的 typed request 映射、部分失败快照、跳过项成功和完成百分比。
- `cargo test --locked --features windows-ui --bin kite-explorer` 通过：109 passed，3 ignored。
- `cargo test --locked --test core_api_files` 通过：12 passed。
- UI 边界检查删除 15 个旧指纹，未新增基线条目。

## P4.1 Windows 归档迁移

`src/archive_progress_window.rs` 现在是 Core API 的 UI 适配器，不再导入 `archive` 或 `fs` 领域实现。

- 创建：`archive_create`，`destination_mode=auto`，`overwrite=unique`。
- 解压到当前目录：`archive_extract`，`destination_mode=auto_folder`，`overwrite=unique`。
- 解压到指定目录：`archive_extract`，`destination_mode=explicit_directory`，`overwrite=fail`。
- 进度和事件：`archive_status`，使用 `after_event_seq` 增量读取。
- 取消：窗口只提交取消意图，驱动任务调用 `archive_cancel`；UI 不决定清理或提交结果。
- 结果：只从 `operation.result` 读取最终目标路径，失败详情从 `operation.error` 渲染。

验证覆盖：

- `archive_progress_window` 单元测试校验 capability 参数映射、阶段/进度快照、终态路径和结构化错误展示。
- UI 边界检查删除了该文件全部 6 个直接领域指纹，以及 `src/app.rs` 的归档格式导入指纹。
- `cargo test --locked --features windows-ui --bin kite-explorer` 通过。

残余缺口：

- 没有自动化 GPUI 桌面点击测试；取消按钮、窗口隐藏后后台驱动继续、真实目录选择器流程依赖人工 smoke。
- `archive_status` 的展示 DTO 仍是 JSON 投影；尚未引入共享的归档 operation view model。
- 后续 P4.6 已迁移 macOS `KiteArchiveProgressWindow.swift`、`TextEditorWindow.swift`、updater 和 Agent review save-as；残余业务债见 release readiness。

## 审计范围与方法

### Windows GPUI

审计路径：

- `src/main.rs`、`src/app.rs`、`src/actions.rs`
- `src/agent_panel.rs`、`src/agent_window.rs`
- `src/*_window.rs`
- `src/context_menu/**/*.rs`
- `src/table.rs`、`src/tabs.rs`
- `src/control.rs`、`src/explorer_integration.rs`
- `src/file_clipboard.rs`、`src/shell_fs.rs`

领域模块集合从 `src/lib.rs` 自动派生。
`core_api`、`control`、`perf_trace`、`agent_permission_ui`、`mindmap_ui_model` 作为 Core API 兼容层或纯呈现层排除。

### macOS SwiftUI/AppKit

审计 `apps/macos/Sources/**/*.swift`。

识别：

- `core.<method>(...)` 和 `KiteCore().<method>(...)` UniFFI 客户端调用；
- 导出的全局 UniFFI 函数；
- `AgentRuntime`、`AgentProfileStore`、`GitService`、进度 monitor 等有状态领域对象；
- 直接领域调用与纯系统/呈现交互分开评估。

### 为什么采用静态基线

现有直接依赖数量很大，无法在一个 P4 PR 中安全清空。
首个切片先建立“只减不增”的门禁：

1. 指纹不包含行号或列号，代码移动和格式化不会造成基线漂移。
2. 指纹包含文件、模块、导入项或调用名及精确次数。
3. 新指纹失败；旧指纹消失但未更新基线也失败，防止豁免长期残留。
4. `--write-baseline` 只用于完成迁移或明确接受新例外后的评审变更。

## 风险分类

| 等级 | 定义 | 典型证据 | 处理要求 |
| --- | --- | --- | --- |
| 高 | UI 直接推进状态机、运行时、持久化、文件写入、进程、网络或外部系统副作用 | macOS `AgentRuntime.start` 与高级 Git/FFI；Windows 专用审核边界 | 必须先进入 Core API，或保留明确高风险例外；UI 删除普通业务直接路径 |
| 中 | UI 直接读取领域数据或调用查询实现，但没有直接推进长期状态 | `fs` 列表、diff、preview、搜索过滤、上下文菜单模型 | 定义统一能力并按 #275/#276 迁移 |
| 低 / UI-only | 布局、焦点、动画、材质、菜单呈现、系统对话框、输入法 | GPUI/SwiftUI 渲染和 AppKit 呈现适配 | 记录 shell 验收，不创建无意义 CLI 命令 |
| 客户端边界 | UI 只调用进程内 `CoreClient` 或 UniFFI 能力客户端 | Windows `src/agent_panel.rs` 的 session 生命周期 | 仍需清理领域形状 FFI 和残留直接类型依赖 |

## Windows 清单

审计结果：32 个入口文件中 6 个仍存在直接领域指纹；其中没有 release-blocking business-debt。
`src/agent_window.rs`、`src/context_menu/windows.rs`、`src/control.rs`、`src/explorer_integration.rs`、`src/file_clipboard.rs` 当前没有命中直接领域模块指纹；其中 `control.rs` 是 `core_api` 兼容 re-export。

| 区域 | 关键文件 | 当前直接依赖 | 当前状态 | 风险 | 迁移目标 |
| --- | --- | --- | --- | --- | --- |
| Agent session | `src/agent_panel.rs`、`src/settings_window.rs`、`src/app.rs` | 无直接 Agent fingerprint | profile CRUD、conversation、diagnostics、settings 与 session 生命周期均经 `agent_*` capability adapter | 客户端边界 | #336 已完成 Windows 切片 |
| 主壳与跨域编排 | `src/app.rs` | 仅 `diff`、`file_watcher`、`context_menu_model` 直接指纹 | Git/Agent review、普通文件、搜索、设置、Capture/Preview 路由均经 capability adapter；文件监听属于 system-native，Diff/菜单模型属于 UI-only | 客户端边界 | #352 完成 Windows 切片 |
| 文件操作进度 | `src/file_operation_window.rs`、`src/app.rs` | 窗口无直接领域指纹；`app.rs` 仅在设备/Shell 命名空间回退中直接调用 `shell_fs` | 普通本地 copy/move/delete/rename 已迁移到 `files_*`；设备路径保留平台例外 | 客户端边界 / 中 | #279 已完成本地切片；设备能力另立 |
| 压缩/解压进度 | `src/archive_progress_window.rs` | 无直接领域导入 | 已迁移到 `archive_create` / `archive_extract` / `archive_status` / `archive_cancel`；窗口只渲染快照、显示阶段和请求取消 | 客户端边界 | #305 已完成；#277 维持门禁 |
| 搜索 | `src/global_search_window.rs` | 无直接领域指纹 | 已迁移到 `search_names` / `search_content` / `search_cancel` / `search_rebuild` | 客户端边界 | #319 已完成 |
| Git/SVN 窗口与主壳 | `src/git_client_window.rs`、`git_branches_window.rs`、`git_commit_window.rs`、`git_log_window.rs`、`git_rebase_window.rs`、`git_tools_window.rs`、`src/app.rs` | 无 Windows Git 直接指纹 | 高频操作走 canonical `git_*`；clone/remote/push-preview/partial-clone 与 review parse 集中在 `windows_capability_ui` adapter | 客户端边界 | #352 完成 Windows business-debt 清零 |
| 设置与偏好 | `src/settings_window.rs`、`src/app.rs`、`src/table.rs` | 无直接 Agent/tool-registry fingerprint；VCS 展示依赖仍在 | 持久偏好、Agent 设置、Tool policy、Open With MRU 统一通过 `settings_*` / `agent_*` adapter | 客户端边界 | #336 已完成 Agent/设置；updater 由 #320 处理 |
| 预览/编辑/Diff | `src/preview_window.rs`、`src/diff_viewer_window.rs`、`src/text_editor` 相关 UI | 仅 `diff` UI-only 指纹 | Preview/Document/session 类型经 `preview_window_ui` adapter，Editor/Capture 行为未重写 | 客户端边界 | #352 完成 Windows 桥接收口；物理验收仍按 #271 |
| Agent 审核/写入 | `src/agent_review_window.rs`、`src/app.rs` | 无直接 Agent review 指纹 | parse、audit、permission response、reconfirm 与 save-as 经 adapter/document capability；原子多文件 apply 仍由专用审核边界承担 | 客户端边界 | #276 继续评估原子能力契约 |
| Mindmap | `src/mindmap_window.rs`、`src/mindmap_import_window.rs` | 无 Windows Mindmap 直接指纹 | 文档、内容编辑、导入和 Provider 路由已走 Mindmap v11/Core API | 客户端边界 | #337 已完成 Windows 切片 |
| 右键菜单 | `src/context_menu/mod.rs`、`tool_registry_windows.rs`、`open_with_windows.rs` | 仅 `context_menu_model` UI-only 指纹 | tool definitions/catalog/invoke、VCS snapshot/revalidation/control、archive 与 Mindmap detection 已走 capability；原生 handler 枚举为 system-native | 客户端边界 | #344/#347 收口 Windows；native Shell 例外继续验收 |
| 会话/页签/工作区 | `src/tabs.rs`、`src/workspace_window.rs` | `session`/`ui_preferences` 与 `workbench` 指纹已从 tabs 删除；DTO 经 capability adapter 消费 | `session_*`、`document_resolve`、`navigation_resolve`、`window_state_*` 已接入 | 客户端边界 | #323 已收口 Workbench 路由与 DTO 边界 |
| Shell/设备 | `src/shell_fs.rs` | `devices`、`fs`、`platform` | WPD/IShellItem/IFileOperation 系统原生例外；普通文件路径已由 `files_*` 处理 | system-native | #336 registry 验收 + Windows ci:full |
| 纯呈现 helper | `src/agent_permission_ui.rs`、`src/mindmap_ui_model.rs`、`src/control.rs` | 仅呈现/兼容层 | UI-only 或 Core API 兼容层 | 低 | 保持例外，补 shell 验收 |

## macOS 清单

审计结果：15 个 Swift 文件仍直接依赖领域形状 UniFFI；高频域已统一进入 `KiteCapabilityClient.invoke`，但高级 Git、Agent、Archive、Mindmap 和内容域仍保留显式迁移债务。

| 区域 | 关键文件 | 当前直接依赖 | 当前状态 | 风险 | 迁移目标 |
| --- | --- | --- | --- | --- | --- |
| 主模型与跨域编排 | `KiteModel.swift` | 62 个指纹键，剩余 favorites/devices、高级 Git/SVN、updater 和内容域 | files/search/settings/session/navigation/Git-SVN 高频入口已经走 `KiteCapabilityClient` | 中 | #321 完成高频切片；#322 完成内容迁移；#323 完成 Workbench/Provider 路由收口 |
| Agent 会话 | `KiteAgentPanel.swift` | `AgentRuntime` 直接持有；`agentSessionState`、`saveAgentConversation`、profile 查询 | 并非已迁移；直接运行时生命周期仍在 Swift | 高 | #275 持久化；#276 长任务会话；#277 清理例外 |
| Agent 设置 | `KiteAgentSettingsView.swift` | profile CRUD、连接测试、诊断、presets | 通过 UniFFI，但领域方法形状 | 中 | #275 |
| Agent 审核/写入 | `KiteAgentReviewWindow.swift` | apply/reconfirm/materialize/audit/permission | 文件写入和审核路径直接调用 FFI | 高 | #276 |
| 文件操作 | `KiteFileOperationWindow.swift` | 无直接领域指纹 | copy/move/recycle 通过 `files_*` capability 与 operation snapshot | 客户端边界 | #321 已完成 |
| 归档 | `KiteArchiveProgressWindow.swift` | compress/extract + `ArchiveProgressMonitor` | 直接持有进度对象 | 高 | #276 |
| Git/SVN | `KiteModel.swift`、`KiteGitService.swift`、`KiteGitRebaseWindow.swift`、`KiteGitClientWindow.swift`、`KiteGitBranches.swift`、`KiteGitLogWindow.swift`、`KiteGitToolsWindow.swift` | status/diff/stage/unstage/commit/fetch/pull/push 已走 capability；branch/rebase/stash/discard/remote 等仍是领域 FFI | 高频执行已迁移，高级能力等待独立契约 | 中 | #321 高频切片完成；后续按能力补洞 |
| 搜索 | `KiteModel.swift`、`KiteGlobalSearchWindow.swift` | name/content/indexed search、cancel、pause | 搜索状态和取消直接散落在 UI model | 高 | #275 |
| Diff/编辑器/预览 | `KiteDiffViewerWindow.swift`、`TextEditorWindow.swift`、`KitePreviewPane.swift` | `gitDiff`、`openTextDocument`、`saveTextDocument`、自由 FFI preview 函数 | 内容处理分歧 | 中 | #276 |
| 更新器 | `KiteModel.swift` | check/download/progress | 更新状态机在 Swift model 编排 | 高 | #276 |
| 右键菜单 | `KiteContextMenu.swift`、`KiteToolRegistry.swift` | 全局 `composeContextMenu`、VCS menu、tool definitions | 菜单组装与命令执行混合 | 中 | #275 |
| Mindmap | `KiteMindmapWindow.swift`、`KiteMindmapImportWindow.swift` | 全局 mindmap FFI 函数 | 独立 FFI 业务入口 | 高 | #276 |
| 平台系统集成 | `KitePlatform.swift`、`MindmapFileLifecycle.swift` | 全局 FFI 探测 + `FileManager` 原子替换/删除 | 系统交互和文件副作用交错 | 高 | #276 |
| 纯呈现 | SwiftUI/AppKit 布局、材质、焦点、菜单呈现 | 无业务 FFI | UI-only | 低 | 保持 shell 验收 |

## 显式基线更新

- 2026-12-01（#308）：Mindmap advanced-object UI 新增的关系线、外框、概要 typed DTO 直接依赖已显式登记到 `ui-boundary-baseline.json`。这是一次有评审记录的临时例外，不表示 Mindmap UI 已完成能力客户端迁移；最终移除目标仍是 #276 的 `mindmap_ffi` 指纹清零。`mindmap_ui_perf` 属于纯 UI instrumentation，已加入 UI-only 模块例外。
- 2026-12-02（#321）：新增通用 `invokeCapability` UniFFI 边界和 `KiteCapabilityClient.swift`；checker 将其识别为客户端适配层，同时继续冻结所有领域形状 UniFFI 调用。基线删除 29 个 macOS 指纹键、51 个调用，没有新增条目。
- 2026-12-02（#323）：`document_providers_list`、`document_resolve` 与 `view_kind` 进入统一能力契约；`src/tabs.rs` 的 6 个 `workbench` 指纹键、12 个调用迁至 Windows capability adapter。基线 `546 → 540`，没有新增键。

## 迁移目标拆分

### #275：高频业务域

优先把以下 Windows 与 macOS 调用收口到统一 `CoreRequest` / 能力客户端：

1. 文件 list/stat/read 与复制、移动、删除、重命名、冲突处理。
2. 名称/内容/索引搜索、范围、结果分页和取消。
3. Git/SVN 状态、查询、高频变更、进度和取消。
4. 设置、偏好、页签、会话、导航状态。
5. Workbench、Document、EditorProvider。

验收时优先删除基线中的 `fs`、`file_operation`、`search_*`、`git_*`、`vcs`、`session`、`ui_preferences` 指纹。

### #276：长任务和系统能力

优先处理：

1. ZIP/TAR.GZ 压缩和解压的 operation id、进度、取消和恢复。
2. 图片、文本、代码和 Markdown 预览。
3. 编辑器保存、冲突检测和恢复。
4. 更新检查、下载、校验和安装编排。
5. 会改变文件或平台状态的系统集成。
6. macOS Agent runtime 长任务生命周期。

验收时优先删除 `archive`、`preview`、`text_editor`、`updater`、`agent_review`、`mindmap_ffi` 以及 Swift `AgentRuntime` 指纹。

### #277：边界门禁和例外清理

- 保留并收紧 `.github/scripts/check-ui-boundary.py`。
- 每完成一个能力迁移，只允许基线缩小。
- 删除不再需要的 UI-only 例外说明。
- 在平台架构和功能矩阵中记录“能力已迁移”，而不是只记录“UI 可用”。

## 已保护的首批边界

当前 checker 已把以下文件作为 P4 pilot surface：

| 平台 | 文件 | 说明 |
| --- | --- | --- |
| Windows | `src/agent_panel.rs` | session 生命周期已经使用 `CoreClient`；任何新增直接领域调用都会失败 |
| Windows | `src/archive_progress_window.rs` | 归档进度窗口已迁移到 `archive_*`，基线中不再保留该文件的直接领域指纹 |
| Windows | `src/file_operation_window.rs` | 文件操作进度窗口已迁移到 `files_*`，基线中不再保留该文件的直接领域指纹 |
| macOS | `apps/macos/Sources/KiteAgentPanel.swift` | 先冻结直接 `AgentRuntime` 和领域形状 FFI 调用扩充，真实迁移仍在 #276/#277 |

“已保护”不等于“已合规”。
基线中的现有调用仍然是迁移债务。

## 门禁行为

默认检查：

```bash
python3 .github/scripts/check-ui-boundary.py
```

输出：

- 新增直接依赖：失败并列出 `+ path: fingerprint`；
- 直接依赖减少但基线未收缩：失败并列出 `- path: fingerprint`；
- 基线完全一致：通过，并报告 Windows/macOS 文件数和指纹数。

显式更新基线：

```bash
python3 .github/scripts/check-ui-boundary.py --write-baseline
```

只有以下情况可以更新：

1. 完成一次真实能力迁移并删除旧调用；
2. 新增了经过架构评审的 UI-only 例外；
3. 基线指纹格式发生版本化变更。

## 已知限制

- 这是静态文本/路径级检查，不做 Rust 或 Swift 类型解析。
- 通过已导入类型实例调用的新方法可能不在首个指纹中；需要 code review 和后续 AST/编译期约束补强。
- UniFFI `KiteCore` 方法名仍按领域命名；门禁能阻止无评审扩张，但不能替代把接口改成统一 Core API 请求/结果。
- 纯系统 UI、AppKit 呈现和 GPUI 交互仍按 UI-only 规则人工审查。
- Windows 归档和文件操作窗口目前由 GPUI 单元测试覆盖请求映射和快照投影；尚无自动化桌面点击测试验证取消按钮、隐藏后继续轮询、真实目录选择器和原生回收站流程。
- Windows 设备/Shell 命名空间文件操作仍是 `shell_fs` 平台边界，不在本轮普通文件系统 `files_*` 迁移范围内。
- macOS 归档窗口和其余 UI 域仍保留直接领域路径；本审计不把 macOS 归档标记为已迁移，也不关闭 #277。

## 后续验收

```bash
python3 .github/scripts/check-ui-boundary.py
python3 .github/scripts/check-ui-boundary.py --release-readiness
bash .github/scripts/check-feature-matrix.sh
bash .github/scripts/check-feature-matrix.sh --release-readiness
cargo fmt --all -- --check
git diff --check
```

能力迁移 PR 还应运行对应 CLI fixture、Core API contract 和平台构建/回归。
