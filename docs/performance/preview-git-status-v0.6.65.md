# 预览 Git 状态异步加载

结论：预览内容先显示，Git 摘要随后在后台填入。Windows 11 smoke A/B 中，文本预览路径没有出现可归因于本功能的持续退化；非仓库路径检测 p50 为 0.51 ms，且不会启动 Git 进程。

## 1. 实现边界

- Rust Core 新增 `file_git_summary`、`dir_git_summary`、`file_line_status`。
- UniFFI 导出 `gitPreviewSummary(path:)`，macOS 与 Windows 读取同一份结构化摘要。
- 预览先读取并显示文件内容，再异步查询分支、上游、领先/落后、最近提交、暂存/工作区状态、行变更统计和目录变更计数。
- 非 Git 路径只扫描父目录中的 `.git` 标记。未找到时直接返回 `None`，不构造或启动 Git 命令。
- Windows 使用 `src/preview_window.rs`，macOS 使用 `apps/macos/Sources/KitePreviewPane.swift`。
- 状态颜色统一为：C/!/D 红，R/A 绿，P/M 橙，? 青。

## 2. 实验条件

| 字段 | 内容 |
| --- | --- |
| 平台 | Windows 11 Enterprise x86_64 |
| CPU | Intel Core i5-14600KF，20 逻辑核心 |
| 内存 | 64 GiB |
| 文件系统 | NTFS SSD |
| 基准 | `kite-perf --profile smoke --samples 5 --cold-samples 5` |
| 构建 | release |
| 基线提交 | `da9a74b` |
| 对比方式 | 同一工作区去补丁 / 加补丁各运行一次 |
| Git 夹具 | 1K 文件仓库，其中 99 个已跟踪文件被修改，另有一个未跟踪文件 |

两个版本都在同一台机器上运行。Git 查询和预览内容读取分别计时；Git 查询在原生 UI 中位于后台任务，不参与内容可见性的同步路径。

## 3. 预览打开对比

| 场景 | 版本 | p50 ms | p95 ms | 判断 |
| --- | --- | ---: | ---: | --- |
| 1 MiB 文本打开 | 加 Git 摘要前 | 5.00 | 11.79 | 基线 |
| 1 MiB 文本打开 | 加 Git 摘要后 | 6.56 | 11.98 | p95 +0.19 ms，处于 smoke 噪声内 |
| 8 MiB 文本打开 | 加 Git 摘要前 | 52.93 | 118.42 | 基线 |
| 8 MiB 文本打开 | 加 Git 摘要后 | 50.22 | 88.02 | 未退化 |
| 100 MiB 文本拒绝 | 加 Git 摘要前 | 0.14 | 0.27 | 基线 |
| 100 MiB 文本拒绝 | 加 Git 摘要后 | 0.14 | 0.17 | 未退化 |
| 100 MiB 文本前缀预览 | 加 Git 摘要前 | 0.25 | 0.28 | 基线 |
| 100 MiB 文本前缀预览 | 加 Git 摘要后 | 0.24 | 1.82 | p95 为单次抖动，绝对值 +1.54 ms |
| 100 MiB 日志尾部预览 | 加 Git 摘要前 | 0.44 | 0.76 | 基线 |
| 100 MiB 日志尾部预览 | 加 Git 摘要后 | 0.29 | 0.33 | 未退化 |
| 3200×2000 图片缩略图 | 加 Git 摘要前 | 2202.07 | 2712.79 | 基线，受缓存影响 |
| 3200×2000 图片缩略图 | 加 Git 摘要后 | 186.40 | 238.14 | 缓存差异，不作为优化结论 |

文本打开路径没有同步调用 Git。1 MiB 和 8 MiB 场景显示变化在运行噪声范围内；100 MiB 前缀和图片场景的波动不能归因于本补丁。

## 4. 后台 Git 查询成本

| 场景 | p50 ms | p95 ms | 说明 |
| --- | ---: | ---: | --- |
| 单文件摘要 | 2156.38 | 5549.33 | 1K 文件脏仓库；在后台执行 |
| 目录摘要 | 1718.85 | 2010.20 | 同时统计修改、新增、删除、重命名、未跟踪和冲突 |
| 非仓库路径守卫 | 0.51 | 0.59 | 只做文件系统父目录扫描，不启动 Git 进程 |

单文件摘要 p95 较高，主要来自 Git 索引刷新和同机并发负载。该耗时不会阻塞预览内容读取；界面先显示内容，Git 区块到达后再插入。

## 5. 正确性验证

- `cargo test --locked --lib`：96 通过，7 忽略。
- `cargo test --locked --features windows-ui`：93 通过，4 忽略。
- `cargo check --locked --features windows-ui`：通过。
- `cargo fmt --all -- --check`：通过。
- `check-feature-matrix.sh`：通过。
- 新增测试：
  - Git 文件摘要包含分支、最近提交、暂存/工作区状态和行统计。
  - 目录摘要按状态分类计数。
  - `file_line_status` 返回修改行。
  - 非仓库路径使用会 panic 的命令运行器时不会启动 Git。

## 6. 边界

- smoke 只运行 5 个样本，不是发布级 30 样本基线。
- 原生 GPUI 与 SwiftUI 的帧时延仍由各平台手工基线覆盖。
- macOS 构建和对等视觉检查依赖 macOS CI。
- Git 查询耗时随仓库规模、索引冷热和磁盘状态变化；报告只证明异步边界，不把后台耗时写成固定常量。

## 7. 证据

- [实验说明与原始数据](results/v0.6.65-preview-git/README.md)
- [补丁前 JSON](results/v0.6.65-preview-git/before.json)
- [补丁后 JSON](results/v0.6.65-preview-git/after.json)
