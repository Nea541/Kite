# Interaction Versions

| Version | Status | Source | Entry |
| --- | --- | --- | --- |
| V1 | Frozen historical archive | Review Build 15 / `4231706` | `./v1/` |
| V2 | Active development | Review Build 44 | `./v2/` |

根入口 `./` 会保留查询参数和 hash 并跳转到 V2，例如：

`?window=documentWindow&annotate=1` → `./v2/?window=documentWindow&annotate=1`
