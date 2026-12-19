# Interaction Versions

| Version | Status | Source | Entry |
| --- | --- | --- | --- |
| V1 | Frozen historical archive | Review Build 15 / `4231706` | `./v1/` |
| V2 | Current HTML demo boundary model | Boundary v4 · aligned with current `apps/macos/Sources` | `./v2/` |
| Production V2 | macOS runtime integration and visual/state acceptance source | `apps/macos/` | n/a |

根入口 `./` 会保留查询参数和 hash 并跳转到 V2，例如：

`?window=documentWindow&annotate=1` → `./v2/?window=documentWindow&annotate=1`

V2 现在只承担信息架构、交互骨架、组件插槽、粗粒度状态与交接契约；视觉稿、Design Token、真实状态机和数据绑定以 UI 设计稿与 `apps/macos/Sources` 为准。

## V1 Freeze Manifest

| Field | Value |
| --- | --- |
| Source commit | `4231706` |
| Source path | `prototypes/macos-three-column-ui/index.html` |
| Source SHA-256 | `7f6b3333b768e2ff4ea45e6c0e8bdabfc1dac840756f7a4fc02d9f6ee358a7b2` |
| Archive path | `prototypes/macos-three-column-ui/v1/index.html` |
| Archive SHA-256 | `a5b86e294f64bfbc196bcdbc9adbf03e511eb6eb0ccf56abddcc7aa3d4b237aa` |
| Allowed archive diff | 3 行：HTML title、brand-kicker，以及隐私脱敏的演示路径（绝对用户路径 → `~/Kite/...`） |

V1 的功能与交互内容冻结；三处差异仅用于历史存档标识与演示路径隐私脱敏。任一 hash 或允许差异变化都应视为冻结边界破坏。

```bash
shasum -a 256 prototypes/macos-three-column-ui/v1/index.html
git show 4231706:prototypes/macos-three-column-ui/index.html | shasum -a 256
```
