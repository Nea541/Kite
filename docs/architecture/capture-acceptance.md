# Kite Capture / Preview 双平台验收

- 状态：#272 验收记录；尚未达到完整双平台发布验收
- 验收日期：2026-12-02
- 集成分支：`feat/capture-integration`，已同步 `origin/main@1ad46da`
- 权威契约：[Capture / Preview Core Contract](capture-core.md)
- 范围：截图、标注、OCR、长截图、GIF、输出、独立 Preview/Edit

本文只记录本轮可复现证据。UI 截图和静态解析不能替代桌面交互、macOS Xcode 编译或 TCC 实机验收。

## 状态定义

- **CORE PASS**：Core API、CLI/MCP 或确定性 fixture 测试通过。
- **WINDOWS HEADLESS PASS**：当前 Windows 主机上的 CLI/MCP 系统能力路径通过。
- **WINDOWS HEADLESS PARTIAL**：无 UI 主路径可用，但准确率、跨应用交互或桌面流程仍不完整。
- **WINDOWS DESKTOP PARTIAL**：桌面控制窗口已被观察到并能启动，但核心交互或输出尚未完成可复现实测。
- **WINDOWS DESKTOP PENDING**：窗口、焦点、鼠标、快捷键或视觉效果仍需桌面手测。
- **MACOS SOURCE ONLY**：源码已合入并通过 Swift 语法解析，但未在 Xcode/macOS 实机编译或运行。
- **CONTRACT ONLY**：目前只有稳定契约或测试夹具，不能宣称平台主路径已完成。

## 总体结论

Core 契约、CLI/MCP 注册表、Windows 无 UI 截图/OCR/GIF 主路径和确定性长任务测试通过。Windows 桌面交互、混合 DPI 全矩阵、受保护内容手测，以及全部 macOS 编译/TCC/运行时和双端 Preview/Edit 实机交互仍未完成，因此不能把 #272 标记为完整通过。

## 本轮门禁

| 门禁 | 结果 |
| --- | --- |
| `cargo fmt --all -- --check` | PASS |
| `cargo check --locked --features windows-ui` | PASS |
| `cargo test --locked --lib --no-fail-fast -- --test-threads=1` | PASS：597 passed / 0 failed / 13 ignored；preview-client 4/4、`capture.history::tests` 3/3 均通过 |
| `cargo build --locked --features windows-ui --bin kite-explorer` | PASS（2026-12-02 本地重建） |
| `cargo test --locked --features windows-ui --bin kite-explorer` | `cargo check` PASS；同步 main 后该超大测试 crate 的 rustc 编译发生原生栈溢出，目标 capture UI 测试记录仍来自同步前 117/0/2 ignored |
| GitHub Actions PR #315（最新捕获补丁 head） | PASS：Linux checks、三平台 Core contracts、macOS Swift UniFFI smoke、Mindmap macOS parity/app build、Windows/macOS Startup、Performance 与 Platform parity 全部通过；Windows GPUI 按配置跳过 |
| `cargo test --locked --test core_api_cli --test core_api_contract --test core_api_mcp --test core_api_document --test core_api_session --test core_api_workbench --test core_api_updater` | PASS：CLI 16 / Contract 4 / MCP 4 / Document 8 / Session 1 / Workbench 3 / Updater 9 |
| `python .github/scripts/check-ui-boundary.py` | PASS：32 Windows UI files、76 macOS UI files、580 fingerprints |
| `bash .github/scripts/check-feature-matrix.sh` | PASS |
| `python .github/scripts/check-privacy.py` | PASS |
| `bash -n apps/macos/build.sh` 与 `apps/macos/verify.sh` | PASS：仅 shell 语法 |
| tree-sitter Swift 解析 96 个 macOS Swift 文件 | PASS：0 syntax errors；仅语法解析，不是 macOS SDK 编译 |
| `git diff --check` | PASS |

## 契约与隐私语义

- `tool_specs()` / 契约快照 version 12 包含 98 个唯一工具，未发现重复能力名。
- 以下能力均在唯一注册表中，且 `name == capability`：`capture.sources`、`capture.image`、`annotation.apply`、`annotation.edit`、`ocr.recognize`、`ocr.languages`、`capture.long`、`recording.gif`、`output.copy`、`output.save`、`output.saveText`、`output.share`、`preview.inspect`、`document.read`、`document.save`、`pin.inspect`、`pin.session`、`capture.history.inspect`、`capture.history`、`preview_inspect`、`document_open`、`document_save`、`document_status`、`document_recover`、`document_close`、`updater_check`、`updater_download`、`updater_verify`、`updater_install`、`updater_status`、`updater_cancel`。
- CLI `list-tools --compact`、MCP `tools/list` 与 `tool_specs()` 由契约测试逐字比较。
- Windows GPUI 与 macOS SwiftUI/UniFFI 的 Capture/Preview 客户端静态调用同一 capability id；UI boundary 检查通过。
- 注册表不存在 `translate`、`translation`、`cloud OCR`、摘要或改写能力。
- OCR 平台实现为 Windows.Media.Ocr 与 macOS Vision 本地调用；没有默认上传路径。OCR 返回 `localOnly=true`。

## 本轮运行证据

运行环境：Windows 11 26200，显示适配器为 2560x1440；系统报告双显示器、125% scale，副屏原点为负坐标。

| 项目 | 证据 | 状态 |
| --- | --- | --- |
| 来源枚举 | `capture.sources` 返回两个显示器及当前窗口；副屏 `x=-2560, y=-60` | WINDOWS HEADLESS PASS |
| 显示器区域截图 | 320x200 PNG，`scaleFactor=1.25`，文件可解码 | WINDOWS HEADLESS PASS |
| 负坐标虚拟桌面区域 | `region:virtual-desktop` 截取 `(-2560,-60,320,200)`，生成 320x200 PNG | WINDOWS HEADLESS PASS |
| 窗口截图 | 当前环境中 `window:<HWND>` 生成 1483x762 PNG，`scaleFactor=1.25`，权限 `granted`；此前也有 2560x1380 窗口记录 | WINDOWS HEADLESS PASS |
| 全局快捷键 | 本地 dev build 按 Ctrl+Alt+S 后出现标题为 `Kite 截图` 的原生窗口；遮罩按设计从捕获中排除，因此自动化截图无法继续目视或操作选区 | WINDOWS DESKTOP PARTIAL |
| 本地 OCR | 英文测试图识别成功；中文测试图由 `zh-Hans-CN` 本地引擎返回，但样本存在误识别 | WINDOWS HEADLESS PASS（准确率不作保证） |
| 实时 GIF | 同一长驻 `kite-mcp` 进程内录制 1.2 秒，5 帧编码，生成 49,129-byte GIF | WINDOWS HEADLESS PASS |
| 无宿主分享 | Windows CLI 调用 `output.share` 返回 `unsupported_platform_backend`，退出码 5 | WINDOWS HEADLESS PASS |
| 长截图 | CLI fixture 拼接、横/纵向重叠、重复帧、断点、取消与恢复均有确定性测试 | CORE PASS |
| Preview save conflict | 保存前 SHA-256 守卫、BOM/CRLF 保留、外部修改拒绝通过测试；CLI 通过 `document.read` 获取替换文本和逻辑 hash | CORE PASS |
| Pin 跨进程生命周期 | `pin.session create → pin.inspect get → update → close → restore` 由 5 个独立 CLI 进程完成；原始临时图删除后仍可读取持久副本 | WINDOWS HEADLESS PASS |
| Capture negative matrix | 15 个基础 capture/preview capability 的 invalid/read-only/deadline 语义通过 CLI batch 矩阵；`pin.*` 已加入注册表与快照 | CORE PASS |
| 最近截图与临时文件 | `capture.history.inspect` 只读加载；`capture.history` 支持 push/prune/clear/disable，具备原子 manifest、跨进程锁、内容寻址资产、数量/大小/年龄清理；`output.save` 成功后自动记录 history | CORE PASS |

注意：一次性 `kite-cli call recording.gif action=start` 返回后进程退出，进程内录制 worker 随之中断。实时录制必须在同一长驻 CLI batch/MCP/UI 进程内完成；fixture GIF 可直接用一次性 CLI 完成。

## 11 个子 Issue 对照

| Issue | 当前实现 | 验收状态 | 仍未完成 |
| --- | --- | --- | --- |
| #262 Core API 契约 | 统一注册表、Schema、错误、长任务 envelope、UniFFI DTO、快照测试、capture/preview 负向矩阵、pin 能力 | CORE PASS | 平台 permission/TCC 的实际错误证据仍归 #272；后续能力扩展需更新快照 |
| #263 CLI/MCP | 通用 `call`、友好命令糖、stdout/stderr/退出码、MCP 自动发现、双平台 CI matrix；CLI 不再直接导入 document 领域 hash helper | CORE PASS | 最新捕获补丁 head 的 Linux/Windows/macOS 全量 CI 已通过 |
| #264 资产/标注/输出/历史/贴图 | 非破坏标注、PNG/JPEG/WebP 渲染、冲突命名；`capture.history.*` 统一历史能力与自动记录；`pin.inspect`/`pin.session` 持久化并校验资产 hash；双端 Pin 源码已接入 | CORE PASS；WINDOWS DESKTOP PENDING；MACOS SOURCE ONLY | 置顶层级、跨 Space/多屏、拖动/缩放与退出恢复仍需实机手测 |
| #265 Windows 捕获 | WGC、BitBlt/PrintWindow 边界、CF_DIB/PNG/JPEG/WebP 剪贴板、连续帧、热键/托盘生命周期、跨屏共享选区源码 | WINDOWS HEADLESS PASS | 100/150/200% 混合 DPI、DRM/UAC/受保护窗口、快捷键/托盘与跨屏选区端到端 |
| #266 macOS 捕获 | ScreenCaptureKit helper、菜单栏、Carbon 热键、TCC recovery 源码 | MACOS SOURCE ONLY | Xcode 编译、TCC 交互、Retina/混合缩放/多屏/负坐标运行 |
| #267 双端编辑器 | Windows 增加跨屏共享选区、高亮/模糊/序号、快捷键与 Pin layer/opacity；macOS 增加 Pin、OCR 打开文本、文件拖出、裁剪 undo 与非破坏文档历史 | WINDOWS DESKTOP PENDING；MACOS SOURCE ONLY | 两端真实鼠标/键盘/焦点/无障碍/视觉、Pin z-order 与跨 Space/多屏验收 |
| #268 长截图 | Core 持久 operation、自动/手动 append、重叠/重复/断点、取消、partial、恢复 | CORE PASS | Windows/macOS 实机自动滚动、焦点保持、动态页面和失败回退手测 |
| #269 GIF | Core 编码、Windows WGC 连续帧、macOS helper 帧流、暂停/停止/取消状态、关闭编辑器时取消进行中任务 | WINDOWS HEADLESS PASS | Windows UI 控制手测；macOS ScreenCaptureKit/TCC/编码运行；倒计时/预估体积提示仍缺 |
| #270 OCR/转发 | 本地 OCR、语言枚举、裁剪/撤销后的选区坐标回映、双端复制/保存 TXT/打开文本/拖出、Windows 分享包 title | WINDOWS HEADLESS PARTIAL；MACOS SOURCE ONLY | 中文准确率、常见聊天软件粘贴、真实拖拽、Windows 分享面板、macOS Vision/NSSharingServicePicker |
| #271 Preview/Edit | `preview.inspect` / `document.read` / `document.save`、多 Tab、图片/文本/代码/Markdown、dirty 与冲突保护；save-as 不再由 UI 预创建文件 | CORE PASS；WINDOWS DESKTOP PENDING | 两端窗口视觉、缩放/拖拽、查找替换、Tab/窗口恢复和真实文件冲突手测 |
| #272 双平台验收 | 本轮门禁与 headless 证据 | INCOMPLETE | macOS 全部 runtime，Windows 桌面交互与混合 DPI/性能/隐私手测 |

## 发布前必须补做

### macOS

- `bash apps/macos/verify.sh` 与 `bash apps/macos/build.sh` 在 macOS 13+ / Xcode 26 环境通过。
- ScreenCaptureKit 首次授权、拒绝、恢复、重启后权限状态。
- Retina、混合缩放、多显示器、负坐标、窗口消失和热插拔。
- 菜单栏入口、Carbon 全局快捷键注册/冲突检测。
- Vision 中英文离线 OCR、选区坐标、NSSharingServicePicker。
- 长截图自动滚动与 Accessibility 拒绝路径。
- GIF 暂停/继续/停止/取消和临时帧清理。
- 独立 Preview/Edit 的图片缩放、Markdown 三布局、dirty 关闭、冲突保存、窗口恢复。

### Windows 桌面

- 冻结帧遮罩、窗口高亮、八方向调整、Esc/Enter、焦点保持和遮罩自身排除。
- 全局快捷键、托盘菜单、任务栏/窗口生命周期。
- 100/150/200% 混合 DPI、跨屏窗口、窗口移动/关闭和负坐标。
- DRM/UAC/受保护窗口拒绝路径与恢复文案。
- 长截图自动/手动滚动、断点、取消和失败保留。
- GIF UI 暂停/继续/停止/取消及大体积限制。
- 常见聊天/图像应用的剪贴板粘贴、拖拽和系统分享目标选择。
- 遮罩首帧延迟、标注帧率、OCR 后台执行、长任务期间 UI 响应和退出后无残留进程/帧。

## UI-only 例外登记

以下能力属于系统窗口、输入法、焦点、材质或平台选择器，不作为 Core capability 机械暴露；它们仍是 #272 关闭前的实机验收项。

| UI-only 例外 | Owner | Expiry | 关闭条件 |
| --- | --- | --- | --- |
| 截图遮罩定位、窗口高亮、焦点/键盘、遮罩自身排除 | Capture UI maintainers | #272 关闭前 | 双端实机完成遮挡、焦点、DPI、多屏与取消路径 |
| Windows 全局热键/托盘、macOS 菜单栏/全局热键 | Capture UI maintainers | #272 关闭前 | 冲突、注销、退出清理和真实触发通过 |
| Pin 置顶窗口、透明度、层级、拖动/缩放、跨 Space/多屏 | Capture UI maintainers | #272 关闭前 | 双端窗口层级与恢复实机通过 |
| 系统分享面板、文件拖出、剪贴板粘贴目标 | Capture UI maintainers | #272 关闭前 | 常见聊天/图像应用真实粘贴、拖拽和分享通过 |
| Preview/Edit 窗口几何、Tab、Markdown 布局恢复 | Preview UI maintainers | #272 关闭前 | Windows/macOS 窗口与服务重启恢复通过 |
## 发布说明草案

> Kite 新增系统级截图、贴图、轻量 GIF 录屏、长截图、本地 OCR，以及图片、文本、代码和 Markdown 的独立 Preview/Edit 窗口。所有可脚本化能力通过同一 Core API 暴露给 CLI、MCP 和双端 UI；OCR 不上传图片，也不提供翻译。Windows 已完成 headless 捕获、Pin 跨进程和实机 GIF 验收；macOS 和桌面交互验收仍在发布前清单中。

在上述手测完成前，发布说明不得写“macOS 双端验收通过”或“所有桌面交互已验证”。
