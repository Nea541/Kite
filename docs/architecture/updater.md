# Kite 更新架构

## 结论

Kite 更新分为四层：

- GitHub Release 发现。
- 平台资产选择。
- SHA-256 校验下载。
- Windows 或 macOS 原子替换。

共享 Rust Core 通过 `updater_*` capability 负责版本检查、资产选择、下载、校验、operation/status/cancel、安装确认和 install journal。
平台 UI 只负责用户确认意图、快照展示和退出/重启；平台助手只作为安装执行 backend。
Windows 与 macOS 不共享安装脚本。

> 实现状态：Core API、CLI、MCP、确定性 HTTP fixture、Windows/macOS UI、自动检查与后台下载校验、Core 启动的平台 helper handoff 已落地。真实 macOS app replacement、Gatekeeper、rollback 与重启后 journal 仍需物理机 smoke。

## 目标

- 按当前构建通道检测 GitHub Release：稳定构建只接收稳定版，预览构建接收更高版本的 preview 或 stable。
- 比较语义化版本。
- 只接受 Kite 仓库的更新资产。
- 强制校验 SHA-256。
- 支持 Windows EXE 更新。
- 支持 macOS 应用包更新。
- 更新失败时恢复旧版本。
- 不把 GitHub Token 写入客户端。

## 非目标

- 稳定构建不隐式进入预发布通道；只有预览构建或显式 `preview` 通道会接收 preview Release。
- 自动更新关闭时不在后台下载或静默安装；自动更新开启时按 Arke 的 quiet update 模型在退出或空闲时安装。
- 不绕过系统权限。
- 不支持未签名第三方更新源。
- 当前不提供增量更新。

## 数据流

```text
启动后自动检查 / 每小时检查 / 用户选择“检查更新”
        |
        v
自动更新开启时，发现可安装新版本立即在后台下载并校验（手动与自动检查一致）
        |
        v
完成后进入“已准备好”状态；不弹窗、不打断当前窗口
        |
        v
退出 Kite 时自动交给平台助手安装并重启；macOS 无可见窗口空闲 60 秒也可自动安装
        |
        v
也可由用户在“设置 > 更新”或侧栏主动选择“立即重启更新”

手动检查路径：
用户选择“检查更新”
        |
        v
共享 Rust Core 读取 GitHub Release
        |
        v
比较当前版本与最新版本
        |
        v
选择 Windows EXE 或 macOS ZIP
        |
        v
下载到本地更新目录
        |
        v
校验大小和 SHA-256
        |
        v
平台安装助手替换旧版本
        |
        v
重启 Kite
```

## Release 发现

稳定通道使用以下顺序：

1. 读取 `https://api.github.com/repos/Nea541/Kite/releases/latest`。
2. API 失败时读取 `https://github.com/Nea541/Kite/releases/latest` 的最终跳转地址。
3. 页面回退路径根据跳转标签读取 `SHA256SUMS.txt`；检查阶段不访问下载 CDN，也不要求资产大小已知。

预览通道使用以下顺序：

1. 读取 `https://api.github.com/repos/Nea541/Kite/releases?per_page=30`。
2. 过滤草稿并按完整 SemVer 降序排列。
3. 只选择包含当前 target 规范资产名的 Release；macOS-only Release 不阻塞 Windows 检测。
4. 同一 Release 存在多个当前 target 资产时返回 `updater_asset_ambiguous`。
5. API 限流或不可用时读取 `https://github.com/Nea541/Kite/releases.atom`，通过 tag 对应的 `SHA256SUMS.txt` 读取 SHA-256；检查阶段不请求下载 CDN。

自动更新信息必须来自固定 Kite Release 源。主分支 `Cargo.toml` 只用于旧版错误信息的诊断提示，不能决定“已是最新”，也不能替代资产 SHA-256。GitHub API 提供发布说明和资产摘要。标签必须能解析为语义化版本。

## 版本规则

- 当前版本来自构建时写入的 `KITE_BUILD_VERSION`：发布包由 `KITE_RELEASE_TAG` 得到完整 SemVer（例如 `0.6.99-preview.5`），开发构建回退到 `CARGO_PKG_VERSION`。
- `KITE_BUILD_CHANNEL` 由预发布标识派生：`stable` 或 `preview`；`channel=auto` 使用该值。
- Release 标签允许带 `v` 前缀。
- 只有最新版本大于当前版本时，Kite 才提供更新。
- 相同版本显示“已是最新版本”。
- 当前版本高于最新版本时不降级。
- 预览构建在 `0.6.99-preview.5` 可以收到 `0.6.99-preview.6`，并在稳定 `0.6.99` 发布后迁移到稳定版。

## 平台资产

### Windows x64

Windows 更新使用 `Kite-vX.Y.Z-windows-x64.zip`；发布同时提供独立 `Kite.exe` bootstrap 资产。
Windows 更新目标为当前运行 EXE。

### macOS arm64

macOS 使用 `Kite-vX.Y.Z-macOS-arm64.zip`。
应用包必须包含 `Kite.app/Contents/Info.plist`。
应用包版本必须来自同一 Release。

## 完整性

Release API 的 `digest` 是首选 SHA-256 来源。
页面回退路径从 `SHA256SUMS.txt` 读取 SHA-256。
回退发布元数据中的 `size: 0` 表示“检查阶段未知”；下载响应的 `Content-Length` 提供实际大小，SHA-256 仍是强制完整性约束。
摘要格式必须为 64 位十六进制 SHA-256。
资产 URL 必须位于以下前缀：

```text
https://github.com/Nea541/Kite/releases/download/
```

下载先写入 `.part` 文件。
Kite 在下载结束后流式计算 SHA-256。
中断的下载通过 HTTP Range 从现有 `.part` 文件继续。
大小或摘要不匹配时，Kite 删除临时文件。
Kite 只在完整校验后把临时文件改名。

## 网络与代理

“设置 > 更新 > 下载路线”只作用于更新检查与下载，不改变 Kite 其余网络功能。

- 留空：使用现有的环境代理、平台系统代理和直连候选。
- `https://mirror.example.com/`：作为 HTTPS 镜像前缀，将固定 GitHub URL 拼接到该前缀后。
- `host:port`（例如 `127.0.0.1:7890`）：作为 HTTP 代理。
- `socks://`、非 HTTPS 镜像前缀或其他无法识别的文本会在设置页即时标记为无效，不会改变其他网络功能。

配置路线时先尝试路线；路线连接失败、返回错误或下载内容无法通过大小/SHA-256 校验时，自动回退 GitHub 直连。回退不会静默发生：检查与下载结果中的 `route_used` 会记录路线类型、主机、是否回退及回退原因，设置页同步展示。

没有配置路线时，更新检查与资产下载依次尝试环境代理、平台系统代理和直连。
环境代理读取 `ALL_PROXY`、`HTTPS_PROXY` 和 `HTTP_PROXY`。
Windows 系统代理读取当前用户 Internet Settings 中的 HTTP、HTTPS 或 SOCKS5 设置。
macOS 系统代理读取 `scutil --proxy` 中已启用的 HTTPS、HTTP 或 SOCKS5 设置。
代理只改变传输路径，不改变固定的 Release 资产 URL 或 SHA-256 校验。

下载连接失败、读取中断、HTTP `403`、`408`、`425`、`429`、`5xx` 和校验失败会重试。
资产请求的 `403` 会重新请求 Release 资产地址以获取新的重定向。
Kite 最多执行五轮下载尝试。
传输中断时保留未完成的 `.part` 文件并从断点继续。
校验失败时删除临时文件并从零重新下载。
普通 `4xx` 拒绝不会在同一轮内重复请求。
最终网络失败只向界面返回检查网络或系统代理的操作建议。
底层传输详情只写入标准错误和更新诊断日志。

## Windows 安装

Windows Core 创建隐藏 PowerShell 助手。
Windows Core 在下载前检查当前 EXE 文件及所在目录是否可写。
检查失败时，Kite 不下载、不退出，并提示用户复制到可写目录。
助手最多等待当前 Kite PID 10 秒。
助手强制结束同名 Kite 进程。
助手直接尝试把当前 EXE 移动为 `Kite.exe.old`。
移动失败时，助手重试。
重试直接重命名目标文件。
此操作兼容 Windows 加载器的共享删除权限。
助手使用 `System.IO.Compression.ZipFile.ExtractToDirectory` 的两参数 API 解压更新包，避免 Windows PowerShell `Expand-Archive` 在部分 .NET Framework 环境调用不存在的三参数重载。
助手复制已经校验的新 EXE。
助手使用 .NET SHA-256 计算目标文件摘要。
助手不依赖 `Get-FileHash` PowerShell 模块。
助手启动新 EXE。
启动成功后，助手删除备份。
任一阶段失败时，助手恢复备份并启动旧 EXE。
日志位于 `%LOCALAPPDATA%\Kite\updates\update.log`。

## macOS 安装

SwiftUI 模型在后台调用共享 Core。
Core 下载并校验 macOS ZIP。
AppKit 层创建 `/bin/bash` 安装助手。
助手等待当前 Kite PID 退出。
助手使用 `/usr/bin/ditto -x -k` 解压应用包。
助手把旧 `Kite.app` 移动为备份。
助手安装新 `Kite.app`。
助手使用 `open` 启动新应用。
启动或解压失败时，助手恢复旧应用。
日志位于 `~/Library/Application Support/Kite/updates/update.log`。

## 自动更新

`settings.updates.auto_update` 默认为 `true`。自动更新只处理已打包的客户端运行上下文；开发构建、验收流程和设置 `KITE_DISABLE_AUTO_UPDATE=1` 时不联网。

- 发布通道可在设置中选择“跟随当前”“稳定版”或“预览版”。`auto` 继承当前构建通道；稳定构建不会隐式进入 preview，只有预览构建或显式选择“预览版”时才检查预发布 Release。
- 应用启动后 15 秒检查一次；之后每小时唤醒一次，并按持久化的 `last_checked_at_unix_ms` 保证至少间隔 50 分钟。用户手动点击“检查更新…”走同一 Core 能力。
- 自动更新开启时，发现可安装版本会立即在后台下载并通过 Core 执行大小与 SHA-256 校验；下载线程使用低优先级，不阻塞前台界面。
- 自动下载失败最多尝试 4 次，间隔依次为 1 分钟、10 分钟和 1 小时；达到上限后回到手动“下载更新”流程。
- Windows 会读取系统连接成本。当前网络按流量计费、漫游或超出流量上限时，不自动下载但保留手动下载按钮；下一次计划检查发现网络不再计费时自动恢复。
- 下载期间不弹出对话框；设置页原地显示进度，`quiet update` 模式下侧栏只在准备好后显示“重启更新”。
- 下载完成且自动更新开启时，退出 Kite 会由平台助手自动替换并启动新版本；macOS 在没有可见窗口且没有未保存文档、空闲 60 秒时也会自动安装。
- 有可见窗口时不强制重启；用户可随时点击“立即重启更新”。
- 自动更新关闭时，手动检查只展示可用版本与“下载更新”按钮，下载后仍需显式确认安装。

> 迁移说明：`v0.6.99-preview.5` 及更早构建在打包时尚未写入完整预发布版本，并且只读取稳定版 endpoint；这些客户端需要一次性手动安装包含本改动的构建，之后才能自动跟进后续 preview/stable 更新。

## UI 入口

Windows 入口位于 `Kite > 检查更新…` 和“Kite 设置”的“更新”页；有更新状态时侧栏提供直达更新设置的入口。
macOS 入口位于应用菜单 `检查更新…` 和“Kite 设置”的“更新”页；侧栏同样显示更新状态。
Windows 在状态栏显示检查、下载和安装状态。
macOS 在状态栏显示检查、下载和安装状态。
检查结果直接显示在原有“更新”页中，不创建额外弹窗。
“更新”页显示当前版本、新版本、更新包大小、发布说明和下载操作。
Release 说明拆分为摘要和功能分组，并隐藏验证、构建、安装和平台说明等内部发布内容。
下载时，平台 UI 显示百分比、已下载大小、总大小和进度条。
总大小未知时，平台 UI 显示已下载大小。
下载失败时，“更新”页显示原因，并允许用户重试。

## UniFFI

共享 Core 暴露以下记录：

```text
UpdateInfoDto
```

共享 Core 暴露以下方法：

```text
KiteCore::check_for_update()
KiteCore::download_progress()
KiteCore::download_update(update)
```

共享下载进度记录为 `UpdateDownloadProgressDto`。该记录包含已下载字节数、总字节数和下载活动状态。

`UpdateInfoDto` 包含：

- 当前版本。
- 最新版本。
- 可用状态。
- Release 名称和 URL。
- Release 说明。
- 发布时间。
- 平台资产名称和 URL。
- 资产 SHA-256。
- 资产大小。

macOS 不实现第二套版本比较或资产选择逻辑。

## 安全

- 客户端不保存 GitHub Token。
- 更新源固定为 `Nea541/Kite`；`wyz541/kite` 仅作为历史资产 URL 兼容前缀接受，不能覆盖规范来源。
- 资产 URL 使用固定前缀校验。
- 代理不会替代 Release 资产地址或摘要校验。
- 摘要缺失时拒绝更新。
- 摘要不匹配时拒绝更新。
- 下载大小限制为 256 MiB。
- Release JSON 限制为 1 MiB。
- 更新不使用动态代码执行。
- PowerShell 脚本参数由进程参数传递。

## 失败处理

- 当前版本已是最新时，Kite 不请求 Release API。
- API 限流时使用 Release 页面回退。
- 自动更新信息不可用时，Kite 提示稍后重试或手动下载。
- 界面不显示底层 `HTTP`、`TLS` 和库文档错误。
- 下载会使用代理候选、直连回退和短暂重试。
- 网络失败时保留当前版本。
- 下载失败时保留当前版本。
- 校验失败时删除临时文件。
- 安装失败时恢复旧版本。
- 权限不足时显示明确错误。
- Windows 目标目录不可写时阻止更新并显示错误。
- Windows 助手失败时显示错误对话框。
- 更新诊断日志保留失败原因。

## 测试

- 版本解析测试。
- 新版本比较测试。
- 相同版本测试。
- 平台资产选择测试。
- 缺少摘要测试。
- 资产 URL 白名单测试。
- 网络代理解析测试。
- 瞬时 HTTP 状态重试分类测试。
- 下载失败文案隐私测试。
- `SHA256SUMS.txt` 解析测试。
- 在线 Release 解析测试。
- 在线 Windows 资产下载和摘要测试。
- Windows 加载器兼容文件锁替换测试。
- Windows 更新助手 UTF-8 BOM 测试。
- Windows 单元测试。
- Windows Clippy。
- Windows 发布构建。
- macOS Core 测试。
- macOS SwiftUI 和 AppKit 构建。

## 后续阶段

1. 增加可配置的自动检查周期。
2. 增加跳过指定版本。
3. 增加更新渠道：稳定版和预览版。
4. 增加 Windows 代码签名验证。
5. 增加 macOS 公证和团队签名验证。