# Kite 设置、会话与导航能力契约

- 状态：P2.3 Core API、CLI、MCP 已实现；Windows/macOS UI 迁移待 P4
- 父任务：[Issue #275](https://github.com/wyz541/Kite/issues/275)
- 能力实现：[Issue #287](https://github.com/wyz541/Kite/issues/287)
- Workbench 会话消费方：[Issue #245](https://github.com/wyz541/Kite/issues/245)
- 上位约束：[能力契约与 CLI 验收](capability-contract.md)
- Core API：[Kite Core API 与多端外壳](core-api.md)
- 跨平台边界：[Kite 跨平台架构](platforms.md)

## #323 Workbench 消费约束

- Workbench 模式和文档 Tab 的恢复身份只通过 `session_get/save/restore`；UI 不得直接读写 `session.json` 或复制 v2 schema。
- `session_restore` 只修复路径和返回恢复计划，不打开文档、不计算正文 hash，也不持久化 dirty/revision。
- Documents 恢复后必须按 `path + provider_id` 提示调用 `document_open`，再调用 `document_status` 获取修订和冲突状态。
- `document_providers_list` / `document_resolve` 属于文档能力域，不是 Session 的替代；Provider 能力和 `view_kind` 不得写入 Session 业务状态。
- 当前 `core_api_workbench` fixture 将 Session v2 与 Document capability 放在同一 CoreApi 会话中验证，后续平台 UI 验收复用同一顺序。

## 结论

设置、偏好、页签、会话、导航和窗口状态必须收敛为 UI 无关的 Core API 能力。

`kite-cli`、`kite-mcp`、Windows GPUI 和 macOS SwiftUI 只负责把用户意图转换为能力请求，并展示同一份规范化状态、迁移结果、路径修复、错误码和恢复建议。任何 UI 都不得继续直接写 `ui.json`、`session.json`、`UserDefaults`、平台窗口存储或自行实现另一套页签恢复规则。

```text
配置 / 会话存储适配器
        │
        ▼
settings_* / session_* / navigation_resolve / window_state_*
   Schema + revision + migration + path repair + errors
        ┌───────────────┼────────────────┐
        ▼               ▼                ▼
    kite-cli         kite-mcp      Windows / macOS UI
```

Core API、CLI 与 MCP 已按本契约实现并有临时 fixture 回归；Windows/macOS UI 迁移和 #245 的完整 Workbench 模型仍由各自 Issue 跟踪，因此 #287 保持 open。

## 规范能力标识

| Capability id | 分组 | 用户意图 | 只读 | destructive hint | 幂等语义 | 可取消 | 确认 | `changed` |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| `settings_get` | settings | 读取规范化设置与 revision | 是 | 否 | 天然幂等 | 否 | 否 | 总是 `false` |
| `settings_update` | settings | 合并或替换设置并持久化 | 否 | 否 | 相同内容不重复修改 | 否 | 否 | 文档实际变化时为 `true` |
| `settings_reset` | settings | 将指定设置组恢复默认值 | 否 | 是 | 重复 reset 不重复推进 revision | 否 | 是 | 文档实际变化时为 `true` |
| `session_get` | session | 读取已存会话，不做路径修复 | 是 | 否 | 天然幂等 | 否 | 否 | 总是 `false` |
| `session_save` | session | 原子保存完整会话文档 | 否 | 否 | 相同内容不重复修改 | 否 | 否 | 文档实际变化时为 `true` |
| `session_restore` | session | 迁移、校验并生成恢复计划 | 是 | 否 | 天然幂等 | 否 | 否 | 总是 `false` |
| `navigation_resolve` | navigation | 将用户输入解析为可导航目标 | 是 | 否 | 天然幂等 | 否 | 否 | 总是 `false` |
| `window_state_get` | window | 读取某个稳定窗口键的几何状态 | 是 | 否 | 天然幂等 | 否 | 否 | 总是 `false` |
| `window_state_update` | window | 保存某个稳定窗口键的几何状态 | 否 | 否 | 相同内容不重复修改 | 否 | 否 | 文档实际变化时为 `true` |

补充规则：

1. 上表九个名称是唯一规范 id。不得新增 `preferences_get`、`tabs_save`、`navigate_to_path` 或 `window_bounds_set` 等并行公共能力。
2. `settings_update`、`settings_reset`、`session_save`、`window_state_update` 的 CLI/MCP 写调用必须提供非空 `idempotency_key`。同一 key 重放返回首次结果并设置 `idempotent_replay=true`、`changed=false`。
3. 这些能力都是快速本地状态操作，不提供运行中取消。`settings_reset` 的破坏性来自覆盖用户设置，必须 `ExecutionContext.confirmed=true`；普通偏好切换不要求确认。
4. `session_restore` 和 `navigation_resolve` 只读，不创建目录、不修改路径、不改写会话。迁移或修复完成后是否持久化，由调用方随后调用 `session_save` 决定。
5. `CoreResult.changed` 必须反映实际持久化文档是否变化。设置成相同值、重复 reset、同内容 session save、同内容窗口状态更新都返回 `false`。

## 通用 JSON 与 revision 约定

所有能力输入输出使用 `snake_case`。时间字段使用 Unix 毫秒。路径是 UTF-8 字符串。未知字段在输入中默认拒绝，除非该嵌套对象明确标记为 provider-owned。

Core API 仍返回统一 `CoreResult`：

```json
{
  "trace_id": "trace-settings-001",
  "data": {},
  "state": null,
  "changed": false,
  "idempotent_replay": false,
  "recovery_point": null
}
```

每个持久文档有稳定 `schema_version` 和不透明 `revision`：

- `revision` 使用 `rev_` 前缀，只用于并发控制和变更检测，格式不属于调用方业务。
- 任何内容变化生成新 revision；无变化不得生成新 revision。
- 写能力可接收 `expected_revision`。它与当前 revision 不一致时返回 `*_revision_conflict`，不得覆盖。
- 不传 `expected_revision` 时允许写入，但跨进程并发为 last-writer-wins。UI 和自动化客户端应始终传入最近一次读取的 revision。
- 文件写入必须先写同目录临时文件、flush/sync，再原子替换；保留一个已知良好的备份。备份读取失败不能阻止应用启动。
- 读取主文件失败时可按能力选择读取备份。输出必须通过 `source=primary|backup|default|none` 和 warning 明确来源。

## 存储位置与测试注入

生产默认位置：

| 文档 | Windows | macOS |
| --- | --- | --- |
| 设置 | `%APPDATA%\Kite\ui.json` | `~/Library/Application Support/Kite/ui.json` |
| 会话 | `%LOCALAPPDATA%\Kite\session.json` | `~/Library/Application Support/Kite/session.json` |
| 窗口状态 | `%LOCALAPPDATA%\Kite\window-state.json` | `~/Library/Application Support/Kite/window-state.json` |

兼容与测试覆盖路径：

- `KITE_UI_PREFERENCES_PATH` 覆盖设置文件路径。
- `KITE_SESSION_PATH` 覆盖会话文件路径。
- `KITE_WINDOW_STATE_PATH` 覆盖窗口状态文件路径。
- CLI 友好入口可增加 `--config-dir` 糖，把三个路径同时指向该目录；Core API 只接受实际的文档内容或显式存储配置，不读取 UI 私有变量。
- fixture 必须使用独立临时目录和上述环境覆盖，禁止读取或修改真实用户配置。

文件边界建议：

| 文档 | 最大字节 | 最大逻辑项 |
| --- | ---: | --- |
| 设置 | 64 KiB | 512 个路径规则、128 个仓库规则 |
| 会话 | 2 MiB | 64 个 Workspace、每个 Workspace 64 个 Tab |
| 窗口状态 | 64 KiB | 64 个窗口键 |

超过大小上限返回 `*_too_large`，不得截断后静默保存。

## 设置文档

### 规范化结构

`settings_get`、`settings_update` 和 `settings_reset` 的 `settings` 使用同一 `SettingsDocument`：

```json
{
  "schema_version": 1,
  "revision": "rev_01JABCDEFSETTINGS",
  "updated_at_unix_ms": 1764561600000,
  "startup": {
    "restore_session": true
  },
  "appearance": "system",
  "layout": {
    "sidebar_visible": true,
    "preview_visible": true,
    "column_details_visible": false,
    "date_column_visible": true,
    "kind_column_visible": true,
    "size_column_visible": true,
    "column_width": 320
  },
  "columns": {
    "default_rule": {
      "sort": {
        "key": "name",
        "ascending": true
      },
      "group": "none",
      "collapsed_groups": []
    },
    "rules": {}
  },
  "git": {
    "auto_fetch": false,
    "auto_fetch_minutes": 15,
    "branch_favorites": {},
    "protected_patterns": {}
  },
  "tools": {
    "pinned": [],
    "hidden": [],
    "order": [],
    "recent": [],
    "recent_applications": []
  }
}
```

字段约束：

| 字段 | 类型 | 默认值 | 约束 |
| --- | --- | --- | --- |
| `startup.restore_session` | boolean | `true` | 控制是否调用 `session_restore` |
| `appearance` | `system` / `light` / `dark` | `system` | 仅表示偏好，不携带平台主题对象 |
| `layout.sidebar_visible` | boolean | `true` | 全局偏好 |
| `layout.preview_visible` | boolean | `true` | 全局偏好 |
| `layout.column_details_visible` | boolean | `false` | 全局偏好 |
| `layout.date_column_visible` | boolean | `true` | 全局偏好 |
| `layout.kind_column_visible` | boolean | `true` | 全局偏好 |
| `layout.size_column_visible` | boolean | `true` | 全局偏好 |
| `layout.column_width` | integer | `320` | `240..480` |
| `columns.default_rule.sort.key` | `name` / `vcs` / `modified` / `kind` / `size` | `name` | 固定枚举 |
| `columns.default_rule.sort.ascending` | boolean | `true` | 排序方向 |
| `columns.default_rule.group` | `none` / `kind` / `extension` / `modified` | `none` | 固定枚举 |
| `columns.rules` | object | `{}` | key 为规范化绝对路径；最多 512 项 |
| `git.auto_fetch` | boolean | `false` | 自动 fetch 开关 |
| `git.auto_fetch_minutes` | integer | `15` | `5..240` |
| `git.branch_favorites` | object | `{}` | key 为规范化仓库根；最多 128 项 |
| `git.protected_patterns` | object | `{}` | 每个仓库为字符串数组 |
| `tools.pinned` / `hidden` / `order` / `recent` / `recent_applications` | string[] | `[]` | tool/Open With application id；recent 由 Core 截断 |

规范化规则：

- Windows 路径规则 key 使用规范路径并小写；macOS 使用规范路径并保留大小写。
- 映射数组去重并保留稳定顺序；`collapsed_groups` 排序后输出。
- 超出范围但不破坏安全的标量值按现有实现 clamp；未知枚举和错误类型返回 `settings_invalid_value`，不得静默替换。
- `schema_version`、`revision`、`updated_at_unix_ms` 由 Core 管理，`settings_update` 不允许调用方修改。
- 设置文档只包含偏好，不包含会话、窗口几何、Agent 凭据、Git 凭据或 UI 组件实例。
### `settings_get`

输入：

```json
{
  "include_defaults": true
}
```

成功 `data`：

```json
{
  "found": true,
  "source": "primary",
  "settings": {
    "schema_version": 1,
    "revision": "rev_01JABCDEFSETTINGS",
    "updated_at_unix_ms": 1764561600000,
    "startup": {
      "restore_session": true
    },
    "appearance": "system",
    "layout": {
      "sidebar_visible": true,
      "preview_visible": true,
      "column_details_visible": false,
      "date_column_visible": true,
      "kind_column_visible": true,
      "size_column_visible": true,
      "column_width": 320
    },
    "columns": {
      "default_rule": {
        "sort": {
          "key": "name",
          "ascending": true
        },
        "group": "none",
        "collapsed_groups": []
      },
      "rules": {}
    },
    "git": {
      "auto_fetch": false,
      "auto_fetch_minutes": 15,
      "branch_favorites": {},
      "protected_patterns": {}
    },
    "tools": {
      "pinned": [],
      "hidden": [],
      "order": [],
      "recent": [],
      "recent_applications": []
    }
  },
  "warnings": []
}
```

语义：

- 文件不存在时返回完整默认文档、`found=false`、`source=default`，不创建文件。
- 主文件损坏但备份有效时返回备份内容、`source=backup` 和 `settings_backup_recovered` warning。
- `include_defaults=false` 只隐藏文档中未显式持久化、由默认值补齐的字段；推荐 UI 使用 `true`，避免自行补默认值。
- 该能力不修复或重写文件。
- 只读模式可调用。

### `settings_update`

输入：

```json
{
  "expected_revision": "rev_01JABCDEFSETTINGS",
  "mode": "merge",
  "settings": {
    "appearance": "dark",
    "layout": {
      "sidebar_visible": false,
      "column_width": 360
    }
  }
}
```

语义：

- `mode=merge`：按顶层分组和对象字段深度合并；数组和 map 字段整体替换；不允许 `null` 作为删除指令。
- `mode=replace`：`settings` 必须是完整 `SettingsDocument` 内容，但 Core 忽略并重新生成 revision 和更新时间。
- 省略 `expected_revision` 时允许写入，但只适合单进程 UI；自动化必须传 revision。
- 无实际变化时返回当前文档、`changed=false`，不推进 revision。
- 成功 `data` 形状与 `settings_get` 相同，并增加 `changed_fields`：

```json
{
  "found": true,
  "source": "primary",
  "settings": {
    "schema_version": 1,
    "revision": "rev_01JABCDEFSETTINGS2",
    "updated_at_unix_ms": 1764561601000,
    "startup": {
      "restore_session": true
    },
    "appearance": "dark",
    "layout": {
      "sidebar_visible": false,
      "preview_visible": true,
      "column_details_visible": false,
      "date_column_visible": true,
      "kind_column_visible": true,
      "size_column_visible": true,
      "column_width": 360
    },
    "columns": {
      "default_rule": {
        "sort": {
          "key": "name",
          "ascending": true
        },
        "group": "none",
        "collapsed_groups": []
      },
      "rules": {}
    },
    "git": {
      "auto_fetch": false,
      "auto_fetch_minutes": 15,
      "branch_favorites": {},
      "protected_patterns": {}
    },
    "tools": {
      "pinned": [],
      "hidden": [],
      "order": [],
      "recent": [],
      "recent_applications": []
    }
  },
  "changed_fields": [
    "appearance",
    "layout.sidebar_visible",
    "layout.column_width"
  ],
  "warnings": []
}
```

### `settings_reset`

输入：

```json
{
  "expected_revision": "rev_01JABCDEFSETTINGS2",
  "groups": [
    "appearance",
    "layout"
  ]
}
```

`groups` 可取 `startup`、`appearance`、`layout`、`columns`、`git`、`tools`。空数组无效；全部恢复使用：

```json
{
  "groups": [
    "all"
  ]
}
```

语义：

- 只重置列出的组，未列出的组保持不变。
- `all` 与任何其他值同时出现时返回 `settings_invalid_value`。
- 从备份恢复、默认值应用和内容变化遵循 `settings_update` 相同规则。
- 该能力标记 `destructiveHint=true`，CLI/MCP 缺少显式确认返回 `confirmation_required`；UI 必须显示影响范围。
- 已经是默认值时返回当前文档、`changed=false`。
- 输出形状与 `settings_update` 相同，并包含 `reset_groups`。

## 设置 schema 版本、迁移与默认恢复

设置 `schema_version` 当前为 `1`，Workbench 会话 `schema_version` 当前为 `2`，两者独立演进。

迁移规则：

1. 相同 `schema_version`：校验并规范化，不改写。
2. 低版本且存在已声明迁移链：在内存中逐级迁移到当前版本；迁移后正常返回，下一次显式写入才持久化。
3. 缺少字段：使用对应版本默认值补齐。
4. 未知字段：旧版本迁移时可保留为 warning；当前版本输入默认拒绝，避免拼写错误静默进入配置。
5. 高于当前版本：返回 `settings_schema_unsupported`，不得覆盖新版本文件。
6. 无法解析或迁移：尝试备份；主文件和备份都失败时返回 `settings_corrupt`。启动方可用默认文档继续启动，但不得自动覆盖损坏文件。

默认恢复不是删除文件：

- `settings_reset` 写回完整规范化默认文档，保留 revision 历史和原子写入语义。
- “删除并重建配置文件”只能作为 CLI 诊断糖，底层仍必须调用 `settings_reset`，不得在 CLI 中直接删除文件。
- 默认值变更需要提升 `schema_version` 或声明兼容迁移，不得在未记录变更时悄悄改变已有用户行为。

## 敏感值与凭据边界

`SettingsDocument` 明确禁止保存：

- Token、密码、私钥、Cookie、Authorization header、API key。
- 带 userinfo 的 URL，例如 `https://user:password@example.com`。
- Agent profile 的完整凭据或环境变量值。
- Git 远程凭据、SSH passphrase、签名口令。
- 任意平台密钥链对象或 UI 密码框内容。

规则：

1. Agent 凭据继续由 Agent profile 能力管理；普通配置只保存 `keychain://` 引用。
2. Git 临时凭据只在单次操作内存在，不进入设置、会话或窗口状态。
3. `settings_update` 遇到敏感字段名或凭据形态值时返回 `settings_sensitive_value_rejected`，details 只携带字段路径，不回显值。
4. 读取旧文件时发现疑似敏感字段，必须省略值并返回 `settings_sensitive_value_redacted` warning。不得把原值写入日志、trace、MCP content 或 structuredContent。
5. `settings_get` 不得返回进程环境变量全集或凭据存储枚举；最多返回稳定的“已配置/未配置”布尔状态。
6. 诊断和错误 message 必须经过脱敏；URL、路径中的 userinfo 和 query secret 都按敏感处理。
## 会话文档与 Workbench v2

### `SessionDocument` v2

会话文档承载窗口组级恢复状态。当前 `SessionStateDto` v1 只有文件页签集合；目标 v2 使用 Workbench 结构。

```json
{
  "schema_version": 2,
  "revision": "rev_01JABCDEFSESSION",
  "saved_at_unix_ms": 1764561600000,
  "active_workspace_id": "workspace-files",
  "workspaces": [
    {
      "workspace_id": "workspace-files",
      "kind": "files",
      "project_root": "/work/Kite",
      "active_tab_id": "tab-files-1",
      "tabs": [
        {
          "tab_id": "tab-files-1",
          "kind": "files",
          "title": "Kite",
          "context": {
            "project_root": "/work/Kite"
          },
          "state": {
            "schema": "kite.files.tab",
            "schema_version": 1,
            "current_directory": "/work/Kite/src",
            "view_mode": "columns",
            "show_path_bar": true
          }
        }
      ]
    }
  ],
  "git_client_windows": []
}
```

顶层字段：

| 字段 | 类型 | 语义 |
| --- | --- | --- |
| `schema_version` | integer | 当前为 `2` |
| `revision` | string | Core 生成的不透明 revision |
| `saved_at_unix_ms` | integer | 最近成功保存时间 |
| `active_workspace_id` | string | 当前顶层 Workspace |
| `workspaces` | array | 非空；`kind` 为 `files`、`git` 或 `documents` |
| `git_client_windows` | array | 兼容现有 Git 客户端窗口状态 |

Workspace 字段：

| 字段 | 类型 | 语义 |
| --- | --- | --- |
| `workspace_id` | string | 稳定、非空、会话内唯一 |
| `kind` | `files` / `git` / `documents` | #245 定义的工作区种类 |
| `project_root` | string/null | 项目上下文；独立窗口可为 null |
| `active_tab_id` | string/null | 必须引用本 Workspace 内 Tab；无 Tab 时为 null |
| `tabs` | array | 最多 64 项 |
| `tabs[].tab_id` | string | 稳定、非空、Workspace 内唯一 |
| `tabs[].kind` | `files` / `git` / `documents` | 与 Workspace kind 的约束由 #245 定义 |
| `tabs[].title` | string | 最近标题，仅用于恢复占位，不是业务事实 |
| `tabs[].context` | object | 至少包含 `project_root`；可扩展稳定标量/数组 |
| `tabs[].state.schema` | string | 例如 `kite.files.tab`、`kite.documents.workspace` |
| `tabs[].state.schema_version` | integer | state provider 独立版本 |
| `tabs[].state` | object | provider-owned 恢复状态，必须由 Core 校验 |

P2.3 负责会话 envelope、schema 版本、revision、路径修复、Workspace/Tab 身份校验和持久化。#245 负责 `Files`、`Git`、`Documents` 的完整 Tab/Document/EditorProvider 内容，并把自己的 `WorkbenchSessionV2` 序列化到 `tabs[].state`。任何 UI 都不得直接解释另一种会话文件布局。

### `session_get`

输入：

```json
{
  "include_git_client_windows": true
}
```

成功 `data`：

```json
{
  "found": true,
  "source": "primary",
  "session": {
    "schema_version": 2,
    "revision": "rev_01JABCDEFSESSION",
    "saved_at_unix_ms": 1764561600000,
    "active_workspace_id": "workspace-files",
    "workspaces": [
      {
        "workspace_id": "workspace-files",
        "kind": "files",
        "project_root": "/work/Kite",
        "active_tab_id": "tab-files-1",
        "tabs": [
          {
            "tab_id": "tab-files-1",
            "kind": "files",
            "title": "Kite",
            "context": {
              "project_root": "/work/Kite"
            },
            "state": {
              "schema": "kite.files.tab",
              "schema_version": 1,
              "current_directory": "/work/Kite/src",
              "view_mode": "columns",
              "show_path_bar": true
            }
          }
        ]
      }
    ],
    "git_client_windows": []
  },
  "migrated": false,
  "warnings": []
}
```

语义：

- 文件不存在时返回 `found=false`、`session=null`，不创建文件。
- 仅做解析、schema 迁移和结构规范化，不检查路径是否存在。
- v1 在内存中迁移为单个 `workspace_id=legacy-files`、`kind=files` 的 Workspace；旧 `active_tab` 映射到新 `active_tab_id`。
- 备份恢复时返回 `source=backup` 和 `session_backup_recovered` warning。
- 该能力不修复或重写文件，只读模式可调用。

### `session_save`

输入：

```json
{
  "expected_revision": "rev_01JABCDEFSESSION",
  "session": {
    "schema_version": 2,
    "saved_at_unix_ms": 0,
    "active_workspace_id": "workspace-files",
    "workspaces": [
      {
        "workspace_id": "workspace-files",
        "kind": "files",
        "project_root": "/work/Kite",
        "active_tab_id": "tab-files-1",
        "tabs": [
          {
            "tab_id": "tab-files-1",
            "kind": "files",
            "title": "Kite",
            "context": {
              "project_root": "/work/Kite"
            },
            "state": {
              "schema": "kite.files.tab",
              "schema_version": 1,
              "current_directory": "/work/Kite/src",
              "view_mode": "columns",
              "show_path_bar": true
            }
          }
        ]
      }
    ],
    "git_client_windows": []
  }
}
```

语义：

- Core 忽略输入中的 `revision` 和 `saved_at_unix_ms`，生成新的规范化值。
- 接受 v1 输入时先在内存迁移为 v2，再持久化。
- 保存前校验 Workspace/Tab id 唯一、active id 引用有效、state schema 已注册、数量与大小上限合法。
- 无内容变化时返回当前文档、`changed=false`，不刷新 `saved_at_unix_ms`。
- 写入失败返回 `session_write_failed`；旧主文件和备份保持不变或按原子写实现可恢复。
- 成功 `data` 包含 `found=true`、`source=primary`、规范化后的 `session`、`migrated`、`warnings`。

### `session_restore`

`session_restore` 是只读恢复计划能力。它读取、迁移、修复路径并返回可立即交给 UI 的状态，但不自动保存。

输入：

```json
{
  "mode": "repair",
  "missing_path_policy": "parent",
  "path_replacements": {},
  "fallback_directory": "/home/example",
  "include_git_client_windows": true
}
```

字段：

| 字段 | 类型 | 默认 | 约束 |
| --- | --- | --- | --- |
| `mode` | `strict` / `repair` | `repair` | `strict` 遇到任何无效路径返回错误 |
| `missing_path_policy` | `skip` / `parent` / `fallback` / `fail` | `parent` | 逐路径修复策略 |
| `path_replacements` | object | `{}` | 旧路径前缀到新路径前缀的显式映射 |
| `fallback_directory` | string | 平台默认目录 | `parent` 无可用祖先或 `fallback` 使用 |
| `include_git_client_windows` | boolean | `true` | 是否修复 Git 客户端窗口仓库路径 |

成功 `data`：

```json
{
  "found": true,
  "source": "primary",
  "source_schema_version": 1,
  "migrated": true,
  "restore_token": "restore_01JABCDEF",
  "session": {
    "schema_version": 2,
    "revision": "rev_01JABCDEFSESSION",
    "saved_at_unix_ms": 1764561600000,
    "active_workspace_id": "legacy-files",
    "workspaces": [
      {
        "workspace_id": "legacy-files",
        "kind": "files",
        "project_root": "/work/Kite",
        "active_tab_id": "tab-files-1",
        "tabs": [
          {
            "tab_id": "tab-files-1",
            "kind": "files",
            "title": "Kite",
            "context": {
              "project_root": "/work/Kite"
            },
            "state": {
              "schema": "kite.files.tab",
              "schema_version": 1,
              "current_directory": "/work/Kite",
              "view_mode": "columns",
              "show_path_bar": true
            }
          }
        ]
      }
    ],
    "git_client_windows": []
  },
  "repairs": [
    {
      "kind": "path_parent_fallback",
      "original_path": "/work/Kite/src",
      "resolved_path": "/work/Kite",
      "reason": "not_found"
    }
  ],
  "skipped": [],
  "fallback_used": false,
  "warnings": []
}
```

恢复规则：

1. 显式 `path_replacements` 先应用，按最长旧前缀匹配，且只在替换后的目标存在时接受。
2. 对 `current_directory`、`project_root`、Git `repository_root` 和 #245 声明的 Document `path` 执行存在性与类型校验。
3. 文件路径可作为选中文档恢复：返回父目录作为 navigation target，并保留 `selected_file` 语义。
4. `missing_path_policy=parent` 时只回退到最近存在祖先，不扫描磁盘寻找同名目录，不猜测重命名结果。
5. `fallback` 使用 `fallback_directory`；该目录不存在时才继续回退到平台默认目录。
6. `skip` 移除无法恢复的 Tab 或 Workspace；若 active id 被移除，选择最近的相邻有效项，再退到第一个有效项。
7. Workspace 全部无效时返回一个仅存在于恢复计划中的默认 Files Workspace，并设置 `fallback_used=true`；不写文件。
8. 无法访问但存在的路径不能静默当作不存在；返回 `navigation_permission_denied` repair 或错误，由策略决定。
9. 会话中无法安全解释的 state schema 在 `strict` 下返回 `session_state_schema_unsupported`；`repair` 下跳过该 Tab 并列出 warning。
10. `restore_token` 表示本次内存计划的标识；调用方保存时可通过幂等 key 防止重复确认。

v1 到 v2 固定映射：

- 旧 `tabs` 全部进入 `workspace_id=legacy-files`。
- `current_directory`、`view_mode`、`show_path_bar` 保留。
- 旧 `active_tab` 指向的 Tab 映射为 `active_tab_id`。
- `git_client_windows` 原样迁移。
- 缺失或损坏的旧目录按相同 `missing_path_policy` 修复。

## 导航解析

`navigation_resolve` 只解析和验证目标，不修改当前 Tab、不写历史栈、不执行文件操作。

输入：

```json
{
  "input": "../docs",
  "working_directory": "/work/Kite/src",
  "intent": "path_input",
  "allow_file": true,
  "must_exist": true,
  "fallback_paths": [
    "/work/Kite",
    "/home/example"
  ],
  "allow_shell_namespace": false
}
```

字段：

| 字段 | 类型 | 默认 | 约束 |
| --- | --- | --- | --- |
| `input` | string | 无 | 去除首尾空白后非空 |
| `working_directory` | string/null | null | 相对输入必须提供；UI 必须传绝对路径 |
| `intent` | `open` / `path_input` / `back` / `forward` / `up` / `refresh` / `fallback` | `path_input` | 决定输出 `history_effect` |
| `allow_file` | boolean | true | 文件目标返回父目录和 `selected_file` |
| `must_exist` | boolean | true | false 时仅做词法解析，不保证可导航 |
| `fallback_paths` | string[] | `[]` | 按顺序尝试的存在目录 |
| `allow_shell_namespace` | boolean | false | 仅 Windows Shell 命名空间 |

成功 `data`：

```json
{
  "schema_version": 1,
  "valid": true,
  "status": "resolved",
  "input_kind": "relative",
  "requested": "../docs",
  "resolved_directory": "/work/Kite/docs",
  "selected_file": null,
  "target_kind": "directory",
  "shell_namespace": false,
  "history_effect": "push",
  "fallback_used": false,
  "repair": null,
  "recovery": null
}
```

解析规则：

1. 外层空白被移除。CLI 可选移除 shell 残留的一对包围引号；Core 不把引号解释为路径内容。
2. `~`、`~/`、`~\` 解析到当前用户主目录；无法确定主目录时返回 `navigation_home_unavailable`。
3. 绝对路径直接规范化。相对路径相对 `working_directory`；没有工作目录返回 `navigation_working_directory_required`。
4. `/` 在 Windows 表示当前盘根，在 macOS 表示文件系统根；Windows 以单个 `/` 开头的输入按当前卷根解析，`//server/share` 保持 UNC。
5. 平台路径比较遵循 Windows 大小写不敏感、macOS/Linux 保留大小写。输出返回 Core 实际选择的规范化路径。
6. 输入是普通文件且 `allow_file=true` 时，`resolved_directory` 是父目录，`selected_file` 是规范化文件路径，`target_kind=file`。
7. 输入是目录时 `target_kind=directory`。
8. 输入不存在且 `must_exist=true` 时按 `fallback_paths` 顺序选择第一个存在目录，并设置 `fallback_used=true`、`repair.kind=fallback_path`。无 fallback 返回 `navigation_not_found`。
9. `intent=open`、`path_input`、`up`、`fallback` 输出 `history_effect=push`；`back`、`forward`、`refresh` 输出 `replace` 或 `none`，由调用方保持既有历史栈。
10. Windows Shell 命名空间只接受 `shell:` 或 `::{` 开头，不参与相对路径 join。`allow_shell_namespace=false` 时返回 `navigation_shell_namespace_unsupported`。
11. 路径包含 NUL、无效 UTF-8 或平台非法段时返回 `navigation_invalid_path`，不得尝试访问部分路径。
12. 输出不包含用户面向文案；UI 根据 `code`、`repair`、`recovery` 渲染错误和按钮。

无效路径恢复：

| 情形 | `repair.kind` / 错误码 | 调用方动作 |
| --- | --- | --- |
| 路径不存在但有 fallback | `fallback_path` | 提示已回退，并允许打开原路径位置 |
| 缺失目录有最近祖先 | `ancestor_directory` | 打开祖先；显示缺失后缀 |
| 文件已移动但父目录存在 | `parent_directory` | 打开父目录，不猜测新文件名 |
| 权限拒绝 | `navigation_permission_denied` | 展示授权/换目录 |
| 根设备离线 | `navigation_volume_unavailable` | 重新连接设备或选择其他位置 |
| 路径属于不支持的 Shell 命名空间 | `navigation_shell_namespace_unsupported` | 使用支持的系统界面或选择普通目录 |
## 窗口状态

窗口状态只保存原生窗口几何和稳定 panel 布局；主题、侧栏开关等全局偏好在 `settings_*`，页签内容在 `session_*`。

### `window_state_get`

输入：

```json
{
  "window_key": "main",
  "surface": "main",
  "display_bounds": {
    "x": 0,
    "y": 0,
    "width": 2560,
    "height": 1440
  }
}
```

成功 `data`：

```json
{
  "found": true,
  "window_key": "main",
  "revision": "rev_01JABCDEFWINDOW",
  "state": {
    "window_key": "main",
    "surface": "main",
    "geometry": {
      "x": 240,
      "y": 120,
      "width": 1240,
      "height": 800,
      "maximized": false,
      "fullscreen": false,
      "display_id": "display-main"
    }
  },
  "recovered": {
    "offscreen": false,
    "size_clamped": false,
    "fallback_default": false
  }
}
```

规则：

- `window_key` 由 UI 生成并保持稳定；原生 window id、句柄和指针绝不进入持久文档。
- `geometry` 宽高按 surface 上限和下限 clamp；坐标需与 `display_bounds` 至少保留 80x80 可见区域，否则移动回工作区。
- 文件不存在或 `found=false` 时返回 surface 默认几何，`recovered.fallback_default=true`。
- 该能力只读，不写入修正后的几何；调用方可在窗口成功显示后调用 `window_state_update`。

### `window_state_update`

输入：

```json
{
  "expected_revision": "rev_01JABCDEFWINDOW",
  "state": {
    "window_key": "main",
    "surface": "main",
    "geometry": {
      "x": 240,
      "y": 120,
      "width": 1240,
      "height": 800,
      "maximized": false,
      "fullscreen": false,
      "display_id": "display-main"
    }
  }
}
```

规则：

- 同一 window key 更新覆盖该键，不删除其他窗口键。
- 无实际变化时不推进 revision，`changed=false`。
- 窗口关闭、移动、缩放结束或进入/退出最大化/全屏时由 UI 节流提交。
- 最小化不改变保存的几何；下次普通显示使用最近一次普通 geometry。
- 多显示器 id 仅作为诊断提示，恢复必须依赖当前 `display_bounds` 重新验证，不能假设 display id 永久存在。
- `surface` 默认尺寸和最小尺寸：

| surface | 默认 | 最小 |
| --- | --- | --- |
| `main` | 1240x800 | 720x480 |
| `git_workspace` | 1280x820 | 760x520 |
| `document` | 980x760 | 640x480 |
| `agent` | 420x720 | 320x480 |
| `preview` | 980x760 | 640x480 |
| `search` | 880x640 | 640x420 |
| `other` | 800x600 | 400x300 |

## 只读、破坏性、幂等与确认

| Capability | 只读模式 | 破坏性确认 | 幂等 key | 无变化结果 |
| --- | --- | --- | --- | --- |
| `settings_get` | 允许 | 不需要 | 可选 | `false` |
| `settings_update` | 拒绝 | 不需要 | 必须 | `changed=false`，revision 不变 |
| `settings_reset` | 拒绝 | 必须 | 必须 | 已默认时 `changed=false` |
| `session_get` | 允许 | 不需要 | 可选 | `false` |
| `session_save` | 拒绝 | 不需要 | 必须 | 相同文档 `changed=false` |
| `session_restore` | 允许 | 不需要 | 可选 | `false` |
| `navigation_resolve` | 允许 | 不需要 | 可选 | `false` |
| `window_state_get` | 允许 | 不需要 | 可选 | `false` |
| `window_state_update` | 拒绝 | 不需要 | 必须 | 相同几何 `changed=false` |

`settings_reset` 的 confirmation 由 `ExecutionContext.confirmed` 控制。CLI 使用 `--confirm`，MCP 使用 `_meta.confirmed=true`，UI 使用影响范围确认框。普通开关、主题、列宽、窗口几何不要求确认。

所有写能力在只读模式下必须在读取或写入存储前返回 `read_only_mode`。

## 稳定错误码

| 错误码 | Core kind | CLI 退出码 | 可重试 | 恢复建议 |
| --- | --- | ---: | --- | --- |
| `read_only_mode` | forbidden | 3 | 否 | 关闭只读模式后重试写能力 |
| `confirmation_required` | forbidden | 3 | 否 | 展示影响后以 confirmed 上下文重试 |
| `idempotency_conflict` | conflict | 5 | 否 | 为不同写请求使用新的幂等 key |
| `settings_schema_unsupported` | conflict | 5 | 否 | 升级 Kite；不要覆盖新版本文件 |
| `settings_corrupt` | external | 6 | 否 | 检查备份或显式 reset；不得静默覆盖 |
| `settings_invalid_value` | invalid_input | 2 | 否 | 使用文档允许的字段和值 |
| `settings_sensitive_value_rejected` | invalid_input | 2 | 否 | 通过 Agent/profile/凭据存储管理敏感值 |
| `settings_revision_conflict` | conflict | 5 | 是 | 重新 settings_get 后基于新 revision 重试 |
| `settings_too_large` | invalid_input | 2 | 否 | 清理路径规则或缩小配置 |
| `settings_write_failed` | external | 6 | 是 | 检查配置目录权限、磁盘空间和文件锁 |
| `session_schema_unsupported` | conflict | 5 | 否 | 升级 Kite；不要覆盖新版本会话 |
| `session_corrupt` | external | 6 | 否 | 读取备份或从默认 Workspace 启动 |
| `session_invalid` | invalid_input | 2 | 否 | 修正 Workspace/Tab id、引用或 state schema |
| `session_too_large` | invalid_input | 2 | 否 | 减少 Workspace/Tab 或清理历史内容 |
| `session_revision_conflict` | conflict | 5 | 是 | 重新 session_get 后合并或重试 |
| `session_write_failed` | external | 6 | 是 | 检查会话目录权限、磁盘空间和文件锁 |
| `session_state_schema_unsupported` | conflict | 5 | 否 | 升级支持该 state schema 的 Kite 或跳过该项 |
| `navigation_empty_input` | invalid_input | 2 | 否 | 输入非空路径 |
| `navigation_invalid_path` | invalid_input | 2 | 否 | 修正路径字符和平台段 |
| `navigation_working_directory_required` | invalid_input | 2 | 否 | 为相对路径提供绝对工作目录 |
| `navigation_home_unavailable` | external | 6 | 是 | 使用绝对路径 |
| `navigation_not_found` | not_found | 4 | 是 | 检查路径、连接设备或选择 fallback |
| `navigation_not_directory` | invalid_input | 2 | 否 | 选择目录或允许文件目标 |
| `navigation_permission_denied` | forbidden | 3 | 否 | 授予访问权限或选择其他目录 |
| `navigation_volume_unavailable` | not_found | 4 | 是 | 重新挂载/连接设备后重试 |
| `navigation_shell_namespace_unsupported` | precondition_failed | 5 | 否 | 使用支持该命名空间的平台入口 |
| `navigation_fallback_exhausted` | not_found | 4 | 是 | 提供有效 fallback 或选择默认目录 |
| `window_state_revision_conflict` | conflict | 5 | 是 | 重新读取窗口状态并使用新 revision |
| `window_state_invalid` | invalid_input | 2 | 否 | 使用有效 surface、geometry 和窗口键 |
| `window_state_write_failed` | external | 6 | 是 | 检查窗口状态目录权限和磁盘空间 |
| `timeout` | timeout | 7 | 是 | 增加 deadline 或缩小配置/会话 |
| `cancelled` | cancelled | 130 | 是 | 重新发起操作 |

错误 `details` 只包含诊断字段，不回显敏感值：

```json
{
  "kind": "conflict",
  "code": "settings_revision_conflict",
  "message": "settings revision changed",
  "retryable": true,
  "recovery": "Call settings_get again and retry with the current revision.",
  "details": {
    "expected_revision": "rev_old",
    "current_revision": "rev_new",
    "changed_fields": [
      "layout.sidebar_visible"
    ]
  }
}
```
## CLI 契约与示例

通用基线始终是：

```text
kite-cli call <capability> --args '<json>'
```

友好子命令只能做参数糖、读取临时路径环境变量和退出码映射，不得复制业务规则。

### 成功路径

```bash
# 读取临时设置
KITE_UI_PREFERENCES_PATH=/tmp/kite-fixture/ui.json \
  kite-cli --read-only call settings_get --args '{"include_defaults":true}'

# 更新设置；写能力要求幂等 key
KITE_UI_PREFERENCES_PATH=/tmp/kite-fixture/ui.json \
  kite-cli --idempotency-key setting-theme-1 \
  call settings_update \
  --args '{"expected_revision":"rev_old","mode":"merge","settings":{"appearance":"dark"}}'

# 保存会话
KITE_SESSION_PATH=/tmp/kite-fixture/session.json \
  kite-cli --idempotency-key session-save-1 \
  call session_save \
  --args '{"expected_revision":"rev_old","session":{"schema_version":2,"saved_at_unix_ms":0,"active_workspace_id":"workspace-files","workspaces":[{"workspace_id":"workspace-files","kind":"files","project_root":"/tmp/kite-fixture","active_tab_id":"tab-1","tabs":[{"tab_id":"tab-1","kind":"files","title":"fixture","context":{"project_root":"/tmp/kite-fixture"},"state":{"schema":"kite.files.tab","schema_version":1,"current_directory":"/tmp/kite-fixture","view_mode":"columns","show_path_bar":true}}]}],"git_client_windows":[]}}'

# 生成恢复计划
KITE_SESSION_PATH=/tmp/kite-fixture/session.json \
  kite-cli --read-only call session_restore \
  --args '{"mode":"repair","missing_path_policy":"parent","path_replacements":{},"fallback_directory":"/tmp/kite-fixture","include_git_client_windows":true}'

# 解析相对路径
kite-cli --read-only call navigation_resolve \
  --args '{"input":"../docs","working_directory":"/tmp/kite-fixture/src","intent":"path_input","allow_file":true,"must_exist":true,"fallback_paths":[],"allow_shell_namespace":false}'
```

### 只读拒绝

```bash
KITE_UI_PREFERENCES_PATH=/tmp/kite-fixture/ui.json \
  kite-cli --read-only --idempotency-key readonly-1 \
  call settings_update \
  --args '{"mode":"merge","settings":{"appearance":"dark"}}'
```

stderr：

```json
{
  "kind": "forbidden",
  "code": "read_only_mode",
  "message": "settings_update changes state and is unavailable in read-only mode",
  "retryable": false,
  "recovery": "Retry without read-only mode after obtaining write authorization."
}
```

退出码为 `3`。该调用不得创建或修改设置文件。

### 缺少确认

```bash
kite-cli --idempotency-key reset-1 \
  call settings_reset \
  --args '{"groups":["all"]}'
```

stderr 为 `confirmation_required`，退出码 `3`。显式确认：

```bash
kite-cli --confirm --idempotency-key reset-1 \
  call settings_reset \
  --args '{"groups":["all"]}'
```

### revision 冲突

```bash
kite-cli --idempotency-key save-conflict-1 \
  call settings_update \
  --args '{"expected_revision":"rev_stale","mode":"merge","settings":{"appearance":"light"}}'
```

stderr 为 `settings_revision_conflict`，退出码 `5`。调用方必须重新读取，不得复用旧 revision。

### 路径无效但可回退

```json
{
  "kind": "not_found",
  "code": "navigation_not_found",
  "message": "navigation path does not exist",
  "retryable": true,
  "recovery": "Provide an existing fallback path or select another directory.",
  "details": {
    "requested": "/missing/project",
    "working_directory": "/work/Kite"
  }
}
```

若输入包含有效 `fallback_paths`，调用成功并返回 `status=resolved`、`fallback_used=true`、`repair.kind=fallback_path`，不是错误。

## MCP 暴露期望

九个 capability 必须由同一 `tool_specs()` 注册表自动出现在 MCP `tools/list`：

- `settings_get`
- `settings_update`
- `settings_reset`
- `session_get`
- `session_save`
- `session_restore`
- `navigation_resolve`
- `window_state_get`
- `window_state_update`

要求：

- MCP 输入 Schema 与本文件完全一致，不得在 MCP 适配器增加私有字段或默认业务规则。
- 成功响应同时返回 `content` 和 `structuredContent`；structuredContent 使用同一 `CoreResult.data`。
- 业务错误使用 `isError=true`，并放入 `structuredContent.error`，保留 `kind`、`code`、`retryable`、`recovery`、`details`。
- `_meta` 映射到 `ExecutionContext`：`traceId`、`deadlineUnixMs`、`idempotencyKey`、`readOnly`、`confirmed`。
- `settings_reset` 必须 `_meta.confirmed=true`；四个写能力必须 `_meta.idempotencyKey` 非空。
- `kite-mcp --read-only` 只能调用 `settings_get`、`session_get`、`session_restore`、`navigation_resolve`、`window_state_get`。
- 不要求新增 MCP Resources。若未来提供设置/会话资源，必须从同一 Core 能力投影并执行敏感值过滤，不能读取底层文件另建事实源。
- `tools/list` 的 annotations 必须表达 `readOnlyHint`、`destructiveHint`、`idempotentHint`、`openWorldHint=false`。这些 hint 不替代 `CoreResult.changed`。

MCP 示例：

```json
{
  "name": "settings_update",
  "arguments": {
    "expected_revision": "rev_01JABCDEFSETTINGS",
    "mode": "merge",
    "settings": {
      "appearance": "dark"
    }
  },
  "_meta": {
    "idempotencyKey": "mcp-settings-theme-1",
    "traceId": "mcp-settings-trace-1"
  }
}
```

## Windows 与 macOS UI 映射

| 用户入口 | Windows 当前实现 | macOS 当前实现 | 目标 capability |
| --- | --- | --- | --- |
| 设置读取/应用 | `src/settings_window.rs`、`src/app.rs::apply_ui_preferences` | `KiteSettingsView` 的 `UserDefaults` binding | `settings_get` |
| 主题、启动恢复、布局、列偏好、Git fetch | `save_ui_preferences`、`save_layout_preferences`、`toggle_theme` | `KiteSettingsView`、`KiteModel.setGitAutoFetchEnabled`、`UserDefaults.standard.set` | `settings_update` |
| 重置显示规则/偏好 | 当前 UI 分散更新 | 当前无统一 reset | `settings_reset` |
| 启动恢复 | `src/tabs.rs` 直接 `session::load_session` | `KiteModel.restoreOrCreateTabs` 直接 `core.loadSession` | `session_restore` |
| 页签/窗口关闭保存 | `src/tabs.rs::persist_session` | `KiteModel.saveSession` | `session_save` |
| 页签、Workspace、Document 快照 | `SessionStateDto` / `SessionTabDto` | `SessionStateDto` / `SessionTabDto` | `session_get` + #245 state schema |
| 路径栏、面包屑、侧栏、返回/前进/上一级 | `src/app.rs::resolve_location_input`、`navigate_*` | `KiteModel.makeTab`、`loadRoot`、`navigateUp` | `navigation_resolve` |
| 主窗口与独立窗口尺寸恢复 | 原生窗口创建参数 | `NSWindow` frame autosave/固定尺寸 | `window_state_get` / `window_state_update` |
| 只读/确认/错误呈现 | GPUI modal/notice | SwiftUI alert/message | 只渲染 Core 结果，不复制规则 |

Windows 迁移要求：

- `src/app.rs` 不再直接调用 `ui_preferences::save_ui_preferences`、`save_column_view_rule` 等写路径；这些调用收敛到 `settings_update`。
- `src/tabs.rs` 不再直接调用 `session::load_session` / `save_session`；页签和 Workspace 聚合器通过 CoreClient 调用 `session_*`。
- `resolve_location_input` 和 `navigation_parent` 的业务语义进入 Core；UI 保留输入框、焦点、历史按钮可用性和渲染。
- GPUI 窗口几何通过稳定 `window_key` 映射到 `window_state_*`，不从指针或 HWND 派生持久键。

macOS 迁移要求：

- `KiteSettingsView` 的 `UserDefaults` binding 改为从 `settings_get` 读取，并把变更批量映射到 `settings_update`。迁移完成前这些 key 是基线债务，不得新增第二套偏好。
- `KiteModel.restoreOrCreateTabs` / `saveSession` 改为使用 `session_restore` / `session_save`，并由 #245 提供 Workspace/Document state 序列化。
- `makeTab`、`loadRoot`、`openDirectoryColumn` 只调用 `navigation_resolve` 获取已规范化目标；Swift 不复制 `~`、相对路径、当前卷根或 fallback 规则。
- `NSWindow.setFrameAutosaveName` 可用于过渡和平台辅助，但主窗口状态事实必须通过 `window_state_*`；迁移后不得出现 SwiftUI 与 Core 两份不同尺寸状态。

UI-only 例外：

- 动画、材质、焦点、菜单布局、键盘路由、输入法和窗口原生动画。
- 是否显示错误 sheet、toast 或确认框的视觉形式。
- 临时输入框文本、hover 和选择状态。
- 原生文件/目录选择器的呈现。

这些例外不得直接写配置、会话或窗口状态文件。
## Workbench #245 如何消费本契约

#245 负责 Workbench Tab、Document、EditorProvider 和会话 v2 模型；本契约负责该模型的持久化与恢复 envelope。

边界：

1. #245 定义 `WorkbenchSessionV2`、`WorkbenchTabKind`、`DocumentTab`、`DocumentDescriptor`、`EditorProviderId` 和 state schema。
2. #245 把自身模型序列化到 `SessionDocument.workspaces`；Files 的当前目录、view mode 和 path bar 用 `kite.files.tab` state schema 表达。
3. #245 不直接读取 `session.json`，不直接调用 `src/session.rs`，不自行实现原子写、备份、revision 或 schema 迁移。
4. #245 恢复时调用 `session_restore`，获得已迁移、已修复路径的 SessionDocument 与 repairs 列表，再把 `workspaces` 还原为 Workbench 模型。
5. 未知 Provider 不应导致整个会话失败：`repair` 模式跳过该项并保留 warning；#245 可在后续实现中把文档降级为 `ExternalOpen`。
6. 文档脏状态和编辑内容是运行时状态，不写入 `SessionDocument`；默认只保存文档身份、恢复路径、Provider id 和安全的 editor state。
7. 同一文档在 Workbench Tab 和弹出窗口之间必须共享同一 Core 文档实例；会话保存只记录稳定身份，不能保存两份独立脏状态。
8. Workbench 新增 state schema 时必须提升其 `schema_version`，并在 Core 注册校验器；不能靠 UI 自行猜测字段。
9. 旧 `SessionStateDto` v1 迁移后进入 `legacy-files` Workspace，符合 #245 的“旧版会话迁移为 Files 工作区”验收。
10. #245 的实现 PR 必须增加 Workbench state round-trip、未知 Provider 降级和 v1 迁移 fixture，且复用本文件 CLI 验收。

推荐调用顺序：

```text
settings_get -> session_restore -> UI 构建工作区 -> 用户操作
UI 节流/关闭 -> session_save
窗口移动/缩放结束 -> window_state_update
路径输入/侧栏点击 -> navigation_resolve -> UI 应用目标
```

## 确定性 fixture 矩阵

所有 fixture 必须使用临时目录，通过 `KITE_UI_PREFERENCES_PATH`、`KITE_SESSION_PATH`、`KITE_WINDOW_STATE_PATH` 指向临时文件；不得读取真实用户配置、真实窗口状态、主目录收藏或系统最近项。

测试时钟、revision 生成器和默认目录必须可注入。fixture 断言规范化 JSON 和稳定错误，不依赖真实耗时、真实显示分辨率或原生窗口。

| ID | 能力 | Fixture / 操作 | 必须断言 |
| --- | --- | --- | --- |
| SET-01 | `settings_get` | 不存在的临时设置文件 | 返回默认文档、`found=false`、不创建文件 |
| SET-02 | `settings_update` | merge 修改主题、侧栏和列宽 | 未提供字段保留默认，`changed=true`，revision 推进 |
| SET-03 | `settings_update` | 相同内容重复提交 | `changed=false`，revision 不变 |
| SET-04 | `settings_update` | merge/replace 路径规则 map | 数组和 map 整体替换，输出稳定排序 |
| SET-05 | `settings_update` | 旧 revision | `settings_revision_conflict`，原文件不变 |
| SET-06 | `settings_reset` | 只重置 layout | 其他组不变，目标组恢复默认 |
| SET-07 | `settings_reset` | all 无确认/有确认 | 无确认返回 `confirmation_required`；确认后只 reset 一次 |
| SET-08 | `settings_get` | 主文件损坏、备份有效 | 返回 backup 和 warning，不覆盖主文件 |
| SET-09 | `settings_get` | 敏感字段旧文件 | 值被 redacted，日志无原值 |
| SET-10 | `settings_update` | token/password/带 userinfo URL | `settings_sensitive_value_rejected`，原文件不变 |
| SET-11 | `settings_get` | 未来 schema_version | `settings_schema_unsupported`，不覆盖 |
| SET-12 | 所有写能力 | `--read-only` | 在任何写入前返回 `read_only_mode` |
| SES-01 | `session_save` / `session_get` | 一个 Files Workspace、两个 Tab | 完整 round-trip，active id 稳定 |
| SES-02 | `session_restore` | v1 两 Tab、active_tab=1 | 迁移为 `legacy-files`，子 Tab 顺序和 active id 正确 |
| SES-03 | `session_restore` | v2 Files/Git/Documents state round-trip | #245 state schema 不丢失，Workspace/Tab id 稳定 |
| SES-04 | `session_restore` | 当前目录不存在但父目录存在，policy=parent | 返回父目录 repair，不写会话 |
| SES-05 | `session_restore` | 缺失目录通过 path_replacements 映射到存在目录 | 最长前缀匹配，resolved path 正确 |
| SES-06 | `session_restore` | 全部路径无效，fallback_directory 有效 | 返回默认 Workspace，`fallback_used=true` |
| SES-07 | `session_restore` | active Tab 缺失 | 选择相邻有效 Tab，再退到第一个 |
| SES-08 | `session_restore` | 主会话损坏、备份有效 | 返回 backup 和 warning，不阻塞启动 |
| SES-09 | `session_get` | 主文件和备份都损坏 | `session_corrupt`；调用方可用默认 Workspace 启动 |
| SES-10 | `session_save` | 重复 Tab/Workspace id、错误 active 引用 | `session_invalid`，无写入 |
| SES-11 | `session_save` | 当前 schema 的未知字段 | 拒绝；旧版本迁移 warning 不静默丢弃 |
| SES-12 | `session_save` | 64 Tab 上限、超过 2 MiB | 超限稳定失败，旧文件不变 |
| SES-13 | `session_restore` | 旧 state schema / 未知 Provider | repair 跳过并 warning；strict 返回稳定错误 |
| NAV-01 | `navigation_resolve` | 绝对目录、相对目录 | 返回规范目录，relative 基于 working_directory |
| NAV-02 | `navigation_resolve` | `~`、`~/x`、`~\x` | 解析到注入的主目录 |
| NAV-03 | `navigation_resolve` | `/`、Windows 当前卷根、UNC | 平台语义符合文档，UNC 不被错误 join |
| NAV-04 | `navigation_resolve` | 普通文件，allow_file=true/false | true 返回父目录 + selected_file；false 返回 not_directory |
| NAV-05 | `navigation_resolve` | 不存在路径 + fallback_paths | 成功返回 fallback_used 和 repair；无 fallback 返回 not_found |
| NAV-06 | `navigation_resolve` | Windows 大小写变体 | 路径身份按平台规则去重/比较 |
| NAV-07 | `navigation_resolve` | `shell:` / `::{` 命名空间 | allow=true 保留命名空间；false 返回稳定错误 |
| NAV-08 | `navigation_resolve` | NUL、非法相对路径、缺工作目录 | 稳定 invalid error，不访问部分路径 |
| WIN-01 | `window_state_update/get` | 普通 geometry round-trip | 坐标尺寸一致，revision 稳定 |
| WIN-02 | `window_state_get` | 窗口完全在当前 display 外 | 返回可恢复位置，`recovered.offscreen=true` |
| WIN-03 | `window_state_get` | 尺寸低于最小值/高于最大值 | clamp 并标记 `size_clamped=true` |
| WIN-04 | `window_state_get` | window key 不存在 | surface 默认几何，不创建文件 |
| WIN-05 | `window_state_update` | 同内容重复保存、错误 revision | 前者 changed=false；后者 revision conflict |
| X-01 | CLI | 九个能力成功、只读、确认、冲突和错误路径 | stdout/stderr/退出码稳定 |
| X-02 | MCP | `tools/list` 和 `tools/call` | 九个名称、Schema、annotations 与 Core registry 一致 |
| X-03 | UI 映射 | Windows/macOS 设置、恢复、导航、窗口入口 | 只调用同一 capability id，不再新增直接文件写路径 |

fixture 固定规则：

- 使用固定时间 `1764561600000` 或注入时钟；revision 只断言“变化/未变化”，不断言随机值。
- 路径 fixture 通过平台 adapter 生成；同一逻辑测试在 Windows/macOS 使用各自路径规则。
- 显示边界使用注入矩形，不依赖 CI 是否有真实显示器。
- 每个用例结束后清理临时目录；Windows 句柄清理允许有限重试。
- 不要求网络、Agent、Git 凭据、真实钥匙串或真实系统主题。

## Definition of Done

### 本契约 PR

- [x] 定义九个稳定 capability id 和分组。
- [x] 定义设置、会话、导航和窗口状态 JSON 形状。
- [x] 定义设置 schema 版本、迁移、默认值和 reset 语义。
- [x] 定义敏感值与凭据边界。
- [x] 定义 session save/restore、路径修复和 fallback。
- [x] 定义 navigation 解析、无效路径恢复和错误码。
- [x] 定义只读、破坏性、幂等、确认和 `changed` 语义。
- [x] 定义 CLI、MCP、Windows/macOS UI 映射。
- [x] 定义临时配置/会话 fixture 矩阵与非目标。
- [x] 定义 #245 如何消费同一 session 契约。

### 后续实现 Issue/PR

- [x] `settings_get/update/reset`、`session_get/save/restore`、`navigation_resolve`、`window_state_get/update` 进入 Core API registry。
- [x] Core API 的输入 Schema、annotations、`CORE_API_CONTRACT_VERSION` 和快照与本文一致。
- [x] `kite-cli list-tools --compact` 与 `kite-mcp tools/list` 自动暴露九个能力。
- [x] CLI 可在临时配置目录完成读取、更新、reset、save、restore 和 resolve 成功路径。
- [x] 只读、确认、revision 冲突、schema 迁移、损坏回退和敏感值测试通过。
- [x] session v1 -> v2 迁移与声明的 Workbench state envelope round-trip 通过；#245 的完整模型仍待其实现 Issue。
- [x] 路径修复只使用显式 replacement、最近祖先和已声明 fallback，不扫描猜测移动目标。
- [ ] Windows/macOS 设置、页签、Workspace、路径和窗口状态入口全部映射到同一能力。
- [ ] UI 不再直接写 `ui.json`、`session.json`、`window-state.json` 或新增第二套 `UserDefaults` 业务状态。
- [ ] P4 UI 边界基线只减不增，并移除本域直接依赖指纹。
- [x] `capability-contract.md` 迁移矩阵更新为 Core API/CLI/MCP 已迁移，并附 `tests/core_api_settings.rs` 证据；UI 迁移仍待 P4。
- [ ] #245 完成旧会话迁移、Workspace/Document 状态持久化、未知 Provider 降级和双平台恢复验收。
- [ ] #287 在本契约合并后仍保持 open，直到实现、CLI/MCP 和平台迁移全部完成。

## 非目标

- 不实现云同步、账号级配置同步、团队共享设置或跨机器会话恢复。
- 不保存或管理 Token、密码、私钥、Cookie、Agent 凭据和 Git 凭据。
- 不在本契约中完成 #245 的 Workbench/Document/EditorProvider 模型和文档脏状态生命周期。
- 不自动搜索磁盘寻找被移动/重命名的项目；修复只接受显式 replacement、祖先和 fallback。
- 不承诺恢复滚动位置、选择集合、展开树、输入框草稿、动画状态和全部平台原生窗口状态。
- 不提供多进程设置合并、跨进程锁服务、后台 daemon 或实时变更订阅。
- 不恢复已删除、离线、无权限或未挂载卷中的项目内容。
- 不让 CLI/MCP 成为新的配置事实源，或让 UI 通过启动 CLI 子进程调用这些能力。
- 不把窗口动画、材质、DPI 内部实现或原生控件树写入 Core 文档。

## 跨进程与多窗口限制

1. 设置、会话和窗口状态文件是用户级单写者文档。多个 Kite 进程同时写入时不提供实时合并。
2. 带 `expected_revision` 的写能力只保证检测冲突，不保证跨多个文件的全局事务；调用方必须重新读取后重试。
3. 一个桌面进程内的多个窗口必须共享同一个 Core 客户端和会话聚合器。主窗口或 Workspace shell 负责保存一次完整 `SessionDocument`，单个子窗口不得用局部状态覆盖整份会话。
4. `window_state_*` 按稳定 `window_key` 分项保存；不同窗口可并行更新同一文件时仍受 revision/原子写约束。
5. 一次性 `kite-cli` 进程退出后，不保留内存中的 restore token、revision 缓存或 idempotency 缓存；需要重复操作时重新读取文件。
6. `kite-cli batch`、`kite-mcp` 和桌面 UI 是长驻进程，可在后续调用中复用 idempotency key 和 revision 认知，但仍不提供跨进程事件推送。
7. 多窗口、多显示器崩溃恢复只保证文档中已成功保存的稳定键和几何，不保证操作系统级窗口层级、焦点、tab group 或 Spaces 状态。
8. v1 不提供跨设备同步。冲突文件必须保留并返回稳定错误，不能通过“最后启动的窗口覆盖全部”静默解决。

## 验收

文档 PR 必须执行：

```bash
# 所有本地 Markdown 链接和目标 anchor 可解析
python3 - <<'PY'
from pathlib import Path
import re
root = Path(".")
missing = []
for doc in [Path("README.md"), Path("docs/architecture/capability-contract.md"), Path("docs/architecture/settings-session-capability.md")]:
    text = doc.read_text(encoding="utf-8")
    for raw in re.findall(r"\[[^\]]+\]\(([^)]+)\)", text):
        target = raw.split("#", 1)[0]
        if not target or "://" in target or target.startswith("mailto:"):
            continue
        candidate = (doc.parent / target).resolve()
        if not candidate.exists():
            missing.append((str(doc), raw))
if missing:
    raise SystemExit(missing)
print("links ok")
PY

# 所有 JSON 示例可解析
python3 - <<'PY'
import json
import pathlib
import re
for path in [pathlib.Path("docs/architecture/settings-session-capability.md")]:
    text = path.read_text(encoding="utf-8")
    blocks = re.findall(r"```json\n(.*?)\n```", text, re.S)
    for index, block in enumerate(blocks, 1):
        json.loads(block)
    print(f"{path}: validated {len(blocks)} JSON blocks")
PY

git diff --check
```

实现 PR 还必须执行：

```bash
cargo test --locked --test core_api_contract
cargo test --locked --test core_api_cli --test core_api_mcp
cargo fmt --all -- --check
```

平台相关实现还需要 Windows/macOS 临时 fixture 证据。UI 截图或录屏不能替代 CLI、MCP 和 Core 契约测试。
