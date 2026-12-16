# parity 证据与复跑口径

本目录保存 `tools/parity.py` 全量跑出的报告，作为“登记输入上与上游 0.1.3 一致”的可复跑证据。

## 0.1.3 基线（2026-12-09 复跑，当前）

`parity-0.1.3-2026-12-09.json`（当前代码 + Windows 完全权限）：

| 套件 | 用例 | 通过 | 失败 | baseline drift |
|---|---|---|---|---|
| CLI | 39 | 39 | 0 | 0 |
| HTTP | 40 | 40 | 0 | 0 |
| SESSION | 5 | 5 | 0 | 0 |
| FUZZ | 40 | 40 | 0 | 0 |
| **合计** | **124** | **124** | **0** | **0** |

**与 2026-12-08 报告的两点差异（都已定位，不是放宽口径）：**

1. **重录了 2 条基线**（`cli-check-fake`、`session-py2rs-crash`）：它们录制于**沙箱阻断 Git Bash** 的环境
   （`cli-check-fake` 的 bash 步骤录成 `✗`、`py2rs-crash` 的 seed `bash sleep 20` 立即失败）。现在 Windows
   完全权限下 bash 可用，先按当前环境 `--update-baselines` 重录，再比较。
2. **修了一个真实缺口**：`session-py2rs-crash` 重录后仍失败，差异是 journal 的 `transcript_edit` 行缺
   `viewed`（`agent.py:1043` 写入，`viewed_images` 判断"模型只是在把图片放进上下文"）。`freehand-core::tokens`
   里早有 `viewed_images`，但 `freehand-agent::turn::adopt_edits` 没接线；补上后该用例通过。这正是 docs/15
   所说"实现完成却没人调用"的一类问题。

## 0.1.3 基线（2026-12-08，历史）

`parity-0.1.3-2026-12-08.json`：

| 套件 | 用例 | 通过 | 失败 | baseline drift |
|---|---|---|---|---|
| CLI | 39 | 39 | 0 | 0 |
| HTTP | 40 | 40 | 0 | 0 |
| SESSION | 5 | 5 | 0 | 0 |
| FUZZ | 40 | 40 | 0 | 0 |
| **合计** | **124** | **124** | **0** | **0** |

- 上游：`UPSTREAM.lock` 0.1.3（`E:\Agent\FreeHand`，45 文件 / 20,558 行 / tree `2bb5b71bdec8dec6`）。
- Port：`target/release/freehand.exe`，`--version = freehand 0.1.3`。
- 用例来源：`parity/cases/cli.json`（39）、`parity/cases/http.json`（6 组共 40）、`parity/cases/session.json`（5）；
  fuzz 的 40 条由 `tools/parity/fuzz.py` 按 `parity/cases/fuzz.json` 的 seed 生成（20 HTTP + 20 CLI）。
  因此 “cases 文件条目数” 与 “运行条数” 一致：39 + 40 + 5 + 40 = 124。

## 复跑

```powershell
$env:TEMP = $env:TMP = 'E:\Agent\.tmp-build'
$env:PARITY_RUST_BIN = 'E:\Agent\freehand-rs\target\release\freehand.exe'
$env:PYTHONIOENCODING = 'utf-8'
# 运行器需要上游依赖（httpx2/rich/prompt_toolkit）；本机两个 3.13.9 embed 都可用：
& E:\Agent\fh-audit-parity\pyembed\python.exe tools\parity.py --all --json --work-dir E:\Agent\fh-audit\pw
# 或：& E:\Agent\.py-embed\python.exe tools\parity.py --all --json --work-dir E:\Agent\fh-audit\pw
```

**`--work-dir` 必须与录制基线时相同**（当前为 `E:\Agent\fh-audit\pw`）。上下文类用例的 `preview` 是原始文本的
前 N 个字符，而原始文本含绝对 cwd 路径；换路径/换机器会改变截断位置，属于“假漂移”。换机器时先
`--update-baselines` 重录，再跑。

## 两条退役用例（不是“通过”，也不是“悄悄跳过”）

- `cli-check`：真实访问 `api.openai.com`，结果取决于宿主网络/TLS；语义由 `cli-check-fake`（脚本化 provider，
  覆盖模型列表、流、工具往返）承接。
- `cli-headless-bash`：需要可用的 Git Bash；录制台架的沙箱拒绝 MSYS 命名管道，**两侧 bash 都崩溃**且崩溃文本
  非确定。**bash 工具的端到端 parity 因此不再覆盖**；其契约由 `freehand-agent` 的
  `bash_lc_semantics` / `bash_tool` / `windows_bash` 单测承接（在能起 Git Bash 的机器上可复跑）。

理由同时写在 `tools/parity.py` 的 `NOTES` 里。

## 限度

parity 全绿的意思是：`UPSTREAM.lock` 锁定的上游之上，所有登记在 `parity/cases` 的输入，其可观测结果
（字节、退出码、响应、落盘文件）与上游相同。它**不是**“全部上游行为等价”，也不是“永远等价”——上游升级后
结论要重算。完整限度见 `docs/17-parity-strategy.md` §5/§6。
