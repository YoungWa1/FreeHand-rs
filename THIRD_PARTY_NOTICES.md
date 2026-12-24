# 第三方声明与上游归属

## 上游项目

本项目是 **microsoft/FreeHand**（Python，MIT License，Copyright (c) Microsoft Corporation）的 Rust 重写与产品化版本。
上游基线以只读方式放在 `vendor/freehand-0.1.6/`（随仓库分发；`UPSTREAM.lock` 钉住版本与文件指纹）。
上游自带的 `vendor/freehand-0.1.6/LICENSE` 与 `vendor/freehand-0.1.6/THIRD_PARTY_NOTICES.md` 保留原样，适用其自身及
其第三方组件。

## Rust 依赖

Rust 依赖的精确版本以 `Cargo.lock` 为准；许可证与来源策略见 `deny.toml`（许可证白名单、`unknown-git = "deny"`），
CI 通过 `cargo deny check`（`.github/workflows/ci.yml` 的 `deny` job）检查。

## Node / Electron / 前端工具链

构建与桌面壳依赖（`desktop/package-lock.json`、`tools/web-types/package-lock.json`、`tools/web-tests/package-lock.json`）
由 npm 锁文件固定版本；主要组件：Electron、electron-builder、TypeScript、jsdom。各组件许可证随包分发，以各自锁文件与
包内 `LICENSE` 为准。

## 打包分发

Windows 安装包（Electron 运行时 + NSIS 安装器）与便携包包含上述 Electron/Node 组件的二进制与许可文本；
NSIS 安装器由 `desktop/installer.nsi` 生成。安装包目前**未做 Authenticode 签名**（见 `docs/26-security.md`）。
