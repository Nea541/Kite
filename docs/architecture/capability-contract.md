# Kite 能力契约与 CLI 验收

- 状态：已采纳
- 决策：[Issue #259](https://github.com/wyz541/Kite/issues/259)
- 来源：[Discussion #258](https://github.com/wyz541/Kite/discussions/258)
- 上位原则：[Kite 项目宪法](../design/manifesto.md)
- 相关文档：[Core API](core-api.md)、[跨平台架构](platforms.md)、[UI 能力边界审计](ui-capability-boundary-audit.md)

## 结论

Kite 的每项业务能力先定义 UI 无关、可由 `kite-cli` 调用、可回归测试的 Core API 契约。

Windows GPUI 与 macOS SwiftUI 是同一能力层的原生调用方，不是业务规则的独立实现者。

```text
领域实现
  fs / vcs / search / agent / settings / ...
                    │
                    ▼
              Core API
  能力注册表 + Schema + 执行上下文 + 结果/错误
          ┌─────────┼──────────────┐
          ▼         ▼              ▼
      kite-cli   kite-mcp    Windows GPUI / macOS SwiftUI
      强制脚本面   自动化面       原生调用方
```

CLI 不是另一套业务入口。
CLI 是能力契约的可执行验收面。

UI 不通过启动 CLI 子进程调用业务能力。
UI 通过进程内 `CoreClient`、UniFFI 或等价的能力客户端调用同一 Core API。

## 适用范围

本约束适用于：

- 所有已实现能力。
- 所有新增和重构能力。
- Windows 与 macOS UI。
- `kite-cli` 与 `kite-mcp`。
- Core、平台对等和发布验收。

已有实现不永久豁免。
未迁移能力必须保留在迁移清单中，不能因为 UI 已可用就视为架构完成。

## 能力边界

### 业务核心

领域实现负责真实业务规则、状态机、持久化和外部依赖调用。

领域实现可以按文件、Git/SVN、搜索、设置、Agent、归档、更新器等域拆分。
领域实现不包含 CLI 参数、MCP 消息或 GPUI/SwiftUI 状态。

### Core API

Core API 是业务能力的唯一分发层。

每项能力必须：

- 有稳定能力标识。
- 有可验证的输入 Schema。
- 有机器可读的输出。
- 声明副作用、只读、破坏性、幂等和可取消语义。
- 返回稳定错误码、错误分类和恢复建议。
- 对长任务提供状态、事件、取消或恢复点。

#### 结果与幂等语义

- `CoreResult.changed` 表示当前成功调用是否改变了业务或可观察状态，不从 `readOnlyHint` 推断。
- 每个 dispatch 分支必须显式声明结果是否发生变更；只读查询返回 `false`。
- 消费事件或排空事件队列只有在本次确实取走事件时才算变更。
- 幂等 replay 返回首次成功调用的缓存结果，但设置 `idempotent_replay=true` 且 `changed=false`，因为 replay 不执行新的副作用。
- 注解只描述权限和调用策略，不能替代真实执行结果。

#### #251 Mindmap（Core API v11）

- `mindmap_content` 对指定 sheet 的工作副本计算场景/样式或生成编辑结果，不写盘。macOS 自动保存、显式保存及撤销/重做只通过 `document_save`，由 Core 先检查 revision、内容哈希及磁盘状态。
- `mindmap_import_inspect` 列出格式、检测来源或生成只读预览；`mindmap_import_convert` 要求非空执行幂等键、确认及与预览匹配的 SHA-256。不允许覆盖时由原子提交保证目标不被替换。提交后来源不可读或已变化时返回已生成路径及 `source_unchanged=false`，不把成功写入报为失败。导入能力不改变 DOCX、XLSX 或未知格式的普通打开路由。
- 转换窗口在同一来源哈希、选项、输出和覆盖决策下重用幂等键；任一项变化即换键。导入错误保留结构化 `source_changed`、`unsupported_format`、`invalid_source`、`target_exists`、`write_failed`、`invalid_options`、`limit_exceeded`，调用方不必解析提示文案。
- 契约快照在本地显式更新并审阅；CI 只比对。真实 CLI/MCP 测试覆盖工具发现、预览、生成及不写盘的内容编辑。
- macOS 静态边界 #251 三条例外已删除，Windows 五条保留。静态审计、候选提交的行为验收、全局 release readiness 是不同门禁，不能互相替代。

### CLI

`kite-cli` 是能力的强制可执行契约。

每项可查询或可改变业务状态的能力必须能通过 CLI 在无 UI 环境完成成功路径。

CLI 必须：

- 只调用 Core API，不直接调用领域实现。
- 将业务结果写到 stdout。
- 将结构化错误和诊断写到 stderr。
- 使用稳定退出码。
- 支持 trace、deadline、只读和确认等通用执行语义。
- 使用临时 fixture 执行可重复的回归测试。

通用 `kite-cli call <tool>` 是契约基线。
友好子命令只提供调用糖，不得添加私有业务逻辑。

### MCP

`kite-mcp` 是同一能力注册表的机械化协议适配。

MCP 不从独立工具清单维护业务能力。
MCP 不成为第二事实源。
不支持 MCP 的能力必须说明原因，不能静默消失。

### UI

Windows GPUI 与 macOS SwiftUI 负责：

- 输入、焦点、选择和拖拽。
- 布局、材质、动画和无障碍。
- 加载、空、错误和确认状态。
- 将用户意图转换为同一能力请求。
- 展示 Core API 返回的数据、状态、错误和恢复动作。

UI 不得：

- 复制 Core API 的业务校验或状态机。
- 把长期业务状态只保存在组件内存。
- 通过直接写 store/runtime 绕过分发层。
- 在渲染层硬编码另一套领域规则。
- 用 UI 自动化结果替代能力契约测试。

## 能力契约模板

新增能力应在设计或实现 Issue 中填写以下信息：

| 字段 | 要求 |
| --- | --- |
| 能力标识 | 稳定工具名，例如 `files_copy`、`git_status` |
| 用户意图 | 一句话描述用户要完成的业务动作 |
| 输入 | 字段、类型、默认值、约束和错误 |
| 输出 | 机器可读结果，不包含平台文案 |
| 副作用 | 读取、变更、破坏性、幂等、可取消 |
| 错误 | 稳定错误码、分类、可重试性和恢复建议 |
| 状态 | 最新业务快照或操作 id |
| 恢复点 | 长任务的部分结果、取消和恢复位置 |
| CLI | 成功、失败和只读模式示例 |
| UI 映射 | Windows/macOS 调用同一能力的入口 |
| 测试 | fixture、正常、边界、错误和权限场景 |

示意：

```text
能力标识: files_copy
用户意图: 将一组文件或目录复制到目标目录
输入: sources, destination, conflict_policy
输出: operation_id, copied, skipped, conflicts
副作用: 写入文件系统；非破坏性；可取消
错误: not_found, conflict, permission_denied, timeout
恢复点: operation_id
CLI: kite-cli files copy ...
UI: Windows 右键菜单；macOS 右键菜单
测试: 临时目录中的成功、冲突、只读和取消
```

## UI-only 例外

纯呈现或纯平台交互可以保留在 UI shell：

- 布局和窗口尺寸。
- 动画、材质和主题渲染。
- 悬停、焦点、键盘路由和输入法。
- 原生菜单、对话框和系统 UI 的呈现方式。
- 屏幕阅读器与无障碍表达。

例外必须满足：

1. 不拥有独立业务规则。
2. 不保存长期业务状态。
3. 不直接修改文件、会话、设置或外部进程。
4. 有明确的 shell 验收方式。
5. 在相应设计或架构文档中可见。

如果 UI 操作最终改变持久设置、会话、文件或外部进程，其业务部分仍必须有能力契约。

## Definition of Done

一项业务能力只有同时满足以下条件才算完成：

- [ ] 能力已在统一注册表中有稳定标识和 Schema。
- [ ] 业务规则位于 UI 无关的领域实现，经 Core API 分发。
- [ ] `kite-cli` 可在无 UI 环境完成成功路径。
- [ ] 有临时 fixture 的正常、边界、错误、只读和确认测试。
- [ ] `kite-mcp` 可发现并调用，或有明确的不适用说明。
- [ ] Windows/macOS UI 映射到同一个能力。
- [ ] 错误、取消、超时和恢复语义已定义。
- [ ] 文档、功能矩阵和 PR 检查项已更新。
- [ ] UI-only 例外已登记，或以 shell 验收覆盖。

UI 截图、录屏和平台 E2E 是补充证据，不是能力是否存在的首要证明。

## 现有能力迁移清单

| 领域 | 当前状态 | 目标 |
| --- | --- | --- |
| Agent profile/session/settings | CLI/MCP 已覆盖；Windows profile CRUD、conversation、diagnostics、settings 已通过 capability/adapter；macOS 仍有 AgentRuntime/profile/settings 直连 | #336 完成 Windows 收口；macOS 由 #321/#322 继续 |
| 文件 list/stat/read | CLI/MCP 已覆盖；Windows 普通文件路径已迁移，Shell 设备命名空间为 system-native；macOS 仍有残余 `fs` business-debt | #275 清除 macOS 残余直接 `fs` 路径 |
| 文件复制/移动/删除/重命名 | Core、CLI、MCP、Windows/macOS UI 已迁移 | 保持 fixture 与 UI operation snapshot 回归 |
| 搜索 | Core、CLI、MCP、Windows/macOS UI 已迁移 | 保持取消、索引和结果截断 fixture |
| Git/SVN 已支持路径 | status/diff/history/stage/unstage/commit/fetch/pull/push/clean、SVN 写操作与 operation 已进入双平台 | 保持同一 capability id 和失败语义 |
| Git 高级路径 | Windows 高级窗口与 `app.rs` 已无 Git 直接指纹；clone/remote 管理、push preview 与 partial-clone 清理集中在 `windows_capability_ui` adapter，branch/tag/worktree、stash/reset/revert/cherry-pick、rebase 与 structured diff 使用 canonical `git_*`；macOS 高级 Git/SVN UI 仍有业务债 | 为剩余高级 adapter 动作补跨平台独立契约；继续清除 macOS release-blocking fingerprint |
| 设置/会话/导航 | `settings_*`、`session_*`、`navigation_resolve`、`window_state_*` 已进入双平台 | 保持 revision/冲突/恢复 fixture |
| 压缩/解压 | `archive_*` Core、CLI、MCP、Windows/macOS UI 已迁移 | 保持 operation/cancel fixture |
| 截图/标注/OCR/长任务 | `capture.*`、`annotation.*`、`ocr.*`、`recording.gif`、`output.*`、Pin 与 CaptureHistory 已进入 Core API、CLI 和 MCP；Windows headless 已实测，双端桌面与 macOS runtime 待验收；见 [Capture / Preview 验收](capture-acceptance.md) | 完成 Windows 桌面矩阵与 macOS Xcode/TCC/runtime 验收后再关闭 #272 |
| 预览/编辑器 | `preview_inspect` 与 `document_*` 已迁移现有双平台内容宿主 | #271/#315 独立 Preview/Edit 宿主另行验收 |
| Workbench/EditorProvider | `session_*`、`document_providers_list`、`document_resolve`、`document_*` 已进入双平台 | 保持同一 session/document fixture；不得恢复 UI provider 枚举 |
| 更新器 | `updater_*` Core、CLI、MCP、Windows/macOS UI 已迁移 | 物理 macOS replacement/Gatekeeper/rollback 仍需人工验收 |
| Agent review 写入 | Windows `app.rs` parse 已走 adapter；save-as 走 document capability；原子多文件 apply/reconfirm/permission/audit 仍由专用审核边界承担 | #276 建立缺失的原子能力，或继续保留明确高风险例外 |
| Mindmap provider | Windows 已通过 Mindmap v11/Core API 收口；macOS 仍有静态直连业务债 | 清除 macOS release-blocking fingerprint 后，再评估全局发布门禁 |
| 右键菜单/tool catalog | 菜单渲染保持 UI-only；tool definitions/catalog/invoke 已进入 canonical capability；Windows Shell handler 与 native menu 保持 system-native；VCS snapshot/revalidation/control 已由 `vcs_menu_*` 接管 | 保持 stale-revision、confirmation、native menu 和 Shell handler 验收 |
| 设备/Shell | OS 原生命名空间和选择器 | `system-native` 例外，需平台 shell 验收，不伪装成普通 files_* |
| 窗口材质/动画/焦点/输入法 | 纯 UI 能力 | `ui-only` 例外，需 shell smoke，不得持有业务状态 |
| UI 边界门禁 | 160 keys / 191 calls；29 条机器可读规则；106 keys / 116 calls 仍 release-blocking（全部为 macOS） | Windows 已清零；继续只减不增，release readiness 必须为零 blocker |

状态以代码和验收证据为准。
本表不能替代真实迁移。

#### Windows VCS menu（Core API v16）

- `vcs_menu_snapshot` 返回目标路径、repository、head/change/operation 与精确 `state_revision`；调用方不得从 UI 重新推导 VCS 状态。
- `vcs_menu_revalidate` 只读校验 action 产生时的 revision；仓库状态变化返回 `vcs_state_stale` 和 expected/actual revision。
- `vcs_menu_control` 仅支持 Git recovery 的 `continue` / `skip` / `abort`，派发前重新校验 revision，并要求 destructive confirmation；stale 请求不会启动命令。
- `core_api_vcs` 的临时 Git fixture 覆盖 fresh、stale、未确认和 stale-control fail-closed。Windows context menu 与 app 只消费 adapter 投影，不再直接调用 VCS menu 领域函数。

## 强制执行

### 当前门禁

- PR 模板要求说明能力契约、CLI 验收和 UI 映射。
- 文档要求新能力先进入 Core API。
- Core API 注册表是 CLI/MCP 的共同来源。
- `tool_specs()` Schema 快照在 CI 中校验。
- CLI `list-tools` 与 MCP `tools/list` 必须和同一注册表一致。
- UI 直接领域依赖使用 `.github/scripts/check-ui-boundary.py`、提交基线和 `.github/scripts/ui-boundary-exceptions.json` 校验；新指纹失败，旧指纹未收缩也失败。
- 每个 baseline fingerprint 必须且只能匹配一条例外规则；业务债必须 `release_blocking=true` 并链接 owning issue。
- Core CI 运行 CLI/MCP/FFI/Workbench/Session 契约测试与 Agent redaction；CI 内禁止写 contract snapshot。
- 发布流程运行 `check-feature-matrix.sh --release-readiness` 与 `check-ui-boundary.py --release-readiness --check-open-parity-prs`。

### 后续加固

- 按 [UI 能力边界审计](ui-capability-boundary-audit.md) 清空 release-blocking 业务债。
- 将只读、确认、deadline、幂等和错误码纳入统一契约测试。
- 保持 README 能力契约矩阵与实际 CLI/MCP/UI 状态一致。

## 迁移波次

### P0：约束与基线

- 采纳能力契约先行原则。
- 写入项目宪法和架构文档。
- 建立迁移清单与 PR 门禁。

### P1：硬化 Core API

- [x] Schema 版本与注册表快照。
- [x] `CoreResult.changed` 真实业务语义与幂等 replay 语义。
- [ ] 统一其余错误、取消和超时语义。
- [x] CLI/MCP 自动发现与漂移检查。

### P2：高频业务域

- 文件操作。
- 搜索。
- Git/SVN。
- 设置、会话和导航。
- Workbench 与 EditorProvider。

### P3：长任务和系统能力

- 归档。
- 预览与编辑器。
- 更新器。
- 会改变业务状态的系统集成。

### P4：收紧边界

- [x] 盘点 Windows/macOS UI 直接领域依赖。
- [x] 建立静态基线门禁与 CI 检查。
- [x] 记录首批受保护边界和迁移目标。
- [ ] 移除已迁移 UI 的直接领域依赖。
- [ ] 清理临时例外。
- [ ] 新功能默认不能绕过契约门禁。

## 非目标

- 不把 Kite 变成只有 CLI 的产品。
- 不要求 CLI 表达动画、布局和材质。
- 不让 CLI 或 MCP 成为新的业务事实源。
- 不为每个纯 UI 控件机械创建命令。
- 不要求 UI 通过启动 CLI 子进程调用业务能力。

## 评审问题

1. 这是业务能力、UI-only 呈现，还是对外部工具的调用？
2. 能力标识、输入、输出和副作用是否明确？
3. 是否已通过 `kite-cli` 完成无 UI 成功路径？
4. Windows 和 macOS 是否调用同一能力？
5. 是否有临时 fixture 回归测试？
6. 错误、取消、超时和恢复是否有稳定语义？
7. 是否存在 UI-only 例外，验收方式是什么？
8. 功能矩阵和迁移清单是否需要更新？

任一问题没有明确答案时，能力未完成。

## 验收

```bash
# UI 能力边界基线与发布阻断审计
python3 .github/scripts/check-ui-boundary.py
python3 .github/scripts/check-ui-boundary.py --release-readiness

# Core API 契约快照与 CLI/MCP/FFI/Workbench/Session 注册表一致性
cargo test --locked --test core_api_contract
cargo test --locked --test core_api_cli --test core_api_mcp --test core_api_ffi --test core_api_workbench --test core_api_session
cargo test --locked --test agent_redaction

# Core API 单元测试
cargo test --locked --lib core_api::tests
```

平台相关能力必须补充 Windows/macOS 的真实 CLI 或平台验收证据。
