# W · Live / 交付验收清单（2026-12-16：A+B 批次后）

> 面向发布前人工/半自动核对。自动门禁仍是 `cargo fmt --check`、`cargo clippy --workspace --exclude freehand-desktop --all-targets -- -D warnings`、
> `cargo xtask check`、`pwsh -File build.ps1 test`（全量）与 `tools/parity*.py`（有 Python 时）。

## 1. 构建与分发
- [ ] Windows NSIS：`pwsh -File desktop\scripts\package-exe.ps1 -ProductVersion <x.y.z>` → `dist\installer\FreeHand_<ver>_x64-setup.exe` + `version.json`（SHA256 核对）。
- [ ] Windows 便携：`pwsh -File tools\package-portable.ps1 -Version <x.y.z>` → `dist\freehand-rs-portable-<ver>-win-x64.zip`（含 `freehand.exe`/`freehand-rs.exe`/`web/`/README/LICENSE，解压即用）。
- [ ] Linux musl：push tag 或手动触发 `linux-release` workflow → 生成并附到 Release 的 `freehand-rs-linux-x86_64.tar.gz(.sha256)`。
- [ ] Linux 一行安装：`curl -fsSL https://raw.githubusercontent.com/YoungWa1/FreeHand-rs/main/scripts/install.sh | sh` → `~/.local/bin/freehand-rs --version`（在 x86_64 Linux 上）。
- [ ] 源码 zip：`pwsh -File tools\package-source.ps1 -Out dist\freehand-rs-src-<ver>.zip`（不含 `.git`/`target`/`dist`）。

## 2. 桌面安装/更新
- [ ] 安装器完成页出现「运行 FreeHand-rs」复选框（默认勾选），勾选后以普通用户令牌启动（非管理员）。
- [ ] 旧 `FreeHand` 安装（Uninstall\FreeHand）被检测并静默卸载后再装 `FreeHand-rs`；旧 `%LOCALAPPDATA%\FreeHand\.freehand-home` 自动迁移到 `FreeHand-rs`。
- [ ] 关于页显示 `FreeHand-rs <APP_VERSION>`；点「检查更新」→ 有新版本时出现「安装更新」按钮 → 下载后 SHA256 校验并启动安装器。
- [ ] 菜单「检查更新…」出现 Install update / Later 确认框；`--yolo` 仅影响审批门不影响更新。

## 3. 可选层 `freehand-rs`
- [ ] `freehand-rs --setup`：选 1–6 预设（含 **OpenRouter 免费** / **魔搭免费额度**；后者默认日预算 2000 并要求模型名）；密钥走 `freehand login`；`extras.json` 写入 route/default_route/daily_budget。
- [ ] `freehand-rs --doctor`：核心程序/auth.json/路由密钥/审批门均 ok；无路由或坏 auth.json 明确 `[x]`。
- [ ] `freehand-rs --report`：显示路由统计 + **会话统计**（会话数/有 meta 数/模型与工具调用/输入输出 tokens/缓存命中%/成本/状态分布）；空 HOME 友好提示。
- [ ] 审批门：`mode:"deny"` 拒绝危险命令（exit 126）；`mode:"ask"` 在真实终端提示 y/N（60 s 无应答拒绝，无 tty 拒绝）；`--yolo` 放行；`layer=="stream"` 永不换路。
- [ ] 路由池（真 provider 或两假 provider）：401/402/403/404 在同一次调用内切下一家并按状态冷却；429/5xx 走 turn 重试，连续 2 次失败后冷却换家；400/422 不换路（交核心恢复）；每次尝试计日预算；`--routes` 显示 `last=` 最近错误。
- [ ] 真实冒烟脚本要点（node 两假服务）：A 端口返回 401 + `invalid_api_key`，B 端口返回正常 Chat SSE；A 收到 `model=m1`、B 收到 `model=m2`；`extras-state.json` a.fail=1/冷却、b.ok=1。

## 4. 性能基线
- [ ] `node tools/bench-long-session.mjs --bin <freehand> --messages 500 --samples 3 --json benchmarks/long-session-<date>.json`：cold vs warm（history mtime+len 缓存）与响应字节数正常。
- [ ] `node tools/bench-compare.mjs benchmarks/results-<old>.json benchmarks/results-<new>.json`：成对表格无回归（B vs A 为负=更快）。
- [ ] `tools\bench.py`（需 Python）可复跑 version/headless_reply/headless_bash/web_start/web_ping/web_page 与 RSS。

## 5. 文档一致性
- [ ] `cargo xtask check`（NUL / README 测试数 / web MANIFEST / 补丁重放）。
- [ ] 改动登记：`docs/18` L-70…L-72、`docs/07` 台账 243–245、`docs/26` §10、`docs/28`、`docs/benchmarks.md`、`docs/25`。
