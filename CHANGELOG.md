# 变更记录（CHANGELOG）

按版本倒序。更细的台账（条目编号、证据与验证）见 `docs/07-reconciliation.md` 与 `docs/16-upstream-tracking.md`。

## 未发布（main，2026-12-24）

- 迭代 `docs/30-iteration-2026-12-24.md` 第一批/第二批（台账 `docs/07` 289、290）：
  - 审批门：归一化 `$'…'`/`$IFS`、递归解释器链（`cmd /c`、`powershell -enc/-Command`、`bash -c`、`eval`、`xargs`）与组合开关，移除 `FREEHAND_REAL_BASH` 导出，workbench/TUI 入口统一，桌面首次启动默认 `deny`。
  - 更新通道：打包态忽略本地 feed 覆盖；无签名清单不自动下载/安装，仅手动确认并标注“未签名更新”；feed 版本必须匹配 release tag。
  - 发布与工程：`desktop/build` 入库；`release.ps1` 增加 `-DryRun`、`--fail-with-body`、同名资产替换、staged 安全检查与版本一致性校验；私钥卫生检查。
  - 门禁：验收 `existence` 档不再计入 auto-pass（119 = 25 实判 + 94 existence + 0 auto-fail）；空树负例；CI SKIP 计数、macOS 检查与 Linux 发布门禁。
  - 等价性/文档：SSE 混合换行分帧；`docs/18` 修正并补 L-104～L-107；`docs/07` 台账修复；治理文件与文档同步。

## 0.1.6.13（2026-12-23）

- Electron + TypeScript 壳无签名清单自动更新回退 Release 资产 SHA-256；全部中文文档；安装提示写明未做 Authenticode 签名与 SmartScreen 提示、安装前核对 SHA256。
- 安装包 `FreeHand_0.1.6.13_x64-setup.exe`（168,780,338 B，SHA256 `04a176a7f0b7fd03112b2fd3f6c010758e7d71270320e7cfb2df665d8f67d47e`）。

## 0.1.6.12（2026-12-23）

- Electron + TypeScript 桌面壳替代 Tauri v2（删除 Tauri 壳与 `freehand-desktop-core`）；无签名发布。
- 运行时/页面打入解包产物，`freehand-rs.exe` 为 sidecar；修复 Electron 壳自动更新仍要求签名清单的问题。

## 0.1.6.11（2026-12-23）

- 自动安装更新不再要求签名清单：有 `update-manifest.json(.sig)` 仍验签并用清单 SHA-256；无清单回退 Release 资产 `sha256`（须为 64 位 hex）；两者皆无仍拒绝自动下载。

## 0.1.6.10（2026-12-23）

- 前端 TypeScript 重构：源码迁入 `crates/freehand-server/web-src/*.ts`，`tools/web-types` 类型检查与类型擦除构建生成 `web/*.js`；补丁/MANIFEST/CI 同步。

## 0.1.6.9（2026-12-23）

- 输入栏插入/排队切换、自动标题补全、i18n 全量补齐；静态/验收/语料门禁迁入 `cargo test`（`freehand-gates`），移除 `xtask` crate。

## 0.1.6.5（2026-12-22）

- 验收矩阵全自动化（43 条 manual → 119 条自动检查器）；去掉运行中发消息确认弹窗；web 补丁/MANIFEST 同步。

## 0.1.6.3（2026-12-22）

- 0.1.6 parity 重录 124/124、`A-M9-06` auto-pass、模型图标内嵌、`serde` 安全升级、桌面许可与构建脚本。

## 0.1.6（2026-12-21）

- 上游基准升级到 0.1.6（`UPSTREAM.lock` 51 文件 / 23,718 行）；前端对齐与本地补丁重放；`docs/18` L-93 等差异登记。
