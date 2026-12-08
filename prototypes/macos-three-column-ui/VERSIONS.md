# Interaction Versions

| Version | Status | Source | Entry |
| --- | --- | --- | --- |
| V1 | Frozen historical archive | Review Build 15 / `4231706` | `./v1/` |
| V2 | Accepted interaction source | Review Build 44 | `./v2/` |
| Production V2 | macOS runtime integration | `apps/macos/` | n/a |

根入口 `./` 会保留查询参数和 hash 并跳转到 V2，例如：

`?window=documentWindow&annotate=1` → `./v2/?window=documentWindow&annotate=1`

## V1 Freeze Manifest

| Field | Value |
| --- | --- |
| Source commit | `4231706` |
| Source path | `prototypes/macos-three-column-ui/index.html` |
| Source SHA-256 | `7f6b3333b768e2ff4ea45e6c0e8bdabfc1dac840756f7a4fc02d9f6ee358a7b2` |
| Archive path | `prototypes/macos-three-column-ui/v1/index.html` |
| Archive SHA-256 | `dcb9d486acd737033417293e958002507c0b40ca13add7f6c9a636d25aadf132` |
| Allowed archive diff | 档案标识 2 行：HTML title 与 brand-kicker |

V1 的功能与交互内容冻结；两处差异仅用于把原评审页标识为历史存档。任一 hash 或允许差异变化都应视为冻结边界破坏。

```bash
shasum -a 256 prototypes/macos-three-column-ui/v1/index.html
git show 4231706:prototypes/macos-three-column-ui/index.html | shasum -a 256
bash apps/macos/Tests/run-interaction-v2-demo-smoke.sh
```
