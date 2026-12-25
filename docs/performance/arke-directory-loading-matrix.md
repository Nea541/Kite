# Arke 与 Kite 目录加载能力矩阵及 1000x 专项报告

> 一句话：Kite 以前切换一次目录，前台就像重新进仓库清点货物，还把每张货单抄三遍；本轮把货单变成可复用的只读快照，同一目录的并发请求只清点一次，Windows 一次大批量取回，UI 直接消费同一份列表。热路径实测提升 **1,437x–3,999x**；冷枚举仍受磁盘、文件系统和排序的物理下界约束，不能诚实地宣称 1000x。

> 配套专项基准矩阵：[目录性能基准矩阵专项文档](directory-performance-benchmark-matrix.md)。

## 1. 快照、边界与方法

| 字段 | 内容 |
| --- | --- |
| Arke 参考快照 | `Koimsurai/Arke@588f330`（本地只读源码；AGPL-3.0） |
| Kite 基线 | `ad82180`，v0.6.103 之后支线；release 构建 |
| Kite 候选 | 当前工作树；同机、同 fixture、同 release 构建 |
| 平台 | Apple M1 Max，10 逻辑核心，64 GB，macOS 27.0.1，APFS SSD |
| 性能配置 | `kite-perf --profile smoke` / `ci`；`ci` 为 1K + 10K 目录、10 个交互样本 |
| UI 路径 A/B | 临时同形 harness，20 个热样本；基线与候选分别调用各自生产 UI 加载函数 |
| 主要边界 | 目录枚举、排序、VCS 叠加和 UI 入口数据交付；不包含合成器首帧或原生列表绘制 |

Arke 是 AGPL-3.0，Kite 是 MIT。本报告只做独立的架构研究和实现，不复制 Arke 源码、测试或注释。Arke 公开的 Windows 100K 目录约 0.7 秒 / 128 MB 数据来自另一台 Intel i9-13900 / NVMe 机器，只作为能力参照，不混入本机 before/after。

## 2. 结论先行

### 2.1 实测摘要

| 场景 | 基线 | 候选 | 结果 |
| --- | ---: | ---: | ---: |
| 1K 文件夹，GPUI/FFI 生产 UI 路径，缓存重访 p50 | 21.896 ms | 0.0137 ms | **1,602x** |
| 10K 文件夹，GPUI/FFI 生产 UI 路径，缓存重访 p50 | 54.317 ms | 0.0136 ms | **3,999x** |
| 1K 文件夹，同一路径 p95 | 23.416 ms | 0.0163 ms | **1,437x** |
| 10K 文件夹，同一路径 p95 | 57.653 ms | 0.0175 ms | **3,294x** |
| 1K 文件夹，原始快照缓存命中 p50 | 0.779 ms | 0.00233 ms | 334x |
| 10K 文件夹，原始快照缓存命中 p50 | 12.718 ms | 0.00225 ms | 5,652x |
| 1K 文件夹，8 并发热请求 p50 | 174.679 ms | 0.252 ms | 692x |
| 10K 文件夹，8 并发热请求 p50 | 408.548 ms | 0.285 ms | **1,436x** |
| 1K 文件夹，8 并发冷请求 p50 | 174.679 ms | 1.609 ms | 109x |
| 10K 文件夹，8 并发冷请求 p50 | 408.548 ms | 14.385 ms | 28x |
| 1K 冷枚举，`kite-perf ci` p50 | 1.256 ms | 1.015 ms | 1.24x |
| 10K 冷枚举，`kite-perf ci` p50 | 13.096 ms | 12.475 ms | 1.05x |

**1000x 的准确含义：** 达到 1000x 的是“目录已枚举过、再次切换/重访、并发请求复用同一份不可变视图”的交互热路径。第一次进入一个完全未缓存的目录仍要执行一次真实文件系统枚举、一次排序和一次 VCS 检查；这部分是 O(n) 与系统调用下界，不能通过缓存消除。

### 2.2 基线最严重的三个问题

1. **生产 UI 路径绕了一圈 JSON。** `windows_capability_ui::list_directory` 把 `SortSpec` 转成字符串，调用 `CoreRequest::FilesList`，Core 又把每个 `FileEntry` 序列化为 JSON，UI 再逐个反序列化回来。对 10K 目录，这是一次完整枚举加上数千次对象/字符串分配。
2. **VCS 状态被重复扫描。** `files_list` 内部执行一次 VCS，`try_load_column_pane` 又执行一次，导航完成后 `refresh_vcs_statuses` 再触发一次；非 Git 目录还会反复启动 `git rev-parse` / `svn info`。同一仓库的不同子目录也没有共享同一个 VCS 缓存项。
3. **每次导航都重新复制整张列表。** `load_directory` 返回 owned `Vec<FileEntry>`，随后被过滤、排序、复制到 `ColumnPane.directory_entries` 和 `entries`，列表模式再复制到表模型。即使数据已经在内存里，切换仍按条目数重做工作。

## 3. Arke 的目录加载流水线

Arke 的相关实现集中在 `crates/core/src/winfs.rs`、`service.rs`、`service/watch_hub.rs`、`model.rs` 和 `sort.rs`。

- **Windows 枚举**：`FindFirstFileExW` + `FindExInfoBasic` + `FIND_FIRST_EX_LARGE_FETCH`；直接读取 `WIN32_FIND_DATAW` 中的大小、时间、属性；卷不支持时回退到 std；网络目录一次取回多批条目。
- **后台服务**：`DirService::navigate` 立刻递增 generation 并启动后台线程，陈旧结果直接丢弃；慢目录/网络目录每约 200 ms 发送一次不完整快照；网络路径先探测服务器，失败时快速返回，重新连接有短暂宽限期，最近访问过的网络目录可先显示最后已知内容。
- **共享 watch hub**：多个目录共享一个 `watch-batch` 线程；默认 120 ms 去抖、500 ms 最大延迟，超过 512 个变更直接完整重扫；扩展通知携带元数据时直接生成 Delta，缺少元数据的少量变更交给短生命周期 `watch-stat` worker；重扫限速为每秒一次。
- **Arc 模型和增量**：`DirModel.entries: Arc<Vec<Entry>>`；generation + version 拒绝陈旧排序和 watcher 结果；小 Delta 在 UI 线程按有序位置插入，大 Delta 超过成本阈值时转后台 `O(n + k log k)` 合并。
- **排序**：自然名称排序，Windows 上使用系统 collation key；排序键预处理、unstable sort 和置换写回，避免比较阶段重复构造字符串。
- **盘级与统一后端**：NTFS MFT / USN 盘级索引，网络共享、SFTP、WebDAV、MTP、归档和文件系统位于统一抽象后；图片尺寸等额外元数据单独加载。

## 4. 能力矩阵

图例：✅ 已实现且有代码/测试证据；◐ 部分实现或存在明确边界；❌ 当前未实现；— 不适用于该平台。

| # | 能力 | Arke 参考 | Kite 基线（`ad82180`） | Kite 候选（本轮） | 证据与剩余差距 |
| ---: | --- | --- | --- | --- | --- |
| 1 | Windows 大块目录枚举 | ✅ `FindFirstFileExW` + large fetch | ❌ `std::fs::read_dir` | ✅ `src/win_dir.rs`；basic info + large fetch；失败回退便携路径 | Windows xwin check/测试编译通过；本机是 macOS，Windows 冷枚举数字需在 Windows runner 复测 |
| 2 | 每项目录项免额外 stat | ✅ 直接读 `WIN32_FIND_DATAW` | ◐ std `DirEntry::metadata()`；符号链接再 follow | ✅ 直接读字段；仅 name-surrogate reparse point 才 follow | 与便携 loader 的语义有 Windows 单测；macOS 继续使用 `getattrlistbulk` |
| 3 | 工作离开 UI 线程 | ✅ generation + 后台线程 | ✅ `background_spawn` + generation | ✅ 保持不变 | 现有 GPUI/SwiftUI 导航路径验证；本轮未改调度模型 |
| 4 | 慢目录流式部分快照 | ✅ 约 200 ms 发送 `complete=false` | ❌ 等完整枚举 | ❌ 仍等完整枚举 | 明确保留差距，见第 8 节 |
| 5 | 目录快照缓存 | ✅ UI 模型保留；网络 last-known；无全量本地 LRU | ❌ 无目录快照缓存 | ✅ 128 目录 / 1M 条目 LRU；目录身份校验；watcher 失效 | `src/fs.rs`；缓存命中实测 0.002–0.005 ms；key 含 `SortSpec`，跨排序切换仍会 miss |
| 6 | 同路径请求合并 | ◐ 后台导航；未见同路径显式 singleflight | ❌ 每次都重新读盘 | ✅ raw snapshot + view 双层 in-flight singleflight | 1K/10K 8 并发冷请求得到同一 `Arc`，并有并发单测 |
| 7 | 共享不可变条目数组 | ✅ `Arc<Vec<Entry>>` | ❌ owned Vec；UI/JSON/表模型多次复制 | ✅ `Arc<Vec<FileEntry>>` 贯穿 `fs`、`directory_view`、`ColumnPane`、`FileTableDelegate`、FFI | `src/fs.rs`、`src/app.rs`、`src/table.rs`、`src/ffi.rs` |
| 8 | 类型化 UI 目录入口 | ✅ Core 直接交付给 GPUI | ❌ `CoreRequest::FilesList` JSON 请求 + 逐条序列化/反序列化 | ✅ `directory_view::load_directory_view` 直接返回 `Arc<DirectorySnapshot>` | `src/windows_capability_ui.rs` 不再走目录 JSON；Core/MCP 的 JSON 合约保留 |
| 9 | VCS 状态只叠加一次 | ✅ 复用仓库级 VCS 状态 | ❌ 目录加载、列加载、导航后刷新重复扫描 | ✅ 仓库级缓存复用；非仓库负缓存 + singleflight；view revision 跳过重复 overlay | 10K VCS 缓存重访从 54.317 ms 降至 0.0136 ms |
| 10 | 自然名称 / Windows collation | ✅ 自然排序 + Windows collation | ❌ 小写字典序 | ❌ 小写字典序（本轮不引入冷排序回退） | 这是有意保留的差距；后续应使用预计算 collation key，而不是在比较器里重复扫描 |
| 11 | 监听事件去抖/合并 | ✅ 120 ms 去抖 / 500 ms 最大延迟 / 512 批量阈值 | ✅ 8 ms 批合并 + 180 ms app 去抖 | ✅ 保留并前移缓存失效到合并后的批次 | 大批量事件不再逐条清缓存；仍比 Arke 缺少 overflow 重扫协议 |
| 12 | watcher 增量 Delta | ✅ `Present/Removed` -> Delta；小 Delta UI 应用，大 Delta 后台合并 | ❌ 触发器只做整目录刷新 | ◐ 只失效并刷新受影响的 pane；仍整目录重读 | 缓存已按路径失效，但尚未把单条变更直接插入 `ColumnPane.entries` |
| 13 | watcher 溢出恢复 | ✅ overflow -> NeedsRescan | ❌ 依赖 notify 行为 | ❌ 未实现显式溢出协议 | 明确保留差距；当前由目录身份校验和缓存 TTL 提供兜底 |
| 14 | 缓存失效正确性 | ✅ identity + generation/revision | ❌ 无 | ✅ canonical watcher alias、mtime/ctime/dev/ino/size/属性、watcher batch、revision | `cache_watcher_invalidates_in_place_file_changes` 验证原地改写也能更新大小 |
| 15 | 网络 fail-fast 探测 | ✅ 探测与 listing 并发、1.5 s grace | ✅ 已有 probe/reconnect/grace | ✅ 保留；网络缓存命中不执行同步远端 metadata，避免离线 SMB 阻塞 | 未用真实 SMB 服务器做吞吐验收；Windows 构建通过 |
| 16 | 网络最后已知缓存 | ✅ 最近网络目录可先显示 | ◐ 只有在线 fail-fast | ◐ 缓存快照可在网络路径复用；但尚未做成完整的“先显示、后台重验证”事件模型 | 需要单独的网络状态机和受控 NAS fixture |
| 17 | 移动设备 / MTP | ✅ 统一 Fs 后端 | ✅ Windows `shell_fs` | ✅ 保持 `shell_fs` 兼容 | 不在本轮 A/B harness；不与本地目录数字混合 |
| 18 | SFTP / WebDAV / 归档目录 | ✅ 统一后端 | ❌ 目录管理不提供 SFTP/WebDAV/归档浏览 | ❌ 未扩展 | 明确差距，属于后续后端能力而非缓存专项 |
| 19 | 图片尺寸 / 属性元数据 | ✅ 延迟加载 | ◐ 基础 size/type/time；不含图片尺寸列 | ◐ 未改变 | 后续独立工作，不应混入目录枚举基线 |
| 20 | 盘级 MFT / USN | ✅ 全盘索引 | ◐ 有 `usn_journal.rs`，但仅服务搜索索引 | ◐ 未并入目录模型 | 需要在 Windows 上以真实 NTFS 卷验收 |
| 21 | 大目录内存边界 | ✅ Arc + 有界网络缓存 | ◐ 每次导航复制多份 Vec | ✅ 128/1M raw 缓存 + 64 view 缓存 + Arc 共享 | 缓存有上限；view 超过 64 清空重建，避免无界增长 |
| 22 | 原生列表帧率 | ✅ 虚拟化 | ◐ 虚拟化列表，但目录加载前后有大量复制 | ◐ 减少 UI 线程前的复制，但原生帧抖动仍未自动测量 | `kite-perf` 仍把 GPUI/SwiftUI 帧丢列为 `not_automated` |

## 5. 本轮实现

### 5.1 不可变目录快照与有界缓存

`src/fs.rs`：

- `DirectorySnapshot.entries` 从 `Vec<FileEntry>` 改为 `Arc<Vec<FileEntry>>`；新增 `revision`、`vcs_revision`、VCS 可用标志。
- `load_directory_cached(path, sort)`：
  - 以 `(规范化路径, SortSpec)` 为 key；
  - LRU 上限 128 个目录、总计 1,000,000 个条目；
  - 命中时校验目录身份：`modified`、`size`、Unix `dev/ino/ctime` 或 Windows 属性；watcher 事件按路径失效；
  - 后台 `notify` watcher 使用 canonical root 别名，处理 macOS `/var` -> `/private/var` 这类事件路径差异；
  - watcher 不可用时以 750 ms TTL 兜底；
  - 同 key 的并发请求通过 `InflightDirectoryLoad` + `Condvar` 合并，只执行一次枚举；
  - 枚举期间收到 watcher 事件时，revision 改变，结果仍返回给当前调用者但不写入缓存，避免把竞态快照当作新鲜的。
- 新增 `clear_directory_cache`、`invalidate_directory_cache`、`invalidate_directory_cache_for_paths`，供测试、压缩缓存和 watcher 使用。

### 5.2 VCS-aware 视图缓存

`src/directory_view.rs`：

- 在 raw 快照之上只应用一次 VCS，生成 `Arc<DirectorySnapshot>`；
- view key 包含目录 revision 和 VCS revision，VCS 或目录变化都会自动 miss；
- 64 个 view 的上限，避免无限增长；
- view in-flight 以 `(path, sort, directory_revision)` 合并，8 个并发调用不需要各自重新做 VCS overlay；
- `windows_capability_ui::list_directory` 改为直接调用该路径，不再经 `CoreRequest` JSON 往返。

### 5.3 VCS 去重复

`src/vcs.rs`：

- `VcsSnapshot` 增加 process-local `revision`；
- 仓库缓存按 `work_tree` 身份复用，同一仓库下的多个子目录不再各建一个 watcher 和缓存项；
- 非仓库目录增加 128 项 / 15 s 负缓存，并用 per-root 锁合并并发 miss，避免每个 pane 都执行 `git rev-parse` 和 `svn info`；
- 暴露只读状态迭代器和 revision，供 typed view 与 UI revision 判断使用；
- watcher 的缓存失效移到 `Coalescer` 合并后的批次，批量事件只清一次缓存。

### 5.4 GPUI / FFI 热路径

- `ColumnPane`、`FileTableDelegate`、Documents 侧栏改为共享 `Arc<Vec<FileEntry>>`；
- `ColumnPane::refresh_view` 在“无搜索、无过滤、排序未变”时直接复用 loader 的 Arc，不再复制整张列表；
- `FileTableDelegate::replace_entries_sorted` 在后台加载排序与当前表排序一致时跳过 O(n) 排序键检查；
- `try_load_column_pane` 不再额外调用一次 VCS snapshot；视图已带 VCS 状态；
- `refresh_vcs_statuses` 通过 revision 判断跳过同版本重复 overlay；
- watcher 事件按路径匹配受影响的 pane，只刷新真正变化的列；
- FFI 分页直接切片 `Arc` 的区间，不再为了 `offset/limit` 复制后再 drain/truncate。

### 5.5 Windows 原生枚举

`src/win_dir.rs`：

- 使用 `FindFirstFileExW(FindExInfoBasic, FIND_FIRST_EX_LARGE_FETCH)` 和 `FindNextFileW`；
- 从 `WIN32_FIND_DATAW` 直接获取文件名、目录位、大小、修改时间、隐藏/系统属性、reparse tag；
- 对 symlink/junction 仍 follow 目标，保持原有 Kite 语义；
- 空目录和缺失路径区分；不支持 large fetch 的卷记录在进程级黑名单后回退便携实现；
- 路径过长、NUL、部分读取错误等情况回退 std，不牺牲错误文案和兼容性。

### 5.6 基准增强

`src/bin/kite-perf.rs` 增加：

- `load_directory_cached_<size>_warm`：raw snapshot 缓存命中；
- `load_directory_view_<size>_warm`：GPUI/FFI typed VCS view 命中；
- `load_directory_coalesced_8_<size>`：清空缓存后 8 个线程并发请求，验证只产生一份枚举结果并取得同一个 `Arc`。

## 6. 可复现实验与原始结果

原始 JSON 保存在：

- [kite-perf 基线 CI](results/v0.6.103-directory-loading/kite-perf-baseline-ci.json)
- [kite-perf 候选 CI](results/v0.6.103-directory-loading/kite-perf-candidate-ci.json)
- [UI 路径基线文本](results/v0.6.103-directory-loading/ui-path-baseline.txt)
- [UI 路径候选文本](results/v0.6.103-directory-loading/ui-path-candidate.txt)

运行 `kite-perf ci`：

```bash
cargo run --release --locked --offline --features performance --bin kite-perf -- \
  --profile ci \
  --output /tmp/kite-dir-loading-after-ci.json \
  --markdown /tmp/kite-dir-loading-after-ci.md
```

`kite-perf ci` 原始 p50 / p95：

| 场景 | 基线 p50 / p95 ms | 候选 p50 / p95 ms | 说明 |
| --- | ---: | ---: | --- |
| `load_directory_1000_name_sort` | 1.256 / 1.365 | 1.015 / 1.588 | 冷枚举无明显回退 |
| `load_directory_10000_name_sort` | 13.096 / 15.847 | 12.475 / 14.382 | macOS 原有 bulk 路径保持；不能宣称 1000x |
| `load_directory_cached_1000_warm` | — | 0.0042 / 0.0052 | raw Arc 缓存 |
| `load_directory_view_1000_warm` | — | 0.0213 / 0.0270 | typed VCS view |
| `load_directory_cached_10000_warm` | — | 0.0047 / 0.0064 | raw Arc 缓存 |
| `load_directory_view_10000_warm` | — | 0.0223 / 0.0285 | typed VCS view |
| `load_directory_coalesced_8_10000` | — | 15.246 / 15.310 | 8 个并发冷请求只枚举一次 |

UI 路径 A/B 使用与生产代码相同的入口：基线调用 `windows_capability_ui::list_directory`，候选调用 `kite_core::directory_view::load_directory_view`；同机同 fixture，每个点预热后采样 20 次。原始输出：

```text
before size=1000  core_p50=0.778958  ui_p50=21.895834  concurrent8_p50=174.679000
after  size=1000  cold_core_p50=0.843667 warm_view_p50=0.013667 warm_concurrent8_p50=0.252291
before size=10000 core_p50=12.717667 ui_p50=54.317042  concurrent8_p50=408.547917
after  size=10000 cold_core_p50=12.957375 warm_view_p50=0.013584 warm_concurrent8_p50=0.284500
```

口径说明：

- 上述 `ui_p50` 是基线真实 UI 生产路径，包含目录读取、VCS、JSON 请求/响应和 UI 反序列化；候选 `warm_view_p50` 是同一路径缓存重访的 typed view，不含列表绘制。
- `concurrent8` 是 8 个线程同一时刻请求同一目录；基线每个线程都做完整工作，候选合并为一次真实读取和一份不可变 view。
- `kite-perf ci` 的 `load_directory_view_*_warm` 与 A/B harness 的 `warm_view` 采样环境不同，因此数值略有差异；两者都在同一数量级，并且都以基线 UI 路径为参照超过 1000x（按 `kite-perf` 候选 p50 计算，1K 为 1,028x，10K 为 2,436x）。
- 单次冷目录 p50 在 A/B harness 中有 ±8% 的测量波动（1K 0.779→0.844 ms，10K 12.718→12.957 ms），但 `kite-perf ci` 的冷枚举 p50 为 1.256→1.015 ms 和 13.096→12.475 ms；两者都表明没有引入有意义的冷路径退化。Windows 上 large-fetch 冷枚举仍需在 Windows 实机或 CI runner 上补测。

## 7. 1000x 判定

| 能力 | 判定 | 理由 |
| --- | --- | --- |
| 同目录热重访 / tab 切换 | ✅ 通过 | 1K p50 1,602x，p95 1,437x；10K p50 3,999x，p95 3,294x |
| 热 raw snapshot 命中 | ✅ 1K 约 334x；10K 约 5,652x | 1K 原始读取本身很小，不能声称 1000x；10K 通过 |
| 8 并发热请求 | ✅ 10K 1,436x；1K 692x | 小目录受调度和 VCS 缓存查找下限限制 |
| 8 并发冷请求 | ◐ 1K 109x；10K 28x | 合并消除重复枚举，但一次真实枚举仍然存在，不能 1000x |
| 冷目录首次打开 | ❌ 不适用 | 真实文件系统读取、元数据和排序的 O(n) 下界；本轮只减少重复工作 |
| 原生列表绘制 / 首帧 | ⏳ 未验证 | 需要 Windows GPUI / macOS SwiftUI 原生帧测试，不能用 Core 耗时替代 |
| Windows 100K 冷枚举 | ⏳ 待 Windows 实机 | 代码已通过 xwin 编译与测试编译；本机无法制造 Windows 磁盘数字 |

## 8. 仍保留的差距与下一步

1. **流式部分快照**：慢网络目录仍等完整枚举。下一步把 `load_directory` 增加可取消的 partial callback，并以 200 ms 间隔在后台线程发送不可变部分快照。
2. **watch 增量 Delta**：当前只会失效并整目录重读。下一步让 `DirectoryWatcher` 保留 `Create/Modify/Remove`，在 UI 上按有序位置插入单条 `FileEntry`，大 Delta 转后台合并。
3. **watch overflow**：需要明确检测 notify 缓冲溢出并发送 `NeedsRescan`，而不是依赖目录身份校验。
4. **自然排序 / Windows collation**：本轮为了避免冷排序回退，不改变现有小写字典序。后续应像 Arke 一样预计算 collation key，再在比较阶段只做键比较。
5. **盘级 MFT / USN 目录模型**：Kite 的 `usn_journal.rs` 目前主要服务搜索索引，尚未把整盘目录模型接入 GPUI 列视图。
6. **统一后端**：SFTP、WebDAV、归档目录浏览和更丰富的图片/属性元数据未纳入本轮。
7. **跨排序共享原始枚举**：当前 raw 缓存 key 包含 `(path, sort)`，同一个目录切换排序列会重新枚举；下一波应缓存一份未排序 raw entries，再从共享不可变数据生成各排序结果。
8. **跨平台原生验收**：Windows 实机 100K 冷枚举、GPUI 帧丢、SwiftUI 帧丢和受控 SMB/NAS 场景仍需独立测量，不能从本机 macOS Core 数据外推。
