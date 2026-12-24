# Kite 更新器能力契约

- 状态：Core API、CLI、MCP、确定性 fixture、Windows/macOS UI、自动更新协调器与平台 helper handoff 已实现；真实 macOS app replacement/Gatekeeper/rollback 仍待物理机验收
- 实现 Issue：[#313](https://github.com/wyz541/Kite/issues/313)
- 父 Issue：[#276](https://github.com/wyz541/Kite/issues/276)
- 性能观测：[#60](https://github.com/wyz541/Kite/issues/60)
- 上位约束：[能力契约与 CLI 验收](capability-contract.md)、[Core API 与多端外壳](core-api.md)
- 现有实现背景：[Kite 更新架构](updater.md)
- 相关文档：[跨平台架构](platforms.md)、[UI 能力边界审计](ui-capability-boundary-audit.md)

## 1. 结论

更新检查、版本比较、Release 资产选择、下载、断点续传、SHA-256 校验、安装编排、平台助手交接和恢复信息都属于 Kite 的 UI 无关业务能力。

Windows GPUI、macOS SwiftUI、`kite-cli` 与 `kite-mcp` 必须调用同一组 `updater_*` capability。UI 不得再直接调用 `updater::check_for_update()`、`updater::download_update()`、`UpdateInfo::download()`、`updater::install_windows_update()` 或 Swift 中另一套版本/资产选择逻辑。

```text
固定 Kite Release 源
        │
        ▼
updater 领域实现
  版本比较 / 资产选择 / 下载 / 续传 / SHA-256 / 安装事务
        │
        ▼
      Core API
 updater_check / updater_download / updater_verify
 updater_install / updater_status / updater_cancel
     ┌────────────┼────────────────┐
     ▼            ▼                ▼
 kite-cli      kite-mcp      Windows GPUI / macOS SwiftUI
                              仅转换意图、展示快照
                                        │
                                        ▼
                               平台安装助手（backend）
```

强制规则：

1. 第 2 节列出的六个名称是唯一规范的 updater capability id。
2. 版本比较、平台选择、资产名称、URL 白名单、SHA-256、续传和安装恢复只能由同一 updater 领域实现及 Core API 决定。
3. `updater_check` 是只读网络能力；`updater_download`、`updater_verify`、`updater_install` 创建统一 operation snapshot；`updater_status` 读取权威快照和增量事件；`updater_cancel` 请求取消。
4. Windows PowerShell 助手与 macOS Bash 助手只是安装执行后端。它们不得检查“是否有新版本”、选择资产、重新决定目标版本或成为第二业务事实源。
5. UI 只负责菜单、设置页、确认对话框、进度展示、取消意图和退出/重启用意图。业务状态、版本判断、文件校验、安装阶段和回滚判断必须来自 Core。
6. CLI 是能力的无 UI 验收面。检查、下载、校验、状态和取消必须在临时 fixture 中可回归；安装通过平台受限的 fake helper 或打包应用路径验收。
7. 不保存 GitHub Token，不使用用户 GitHub 凭据，不上传本机路径、文件内容、机器标识或更新历史。
8. 自动更新开启时允许后台下载并在退出或空闲时自动安装；自动更新关闭时不得静默安装；不允许降级；预发布只能通过显式 `preview` 通道（或预览构建的 `auto` 通道）选择，稳定构建不得隐式升级到预览版；不执行未固定来源的第三方更新包。

### 1.1 与现有 `updater.md` 的关系

现有 [Kite 更新架构](updater.md) 描述了历史设计，其中以下内容已被当前代码和本契约取代：

- Windows 当前发布资产是 `Kite-v<version>-windows-x64.zip`，不是独立 `Kite.exe`；安装助手从 ZIP 中提取 `Kite.exe` 与受管 sidecar。
- 当前 Core 先读取 GitHub Release API，失败后回退 Release 页面；主分支 `Cargo.toml` 版本只能作为诊断提示，不能决定“已是最新”。
- `updater_status`、取消、operation id、artifact identity、跨进程下载续传和安装日志恢复属于本契约新增要求。
- UI 不得继续拥有更新状态机或直接调用平台安装助手。

实现 PR 必须同步更新 `updater.md` 与能力迁移矩阵。P3.3 已注册六个能力、统一 operation/status/events/cancel、下载续传与 SHA-256、安装确认与 journal；双平台 UI 已迁移到 Core client，更新协调器仅保留调度、进度和用户意图状态。

## 2. 规范能力标识

| Capability id | 用户意图 | 网络 | 只读 | destructiveHint | idempotentHint | 产生 operation |
| --- | --- | --- | --- | --- | --- | --- |
| `updater_check` | 比较当前构建版本并选择当前发布通道的 Release 资产 | 是 | 是 | `false` | `true` | 否 |
| `updater_download` | 将指定 Release 资产下载到 Kite 所有更新缓存，并自动续传/校验 | 是 | 否 | `false` | `true` | 是 |
| `updater_verify` | 计算本地 artifact 的大小与 SHA-256，并与期望身份比较 | 否 | 是 | `false` | `true` | 是 |
| `updater_install` | 校验 artifact 后将安装事务交给当前平台助手并请求重启 | 否 | 否 | `true` | `false` | 是 |
| `updater_status` | 读取 operation、事件、阶段性结果、安装 journal 和恢复信息 | 否 | 是 | `false` | `true` | 否 |
| `updater_cancel` | 请求取消可取消的 updater operation | 否 | 否 | `false` | `true` | 否 |

补充规则：

- 不接受 `update_check`、`check_update`、`download_update`、`install_update`、`updater_resume` 等平行公共名称。
- `updater_check` 同步返回检查结果；网络等待由 `timeout_ms` 与 `ExecutionContext.deadline_unix_ms` 限制。检查通常不超过 30 秒，不单独创建 operation。
- `updater_download`、`updater_verify` 与 `updater_install` 都返回同一 `UpdaterOperationSnapshot` envelope，调用方必须使用 `operation_id` 查询状态。
- `updater_status` 同时是事件读取入口。不得新增 `updater_events`。
- `updater_cancel` 对 download/verify 的首次有效取消改变控制状态并返回 `changed=true`；重复取消或终态竞争返回当前快照和 `changed=false`。
- `updater_install` 只有 `ExecutionContext.confirmed=true` 且 `confirmed_version` 精确匹配 artifact 版本时才允许。UI 的“安装”按钮点击不能替代 Core 的确认字段。
- 不存在独立的 `updater_recover` capability。恢复是 download、verify、install 三类操作的状态语义，不是一个独立用户意图。第 8 节说明其理由和可恢复边界。

## 3. 版本、平台与 Release 资产选择

### 3.1 当前版本与最新版本

- 当前版本来自构建时写入的 `KITE_BUILD_VERSION`：发布包由 `KITE_RELEASE_TAG` 生成完整版本（例如 `0.6.99-preview.5`），普通开发构建回退到 `CARGO_PKG_VERSION`；必须是可解析的 SemVer。macOS 打包时自定义 `KiteBuildVersion` 保存完整版本，`CFBundleShortVersionString` 保持可发布的稳定数字版本。
- 发布通道由完整版本的预发布标识派生：无预发布段为 `stable`，带预发布段为 `preview`。预览构建使用 `channel=auto` 时同时接受更新版本的 preview 与 stable Release，稳定构建仍只接受 stable Release。
- Release tag 允许 `v` 或 `V` 前缀；输出统一规范化为小写 `v` 前缀。
- `version` 输出不包含 `v` 前缀，`release_tag` 输出包含 `v` 前缀。
- 仅当 `latest > current` 时 `update_available=true`。
- `latest == current` 返回 `up_to_date`。
- `latest < current` 返回 `current_newer`，不得提供降级下载或安装。
- `draft=true` 的 Release 一律拒绝。
- `stable` 通道拒绝 `prerelease=true` 或带预发布 SemVer 的 Release；`preview` 通道接受非草稿的 preview 与 stable Release，并按完整 SemVer 取最高版本。
- `channel=auto` 使用编译进程序的构建通道；调用方也可以显式传入 `stable` 或 `preview`。稳定构建不会因为自动检查而隐式进入预览通道。

### 3.2 平台目标

| `target` | 当前支持 | 资产匹配 | 安装方式 |
| --- | --- | --- | --- |
| `windows-x86_64` | Windows x64 | `Kite-v<version>-windows-x64.zip`，大小写不敏感 | 解压 ZIP，替换当前 `Kite.exe` 与受管 sidecar |
| `macos-aarch64` | macOS Apple Silicon | `Kite-v<version>-macOS-arm64.zip`，大小写不敏感 | 解压 ZIP，替换当前 `Kite.app` |
| `auto` | 由 Core 解析为当前主机目标 | 同上 | 同上 |

规则：

- Windows x86、Windows arm64、macOS x64、Linux 与其他平台返回 `updater_platform_unsupported`。
- target 由 Core 根据 `std::env::consts::OS` 与 `ARCH` 解析；UI/CLI 不得自行拼资产名。
- `updater_check` 可以显式检查非当前主机 target 以支持诊断，但输出 `runnable_on_host=false`，且 `updater_download` / `updater_install` 必须拒绝。
- 资产名必须是单个 basename，不含 `/`、`\`、NUL、前后空白、`.` 或 `..` 路径组件。
- 同一 Release 中缺少目标资产、存在多个匹配资产或资产名不匹配规范时，返回稳定错误，不得猜测。

### 3.3 Release 发现顺序

稳定通道检查顺序：

1. `GET https://api.github.com/repos/Nea541/Kite/releases/latest`。
2. 解析 Release JSON，限制 1 MiB，并验证 tag、稳定状态、平台资产与 `digest`。
3. API 不可用、限流或响应无效时，`GET https://github.com/Nea541/Kite/releases/latest`，只接受最终跳转中的稳定 SemVer tag。
4. 页面回退路径读取同一 tag 下的 `https://github.com/Nea541/Kite/releases/download/<tag>/SHA256SUMS.txt`。
5. 主分支 `Cargo.toml` 只能作为诊断提示，不能替代 Release 资产元数据或 SHA-256。

预览通道检查顺序：

1. `GET https://api.github.com/repos/Nea541/Kite/releases?per_page=30`，响应限制 4 MiB。
2. 过滤草稿；按完整 SemVer 降序排列；只选择包含当前 target 规范资产名的 Release。
3. 仅包含其他平台资产（例如 macOS-only）的 Release 必须跳过，不得阻塞 Windows 预览更新。
4. 同一版本存在多个匹配当前 target 的资产时返回 `updater_asset_ambiguous`。
5. 匿名 API 限流或不可用时回退 `https://github.com/Nea541/Kite/releases.atom`，从 feed 的 tag 逐个读取 `SHA256SUMS.txt` 与目标资产 HEAD 大小；输出 `source=release_feed_fallback`。

`source` 输出只允许：

- `release_api`
- `release_page_fallback`
- `release_feed_fallback`

页面回退只能生成 Release 名称、tag、URL、平台资产、大小（若可得）与 SHA-256；缺失的发布时间/说明必须返回 `null`/空字符串，不得伪造。

### 3.4 Artifact identity

每个可下载资产使用不可混淆的 `ArtifactRef`：

```json
{
  "artifact_id": "kite:stable:windows-x86_64:v0.6.94:sha256:9d1d67a1e6d4bf8f4cc7ca5b2e862bb9ab72e6dd2a1f0b59f76f7c2f01851a63",
  "release_tag": "v0.6.94",
  "version": "0.6.94",
  "channel": "stable",
  "target": "windows-x86_64",
  "asset_name": "Kite-v0.6.94-windows-x64.zip",
  "asset_url": "https://github.com/Nea541/Kite/releases/download/v0.6.94/Kite-v0.6.94-windows-x64.zip",
  "size": 157286400,
  "sha256": "9d1d67a1e6d4bf8f4cc7ca5b2e862bb9ab72e6dd2a1f0b59f76f7c2f01851a63",
  "release_bound": true
}
```

规则：

- `artifact_id` 由 `channel + target + release_tag + sha256` 确定；`channel` 为 `stable` 或 `preview`，同一字节、同一 Release、同一平台必须得到同一 id。
- `sha256` 必须是完整 64 位 ASCII hex，输出统一小写；不接受截断、Base64、大小写混合以外的格式变体。
- `size` 必须为正整数且不超过 256 MiB（`268435456` 字节）。
- `asset_url` 必须以 `https://github.com/Nea541/Kite/releases/download/<release_tag>/<asset_name>` 为规范前缀；历史 `https://github.com/wyz541/kite/releases/download/` 资产地址仅作为兼容前缀接受，且仍须匹配同一 Release tag 与 basename。
- URL 不得包含用户名、密码、query 或 fragment；重定向可到 GitHub 资产 CDN，但每一跳必须保持 HTTPS，最多 5 跳，跨源重定向不得携带 Cookie 或 Authorization。
- `_redirected` 响应只作为传输细节，不得改变原始 Release 来源或 artifact identity。
- `release_bound=true` 只允许来自 `updater_check` 的 Release API/页面回退结果或由 Core 验证的等价 fixture。`updater_install` 拒绝 `release_bound=false`。
- 不以 ETag、Last-Modified、Content-Length、文件名或下载 URL 作为最终 artifact 身份。

### 3.5 SHA-256 来源规则

优先级：

1. GitHub Release API 的资产 `digest`，格式 `sha256:<64hex>`。
2. 页面回退的 fixed-prefix `SHA256SUMS.txt`。

`SHA256SUMS.txt` 解析规则：

- 每行允许 `<64hex>  <asset-name>` 或 `<64hex> *<asset-name>`。
- 文件名按严格 basename 比较；Windows CI 可用大小写不敏感 fixture，但输出保留 Release 原名称。
- 同一资产名出现多次且 hash 不同，返回 `updater_checksum_ambiguous`。
- 少于 64 位、包含非 hex、缺失目标资产或格式无法解析，分别返回 `updater_checksum_invalid` 或 `updater_checksum_missing`。
- SHA-256 是完整性校验，不是代码签名证明。Windows Authenticode、macOS 公证/团队签名仍由发布流水线与操作系统负责；OS 拒绝启动时必须回滚并暴露 `updater_launch_failed`。

## 4. 网络、代理与隐私边界

### 4.1 固定来源

唯一允许的更新来源：

```text
https://api.github.com/repos/Nea541/Kite/releases/latest
https://github.com/Nea541/Kite/releases/latest
https://github.com/Nea541/Kite/releases/download/
https://raw.githubusercontent.com/Nea541/Kite/main/Cargo.toml  # 仅诊断提示
```

客户端不保存 GitHub Token，不发送 `Authorization`，不使用用户 GitHub Cookie，不访问任意用户提供 URL。Fixture、代理或 DNS 都不能改变 `Nea541/Kite` 这一事实源；`wyz541/kite` 只作为历史 GitHub 重定向兼容路径。

### 4.2 请求头与隐私

允许的请求头：

- `Accept: application/vnd.github+json`，仅 Release API。
- `X-GitHub-Api-Version: 2022-11-28`，仅 Release API。
- `Accept: application/octet-stream`，仅资产下载。
- `User-Agent: Kite/<current-version> (+https://github.com/Nea541/Kite)`。
- Range 下载所需的 `Range` 头。

禁止：

- GitHub/浏览器 Cookie、Authorization、Git credential、企业代理凭据回显。
- 当前工作目录、打开文件、收藏、搜索历史、设备名、用户名、安装 id、机器指纹。
- 自动检查/自动下载遥测。默认开启的自动更新只访问固定 Release 端点获取版本与资产元数据，并在需要时下载、校验；用户可在设置中关闭自动更新，关闭后仅手动检查或显式 CLI/MCP 调用联网。
- 把代理 URL、用户名、密码、完整底层 TLS/HTTP 错误、文件系统绝对路径写入用户可见错误。结构化错误只返回稳定 code、必要 basename、trace id、operation id。

日志可记录：

- 时间、版本、target、Release tag、artifact id、阶段、重试次数、HTTP 状态分类、校验结果。
- 不得记录代理凭据或完整响应正文。

### 4.3 代理

更新请求先使用可选的更新专用路线，再回退普通直连候选：

1. `download_route` 配置的 HTTPS 镜像前缀或 HTTP 代理。
2. 环境变量：`ALL_PROXY`、`all_proxy`、`HTTPS_PROXY`、`https_proxy`、`HTTP_PROXY`、`http_proxy`。
3. 平台系统代理。
4. 直连。

Windows 系统代理读取当前用户 Internet Settings 的 HTTP/HTTPS/SOCKS5；macOS 系统代理读取 `scutil --proxy` 中启用的 HTTPS/HTTP/SOCKS5。代理只改变传输路径，不改变 Release 主机白名单、artifact URL 规则或 SHA-256 校验。

`download_route` 只影响更新检查和下载。支持 `https://mirror.example.com/` 镜像前缀和 `host:port` HTTP 代理；`socks://`、非 HTTPS 前缀和其他无法识别的文本在设置页显示校验错误并按直连处理。配置路线失败或路线返回的内容未通过大小/SHA-256 校验时，自动回退 GitHub 直连，并把结果写入 `route_used`：`kind`、`host`、`fell_back`、`fallback_reason`。

### 4.4 超时、重试与大小

| 项 | 默认 | 上限 |
| --- | ---: | ---: |
| 连接超时 | 10 秒 | 30 秒 |
| 单次读/写空闲超时 | 60 秒 | 120 秒 |
| `updater_check.timeout_ms` | 30000 | 120000 |
| Release JSON | 1 MiB | 固定 |
| 主分支 manifest 诊断读取 | 128 KiB | 固定 |
| 更新资产 | 256 MiB | 固定，不提供公开放大参数 |
| 下载总尝试轮次 | 5 | 固定 |
| 重试退避 | 300/900/1800/3000 ms | 可测试注入 |

可重试：

- 连接失败、读中断、HTTP `403`、`408`、`425`、`429`、`500`、`502`、`503`、`504`。
- `403` 可重新解析 Release 资产地址一次，以获取新的重定向。
- Range 不被支持、`416`、Content-Range 不匹配时，丢弃当前 partial 元数据并从零重试。
- 普通 `4xx`（除上述）不在同轮重试。
- SHA-256/大小不匹配时删除 Kite-owned partial，返回完整性错误；不得把错误字节安装。

## 5. Operation 模型

### 5.1 状态

| state | 含义 | 终态 |
| --- | --- | --- |
| `queued` | 已受理，尚未开始 | 否 |
| `running` | 正在下载、校验、准备或安装 | 否 |
| `cancelling` | 已收到取消请求，等待安全检查点 | 否 |
| `succeeded` | 操作完成且结果可验证 | 是 |
| `failed` | 操作失败 | 是 |
| `cancelled` | 在安全点取消完成 | 是 |
| `timed_out` | 超过 operation timeout | 是 |
| `handed_off` | 安装已交给平台助手，最终安装结果由 helper journal/下一次启动验证 | 是，仅 `updater_install` |

`handed_off` 不能报告为“安装已成功”。成功安装必须在后续 journal 中看到 `launch_succeeded`，或下一次启动的版本/二进制/应用包校验通过。

### 5.2 阶段

| phase | `updater_download` | `updater_verify` | `updater_install` |
| --- | --- | --- | --- |
| `preparing` | 创建缓存目录、检查 artifact | 打开 artifact、准备 hash | 校验 artifact/target/writability |
| `connecting` | 选择代理并建立请求 | 不适用 | 不适用 |
| `downloading` | 流式写入 `.part` | 不适用 | 不适用 |
| `verifying` | 校验大小和 SHA-256 | 流式计算 SHA-256 | 安装前再次校验 |
| `staging` | 完成并 rename 最终 artifact | 不适用 | 解压/准备 staging、写 install journal |
| `waiting_for_exit` | 不适用 | 不适用 | 启动 helper，等待原进程退出 |
| `replacing` | 不适用 | 不适用 | helper 备份旧文件并安装新文件 |
| `launching` | 不适用 | 不适用 | helper 启动新版本并验证进程存活 |
| `rolling_back` | 不适用 | 不适用 | helper 恢复备份 |
| `cleanup` | 清理 `.part.meta`、旧尝试 | 清理 operation 临时状态 | 清理 staging/backup 或记录 residual |
| `completed` | 终态成功 | 终态成功 | helper 已交接或 journal 已成功 |

UI 只能按 `state + phase + progress` 显示，不得为每个 capability 再实现一套阶段推进逻辑。

### 5.3 通用 snapshot

`updater_download`、`updater_verify`、`updater_install` 的开始、`updater_status` 和 `updater_cancel` 都使用同一 envelope：

```json
{
  "operation": {
    "operation_id": "uop_01JABCDEF0123456789012345",
    "tool": "updater_download",
    "state": "running",
    "phase": "downloading",
    "trace_id": "kite-update-001",
    "created_at_unix_ms": 1764552000000,
    "started_at_unix_ms": 1764552000020,
    "updated_at_unix_ms": 1764552004200,
    "finished_at_unix_ms": null,
    "cancel_requested": false,
    "artifact": {
      "artifact_id": "kite:stable:windows-x86_64:v0.6.94:sha256:9d1d67a1e6d4bf8f4cc7ca5b2e862bb9ab72e6dd2a1f0b59f76f7c2f01851a63",
      "release_tag": "v0.6.94",
      "version": "0.6.94",
      "channel": "stable",
      "target": "windows-x86_64",
      "asset_name": "Kite-v0.6.94-windows-x64.zip",
      "asset_url": "https://github.com/Nea541/Kite/releases/download/v0.6.94/Kite-v0.6.94-windows-x64.zip",
      "size": 157286400,
      "sha256": "9d1d67a1e6d4bf8f4cc7ca5b2e862bb9ab72e6dd2a1f0b59f76f7c2f01851a63",
      "release_bound": true
    },
    "progress": {
      "unit": "bytes",
      "completed": 1048576,
      "total": 157286400,
      "current_step": "download",
      "indeterminate": false
    },
    "partial": {
      "artifact_path": "C:/Users/example/AppData/Local/Kite/updates/0.6.94/Kite-v0.6.94-windows-x64.zip.part",
      "verified": false,
      "resumed_from_bytes": 0,
      "handed_off": false,
      "helper_pid": null,
      "helper_log_path": null,
      "install_journal_path": null,
      "residual_paths": []
    },
    "result": null,
    "error": null,
    "warnings": [],
    "recovery": {
      "kind": "resume",
      "safe_to_retry": true,
      "resume_supported": true,
      "resume_offset": 1048576,
      "artifact_path": "C:/Users/example/AppData/Local/Kite/updates/0.6.94/Kite-v0.6.94-windows-x64.zip.part",
      "install_journal_path": null,
      "guidance": "Re-run updater_download with the same artifact to resume from the recorded partial metadata."
    }
  },
  "events": [],
  "next_event_seq": 6,
  "events_truncated": false
}
```

字段规则：

- `operation_id` 使用 `uop_` 前缀，在当前 Core 进程内唯一；install journal 中持久化的 id 可在重启后由 `updater_status` 读取。
- `artifact` 在输入校验通过后必须回显 Core 规范化后的对象，不只回显调用方字符串。
- `progress.completed` / `total` 单调不减；`total` 未知时返回 `null` 且 `indeterminate=true`。
- `progress.unit` 只允许 `bytes`、`steps`。
- `partial` 只用于诊断/恢复，不等于成功结果。
- `CoreResult.recovery_point` 在三个长操作中填 `operation_id`。
- `CoreResult.changed`：download 受理并创建缓存写入意图时为 `true`；verify 永远为 `false`；install 在 helper 交接成功时为 `true`；status 永远为 `false`；取消首次受理为 `true`，否则 `false`。

### 5.4 事件

事件是增量观察面，snapshot 是权威事实源。`seq` 从 1 开始，在同一 operation 内严格递增。

| event type | 作用 | 必带字段 |
| --- | --- | --- |
| `started` | operation 开始 | `seq`, `at_unix_ms` |
| `phase_changed` | 进入新 phase | `phase` |
| `progress` | 合并后的进度更新 | `phase`, `progress` |
| `warning` | 可继续但需暴露的问题 | `code`, `details` |
| `cancellation_requested` | 取消已受理 | 无 |
| `artifact_verified` | 大小与 SHA-256 通过 | `artifact` |
| `helper_started` | 平台安装助手已启动 | `helper_pid`, `install_journal_path` |
| `rollback_started` | helper 开始回滚 | `reason` |
| `rollback_completed` | helper 回滚结果 | `success` |
| `completed` | 终态成功/交接 | `result` |
| `failed` | 失败终态 | `error` |
| `cancelled` | 取消终态 | `partial` |
| `timed_out` | 超时终态 | `error`, `partial` |

事件合并规则：

- `progress` 最多每 100 ms 合并一次。
- 开始、phase 改变、warning、artifact 校验、helper 交接、取消和终态立即记录。
- 至少保留最近 1024 条事件和全部终态事件；裁剪时 `events_truncated=true`。
- `updater_status(after_event_seq)` 返回更大的事件和 `next_event_seq`。

### 5.5 取消

- `updater_download`：在连接前后、每个读取 chunk 后、写入前后检查取消。取消保留已 flush 的 `.part` 与匹配的 `.part.meta.json`，状态为 `cancelled`，`recovery.kind=resume`。
- `updater_verify`：在 hash chunk 之间检查取消；artifact 不变，状态为 `cancelled`。
- `updater_install`：只能在 helper 交接前取消。一旦 `phase` 进入 `waiting_for_exit` 或返回 `handed_off`，`updater_cancel` 返回成功快照但 `cancel_result=not_cancellable`，不得声称已终止助手。
- 系统调用内部不可中断的部分在调用返回后观察取消；不得强杀线程。
- 终态竞争以实际提交边界为准：helper 已启动则 install 不能回退为 `cancelled`；download 已 rename 且验证通过则不能报告 `cancelled`。

`updater_cancel` 额外输出：

```json
{
  "cancel_result": "requested",
  "already_terminal": false
}
```

`cancel_result` 只允许：

- `requested`
- `already_cancelling`
- `already_terminal`
- `not_cancellable`

### 5.6 超时

| 能力 | `operation_timeout_ms` 默认 | 上限 |
| --- | ---: | ---: |
| `updater_download` | 1800000（30 分钟） | 21600000（6 小时） |
| `updater_verify` | 300000（5 分钟） | 1800000（30 分钟） |
| `updater_install` | 600000（10 分钟） | 3600000（1 小时） |
| `wait_ms` | 0 | 30000 |

- Operation timeout 到期后设置取消标志，进入 `timed_out`，错误码 `updater_timeout`。
- `ExecutionContext.deadline_unix_ms` 只限制本次 RPC/等待。operation 已创建时，错误 `details` 必须包含 `operation_id` 与当前 snapshot。
- `wait_ms` 超时不是错误，返回当前运行中 snapshot。

## 6. Capability Schema

所有输入 Schema 都是封闭 object，`additionalProperties=false`。字段使用 `snake_case`；时间使用 Unix 毫秒；路径必须为 UTF-8。Core 负责重新解析和校验所有 caller 提供的 artifact 字段，不能因为字段来自 UI 或 CLI 就信任。

### 6.1 `updater_check`

用户意图：比较当前完整构建版本与固定 Kite Release 通道（`auto`、`stable` 或 `preview`），并返回当前 target 的 artifact 选择。

输入：

```json
{
  "type": "object",
  "additionalProperties": false,
  "properties": {
    "schema_version": {
      "type": "integer",
      "const": 1,
      "default": 1
    },
    "channel": {
      "type": "string",
      "enum": ["auto", "stable", "preview"],
      "default": "auto"
    },
    "download_route": {
      "type": "string",
      "default": "",
      "description": "Optional updater-only HTTPS mirror prefix or HTTP proxy host:port."
    },
    "target": {
      "type": "string",
      "enum": ["auto", "windows-x86_64", "macos-aarch64"],
      "default": "auto"
    },
    "timeout_ms": {
      "type": "integer",
      "minimum": 1000,
      "maximum": 120000,
      "default": 30000
    },
    "include_release_notes": {
      "type": "boolean",
      "default": true
    }
  }
}
```

成功 `CoreResult.data`：

```json
{
  "schema_version": 1,
  "checked_at_unix_ms": 1764552000000,
  "current": {
    "version": "0.6.93",
    "target": "windows-x86_64",
    "platform": "windows",
    "arch": "x86_64"
  },
  "channel": "stable",
  "source": "release_api",
  "route_used": null,
  "latest": {
    "version": "0.6.94",
    "release_tag": "v0.6.94",
    "release_name": "Kite v0.6.94",
    "release_url": "https://github.com/Nea541/Kite/releases/tag/v0.6.94",
    "published_at": "2026-11-30T10:00:00Z",
    "release_notes": "## Highlights\n- Faster directory loading.\n"
  },
  "update_available": true,
  "reason": "newer",
  "runnable_on_host": true,
  "artifact": {
    "artifact_id": "kite:stable:windows-x86_64:v0.6.94:sha256:9d1d67a1e6d4bf8f4cc7ca5b2e862bb9ab72e6dd2a1f0b59f76f7c2f01851a63",
    "release_tag": "v0.6.94",
    "version": "0.6.94",
    "channel": "stable",
    "target": "windows-x86_64",
    "asset_name": "Kite-v0.6.94-windows-x64.zip",
    "asset_url": "https://github.com/Nea541/Kite/releases/download/v0.6.94/Kite-v0.6.94-windows-x64.zip",
    "size": 157286400,
    "sha256": "9d1d67a1e6d4bf8f4cc7ca5b2e862bb9ab72e6dd2a1f0b59f76f7c2f01851a63",
    "release_bound": true
  },
  "install_support": {
    "supported": true,
    "method": "windows_zip_replace",
    "requires_restart": true,
    "requires_confirmation": true,
    "target_path": "C:/Users/example/AppData/Local/Kite/Kite.exe",
    "target_writable": true
  },
  "warnings": []
}
```

字段规则：

- `reason` 只允许 `newer`、`up_to_date`、`current_newer`。
- `up_to_date` / `current_newer` 时 `artifact=null`，不发生资产下载请求。
- `source=release_page_fallback` 时 `published_at` 可为 `null`，`release_notes` 可为空。
- `include_release_notes=false` 时释放 notes 字段为空字符串，不因 notes 解析失败而否定整个 Release。
- `install_support.target_writable` 是只读预检提示；最终写入权限仍必须在 `updater_install` 重新验证。不能为了探测权限创建并不清理的持久标记文件。
- 检查产生的 `install_support` 只描述平台方法与目标，不是 installation success 或 rollback success 的证据。
- `CoreResult.changed=false`，`idempotent_replay=false`；`readOnlyHint=true`，`openWorldHint=true`。

### 6.2 `updater_download`

用户意图：将 `updater_check` 返回的 artifact 下载到 Kite 所有更新缓存，支持断点续传，并在完成时强校验大小和 SHA-256。

输入：

```json
{
  "type": "object",
  "additionalProperties": false,
  "required": ["artifact"],
  "properties": {
    "schema_version": {
      "type": "integer",
      "const": 1,
      "default": 1
    },
    "artifact": {
      "type": "object",
      "additionalProperties": false,
      "required": [
        "artifact_id",
        "release_tag",
        "version",
        "channel",
        "target",
        "asset_name",
        "asset_url",
        "size",
        "sha256",
        "release_bound"
      ],
      "properties": {
        "artifact_id": { "type": "string", "minLength": 1 },
        "release_tag": { "type": "string", "pattern": "^[vV][0-9]+\\.[0-9]+\\.[0-9]+(?:[-+].*)?$" },
        "version": { "type": "string", "minLength": 1 },
        "channel": { "type": "string", "enum": ["stable", "preview"] },
        "target": { "type": "string", "enum": ["windows-x86_64", "macos-aarch64"] },
        "asset_name": { "type": "string", "minLength": 1 },
        "asset_url": { "type": "string", "pattern": "^https://github\\.com/(?:Nea541/Kite|wyz541/kite)/releases/download/" },
        "size": { "type": "integer", "minimum": 1, "maximum": 268435456 },
        "sha256": { "type": "string", "pattern": "^[0-9a-fA-F]{64}$" },
        "release_bound": { "type": "boolean", "const": true }
      }
    },
    "download_route": {
      "type": "string",
      "default": "",
      "description": "Optional updater-only HTTPS mirror prefix or HTTP proxy host:port."
    },
    "resume_policy": {
      "type": "string",
      "enum": ["auto", "restart"],
      "default": "auto"
    },
    "wait_ms": {
      "type": "integer",
      "minimum": 0,
      "maximum": 30000,
      "default": 0
    },
    "operation_timeout_ms": {
      "type": "integer",
      "minimum": 1,
      "maximum": 21600000,
      "default": 1800000
    }
  }
}
```

语义：

- Core 必须重新检查 artifact target 是否等于当前主机、SemVer 是否高于当前版本、asset name/URL 是否符合固定 Release 规则、size/hash 是否合法。
- `release_bound=false`、非 Kite URL、target 不匹配、版本不高于当前版本、重复/歧义资产一律在创建 download operation 前失败。
- 最终缓存目录由 Core 选择，不能由公开输入指定，以防覆盖用户文件：

```text
<app_data>/Kite/updates/<version>/<asset_name>
<app_data>/Kite/updates/<version>/<asset_name>.part
<app_data>/Kite/updates/<version>/<asset_name>.part.meta.json
```

- `resume_policy=auto`：partial metadata 与 artifact identity 完全匹配时从 offset 续传；否则只删除同一 artifact 的 Kite-owned partial 并从零开始。
- `resume_policy=restart`：丢弃同一 artifact 的 partial 元数据并从头下载。
- 如果最终 artifact 已存在、大小正确且 SHA-256 通过，返回 `state=succeeded`、`result.reused_existing=true`，不重新下载；此时 `CoreResult.changed=false`。
- 下载结束必须先 flush + `sync_all`，再校验大小和 SHA-256，最后原子 rename 为最终文件。失败/取消不得留下可被误认为正式 artifact 的文件。
- 最终 artifact 的 `asset_sha256` 校验失败时，删除 partial 和最终临时产物；返回 `updater_checksum_mismatch`，不得在 warning 中继续。
- `.part.meta.json` 是恢复元数据，不是可信 Release 元数据。它只保存：

```json
{
  "schema_version": 1,
  "artifact_id": "kite:stable:windows-x86_64:v0.6.94:sha256:9d1d67a1e6d4bf8f4cc7ca5b2e862bb9ab72e6dd2a1f0b59f76f7c2f01851a63",
  "release_tag": "v0.6.94",
  "target": "windows-x86_64",
  "asset_name": "Kite-v0.6.94-windows-x64.zip",
  "expected_size": 157286400,
  "expected_sha256": "9d1d67a1e6d4bf8f4cc7ca5b2e862bb9ab72e6dd2a1f0b59f76f7c2f01851a63",
  "etag": "\"fixture-etag\"",
  "last_modified": "Wed, 30 Nov 2026 10:00:00 GMT",
  "downloaded_bytes": 1048576
}
```

- Range 请求使用 `bytes=<offset>-`。只有响应为 `206` 且 `Content-Range` 起点精确等于 offset 时才能 append；`200` 必须从零重写。
- 如果服务器返回的 `ETag` / `Last-Modified` 与 meta 不同，可保留 offset 但必须在完成时重新 SHA-256；实现不得用远端头替代最终校验。
- 终态成功 `result`：

```json
{
  "artifact": {
    "artifact_id": "kite:stable:windows-x86_64:v0.6.94:sha256:9d1d67a1e6d4bf8f4cc7ca5b2e862bb9ab72e6dd2a1f0b59f76f7c2f01851a63",
    "release_tag": "v0.6.94",
    "version": "0.6.94",
    "channel": "stable",
    "target": "windows-x86_64",
    "asset_name": "Kite-v0.6.94-windows-x64.zip",
    "asset_url": "https://github.com/Nea541/Kite/releases/download/v0.6.94/Kite-v0.6.94-windows-x64.zip",
    "size": 157286400,
    "sha256": "9d1d67a1e6d4bf8f4cc7ca5b2e862bb9ab72e6dd2a1f0b59f76f7c2f01851a63",
    "release_bound": true
  },
  "artifact_path": "C:/Users/example/AppData/Local/Kite/updates/0.6.94/Kite-v0.6.94-windows-x64.zip",
  "verified": true,
  "reused_existing": false,
  "downloaded_bytes": 157286400,
  "resumed_from_bytes": 1048576
}
```

### 6.3 `updater_verify`

用户意图：对本地 artifact 计算大小和 SHA-256，并与 Release-bound 或显式本地期望身份比较。

输入：

```json
{
  "type": "object",
  "additionalProperties": false,
  "required": ["artifact_path", "expected"],
  "properties": {
    "schema_version": {
      "type": "integer",
      "const": 1,
      "default": 1
    },
    "artifact_path": { "type": "string", "minLength": 1 },
    "expected": {
      "type": "object",
      "additionalProperties": false,
      "required": ["asset_name", "size", "sha256", "release_bound"],
      "properties": {
        "artifact_id": { "type": ["string", "null"] },
        "release_tag": { "type": ["string", "null"] },
        "version": { "type": ["string", "null"] },
        "channel": { "type": ["string", "null"], "enum": ["stable", "preview", null] },
        "target": { "type": "string", "enum": ["windows-x86_64", "macos-aarch64"] },
        "asset_name": { "type": "string", "minLength": 1 },
        "asset_url": { "type": ["string", "null"] },
        "size": { "type": "integer", "minimum": 1, "maximum": 268435456 },
        "sha256": { "type": "string", "pattern": "^[0-9a-fA-F]{64}$" },
        "release_bound": { "type": "boolean" }
      }
    },
    "wait_ms": {
      "type": "integer",
      "minimum": 0,
      "maximum": 30000,
      "default": 0
    },
    "operation_timeout_ms": {
      "type": "integer",
      "minimum": 1,
      "maximum": 1800000,
      "default": 300000
    }
  }
}
```

语义：

- `artifact_path` 必须是普通文件；符号链接、设备文件、目录和不可读路径在创建 operation 前或 `preparing` 中失败。
- `expected.release_bound=true` 时必须带完整 `artifact_id`、`release_tag`、`version`、`channel`、`target`、`asset_url`，并重新执行固定源与 asset name 校验。
- `release_bound=false` 只用于本地完整性校验；结果 `identity_scope=local`，不能传给 `updater_install`。
- verify 不修改 artifact，不自动删除文件；取消或超时只停止 hash。
- 成功终态 `result`：

```json
{
  "artifact_path": "C:/Users/example/AppData/Local/Kite/updates/0.6.94/Kite-v0.6.94-windows-x64.zip",
  "identity_scope": "release",
  "artifact_id": "kite:stable:windows-x86_64:v0.6.94:sha256:9d1d67a1e6d4bf8f4cc7ca5b2e862bb9ab72e6dd2a1f0b59f76f7c2f01851a63",
  "asset_name": "Kite-v0.6.94-windows-x64.zip",
  "size": 157286400,
  "sha256": "9d1d67a1e6d4bf8f4cc7ca5b2e862bb9ab72e6dd2a1f0b59f76f7c2f01851a63",
  "expected_sha256": "9d1d67a1e6d4bf8f4cc7ca5b2e862bb9ab72e6dd2a1f0b59f76f7c2f01851a63",
  "size_matches": true,
  "sha256_matches": true,
  "verified": true,
  "duration_ms": 812
}
```

- 大小不匹配返回 `updater_size_mismatch`；SHA-256 不匹配返回 `updater_checksum_mismatch`，且 result 不标记 verified。
- `CoreResult.changed=false`，因为 verify 是 readOnly capability；operation registry 的创建不属于业务数据变更。

### 6.4 `updater_status`

输入：

```json
{
  "type": "object",
  "additionalProperties": false,
  "required": ["operation_id"],
  "properties": {
    "schema_version": {
      "type": "integer",
      "const": 1,
      "default": 1
    },
    "operation_id": { "type": "string", "minLength": 1 },
    "after_event_seq": { "type": "integer", "minimum": 0, "default": 0 },
    "wait_ms": { "type": "integer", "minimum": 0, "maximum": 30000, "default": 0 },
    "include_events": { "type": "boolean", "default": true }
  }
}
```

语义：

- 返回第 5.3 节 envelope。
- `wait_ms=0` 立即返回；大于 0 时最多等待终态或时间耗尽。
- 查询已失败/超时的 operation 本身仍成功，业务错误位于 `operation.error`。脚本据此区分“查询成功但更新失败”。
- 非 install operation 超出当前进程保留期返回 `updater_operation_not_found`。
- `updater_install` 的 `operation_id` 若存在于持久 install journal，可从 journal 重建只读 snapshot；不存在于 registry 且无 journal 时才返回 `updater_operation_not_found`。
- 该能力只读、幂等，可在 `kite-cli --read-only` 与 MCP `--read-only` 调用。

### 6.5 `updater_cancel`

输入：

```json
{
  "type": "object",
  "additionalProperties": false,
  "required": ["operation_id"],
  "properties": {
    "schema_version": {
      "type": "integer",
      "const": 1,
      "default": 1
    },
    "operation_id": { "type": "string", "minLength": 1 },
    "reason": { "type": "string", "maxLength": 1024 },
    "wait_ms": { "type": "integer", "minimum": 0, "maximum": 30000, "default": 5000 }
  }
}
```

语义：

- 首次有效取消设置 `cancel_requested=true`，在安全点停止。
- 已终态或已交接返回当前 snapshot，`already_terminal=true`，不制造新终态。
- 已交接 install 返回 `cancel_result=not_cancellable`；这是“取消未生效但查询成功”，不是 fake cancellation。
- 该能力不是只读能力；`kite-cli --read-only` 与 MCP `--read-only` 必须拒绝。

## 7. `updater_install`、确认与平台助手

### 7.1 输入 Schema

```json
{
  "type": "object",
  "additionalProperties": false,
  "required": ["artifact_path", "artifact", "confirmed_version", "restart"],
  "properties": {
    "schema_version": {
      "type": "integer",
      "const": 1,
      "default": 1
    },
    "artifact_path": { "type": "string", "minLength": 1 },
    "artifact": {
      "type": "object",
      "additionalProperties": false,
      "required": [
        "artifact_id",
        "release_tag",
        "version",
        "channel",
        "target",
        "asset_name",
        "asset_url",
        "size",
        "sha256",
        "release_bound"
      ],
      "properties": {
        "artifact_id": { "type": "string", "minLength": 1 },
        "release_tag": { "type": "string", "minLength": 1 },
        "version": { "type": "string", "minLength": 1 },
        "channel": { "type": "string", "enum": ["stable", "preview"] },
        "target": { "type": "string", "enum": ["windows-x86_64", "macos-aarch64"] },
        "asset_name": { "type": "string", "minLength": 1 },
        "asset_url": { "type": "string", "minLength": 1 },
        "size": { "type": "integer", "minimum": 1, "maximum": 268435456 },
        "sha256": { "type": "string", "pattern": "^[0-9a-fA-F]{64}$" },
        "release_bound": { "type": "boolean", "const": true }
      }
    },
    "confirmed_version": {
      "type": "string",
      "minLength": 1,
      "description": "必须是用户在确认界面看到的 artifact.version；不匹配时拒绝安装。"
    },
    "restart": {
      "type": "boolean",
      "const": true
    },
    "wait_for_handoff_ms": {
      "type": "integer",
      "minimum": 0,
      "maximum": 30000,
      "default": 10000
    },
    "operation_timeout_ms": {
      "type": "integer",
      "minimum": 1,
      "maximum": 3600000,
      "default": 600000
    }
  }
}
```

`updater_install` 必须同时满足：

1. `ExecutionContext.confirmed=true`。
2. `artifact.release_bound=true`。
3. `confirmed_version == artifact.version`。
4. `restart=true`；v1 不支持“安装但不重启”。
5. 当前进程确实处于可自动更新的 packaged Kite 上下文，或测试 fixture 显式注入 fake helper。
6. artifact 路径是普通文件，当前大小和 SHA-256 与 artifact 完全一致。
7. target 与当前平台、当前版本、安装目录和文件类型一致。

缺少 Core 确认返回 `confirmation_required`；版本不一致返回 `confirmation_mismatch`；`release_bound=false` 返回 `updater_release_binding_required`。

### 7.2 安装前预检

Core 必须在启动 helper 前完成：

- 重新计算 artifact 大小和 SHA-256；不信任上一次 verify 的缓存结果。
- 拒绝目标路径符号链接/junction、reparse point、非预期 bundle、不可写目录、磁盘空间不足和不可创建挂锁/事务 journal。
- 校验 target version 必须低于 artifact version。
- 校验安装后不会降级，不会覆盖不同 bundle identifier 的应用，不会把更新写到临时目录或测试路径。
- 校验相同 operation/artifact 没有正在运行的 helper；存在残留事务时先按恢复规则处理或返回 `updater_install_recovery_required`。
- 在 Windows 上校验 `Kite.exe` 与受管 sidecar 的目标目录可写，但不能提前永久修改旧文件。
- 在 macOS 上校验 `.app` bundle、`CFBundleIdentifier=com.wyz541.kite` 和父目录可写。

### 7.3 包结构校验

Windows artifact 是 ZIP：

- 必须包含 `Kite.exe`。
- 允许的受管顶层文件：`Kite.exe`、`kensaku-cli.exe`、`kensaku-daemon.exe`、`KENSAKU_LICENSE`、`kensaku-backend.md`。
- 当前实现要求 `kite.exe`、`kensaku-cli.exe`、`kensaku-daemon.exe` 存在；契约要求缺失必需 sidecar 时在 install 前失败，而不是 helper 内崩溃。
- 拒绝绝对路径、`..`、NUL、重复路径、大小写/Unicode 归一化碰撞、符号链接、junction、设备文件和越界目录。
- helper 只复制受管文件，不执行包内脚本、DLL 搜索路径或任意可执行文件。

macOS artifact 是 ZIP：

- 必须包含 `Kite.app/Contents/Info.plist` 与可执行 `Kite.app/Contents/MacOS/Kite`。
- `CFBundleIdentifier` 必须为 `com.wyz541.kite`。
- `CFBundleShortVersionString` 与 `CFBundleVersion` 必须等于 artifact.version。
- 拒绝绝对路径、`..`、重复路径、符号链接逃逸、异常 bundle 嵌套与包内脚本执行。
- 首版只允许从 ZIP 解出的单顶层 `Kite.app`，不接受 DMG、PKG、裸二进制或增量 patch。

### 7.4 显式确认语义

`updater_install` 是 destructive capability。确认必须绑定具体版本，而不是只绑定“安装”按钮：

- UI 必须展示 `current version → artifact.version`、平台、artifact size、release 来源和“将退出并重启 Kite”。
- `confirmed_version` 必须等于 UI 显示且 artifact 中的版本。
- `ExecutionContext.confirmed=true` 是 Core 权限字段，不能由 `--read-only`、MCP 客户端或 UI 的普通点击自动注入。
- CLI 必须显式使用 `--confirm` 并传 `--confirmed-version`。
- MCP 必须在 `_meta.confirmed=true` 且 arguments 带同一 `confirmed_version`。
- 如果 artifact 在确认后变化，install 必须返回 `updater_artifact_changed`，不得用新字节替换用户确认的版本。

### 7.5 平台助手边界

助手是 backend，不是 capability 事实源。核心分工：

- Core：版本/资产选择、artifact 身份、SHA-256、预检、安装 journal、operation/event、错误映射和 helper 参数生成。
- Helper：等待目标 Kite 退出，创建 staging/backup，解压受管内容，原子替换，验证已安装字节，启动新版本，回滚，写 helper log 与 journal。
- UI：显示确认，调用 `updater_install`，在返回 `handed_off` 后退出/允许 helper 继续；不自行判断备份、解压、版本或回滚。
- Helper 不得联网、检查 Release、比较版本、读取用户文件、选择 artifact、生成下载 URL 或修改 SHA-256 期望值。

Helper 调用参数必须使用进程参数数组，不经过 shell 字符串拼接：

```text
--operation-id <uop_...>
--parent-pid <pid>
--artifact <absolute-path>
--expected-sha256 <64hex>
--expected-version <semver>
--target <absolute-target>
--journal <absolute-kite-owned-journal>
--log <absolute-kite-owned-log>
```

Windows helper 可以沿用现有隐藏 PowerShell 方案，但必须：

- 使用 UTF-8 BOM 或明确的 UTF-8 编码写入 `.ps1`。
- 使用 `-NoProfile -NonInteractive -WindowStyle Hidden`，不依赖用户 shell profile。
- 使用 .NET SHA-256 API，不依赖 `Get-FileHash` 模块。
- 使用兼容的 ZIP API，不依赖可能缺失的 PowerShell 参数重载。
- 先校验 artifact hash，再备份、替换、验证目标文件 hash、启动新 EXE；任一阶段失败恢复旧文件并以 journal 记录。
- 只结束当前 Kite 同名进程与目标目录内的 Kensaku sidecar，不能泛杀其他程序。
- 使用 `Kite.exe.old`/事务目录的兼容文件锁重试，不删除用户无关文件。

macOS helper 可以沿用 Bash/`ditto` 方案，但必须：

- 等待当前 PID 退出。
- 以固定路径调用 `/usr/bin/ditto`，不经过用户 PATH。
- 解压到 Kite-owned staging，校验 artifact hash 与目标 `.app` 版本/identifier。
- 备份旧 `Kite.app`，移入新 bundle，`open` 新 bundle 并验证进程存活。
- 失败时恢复旧 bundle 并记录 rollback 结果。
- 只删除 Kite-owned staging/backup/artifact；不得删除用户目录。

Helper log 路径：

- Windows：`%LOCALAPPDATA%\Kite\updates\update.log`
- macOS：`~/Library/Application Support/Kite/updates/update.log`

具体日志可以追加写入，但错误结构、state、phase 和 rollback 事实必须写入结构化 journal，不能只存在于自由文本日志。

### 7.6 Install journal

每个助手安装事务写一个持久 journal，例如：

```json
{
  "schema_version": 1,
  "operation_id": "uop_01JABCDEF0123456789012345",
  "artifact_id": "kite:stable:windows-x86_64:v0.6.94:sha256:9d1d67a1e6d4bf8f4cc7ca5b2e862bb9ab72e6dd2a1f0b59f76f7c2f01851a63",
  "artifact_sha256": "9d1d67a1e6d4bf8f4cc7ca5b2e862bb9ab72e6dd2a1f0b59f76f7c2f01851a63",
  "version": "0.6.94",
  "target": "windows-x86_64",
  "target_path": "C:/Users/example/AppData/Local/Kite/Kite.exe",
  "helper_pid": 4242,
  "state": "helper_started",
  "phase": "waiting_for_exit",
  "backup_path": "C:/Users/example/AppData/Local/Kite/updates/backup-...",
  "staging_path": "C:/Users/example/AppData/Local/Kite/updates/staging-...",
  "rollback_attempted": false,
  "rollback_succeeded": null,
  "started_at_unix_ms": 1764552010000,
  "updated_at_unix_ms": 1764552010000,
  "launch_succeeded": false,
  "error": null
}
```

Journal state 只允许：

- `preparing`
- `verified`
- `helper_started`
- `waiting_for_exit`
- `backed_up`
- `installing`
- `installed`
- `launching`
- `launch_succeeded`
- `rolling_back`
- `rollback_succeeded`
- `failed`
- `cleanup`

规则：

- journal 必须原子写入：写临时文件、flush、rename，不能出现半 JSON。
- 更新 journal 的每一步必须 fsync；崩溃后以最后完整 journal 加实际文件状态为准。
- `updater_status` 在 process registry 不存在时可读取同 `operation_id` 的 journal，映射为只读 snapshot；不能把 journal 当作可继续执行的 worker。
- `handed_off` 只表示 helper 已启动。最终 `succeeded` 至少需要 journal `launch_succeeded` 或下一次启动的版本/二进制/应用包检查。
- helper 启动失败且旧版本仍在时返回 `updater_helper_start_failed`；旧版本已替换且启动失败时返回 `updater_launch_failed`，并记录 rollback 结果。

### 7.7 成功与交接结果

`updater_install` 在 helper 已接受控制权后返回：

```json
{
  "operation": {
    "operation_id": "uop_01JABCDEF0123456789012345",
    "tool": "updater_install",
    "state": "handed_off",
    "phase": "waiting_for_exit",
    "artifact": {},
    "progress": {
      "unit": "steps",
      "completed": 4,
      "total": 6,
      "current_step": "waiting_for_exit",
      "indeterminate": false
    },
    "partial": {
      "artifact_path": "C:/Users/example/AppData/Local/Kite/updates/0.6.94/Kite-v0.6.94-windows-x64.zip",
      "verified": true,
      "handed_off": true,
      "helper_pid": 4242,
      "helper_log_path": "C:/Users/example/AppData/Local/Kite/updates/update.log",
      "install_journal_path": "C:/Users/example/AppData/Local/Kite/updates/install-uop_01JABCDEF0123456789012345.json",
      "residual_paths": []
    },
    "result": {
      "artifact_id": "kite:stable:windows-x86_64:v0.6.94:sha256:9d1d67a1e6d4bf8f4cc7ca5b2e862bb9ab72e6dd2a1f0b59f76f7c2f01851a63",
      "from_version": "0.6.93",
      "to_version": "0.6.94",
      "target_path": "C:/Users/example/AppData/Local/Kite/Kite.exe",
      "helper_started": true,
      "restart_expected": true,
      "install_verified": false
    },
    "error": null,
    "warnings": [],
    "recovery": {
      "kind": "verify_on_next_launch",
      "safe_to_retry": false,
      "resume_supported": false,
      "resume_offset": null,
      "artifact_path": "C:/Users/example/AppData/Local/Kite/updates/0.6.94/Kite-v0.6.94-windows-x64.zip",
      "install_journal_path": "C:/Users/example/AppData/Local/Kite/updates/install-uop_01JABCDEF0123456789012345.json",
      "guidance": "The platform helper now owns the replacement transaction. Reopen the journal on next launch or query updater_status."
    }
  },
  "events": [
    {
      "seq": 9,
      "type": "helper_started",
      "at_unix_ms": 1764552010000,
      "helper_pid": 4242,
      "install_journal_path": "C:/Users/example/AppData/Local/Kite/updates/install-uop_01JABCDEF0123456789012345.json"
    }
  ],
  "next_event_seq": 10,
  "events_truncated": false
}
```

`CoreResult.changed=true` 仅表示安装控制权已经发生转移；它不证明安装完成。UI 在该结果后可准备退出。

## 8. 恢复、续传与进程重启

### 8.1 为什么不新增 `updater_recover`

不新增独立 capability 的理由：

- 下载恢复的用户意图仍是“下载这个 artifact”；删除 `.part` 后重新下载也属于同一意图。
- 校验恢复仍是“校验这个文件”；没有新的业务状态需要单独拥有。
- 安装恢复由平台 helper 的持久 journal 驱动，Core 只读取/映射状态；额外 capability 会诱导 UI 或脚本启动第二个安装事务。
- 新增 `updater_recover` 会产生与 `updater_download`、`updater_verify`、`updater_install` 重叠的 operation 和恢复规则，违反单一事实源。
- 如果未来需要“清理所有更新残留”或“跨版本回滚”，应作为独立能力重新评审，而不是在 v1 偷加一个模糊的 recover。

因此本契约的恢复面是：

- `updater_download(resume_policy=auto)`：artifact 级断点续传。
- `updater_verify`：重新校验本地 artifact。
- `updater_install` + install journal：平台安装事务交接/回滚。
- `updater_status`：读取 journal 与 operation。

### 8.2 进程重启矩阵

| 场景 | 进程重启后 | 必须行为 |
| --- | --- | --- |
| `updater_check` | 无状态 | 重新检查；不承诺缓存 Release 结果 |
| `updater_download` 中断 | operation registry 丢失，`.part` + meta 保留 | 新 `updater_download` 使用相同 artifact 时自动续传，产生新 operation_id |
| `updater_download` 完成 | 最终 artifact 保留 | 新请求先校验已有 artifact；通过则 `reused_existing=true` |
| `updater_verify` 中断 | 无 artifact 变化 | 重新发起 verify；旧 operation_id 不再可查 |
| `updater_install` 未启动 helper | 无持久副作用 | 旧 operation 丢失；重新预检和确认 |
| `updater_install` helper 已启动/应用退出 | journal 持久化 | 下一次 `updater_status(operation_id)` 可读取 journal；不能 resume worker |
| install rollback 完成 | journal 可读 | 状态为失败但旧版本仍在；重新安装必须使用新 operation |
| install rollback 失败 | journal 与 backup 保留 | 返回 `updater_rollback_failed`，要求人工检查/恢复；不得自动删除 backup |

通用限制：

- 普通 operation registry 是进程范围的，不承诺跨进程查询运行中 download/verify。
- 只有 install journal 是设计内的跨进程只读恢复面；它不能让旧 install 变成可继续执行的后台任务。
- CLI one-shot 需要通过 `kite-cli batch` 或友好命令在一次进程内完成 start + status/cancel；否则脚本必须用相同的 artifact 重新开始。
- 不把绝对安装路径、代理凭据或用户文件内容持久化到 journal。

### 8.3 残留清理

- 只清理 `<app_data>/Kite/updates/` 下由当前 operation/artifact 拥有的 `.part`、`.part.meta.json`、staging、backup 和 helper script。
- 不扫描或删除用户下载目录、临时目录中的任意文件。
- 清理失败返回 warning `updater_cleanup_failed`，并在 `partial.residual_paths` 返回实际路径。
- 清理失败不能把已成功的校验/下载误报为失败；但 install journal 必须保留并显示 `cleanup` 状态。
- 安装成功并验证后，可删除同版本 artifact、partial、staging 和 backup；必须保留最近一次失败的 journal 以便诊断，除非用户明确清理。

## 9. 稳定错误码与恢复建议

错误使用现有 `CoreError { kind, code, message, retryable, recovery, details }`。业务 code 稳定；`message`/`recovery` 可以本地化，但不得替代 code。实现必须显式映射 kind，不能依赖字符串推断。

| Code | CoreErrorKind | CLI exit | retryable | 恢复建议 |
| --- | --- | ---: | --- | --- |
| `invalid_arguments` | InvalidInput | 2 | 否 | 修正字段、枚举、版本、路径或范围 |
| `read_only_mode` | Forbidden | 3 | 否 | 移除只读模式后重试写操作 |
| `confirmation_required` | Forbidden | 3 | 否 | 用户确认后传 `confirmed=true` 与匹配版本 |
| `confirmation_mismatch` | InvalidInput | 2 | 否 | 重新展示 artifact 版本并要求用户再次确认 |
| `idempotency_conflict` | Conflict | 5 | 否 | 换新 idempotency key 或重发完全相同请求 |
| `updater_internal_error` | Internal | 1 | 否 | 收集 trace_id/operation_id 并报告缺陷 |
| `updater_platform_unsupported` | InvalidInput | 2 | 否 | 使用 Windows x64 或 macOS arm64 打包版 |
| `updater_network_unavailable` | External | 6 | 是 | 检查网络/代理后重试 |
| `updater_proxy_invalid` | InvalidInput | 2 | 否 | 修正代理 URL 或移除代理环境变量 |
| `updater_release_api_unavailable` | External | 6 | 是 | 等待后重试；可手工打开 Releases 页面 |
| `updater_release_response_too_large` | External | 6 | 是 | 重试；必要时报告固定源异常 |
| `updater_release_invalid` | External | 6 | 是 | 等待 Release 修复后重试 |
| `updater_release_unstable` | Conflict | 5 | 是 | 稳定通道只接受稳定 Release；预览构建或显式 preview 通道可接收预发布 |
| `updater_release_version_invalid` | External | 6 | 是 | 等待 Release tag 修复；不要猜版本 |
| `updater_asset_missing` | NotFound | 4 | 否 | 该版本没有当前平台包；等待新 Release |
| `updater_asset_ambiguous` | Conflict | 5 | 否 | 修正 Release 资产命名；不要自动挑选 |
| `updater_asset_url_untrusted` | Forbidden | 3 | 否 | 拒绝更新；只接受固定 Kite Release URL |
| `updater_checksum_missing` | External | 6 | 是 | 等待 Release 补充 SHA-256 后重试 |
| `updater_checksum_invalid` | External | 6 | 是 | 等待 Release checksum 修复 |
| `updater_checksum_ambiguous` | Conflict | 5 | 否 | 修正 SHA256SUMS 重复声明 |
| `updater_rate_limited` | External | 6 | 是 | 等待限流窗口或使用代理；稍后重试 |
| `updater_source_changed` | Conflict | 5 | 是 | 重新 `updater_check`，确认新 artifact identity |
| `updater_artifact_too_large` | InvalidInput | 2 | 否 | 拒绝超过 256 MiB 的资产 |
| `updater_artifact_not_found` | NotFound | 4 | 否 | 重新下载或选择正确 artifact path |
| `updater_artifact_not_file` | InvalidInput | 2 | 否 | 选择普通文件，不使用目录/设备/链接 |
| `updater_artifact_unreadable` | Forbidden | 3 | 否 | 修复权限或解除文件锁 |
| `updater_artifact_changed` | Conflict | 5 | 是 | 重新校验并重新确认；不得使用变化后的文件 |
| `updater_release_binding_required` | PreconditionFailed | 5 | 否 | 通过 `updater_check` 获取 Release-bound artifact |
| `updater_size_mismatch` | PreconditionFailed | 5 | 是 | 重新下载；期望大小与实际大小不一致 |
| `updater_checksum_mismatch` | PreconditionFailed | 5 | 是 | 删除不可信 partial 后重新下载；不要安装 |
| `updater_local_storage_unavailable` | External | 6 | 是 | 检查本地更新目录权限/磁盘状态 |
| `updater_disk_space_insufficient` | External | 6 | 是 | 释放磁盘空间后重试 |
| `updater_transfer_interrupted` | External | 6 | 是 | 保留匹配的 partial，使用相同 artifact 续传 |
| `updater_range_invalid` | Conflict | 5 | 是 | Core 丢弃 partial 并从零重试 |
| `updater_target_not_writable` | Forbidden | 3 | 否 | 将 Kite 移到可写目录或以有权限方式安装 |
| `updater_target_not_app_bundle` | InvalidInput | 2 | 否 | 使用 packaged macOS `Kite.app` |
| `updater_target_changed` | Conflict | 5 | 是 | 重新检查目标和 artifact 后重试 |
| `updater_install_unsupported` | InvalidInput | 2 | 否 | 通过打包版 UI 或受支持平台助手安装 |
| `updater_install_recovery_required` | Conflict | 5 | 是 | 先检查旧 install journal/backup，再开始新事务 |
| `updater_helper_start_failed` | External | 6 | 是 | 检查日志/权限后重试；旧版本保持 |
| `updater_install_verification_failed` | External | 6 | 否 | 检查 helper journal；旧版本应回滚 |
| `updater_launch_failed` | External | 6 | 是 | 使用旧版本并检查签名/权限/日志 |
| `updater_rollback_failed` | External | 6 | 否 | 保留 backup，人工恢复；不要自动删除 |
| `updater_install_handed_off` | Conflict | 5 | 否 | 安装控制权已交给 helper；不能取消，检查 journal |
| `updater_cleanup_failed` | External | 6 | 是 | 按 residual_paths 清理 Kite-owned 文件 |
| `updater_operation_not_found` | NotFound | 4 | 否 | 检查 operation_id；跨进程 download 不支持 |
| `updater_timeout` | Timeout | 7 | 是 | 增加 timeout 或稍后重试；先检查 partial/journal |
| `updater_cancelled` | Cancelled | 130 | 是 | 重新发起；download 可从匹配 partial 续传 |

额外规则：

- 终态失败通过 `updater_status` 返回 `operation.error`；查询本身仍成功。
- Helper journal 是安装失败/回滚的主要诊断来源；用户可见错误不能只给“PowerShell 失败”或“ditto 失败”。
- 发生 `updater_rollback_failed` 时，错误 `details` 至少包含 `backup_path`、`target_path`、`journal_path`、`helper_log_path` 和最后已知 state。
- 任何 panic/序列化错误映射为 `Internal` + `updater_internal_error`，不把平台堆栈当业务错误。

## 10. CLI 契约与示例

`kite-cli call <tool> --args '<json>'` 始终是能力基线。友好子命令只做参数糖、等待编排和退出码映射，不添加版本、资产、校验或安装规则。

目标命令形态：

```text
kite-cli updater check [--channel auto|stable|preview]
    [--target auto|windows-x86_64|macos-aarch64]
    [--timeout-ms N] [--no-release-notes]
kite-cli updater download (--latest | --artifact-file PATH)
    [--resume auto|restart] [--no-wait] [--timeout-ms N]
kite-cli updater verify PATH (--artifact-file PATH | --sha256 HASH --size N)
    [--wait-ms N]
kite-cli updater status OPERATION_ID [--after-event-seq N] [--wait-ms N]
kite-cli updater cancel OPERATION_ID [--wait-ms N]
kite-cli --confirm updater install PATH --artifact-file PATH
    --confirmed-version VERSION [--wait-for-handoff-ms N]
```

`--latest` 是 CLI sugar：它在同一进程内先调用 `updater_check`，发现新版本后立即用返回 artifact 调用 `updater_download`；不得调用第二套版本逻辑。

### 10.1 检查

```bash
# 只读网络检查；不下载
kite-cli --read-only updater check --target auto
```

stdout 是 `updater_check` 的 `CoreResult`。如果没有新版本：

```json
{
  "trace_id": "cli-update-check-1",
  "data": {
    "schema_version": 1,
    "checked_at_unix_ms": 1764552000000,
    "current": {
      "version": "0.6.94",
      "target": "windows-x86_64",
      "platform": "windows",
      "arch": "x86_64"
    },
    "channel": "stable",
    "source": "release_api",
    "latest": {
      "version": "0.6.94",
      "release_tag": "v0.6.94",
      "release_name": "Kite v0.6.94",
      "release_url": "https://github.com/Nea541/Kite/releases/tag/v0.6.94",
      "published_at": "2026-11-30T10:00:00Z",
      "release_notes": ""
    },
    "update_available": false,
    "reason": "up_to_date",
    "runnable_on_host": true,
    "artifact": null,
    "install_support": {
      "supported": true,
      "method": "windows_zip_replace",
      "requires_restart": true,
      "requires_confirmation": true,
      "target_path": "C:/Users/example/AppData/Local/Kite/Kite.exe",
      "target_writable": true
    },
    "warnings": []
  },
  "state": null,
  "changed": false,
  "idempotent_replay": false
}
```

### 10.2 下载、校验、状态与取消

```bash
# 检查 + 下载，单进程完成主路径
kite-cli updater download --latest --resume auto

# 将 check/download 输出的 artifact 写入 artifact.json 后使用
kite-cli updater download --artifact-file ./artifact.json --no-wait
# stdout.operation.state = queued|running
# stdout.operation.operation_id = uop_...

# 在同一长生命周期 Core/batch 中查询和取消
kite-cli updater status uop_01JABCDEF0123456789012345 \
  --after-event-seq 0 --wait-ms 30000
kite-cli updater cancel uop_01JABCDEF0123456789012345 --wait-ms 30000
```

`updater_status` 成功查询一个已失败 operation 时 exit 0，stdout 仍包含：

```json
{
  "trace_id": "cli-update-status-1",
  "data": {
    "operation": {
      "operation_id": "uop_01JABCDEF0123456789012345",
      "tool": "updater_download",
      "state": "failed",
      "phase": "cleanup",
      "cancel_requested": false,
      "artifact": {},
      "progress": {
        "unit": "bytes",
        "completed": 1048576,
        "total": 157286400,
        "current_step": "download",
        "indeterminate": false
      },
      "partial": {
        "artifact_path": "C:/Users/example/AppData/Local/Kite/updates/0.6.94/Kite-v0.6.94-windows-x64.zip.part",
        "verified": false,
        "resumed_from_bytes": 0,
        "handed_off": false,
        "helper_pid": null,
        "helper_log_path": null,
        "install_journal_path": null,
        "residual_paths": []
      },
      "result": null,
      "error": {
        "kind": "PreconditionFailed",
        "code": "updater_checksum_mismatch",
        "message": "artifact SHA-256 does not match the release identity",
        "retryable": true,
        "recovery": "Discard the untrusted partial and retry with the same release-bound artifact."
      },
      "warnings": [],
      "recovery": {
        "kind": "retry",
        "safe_to_retry": true,
        "resume_supported": false,
        "resume_offset": null,
        "artifact_path": null,
        "install_journal_path": null,
        "guidance": "The partial was removed after integrity failure; retry from zero."
      }
    },
    "events": [],
    "next_event_seq": 4,
    "events_truncated": false
  },
  "state": null,
  "changed": false,
  "idempotent_replay": false,
  "recovery_point": "uop_01JABCDEF0123456789012345"
}
```

友好 `updater download` 若等待到失败/取消终态，必须把 `operation.error` 映射为 stderr 并返回对应 exit code；`updater status` 不把被查询 operation 的失败转成自身失败。

`updater cancel` 本身成功受理或已终态均 exit 0，由 `cancel_result` 和 operation state 表达。已交接 install 的 `not_cancellable` 也 exit 0，UI/脚本读取字段后显示不可取消。

### 10.3 校验

```bash
# 本地完整性校验，不声明 Release 来源
kite-cli --read-only updater verify ./Kite-v0.6.94-windows-x64.zip \
  --sha256 9d1d67a1e6d4bf8f4cc7ca5b2e862bb9ab72e6dd2a1f0b59f76f7c2f01851a63 \
  --size 157286400

# Release-bound 校验
kite-cli --read-only updater verify ./Kite-v0.6.94-windows-x64.zip \
  --artifact-file ./artifact.json --wait-ms 30000
```

本地-only 结果 `identity_scope=local`，不能作为 install 输入；Helper/UI 必须使用 Release-bound artifact。

### 10.4 安装

```bash
# 安装必须由用户显式确认，并绑定版本
kite-cli --confirm updater install \
  ./Kite-v0.6.94-windows-x64.zip \
  --artifact-file ./artifact.json \
  --confirmed-version 0.6.94 \
  --wait-for-handoff-ms 10000
```

结果可能是 `handed_off`，不是 `succeeded`：

```json
{
  "trace_id": "cli-update-install-1",
  "data": {
    "operation": {
      "operation_id": "uop_01JABCDEF0123456789012345",
      "tool": "updater_install",
      "state": "handed_off",
      "phase": "waiting_for_exit",
      "cancel_requested": false,
      "artifact": {},
      "result": {
        "from_version": "0.6.93",
        "to_version": "0.6.94",
        "helper_started": true,
        "restart_expected": true,
        "install_verified": false
      },
      "error": null
    },
    "events": [],
    "next_event_seq": 10,
    "events_truncated": false
  },
  "state": null,
  "changed": true,
  "idempotent_replay": false,
  "recovery_point": "uop_01JABCDEF0123456789012345"
}
```

CLI 安装限制：

- Windows：只有当前进程是 packaged `Kite.exe` / GUI 进程，或 Core 能唯一解析同一用户的受管安装目标时才允许。单独运行 `kite-cli.exe` 不得误把自己的 EXE 当安装目标；无法解析时返回 `updater_install_unsupported`。
- macOS：只有当前进程位于 `Kite.app` 内，或 Core 能唯一解析当前用户的 Kite.app 时才允许；裸 CLI、开发构建、可疑 bundle 返回 `updater_install_unsupported` 或 `updater_target_not_app_bundle`。
- 不允许 CLI 通过 `--target` 任意指向用户提供的可执行文件。Fixture 的 fake helper 入口只存在于测试构建/测试配置，不进入用户 CLI Schema。
- `--read-only` 允许 check/verify/status；download/cancel/install 返回 `read_only_mode` 和 exit 3。
- 所有 JSON stdout 使用统一 `CoreResult`；错误和诊断写 stderr；退出码沿用 [Core API](core-api.md) 的通用映射。

## 11. MCP 暴露

六个 capability 必须由同一个 `tool_specs()` 注册表出现在 MCP `tools/list`。不得维护第二份 updater MCP 工具表。

| Tool | `readOnlyHint` | `destructiveHint` | `idempotentHint` | `openWorldHint` |
| --- | --- | --- | --- | --- |
| `updater_check` | `true` | `false` | `true` | `true` |
| `updater_download` | `false` | `false` | `true` | `true` |
| `updater_verify` | `true` | `false` | `true` | `false` |
| `updater_install` | `false` | `true` | `false` | `false` |
| `updater_status` | `true` | `false` | `true` | `false` |
| `updater_cancel` | `false` | `false` | `true` | `false` |

### 11.1 `tools/call updater_check`

```json
{
  "name": "updater_check",
  "arguments": {
    "channel": "stable",
    "target": "auto",
    "timeout_ms": 30000,
    "include_release_notes": true
  },
  "_meta": {
    "traceId": "mcp-update-check-1"
  }
}
```

### 11.2 `tools/call updater_download`

```json
{
  "name": "updater_download",
  "arguments": {
    "artifact": {
      "artifact_id": "kite:stable:windows-x86_64:v0.6.94:sha256:9d1d67a1e6d4bf8f4cc7ca5b2e862bb9ab72e6dd2a1f0b59f76f7c2f01851a63",
      "release_tag": "v0.6.94",
      "version": "0.6.94",
      "channel": "stable",
      "target": "windows-x86_64",
      "asset_name": "Kite-v0.6.94-windows-x64.zip",
      "asset_url": "https://github.com/Nea541/Kite/releases/download/v0.6.94/Kite-v0.6.94-windows-x64.zip",
      "size": 157286400,
      "sha256": "9d1d67a1e6d4bf8f4cc7ca5b2e862bb9ab72e6dd2a1f0b59f76f7c2f01851a63",
      "release_bound": true
    },
    "resume_policy": "auto",
    "wait_ms": 0,
    "operation_timeout_ms": 1800000
  },
  "_meta": {
    "traceId": "mcp-update-download-1"
  }
}
```

MCP 启动成功时 `isError=false`，返回 envelope；后续由 `updater_status` 长轮询，或由 MCP progress token 映射为 `notifications/progress`。终态业务失败位于 `structuredContent.operation.error`。只有查询本身失败或协议错误才是 `isError=true`。

### 11.3 `tools/call updater_status`

```json
{
  "name": "updater_status",
  "arguments": {
    "operation_id": "uop_01JABCDEF0123456789012345",
    "after_event_seq": 0,
    "wait_ms": 30000,
    "include_events": true
  }
}
```

### 11.4 `tools/call updater_install`

```json
{
  "name": "updater_install",
  "arguments": {
    "artifact_path": "C:/Users/example/AppData/Local/Kite/updates/0.6.94/Kite-v0.6.94-windows-x64.zip",
    "artifact": {
      "artifact_id": "kite:stable:windows-x86_64:v0.6.94:sha256:9d1d67a1e6d4bf8f4cc7ca5b2e862bb9ab72e6dd2a1f0b59f76f7c2f01851a63",
      "release_tag": "v0.6.94",
      "version": "0.6.94",
      "channel": "stable",
      "target": "windows-x86_64",
      "asset_name": "Kite-v0.6.94-windows-x64.zip",
      "asset_url": "https://github.com/Nea541/Kite/releases/download/v0.6.94/Kite-v0.6.94-windows-x64.zip",
      "size": 157286400,
      "sha256": "9d1d67a1e6d4bf8f4cc7ca5b2e862bb9ab72e6dd2a1f0b59f76f7c2f01851a63",
      "release_bound": true
    },
    "confirmed_version": "0.6.94",
    "restart": true,
    "wait_for_handoff_ms": 10000
  },
  "_meta": {
    "confirmed": true,
    "traceId": "mcp-update-install-1"
  }
}
```

MCP/CLI `--read-only` 是服务级模式，客户端不能通过 `_meta` 覆盖。MCP 不新增 updater Resource；状态通过 `updater_status` 返回。

## 12. Windows / macOS UI 映射

### 12.1 目标映射

| UI 意图 | Windows GPUI 当前入口 | macOS SwiftUI 当前入口 | Canonical capability |
| --- | --- | --- | --- |
| 检查更新 | `Kite > 检查更新…`、设置“更新”页 | App 菜单、设置“更新”页 | `updater_check` |
| 下载更新 | 设置页“下载并安装” | 设置页安装按钮 | `updater_download` |
| 校验已下载包 | 下载完成内部校验 | 下载完成后内部校验 | `updater_verify` |
| 安装并重启 | 下载后的安装动作 | `installAvailableUpdate()` | `updater_install` |
| 进度 | 状态栏/设置进度 | 状态栏/设置进度 | `updater_status` |
| 取消 | 取消按钮/关闭等待 | 取消按钮/关闭等待 | `updater_cancel` |
| 打开日志 | “打开日志位置” | 打开日志/辅助功能 | UI shell 打开 `helper_log_path` |
| 查看 Release 说明 | 设置页链接 | 设置页链接 | 展示 `updater_check` 返回 URL；UI 只用固定 Release URL |

### 12.2 Windows

当前代码路径：

- `src/app.rs` 的 `check_for_updates`、`offer_update`、`start_update_download`、`settings_update_state` 直接调用 `crate::updater::check_for_update()` 和 `UpdateInfo::download()`，并在后台线程直接调用 `install_windows_update()`。
- `src/settings_window.rs` 的 `render_updates` 持有 `SettingsUpdateState`、`available_version`、`download_progress`，并按 `in_progress` 自行拼装状态。
- `src/updater.rs` 当前由 UI 直接导入；`UpdateDownloadProgress` 是全局原子状态而不是 operation 快照。

迁移目标：

- UI 通过 `CoreClient` 调用 `updater_check`；`AvailableUpdate` 只保存 `artifact` 和展示所需 notes，不再保存业务判断。
- 下载按钮调用 `updater_download`，轮询 `updater_status`；`update_download_progress` 只从 snapshot 投影。
- 安装前调用 `updater_verify`，用户确认版本后调用 `updater_install`；Core 启动 helper 并返回 `handed_off`。
- UI 在 `handed_off` 后退出当前进程；不得再直接调用 `install_windows_update`。
- `src/app.rs`、`src/settings_window.rs` 不得直接导入 `crate::updater` 的业务函数；UI 边界门禁应删除这些指纹。
- 菜单、设置布局、确认弹窗、进度条和无障碍标签保留在 GPUI shell。

### 12.3 macOS

#322 后的当前实现：

- `KiteModel.checkForUpdates()` 通过共享 `KiteCapabilityClient` 调用 `updater_check`。
- `KiteModel.installAvailableUpdate()` 依次调用 `updater_download`、`updater_status`、`updater_verify`，显式确认 artifact version/target/restart 后调用 `updater_install`。
- Swift 只保存 operation snapshot 的展示投影；取消意图通过 `updater_cancel` 送回 Core，不再轮询全局 `downloadProgress()`。
- Core 的 macOS `install_target_path` 解析当前 `Kite.app`，`start_platform_helper` 以参数数组启动 Bash/ditto helper；helper 等待进程退出、校验 zip、备份/替换/启动/回滚并更新 install journal。
- `KitePlatform.installUpdate()` 和 Swift 自建 Bash 安装事务已删除。

验收边界：

- UniFFI 暴露与 Core 注册表一致的 `updater_*` 请求/结果；Swift 不再获得“任意 UpdateInfoDto 可直接下载/安装”的第二业务入口。
- `KiteModel` 只持有当前 `UpdaterOperationSnapshot` 的展示投影；`updateInProgress`、`pendingUpdate` 等不得决定版本、资产或校验。
- `KitePlatform.installUpdate` 只能作为 Core 调用的平台 helper 适配层；SwiftUI 不得自己编排下载 → 安装 → 退出状态机。
- macOS helper 的 Bash 脚本参数必须由 Core/平台 adapter 以参数数组传入；不得把版本、URL 或 SHA-256 从 UI 字符串拼接进脚本。
- 安装确认必须展示 Core 返回的 `from_version`、artifact version、target 与 restart 影响；`confirmed_version` 必须精确回传。
- AppKit 的 `NSWorkspace.open`、确认框、窗口状态和退出动作属于 UI shell；`Info.plist` 版本校验、artifact hash、backup/journal 属于 helper/Core。

### 12.4 UI-only 例外

以下保持在 UI shell，不进入 updater 业务状态机：

- 菜单位置、设置页布局、按钮文案、颜色、动画、材质、焦点和键盘路由。
- 确认对话框的表现形式；但确认内容必须来自 Core 的版本/target。
- 进度条的可视化和无障碍标签。
- 打开 Release URL、打开 helper log、将窗口置前。
- 在 `handed_off` 后发起应用退出/重启。
- 系统睡眠/网络恢复的提示；不得自行重试下载并绕过 Core。

UI 不得直接读写 `.part`、`.part.meta.json`、install journal、backup 或 staging。

## 13. 确定性 fixture 矩阵与 Definition of Done

### 13.1 Fixture 规范

后续实现 PR 必须使用本地固定 fixture 和可控 HTTP server，不在普通测试中访问 GitHub、真实代理或真实安装目录。

建议 fixture 目录：

```text
tests/fixtures/updater/
  release-newer.json
  release-equal.json
  release-older.json
  release-prerelease.json
  release-missing-digest.json
  release-bad-url.json
  release-bad-asset.json
  SHA256SUMS-v0.6.94.txt
  artifacts/
    Kite-v0.6.94-windows-x64.zip
    Kite-v0.5.10-windows-x64.zip
  install/
    helper-success.json
    helper-start-failure.json
    helper-launch-failure.json
    helper-rollback-success.json
    helper-rollback-failure.json
```

Fixture 规则：

- 版本固定为 `0.6.93` 当前、`0.6.94` 新版、`0.6.92` 旧版。
- 所有资产使用固定内容字节和固定 SHA-256；不得在测试运行时动态生成不稳定 ZIP 元数据并期望 golden hash。
- Windows ZIP 可包含最小 `Kite.exe` fixture 字节和 sidecar 占位文件；macOS ZIP 可包含最小 `Kite.app/Contents/Info.plist`、`Contents/MacOS/Kite` 占位文件。它们只用于结构/哈希测试，不执行。
- HTTP server 支持可注入的 `200`、`206`、`Content-Range`、短读、断开、`403`、`408`、`425`、`429`、`500`、`503`、重定向和大小上限。
- Fake helper 只记录参数、journal 状态和退出码；默认绝不修改真实安装目录。测试用环境/manifest 显式选择 fake helper，不能通过公网 Release 或用户输入开启。
- 时间、operation id、trace id、helper pid、etag 和 last-modified 可由 fixture 注入。
- 在线 live smoke 必须 `#[ignore]` 或独立非阻断任务，不能成为默认回归依赖。

### 13.2 回归矩阵

| # | 场景 | Fixture/输入 | 期望 |
| ---: | --- | --- | --- |
| 1 | 新版本检查 | `release-newer.json`，Windows target | `update_available=true`、artifact 名/URL/hash/size 正确 |
| 2 | 同版本检查 | `release-equal.json` | `up_to_date`、`artifact=null` |
| 3 | 旧版本检查 | `release-older.json` | `current_newer`、拒绝降级 |
| 4 | 草稿/通道边界 | pre-release flag | stable 通道拒绝；preview 通道选择匹配平台的最高非草稿版本 |
| 5 | 缺失 digest | `release-missing-digest.json` | `updater_checksum_missing` |
| 6 | 不可信 URL | `release-bad-url.json` | `updater_asset_url_untrusted` |
| 7 | 资产名歧义 | 两个匹配 Windows 资产 | `updater_asset_ambiguous` |
| 8 | 平台不支持 | target 非当前平台 | `runnable_on_host=false`；download/install 拒绝 |
| 9 | Release API 失败后页面回退 | 可控 server | `source=release_page_fallback`，checksum 仍生效 |
| 10 | SHA256SUMS 正常 | 固定 checksums | 选择唯一 hash |
| 11 | SHA256SUMS 重复冲突 | 同一 asset 两个不同 hash | `updater_checksum_ambiguous` |
| 12 | 首次下载 | 200 + 固定 bytes | 最终文件 hash/size 一致，`artifact_verified` 事件 |
| 13 | 已有完整 artifact | 已验证文件 | `reused_existing=true`，不重复下载 |
| 14 | 断点续传 | `.part` + 匹配 meta，206 正确 Content-Range | 最终 hash 正确，`resumed_from_bytes>0` |
| 15 | 服务器忽略 Range | 200 | 从零重写并最终校验成功 |
| 16 | 416/Content-Range 错误 | 错误 partial | 丢弃 partial，从头重试或返回稳定错误 |
| 17 | 下载中取消 | 可控 chunk 暂停 | `cancelled`、partial/meta 保留、可再次续传 |
| 18 | 下载超时 | 1 ms/ fake clock | `timed_out`、`updater_timeout`、partial 可恢复 |
| 19 | checksum 不匹配 | 固定错误 bytes | `updater_checksum_mismatch`，删除不可信 partial，不安装 |
| 20 | 大小不匹配 | Content-Length/asset size 冲突 | `updater_size_mismatch` |
| 21 | 网络瞬时错误 | `429`/`503` 后成功 | 有界重试成功，事件记录重试分类 |
| 22 | 普通 4xx | `404` | 不在同轮重试，返回稳定错误 |
| 23 | verify 成功 | Release-bound artifact | `verified=true`、identity_scope=`release` |
| 24 | verify 取消 | 可控 hash pause | `cancelled`，artifact 不变 |
| 25 | 本地-only verify | caller hash/size | `identity_scope=local`，install 拒绝 |
| 26 | install 缺少确认 | 无 `confirmed=true` | `confirmation_required`，helper 不启动 |
| 27 | install 版本不匹配 | `confirmed_version` 错 | `confirmation_mismatch`，helper 不启动 |
| 28 | install artifact 改变 | 确认后替换文件 | `updater_artifact_changed`，不启动 helper |
| 29 | install 成功交接 | fake helper success | `handed_off`、journal/helper pid/log 正确 |
| 30 | helper 启动失败 | fake helper start failure | `updater_helper_start_failed`，旧版本保持 |
| 31 | helper 安装后启动失败 + 回滚成功 | fake helper launch failure | failed snapshot、`rollback_succeeded=true`、旧版本恢复 |
| 32 | rollback 失败 | fake helper rollback failure | `updater_rollback_failed`、backup/journal 路径保留 |
| 33 | 重启后读取 install journal | 预置 journal | `updater_status` 返回 journal 映射，不启动第二 helper |
| 34 | 跨进程 download 没有 journal | 重启后旧 operation_id | `updater_operation_not_found`；新 download 可续传 |
| 35 | read-only / confirm | CLI 六能力 | check/status/verify 允许；download/cancel/install 拒绝 |
| 36 | MCP registry | `tools/list` | 六工具、封闭 Schema、正确 annotations |
| 37 | UI 静态边界 | Windows/macOS 源码 | 无新直接 updater 业务调用；旧指纹只减不增 |
| 38 | 进程重启安装 journal | 模拟 helper 完成后重启 | `launch_succeeded` 映射为成功；未完成不得伪成功 |

### 13.3 Definition of Done

Issue #313 的实现按以下条件验收；契约 PR 合并只代表第 1 项完成：

- [x] 六个规范 capability 已进入 `tool_specs()`，输入 Schema 为封闭 object，`CORE_API_CONTRACT_VERSION` 与 Registry snapshot 已更新。
- [ ] `updater_check` 在 CLI 无 UI 完成 Release API 路径、页面回退路径、同版本、旧版本、缺失 checksum 和平台不支持场景。
- [ ] `updater_download` 在临时 fixture 中完成首次下载、已有 artifact、断点续传、取消、超时、checksum 失败和大小失败。
- [x] `updater_verify` 完成 Release-bound 与 local-only 校验；install 只接受 Release-bound 且通过大小/hash 的 artifact。
- [x] operation snapshot、事件、`wait_ms`、`operation_timeout_ms`、取消和终态竞争均有回归测试。
- [ ] 固定源/HTTPS/URL 前缀/重定向/代理/大小限制/隐私错误测试通过；普通测试不访问公网。
- [ ] Windows fake helper 验证参数、幂等 operation、journal、成功、启动失败和 rollback；macOS fake helper 覆盖同一语义。
- [ ] 真实 Windows helper 的 ZIP 校验、文件锁替换、旧 EXE 备份和 rollback 通过平台测试；真实 macOS helper 的 bundle 校验、备份、启动和 rollback 通过平台测试。
- [ ] `kite-cli` 的六个 capability、退出码、`--read-only`、`--confirm`、`confirmed_version` 和 `updater_status` 失败查询语义通过。
- [ ] `kite-mcp` 从同一注册表暴露六个工具；`tools/list`、`tools/call`、annotations、structuredContent 和 progress 映射通过。
- [ ] Windows `src/app.rs` / `src/settings_window.rs` 不再直接调用 updater 领域检查、下载、进度或安装 helper；只使用 Core client 和 snapshot。
- [x] macOS `KiteModel.swift` 与 GPUI 更新协调器只维护展示/调度状态，不再维护版本/资产/摘要业务状态机；平台 helper 由 Core 启动。
- [ ] UI 边界检查删除 updater 相关直接依赖，基线只减不增；不得新增豁免。
- [x] `updater.md`、`capability-contract.md` 迁移清单和 README 文档索引由实现 PR 更新，并把状态从“待迁移”改为有证据的“部分/完全迁移”。
- [ ] 安装 E2E 只在受控测试构建/打包环境执行，不把真实用户安装目录作为 CI fixture。
- [ ] #60 的更新路径性能场景至少记录 check、download MiB/s、verify hash time、install helper handoff 与 restart 观测；网络计时与环境分开记录。

## 14. 非目标

首版明确不做：

- 自动安装、退出时静默替换、强制重启（自动检查与后台下载校验由 UI 更新协调器调度，且必须尊重用户开关）。
- 预发布/预览通道、灰度通道、回滚到更旧版本、版本跳过策略。
- 增量 patch、差分下载、错误字节修补、非整包 validation。
- 任意第三方更新源、自建镜像、用户提供 URL、GitHub Token 或私有 Release。
- 浏览器登录、设备码、GitHub Cookie、企业 SSO。
- 以 SHA-256 替代 Authenticode、Apple 公证、团队签名或 Gatekeeper 校验。
- 提升权限/管理员弹窗/服务安装；不可写目标必须返回明确错误。
- CDN/代理内容重写、自动修改系统代理或安装代理证书。
- 在普通测试中真实访问 GitHub 或执行真实安装。
- 把纯 UI 动画、菜单视觉、确认框布局、进度条样式纳入 Core API。
- 跨进程恢复任意 download/verify operation；只有 artifact 级续传和 install journal 是设计内例外。
- 数据迁移/用户数据备份；更新只替换应用二进制和受管 sidecar，不触碰用户配置、会话、收藏或工作区数据。

## 15. 实施拆分建议

后续按垂直切片拆 Issue/PR，避免形成 UI-only 更新路径：

1. Core registry + shared `ArtifactRef` / `UpdaterOperationSnapshot` / stable errors + `updater_check`。
2. `updater_download` + `.part.meta.json` + Range 续传 + SHA-256 + 大小校验 + `updater_status` / `updater_cancel`。
3. `updater_verify` + Release-bound/local-only identity + fake HTTP/download fixture。
4. `updater_install` 预检、确认、install journal 与 platform helper 接口；先接 fake helper。
5. Windows PowerShell helper 迁移到 capability backend，验证 ZIP、sidecar、文件锁替换、rollback 和日志。
6. macOS Bash helper 迁移到 capability backend，验证 bundle、ditto、backup、launch 和 rollback。
7. Windows GPUI 更新页/菜单/进度迁移到 `CoreClient`，删除 `crate::updater` 直接调用。
8. macOS SwiftUI/AppKit 更新页/菜单/进度迁移到 UniFFI，删除 `KiteModel` 更新状态机和 `KitePlatform` 业务编排。
9. MCP 注册/annotations/长轮询/progress 验收，更新契约快照。
10. 受控打包 E2E、#60 性能测量、`updater.md` 和迁移矩阵收尾。

每一步必须先通过 Core/CLI 契约测试，再接入 UI；UI 截图不能替代 capability、artifact identity 和 helper journal 证据。

## 16. 待实现评审问题

以下问题不阻塞本契约，但实现 PR 必须给出决定：

1. Windows 是否继续保留 PowerShell helper，还是迁移到独立的小型原生 helper；无论选择哪一种，journal/参数/SHA-256/rollback 契约不变。
2. macOS helper 是否从 Swift `KitePlatform` 移入 Rust Core 的平台 adapter，还是保留为 Core 启动的 Bash backend；UI 不得成为其事实源。
3. `updater_check` 是否增加 ETag/conditional request 缓存；首版不要求，且 Release 资产 identity 仍必须每次校验。
4. 安装成功后保留多少历史 journal（最近一次失败、最近一次成功、固定天数）由实现决定，但不能无限增长或删除未完成 rollback 的证据。
5. 未来是否增加“检查但不自动选择 target”的诊断模式；首版只允许 `auto` 或明确目标，不猜测平台。
6. 是否在未来单独定义“清理更新缓存”用户意图；首版由 download/install 自身清理 Kite-owned 残留，不新增模糊 recover capability。
7. 代码签名/公证预检是否成为独立能力；首版只把 OS 启动失败的 rollback 暴露为 `updater_launch_failed`。

## 17. 验收

本契约文档 PR 的验收：

- [x] 仅新增 `docs/architecture/updater-capability.md`，不修改 README、迁移矩阵、Rust、Swift、测试或 workflow。
- [x] 版本/资产/平台/SHA-256/网络/代理/隐私边界明确。
- [x] operation、进度、事件、取消、超时、续传、恢复与进程重启限制明确。
- [x] 安装确认、destructive 语义、平台 helper/journal/rollback 边界明确。
- [x] CLI/MCP 示例和平台安装限制明确。
- [x] Windows/macOS UI 映射明确。
- [x] 确定性 fixture 矩阵和 Definition of Done 明确。
- [x] 所有本地 Markdown 链接可解析。
- [x] 所有 fenced JSON 示例可解析。
- [x] `git diff --check` 通过。

P3.3 Core API 实现补充验收：

- [x] updater capability 引入时契约版本为 `8`；与截图/录制、预览/文档能力合并后当前版本为 `9`，CLI/MCP 从同一注册表暴露六个 `updater_*` 工具。
- [x] `tests/core_api_updater.rs` 使用 loopback fixture server 覆盖检查、资产选择、下载、checksum 成功/失败、取消、Range 续传、status、local/release verify 和安装确认/交接边界。
- [x] 下载终态重新计算大小与 SHA-256；失败 partial 不发布为正式 artifact。
- [x] install 要求 `ExecutionContext.confirmed=true` 与匹配的 `confirmed_version`，并写原子 install journal。
- [x] 普通 download/verify operation 为进程级；install journal 可由 `updater_status` 在 registry 缺失时只读恢复。
- [x] Windows/macOS UI 改调 `updater_*` 并删除旧状态机。