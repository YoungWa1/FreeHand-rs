# acceptance/ —— 验收自查的配置与口径

`tools/acceptance.py` 把 `docs/11-acceptance.md` 的 119 条判据逐条建模，能机械判定的现场判定，判不了的如实标注。
本目录只放口径说明与生成物，不放判据副本：**编号、标题、数量一律从 `docs/11-acceptance.md` 解析**，文档改了这里跟着变。

## 用法

```
python tools/acceptance.py                 # 人读表
python tools/acceptance.py --json          # 机读（stdout 只有 JSON）
python tools/acceptance.py --json --out report.json   # 直接写 UTF-8 文件（绕开 PowerShell 重定向编码）
python tools/acceptance.py --strict        # 有 auto-fail 退出 1；unknown 只警告
```

被管道/捕获时脚本按 UTF-8 写 stdout，交互终端保持控制台代码页；需要强制时设 `PYTHONIOENCODING=utf-8`。

## 四类状态

| 状态 | 含义 |
|---|---|
| `auto-pass` | 本脚本对该判据的机械可判定部分做了断言，且成立 |
| `auto-fail` | 做了断言，且不成立 |
| `manual` | 判据需要人、窗口、指针、真实进程或另一套运行时才能判；表内给出具体理由 |
| `unknown` | 判据表述本身无法机械化（未给可观测期望值、或引用了不存在/不可执行的场景集合） |

## 证据强度（`--json` 的 `strength`）

同一状态下证据的强度不同，脚本不混为一谈：

| strength | 含义 |
|---|---|
| `static` | 读源码/文档/哈希后直接断言（例如路由表覆盖、静态资源哈希、501 占位） |
| `existence` | 断言"该判据对应的测试/夹具存在且含指定断言"，**不代替**运行 `cargo test` |
| `runtime` | 真的执行了命令并读退出码（目前只有 `gen_fixtures.py --check`） |

`auto-pass` 不等于"整条判据已验收"：表格的"证据"列写明本脚本实际验证了什么。
需要运行时的判据若只做到 `existence`，`manual` 的理由里会同时注明"对应测试已存在"。

## 与 `tools/selfcheck.py` 的分工

| | `selfcheck.py` | `acceptance.py` |
|---|---|---|
| 面向 | 提交前防回归 | 验收时逐条勾 |
| 断言 | 文档数字与树一致、死代码、数据流、未接线模块 | 119 条判据的状态、路由覆盖、501、夹具契约、`A-M8-*` 用例 |
| 退出码 | `--strict` 有问题是 1 | `--strict` 有 `auto-fail` 是 1；`unknown` 只警告 |
| 重叠 | 测试数、UPSTREAM.lock、web 哈希 | 同源但独立实现，两边都跑才说明"文档与判据同时成立" |

重叠不是冗余：`selfcheck` 判"自洽"，`acceptance` 判"对得上判据"。两者口径不同，任何一边漂了另一边仍应能报警。

## 不做的事

- 不启动服务/窗口/安装包，不跑 `cargo test`，不访问网络（`gen_fixtures --check` 只读本地上游 checkout）。
- 不把"没验证"写成通过：`manual`/`unknown` 必须给理由，理由跟着判据走，不按前缀糊弄。
- 不修改 `docs/`、`crates/`、`tools/selfcheck.py`。
