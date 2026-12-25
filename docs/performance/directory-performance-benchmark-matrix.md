# 目录性能基准矩阵专项文档

> 专项：Kite 目录加载、排序、缓存与并发性能
> 基线：`ad82180`（v0.6.103 后支线）
> 候选：当前工作树（未提交）
> 状态：本机测量与回归完成；Windows 实机冷枚举、原生帧抖动待独立 runner 验收

## 1. 一句话结论

目录加载像去仓库取货：以前每次切换目录都要重新进仓清点，还把同一张货单抄三遍；现在保留一份共享的只读货单，同目录并发只清点一次，UI 直接复用同一份列表。**缓存重访的 UI 生产路径达到 1,437x–3,999x；冷目录首次打开仍受真实磁盘枚举和排序的物理下界约束，不能宣称 1000x。**

### 1.1 测试环境

| 字段 | 值 |
| --- | --- |
| 机器 | Apple M1 Max，10 逻辑核心，64 GB RAM |
| 系统 | macOS 27.0.1（build 26A434），APFS SSD |
| 构建 | release，`--locked --offline` |
| Core 配置 | `kite-perf --profile ci`：1K + 10K 平铺目录，10 交互样本，5 冷样本 |
| UI 路径 A/B | 同形临时 harness；基线调用 `windows_capability_ui::list_directory`，候选调用 `directory_view::load_directory_view`；20 个热样本 |
| 数据口径 | 延迟为 `Instant` 墙钟毫秒；p50/p95 按样本线性插值；热缓存不清理 OS cache |
| Arke 参照 | `Koimsurai/Arke@588f330`，仅作架构与能力参照，不混入本机 before/after |

原始结果：

- [kite-perf 基线 CI JSON](results/v0.6.103-directory-loading/kite-perf-baseline-ci.json)
- [kite-perf 候选 CI JSON](results/v0.6.103-directory-loading/kite-perf-candidate-ci.json)
- [UI 路径基线输出](results/v0.6.103-directory-loading/ui-path-baseline.txt)
- [UI 路径候选输出](results/v0.6.103-directory-loading/ui-path-candidate.txt)
- [Arke / Kite 能力矩阵与实现说明](arke-directory-loading-matrix.md)

## 2. 端到端目录加载矩阵（UI 生产路径）

基线入口包含：目录枚举、VCS 状态、`CoreRequest::FilesList` JSON 往返、UI 反序列化和列表模型交付。候选入口为 typed `directory_view`，不包含原生列表绘制。

| 规模 / 场景 | 基线 p50 / p95 ms | 候选 p50 / p95 ms | p50 提升 | p95 提升 | 判定 |
| --- | ---: | ---: | ---: | ---: | --- |
| 1K，首次冷加载 | 21.896 / 23.416 | 1.677 / — | 13.05x | — | 消除 JSON、重复 VCS 和多余复制，仍受冷枚举限制 |
| 1K，缓存重访 | 21.896 / 23.416 | 0.0137 / 0.0163 | **1,602x** | **1,437x** | **通过 1000x** |
| 10K，首次冷加载 | 54.317 / 57.653 | 14.892 / — | 3.65x | — | 冷枚举仍有 O(n) 下界 |
| 10K，缓存重访 | 54.317 / 57.653 | 0.0136 / 0.0175 | **3,999x** | **3,294x** | **通过 1000x** |
| 1K，8 并发热请求 | 174.679 / — | 0.252 / — | 692x | — | 接近 1000x；受线程调度和 VCS 查找下限限制 |
| 10K，8 并发热请求 | 408.548 / — | 0.285 / — | **1,436x** | — | **通过 1000x** |
| 1K，8 并发冷请求 | 174.679 / — | 1.609 / — | 109x | — | 8 个请求只做一次真实枚举，仍受单次冷枚举限制 |
| 10K，8 并发冷请求 | 408.548 / — | 14.385 / — | 28x | — | 同上；相对候选单次冷加载 14.892 ms 基本持平 |

UI 路径 A/B 原始输出：

```text
before size=1000  core_p50=0.778958  ui_p50=21.895834  concurrent8_p50=174.679000
after  size=1000  cold_core_p50=0.843667 warm_view_p50=0.013667 warm_concurrent8_p50=0.252291 cold_view_p50=1.677333 concurrent8_p50=1.609292
before size=10000 core_p50=12.717667 ui_p50=54.317042  concurrent8_p50=408.547917
after  size=10000 cold_core_p50=12.957375 warm_view_p50=0.013584 warm_concurrent8_p50=0.284500 cold_view_p50=14.891667 concurrent8_p50=14.384500
```

## 3. Core 与缓存矩阵（`kite-perf --profile ci`）

| 场景 | 基线 p50 / p95 ms | 候选 p50 / p95 ms | 候选 items/s（p50） | p50 变化 | p95 变化 | 候选峰值 RSS 增量 |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| `load_directory_1000_name_sort`（冷） | 1.256 / 1.365 | 1.015 / 1.588 | 987,946 | 1.24x | 0.86x | 0.22 MiB |
| `load_directory_10000_name_sort`（冷） | 13.096 / 15.847 | 12.475 / 14.382 | 801,820 | 1.05x | 1.10x | 0.09 MiB |
| `load_directory_cached_1000_warm` | — | 0.0042 / 0.0052 | 236,486,207 | — | — | 0.02 MiB |
| `load_directory_view_1000_warm` | — | 0.0213 / 0.0270 | 46,921,949 | — | — | 0.02 MiB |
| `load_directory_cached_10000_warm` | — | 0.0047 / 0.0064 | 2,143,102,171 | — | — | 0.02 MiB |
| `load_directory_view_10000_warm` | — | 0.0223 / 0.0285 | 449,043,661 | — | — | 0.02 MiB |
| `load_directory_coalesced_8_10000` | — | 15.246 / 15.310 | 5,247,378 | — | — | 0.03 MiB |

口径说明：

- `items/s` 是 harness 按逻辑条目计算的派生值；热缓存值代表控制面和不可变快照命中，不代表持续磁盘吞吐。
- `load_directory_cached_*_warm` 测量原始 `Arc<DirectorySnapshot>` 命中；`load_directory_view_*_warm` 测量 GPUI/FFI 使用的 VCS-aware typed view 命中。
- 1K 冷枚举 p95 出现 1.588 ms 的高值而 p50 为 1.015 ms，属于小样本抖动；10K 冷枚举 p50 和 p95 都保持稳定。
- RSS 是每 10 ms 采样一次的最大增量；0.02–0.22 MiB 的差异不应被解读为显著内存结论。

## 4. 10K 排序矩阵

排序输入为同一 10K 目录已加载后的 `Vec<FileEntry>`；测试不包含目录枚举。

| 排序键 | 基线 p50 / p95 ms | 候选 p50 / p95 ms | p50 对比 | p95 对比 | 判定 |
| --- | ---: | ---: | ---: | ---: | --- |
| Name | 1.122 / 1.415 | 1.052 / 1.299 | 1.07x | 1.09x | 通过 |
| Modified | 2.066 / 4.135 | 2.037 / 2.617 | 1.01x | 1.58x | 通过 |
| Kind | 3.561 / 4.966 | 3.080 / 3.773 | 1.16x | 1.32x | 通过 |
| Size | 2.928 / 4.293 | 2.390 / 3.312 | 1.23x | 1.30x | 通过 |
| VCS | 2.789 / 3.672 | 3.013 / 4.152 | 0.93x | 0.88x | 观察项：p95 约 +13%，需在发布门禁复测，不能视为达标 |

说明：本轮没有引入 Arke 的自然排序 / Windows collation，排序比较器保持原有小写字典序，以避免在未做 collation key 预计算前引入冷排序回退。

## 5. 并发矩阵

并发测试让 8 个线程在同一 barrier 后同时请求同一目录；基线每个线程执行完整工作，候选在 raw snapshot 与 typed view 两层合并请求。

| 规模 | 模式 | 基线 p50 ms | 候选 p50 ms | 提升 | 结论 |
| ---: | --- | ---: | ---: | ---: | --- |
| 1K | 8 并发热请求 | 174.679 | 0.252 | 692x | 调度/VCS 下限，未到 1000x |
| 10K | 8 并发热请求 | 408.548 | 0.285 | **1,436x** | 达标 |
| 1K | 8 并发冷请求 | 174.679 | 1.609 | 109x | 合并为一次枚举 |
| 10K | 8 并发冷请求 | 408.548 | 14.385 | 28x | 合并为一次枚举，受冷枚举限制 |

补充：`kite-perf ci` 的 `load_directory_coalesced_8_10000` 为 15.246 ms（p50）/ 15.310 ms（p95），与单次冷枚举 12.475 ms 相比，相当于 8 倍工作量只增加约 22% 延迟；单次冷枚举和 8 并发冷请求均受真实文件系统工作限制。

## 6. 1000x 达标矩阵与剩余边界

| 能力 | 目标 | 实测 / 状态 | 结论 | 物理或实现边界 |
| --- | --- | --- | --- | --- |
| 同目录缓存重访 | p95 ≥ 1000x | 1K 1,437x；10K 3,294x | ✅ 达标 | 快照命中 + Arc 共享 |
| 10K 8 并发热请求 | p95 级达到 1000x | p50 1,436x | ✅ 达标 | 共享不可变 view |
| 1K 8 并发热请求 | 1000x | 692x | ◐ 未达标 | 小目录调度与 VCS 查找下限 |
| 原始快照热命中 | 1000x | 1K 334x；10K 5,652x | ◐ 10K 达标，1K 不达标 | 原始枚举太小，不能宣称千倍 |
| 冷目录首次打开 | 1000x | 1K 1.24x；10K 1.05x（Core p50） | ❌ 不适用 | 真实 I/O、元数据和排序的 O(n) 下界 |
| 8 并发冷请求 | 尽可能合并 | 1K 109x；10K 28x | ◐ 部分达标 | 只消除重复枚举，不免除一次枚举 |
| 目录排序切换 | 无回归 | 4/5 项持平或提升；VCS p95 约 +13% | ⚠️ 观察项 | 本轮未改自然 collation；VCS 排序需复测 |
| Windows large-fetch 冷枚举 | 降低网络/本地冷枚举 | 代码与 xwin 编译通过 | ⏳ 待实机 | 需要 Windows runner / 真实 NTFS 100K 基准 |
| watcher 增量 Delta | 单条变更不走整目录重读 | 只刷新受影响 pane，仍整目录重载 | ⏳ 下一步 | 需要把 `Create/Modify/Remove` 转为 `Delta` |
| watcher overflow | 溢出触发全量重扫 | 未实现显式协议 | ❌ 保留差距 | 当前靠身份校验与 TTL 兜底 |
| 慢目录流式快照 | 200 ms 内出现部分内容 | 仍等待完整枚举 | ❌ 保留差距 | 现状无可取消 partial callback |
| 原生帧抖动 / 首帧 | 不以 Core 时间替代 | `not_automated` | ⏳ 未验收 | 需要 GPUI/SwiftUI 原生 runner |
| 内存边界 | 缓存有界 | 128 raw 目录 / 1M 条目；64 view | ✅ 通过 | 常量约束 + LRU/清空策略 |
| 网络/移动设备 | 不混入本机数字 | 本机未做受控 NAS/MTP/网络吞吐 | ⏳ 未验收 | 需要受控 SMB/NAS 与设备 fixture |

## 7. 回归与验收矩阵

| 检查 | 结果 | 说明 |
| --- | --- | --- |
| `cargo fmt --all -- --check` | ✅ 通过 | 格式门禁 |
| `cargo clippy --locked --offline --lib -- -D warnings` | ✅ 通过 | Core 库 |
| `cargo clippy --locked --offline --features gpui-preview --bin kite-explorer -- -D warnings` | ✅ 通过 | GPUI 二进制 |
| `cargo xwin clippy --target x86_64-pc-windows-msvc --features windows-ui --bin kite-explorer -- -D warnings` | ✅ 通过 | Windows 交叉编译 |
| `cargo test --locked --offline --lib` | ✅ 651 passed / 11 ignored | 包含缓存命中、并发 singleflight、watcher 原地改写失效等单测 |
| `cargo test --locked --offline --test core_api_ffi` | ✅ 4 passed | FFI 分页和 typed listing |
| `cargo xwin check --target x86_64-pc-windows-msvc --tests --lib` | ✅ 通过 | Windows 测试目标编译 |
| `kite-perf --profile ci` | ✅ 完成 | 数据见本文第 3 节与 JSON |
| `kite-perf --profile smoke`（最终 release 构建） | ✅ 完成 | 构建/运行冒烟通过 |
| 原生 GPUI/SwiftUI 帧抖动 | ⏳ 未自动化 | 现有 `kite-perf` 标为 `not_automated` |
| Windows 100K 实机冷枚举 | ⏳ 待 runner | 本机为 macOS，不能外推 |
| `.github/scripts/check-ui-boundary.py` | ⚠️ 基线既存失败 | 基线 `ad82180` 与候选均报同样 3 条 `update_route` 旧依赖，不是本轮引入 |

## 8. 复现命令

Core / 缓存矩阵：

```bash
cargo run --release --locked --offline --features performance --bin kite-perf -- \
  --profile ci \
  --output /tmp/kite-dir-loading-after-ci.json \
  --markdown /tmp/kite-dir-loading-after-ci.md
```

最终 release 冒烟：

```bash
cargo run --release --locked --offline --features performance --bin kite-perf -- \
  --profile smoke \
  --output /tmp/kite-dir-loading-after-smoke.json \
  --markdown /tmp/kite-dir-loading-after-smoke.md
```

基准输出字段：

- `summary.p50_ms`、`summary.p95_ms`、`summary.max_ms`：延迟；
- `summary.throughput_p50`：逻辑条目吞吐；
- `summary.peak_rss_delta_bytes_max`：采样 RSS 增量；
- `results[].notes`：每个场景的数据边界；
- UI 路径 A/B 文本输出保留在本文的 `results/v0.6.103-directory-loading/` 目录。

## 9. 发布判断

- **可以把目录热重访、10K 8 并发热请求作为 1000x 专项成果发布说明**，但必须同时写清“热缓存重访”语义。
- **不能把冷目录首次打开、排序或 8 并发冷请求写成 1000x**；它们是真实 I/O 与 O(n) 排序约束。
- 本轮应把 `VCS` 排序 p95 的约 13% 波动列为观察项，而不是隐藏；在真实 Windows/macOS release runner 上继续采样。
- 下一轮优先级：流式部分快照 > watcher 增量 Delta / overflow > raw entries 跨排序复用 > Windows 100K 实机基准 > MFT/USN 与统一远程后端。
