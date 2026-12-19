# HTML Demo 边界契约

## 1. 核心定位

HTML Demo 是信息架构与交互骨架的载体。

它负责：

- 布局分区与组件插槽（Slot）契约；
- 跨角色对齐基准（PM / UE / FE / QA）；
- 用最小可交互链路暴露信息层级和交互断点。

它不承担：

- 视觉设计定稿；
- 业务状态实现；
- 组件私有样式与生产样式实现。

## 2. 目标价值

- 前置暴露交互断点与信息层级问题；
- 降低需求评审到研发落地的理解偏差；
- 防止过时 Demo 样式反向污染正式代码；
- 支持前端并行开发与组件库解耦。

## 3. 角色职责边界

### 3.1 Demo 产出方（PM / 交互 / FE 占位）

- 页面壳层结构：`Header`、`Sidebar`、`Main`、`Drawer`；
- 响应式栅格与断点声明；
- 状态切换粗粒度占位；
- 组件语义命名；
- 插槽与挂载点契约：
  - `data-slot`
  - `data-component`
  - `data-region`
  - `data-collapsible`
  - `data-hideable`
  - `data-size-min` / `data-size-max`
  - `data-required-states`
  - 稳定 `id`
  - HTML 注释契约
- 最小可交互链路，仅用于评审走查。

### 3.2 Demo 明确排除项（禁止过度投入）

- 圆角与阴影细节；
- 色板与品牌视觉；
- 字号与行高微调；
- 图标库最终选型；
- 动效曲线与过渡时长；
- 组件内部私有样式；
- 生产级业务逻辑与接口联调。

### 3.3 正式 Coding（FE 研发）

- Design Token 接入；
- 组件库复用与二次封装；
- 可访问性：ARIA、键盘导航、焦点顺序；
- 完整状态机与边界态：
  - Initial
  - Loading
  - Empty
  - Error
  - NoPermission
  - PartialData
- 真实数据绑定与异常兜底；
- 性能指标与埋点上报；
- 视觉还原度自查，对齐 UI 设计稿。

### 3.4 UI 设计

- 输出视觉稿与 Design Token；
- 不以 HTML Demo 作为视觉验收基准；
- 视觉变更只走 UI 设计稿通道。

### 3.5 QA 测试

- 基于状态契约编写用例；
- 不基于 Demo 临时样式提 UI Bug；
- 依据 Slot Manifest 与 State Matrix 覆盖回归路径。

## 4. 交付与交接契约

### 4.1 Slot Manifest

每个槽位必须能回答：

| 字段 | 说明 | Demo 中的落点 |
| --- | --- | --- |
| slot 名称 | 稳定语义槽位 | `data-slot` |
| 所属布局区域 | Sidebar / Extension / Main / Drawer / 独立窗口等 | `data-region` |
| 是否可折叠 | 是否允许用户收起 | `data-collapsible` |
| 是否可隐藏 | 是否允许整体隐藏 | `data-hideable` |
| 最小尺寸约束 | 粗粒度骨架约束，不是 Design Token | `data-size-min` |
| 最大尺寸约束 | 粗粒度骨架约束，不是 Design Token | `data-size-max` |

运行时清单：`window.KiteDemoContract.slotManifest`。

### 4.2 组件映射表

| 字段 | 说明 |
| --- | --- |
| `data-component` 名称 | Demo 中声明的语义组件名 |
| 目标组件库对应组件 | 正式 Coding 期望使用的生产组件 |
| 核心职责说明 | 只写职责，不包含 CSS 或私有样式 |

运行时映射：`window.KiteDemoContract.componentMapping`。

### 4.3 状态矩阵

每个内容槽位必须声明需要覆盖的边界态，并保留 Empty / Error 等注释占位。

| 状态 | 责任方 | Demo 中的处理 |
| --- | --- | --- |
| Initial | Coding | 目标槽位标记 `data-required-states` |
| Loading | Coding | 状态矩阵声明 |
| Empty | Coding | HTML 注释占位，不实现空态 UI |
| Error | Coding | HTML 注释占位，不实现错误态 UI |
| NoPermission | Coding | 状态矩阵声明 |
| PartialData | Coding | 状态矩阵声明 |

运行时矩阵：`window.KiteDemoContract.stateMatrix`。

## 5. 流程门禁（Entry / Exit Gate）

### 5.1 Demo 评审准入

- 主流程页面齐全；
- 关键操作路径可走通；
- 槽位命名无歧义。

### 5.2 Demo 交接准出

- 移除临时内联样式依赖；
- 关键状态注释已补全；
- PM / UI / FE 三方确认边界。

### 5.3 Coding 验收准入

- 已替换全部 Wireframe 辅助线；
- 已接入真实 Design Token；
- 已覆盖全量边界态与埋点。

## 6. 防劣化与治理

- 生命周期限制：Demo 仅在评审期有效；上线后即归档，不维护双份代码。
- 命名与隔离：独立目录或原型分支存放；禁止直接 copy-paste 到业务工程。
- 变更同步：交互变更先更新契约说明；视觉变更只走 UI 设计稿通道。

## 7. 当前 Demo 的契约入口

- 页面入口：`v2/index.html`
- 生产对齐基线：当前 `apps/macos/Sources` 实现
- 契约弹窗：顶栏“交接契约”或 `?contract=1`
- 只读契约对象：`window.KiteDemoContract`（当前 `boundary-v4`）
- 槽位标注：`?annotate=1` 或顶栏“Slot 标注”
- 粗状态查询参数：
  - `?sidebar=expanded|collapsed`
  - `?extension=expanded|collapsed`
  - `?inspector=open|closed`
  - `?inspectorTab=preview|agent`
  - `?selection=empty|single|multi`
  - `?columnDetails=expanded|collapsed`
  - `?curtain=open|closed`
  - `?tab=design-system|kite`
  - `?window=documentsWindow|xmindWindow|documentWindow|previewWindow|mindmapImportWindow|gitWindow|agentWindow|propertyWindow`
  - 顶部“编辑器”菜单可打开 Documents、XMind/Mindmap、Document、Preview、Mindmap 转换、Git、Agent、目录属性

窗口内的粗状态由对应模板负责：Document 模式 / Inspector、Git Changes & Diff / Git Log、Directory Properties 块状堆叠 / 类型列、Mindmap 大纲 / 格式 / 语义。

## 8. 最小评审走查链路

1. Sidebar 检查位置 / 收藏 / 磁盘与设置；
2. 文件会话标签与 Recent Directory Curtain；
3. Extension 暂存列的添加、收起、空态/列表与批量动作；
4. Toolbar 导航岛、Open 菜单、检查器开关、Extension 开关、更多菜单与搜索；
5. 独立 Path Bar 与 KiteColumnBrowser 的活动列详细信息、规则菜单；
6. Inspector 只有预览 / Agent 两态；预览检查空 / 单选 / 多选；
7. Inspector Agent 检查目录作用域、Transcript、权限/运行活动、队列、上下文、输入与控制条；
8. Documents / XMind / Document / Preview / Mindmap 转换 / Git / Agent / Directory Properties 编辑器与窗口。

Demo 中出现的灰阶、线框、等宽信息仅用于诊断结构，不构成产品色板、排版规范或最终组件样式。
