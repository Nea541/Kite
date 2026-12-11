# Document Layout Lab

独立 Documents 窗口布局实验，用于在进入 SwiftUI 生产实现前快速验证信息架构、默认尺寸和面板优先级。

## 运行

```bash
cd prototypes/macos-three-column-ui
python3 -m http.server 8777 --bind 127.0.0.1
```

打开 <http://127.0.0.1:8777/document-layout-lab/>。

## 当前实验项

- `Focus`：单画布、无检查器，编辑区优先
- `Split`：源码与预览并排
- `Review`：编辑区 + 文件/大纲检查器
- `Outline`：分栏画布 + 导航/检查器双面板
- 导航宽度实时可调
- 1280 / 1440 / 1680 三种窗口宽度
- 打开文件时显示祖先目录展开、活动文件定位和完整面包屑路径
- 顶栏“布局标注”开关或 `?annotate=1` 可显示窗口、导航、工具栏、画布、检查器/Agent 与状态栏的边界和名称
- 右侧面板支持 `检查器 / Agent` 切换，复用主窗口 Agent 的目录上下文、消息结构和输入工具条

该页面只验证布局，不代表生产实现已完成。
