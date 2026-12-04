# Kite × rust-glass 统一 GUI 交互骨架 Demo

这是 Discussion #345 的静态交互原型，用于验证：

- 同一套 macOS / Windows 导航骨架是否可以成立；
- 功能层玻璃如何与内容层分离；
- 页签、面包屑、分栏浏览、检查器、命令面板与平台外壳如何组合。

## 运行

```powershell
cd prototypes/rust-glass-unified-shell
python -m http.server 8765 --bind 127.0.0.1
```

打开：<http://127.0.0.1:8765/index.html>

可直接组合查询参数：

- `?theme=light`
- `?theme=light&platform=windows`
- `?glass=off`

## 交互

- 点击文件夹打开下一分栏；文件显示预览。
- `Cmd/Ctrl + K` 打开命令面板与全局搜索。
- `Cmd/Ctrl + B` 切换侧边栏。
- `Cmd/Ctrl + Shift + F` 打开搜索。
- 方向键切换当前分栏项目，`Enter` 打开，`Backspace` 返回上一分栏。
- 右键文件打开上下文菜单。
- 工具栏可新建文件夹、切换主题、平台、玻璃与无障碍显示模式。

## 边界

- 这是 HTML 交互原型，不是 `rust-glass` 运行时实现。
- 不连接真实文件系统；目录、Git、Quick Look 与 Shell 操作均为模拟。
- 不修改 `docs/design/manifesto.md` 或生产 UI 架构。
