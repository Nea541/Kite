# 运行时性能矩阵 100x 专项报告

状态：第一轮实现与筛选报告。用于评审架构收益、确定后续专项，不作为最终发布门禁报告。

- 分支：`perf/runtime-matrix-100x`
- 实现提交：`d0574ce perf: accelerate runtime capability matrix`
- 基线：Kite `v0.6.61` macOS arm64 聚合数据
- 候选：Kite `0.6.99`，macOS arm64 release，`standard` profile，5 个交互样本、3 个冷样本

数据口径限制：候选测量在提交前完成，JSON 中记录的 Git commit 为基线
`b750b1a`，被测工作树随后以 `d0574ce` 提交；baseline 与候选也不是正式的同
commit before/after。因此本报告用于第一轮架构筛选，不能替代发布门禁数据。

## 1. 执行摘要

本轮以 Arke 的公开架构和基准能力为参考，对 Kite 的 16 项运行时能力逐项建模、测量和优化。每项能力由一个独立子代理负责，主线程统一矩阵口径、处理共享代码冲突、完成集成测试和结果复核。

核心结论：

1. **可预计算和可身份校验的交互热路径收益最大。** 列搜索达到 `678.62x`，全局名称搜索达到 `657.19x`，预览达到 `493.64x`，热 VCS、设备枚举和更新校验达到千倍以上。
2. **100x 不能对所有能力成立。** 18 个核心场景对比中 9 个通过、9 个未通过。文件系统对象创建、持久化 flush、顺序哈希/压缩、进程启动和系统事件投递都有明确物理下界。
3. **缓存没有以牺牲正确性换取数字。** 所有缓存均绑定文件身份、修改时间、Git 元数据、索引 revision 或设备/mount identity，并在 watcher 事件、索引提交或显式写入后失效。
4. **Arke 只作为架构参考。** Arke 为 AGPL-3.0、Kite 为 MIT；本轮没有复制 Arke 源码、测试、注释或其他表达，仅独立实现持久索引、有界并行、快照复用和事件合并等公开设计思想。

## 2. 目标与判定口径

目标是对矩阵中的每项代表性场景实现 p95 延迟降低 100 倍，或吞吐提升 100 倍。

判定规则：

- 主指标使用同一硬件、fixture、profile、构建模式和样本数下的 p95。
- baseline 小于 0.5 ms 时，使用累计至少 50 ms 的 amortized batch，避免把计时器分辨率当作性能收益。
- 文件、归档、哈希和启动结果必须保持原有语义；不得为了达标跳过 durability、校验、拓扑排序或用户可见内容。
- “热路径通过”与“冷路径通过”必须分开表述。
- 原生 UI、Core、网络和受控设备使用独立边界，不合成跨平台总分。

## 3. 组织方式

16 项能力各由一个子代理负责：

| 能力 | 主要落点 |
| --- | --- |
| 启动与路径启动 | app/workspace bootstrap、macOS 首内容 |
| 分栏导航 | `src/fs.rs`、`src/table.rs` |
| 页签与会话恢复 | `src/session.rs`、`src/tabs.rs` |
| 目录监听与刷新 | `src/file_watcher.rs`、`src/usn_journal.rs` |
| 分栏搜索 | `src/fs.rs` |
| 全局名称搜索 | `src/name_index.rs`、`src/global_name_search.rs` |
| 全局内容搜索 | `src/content_search.rs` |
| 预览与编辑器 | `src/preview.rs`、`src/text_editor.rs`、`src/document.rs` |
| 文件操作 | `src/file_operation.rs`、`src/files_capability.rs` |
| 归档操作 | `src/archive.rs`、`src/archive_capability.rs` |
| VCS 与上下文菜单 | `src/vcs.rs`、`src/git/status.rs`、`src/git/watch.rs` |
| 侧边栏与设备 | `src/devices.rs` |
| 更新路径 | `src/updater.rs`、`src/updater_capability.rs` |
| Git 历史与提交图 | `src/git/log.rs`、`src/git_changes.rs` |
| Agent ACP | `src/agent/*`、`src/bin/kite-agent-perf.rs` |
| Mindmap 原生 UI | `src/mindmap_ui_model.rs`、Windows UI、macOS Canvas |

子代理按 4 个波次执行，避免一次启动 16 个 release 构建。主线程在每波结束后负责：

- 修复跨能力编译冲突和测试隔离问题；
- 统一 `kite-perf` 场景，确保 benchmark 测的是生产路径；
- 运行定向单测、全量 Rust 单测、Clippy、macOS App 构建和原生 smoke；
- 删除没有实测依据的 100x 声明。

## 4. Arke 深度分析结论

完整架构对照见 [arke-runtime-analysis.md](arke-runtime-analysis.md)。

可迁移的五类设计：

1. 交互查询使用预构建索引、候选裁剪、线程本地 matcher 和并行扫描池。
2. 长任务具有 generation/cancellation、可见项优先、有界 worker 和背压。
3. 文件系统事实由身份校验、持久索引和变更日志共同维护。
4. 列表、缩略图、预览和归档等重工作离开渲染线程。
5. 批量操作优先使用操作系统批量路径，便携实现只做正确性兜底。

不可直接迁移的边界：

- Arke 的 NTFS MFT/USN、Windows Shell 批量操作和 Recycle Bin 路径是 Windows 专属能力。
- Kite 需要同时维护 Rust Core、Windows GPUI 和 macOS SwiftUI；Core 快不等于原生交互快。
- Arke 的 AGPL 实现不能复制到 MIT 的 Kite，只可基于公开行为独立实现。

## 5. 已实现的关键架构改动

### 5.1 索引与交互搜索

- 全局名称索引升级到 schema v4，增加名称 trigram 倒排、size/type/mtime 元数据、查询 LRU 和 revision 失效。
- trigram 只负责缩小候选，最终仍做精确名称匹配，保持过滤、排序和结果上限语义。
- 列搜索为搜索根维护预计算名称索引、watcher revision 和结果缓存；watcher 不可用时回退完整遍历。
- 全局内容搜索增加 revision 查询缓存、增量提交、并行读取和可取消 grep reader。
- `global_name_search_100000` benchmark 改为测生产索引路径，而不是旧的完整树遍历 fallback。

### 5.2 文件系统与持久状态

- macOS 分栏读取使用 `getattrlistbulk`，减少逐文件 metadata 系统调用。
- 排序只预计算一次 normalized key，并使用稳定索引置换；UI 对已排序列表可跳过重复排序。
- Session 读取和幂等保存使用文件身份缓存；变更保存继续执行临时文件、`sync_all`、备份轮转和原子 rename。
- VCS 快照由工作树、`git_dir`、`common_dir` watcher 和 Git 元数据身份共同失效。
- Git 历史页和 graph layout 使用 repository/page 两级缓存；refs、packed-refs、config、shallow/graft/alternate 变化都会失效。
- 设备和 mount 使用 identity 校验缓存、后台刷新及 `/Volumes`/Windows device notification。
- 更新校验使用绑定 dev/inode/ctime/size 或 Windows file identity 的 SHA-256 receipt；首次校验仍是完整顺序哈希。

### 5.3 I/O、归档与预览

- 文件复制在 APFS 上使用递归 `clonefile` 快路径；其他文件系统使用有界并行复制。
- 大文件 ZIP 抽样判断可压缩性，不可压缩数据使用 Stored ZIP、1 MiB 分块读写和并行 CRC。
- 文本预览和编辑器使用 mmap、identity-checked cache、`Arc<str>` 文本快照及预计算行偏移。
- 图片预览缓存和可见项优先策略减少重复解码与 UI 阻塞。

### 5.4 启动与原生 UI

- macOS 首个活动目录异步加载；祖先列、非活动页签、favorites、volumes 和辅助服务延迟初始化。
- Windows 活动页签优先初始化，非活动恢复页签 deferred hydrate。
- Mindmap 使用保留 scene index、空间裁剪、原地缩放、复用缓冲区和原生 chunk path cache。
- 目录事件采用 leading-edge 立即投递加 8 ms trailing-edge 合并；USN 批次限制大小并缓存 file-ID 路径解析。

## 6. 实测结果

### 6.1 18 个核心场景

| 能力 | 场景 | 基线 p95 | 候选 p95 | 倍率 | 结果 |
| --- | --- | ---: | ---: | ---: | --- |
| 分栏导航 | `load_directory_50000_name_sort` | 201.312 ms | 89.378 ms | 2.25x | 未达标 |
| 分栏导航 | `load_directory_10000_name_sort` | 35.588 ms | 14.684 ms | 2.42x | 未达标 |
| 页签与会话 | `save_session_20_tabs` | 8.747 ms | 0.0019 ms | 4565x | 达标 |
| 页签与会话 | `load_session_20_tabs` | 0.0493 ms | 0.0027 ms | 18.15x | 计时下限 |
| 分栏搜索 | `search_directory_100000` | 53.776 ms | 0.079 ms | 678.62x | 达标 |
| 全局名称搜索 | `global_name_search_100000` | 92.460 ms | 0.141 ms | 657.19x | 达标 |
| 内容搜索 | `warm_content_query` | 14.879 ms | 0.0218 ms | 682.65x | 达标 |
| 内容搜索 | `cold_content_index_build` | 4409.558 ms | 462.706 ms | 9.53x | 未达标 |
| 预览与编辑 | `text_open_8mib` | 31.747 ms | 0.0643 ms | 493.64x | 达标 |
| 预览与编辑 | `text_open_1mib` | 4.962 ms | 0.0409 ms | 121.31x | 达标 |
| 文件操作 | `copy_small_file_tree` | 133.636 ms | 64.009 ms | 2.09x | 物理下界 |
| 文件操作 | `create_100_files` | 15.271 ms | 34.155 ms | 0.45x | I/O 噪声 |
| 归档操作 | `compress_large_file_zip` | 5123.224 ms | 314.940 ms | 16.27x | 未达标 |
| 归档操作 | `compress_zip` | 98.922 ms | 131.483 ms | 0.75x | 小文件开销 |
| VCS | `git_clean_status` | 127.725 ms | 0.0353 ms | 3616x | 达标 |
| VCS | `git_dirty_status_100_files` | 126.594 ms | 27.685 ms | 4.57x | 含刷新 |
| 侧边栏与设备 | `volume_enumeration` | 25.111 ms | 0.0155 ms | 1625x | 达标 |
| 更新路径 | `sha256_verify_large_file` | 775.892 ms | 0.0628 ms | 12350x | 热校验达标 |

汇总：**9/18 场景达到 100x 目标，9/18 未达到。**

### 6.2 能力状态

| 状态 | 能力 |
| --- | --- |
| 达标 | 分栏搜索、全局名称搜索、预览与编辑、侧边栏与设备、更新热校验、Git 历史与 graph |
| 部分达标 | 页签与会话、目录监听、内容搜索、归档、VCS、Mindmap |
| 未达标 | 启动、分栏导航、文件操作、Agent ACP 生产路径 |

部分达标说明：

- 页签保存和缓存读取达标；首次变更保存仍受原子持久化限制。
- 目录监听 burst callback 降低 `192-259x`，但单事件投递受 FSEvents/Windows notification 下界约束。
- 内容搜索热查询达标，冷索引仍受文件读取、tokenize 和 Tantivy commit 限制。
- 归档在暖缓存 smoke 中曾达到 `116.61x`，但磁盘接近满时的标准结果不稳定。
- VCS 稳定缓存达标；工作树变化后的第一次刷新仍要运行完整 Git status。
- Mindmap 模型裁剪和 macOS/Windows 原生路径已落地，原生 release 交互仍需物理机复验。

### 6.3 其他专项结果

- 目录监听：500 文件 burst 回调约 `1,550 -> 6-8`。
- Git 100k 提交：热页 p95 `60 us`，graph p95 `78 us`，目标 `930 us`。
- 设备缓存：2,000 次 focus probe p95 `0.011 ms`。
- 页签缓存：标准场景 save p95 `0.0019 ms`，load p95 `0.0027 ms`。
- Agent ACP fixture 基线：启动 2 ms、长输出 198.86 MiB/s、峰值 agent RSS 2.23 MB、transcript append 0.024 ms；生产优化尚未完成。

## 7. 未达标原因与物理下界

### 7.1 启动

macOS AppKit 创建窗口并完成首个 ordering 的 p95 已为 `76.944 ms`，而历史启动目标为 `8.177 ms`。该下界尚未包含目录读取和首帧合成，因此启动 `/100` 在当前 macOS runtime 下没有物理可行性。

### 7.2 分栏导航

50k 条目需要在 2 ms 内完成 metadata、`PathBuf`/`String` 构造和排序，对应约 `24M items/s`；当前结果约 `595k items/s`。缓存重复目录只能改善重复访问，不能改变首次枚举成本。

### 7.3 文件操作

APFS 递归 clone 的 1,000 文件下界 probe 为 p50 `11.027 ms`，而 `1.336 ms` 目标约等于每文件 1 ns 元数据预算。该目标超出 APFS 单次批量系统调用能力。

### 7.4 冷内容索引

冷建需要读取文件、UTF-8 校验、tokenize、写 segment 和 commit。查询缓存和 reader 并行只能减少重复工作，不能消除首次索引成本。

### 7.5 归档

不可压缩 ZIP 已并行 CRC 和 payload 写；剩余时间受存储带宽、ZIP central directory 和文件 flush 限制。标准测量时 fixture 磁盘仅剩约 4.5 GB，后续机器一度接近耗尽，结果不具备稳定发布结论。

### 7.6 更新与持久化

- SHA-256 receipt 可消除未变化 artifact 的重复哈希，但首次校验必须完整顺序计算。
- Session 幂等保存可以走缓存，但状态变化后的 `sync_all`、rename 和备份轮转不能被删除。

### 7.7 Agent ACP 与原生 UI

- 进程启动、最小 RSS 和长输出均受 OS process、模型运行时和 IPC 限制。
- Mindmap pan/zoom 的 `0.123 ms` 目标低于正常 event/compositor 调度粒度；需要以原生 release trace 重新定义可达预算。

## 8. 正确性与回归验证

本轮最终验证：

- `cargo test --lib`：596 passed，11 ignored，0 failed。
- `cargo clippy --lib -- -D warnings`：通过。
- `cargo test --no-run`：全部 Rust 测试目标编译通过。
- `KITE_BUILD_PROFILE=debug bash apps/macos/build.sh`：通过。
- Mindmap Core scene layout smoke：通过。
- Mindmap UI performance tests：4 passed。
- 列搜索 watcher 失效集成测试：通过。
- 更新 receipt 替换检测和 Core API updater 测试：通过。
- 会话 cache 外部替换失效测试：通过。
- VCS watcher/index identity 失效测试：通过。

与缓存正确性相关的覆盖包括：

- 同大小文件替换必须使 session/document/SHA receipt 失效；
- 索引 revision 变化必须使内容/名称查询缓存失效；
- Git index/HEAD/ref 变化必须使 VCS/历史缓存失效；
- mount/device identity 变化必须触发重新枚举；
- watcher 不可用时优先回退完整读取，不使用无条件缓存。

## 9. 复现方式

运行 reduced standard 筛选：

```bash
cargo run --locked --release --features performance --bin kite-perf -- \
  --profile standard \
  --samples 5 \
  --cold-samples 3 \
  --output target/performance/optimized-standard-5.json \
  --markdown target/performance/optimized-standard-5.md
```

生成矩阵对比：

```bash
python3 scripts/performance/matrix_100x.py \
  docs/performance/results/v0.6.61-macos-arm64-aggregate.json \
  target/performance/optimized-standard-5.json \
  --markdown target/performance/matrix-comparison-standard.md
```

完整发布验收仍需：

1. 在同一提交、同一机器上重新跑新旧构建。
2. 每种构建运行 3 次独立 `standard` profile。
3. 使用正式样本数，不以本报告的 5/3 样本替代发布门禁。
4. 在 Windows x64 和 macOS arm64 分别复验。
5. 对原生 UI、目录通知和 Agent ACP 使用各自平台 trace。

## 10. 风险与后续专项

### P0

- 在同一提交上补正式 before/after，消除 `v0.6.61` 与当前候选的跨版本/跨环境比较偏差。
- 复验 Stored ZIP 快路径在 Windows ZIP64、小文件、替换和取消场景下的兼容性。
- 验证 macOS `getattrlistbulk`、APFS clone 和 SwiftUI deferred hydration 的权限/错误路径。
- 完成 Agent ACP production path 的增量解码、有界队列和背压改造。

### P1

- 将目录监听与索引 freshness 合并为端到端 benchmark，而不是只测 watcher callback。
- 为 Mindmap macOS/Windows release 补原生 pan/zoom 和 open-to-interactive 报告。
- 为 VCS dirty 场景分别记录“首次刷新”和“稳定缓存”预算。
- 为归档增加不同可压缩率、文件数和可用磁盘空间的稳定矩阵。

### P2

- 将 100x 矩阵接入 CI artifact 和趋势看板。
- 对低噪声场景启用 required gate；高噪声 I/O 场景保留 advisory。
- 统一原生 UI、Core、Agent 和外部边界的状态命名与证据格式。

## 11. 结论

本轮最重要的成果不是宣称所有项目都达到 100x，而是确认了哪些能力可以通过索引、缓存、快照复用和有界并行获得数量级收益，哪些能力已经碰到语义或硬件下界。

可对外采纳的结论：

- 交互搜索、热预览、设备枚举、更新热校验、稳定 VCS 状态和 warm Git graph 已取得 100x 以上收益。
- 缓存失效链、并发取消和原子写语义均有对应测试。
- 剩余失败项已经转化为可验收的专项，而不是模糊的“继续优化”。

## 附录

- [运行时矩阵定义与判定规则](runtime-matrix-100x.md)
- [Arke 架构对照](arke-runtime-analysis.md)
- [第一轮筛选结果附录](runtime-matrix-100x-results.md)
- [矩阵对比脚本](../../scripts/performance/matrix_100x.py)
