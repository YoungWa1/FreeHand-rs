# 性能与内存基准（现行：`tools/perf/perf-suite.mjs`；`bench-long-session.mjs`/`bench-compare.mjs` 为辅助/历史，旧 `tools/bench.py` 已归档）

可复现的性能/内存测量：用**真实二进制** + 本机回环脚本化 provider（不访问任何真实 API），记录每项的
墙钟时间与峰值 RSS（Windows 走 `K32GetProcessMemoryInfo` 的 `PeakWorkingSetSize`；Linux 走 `wait4` 的
`ru_maxrss`，macOS 读 `getrusage` 字节值）。每次采样使用全新的 `FREEHAND_HOME` 与工作目录，先丢弃
`--warmup` 次再计时 `--samples` 次，报告取中位数并给出最小/最大；JSON 保留全部原始样本。

## 复现

```powershell
. .\env.ps1
pwsh -File build.ps1 build --release -p freehand-cli
node tools/perf/perf-suite.mjs --bin "$env:CARGO_TARGET_DIR\release\freehand.exe" --samples 5 --json benchmarks\results-0.2.2-windows.json
node --test tools/perf/perf-suite.test.mjs
```

`--bin` 省略时依次找 `%CARGO_TARGET_DIR%\release|debug\freehand.exe`、`target\release|debug\freehand.exe`。
`--samples` 默认 7，`--warmup` 默认 1；Windows 与 POSIX（Linux/macOS）都可运行。

## 工作负载

| 名称 | 做什么 |
|---|---|
| `version` | `freehand --version`，从进程启动到退出 |
| `headless_reply` | `freehand -p "say hello" --api-base <回环>/v1 --model gpt-bench`，provider 直接返回一条已完成文本回复（1 次模型调用、无工具） |
| `headless_bash` | 同上，但 provider 首次返回一个 `bash` 工具调用（`echo hi`），第二次返回完成文本（2 次模型调用 + 1 次 shell） |
| `web_start` | `freehand web --background --json` 到打印出带 URL 的一行 JSON（守护进程绑定端口、写 `web.json`） |
| `web_ping` | 运行中的守护进程上 `GET /api/ping`（带 `Authorization: Bearer`） |
| `web_page` | 同上 `GET /` 到拿到第一个字节（页面首字节） |
| `headless_reply_peak` / `headless_bash_peak` | 上面两个 headless 运行的峰值 RSS |
| `web_daemon_peak` | 从 `web.json` 的 pid 读到的 web 守护进程峰值 RSS |

## 2026-12-15 结果（Windows 10.0.19044，`release`，thin LTO）

二进制：`freehand.exe` 21,999,616 B（sha256 `99ed126eab106c6a…`）；1 次预热 + 7 次测量；原始样本见
`benchmarks/results-2026-12-15.json`。

| workload | 中位数 | 最小 | 最大 |
|---|---:|---:|---:|
| version | 12.7 ms | 11.0 ms | 13.2 ms |
| headless_reply | 136.1 ms | 127.6 ms | 144.9 ms |
| headless_bash | 454.9 ms | 424.0 ms | 483.1 ms |
| web_start | 121.8 ms | 114.5 ms | 147.7 ms |
| web_ping | 11.0 ms | 3.9 ms | 22.6 ms |
| web_page | 0.9 ms | 0.6 ms | 24.8 ms |
| headless_reply_peak | 26.8 MiB | 26.8 MiB | 26.8 MiB |
| headless_bash_peak | 26.9 MiB | 26.8 MiB | 27.0 MiB |
| web_daemon_peak | 10.2 MiB | 10.2 MiB | 10.2 MiB |

## 怎样读这些数字（局限）

- 这些是**本机 harness 侧**的开销，不是模型速度；provider 是回环脚本，网络延迟被剔除。`headless_bash` 的大头是
  Git Bash 启动与 shell 往返（本机约 450 ms 里约 300 ms 属于它），不是 Rust 本体。
- 峰值 RSS 是整进程的工作集峰值（含共享页记账），不是独占内存；`web_daemon_peak` 通过 pid 打开进程读取，
  需要足够的查询权限，读不到时 JSON 里为 `null` 并在表格中显示 `n/a`。
- 样本来自一台有其它工作负载的机器，分布右偏（`web_ping`/`web_page` 的最大值就是冷启动那一两次）；小样本的
  max 不是生产尾延迟的可靠估计。要比较两个构建，在同一台机器上交替运行并把 `--samples` 加到 20 以上。
- **没有**测：Chrome/WebView 渲染、桌面壳启动、真实 API 往返、压缩/大上下文等 CPU 密集路径；这些需要浏览器
  自动化或真实额度，不在本工具范围。基准结果只作为"改动了没有变慢"的回归证据，不是发布门禁。
- 与上游 Python 实现或其它移植的对照不在本工具内；把 `--bin` 指向任何能接受同样 CLI 参数的可执行文件即可用
  同一套工作负载测它（上游 Python 在原生 Windows 上拒绝启动，因此 Windows 上无法直接对照）。

## 长会话恢复基准（`tools/bench-long-session.mjs`，Node，无需 Python）

借 hubbyhh6523/freehand-rs 的 `RESULTS.md` 场景（大 session 冷启动 `GET /api/sessions/<sid>`）：生成 N 条消息的合成 session
（`transcript.json` + `log/journal.jsonl` + `.state/meta.json`），启动真实 `freehand web --background`，计时首次（cold）与随后重复
（warm）读取，并输出响应字节数。

```powershell
node tools\bench-long-session.mjs --bin "$env:CARGO_TARGET_DIR\release\freehand.exe" `
    --messages 2000 --samples 3 --json benchmarks\long-session-2026-12-16.json --label "windows release 0.1.5.32"
```

- cold 反映完整解析 journal/构建 history 的成本；warm 反映 `control::history` 的 mtime+len 缓存（输出字节与重算一致）与 OS 缓存。
- 结果 JSON 字段：`cold_ms`、`warm_median_ms`、`samples_ms`、`response_bytes`、`transcript_bytes`、`journal_bytes`。
- 成对比较任意两份既有结果 JSON（历史 `tools/bench.py` 或本工具）：

```powershell
node tools\bench-compare.mjs benchmarks\results-old.json benchmarks\results-new.json --label-a old --label-b new
```
表格输出每个 case 的 A/B 中位数与 B 相对 A 的百分比（负值=更快/更小）；缺项显示 only A / only B。

### 长会话结果（2026-12-18，R5）

| 版本 / 二进制 | 消息数 | transcript | cold | warm 中位 | 加速 | JSON |
|---|---:|---:|---:|---:|---:|---|
| 0.1.5.32 release | 2,000 | 410 KiB | 116.6 ms | 13.3 ms | 8.8× | `benchmarks/long-session-2026-12-16.json` |
| 0.1.5.44 debug | 2,000 | 410 KiB | 375.7 ms | 53.1 ms | 7.1× | `benchmarks/long-session-2026-12-18.json` |
| 0.1.6.13 release（Electron + TS 壳的运行时） | 2,000 | 0.4 MiB | 116.7 ms | 13.1 ms | 8.9× | `benchmarks/release-0.1.6.13.json` |

**结论（`docs/28` §1.2/§1.3，先量后改）**：2,000 消息会话的冷恢复约 117 ms（release）— 376 ms（debug），warm 13—53 ms；恢复延迟相对一次模型调用可忽略，
因此 `transcript` 增量日志（§1.2）与 `sqlite` 会话索引（§1.3）**暂不实施**——待出现 10 万消息级真实会话或冷恢复成为可感知瓶颈时再立项；
在那之前磁盘契约保持与上游 `transcript.json` / `last_good` 的字节互操作。

## 0.2.2 Windows release 实测基线（2026-12-31，R7 工具链）

- 文件：`benchmarks/perf-baseline-0.2.2-win-release.json`；环境：win32 x64、Windows 10 Enterprise LTSC 2021 10.0.19044、i7-11700F（16 线程，2496 MHz）、64 GB RAM、Node v24.19.0；commit `9fefd3e`（工作区并行改动未纳入）；二进制 `freehand-rs.exe` 27,589,632 B（SHA256 `fb695adab7b6c1ccd44e936242e4ed51290147e06d286c030aec4a7cf9bf0e77`）。
- 采样参数：`--samples 5 --warmup 2 --messages 2000`；`cli_version_cold` 为单样本已标注（受冷缓存影响 263.28ms）。
- p50：`cli_version_cold 263.28ms`、`cli_version_warm 19.91ms`、`cli_help_cold 23.94ms`、`cli_help_warm 19.43ms`、`web_background_to_ping 138.22ms`（p95 151.56ms）、`web_daemon_peak_rss 11.7 MiB`、`long_session_read_cold 53.46ms`、`long_session_read_warm 9.65ms`、`long_session_export_md 11.71ms`、`sessions_list_long 52.15ms`、`sessions_export_cli_long 33.60ms`。
- 说明：基线用于 `perf-suite` 的 fail-closed/15%+绝对余量校验；该 release 二进制构建于 2026-12-30 15:30（对应 HEAD `9fefd3e`），R7-07/R7-08 性能改动合入后需重测刷新基线。
