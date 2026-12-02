#!/usr/bin/env bash
set -euo pipefail

root="$(cd "$(dirname "$0")/../.." && pwd)"
matrix="$root/README.md"
release_readiness=false
if [[ "${1:-}" == "--release-readiness" ]]; then
  release_readiness=true
elif [[ $# -gt 0 ]]; then
  echo "Usage: $0 [--release-readiness]" >&2
  exit 2
fi

if ! grep -Fq "| 能力 | Windows | macOS |" "$matrix"; then
  echo "::error::README feature matrix header is missing."
  exit 1
fi

required_features=(
  "独立全局搜索窗口"
  "全局文件内容搜索"
  "分栏批量选择"
  "批量复制、剪切和删除"
  "自定义详细信息列"
  "列宽预设与布局恢复"
  "设备浏览与写入"
  "预览 Git 状态"
  "Agent 栏/窗口上下文准备"
  "Git 分支与标签"
  "提交历史与提交图"
  "Git 客户端"
  "Git 提交"
  "Git 客户端变更与行级暂存"
  "Git Stash、Reset、Revert 与 Cherry-pick"
  "Git 远程、Fetch/Pull/Push、克隆与初始化"
  "Agent 会话核心"
  "Diff 查看器"
  "Agent 设置与预设"
  "Agent 右键入口"
  "Agent 对话与任务控制"
  "Agent 会话恢复"
  "Agent 诊断与脱敏日志"
  "Agent diff 审核与文件写入"
  "Agent 权限确认"
  "Agent 配置管理"
  "Agent 连接测试与钥匙串凭据"
)

failed=false
for feature in "${required_features[@]}"; do
  row_count="$(grep -Fc "| $feature |" "$matrix" || true)"
  if [[ "$row_count" -eq 0 ]]; then
    echo "::error::Feature matrix is missing: $feature"
    failed=true
    continue
  fi
  if [[ "$row_count" -gt 1 ]]; then
    echo "::error::Feature matrix contains duplicate rows: $feature"
    failed=true
    continue
  fi
  row="$(grep -F "| $feature |" "$matrix")"
  IFS='|' read -r _ windows_cell macos_cell _ <<< "$row"
  windows_cell="$(xargs <<< "$windows_cell")"
  macos_cell="$(xargs <<< "$macos_cell")"
  for platform in Windows macOS; do
    if [[ "$platform" == "Windows" ]]; then
      cell="$windows_cell"
    else
      cell="$macos_cell"
    fi
    if [[ -z "$cell" || "$cell" =~ (开发中|未支持|不支持|不适用) ]]; then
      echo "::error::Feature matrix is not complete for $platform: $feature"
      failed=true
    fi
  done
done

contract_header="| 能力 | Capability IDs | CLI | MCP | Windows UI | macOS UI | 状态 |"
if ! grep -Fq "$contract_header" "$matrix"; then
  echo "::error::README capability contract matrix header is missing: $contract_header"
  failed=true
fi

contract_features=(
  "Agent session/profile"
  "Files read/list"
  "Files write"
  "Search"
  "Settings/session/navigation"
  "Archive"
  "Preview/Document"
  "Workbench/EditorProvider"
  "Updater"
  "Git/SVN supported operations"
  "Git advanced operations"
  "Agent settings/diagnostics"
  "Agent review writes"
  "Mindmap provider lifecycle"
  "Context-menu VCS/tool catalog"
  "Devices/Shell namespace"
  "UI layout/focus/motion"
)

release_blocking_rows=0
for feature in "${contract_features[@]}"; do
  row_count="$(grep -Fc "| $feature |" "$matrix" || true)"
  if [[ "$row_count" -eq 0 ]]; then
    echo "::error::Capability contract matrix is missing: $feature"
    failed=true
    continue
  fi
  if [[ "$row_count" -gt 1 ]]; then
    echo "::error::Capability contract matrix contains duplicate rows: $feature"
    failed=true
    continue
  fi
  row="$(grep -F "| $feature |" "$matrix")"
  IFS='|' read -r _ row_feature capability_ids cli mcp windows_ui macos_ui status _ <<< "$row"
  capability_ids="$(xargs <<< "$capability_ids")"
  cli="$(xargs <<< "$cli")"
  mcp="$(xargs <<< "$mcp")"
  windows_ui="$(xargs <<< "$windows_ui")"
  macos_ui="$(xargs <<< "$macos_ui")"
  status="$(xargs <<< "$status")"

  for cell in "$capability_ids" "$cli" "$mcp" "$windows_ui" "$macos_ui" "$status"; do
    if [[ -z "$cell" ]]; then
      echo "::error::Capability contract matrix has an empty cell: $feature"
      failed=true
    fi
  done

  case "$status" in
    已迁移)
      if [[ "$capability_ids" == "-" || "$cli" != "已覆盖" || "$mcp" != "已覆盖" ]]; then
        echo "::error::Migrated capability lacks capability/CLI/MCP evidence: $feature"
        failed=true
      fi
      if [[ "$windows_ui" != "已迁移" || "$macos_ui" != "已迁移" ]]; then
        echo "::error::Migrated capability lacks Windows/macOS UI evidence: $feature"
        failed=true
      fi
      ;;
    release-blocking)
      if [[ "$cli" == "已覆盖" && "$mcp" == "已覆盖" && "$windows_ui" == "已迁移" && "$macos_ui" == "已迁移" ]]; then
        echo "::error::release-blocking row has no remaining direct/deferred evidence: $feature"
        failed=true
      fi
      release_blocking_rows=$((release_blocking_rows + 1))
      ;;
    system-native例外)
      if [[ "$capability_ids" != "-" || "$cli" != "不适用" || "$mcp" != "不适用" ]]; then
        echo "::error::System-native exception must explain why CLI/MCP are not applicable: $feature"
        failed=true
      fi
      ;;
    ui-only)
      if [[ "$capability_ids" != "-" || "$cli" != "不适用" || "$mcp" != "不适用" ]]; then
        echo "::error::UI-only exception must explain why CLI/MCP are not applicable: $feature"
        failed=true
      fi
      ;;
    *)
      echo "::error::Unknown capability contract status '$status' for: $feature"
      failed=true
      ;;
  esac
done

if [[ "$failed" == true ]]; then
  exit 1
fi

echo "Feature matrix check passed."
if [[ "$release_blocking_rows" -gt 0 ]]; then
  echo "Release readiness audit: BLOCKED by $release_blocking_rows capability contract rows."
  if [[ "$release_readiness" == true ]]; then
    echo "::error::Release readiness failed because release-blocking contract rows remain."
    exit 1
  fi
else
  echo "Release readiness audit: no release-blocking capability contract rows."
fi
