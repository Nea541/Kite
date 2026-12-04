# Issue #295 macOS multi-document tab evidence

Functional macOS evidence for
[#295](https://github.com/wyz541/Kite/issues/295), captured on a physical Mac.
This is not a release-gate signature and does not close the Windows or final
physical gates.

## Host

- Date: 2026-12-03
- Host: MacBook Pro `MacBookPro18,2`, Apple M1 Max, 64 GB
- OS: macOS 27.0.1 build `26A434`
- Hypervisor marker: `kern.hv_vmm_present = 0` (physical Mac)
- Source commit: `060fc21ee06344c9faab64703846638b34b7884d`, rebased onto
  `60314a9ace04a0a4e4e6d3b5919d0f5993fe5cc1` so the capability, scene/history,
  and dense Canvas integration remain in the same runtime.
- Runtime: debug `Kite.app` built by `apps/macos/build.sh` from the committed
  Swift sources, copied to a unique acceptance `CFBundleIdentifier` and
  ad-hoc signed so it can run beside another active dev instance. Executable
  hashes and the built-app hash are recorded in `manifest.json`.

## Captures

- `macos-mindmap-tabs-3.png`: one Mindmap window with three native document
  tabs (`issue-295-primary.xmind`, `issue-295-secondary.xmind`,
  `issue-295-tertiary.xmind`). The active tab is the secondary document. The
  capture backend was `screencapture`; the readiness record reports
  `tabbedWindowCount: 3` and the three live window titles.
- `macos-mindmap-restore-tabs.png`: the same three-tab window after replaying a
  remembered session that also contained one missing path. The captured tab
  group has three tabs and the report records the invalid path plus the
  restored per-tab sheet indices.

## Programmatic assertions in the captured runs

`tabs-3.report.json` records these checks as `true`:

- three distinct document tabs in one window;
- dirty state isolated while one tab has an active inline edit;
- undo state isolated when the primary tab undoes its own edit;
- Inspector note/draft state isolated;
- sheet state isolated after switching the primary tab to sheet 2;
- symlink duplicate open activates the existing tab;
- hardlink duplicate open activates the existing tab;
- Save As refuses symlink and hardlink targets already open in another tab;
- Save As to the current path uses the guarded save path;
- window titles match the document tab titles.

`restore.report.json` records these checks as `true`:

- three valid tabs restored;
- per-tab sheet index restored (primary sheet index 1, others 0);
- the recorded active tab restored;
- the missing path reported exactly once;
- one window with three tabs after restore.

The missing-path warning is surfaced by the controller's `NSAlert`; the report
binds the tested missing path to that restore result. This run does not claim a
pixel capture of the modal alert itself.

## Reproduction

```bash
KITE_MINDMAP_ACCEPTANCE_APP=/path/to/KiteMindmapDev \
  bash scripts/acceptance/mindmap_screenshots_macos.sh
```

`manifest.json` records the host, physical-Mac marker, source commit, runtime
hashes, capture backends, image/report hashes, and dimensions.
