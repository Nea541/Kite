# macOS 大目录启动性能复盘（v0.6.99）

日期：2026-12-09  
范围：macOS 主窗口，Navigation Sidebar / File Workspace 首屏，以及目录前进/后退  
状态：已合入 `prototype/macos-ui-refactor`

## 1. 结论

本轮没有把“启动快 100 倍”作为可交付结论。macOS 进程启动、AppKit 窗口创建和首帧提交都存在不可压缩的固定成本，当前证据不支持全局 100 倍提升。

在真实 `10,000` 文件目录上，本轮获得了稳定、可复现的改善：

| 指标 | 改造前 p50 | 改造后 p50 | 变化 |
| --- | ---: | ---: | ---: |
| Launch → 真实目录内容 | 1,481 ms | 765 ms | -48.3%，约 1.94× |
| Process entry → 真实目录内容 | 1,358 ms | 656 ms | -51.7%，约 2.07× |
| 峰值 RSS | 234.1 MB | 170.6 MB | -27.1% |

前进/后退则走了另一条性能路径：恢复 UI 状态改为内存快照，不再同步重扫目录。实测 `history_restore_start → history_restore_end` 为 `1 ms`；磁盘外部变化由后台刷新校正，实测刷新约 `360 ms`，不阻塞交互。

结论边界：

- 上述启动数字是 `macos.first_content` 事件代理，不是合成器确认首帧。
- 改造前基线为同机 3 次，改造后为 10 次；基线样本数不足，因此 p95 不作为正式发布门槛。
- 热缓存结果与首次进程结果分开记录。
- 本报告证明“10k 目录下的交互可用内容明显更快”，不证明所有平台或所有目录规模同比提升。

## 2. 实验条件

| 字段 | 内容 |
| --- | --- |
| 平台 | macOS 27.0.1，arm64 |
| CPU | Apple M1 Max |
| 内存 | 64 GB |
| App | Kite `0.6.99` release |
| 数据 | 单个目录 10,000 个文件 |
| 启动入口 | `KITE_PERF_START_PATH` 指向固定 fixture |
| 启动停止条件 | 首个真实目录内容 ready，`macos.first_content` |
| 改造前代码 | `940bb86` 附近的 V2 工作树 |
| 核心优化提交 | `a746014` |
| 最终复验代码 | `1cd70de` |
| 样本 | 改造前 3 次，改造后 10 次 |
| 缓存 | 不主动清理；首次进程与热重启分别统计 |

## 3. 基线诊断

改造前首次进程的关键事件：

| 事件 | 相对 model start |
| --- | ---: |
| `macos.model_start` | 0 ms |
| `macos.model_ready` | 705 ms |
| `macos.first_content` | 1,541 ms |

问题不是单个 SwiftUI 视图，而是首屏关键路径串行承担了过多工作：

1. 主线程同步枚举当前目录和祖先目录。
2. 同步读取 favorites、volumes 和 VCS 状态。
3. 10k 条目经过通用 capability 的 JSON 编解码和 Swift 字典转换。
4. SwiftUI 列视图在首次出现前等待完整数据。
5. 默认视图再次排序 Core 已排好序的数据。
6. 列宽测量 key 每次重绘都比较完整 10k 条目数组。

## 4. 保留的优化

### 4.1 首屏与元数据解耦

修改文件：`apps/macos/Sources/KiteModel.swift`

- 首屏先安装 loading tab，目录列表异步加载。
- favorites、volumes 延后到后台。
- volume 刷新和内容搜索策略更新不再同步占用首屏线程。
- 只有所有列都不再 loading 时才发 `macos.first_content`，避免把 loading 占位误报成真实内容。
- 在真实内容可用前只显示轻量 loading 工作区，避免先创建大列表再切换到数据状态。

### 4.2 分页首屏与真实总数

修改文件：`src/ffi.rs`、`apps/macos/Sources/KiteCapabilityClient.swift`、`apps/macos/Sources/KiteModel.swift`

- 新增类型化 `listDirectoryOptions(path:sortBy:ascending:includeVcs:limit:)`。
- 当前目录首屏传输 400 条；祖先列首屏最多 200 条。
- DTO 同时返回 `totalEntries`，状态栏和目录标题仍显示真实总数。
- 后台完整刷新随后补齐全部条目。
- VCS 状态从首屏请求中移除，由后台刷新补上。
- 用户导航有 generation / placeholder identity 校验，过期后台结果不会覆盖新选择。

该设计不是“只显示前 400 条”：

- 首屏数据可立即浏览、选择和打开。
- 完整列表在后台刷新后替换。
- 已实机验证 10,000 文件 fixture 最终显示 10,001 项，包括目录本身和全部文件。

### 4.3 绕过 capability JSON 热路径

修改文件：`src/core_api.rs`、`src/ffi.rs`、`apps/macos/Sources/KiteCapabilityClient.swift`

- `filesList` 改走 UniFFI 类型化接口。
- 删除 10k 文件列表的 JSON 序列化、JSON 解析和 `[String: Any]` 转换。
- 通用 capability `files_list` 仍保留，并新增可选 `include_vcs` 参数供其它调用方使用。
- Core 类型化分页测试覆盖：页大小、真实总数、名称排序和无 VCS 模式。

### 4.4 去掉重复 O(n) 工作

修改文件：`apps/macos/Sources/KiteModel.swift`、`apps/macos/Sources/KiteColumnBrowser.swift`

- Core 已按名称升序返回时，默认视图不再重新排序 10k 条目。
- 无选择状态时不再构造完整 visible path Set。
- 列宽测量 key 不再持有并比较完整 `[BrowserEntry]`，改为列标识、条目数和首尾路径。
- 后台完整刷新时，DTO → `BrowserEntry` 映射移到后台，主线程只提交已准备的数据。

### 4.5 大列表使用虚拟化原生后端

修改文件：`apps/macos/Sources/KiteColumnBrowser.swift`、`apps/macos/Sources/ContentView.swift`

- 文件列从 `ScrollView + LazyVStack` 迁移到 SwiftUI `List`。
- `List` 在真实数据 ready 后才创建，减少“loading 状态 → 大列表”切换造成的布局重入。
- 首屏布局耗时从约 200 ms 级缩到数十毫秒级。
- 该选择优先保证 10k 行首次布局和滚动回收性能。

### 4.6 历史导航内存快照

修改文件：`apps/macos/Sources/KiteModel.swift`

- `backStack` / `forwardStack` 从路径字符串改为 `BrowserTabSnapshot`。
- 后退/前进直接恢复 columns、地址和活动列，不再调用 `makeTab()` 重扫磁盘。
- 40 ms 后异步调用 `refreshVisibleColumns()` 校正外部文件变化。
- 历史上限从 64 降为 24，避免快照长期占用过多内存。

## 5. 最终结果

### 5.1 总览

| 指标 | 改造前 | 改造后 | 变化 |
| --- | ---: | ---: | ---: |
| Launch p50 | 1,481 ms | 765 ms | -48.3% |
| Launch p95 | 1,650.2 ms | 1,068.1 ms | -35.3% |
| Launch max | 1,669 ms | 1,249 ms | -25.2% |
| Entry p50 | 1,358 ms | 656 ms | -51.7% |
| Entry p95 | 1,522.7 ms | 943.9 ms | -38.0% |
| Entry max | 1,541 ms | 1,127 ms | -26.9% |
| Peak RSS | 234,078,208 B | 170,622,976 B | -27.1% |

p95 仅作方向参考，因为改造前只有 3 个样本。

### 5.2 热重启

| 指标 | 改造前热重启 p50 | 改造后热重启 p50 | 变化 |
| --- | ---: | ---: | ---: |
| Launch | 1,472.5 ms | 762 ms | -48.3% |
| Entry | 1,357 ms | 655 ms | -51.7% |

### 5.3 关键事件时间线

改造后一次热重启的 trace：

| 事件 | 时间 |
| --- | ---: |
| `macos.model_start` | 0 ms |
| `macos.model_ready` | 6 ms |
| `macos.initial_listing_start` | 115 ms |
| `macos.content_view_appeared` | 345 ms |
| `macos.initial_listing_ready` | 588 ms |
| `macos.initial_tabs_ready` | 589 ms |
| `macos.first_content` | 701 ms |

解释：

- Model 自身不再同步做目录 I/O，`model_ready` 从 705 ms 降到毫秒级。
- 大目录变量成本被推到明确的 listing 阶段。
- 首屏 UI 壳可以先出现，最终内容 ready 仍以真实数据为准。

## 6. 失败实验与反模式

### 6.1 提前到 Model 初始化即启动 detached load

尝试在 Model 初始化时立即启动后台目录读取。结果窗口首现被拖到约 900 ms，整体真实内容反而退化，因此撤回。

教训：后台任务开始得越早不一定越好。需要避免与窗口 bootstrap、UniFFI 初始化和首帧构建争抢同一阶段资源。

### 6.2 用 loading 占位冒充 performance ready

早期 trace 把 loading tab 出现误标为 `first_content`，得到虚高的交互壳数字。最终改为：

- `first_interactive`：交互壳可用；
- `first_content`：真实目录数据可用。

验收必须使用 `first_content`。

### 6.3 只延迟 VCS 不足

VCS 查询确实进入热路径，但单独延后只带来约 90 ms 改善。真正的大头是 10k 数据的通用 JSON/字典往返和首次大列表布局，因此必须组合处理数据面与渲染面。

### 6.4 仅改 LazyVStack 的数据分页

分页后继续使用旧的 `LazyVStack`，首屏仍需约 1,127 ms。最终使用条件挂载的 `List` 才把真实内容拉回约 700 ms 级。

## 7. 正确性约束

性能优化必须保持以下语义：

- `first_content` 只能在真实目录数据 ready 后发出。
- 分页状态下显示的目录总数必须是真实总数，不是当前页数量。
- 后台补齐完整列表后，选择、排序、筛选和 VCS 状态必须继续有效。
- 过期初始加载或刷新不能覆盖用户已经开始的导航。
- 历史前进/后退先恢复内存状态，再异步校正外部变化。
- 目录 watcher、VCS 和 volume 信息可以延后，但不能永久丢失。

## 8. 残余问题与下一步

### 8.1 SwiftUI List 框架警告

macOS 27 上，SwiftUI `List` 在大量数据首次装载时仍会输出：

```text
WARNING: Application performed a reentrant operation in its NSTableView delegate.
```

当前没有观察到功能失败，但 Apple 标注该行为未来可能变成断言。后续若要彻底消除该风险，需要：

- 自建 AppKit `NSTableView` / `NSOutlineView` 虚拟化视图；或
- 将列表更新拆成更细的增量 row transaction，避免整表替换。

### 8.2 首次进程仍有明显波动

改造后首次进程约 1.1–1.25 s，热重启约 0.57–0.72 s。首次进程仍包含：

- macOS 进程启动；
- AppKit / SwiftUI 初始化；
- UniFFI 首次调用初始化；
- 字体和 SF Symbol 首次加载。

继续优化应优先使用 Instruments 分离首次调用固定成本，而不是继续压 p50 微优化。

### 8.3 继续追求数量级提升的前提

若要继续接近 10× 级改善，应改变数据面而不是只改视图：

1. 目录索引或持久化 metadata cache。
2. 接近视口时增量请求 page，而不是后台一次性补齐全部 10k DTO。
3. 自建原生表格视图，避免 `List` 重入告警和整表 diff。
4. 对超大目录引入分桶/搜索索引，避免每次导航线性枚举。

## 9. 复现

构建最终 App：

```bash
PATH=/Users/wyz/.rustup/toolchains/stable-aarch64-apple-darwin/bin:$PATH \
  bash apps/macos/build.sh
```

运行 10k 启动基准：

```bash
python3 scripts/performance/startup.py \
  --app apps/macos/build/Kite.app \
  --samples 10 \
  --entries 10000 \
  --output docs/performance/results/v0.6.99-macos-large-directory-startup/optimized-10x.json \
  --markdown docs/performance/results/v0.6.99-macos-large-directory-startup/optimized-10x.md \
  --timeout 60
```

运行类型化分页测试：

```bash
PATH=/Users/wyz/.rustup/toolchains/stable-aarch64-apple-darwin/bin:$PATH \
  cargo test --locked --test core_api_ffi
```

运行 macOS UI 回归：

```bash
bash apps/macos/Tests/run-kite-capability-client-smoke.sh
bash apps/macos/Tests/run-workbench-shell-smoke.sh
bash apps/macos/Tests/run-file-session-tabs-smoke.sh
bash apps/macos/Tests/run-extension-workspace-smoke.sh
bash apps/macos/Tests/run-editor-navigator-smoke.sh
bash apps/macos/Tests/run-open-with-smoke.sh
bash apps/macos/Tests/run-tool-registry-smoke.sh
```

## 10. 证据

- [实验说明与校验和](results/v0.6.99-macos-large-directory-startup/README.md)
- [改造前 3 次原始 JSON](results/v0.6.99-macos-large-directory-startup/baseline-3x.json)
- [改造后 10 次原始 JSON](results/v0.6.99-macos-large-directory-startup/optimized-10x.json)
- [改造后 Markdown 摘要](results/v0.6.99-macos-large-directory-startup/optimized-10x.md)
- [历史恢复 trace](results/v0.6.99-macos-large-directory-startup/history-restore-trace.jsonl)
- 核心提交：`a746014 perf(macos): accelerate startup and history navigation`
- PR：#364

## 11. 复盘结论

本轮最有效的改变不是“把某段代码写快一点”，而是重新划分关键路径：

1. 首屏只等待真实可用的第一页，不等待全部 10k 数据。
2. 高频文件列表绕过通用字符串协议。
3. 大列表交给虚拟化后端。
4. 完整刷新和元数据后置，后台结果可安全合并。
5. 历史导航恢复内存状态，而不是重新执行 I/O。

这套拆分把 10k 目录的真实内容 p50 降低了约一半，同时把峰值 RSS 降低约 27%。下一步若继续追求数量级提升，应从增量数据面和原生表格后端入手，而不是继续在现有首屏上做微优化。
