# 阶段调整：先做前端与桌面端，再启动 Rust 重构

> **历史文档（2026-12-23 更新）：桌面壳已由 Tauri v2 改回 **Electron + TypeScript**；本文保留 Phase 0 当时的决策与实测记录。**

## 1. 决策

原计划是"一次性把 Python 版整体重写成 Rust"。现调整为两阶段：

```
Phase 0（先做）  在现有 Python 项目上：把前端做好 + 用 Tauri 做出桌面端
Phase 1（后做）  Rust 重构（本文档 00–07 的全部内容仍然有效，作为 Phase 1 的输入）
```

**Phase 0 不写 Rust 后端**。后端仍然是现有的 Python `freehand web --background`；Rust 只用于 Tauri 外壳（窗口、IPC、更新、打包）。

## 2. 为什么这个顺序更好

### 2.1 用真实产品验证 Tauri 方案

`03-interfaces-desktop-tauri.md` 与 `06-impl-desktop.md` 里有大量**只能靠实机确认**的点，全部被标记为 ⚠spike：

- `capabilities.remote.urls` 能否接受端口通配 `http://127.0.0.1:*`（daemon 每次 `bind(0)` 换端口）—— 这是 Day-1 阻塞级风险；
- `showInactive` 的等价物、`accept_first_mouse`、运行时改 updater endpoints、`screenshot()`、五按钮自定义对话框；
- 拖拽 shim 能否真的不改 `app.js` 就拿到路径。

在 Phase 0 用一个能跑的 Python 后端去撞这些点，成本远低于在 Rust 重构中途撞到——那时候排错要同时怀疑"是 Tauri 的问题还是我 Rust 移植写错了"。

### 2.2 一次性摸清前端与宿主的耦合

Rust 重构最大的隐藏成本不是后端，而是前端。前端的真实处境是分层的：

- **浏览器场景**：可以零改动；
- **桌面场景**：不可能零改动。`app.js` 依赖 Electron 专属能力（`desktop.platform` 分支、preload 桥的 9 invoke / 4 send / pathFor 与 onCommand、`-webkit-app-region`、`webUtils.getPathForFile`），Tauri 没有一一对应物。

这些耦合点现在被 `spec-frontend` 的宿主依赖矩阵逐条挖出来。Phase 0 把适配层（`tauri-shim.js` + Tauri commands/events）做出来并跑通，Phase 1 就只需要换后端。

### 2.3 产品先可用

Phase 0 结束时，用户拿到的是一个能装、能自动更新、体验与原 Electron 版一致的桌面应用——而不是一份"重构完成后才能用"的承诺。

## 3. Phase 0 的范围

| 工作项 | 内容 | 产出 |
|---|---|---|
| 前端宿主适配 | 按宿主依赖矩阵，新增 `tauri-shim.js` 与 Tauri commands/events，尽量不改 `app.js` | 适配层 + 逐项冒烟 |
| Tauri 外壳 | 窗口、单实例、菜单、窗口状态、通知第二窗口、通知音、缩略图、拖拽、外部链接 | 可运行的桌面应用 |
| sidecar 集成 | 用现有 `freehand web --background`；读取 stdout 首行 JSON；`~/.freehand/web.json` 复用与 `/api/ping` 重启 | 与原 Electron 版等价的进程守护 |
| 打包与更新 | `tauri-action` 四平台产物、`latest.json`、minisign 签名、开发态跳过更新 | 可分发安装包 |
| 前端本身的问题 | `spec-frontend` 报告里发现的前端缺陷（若有）按优先级修 | 修复清单 |

**明确不做**：不重写后端、不改前端业务逻辑、不动 transcript/runtime 契约。

## 4. Phase 0 的验收门槛

1. **桌面应用可安装、可启动、可自动更新**（Windows 优先，再 macOS/Linux）；
2. **关窗不中断进行中的 turn**（后端比 app 活得久）；
3. **二次启动唤起已有窗口**（单实例）；
4. **前端在浏览器场景仍可零改动运行**（`freehand web` + 原版 `web/`）；
5. **适配层逐项冒烟通过**：拖拽取路径、剪贴板、取图、通知音、外部链接、文件预览、`__terminal__`；
6. **Day-1 阻塞项已验证**：`remote.urls` 端口通配（通过或走退路 B：自建 loopback 控制口 + fetch 桥）。

## 5. 与 Phase 1 的衔接

Phase 0 的产物**直接成为 Phase 1 的既有资产**：

| Phase 0 产出 | Phase 1 复用方式 |
|---|---|
| Tauri 外壳与 IPC 契约 | 原样保留，只把 sidecar 从 Python 二进制换成 Rust 二进制 |
| `tauri-shim.js` 与适配层 | 原样保留（前端不变） |
| 打包与更新流水线 | 原样保留（只换被打包的二进制） |
| sidecar 启动契约（首行 JSON、ping、web.json） | Rust 后端必须逐字实现同一契约 |
| 宿主依赖矩阵 | 变成 Rust 后端必须满足的接口清单 |

也就是说，Phase 0 做完之后，Phase 1 的 M7（Desktop）几乎不需要重做——这正是先做的最大收益。

## 6. 风险

| 风险 | 应对 |
|---|---|
| Tauri 的 `remote.urls` 端口通配不可行 | Day-1 先验证；不可行则走退路 B（自建控制口 + fetch 桥 + Origin 校验） |
| 适配层被迫改 `app.js` | 允许，但要收敛到最小集合，并逐条记录；这些改动在 Phase 1 仍然有效 |
| 现有 Python 后端的 daemon 行为不稳 | `daemon.py` 已有 `web.json` + build hash + ping 重启，先用；不稳则在 Phase 0 修 Python 侧 |
| 打包签名证书申请周期 | 尽早启动；无证书时先出未签名产物做内部验收 |
| Phase 0 与上游同步演进冲突 | 前端改动尽量以新增文件为主；必须改 `app.js` 时记录行号，便于后续 rebase |
