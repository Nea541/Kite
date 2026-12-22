# Kite Markdown Editor — Obsidian Parity Acceptance Matrix

- Benchmark: Obsidian Live Preview / Markdown editor
- Target: Kite Documents GPUI live Markdown editor（SwiftUI 回归项单列）
- Fixture: `tests/fixtures/markdown/obsidian-parity.md`
- Core implementation: `src/markdown_live.rs`
- Integration: `src/preview_window.rs`
- Last regression: 2026-12-22

## Current snapshot

- Matrix size: **70 cases**
- Core/editor result: **52 PASS, 1 PARTIAL, 13 FAIL, 4 UNVERIFIED**
- P0 and P1 are fully PASS; Mermaid rendering is now PASS as well. The remaining PARTIAL/UNVERIFIED rows are P3 platform/persistence checks, and the 13 FAIL rows are explicit P2 Obsidian-only extensions.
- The 14 FAIL rows are concentrated in P2 Obsidian-only extensions; they are explicit benchmark gaps, not silent passes.

## Status

- **PASS**：自动化测试与实机交互都支持该结论。
- **PARTIAL**：主路径可用，但与 Obsidian 行为存在明确差异。
- **FAIL**：当前实现不满足验收条件。
- **UNVERIFIED**：本轮没有足够证据，不能签收。

## P0 — Core CommonMark / GFM

| ID | Capability | Obsidian benchmark | Kite acceptance condition | Automation | Result | Evidence / notes |
| --- | --- | --- | --- | --- | --- | --- |
| MD-P0-001 | ATX headings H1–H6 | 聚焦显示语法，失焦按级别渲染 | 1–6 级标题字号、行高、前缀识别稳定 | `live_atx_headings_keep_their_level_and_prefix` + UI | PASS | 综合文档实机验收 |
| MD-P0-002 | Setext headings | `Title` + `===/---` 渲染为标题 | 保持单块，失焦后正确解析 | `obsidian_parity_fixture_preserves_all_supported_constructs` | PASS | 与 TextView GFM 解析联合验证 |
| MD-P0-003 | Paragraphs / soft breaks | 单换行软换行，不拆段 | 同一段落内单换行保持软换行 | Core split + UI | PASS | 段落块不会被单换行拆散 |
| MD-P0-004 | Hard breaks | `Shift+Enter` 产生可见换行 | 写入 `  \n`，失焦后保持两行 | UI | PASS | 2026-12-21 实机验证 |
| MD-P0-005 | Bold / italic / nested emphasis | `**`、`*`、`***` 可组合 | 解析、显示、工具栏切换均可用 | `formatting_commands_cover_inline_and_block_markdown` + UI | PASS | 粗斜体实机显示正确 |
| MD-P0-006 | Strikethrough | `~~text~~` | 渲染与工具栏切换可用 | Pure test + UI | PASS | 综合文档实机验收 |
| MD-P0-007 | Inline code | 反引号包裹，内容可含反引号 | 自适应反引号数量并可取消 | Pure test | PASS | 含反引号时自动使用双反引号 |
| MD-P0-008 | Inline links | `[label](url)` 可点击 | 渲染为链接并调用系统打开 | Pure test + UI | PASS | HTTP/HTTPS/mailto 路径 |
| MD-P0-009 | Reference links | `[label][id]` 跨块解析 | 定义块与引用块均可解析 | `reference_and_footnote_definitions_are_extracted...` + UI | PASS | 跨块追加定义上下文 |
| MD-P0-010 | Autolinks | 裸 URL 与 `<url>` | 两种形式均可识别 | UI | PASS | 尖括号被解析器消费 |
| MD-P0-011 | Backslash escapes | `\*` 不被强调 | 转义符在渲染后消失且不触发格式 | UI | PASS | 实机验证 `\*非斜体\*` |
| MD-P0-012 | HTML entities | `&amp;`、`&copy;` 等 | 正确解码为字符 | UI | PASS | 实机验证 `& ©` |
| MD-P0-013 | Images — data URL | 内嵌图片直接显示 | 正确解码且颜色通道正确 | UI | PASS | PNG data URL 实机验证；已修正 BGRA/RGBA |
| MD-P0-014 | Images — local relative path | 相对文档解析并显示 | 根据当前文档目录解析 | Fixture + UI | PASS | 已保存夹具 `assets/kite.png` 在 Live / Preview 均实机显示，路径按文档目录解析 |
| MD-P0-015 | Blockquotes / nested quotes | `>` 与 `>>` 分层渲染 | 可编辑、可渲染、可嵌套 | Pure test + UI | PASS | 空引用回车退出列表块 |
| MD-P0-016 | Unordered lists | `-/*/+`，嵌套缩进 | Enter 自动续项、渲染圆点 | Pure test + UI | PASS | 嵌套继承缩进 |
| MD-P0-017 | Ordered lists | `1.` / `1)` 自动递增 | 续号、嵌套、空项退出 | Pure test + UI | PASS | 已验证 `1. → 2. → 3.` |
| MD-P0-018 | Loose lists | 空行分隔的列表项仍属同一列表 | 空行不拆散列表并保留编号 | `frontmatter_and_loose_lists_remain_coherent_blocks` | PASS | 有序松散列表已覆盖 |
| MD-P0-019 | Task lists | `[ ]` / `[x]` | 渲染复选框，Enter 续未完成任务 | Pure test + UI | PASS | 综合文档实机验收 |
| MD-P0-020 | Fenced code — backticks/tildes | 支持语言标识与内部空行 | 围栏保持单块并正确高亮 | Fixture + UI | PASS | `rust` 与 `~~~text` 覆盖 |
| MD-P0-021 | Fence auto-close / exit | 开始围栏后回车生成闭合围栏 | 自动闭合、闭合围栏回车退出 | Pure test + UI | PASS | 空代码块与闭合围栏路径已覆盖 |
| MD-P0-022 | Indented code | 四空格或 Tab 代码块 | Enter 延续缩进并渲染代码块 | Pure test + UI | PASS | 两行缩进代码实机验收 |
| MD-P0-023 | GFM tables | 管道表格、表头与分隔行 | 渲染表格，Enter 添加行并定位首格 | Pure test + UI | PASS | 表头/分隔行/数据行均覆盖 |
| MD-P0-024 | Table alignment | `:---` / `:---:` / `---:` | 对齐信息被解析并渲染 | Fixture + UI | PASS | 三列表头/数据实机分别左、中、右对齐 |
| MD-P0-025 | Thematic break | `---` / `***` 等 | 渲染分隔线，不误判为列表 | Fixture + UI | PASS | 综合文档验收 |
| MD-P0-026 | Raw HTML block | 简单 HTML 块 | HTML 作为块渲染，编辑时不误拆 | UI | PASS | `<div>HTML block</div>` 实机验收 |
| MD-P0-027 | Raw inline HTML | `<span>` 等行内 HTML | 行内 HTML 在段落中正确渲染 | Fixture + UI | PASS | Live / Preview 实机显示 `Kite Span` 与加粗“强调”，标签本身不裸露 |
| MD-P0-028 | Frontmatter | YAML frontmatter 独立于正文 | 保持单块并显示为可交互属性面板 | `frontmatter_properties_parse_lists_booleans_scalars_and_toggle_in_place` + UI | PASS | Live / Preview 渲染标量、布尔与列表属性；布尔可直接切换，点击属性进入对应 YAML 行，也可通过“编辑 YAML”保留原文本编辑 |
| MD-P0-029 | Footnotes | 引用与定义关联、无重复 | 引用与定义各显示一次，不重复注入 | `footnote_registry_assigns_reference_order_and_ignores_definition_as_reference` + UI | PASS | 引用显示为上标可点击对象；定义单次展示；点击打开脚注面板并可跳转到定义，Live / Preview 均通过 |
| MD-P0-030 | Math blocks | `$$...$$` 数学排版 | 保持单块并完成公式排版 | `math_parser_builds_scripts_fractions_roots_symbols_and_line_breaks` + UI | PASS | 行内与块级 TeX 已排版，覆盖上下标、分数、根式、矩阵换行与常用符号，不再按字面量代码显示 |

## P1 — Obsidian Live Editing Experience

| ID | Capability | Obsidian benchmark | Kite acceptance condition | Automation | Result | Evidence / notes |
| --- | --- | --- | --- | --- | --- | --- |
| MD-P1-001 | Focus reveals source | 光标所在行显示 Markdown 标记，其余行渲染 | 聚焦块显示源码，其他块保持渲染 | UI | PASS | Obsidian block-level approximation |
| MD-P1-002 | Multi-line paste | 粘贴多块文档后立即形成独立块 | 自动拆块并把光标放到所属块 | `pasted_multi_block_text_maps_the_cursor_to_its_own_block` + UI | PASS | 实机验证 |
| MD-P1-003 | Up/Down block navigation | 跨行/跨块连续移动 | 块边界上下移动并保持列位置 | UI | PASS | 首行/末行边界已验证 |
| MD-P1-004 | Left/Right block navigation | 行首左移、行末右移到相邻行 | 块首/块尾无缝跨块 | UI | PASS | 左右边界均实机验证 |
| MD-P1-005 | Enter creates paragraph | 标题/正文回车结束当前块 | 当前块保持完整，光标进入新块 | Pure test + UI | PASS | 空块不产生重复源码面板 |
| MD-P1-006 | List/quote continuation | Enter 延续当前结构 | `-`、`1.`、`- [ ]`、`>` 自动续项 | Pure test + UI | PASS | 任务/有序/引用已逐项验证 |
| MD-P1-007 | Empty item exits container | 空列表项/引用项退出 | 删除空标记并创建普通段落 | Pure test + UI | PASS | 有序列表和引用已实机验证 |
| MD-P1-008 | Table row continuation | 在表格行末回车追加行 | 当前行不损坏，新行追加后定位首格 | Pure test + UI | PASS | 已验证原单元格保留 |
| MD-P1-009 | Click block positions caret | 点击任意字符位置放置光标 | 点击未聚焦块后光标位于点击位置 | `visual_point_mapping_respects_lines_columns_and_wrapping`, `rich_table_parser_preserves_cell_offsets_and_alignment` + UI | PASS | 普通文本使用行列/换行映射；表格单元格、Frontmatter 属性行、行内公式与脚注使用源码绑定热区，实机点击后输入命中对应源码位置 |
| MD-P1-010 | Blur renders all blocks | 点击空白区域后当前行渲染 | 失焦后自动退出编辑态 | UI | PASS | 点击画布空白或输入失焦自动结束当前块；点击格式栏不会误退出 |
| MD-P1-011 | Multi-line block arrow traversal | 列表/引用内部上下行优先块内导航 | 多行块内部正常导航，边界再跨块 | `cross_block_navigation_only_leaves_at_first_and_last_lines` + UI | PASS | 64 行引用块逐行穷举验证仅首/末行可跨块，跨块保留列位置；块内导航不越界 |
| MD-P1-012 | Tab / Shift+Tab list nesting | 列表项快捷缩进/反缩进 | 列表专用缩进与反缩进 | `list_indent_and_outdent_keep_selection_and_reject_non_list_blocks` + UI | PASS | 纯测试覆盖选区映射；Live 实机验证有序列表 Tab 增加两空格、Shift+Tab 还原 |
| MD-P1-013 | Undo / redo typing | 每次输入都可撤销/重做 | 普通实时输入保留撤销栈 | UI | PASS | 实机键入后 `⌘Z` 撤销、`⌘⇧Z` 重做，块内容与状态一致 |
| MD-P1-014 | Undo / redo after toolbar command | 工具栏格式化可撤销 | 格式命令不破坏撤销历史 | Pure test + UI | PASS | 格式命令改用 `replace_all` 保留撤销栈；实机验证工具栏粗体及 `⌘⇧K` 多块代码块均可完整撤销/重做 |
| MD-P1-015 | CJK IME composition | 中文输入法组字、候选与上屏稳定 | 组合输入期间不丢字、不抖动 | UI | PASS | macOS 简体拼音实机输入 `ni hao` 保持下划线组合态，空格上屏 `你好`，`⌘Z` 可整体撤销且不误拆块 |

## P1 — Markdown Formatting Bar and Keyboard

| ID | Capability | Obsidian benchmark | Kite acceptance condition | Automation | Result | Evidence / notes |
| --- | --- | --- | --- | --- | --- | --- |
| MD-P1-020 | Inline format toolbar | Bold/italic/strike/code/link/image | 按钮可切换、取消并保持选区 | Pure tests + UI | PASS | 粗体按钮实机验证 |
| MD-P1-021 | Block format toolbar | H2/lists/task/quote/table/code/hr | 生成正确 Markdown 并可继续编辑 | Pure tests + UI | PASS | 表格按钮实机验证 |
| MD-P1-022 | Tooltips + accessibility | 图标按钮具备可理解名称 | 悬停提示与 accessibility label 完整 | Code + UI | PASS | 14 个按钮均设置 tooltip 与 label |
| MD-P1-023 | Obsidian shortcuts | `⌘B`、`⌘I`、`⌘K` 等 | 常用格式快捷键可用 | Key bindings + UI | PASS | 已绑定并实机验证 `⌘B`、`⌘I`、`⌘K`、`⌘⇧K`，命令均复用同一 Markdown 格式管线 |
| MD-P1-024 | Context menu actions | 右键提供格式操作 | 右键菜单包含 Markdown 命令 | UI | PASS | Live 编辑器右键显示 14 项分组 Markdown 命令；实机执行粗体并撤销，菜单与编辑器快捷键/格式栏共用同一命令管线 |

## P2 — Obsidian-Specific Extensions（明确差距，不计作核心通过）

| ID | Capability | Obsidian benchmark | Kite current behavior | Result |
| --- | --- | --- | --- | --- |
| MD-P2-001 | Wikilinks `[[Note]]` | 内部链接、hover、补全 | 仅按普通文本显示 | FAIL |
| MD-P2-002 | Embeds `![[Note]]` | 嵌入笔记、标题或块 | 无嵌入渲染 | FAIL |
| MD-P2-003 | Callouts `[!note]` | 提示块与折叠 | 作为普通 blockquote | FAIL |
| MD-P2-004 | Tags and tag pane | `#tag` 解析、搜索与聚合 | 无标签语义 | FAIL |
| MD-P2-005 | Block IDs and block refs | `^id` 与 `[[#^id]]` | 无块引用 | FAIL |
| MD-P2-006 | Obsidian comments | `%%...%%` 隐藏评论 | 按普通文本显示 | FAIL |
| MD-P2-007 | Properties UI | YAML 属性可交互编辑 | 已支持基础属性面板、布尔切换与 YAML 编辑；尚未支持面板内新增/删除/重排/类型切换 | FAIL |
| MD-P2-008 | Mermaid diagrams | 代码块内渲染图表 | `mermaid-svg` 原生渲染 23 类 Mermaid；flowchart / sequence / state / class / ER 等输出 SVG，支持 Live/Preview、暗色主题、缓存、错误降级 | PASS |
| MD-P2-009 | MathJax rendering | 内联/块级公式排版 | 已支持基础 TeX 子集原生排版；尚无完整 MathJax 宏包、自动编号与公式编辑器 | FAIL |
| MD-P2-010 | Outline / backlinks / graph | 文档结构与关系导航 | 不在本轮编辑器矩阵内 | FAIL |
| MD-P2-011 | Link hover preview / autocomplete | 输入 `[[` 或 `[` 出现候选 | 无补全 | FAIL |
| MD-P2-012 | Vim mode | Vim 键位与模式 | 不支持 | FAIL |
| MD-P2-013 | Plugin API | 社区插件扩展 | 不支持 | FAIL |
| MD-P2-014 | Canvas | `.canvas` 拓扑编辑 | 不支持 | FAIL |

## P3 — Persistence, Platform and Performance

| ID | Capability | Acceptance condition | Automation | Result | Evidence / notes |
| --- | --- | --- | --- | --- | --- |
| MD-P3-001 | GPUI macOS build | 编译与 clippy 零错误 | CI command | PASS | `cargo clippy -D warnings` 通过 |
| MD-P3-002 | GPUI Windows build | Windows feature 编译和运行通过 | — | UNVERIFIED | 本轮只在 macOS 验证 |
| MD-P3-003 | SwiftUI editor parity | 同样通过本矩阵 | — | UNVERIFIED | 本轮未回归 SwiftUI 宿主 |
| MD-P3-004 | Save / Save As / dirty state | 首次保存走 Save As，后续覆盖保存 | Existing workbench tests | UNVERIFIED | 非本轮 Markdown 核心矩阵重跑项 |
| MD-P3-005 | Large document guard | 超过 256 KiB 暂停重型预览且可编辑 | — | PARTIAL | 完整预览有保护，实时块路径未做专项性能验收 |
| MD-P3-006 | External file change recovery | 修改磁盘后提示重载/保留 | Existing workbench tests | UNVERIFIED | 本轮未重跑外部冲突场景 |

## Regression commands

```bash
# Pure Markdown engine tests
cargo test --locked --lib markdown_live

# Mermaid diagram engine tests
cargo test --locked --lib markdown_diagram

# GPUI integration lints
cargo clippy --locked --features gpui-preview --bin kite-explorer -- -D warnings

# Formatting and whitespace checks
cargo fmt --all -- --check
git diff --check
```

Or run the bundled wrapper:

```bash
bash scripts/acceptance/markdown_live_regression.sh
```

## Exit criteria

- **P0 release gate**：所有 `PASS` 项必须保持通过；`PARTIAL` 项需要产品明确接受其差异。
- **P1 parity gate**：不得新增 `FAIL`；现有 `PARTIAL/FAIL` 作为独立差距跟踪。
- **P2 scope gate**：P2 不计入 Core Markdown 回归，除非产品正式将 Obsidian 扩展纳入版本范围。
- **Evidence freshness**：每次修改 `src/markdown_live.rs` 或 `src/preview_window.rs` 的实时 Markdown 路径后必须重跑 fixture 测试与 GPUI clippy。
