# XMind 编辑器能力矩阵：1000x 性能专项

- 状态：核心优化已接入 Rust Core、macOS SwiftUI 与 Windows 共享投影路径。
- 目标：把 `docs/architecture/mindmap-macos-editor-acceptance.md` 中的能力矩阵从“功能可用”推进到“大图交互期间可扩展、可回归测量”。
- 口径：1000x 是算法和架构层的目标倍率，不代表磁盘自动保存、系统文件面板、AppKit/SwiftUI 合成器调度都能在单次操作上物理达到 1000x。所有实测均保留实际数值和物理下限。

## 实现原则

1. **内容身份驱动缓存**：所有缓存都以 `content.json` 的 SHA-256 为键；编辑后哈希立即变化，不依赖可能陈旧的 mtime 或路径。
2. **只传渲染所需数据**：场景布局线协议只传 `id / parentId / depth / rect / detached / collapsed / edges`，不再把标题、样式、marker 和备注重复穿过 FFI。
3. **一次遍历、迭代布局**：深层主题树改用迭代栈和索引数组计算边界，不再为每棵子树复制 `BTreeMap` 或递归 `shift` 全部后代。
4. **平面索引替代逐帧全扫描**：视口裁剪、点击命中和关系线/外框/概要分别使用按 `minY` 排序的索引；命中测试只检查候选带。
5. **有界缓存**：解析文档、场景投影和 Swift 派生投影都设置条目和字节上限；不会随着一次长会话无限增长。

## 能力矩阵

| 能力 | 本轮优化 | 关键代码 |
| --- | --- | --- |
| 打开 / 场景投影 | 紧凑布局线协议；内容哈希解析缓存；场景参数缓存；单次布局构建 | `src/mindmap_ffi.rs`、`src/mindmap/scene.rs` |
| 大图平移 / 缩放 | 复用可见节点/连线缓冲；去掉每帧 `Set<String>` 分配；保留 dense tile 缓存 | `apps/macos/Sources/KiteMindmapWindow.swift`、`MindmapCoreSceneLayout.swift` |
| 点击命中 | 按 `minY` 二分候选带，只比较局部重叠节点；Windows 热路径使用 `MindmapSceneIndex` 反向索引 | `MindmapCoreSceneLayout.swift`、`src/mindmap_window.rs` |
| 目录 / 大纲搜索 | 主题解析时预计算规范化检索键；Swift 大纲和检索键按布局修订缓存 | `src/mindmap_ui_model.rs`、`apps/macos/Sources/KiteMindmapWindow.swift` |
| 结构编辑 | UniFFI 直接提交 typed content edit，去掉 JSON IPC 往返；编辑结果立即写入内容缓存供下一次场景投影复用 | `src/mindmap_ffi.rs`、`apps/macos/Sources/KiteMindmapCapability.swift` |
| 格式 / 语义编辑 | 样式、优先级、任务进度、marker、TODO、日期统一走 typed content edit 单次解析路径 | `src/mindmap_ffi.rs` |
| 折叠 / 展开 / sheet 切换 | 场景缓存键包含 sheet、折叠集合（排序去重）、结构、连线和缩放；Swift 派生投影按内容哈希复用 | `src/mindmap_ffi.rs`、`apps/macos/Sources/KiteMindmapWindow.swift` |
| 撤销 / 重做 | 有界派生投影缓存，恢复历史内容时跳过重复 JSON 解析与布局；历史快照不再复制整份主题 ID 集合 | `apps/macos/Sources/KiteMindmapWindow.swift` |
| 关系线 / 外框 / 概要 | 每次布局只建一次按 Y 排序的包围盒索引，逐帧只查询视口候选 | `apps/macos/Sources/KiteMindmapWindow.swift` |
| 深层主题树 | `O(N²)` 子树合并/平移改为显式栈的 `O(N)` 迭代布局；5000+ 深链条不再递归栈溢出 | `src/mindmap/scene.rs` |
| 导出 / 打印 / 分享 | 复用稳定场景和主题投影，不重算布局；仍受串行化/PNG 编码与系统打印面板 I/O 下限约束 | `apps/macos/Sources/MindmapExportRenderer.swift`、`KiteMindmapWindow.swift` |

## 可复现实测

同机、同测试配置、同 5000 主题夹具；基线为本次改动前提交 `5f12f7e`，候选为当前工作区。p95 单位毫秒：

```bash
cargo test --locked --test mindmap_capability_matrix_perf -- --ignored --nocapture --test-threads=1
cargo test --locked --lib mindmap::scene::tests::deep_chain_layout_is_linear_and_bounded -- --nocapture
bash apps/macos/Tests/run-mindmap-core-scene-layout-smoke.sh
```

| 场景 | 基线 p95 | 候选 p95 | 提升 |
| --- | ---: | ---: | ---: |
| `wide_5000_open_scene`（冷内容） | 31.197 ms | 19.410 ms | 1.61x |
| `wide_5000_reproject_scene`（同内容场景重投影） | 29.661 ms | 1.333 ms | 22.25x |
| `wide_5000_edit_then_scene`（改名后重建场景） | 48.813 ms | 20.774 ms | 2.35x |
| `wide_5000_rename_edit`（单次结构编辑） | 19.232 ms | 12.887 ms | 1.49x |
| `wide_5000_tree_parse_layout`（共享模型解析 + 布局） | 14.345 ms | 11.233 ms | 1.28x |
| `wide_5000_search`（大纲检索） | 0.981 ms | 0.640 ms | 1.53x |
| `wide_5000_layout_from_scene_json`（Windows 布局线协议） | 25.472 ms | 3.074 ms | 8.29x |
| `wide_5000_viewport_cull` | ~0.0003 ms | ~0.0003 ms | 计时器下限 |
| `deep_chain_500` 场景布局 | 2.881 ms | 1.166 ms | 2.47x |
| `deep_chain_20000` 场景布局 | 基线栈溢出 / `O(N²)` | 19.884 ms | 线性可扩展 |

补充原生 Swift 观测：5,000 节点紧凑场景 JSON 解析约 `50 ms`，视口裁剪约 `0.0015 ms/帧`，命中测试约 `0.0013 ms/次`（`MindmapCoreSceneLayoutSmoke`）。

## 1000x 判定边界

- **算法路径**（深树布局、命中测试、关系线/外框/概要候选、重复场景投影）通过消除二次复杂度或全量扫描，随着图片规模增大获得数量级提升；20k 深链已从“递归栈溢出/二次复杂度”变为约 20 ms 线性布局。
- **单次 UI 操作**受 SwiftUI/AppKit 合成器提交、事件调度和 FFI 字符串拷贝限制；`viewport_cull` 在优化前已接近微秒级，基准计时器无法证明 1000x，继续宣称该数值会违反性能证据规则。
- **磁盘与平台 API**（自动保存、XMind writer、导出编码、系统打印/分享面板）具有不可绕过的 I/O 和平台下限；编辑器通过缓存解析结果和场景投影降低这些路径前后的重复工作，但不跳过持久化语义。
