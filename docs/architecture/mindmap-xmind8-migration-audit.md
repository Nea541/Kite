# XMind 8 读取与迁移审计

- 日期：2026-11-30
- 相关 issue：https://github.com/wyz541/Kite/issues/186
- Fixture：`tests/fixtures/mindmap/xmind-8-legacy.xmind`
- SHA-256：`62d335c19a5b363f827fbaccbb1b7804484673ef64907c7fcb45a00bce09b856`
- 来源：`https://github.com/tobyqin/xmindparser/blob/master/tests/xmind_pro.xmind`（MIT；通知见 `tests/fixtures/mindmap/LICENSE-xmindparser.txt`）

## 已验证

- 识别不含 `content.json`、只含 `content.xml` 的 XMind 8 ZIP。
- 解析 2 个 sheet、41 个 topic、标题、`structure-class` 和纯文本 notes。
- 保留原始 Legacy 文件不变，不提供 Legacy 原地保存。
- 迁移生成现代 ZIP：`content.json`、`metadata.json`、`manifest.json`。
- 迁移结果由 `XmindPackage` 重新打开，并由 `MindmapDocument` 解析为相同 sheet/topic 数量。
- Legacy sheet/topic 缺失或重复 ID 在解析阶段失败关闭；迁移内容写包前再次通过 `MindmapDocument` 校验。
- ZIP raw entry 聚合预算按实际读取字节计算，不信任 central directory 的 declared size。
- 迁移元数据记录来源 SHA-256 和 `legacyThemeMapping: partial`。
- 未映射高级语义会以 `LegacyMigrationWarning { code, message, count, entries }` 返回，不静默宣称完整迁移。
- 迁移目标通过 canonical/symlink/hardlink 路径身份检查，不能覆盖 Legacy 源文件。
- 真实 fixture 的每个未进入迁移包的 ZIP 条目都有 `DROPPED_ENTRY` warning，包括 comments、attachments、revisions、thumbnail 和 META-INF。
- 检测并报告 labels、HTML/rich-text notes、XHTML/local-name note images、detached groups、markers、relationships、boundaries、summaries 和 extensions。

## 当前映射

| Legacy | 现代输出 | 状态 |
| --- | --- | --- |
| `sheet@id/title` | sheet `id/title` | 完成 |
| `topic@id/title` | topic `id/title` | 完成 |
| 根 topic `structure-class` | `structureClass` | 完成 |
| `notes/plain` | notes plain content | 基础完成 |
| attached children | `children.attached` | 完成 |
| sheet `theme` id | `legacyThemeId` | 仅保留标识 |
| `styles.xml` | 无 | 未映射 |
| markers | 无 | 未映射 |
| relationships | 无 | 未映射 |
| boundaries / summaries | 无 | 未映射 |
| images / attachments | 不进入现代资源条目 | 未映射 |
| revisions / comments / thumbnails | 不进入迁移包 | 未映射 |

## 未关闭风险

1. `styles.xml` 与 `content.xml` 的 style id 继承尚未映射到现代 theme/style 结构。
2. marker、relationship、boundary、summary 等高级对象尚未生成现代等价字段。
3. Legacy 附件需要重命名到现代 `resources/` 内容哈希布局并重写引用。
4. 迁移输出当前只保证基础树可打开，不能宣称 XMind 8 能力一比一迁移完成。
