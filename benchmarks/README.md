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

脚本退出码：`0` 成功；`2` 参数或运行错误；`3` 候选项超过基线回归门禁。

## 门禁口径（R7-10，fail-closed）

- **基线缺失即失败**：指定 `--baseline FILE` 但文件不存在或无法解析时，脚本以退出码 2 失败，不再静默跳过比较。
  确需首次建立基线时显式传 `--bootstrap`：本次记录会写入 `bootstrap: true` 与
  `comparison.bootstrap: true`（以及 `bootstrap_reason`），不会被误当成受门禁保护的对比。
- **回归 = 相对阈值 + 绝对余量同时超过**：默认 `--max-regression-pct 15`，并且候选 p50 的绝对增量还必须超过
  该用例的绝对余量才判 `REGRESSION`（避免 20ms 级启动耗时上 15% ≈ 3ms 的调度噪声误报）：

  | 用例 | 绝对余量 |
  |---|---|
  | `cli_version_cold` / `cli_version_warm` / `cli_help_cold` / `cli_help_warm` | 5 ms |
  | `web_background_to_ping` | 200 ms |
  | `web_daemon_peak_rss` | 8 MiB |
  | `long_session_read_cold` | 30 ms |
  | `long_session_read_warm` | 10 ms |
  | `long_session_export_md` | 20 ms |
  | `sessions_list_long` / `sessions_export_cli_long` | 50 ms |
  | 其它/旧格式用例 | 0（仅相对阈值） |

  每个比较行输出 `delta_pct`、`abs_delta`、`abs_limit` 与 `status`。
- **环境校验**：记录 `environment.schema_version = 2`，包含 `platform`、`arch`、`os_type`、`os_release`、
  `os_version`、`cpu_model`、`cpu_count`、`cpu_speed_mhz`、`total_memory_bytes`、`free_memory_bytes`、`node`。
  比较前检查基线环境：`platform`/`arch` 不一致直接失败；`os_type`、`cpu_count`、`total_memory_bytes` 不一致默认
  也失败（可用 `--allow-env-mismatch` 降级为警告并写入记录）；`cpu_model`、`os_release`、`os_version`、
  `cpu_speed_mhz` 只作 advisory 警告。旧基线缺少的字段按兼容处理（不参与比较），不会破坏旧基线格式。
- **冷启动标注**：`cli_*_cold` 是各形态的首次调用（进程内无法重置 OS 文件缓存），保持单样本但显式标注：
  `results.<case>.sampling = "single-first-invocation"`、`annotation` 与 `parameters.cold_annotation`；
  `warm` 用例为 `--warmup` 丢弃 + `--samples` 采样。冷启动单样本不参与“多采样”解读。

## 测量项

| 名称 | 说明 |
|---|---|
| `cli_version_cold` / `cli_version_warm` | 每个样本启动真实进程执行 `--version`；cold 是本轮首次调用（单样本并标注），warm 先丢弃 `--warmup` 次再采样 |
| `cli_help_cold` / `cli_help_warm` | 同上，执行 `--help`，覆盖 CLI 参数解析和启动路径 |
| `web_background_to_ping` | `freehand web --background --json` 启动到带 Bearer 认证的 `GET /api/ping` 返回 200 的完整墙钟时间 |
| `web_daemon_peak_rss` | 守护进程峰值工作集（Windows `PeakWorkingSet64`，Linux `/proc/<pid>/status` `VmHWM`，macOS `ps rss`） |
| `long_session_read_cold` | 对全新 2,000 条消息合成会话执行首次 `GET /api/sessions/<sid>` |
| `long_session_read_warm` | 同一会话预热后重复读取，反映磁盘/服务端缓存命中路径 |
| `long_session_export_md` | 同一长会话执行 `GET /api/sessions/<sid>/export?format=md` |
| `sessions_list_long` | 子进程执行 `sessions list --all`，并覆盖无 `preview` 时的 transcript 标题回退 |
| `sessions_export_cli_long` | 子进程执行 `sessions export <sid>`，将完整 Markdown 输出到管道 |

每个用例的 `samples` 是排序后的原始样本；同时输出 `n`、`p50`、`p95`、`min`、`max`、`mean`。所有临时
`FREEHAND_HOME`、工作目录和合成 session 都位于隔离目录，并在退出时清理。

## JSON 与基线

每份记录包含：

- `schema_version`、`environment_schema_version`、`generated_at`、`commit`、`label`（bootstrap 时另含 `bootstrap: true`）；
- `binary`：路径、字节数、SHA256；
- `environment`：平台、OS 类型/版本、架构、CPU 型号/核数/主频、内存、Node 版本；
- `parameters`：采样数、warmup、消息数、`max_regression_pct`、冷启动说明；
- `results`：各用例的原始样本、p50/p95 与单位；
- `details`：响应字节数、长会话 fixture 大小和守护进程峰值 RSS；
- `comparison`（带基线运行时）：基线路径、阈值、逐用例行、环境校验结果。

回归比较示例（用同机器实测基线）：

```powershell
node tools\perf\perf-suite.mjs --bin <freehand-rs> `
  --baseline benchmarks\perf-baseline-0.2.2-win-release.json --max-regression-pct 15 `
  --json benchmarks\results\perf-candidate.json
```

比较逻辑优先读取新格式的 `results.<case>.p50`，也兼容旧记录的 `results.<case>.median`、
`cold_ms` 和 `warm_median_ms`。基线独有的旧用例会列为 `missing candidate`，不会误判为通过或失败。

### 本目录文件

- `perf-baseline-0.2.2-win-release.json`：**实测**基线——FREEHAND 0.2.2 Windows x64 release 统一运行时
  （`freehand-rs.exe`，commit `9fefd3e`，SHA256 见文件 `binary.sha256`），本机（Windows 10 LTSC 2021，
  i7-11700F 16 线程，64 GB RAM，Node v24.19.0），`--samples 5 --warmup 2 --messages 2000`，生成时间
  `2026-12-31T00:56:29Z`。数值只适用于同类机器/同一二进制；换机器请按环境校验重新建立基线。
- `perf-baseline.example.json`：早期 Windows **debug** 二进制的“基线格式样例”（commit `065a96c`），不是发布阈值，
  仅用于展示旧格式兼容。
- `results-2026-12-15.json`、`long-session-2026-12-16/18.json`、`release-0.1.6.13.json`：历史记录，保留追溯。

既有长会话脚本与轻量成对比较仍保留：

```powershell
node tools\bench-long-session.mjs --bin <freehand-rs> --messages 2000 --samples 3 --json benchmarks\results\long.json
node tools\bench-compare.mjs benchmarks\perf-baseline.example.json benchmarks\results\perf-candidate.json --max-regression-pct 15
```

## CI

`.github/workflows/perf.yml` 只在每周定时和 `workflow_dispatch` 运行，矩阵包含 `ubuntu-latest` 与
`windows-latest`：各自构建 release 统一运行时，执行本套件，并把 `perf.json` 作为 `perf-result-<os>` artifact
保存 90 天。门禁为 fail-closed：

- 下载同分支最近一次成功的同平台 `perf-result-*` artifact 作为基线；找不到或下载失败时**任务失败**，除非
  手动 dispatch 显式勾选 `bootstrap=true`（此时向脚本传 `--bootstrap`，记录被标记为 bootstrap）。
- 默认 `max_regression_pct = 15`（加绝对值余量），环境不匹配默认失败。
- `perf-result-windows` 与 `perf-result-ubuntu` 分属不同 artifact 名，不会跨平台比较。

脚本自身测试（已接入 `.github/workflows/ci.yml` 的 `js` 与 `tools` job）：

```powershell
node --test tools\perf\perf-suite.test.mjs
```
