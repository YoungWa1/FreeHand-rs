# 性能基准记录

本目录保存可复现的离线性能证据。当前主入口是 `tools/perf/perf-suite.mjs`；它不访问模型或外网，只启动真实
`freehand-rs`/`freehand` 二进制和本机回环 HTTP 服务。

## 快速运行

```powershell
node tools\perf\perf-suite.mjs `
  --bin "$env:CARGO_TARGET_DIR\release\freehand-rs.exe" `
  --samples 5 --warmup 2 --messages 2000 `
  --json benchmarks\results\perf.json `
  --label "windows release"
```

省略 `--bin` 时依次查找 `CARGO_TARGET_DIR`（或仓库 `target`）下的 release、debug 统一运行时/CLI。
本机冒烟可用 debug 二进制：

```powershell
node tools\perf\perf-suite.mjs --bin "$env:CARGO_TARGET_DIR\debug\freehand-rs.exe" `
  --samples 3 --warmup 1 --messages 2000 --json benchmarks\results\perf-debug.json
```

脚本退出码：`0` 成功；`2` 参数或运行错误；`3` 候选项超过基线回归阈值。

## 测量项

| 名称 | 说明 |
|---|---|
| `cli_version_cold` / `cli_version_warm` | 每个样本启动真实进程执行 `--version`；cold 是本轮首次调用，warm 先丢弃 `--warmup` 次再采样 |
| `cli_help_cold` / `cli_help_warm` | 同上，执行 `--help`，覆盖 CLI 参数解析和启动路径 |
| `web_background_to_ping` | `freehand web --background --json` 启动到带 Bearer 认证的 `GET /api/ping` 返回 200 的完整墙钟时间 |
| `web_daemon_peak_rss` | 守护进程峰值工作集（Windows `PeakWorkingSet64`，Linux `/proc/<pid>/status` `VmHWM`，macOS `ps rss`） |
| `long_session_read_cold` | 对全新 2,000 条消息合成会话执行首次 `GET /api/sessions/<sid>` |
| `long_session_read_warm` | 同一会话预热后重复读取，反映磁盘/服务端缓存命中路径 |
| `long_session_export_md` | 同一长会话执行 `GET /api/sessions/<sid>/export?format=md` |
| `sessions_list_long` | 子进程执行 `sessions list --all`，并覆盖无 `preview` 时的 transcript 标题回退 |
| `sessions_export_cli_long` | 子进程执行 `sessions export <sid>`，将完整 Markdown 输出到管道 |

每个用例的 `samples` 是排序后的原始样本；同时输出 `n`、`p50`、`p95`、`min`、`max`、`mean`。CLI 的 cold
用例定义为各形态首次调用，warm 用例使用完整 warmup + 多轮采样。所有临时 `FREEHAND_HOME`、工作目录和合成
session 都位于隔离目录，并在退出时清理。

## JSON 与基线

每份记录包含：

- `schema_version`、`generated_at`、`commit`、`label`；
- `binary`：路径、字节数、SHA256；
- `environment`：平台、OS 版本、架构、CPU、内存、Node 版本；
- `parameters`：采样数、warmup、消息数；
- `results`：各用例的原始样本、p50/p95 与单位；
- `details`：响应字节数、长会话 fixture 大小和守护进程峰值 RSS。

回归比较示例：

```powershell
node tools\perf\perf-suite.mjs --bin <freehand-rs> `
  --baseline benchmarks\perf-baseline.example.json --max-regression-pct 25 `
  --json benchmarks\results\perf-candidate.json
```

比较逻辑优先读取新格式的 `results.<case>.p50`，也兼容旧记录的 `results.<case>.median`、
`cold_ms` 和 `warm_median_ms`。任一共通用例的 p50 相对基线增长超过阈值即返回退出码 3；基线独有的旧用例
会列为 `missing candidate`，不会误判为通过或失败。若基线带环境元数据且平台/架构与当前机器不同，脚本会
直接拒绝比较，避免把不同 runner 的数字混在一起。

`benchmarks/perf-baseline.example.json` 是当前工作树在 Windows debug 二进制、2,000 条消息下的**基线格式样例**，
不是跨机器发布阈值。正式比较应在同一 OS/架构/runner 类别内进行，建议默认阈值 `25%`；CI 的 `perf` workflow
会在同一分支上一次成功产物的基础上使用该默认值。

既有长会话脚本与轻量成对比较仍保留：

```powershell
node tools\bench-long-session.mjs --bin <freehand-rs> --messages 2000 --samples 3 --json benchmarks\results\long.json
node tools\bench-compare.mjs benchmarks\perf-baseline.example.json benchmarks\results\perf-candidate.json --max-regression-pct 25
```

## CI

`.github/workflows/perf.yml` 只在每周定时和 `workflow_dispatch` 运行：构建 release 统一运行时，执行本套件，
将 `perf.json` 作为 `perf-result` artifact 保存 90 天。首次运行没有旧产物时建立基线；之后下载同分支最近一次
成功 artifact 作为 `--baseline`，并按 `max_regression_pct`（默认 25）执行回归门禁。

脚本自身测试：

```powershell
node --test tools\perf\perf-suite.test.mjs
```
