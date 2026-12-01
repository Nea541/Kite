# Mindmap XMind core

- 状态：Core P0/Slice 0–1 已验证；macOS/Windows 原生交互验收仍待完成
- Feature issue：https://github.com/wyz541/Kite/issues/186
- 设计讨论：https://github.com/wyz541/Kite/discussions/185

## 目标

为 Kite 的 Mindmap 编辑器建立一个安全、可验证的现代 `.xmind` 文档核心。

当前切片只处理 ZIP 容器和 `content.json`。它不解析完整节点树，也不实现 SwiftUI/GPUI 界面；目标是在任何 UI 大规模开发前，先证明未知 XMind 内容能被保留。

## 不可破坏的不变量

1. 未修改的 `.xmind` 保存后与源文件字节相同。
2. 只修改 `content.json` 时，其他 ZIP 条目通过 `raw_copy_file` 原样复制。
3. `content.json` 中未知的 JSON 字段必须随已知字段一起保留。
4. 外部应用修改文件后，Kite 拒绝覆盖。
5. 保存先写完整临时包，再原子替换目标文件。
6. XMind 8 的 `content.xml` 由独立 `LegacyXmindPackage` 只读解析；迁移生成现代包，不伪装成原地 Legacy 保存。

## 核心模型

`XmindPackage` 同时保留两层视图：

```text
source_bytes
  ├── entries: ZIP 条目清单
  └── source_content: serde_json::Value
        └── content: 可编辑 Value

MindmapDocument
  ├── sheets: typed identity/title/tree
  └── opaque_fields: theme/style/notes/future fields
```

保存时只重建 dirty entries：

```text
source ZIP
  ├── content.json → 序列化后的 Value
  ├── 其他已知条目 → 后续版本可按名称替换
  └── 未知条目 → raw_copy_file
        ↓
完整性校验
        ↓
AtomicFile 原子写入
```

这不是 XMind 字段级迁移器；它是后续迁移器和编辑器共同依赖的容器边界。

## 当前 API

- `XmindPackage::open`
- `XmindPackage::from_bytes`
- `XmindPackage::summary`
- `XmindPackage::content`
- `XmindPackage::edit_content_json`
- `XmindPackage::save`
- `XmindPackage::save_as`
- `XmindPackage::document_graph_style`
- `XmindPackage::apply_document_graph_style`
- `XmindPackage::topic_markers`
- `XmindPackage::topic_header_markers`
- `XmindPackage::apply_topic_markers`
- `XmindPackage::remove_topic_marker`
- `XmindPackage::topic_todo`
- `XmindPackage::apply_topic_todo`
- `XmindPackage::entry_bytes` / `entry_bytes_with_limits`
- `MindmapDocument` / `MindmapSheet` / `MindmapTopic`
- `MindmapSession` / `MindmapCommand`（Core 撤销、重做、恢复日志）
- `MindmapSheetEditDto` / `edit_mindmap_document_sheet`（sheet-aware 结构、reparent 与高级对象编辑）
- `NoteEdit` / `ImageEdit` / `AttachmentEdit` / `RelationshipEdit` / `BoundaryEdit` / `SummaryEdit`
- `MindmapScene` / `SceneLayoutOptions`（布局、命中测试、JSON 场景协议）
- `LegacyXmindPackage` / `LegacyMigration` / `LegacyMigrationWarning`（XMind 8 只读、迁移和结构化警告）
- FFI：`open_mindmap_core_document` / `search_mindmap_topics` / `build_mindmap_scene`
- FFI：`write_mindmap_recovery_journal` / `read_mindmap_recovery_journal`

图结构、连线、主题 marker 和 TODO 的字段映射、兼容性状态与 UI 消费约束见 [XMind 图结构与连线格式兼容性审计](mindmap-xmind-format-audit.md) 和 [XMind 主题标记与 TODO 语义](mindmap-markers-todo.md)。高级对象字段级编辑契约与 fixture 证据见 [Mindmap 高级对象编辑](mindmap-advanced-objects.md)。XMind 8 的已迁移能力与缺口见 [XMind 8 读取与迁移审计](mindmap-xmind8-migration-audit.md)。

## 限制

- 现代包以 `content.json` 为权威；整个包暂存于内存，上限为 512 MiB。
- `content.json` 上限为 64 MiB。
- 外部修改检测采用“读取哈希 → 原子写入”，不是跨进程文件锁。
- 恢复日志、保存目标和 Legacy 迁移目标必须通过 canonical/symlink/hardlink 路径身份检查，不能指向源文件。
- Raw ZIP 读取有每条目和聚合解压大小预算，预算按实际读取字节记账；超限返回 typed error。
- 现代 XMind 的高级对象编辑覆盖 notes、hyperlink、image、attachment、relationship、boundary 和 summary 的 JSON 引用/字段层增删改；图片和附件二进制资源写入不在当前命令范围内，资源条目仍按 raw ZIP 无损保留。
- XMind 8 已支持基础树、sheet、标题、结构 class 和纯文本备注迁移；sheet/topic 缺失或重复 ID 会失败关闭，迁移结果必须再次通过 `MindmapDocument` 校验。主题样式、marker、关系线、边界、概要、附件和图片仍未完整映射，并对每个丢弃 ZIP 条目/检测到的 Legacy feature 返回结构化 warning。
- Core 场景是平台无关布局/命中测试协议；布局按子树实际 extent 隔离 nested internal siblings，macOS 首帧、AppKit IME、Windows GPUI 和真机视觉仍由对应 UI 工作流验收。
- 恢复日志读写共享 `MAX_RECOVERY_JOURNAL_BYTES` 预算；写入使用 compact JSON 并在 atomic write 前预检长度，读写超限均返回 typed error。

## UI 与能力测试基准

`tests/fixtures/mindmap/kite-rust-gpui-capability.xmind` 是固定 UI/能力测试对象，机器可读基线位于同目录的 `kite-rust-gpui-capability.manifest.json`：

- 1 个 sheet
- 3,019 个 topic
- 654 个带样式节点
- 140 个 shape-class 属性
- 3 个 ZIP 条目

测试要求：

- 打开该文件后 sheet、topic、样式和形状数量不变。
- 不编辑直接保存时字节完全一致。
- 修改根主题后，其他能力和 `metadata.json` / `manifest.json` 条目不变。
- 后续 macOS 画布用同一文件验证首屏、缩放、命中测试和视觉表现。

## 快捷键

跨平台键位和实现状态见 [Mindmap 快捷键映射](mindmap-shortcuts.md)。

## Core 验证状态（2026-11-30）

| 闸门 | 状态 | 证据 |
| --- | --- | --- |
| 真实现代 `.xmind`、多 sheet、主题/样式和未来字段 | 已通过 | `xmind-zen-multisheet.xmind`（2 sheets / 27 topics / 11 entries） |
| 未知 ZIP/JSON/theme 数据 raw + typed 保留 | 已通过 | `MindmapDocument.opaque_fields` + `entry_bytes` + real fixture edit-isolation test |
| 未编辑保存字节一致 | 已通过 | `real_multisheet_fixture_is_byte_identical_and_edit_isolation_holds` |
| 修改单节点不影响其他未知属性 | 已通过 | real fixture 和 3,019-topic fixture tests |
| 原子保存、外部修改检测、恢复日志 | Core 路径已通过；UI 接线待完成 | `MindmapSession`, `RecoveryJournal`, path-identity guard, transaction rollback and cleanup-warning tests |
| 搜索结果、布局、命中测试和平台无关 scene JSON | Core 已通过；原生首帧待验收 | `MindmapScene`, typed FFI `build_mindmap_scene`, subtree-extent spacing tests |
| 500–5,000 节点 Core 性能基线 | 已记录 | [Core 性能基线](mindmap-core-performance.md) |
| Sheet 2+ 结构编辑、稳定 ID reparent、高级对象字段编辑 | Core 已通过 | `tests/mindmap_advanced_objects.rs` |
| SwiftUI/AppKit 500 节点首帧、平移缩放、命中测试 | 未完成 | 归 macOS UI 验收 |
| NSTextView/AppKit 中文 IME、选区和提交/取消 | 未完成 | 归 macOS UI 验收 |

## 下一步

1. 让 macOS/Windows UI 消费 `MindmapDocument`、`MindmapScene` 和 recovery FFI，不在平台层复制树/布局规则。
2. 完成 XMind 8 主题、marker、关系和附件的字段级迁移。
3. 完成原生首帧、交互、IME 和真机截图验收。


## macOS 编辑器窗口

第一版 macOS 编辑器位于 `apps/macos/Sources/KiteMindmapWindow.swift`。

入口：

- 主窗口工具栏 `打开 Mindmap` 按钮。
- `文件 > 打开 Mindmap…`，快捷键 `Command+Shift+M`。
- `.xmind` 文件右键菜单 `使用 Mindmap 编辑`。
- 双击 `.xmind` 文件直接在 Kite Mindmap 中打开。
- 菜单 `Mindmap > 打开 XMind…`。
- 菜单 `Mindmap > 打开示例`。
- Finder 或其他应用通过 `.xmind` 打开 Kite。
- 开发启动参数 `--mindmap <path>`。
- 开发启动参数 `--mindmap-sample`。

窗口行为：

- 独立 NSWindow，不阻塞 Kite 主窗口。
- 同一路径只保留一个编辑器窗口。
- 左侧 OUTLINE 提供可见结构树和主题搜索，可直接定位深层主题。
- 画布显示层级连线、节点颜色、主题形状和折叠状态。
- 单击选择；双击节点进入画布内联标题编辑；点击节点右侧 +/- 展开或折叠。
- 拖拽平移，触控板捏合缩放。
- `Tab` 添加子主题，`Enter` 添加同级，`Space`/`F2` 编辑标题，方向键导航，`Delete` 删除。
- `Command+Z` / `Command+Shift+Z` 撤销和重做。历史快照仍通过 Rust Core 原子保存。
- 节点标题编辑、添加子主题、添加同级和删除都通过 Rust Core 执行并原子保存。
- 底部状态栏显示 Rust Core 状态、源文件哈希、快捷键、可见节点数和缩放比例。

Debug 构建使用独立的 `com.wyz541.kite.mindmapdev` bundle identifier 和 `KiteMindmapDev` 可执行文件，便于与已安装的正式 Kite 同时运行。

示例文件由 `apps/macos/build.sh` 复制到应用资源。首次打开示例时，会复制到 `~/Library/Application Support/Kite/Mindmaps/`，避免修改仓库内的验收基线文件。
