# 设备、网络与「此电脑」Core API

- 状态：已落地到 Kite Core
- 参考实现：[Koimsurai/Arke](https://github.com/Koimsurai/Arke) 的设备、SMB 与 This PC 核心能力
- 契约快照：`tests/fixtures/core_api_contract.json`

## 目标

Kite 的「此电脑」不再只是 UI 自己拼出来的侧边栏数据。本地卷、映射网络驱动器、便携设备与 SMB 服务器现在都经过同一套 Core 模型，可由 GPUI、SwiftUI、`kite-cli` 与 MCP 共同读取。

## Arke 中值得借鉴的部分

| 领域 | Arke 的做法 | Kite 中落地 |
| --- | --- | --- |
| 此电脑 | 快照只读驱动类型/卷标，不对离线的网络盘或空光驱查询容量；显示 Explorer 风格的映射盘标签 | `devices::snapshot()` 跳过网络盘与光驱的容量/介质探测；映射盘使用 `share (\\server)` 或用户自定义标签；macOS 过滤 `/System/Volumes/*` 内部卷，避免「Macintosh HD」重复 |
| 网络路径 | 纯函数解析 `\\server`、`\\server\share`、verbatim UNC；把裸服务器与共享根分开 | `src/network.rs` 提供 `bare_server`、`is_share_root`、`share_server`、`server_of`、`share_root`、`resolve_unc` |
| 快速失败 | TCP 445/139 与 Windows 目录枚举赛跑；负探测有宽限期；Windows 能列出却探测失败时记住该服务器，后续不再误判 | `fs::load_directory` 在 Windows 上对网络目录启动并发探测；失败后保留短宽限期；通过 `probe_misjudged` 避免防火墙误判造成的长期阻断 |
| 服务器共享 | 裸 `\\server` 使用 `NetShareEnum` 列出共享，而不是等待不存在的目录枚举 | `fs::load_directory` 自动把裸服务器变成共享目录项；隐藏 IPC$/打印队列/管理共享，保留普通磁盘共享 |
| 映射盘 | 不访问网络即可解析映射目标与 Explorer 自定义标签；Windows 记得但未连接的盘先恢复连接 | `mapped_drive_info`、`mapped_drive_label`、`reconnect_if_needed`，并接入设备快照与网络检查 |
| 便携设备 | 区分真正的 MTP/PTP 设备与 Windows 通过 `SWD#WPDBUSENUM` 暴露的 U 盘/读卡器；使用稳定、可读的设备键 | `is_portable_device_instance_id` 过滤重复的 WPD 大容量存储项；`portable_device_id`/`portable_device_key` 生成 `pixel-7-3fa2c1` 这类稳定 ID |
| 设备内容 | 设备根列出存储，文件夹按对象枚举；文件大小、修改时间、缩略图/预览可用 | Kite 保留 Windows Shell namespace 适配器，补充真实大小/修改时间排序、MTP 文件流式预览缓存和友好路径显示 |

## 新增 Core API

### `this_pc_list`

返回：

- `computer_name`
- `volumes`：卷类型、卷标、盘符、容量、已用比例、只读标记，以及网络盘的 UNC/连接信息
- `network_locations`：映射网络驱动器摘要
- `portable_devices`：便携设备摘要
- `counts`：本地卷、网络位置、便携设备数量

此能力只读，不访问网络；网络盘的容量不在快照阶段查询，避免离线 SMB 拖慢启动。

### `devices_list`

返回已连接的 MTP/PTP 设备，每项包含稳定的 `id`、显示名和 Shell namespace 路径。U 盘、移动硬盘与读卡器仍作为磁盘显示，不重复出现在设备列表。

### `network_inspect`

输入 `path`（UNC 或映射盘）或 `server`，可选 `include_shares`：

- 解析映射盘目标、UNC 与 Explorer 标签
- 用有上限的解析/连接超时探测 SMB 可达性
- 可选调用 `NetShareEnum` 返回共享类型、管理共享/隐藏状态和规范路径
- 网络探测失败时返回可读 `message`，而不是让调用方等待 Windows 默认的 20–60 秒 SMB 超时

`network_inspect` 是显式联网能力，契约中标记 `openWorldHint: true`；其他能力不会在启动或快照时触网。

## 文件读取集成

`fs::load_directory` 在 Windows 上现在承担三件事：

1. 映射盘未连接时先尝试恢复。
2. 裸服务器路径 `\\server` 列出 SMB 共享。
3. 普通网络目录的读取与 TCP 探测并发，已完成的目录读取总是优先；离线服务器则快速返回错误。

本地路径仍走原来的快速目录读取路径，不引入额外线程或网络开销。

## 暂未移植的 Arke 能力

- Arke 的原生 WPD 对象 ID 缓存与设备缩略图管线尚未替换 Kite 的 Windows Shell namespace 层。Kite 当前通过 Shell 完成枚举、复制、删除与预览物化，后续可以在 `devices` 下增加直接 WPD 提供者而不改变本 Core API 的返回模型。
- Arke 的交互式网络登录/凭据保存（`WNetAddConnection2W` + Credential Manager）未纳入本次只读迭代。`network_inspect` 不弹窗、不保存凭据。
