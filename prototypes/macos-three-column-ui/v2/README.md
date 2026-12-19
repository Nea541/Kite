# Kite Interaction V2 · HTML Demo 边界模型

这是 Interaction V2 的信息架构与交互骨架 Demo，不是视觉稿，也不是生产实现。

完整职责边界与治理规则见 [`../BOUNDARY_CONTRACT.md`](../BOUNDARY_CONTRACT.md)。当前只读契约版本：`boundary-v2`。

## 运行

```bash
cd prototypes/macos-three-column-ui
python3 -m http.server 8777 --bind 127.0.0.1
```

打开：

- 主 Demo：<http://127.0.0.1:8777/v2/>
- 交接契约：<http://127.0.0.1:8777/v2/?contract=1>
- Slot 标注：<http://127.0.0.1:8777/v2/?annotate=1>

## 本版新增的交接能力

顶栏“交接契约”或 `?contract=1` 会打开 Demo-only 契约弹窗，展示：

1. **Slot Manifest**：slot 名称、所属区域、可折叠/可隐藏、最小/最大尺寸约束、需覆盖边界态；
2. **Component Mapping**：`data-component` → 目标组件库组件 → 核心职责（不含 CSS）；
3. **State Matrix**：各槽位需覆盖的 Initial / Loading / Empty / Error / NoPermission / PartialData；
4. **Entry / Exit Gates**：Demo 评审准入、Demo 交接准出、Coding 验收准入；
5. **最小评审走查链路**；
6. **防劣化与治理**：生命周期、命名隔离、变更同步。

## 契约约定

| 标记 | 含义 |
| --- | --- |
| `data-slot` | 稳定语义槽位，不作为视觉选择器。 |
| `data-component` | 期望挂载的正式组件名称。 |
| `data-mount="replace"` | 生产组件替换整个占位节点。 |
| `data-mount="layout"` | Demo 负责的结构容器，正式 Coding 在内部挂载组件。 |
| `data-mount="demo-only"` | 仅用于 Review / Demo，不进入产品。 |
| `data-region` | 槽位所属布局区域。 |
| `data-collapsible` / `data-hideable` | 槽位是否允许折叠 / 隐藏。 |
| `data-size-min` / `data-size-max` | 粗粒度骨架尺寸约束，不是 Design Token。 |
| `data-required-states` | 正式 Coding 需要覆盖的边界态。 |
| `id` | 稳定脚本、文档与挂载引用。 |
| HTML `SLOT` / `STATE MATRIX` 注释 | 可读交接契约；不实现真实边界态 UI。 |

所有槽位与交接对象会汇总到只读对象 `window.KiteDemoContract`，包含：

- `slotManifest`
- `componentMapping`
- `stateMatrix`
- `ownership`
- `gates`
- `reviewWalkthrough`
- `governance`

## 粗粒度状态

可直接组合查询参数：

- `?annotate=1`
- `?contract=1`
- `?sidebar=expanded|collapsed`
- `?extension=expanded|collapsed`
- `?drawer=open|closed`
- `?view=list|columns|grid`
- `?drawerTab=preview|details|agent`
- `?window=gitWindow|documentWindow|mindmapWindow|agentWindow|propertyWindow`

状态只切换结构占位，不模拟真实文件、Agent、Git、Document、Mindmap 或属性数据。

## 禁止复制的内容

本 Demo 的灰阶、边框、线框排版仅用于诊断结构。正式 Coding 不应继承：

- 圆角、阴影、色板、品牌视觉；
- 字号与行高微调；
- 图标库与动效参数；
- 组件内部私有样式；
- 生产业务逻辑或接口模拟。
