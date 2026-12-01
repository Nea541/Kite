# Mindmap 高级对象编辑与稳定 Reparent

- 状态：Core 契约已实现；macOS/Windows 原生编辑 UI 接线仍待完成
- Feature issue：https://github.com/wyz541/Kite/issues/186
- Reviewed Core baseline：`3316152d8177459ee370375bed18fa2b8432280a`

## 目标

在不复制 XMind 原始 JSON 到平台层、不丢失未知字段的前提下，为原生编辑器和后续 Windows GPUI 提供可测试的 sheet-aware 结构及高级对象编辑契约。

所有命令都通过 `MindmapSession` 在 `content.json` 的克隆上执行。命令成功后先验证完整文档、跨 sheet 稳定 ID、sheet 存在性和对象身份，再提交 undo 历史与恢复日志。FFI 单命令 API 在成功有变化时调用 `XmindPackage::save()`；无变化时不写盘，因此原始 `.xmind` 字节保持完全一致。

## FFI 契约

保留原 `edit_mindmap_document(path, expected_source_sha256, edit: MindmapEditDto)`。新增：

```text
edit_mindmap_document_sheet(
  path,
  expected_source_sha256,
  sheet_index,
  edit: MindmapSheetEditDto
) -> MindmapDocumentDto
```

`MindmapSheetEditDto` 覆盖：

- `Rename`
- `AddChild`
- `AddSibling`
- `InsertSiblingBefore`
- `NewParent`
- `MoveUp` / `MoveDown`
- `Paste`
- `Delete`
- `Reparent { topic_id, new_parent_id, index }`
- `Note`
- `Hyperlink`
- `Image`
- `Attachment`
- `Relationship`
- `Boundary`
- `Summary`

字段级更新统一使用 `MindmapObjectFieldPatchDto`：

```text
path: [string]       // JSON object path relative to the addressed object
value: Set(json) | Delete
```

稳定身份字段 `id` 不允许通过 field patch 修改。未知字段、未知对象兄弟项和其他 ZIP 条目不会被重新序列化成平台 DTO。

## Reparent 语义

- 使用稳定 topic ID，不使用标题或树索引定位源主题。
- 源主题从当前 attached 或 detached branch 中移除，再插入目标父主题的 `children.attached`。
- `index` 表示移除源主题后的目标 attached 数组索引。
- 拒绝根主题、自身、未知 source/target、目标位于源主题子树中的 cycle，以及越界 index。
- 命令完成后重新验证全局 topic ID；失败时不提交内容、undo 或恢复日志。

## XMind 字段形状

固定证据位于 `tests/fixtures/mindmap/xmind-advanced-objects.xmind`（XMind 2026，SHA-256 `8afa1be5c593e961843aaa5f4934adcb8ff5ccfa5b064bd4cfa133c4438d7b9a`）。

| 对象 | XMind JSON 位置 | 编辑规则 |
| --- | --- | --- |
| Note | `topic.notes.plain.content`、`topic.notes.realHTML.content` | 保留 `notes`、`plain`、`realHTML` 的未知兄弟字段；支持 field add/update/delete 和整体删除 |
| Hyperlink | `topic.href` | 设置或删除字符串 URL |
| Image | `topic.image` | 保留 `image` 的未知字段；要求 `image.src` 非空；支持整体删除 |
| Attachment | parent 的 attached child topic，包含 `topic.href` 与 `title` | 新增/更新/删除附件主题；保留兄弟主题和未知字段 |
| Relationship | sheet 级 `relationships[]`，含 `id`、`end1Id`、`end2Id` | endpoint 必须在同一 sheet 存在；保留其他 relationship 与未知字段 |
| Boundary | owner topic 的 `boundaries[]`，含 `id`、`range` | `range` 规范化为 `(start,end)`；支持 field add/update/delete |
| Summary | owner topic 的 `summaries[]`（`id`、`range`、`topicId`）与 owner `children.summary[]` 中的 summary topic | 成对创建/更新/删除；summary topic ID 必须全局唯一 |

XMind 2026 fixture 同时验证：

- `notes.plain` 与 `notes.realHTML` 可以共存，富文本内容保存在 `realHTML.content`。
- 图片为 topic 级 `image.src = xap:resources/...` 引用。
- 关系为 sheet 级 `relationships` 数组。
- Summary 元数据与 `children.summary` 主题通过 `topicId` 关联。

## 原子性与兼容性

- 外部修改：命令开始和实际保存前均比较 expected/source SHA-256。
- 写盘：`XmindPackage` 只替换 `content.json` 并保持其他 ZIP entry raw-copy。
- 取消/失败：命令在 cloned JSON 上执行；错误不会留下半写 `.xmind`、半提交 undo 或恢复日志。
- 无操作：`execute_with_change` 返回 false，FFI 跳过保存，文件字节不变。
- Detached tree：未选中的 detached 分支原样保留；reparent 可把 detached 主题移入 attached 目标。
- 跨 sheet：“ID 必须全局唯一”的 topic 校验覆盖 attached、detached、summary 和 callout 分支。

## 测试

`tests/mindmap_advanced_objects.rs` 覆盖：

- 真实 XMind 2026 高级对象形状。
- sheet 2+ rename/add child 与 sheet 隔离。
- detached subtree reparent、undo/redo、self/cycle/unknown/out-of-range。
- 跨 sheet duplicate topic ID 与失败回滚。
- note/hyperlink/image/attachment/relationship/boundary/summary 的 add/update/delete。
- unknown sibling/object field 保留。
- 高级对象编辑保存、重开和未知 ZIP entry 保留。
- typed FFI sheet 2 编辑、无操作字节一致和外部修改拒绝。

## 剩余边界

- 本切片编辑 image/attachment 的 JSON 引用；新增或删除 `resources/*` 二进制条目、为本地文件计算 XMind resource hash 仍属于后续资源管理契约。
- Callout、label 和 per-run rich text 的结构化编辑未扩展；原始未知字段继续无损保留。
- macOS/Windows 高级对象编辑器 UI、XMind 27.01 视觉回读和真机截图仍由对应 UI 验收闸门负责。
