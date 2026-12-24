# 桌面端实现手册（历史：Tauri v2；2026-12-23 已回到 Electron + TypeScript）

> 已归档至 `docs/archive/06-impl-desktop.md`。

原因：本文是等价期逐行转录/实现对照材料，行号锚点已随上游版本漂移；行为等价以 `docs/18` 为准，状态机以 `docs/23` 为准；需要时请查 `vendor/freehand-0.1.5` 原件。

现行 Electron + TypeScript 桌面壳：源码 `desktop/src/*.ts`（`main.ts`/`preload.ts`/`updates.ts`/`notice.ts`/`recovery.ts`/`development.ts`），构建/测试与打包见 `docs/25` §6，安全边界见 `docs/26` §5。

实现方法/差异见 `docs/18-implementation-differences.md` 与 `docs/23-equivalence-state-machines.md`；
验收见 `docs/11-acceptance.md`；契约见 `docs/archive/contract.draft.md`。
