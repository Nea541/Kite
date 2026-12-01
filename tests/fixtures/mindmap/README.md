# Mindmap test fixtures

## `kite-rust-gpui-capability.xmind`

这是 Mindmap 编辑器的 UI 表现与能力验收基准文件，不是通用解析样本。

- 来源：Kite 自身的 Rust/GPUI 工程能力地图
- SHA-256：`46030710c6396bd99a322c67c1f048d1820dde2abdf751bfc9c4678ed1a93a8e`
- Sheet：1
- Topic：3,019
- 带样式节点：654
- 自定义 shape-class：140
- ZIP entries：3（`content.json`、`metadata.json`、`manifest.json`）
- 机器可读基线：`kite-rust-gpui-capability.manifest.json`

用途：

- 验证大型 XMind 文档的安全打开和无损保存。
- 验证节点树、样式字段和自定义形状在 round-trip 后不漂移。
- 后续 macOS SwiftUI/AppKit 画布把它作为首屏、缩放、命中测试和视觉验收输入。

除非明确更新视觉基线，不要替换此文件。

## Real XMind compatibility fixtures

`xmind-zen-multisheet.xmind`, `xmind-advanced-objects.xmind`, and
`xmind-8-legacy.xmind` are public MIT-licensed fixtures from
`tobyqin/xmindparser`. Exact source URLs and SHA-256 hashes are in
`xmind-compatibility.manifest.json`. The upstream MIT copyright and permission
notice is reproduced in `LICENSE-xmindparser.txt`.

- Modern multisheet fixture: 2 sheets, rich text/theme/style/settings fields,
  27 topics and 11 ZIP entries including resources and a thumbnail.
- XMind 2026 advanced-object fixture: 1 sheet, 42 topics and 10 ZIP entries.
  It pins `notes.plain`, `notes.realHTML`, `topic.image`, attachment `href`,
  sheet-level `relationships`, and `summaries` plus `children.summary`.
- Legacy fixture: XMind 8 `content.xml`, 2 sheets, 41 topics, notes, markers,
  relationships and revisions.

Use these fixtures only for format compatibility and migration tests. Do not
replace them without updating the manifest and the expected assertions.

## `import/`

`import/` 是 Markdown、DOCX、TXT、HTML、OPML 转换的固定跨平台语料。每个格式包含 normal、edge、malformed 三类文件，`import/manifest.json` 记录大小、SHA-256 和语料总哈希。

说明与验收边界见 `docs/architecture/mindmap-import-corpus.md`。除非同步更新哈希和结构/警告断言，不要修改这些文件。

## `ui-tree-parity/`

macOS 与 Windows 两个原生 UI 解析器共用同一份 canonical tree schema、golden JSON 和 SHA-256。fixture 覆盖结构/连线、markers、空标题、现代 XMind 27.1 task 字段、legacy task marker fallback 及两者冲突归一化。契约见该目录的 `README.md`。
