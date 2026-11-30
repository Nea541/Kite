# Mindmap Core 性能基线

- 日期：2026-11-30
- 主机：Apple M1 Max，64 GiB，macOS 27.0.1，arm64
- 构建：`cargo test --locked --test mindmap_core -- --test-threads=1 --nocapture`
- 测试 profile：仓库 `dev` profile（依赖优化，测试目标包含 debug info）
- 数据：合成宽树（1 root + N-1 children）和真实 3,019-topic XMind fixture

## 结果

| 场景 | 解析 typed tree | 布局 scene | 搜索 |
| --- | ---: | ---: | ---: |
| 500 topics | 1.433 ms | 0.917 ms | 0.092 ms |
| 1,000 topics | 2.883 ms | 1.999 ms | 0.190 ms |
| 5,000 topics | 13.137 ms | 8.433 ms | 0.984 ms |
| 真实 3,019-topic fixture | 30.292 ms | 8.448 ms | 未单独计时 |

这些数字是 Core-only 基线，不是 SwiftUI/AppKit/GPUI 首帧或交互帧率。

## 已覆盖

- ZIP 打开和 `content.json` 反序列化。
- typed sheet/topic 索引与 opaque field 保留。
- 逻辑图右向布局；几何间距按节点宽高和 zoom 计算。
- 长标题、nested long internal siblings、org-chart、双边不平衡 mind-map 和 zoom 0.5/2.5 重叠回归。
- 子树 extent 驱动垂直/水平堆叠，避免 internal sibling 节点矩形重叠。
- scene node/edge 构建。
- 文档搜索。
- scene JSON 序列化/反序列化与命中测试正确性。

## 仍需原生验收

- macOS 500 节点首帧到可交互时间。
- 平移/缩放帧时间与 2,000 可见节点交互基线。
- AppKit 文本测量、IME 和选区延迟。
- Windows GPUI 对同一 scene JSON 的性能。
- 增量布局；当前每次 scene 构建仍是全量布局。

## 复现命令

```bash
cargo test --locked --test mindmap_core -- --test-threads=1 --nocapture
```
