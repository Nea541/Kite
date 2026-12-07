# v0.6.65 预览 Git 状态性能数据

这两个文件由同一台 Windows 11 机器上的 release `kite-perf` smoke 运行生成。`before.json` 对应未包含预览 Git 摘要的实现，`after.json` 对应当前实现。

运行命令：

```powershell
cargo run --release --locked --features performance --bin kite-perf -- `
  --profile smoke `
  --samples 5 `
  --cold-samples 5 `
  --output target/performance/preview-git-after.json `
  --markdown target/performance/preview-git-after.md
```

文件中只保留 `Preview and editor` 与 `VCS and context menus` 两个区域，以及主机、方法、夹具和报告摘要。完整原始报告仍可由上述命令重新生成。

- [性能报告](../../preview-git-status-v0.6.65.md)
- [补丁前数据](before.json)
- [补丁后数据](after.json)
