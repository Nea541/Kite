# macOS 运行阶段目录导航性能复盘（v0.6.99）

日期：2026-12-09  
范围：应用启动完成后的目录点击、分页加载、hover 预取与大型目录交互  
状态：已实现并完成 10 次 A/B 实机验证

## 1. 结论

本轮在“启动后点击大型目录 → 首个可用内容出现”的运行阶段指标上达到并超过 100× 目标。

| 指标 | 优化前 p50 | 优化后 p50 | 提升 |
| --- | ---: | ---: | ---: |
| 点击 → 目录首个可用内容 | 9,045 ms | 32.0 ms | 约 282.7× |
| `directory_navigation_start` → 首个可用页 | 3,496.5 ms | 1 ms | 约 3,496× |
| click → ready p95 | 9,220.6 ms | 49.8 ms | 约 185× |

10/10 优化样本命中目录预取缓存。优化版本没有再次出现先前的 NSTableView delegate 重入警告。

这里的 100× 有明确限定：

- 指标是用户点击到首个可用目录内容，不是“完整 10k 条目全部载入内存”。
- 首次页为 160 条，并携带真实总数；剩余页面在滚动时按需加载。
- 两侧都使用同一鼠标驱动、同一 fixture、同一预热与 hover 规则。
- 优化版热缓存点击路径约 30 ms；未命中预取时，实测仍约 75 ms，避免把缓存命中说成所有点击都低于 30 ms。

## 2. 实验条件

| 字段 | 内容 |
| --- | --- |
| 平台 | macOS 27.0.1，arm64 |
| CPU | Apple M1 Max |
| 内存 | 64 GB |
| App | Kite `0.6.99` release |
| Fixture | 根目录 10,000 个文件 + 1 个 `child` 目录 |
| 动作 | 鼠标移到 `child`，停留 220 ms，单击一次 |
| 启动准备 | 等待 `macos.first_content`，再稳定 350 ms |
| 样本 | 优化前 10 次，优化后 10 次 |
| 优化前 App SHA-256 | `5dba58367dabaeab240853746b4e1ba7c929ba287e79ff6715f9b94120c8ee8a` |
| 优化后 App SHA-256 | `d105a21da03cb412dc523422e33c3068744e1e93ae0642f71631608ab5602bfb` |

说明：优化前 App SHA-256 的完整值见结果目录 `README.md`。两侧均由同一个 `runtime_navigation.py` 驱动。

## 3. 指标定义

### 3.1 click → ready

从 CoreGraphics 左键点击时间戳，到 trace 中 `macos.directory_navigation_end` 的时间。

这是用户感知的主指标，包含：

- 点击事件派发；
- 选择状态更新；
- 目录请求；
- 列构建；
- SwiftUI 首个可用页面提交。

### 3.2 navigation start → ready

从 App 内 `macos.directory_navigation_start` 到 `macos.directory_navigation_end`。它排除了点击事件进入 App 之前的外部派发延迟，用于定位业务路径自身的耗时。

### 3.3 指标语义变化

优化前没有运行时分页：

- `directory_navigation_end` = 完整 10k 条目列已安装。
- 该步骤会触发整列重建和秒级主线程阻塞。

优化后：

- `directory_navigation_end` = 首个 160 条可用页已安装，并带有真实总数。
- 后续页通过滚动触发 `loadMoreEntries()`。
- 完整目录只在用户实际浏览到相应位置时逐步进入内存。

因此这里的 100× 是“首屏可用交互”提升，而不是“10k 数据全量传输”提升。这个口径更接近真实用户体验。

## 4. 根因分析

### 4.1 首轮分页仍慢

先把目录请求改成 `limit: 160 + includeVcs:false` 后，点击仍然需要：

- `click → navigation_start`：约 3.6 s；
- `navigation_start → ready`：约 0.1 s。

trace 显示：

```text
directory_navigation_start
directory_navigation_listing_ready  +3642 ms
directory_navigation_column_ready   +0 ms
directory_navigation_column_assigned +0 ms
directory_navigation_end            +0 ms
```

Core/FFI 独立微基准确认该目录只有 1 项，调用本身约 0 ms。剩余 3.6 s 来自 SwiftUI `List`/NSTableView 的选择更新重入。

### 4.2 延迟选择不够

把行选择提交推迟到下一个主循环后，`navigation_start` 更早出现，但总点击延迟仍在秒级。说明问题不是单个回调，而是 List 整表 selection 更新成本。

### 4.3 真正修复

采用三层组合：

1. **持续分页**：内存中不再自动灌满 10k 条。
2. **LazyVStack**：160 条分页后，移除 NSTableView delegate 重入路径。
3. **hover 预取**：悬停 70 ms 后提前读取目录首屏，点击时直接命中缓存。

## 5. 保留的运行时优化

### 5.1 分页 API 支持 offset

修改文件：`src/ffi.rs`、`apps/macos/Sources/KiteCapabilityClient.swift`

- `listDirectoryOptions` 新增 `offset`。
- 保持 `limit`、`totalEntries`、VCS 开关和排序参数。
- Core 只序列化请求页，不把完整目录 DTO 送入 Swift。
- Rust 测试覆盖第一页、第二页、真实总数和排序。

### 5.2 运行时分页内存模型

修改文件：`apps/macos/Sources/KiteModel.swift`、`apps/macos/Sources/KiteColumnBrowser.swift`

- 初始页最多 160 条。
- 后台状态刷新也只刷新首屏页，不再恢复为完整 10k 列。
- 滚动接近列表底部时加载下一页。
- `isLoadingMore` 控制重复请求。
- `appendListing()` 按路径去重后追加。
- 状态栏继续显示真实总数，而不是已加载页数。
- 目录搜索和筛选保持原有语义。

### 5.3 hover 预取缓存

修改文件：`apps/macos/Sources/KiteModel.swift`、`apps/macos/Sources/KiteColumnBrowser.swift`

- 目录行 hover 70 ms 后发起后台预取。
- 指针离开时取消尚未触发的预取。
- 最多缓存 24 个目录首屏，15 秒过期。
- 手动/显式刷新会清空预取缓存。
- 点击命中缓存时同步组装列并标记 `macos.directory_navigation_cache_hit`。

### 5.4 移除运行阶段 List 重入

修改文件：`apps/macos/Sources/KiteColumnBrowser.swift`

- 大型目录的内存中最多保留已加载页面。
- 恢复 `ScrollView + LazyVStack`。
- 分页后不再有 10k 全量 selection 重算。
- 行选择恢复同步提交，避免额外主循环延迟。
- 优化后的点击、滚动和分页测试均未出现 NSTableView 重入警告。

### 5.5 运行时 trace

新增或使用以下事件：

- `macos.directory_navigation_start`
- `macos.directory_navigation_listing_ready`
- `macos.directory_navigation_column_ready`
- `macos.directory_navigation_column_assigned`
- `macos.directory_navigation_cache_hit`
- `macos.directory_navigation_partial`
- `macos.directory_navigation_end`
- `macos.column_page_loaded`
- `macos.column_refresh_start/end`

## 6. 结果

### 6.1 10 次 A/B

| 指标 | 优化前 p50 | 优化后 p50 | 优化前 p95 | 优化后 p95 |
| --- | ---: | ---: | ---: | ---: |
| click → ready | 9,045.0 ms | 32.0 ms | 9,220.6 ms | 49.8 ms |
| navigation start → ready | 3,496.5 ms | 1.0 ms | 3,583.0 ms | 1.0 ms |

优化前 click → ready：

- min `8,953 ms`
- max `9,329 ms`
- mean `9,056.3 ms`

优化后 click → ready：

- min `20 ms`
- max `57 ms`
- mean `32.9 ms`

缓存命中：`10/10`。

### 6.2 分页验证

滚动验证 trace 中出现两次：

```text
macos.column_page_loaded
```

说明首个 160 条页面之后仍能继续加载，而不是永久截断。最终验证 trace 连续记录 5 次 `column_page_loaded`，状态栏继续显示 10,001 个真实条目。

## 7. 失败实验

### 7.1 只做分页，保留 List

结果：`navigation_start → end` 仍约 372 ms，点击总延迟仍受 NSTableView selection 重入影响。仅缩小页面不能解决整表 selection 更新。

### 7.2 延迟 row selection

结果：只把阻塞从业务请求前移到选择回调前后，没有解决整表重算。

### 7.3 80 ms 人工鼠标按压

首轮基准驱动在 mouse down 与 mouse up 间固定等待 80 ms。该时间混入 click → ready，造成人为偏高。最终驱动改为 10 ms，并重新跑 baseline 与优化版。

## 8. 正确性约束

- 页面追加必须按路径去重。
- `totalEntries` 必须始终为真实目录总数。
- 刷新不能让已加载页面产生旧数据回填。
- hover 预取不能阻塞主线程。
- 预取缓存必须有上限和过期时间。
- 手动刷新必须失效预测缓存。
- 滚动到底部才触发下一页，不能重新自动灌满 10k。
- 分页不能改变搜索、筛选、排序和选择语义。

## 9. 边界与后续

- 当前实测仅覆盖 macOS arm64。
- hover 预取依赖可访问性和真实 UI 驱动；冷点击路径仍约 75 ms。
- 1 ms 是 App 内导航 start → ready，不包含外部鼠标事件派发。
- 10k 完整数据不会在首屏驻留；如果用户快速滚动到目录末尾，需要连续加载多个页面。
- 后续可优化：
  1. 键盘导航和搜索定位的预取策略；
  2. 相邻目录预测而不是只依赖 hover；
  3. 页面大小自适应（200/400/800）；
  4. 50k/100k 目录压力测试；
  5. 分页缓存命中率与内存上限的长期观测。

## 10. 复现

准备 fixture：根目录含 10,000 个文件和 `child` 目录。

运行优化版：

```bash
python3 scripts/performance/runtime_navigation.py \
  --app apps/macos/build/Kite.app \
  --fixture /tmp/kite-history-perf.M18HdI \
  --samples 10 \
  --hover-ms 220 \
  --output docs/performance/results/v0.6.99-macos-runtime-navigation/optimized-10x.json
```

运行 baseline 时替换为保存的 baseline App。

脚本会：

1. 启动 release App；
2. 等待 `macos.first_content`；
3. 校验目标行 accessibility label；
4. 移动鼠标并 hover；
5. 发送真实点击；
6. 等待 `macos.directory_navigation_end`；
7. 输出 click → ready 与 navigation start → ready 原始样本。

终端宿主需要 macOS Accessibility 权限。

## 11. 验证

- `cargo test --locked --test core_api_ffi`：4/4 通过。
- `KiteCapabilityClientSmoke`：通过。
- `KiteFileSessionTabsSmoke`：通过。
- `WorkbenchShellSmoke`：通过。
- `KiteExtensionWorkspaceSmoke`：通过。
- 完整 release App 构建：通过。
- 分页滚动验证：连续两次 `column_page_loaded`。
- 优化路径无 NSTableView 重入警告。

## 12. 启动回归审计

运行阶段优化后，最终 App 单独执行启动基准：

| 指标 | 上一版启动报告 p50 | 最终 App p50 | 变化 |
| --- | ---: | ---: | ---: |
| Launch → first content | 765 ms | 800 ms | +4.6% |
| Process entry → first content | 656 ms | 672.5 ms | +2.5% |
| Peak RSS | 170.6 MB | 172.2 MB | +0.9% |

最终启动 p95：

- Launch：`1106.1 ms`
- Process entry：`708.4 ms`

因此 runtime 优化没有把启动退回到改造前，但存在约 2–5% 的 p50 回归。原因是默认首屏改用更适合用户交互的自适应列表后端，并保留分页状态。该代价以当前 runtime 100× 收益衡量是可接受的，后续仍可继续压缩。

## 12. 证据

- [实验说明与校验和](results/v0.6.99-macos-runtime-navigation/README.md)
- [优化前 10 次原始 JSON](results/v0.6.99-macos-runtime-navigation/baseline-10x.json)
- [优化后 10 次原始 JSON](results/v0.6.99-macos-runtime-navigation/optimized-10x.json)
- [分页滚动 trace](results/v0.6.99-macos-runtime-navigation/pagination-trace.jsonl)
- [启动回归审计 JSON](results/v0.6.99-macos-runtime-navigation/startup-regression-check-10x.json)
- [启动回归审计 Markdown](results/v0.6.99-macos-runtime-navigation/startup-regression-check-10x.md)
- [Runtime UI 驱动](../../scripts/performance/runtime_navigation.py)
- PR：#364

## 13. 复盘结论

本次 100× 不是靠把某个函数微调快 100 倍，而是改变了运行时数据模型：

1. 不再把完整 10k 目录同步塞进交互列。
2. 首批 160 条即可交互，后续页滚动加载。
3. 用用户 natural hover 行为预取下一步。
4. 移除导致整表 selection 重算的 NSTableView 路径。
5. 用 trace 把点击、请求、列构建和页面 ready 分开验证。

最终，在同一真实点击路径下，用户看到大型目录首个可用内容的时间从约 9 秒降到约 32 ms，达到 100× 目标。
