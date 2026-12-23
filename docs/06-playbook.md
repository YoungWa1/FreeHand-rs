# 实现手册：怎么原样实现，怎么验证

本文是**动手层**的入口。前面的 `00`–`05` 回答"是什么、要满足什么"；本文与 `06-impl-*.md` 回答"按什么顺序写、每个模块怎么写、每条怎么验"。

各模块的详细实现手册：

| 手册 | 覆盖 |
|---|---|
| [06-impl-core.md](06-impl-core.md) | 定价 / 配置 / tool_specs / prompt / token 估算 / 图标资源 |
| [06-impl-providers.md](06-impl-providers.md) | SSE、四类 provider、格式转换、wsclient、calltrace |
| [06-impl-agentloop.md](06-impl-agentloop.md) | Agent 状态机、transcript 生命周期、bash、重试取消、harbor |
| [06-impl-session.md](06-impl-session.md) | 会话存储、设置合并、context 块、OAuth、压缩、附件 |
| [06-impl-cli.md](06-impl-cli.md) | clap 命令面、headless、daemon、快照测试 |
| [06-impl-tui.md](06-impl-tui.md) | ratatui 渲染、折叠重排、输入时序、Windows 替换 |
| [06-impl-server.md](06-impl-server.md) | 57 条路由、SSE、静态快照、鉴权、并发 |
| [06-impl-desktop.md](06-impl-desktop.md) | 历史（Tauri）；现行 Electron + TypeScript 壳见 `desktop/src/*.ts` 与 `docs/25` §6 |
| [06-impl-extras.md](06-impl-extras.md) | workbench、快照、导出、MCP、计量、git 辅助 |

---

## 1. 实现的正确顺序：测试先行，但不是 TDD 教条

这个项目的验收完全建立在"与 Python 原版对账"上，所以顺序必须是：

```
① 从 Python 侧生成期望值  →  ② 写断言（此刻必然失败）  →  ③ 写实现  →  ④ 零差异
```

反过来的顺序（先写实现再补期望）会产生一个隐蔽陷阱：**人会不自觉地按自己的实现去写期望**，于是"测试通过"但行为已经漂了。为避免这一点，期望值只能由 `gen_fixtures.py` 从原版产生，**人工不得手写期望值**。

例外：Windows 原生能力（M9）没有原版可对照，那部分才允许手写期望，但必须与"共有语义"的测试分开存放，避免混淆。

## 2. 跨模块契约（谁给谁什么）

实现时最容易返工的地方不是模块内部，而是模块边界的契约假设不一致。下表是硬契约：

| 产出方 | 契约 | 消费方 | 一旦错的表现 |
|---|---|---|---|
| `core` | `Items = Vec<Value>`（保序）、`tool_specs() -> Vec<Value>` | 全部 | tool spec 少一个字段，模型行为整体改变 |
| `core` | `py_json_dumps` / `py_json_dumps_sorted` 两套序列化 | `runtime`、`session` | transcript 字节变、token 估算漂、上下文感知错 |
| `providers` | `complete(items, cfg) -> Result<Reply, ModelError>`；流事件经 listener 回调 | `runtime` | 流中断未被识别 → 半截回复被当成完成 |
| `providers` | `usage` 已按 provider 归一（缓存是否含在 input 内） | `runtime` 计量 | 成本显示错、cached 百分比 >100% |
| `runtime` | transcript 的保存时序与 sha | `session`、`cli trace` | 模型编辑被静默丢弃 |
| `runtime` | `status_line() -> String` | `tui`、`cli`、`server` | 三处显示不一致 |
| `runtime` | `observer(kind, data)` 事件 | `tui`、`server`、`cli --json` | 界面缺事件、`--json` 字段缺 |
| `session` | `<context>` 块（逐字节） | `cli`、`tui`、`server` | 模型看到的上下文与原型不同 |
| `server` | 57 条路由 + SSE 帧 | **原样复用的 `web/`** | 前端静默失效（最难查） |

**规则**：上表的每一行，都必须有一个跨模块集成测试，而不只是各模块自己的单测。

## 3. 验证流水线

一次完整验证分四层，越往下越贵，所以顺序固定：

```
1. 单元对账      cargo test -p <crate>            秒级，跑得最频繁
2. 跨模块集成    假 provider + 真 runtime          十秒级
3. 端到端冒烟    真二进制跑一个固定任务（假模型）   分钟级
4. 界面验收      人看/伪终端/浏览器                 最贵，每阶段一次
```

**本机构建/测试环境（2026-12-05 记录，属机器事实而非产品事实）**：Rust 工具链是 rustc 1.98.1（minimal profile）；
`cargo` 走 `build.ps1`（VS DevCmd + 私有 `CARGO_HOME=E:\Agent\.cargo-home`）。另有两个本机特有的前缀：
`CARGO_TARGET_DIR` 必须指到**工作区外**的新目录（本轮用 `E:\Agent\fh-target`）——仓库内 `target/` 继承了上一轮
沙箱的 Windows Low 完整性标签，在它下面编译出的测试二进制写不了 `%TEMP%`；`FREEHAND_TEST_PYTHON` 指向一个
**正常完整性**的 python 解释器（本轮用 DSH 运行时自带的 3.12）——`E:\Agent\FreeHand\.venv` 同样是 Low 标签，
MCP 的 stdio 测试会 PermissionError。两者都是环境修复，产品代码不为此让步（详见 `07-reconciliation.md` 第 162/163/170 条）。

### 假模型是整条流水线的地基

必须有**两个**可替换的模型端点，且都由测试持有：

- **脚本化 SSE 服务器**：按固定字节脚本吐流，覆盖正常/截断/错误/200-带-error 四种结局；
- **脚本化 JSON 服务器**：非流式路径用。

两者都要记录收到的完整请求，供 L3 对账。**任何测试都不得访问真实模型 API**（这条在原版 `AGENTS.md` 里也是硬规则）。

### 端到端冒烟的最小任务

固定任务的输入、环境、时钟、UUID 全部注入，跑完后断言：

```
<session>/transcript.json   字节完全一致（indent=1、ensure_ascii=False、尾换行）
<session>/log/result.md     "# {status}\n\n{summary}\n"
<session>/log/journal.jsonl 条目种类与顺序一致（时间字段归一化）
<session>/meta.json         计数字段一致（除时间/耗时）
stdout/stderr               分离正确、行内容一致
退出码                       一致
```

## 4. 每个模块都要回答的四个问题

写实现手册时，任何模块都必须能回答：

1. **它的输入从哪来**（文件？上层参数？事件？）
2. **它的输出到哪去**（文件？返回值？事件流？）
3. **它的失败长什么样**（错误类型、对 model 可见的文案、退出码）
4. **怎么证明它对了**（哪一层测试、断言什么、期望值从哪来）

答不上第 3 条和第 4 条的模块，说明调研还没做完，不要开始写。

## 5. 已知会返工的三处

按经验，下面三处几乎必然返工一次，提前设计：

1. **JSON 序列化**。Python 有三套编码档（默认 `ensure_ascii=True`、`ensure_ascii=False`、紧凑 blob），三套写盘策略。若一开始就统一成一个 helper，后期要拆开改所有调用点。**一开始就按用途分三个函数**。
2. **文本边界按码点**。任何 `truncate`、`clip`、`chars+3)//4` 的地方，先写 `chars().count()` 版本。用字节切会在中文/emoji 上 panic 或静默截断。
3. **并发原语的等价物**。Python 用线程 + `Event` + `killpg` + `flock`；Rust 要用 `CancellationToken` + `JoinHandle::abort` + 子进程句柄 + 平台锁。不要在第一步就"顺手设计得更优雅"，先写出与原型语义等价的最小版本，并把差异点标注出来。

## 6. 何时可以判定"这个模块完成了"

不是"编译通过"，而是同时满足：

- 该模块的 L1/L2/L3 对应夹具零差异；
- 该模块的失败路径有测试（不是只有 happy path）；
- 该模块在 `03`/`04` 规格里标注的"待确认"项已回填；
- 该模块的跨模块契约有集成测试；
- 在 **Windows 上**与上游（`docs/13` 的 wincompat 补丁版）的行为差异已被显式记录（而不是悄悄不同）；
