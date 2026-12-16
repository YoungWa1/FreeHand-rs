# 实现手册：CLI（Python argparse → Rust clap 4）

配套规格：[docs/03-interfaces-cli.md](../docs/03-interfaces-cli.md)（872 行，命令面、格式串、退出码已定稿）。
**本文不重复规格**，只补三件事：**怎么落到 Rust 结构里**、**headless/daemon 的逐步实现路径**、**怎么验证**。
源码根：`E:\Agent\FreeHand`；下文 `cli.py:NNN` 均指 `src/freehand/cli.py`。本文所有判断都能追到行号。

---

## 0. 本文的边界（先看）

| 已由 03 定稿，本文不重复 | 本文新增 |
|---|---|
| 15 顶层命令 / mcp 6 个二级动作的参数表与为真值 | clap 4 的**结构映射**与**语义差异处置** |
| 每个命令的 stdout/stderr 字面量与列宽 | 输出层**怎么解耦**才能快照 |
| 退出码 0/1/2/130 的归属 | 每条路径在 Rust 里的**落点**与顺序 |
| `result.md` 的位置与内容 | 谁写、什么时候写、为什么不能由 CLI 写 |
| `--json` 事件字段表 | 为什么必须返回**空 summary**，以及 Rust 怎么表达这个"空" |
| `web --background` 的 JSON 字段 | `web.json` 状态机与 Rust 的**等价进程/文件/信号**实现 |
| 测试的 4 级对齐（L1–L4） | L4 快照台架的**固定项清单**与归一化规则 |

前置结论：**03 §1.5 的两个预处理是命令面的一部分，不是"解析技巧"**。它们决定了 `freehand "fix it"` 这条最常见的用法，也决定了 `mcp add` 能不能带 `--flag`（`cli.py:473-501`）。先写它们，再写 clap。

---

## 1. 实现蓝图

### 1.1 crate / 文件布局

```
crates/freehand-cli/
  src/main.rs          // 薄壳：run(args_os) -> i32；main 里 std::process::exit
  src/args.rs          // clap 4 定义：15 子命令 + mcp 6 个二级
  src/preprocess.rs    // first_message + mcp 的 "--" 预切分
  src/dispatch.rs      // 顺序：冲突 → settings → 子命令 / headless / 交互
  src/present.rs       // Out trait；Stdout/Stderr/Capture 三实现
  src/render/          // 纯函数：sessions_row、stats_report、doctor_row、trace_table、fmt_bytes、py_repr
  src/cmd/{login,logout,status,models,sessions,trace,skills,mcp,acp,web,stats,doctor,gc,update,check}.rs
  src/headless.rs      // run_print（cli.py:411-467）
  src/render/{human,json}.rs   // Renderer / JsonEvents（ui.py:2994-3020, 516+）
crates/freehand-daemon/        // web.json + ensure/serve（cli 与 desktop 共用）
crates/freehand-session/       // 已有：sessions_dir/settings/create/find/trust/context_block
crates/freehand-runtime/       // 已有：Agent::run/finish、observer 事件
```

**单二进制，不自建 `freehandd`**（除非 05-plan 的 sidecar 决策另有要求）：`web --daemon` 用 `current_exe()` 自 spawn，对应 `daemon.py:105-107` 的 `[sys.executable, "-m", "freehand"]` / frozen 分支 `[sys.executable]`。多一个二进制会多一个"版本与 build 对不上"的来源，而 `build_id` 的语义正是"这个安装的代码是什么"（`daemon.py:34-48`）。

`main` 必须是**可复用的函数**，不是 `fn main` 内部一把梭：

```rust
pub fn run<I, T>(argv: I) -> i32  where I: IntoIterator<Item = T>, T: Into<OsString> + Clone;
fn main() { std::process::exit(run(std::env::args_os().skip(1))); }
```

理由：Py 侧 `main(argv)` 是公开入口并被测试与桌面端复用（`cli.py:990`、`desktop/bundle_entry.py:5-8`、`tests/test_setup.py:23`）。Rust 侧 L4 的大部分用例走**进程内** `run()` 才拿得到可注入的时钟、UUID 与 stdin；一小部分（真退出码、真流分离、^C）走子进程。

> `run` 必须**永远返回 i32**，包括 `--help`/`--version`：clap 的 `err.exit()` 会直接 `exit(0)`，进程内的 L4 用例就断不了。做法见 §1.4.7。

---

### 1.2 解析管线：三段，顺序不能换

```
raw: Vec<OsString>
  ├─(1) first_message(raw, commands) -> (rest, Option<message>)      cli.py:473-489
  ├─(2) mcp_double_dash_split(rest)  -> Parsed | raw                 cli.py:492-501
  └─(3) clap::parse(rest)            -> Args                          cli.py:1124
```

`commands` **从 clap 的 Command 里取**，不要手抄：

```rust
let commands: HashSet<String> = cmd.get_subcommands()
    .filter(|c| !c.is_hide_set())      // 顶层没有隐藏命令，留作防御
    .map(|c| c.get_name().to_string()).collect();
```

对应 `commands = set(sub.choices)`（`cli.py:1122`）——Python 在**建完 parser 之后**取这个集合，正是为了只有一个事实来源；Rust 侧同理，`_daemon` 是 mcp 的子命令，不在这个集合里。

#### 1.2.1 `first_message` 的精确算法（`cli.py:634-650`）

```
i = 0
while i < len(argv):
  arg = argv[i]
  if arg == "--":                      return (argv, None)      # 480
  if arg.startswith("-"):
      i += 2 if arg in VALUE_OPTIONS else 1                     # 482
      if arg == "--resume" and i < len(argv)
         and not argv[i].startswith("-")
         and argv[i] not in commands:  i += 1                   # 483-484
      continue
  if arg in commands:                  return (argv, None)      # 486-487
  return (argv[:i] + argv[i+1:], arg)                           # 488 只删这一个
return (argv, None)
```

`VALUE_OPTIONS`（`cli.py:631`）**恰好**是这 7 个：`-p --print --model --effort --provider --api-base --api-key-env`。
五个必须照抄的细节：

1. **集合成员判断，不是前缀匹配。** `--model=m` 不在集合里 → 只跳 1，随后 `"fix it"` 会被当首消息（Python 行为一致，因为 `"--model=m" not in VALUE_OPTIONS`）。写成 `arg.starts_with("--model")` 会把 `"fix it"` 漏掉，直接改变 `freehand --model=m "fix it"` 的语义。
2. **`--resume` 的"可选 ID"只在它不是命令时才多吃一个词。** 所以 `freehand --resume sessions` 里的 `sessions` 不被吃，但也不会被当首消息（`486-487` 命中命令就返回）——注意**后续 clap 仍会把 `sessions` 当 `--resume` 的值吞掉**（argparse 同样如此），于是它变成"按前缀 `sessions` 恢复"。这一条要作为用例锁住（§4.3 O-3）。
3. **`--` 立即停止扫描，且不从 argv 里删任何东西**（`479-480`）。
4. 返回值是**删掉一个词后的 argv**，参数相对顺序不变（`488`）；Rust 用 `Vec::remove(i)`，不要重建。
5. 空 argv / 全是选项 → `(argv, None)`。

对账用例已在原仓库固化：`tests/test_fullscreen.py:111-121` 的 6 组，直接搬成 L4 的 `first_message` 表：

| argv | rest | first |
|---|---|---|
| `["fix it"]` | `[]` | `"fix it"` |
| `["--model","m","fix it"]` | `["--model","m"]` | `"fix it"` |
| `["-c","go on"]` | `["-c"]` | `"go on"` |
| `["sessions","--all"]` | 原样 | `None` |
| `["--resume","2026"]` | 原样 | `None` |
| `["-p","task"]` | 原样 | `None` |

#### 1.2.2 `mcp add` 的 `--` 预切分（`cli.py:492-501`）

```
cut = argv.index("--") if "--" in argv else -1
if cut > 0 and "mcp" in argv[:cut]:
    args = parser.parse_args(argv[:cut])          # 只为看 action
    if args.action == "add":
        args.argv = argv[cut+1:]                   # 原样，不再过解析器
        return args
return parser.parse_args(argv)
```

Rust 等价（**推荐直接照抄这个"前缀解析 + 赋值"形状**，不要试图用 clap 的 `trailing_var_arg` 一次吃掉）：

```rust
if let Some(cut) = argv.iter().position(|a| a.as_os_str() == "--") {
    if cut > 0 && argv[..cut].iter().any(|a| a.as_os_str() == "mcp") {
        if let Ok(mut cli) = Cli::try_parse_from(std::iter::once(prog).chain(argv[..cut].iter().cloned())) {
            if let Some(Command::Mcp { action: Some(McpAction::Add { argv: tail, .. }), .. }) = &mut cli.command {
                *tail = argv[cut + 1..].to_vec();   // 原样
                return Ok(cli);
            }
        }
    }
}
Cli::try_parse_from(...)
```

三条不能丢：
- **`cut > 0`**：`freehand -- mcp ...` 不触发（`cli.py:496`）。`cut == 0` 时 `argv[:0]` 解析出 `command=None`，本来也不会是 `add`；这个判断主要是别把 `--` 之后的内容当命令。
- **`"mcp" in argv[:cut]`**：允许 `--json mcp add x -- cmd`（`--json` 在 `mcp` 之前）也走预切分。
- **尾部原样**：`argv[cut+1:]` 可以再含 `--`、可以含 `-flag`、可以含空串。`mcp add x -- cmd -- a b` 的尾部是 `["cmd","--","a","b"]`（只切**第一个** `--`，`argv.index` 语义）。
- 前缀解析失败时**不要**把 clap 的错误直接抛掉就完事：Python 是 `parser.parse_args(argv[:cut])` 抛 SystemExit(2)——即**前缀有错就按前缀报错**。Rust 照抄：前缀 `Err` 直接返回该 `Err`。

**为什么不用 `trailing_var_arg` + `allow_hyphen_values` 一步到位**：`--` 会被 clap 自己吃掉一层，`value_terminator`/`trailing_var_arg` 的组合在"子命令 + 可选位置参数 + 可变长尾部"下对 `--flag` 的分流很难与 argparse 逐例对齐；而上面这段是 **20 行的确定性代码**，与 Python 一一对应，且天然保留重复的 `--`。把 clap 的 `argv: Vec<OsString>` 只当容器用（`num_args(0..)`），永远不从命令行喂它。

#### 1.2.3 预切分与 `first_message` 的相互作用

顺序是 **先 `first_message`，后 `parse`**（`cli.py:1123-1124`）。所以：

- `freehand "note" mcp add x -- cmd` → `first_message` 在 `"note"` 处就返回（不在 commands 里）→ 首消息 = `note`，剩余 `mcp add x -- cmd` 再走预切分。即**首词提取发生在最外层**。
- `freehand mcp add x -- cmd` → `first_message` 在 `mcp` 处命中命令 → `(argv, None)`，argv 未变 → 预切分拿到完整 argv。✓
- `freehand --json mcp add x -- cmd --flag` → 同上，`--json` 被跳过（跳 1，因为它不在 VALUE_OPTIONS），`mcp` 命中命令 → 返回。✓

这条顺序**反了就会出 bug**：先预切分再提首词，`freehand mcp add x -- "a b"` 的尾部会被当成首消息扫。

---

### 1.3 clap 4 结构映射

```rust
#[derive(Parser)]
#[command(name = "freehand", version = "0.1.4",
          about = "An agent harness that leaves the decisions to the model. Run without a command \
                   for an interactive session in the current directory.",
          disable_version_flag = true,      // 见 §1.4.1
          disable_help_subcommand = true,   // 见 §1.4.2
          infer_long_args = true,           // 见 §1.4.3
          subcommand_negates_reqs = false,
          arg_required_else_help = false)]
pub struct Cli {
    #[command(flatten)] pub top: Top,
    #[command(subcommand)] pub command: Option<Command>,
}
```

顶层（`cli.py:1004-1022`），`Top` 只承载"没有子命令时"的字段，**不要**加 `global = true`：

| Python（行号） | Rust 字段 | 备注 |
|---|---|---|
| `--version`（1004） | `version: bool`，`#[arg(long, action = ArgAction::Version)]` | 关掉 clap 自带的 `-V` |
| `-p/--print TASK`（1005-1006） | `task: Option<OsString>`，`#[arg(short='p', long="print", value_name="TASK")]` | 任务文本要能是非 UTF-8（与 Python `str` 的差异见 §1.4.9） |
| `--json`（1007-1008） | `json: bool` | 仅 `-p` 用；**不要 global** |
| `-c/--continue`（1009-1010） | `r#continue: bool`，`#[arg(short='c', long="continue")]` | dest 名是 `cont`（1138 用 `args.cont`） |
| `--resume [SESSION]`（1011-1012） | `resume: Option<String>`，`#[arg(long, num_args = 0..=1, default_missing_value = "", value_name="SESSION")]` | 空串是**有效值**，见 §1.4.4 |
| `--fork/--fork-session`（1013-1014） | `fork: bool`，`#[arg(long="fork", visible_alias="fork-session")]` | 同 dest；`visible_alias` 才会出现在 help |
| `--model`（1015） | `session_model: Option<String>`，`#[arg(long="model")]` | dest 与 check 的 `model` 不同，见 §1.4.5 |
| `--effort`（1016-1017） | `session_effort: Option<Effort5>` | 5 档 |
| `--provider`（1018-1020） | `provider: Option<Provider>` | 4 档（含 copilot） |
| `--api-base`（1021） | `api_base: Option<String>` | |
| `--api-key-env`（1022） | `api_key_env: Option<String>` | |

子命令 `enum Command`（`cli.py:1024-1121`），顺序即 help 顺序：

| 命令 | Rust 变体要点 | 行号 |
|---|---|---|
| `login` | `service: String` 默认 `"chatgpt"`；`--key-env NAME`；`--default`；`--new-account`；`--port u16` 默认 `1455`；`--no-browser` | 1024-1034 |
| `logout` | `service` 默认 `"chatgpt"`（**无 help 文本**）；`--key-env` | 1035-1038 |
| `status` | 无参数 | 1039 |
| `models` | `--provider`；`--sync`；`--catalog-url` | 1040-1046 |
| `sessions` | `action` 默认 `list`（`list/export/rm`）；`id: Option<String>`；`--all`；`--limit i64=30`（**无 help**）；`-o/--output`；`--html`；`-y/--yes` | 1047-1055 |
| `trace` | `id: Option<String>`；`--request i64`；`--verify`；`-o/--output` | 1056-1061 |
| `skills` | 无参数 | 1062 |
| `mcp` | 见下 | 1063-1090 |
| `acp` | 无位置参数；`--model`/`--effort`/`--provider`/`--api-base`/`--api-key-env` 作为新会话 overrides | — |
| `web` | `--port i64=0`；`--no-open`；`--background`；`--daemon`（hide）；`--json` | 1091-1100 |
| `stats` | `--days f64=7.0`；`--by-model` | 1101-1104 |
| `doctor` | 无参数 | 1105-1106 |
| `gc` | `--days f64=30.0`；`--dry-run` | 1107-1111 |
| `update` | 无参数 | 1112-1113 |
| `check` | `service: Option<String>`（**不含 chatgpt**）；`--provider/--api-base/--api-key-env` 为 `Option`（对应 SUPPRESS）；`--model`；`--effort` 默认 `low`（**3 档**） | 1114-1121 |

`mcp` 的二级（`p.add_subparsers(dest="action")`，`1064-1090`）：`list` / `add` / `remove` / `_daemon`（`hide=true`）/ `tools` / `call`。
- `add`：`server`（`metavar="NAME"`）、`--url`、`--header`（append）、`--env`（append）、`--persistent`、`argv`（`num_args(0..)`，`value_name="COMMAND"`，类型 `Vec<OsString>`——它可能含任意字节）。
- `tools`/`call` 共享 `--timeout f64=120.0`（`1089-1090` 的 `for x in (t, c)`）；两个字段各自一份，不要合并成一个父命令参数（否则 `mcp list --timeout` 会被接受）。
- `_daemon` 的 `hide(true)` 只影响 help，**不影响可运行**（`mcp.py:290` 的常驻服务全靠它）。

---

### 1.4 argparse → clap 的语义差异清单

每条都给出处置。**不要**把这些差异留到联调时再发现——它们会同时污染 L4 快照与脚本体感。

#### 1.4.1 clap 默认给 `-V`，argparse 只给 `--version`
`parser.add_argument("--version", action="version", ...)`（`cli.py:1004`）**没有短选项**。
→ `disable_version_flag(true)`，自己声明 `#[arg(long, action = ArgAction::Version)]`。
后果：否则 `freehand -V` 在 Rust 上能跑、在 Python 上必须报错，命令面就多了东西。

#### 1.4.2 clap 默认有 `help` 子命令，argparse 没有
`freehand help` 在 Python 里是一条**首消息**（`help` 不在 `commands` 里，`cli.py:1122-1123`）→ 进交互会话。clap 会打印帮助。
→ `disable_help_subcommand(true)`。并写用例：`freehand help` 的结果必须是"交互入口"（非 tty 时 exit 2，`cli.py:527-529`），不是 exit 0 的帮助。

#### 1.4.3 argparse 默认允许长选项缩写
`allow_abbrev=True` 是 argparse 的默认值（未显式关闭）：`--prov anthropic` ≡ `--provider anthropic`；歧义时 `error: ambiguous option: --pr could match --print, --provider`。
→ `infer_long_args(true)`（clap 4 的对应开关）。歧义报错文案不同，但**退出码与"拒绝"这一事实一致**，归入 §4.4 的"可接受差异"。

#### 1.4.4 `--resume` 的 `nargs="?"` + `const=""`
Python 语义：不带值时 `resume == ""`；带值时是字符串。`""` 在 `if resume:`（`cli.py:424`）里是**假**，于是落到 `elif cont or resume is not None:`（`cli.py:429`）→ **当作 `-c` 取本目录最近会话**。
Rust 表达：`Option<String>` + `default_missing_value("")`；判断必须是

```rust
if let Some(wanted) = resume.as_deref().filter(|s| !s.is_empty()) { /* find(wanted) */ }
else if cont || resume.is_some() { /* 最近会话 */ }
```

写成 `match resume { Some(id) => find(id), None => ... }` 会让 `freehand --resume -p x` 变成 `No single session matches ''`（`cli.py:427`），与 Python 不同。交互路径的语义又不同（`""` → picker，`cli.py:531` `args.resume or None`），见 §1.4.6。

`num_args(0..=1)` 的贪婪性要与 argparse 一致：**不要**设 `subcommand_precedence_over_arg`，否则 `--resume sessions` 会变成"启动 sessions 命令"，而 Python 是"按前缀 `sessions` 恢复"。

#### 1.4.5 `check` 的四个 flag 继承（SUPPRESS 的真实含义）
`--provider/--api-base/--api-key-env` 用 `default=argparse.SUPPRESS`（`cli.py:1116-1118`）——"没传就**不往 Namespace 写**"，所以**顶层同名参数幸存**。`--model` 不 SUPPRESS，但 dest 不同（`session_model` vs `model`），所以靠 `getattr(args,"model",None) or getattr(args,"session_model",None)`（`cli.py:302`）回退。`--effort` 有默认 `"low"`，会**覆盖**一切。

Rust 合并规则（`cmd_check` 里一处写死）：

| 配置项 | 优先级 |
|---|---|
| provider | `check.provider` > `top.provider` > `preset.provider` |
| api_base | `check.api_base` > `top.api_base` > `preset.api_base` |
| api_key_env | `check.api_key_env` > `top.api_key_env` > `preset.api_key_env` |
| model | `check.model` > `top.session_model` > `preset.model` |
| effort | **只用 `check.effort`（默认 low）**；顶层 `--effort` 被静默忽略 |

最后一行是**真差异**（`cli.py:435` 的默认值非 SUPPRESS，`cmd_check` 只读 `args.effort`：`332/353/355`）。不要"顺手"支持 `freehand --effort high check`，那会改变行为。原仓库有用例专门锁前四项继承（`tests/test_ux_matrix.py:92-100`）。

#### 1.4.6 交互 vs headless 对 `--resume ""` 的分叉
- headless：`""` → 最近会话（`cli.py:424-434`，见 §1.4.4）。
- 交互：`pick_session(cwd, args.resume or None, args.cont)`（`cli.py:531`）——`""` 被 `or` 转成 `None` → **弹选择器**（`cli.py:519-523`）。

两处都从同一个 `Option<String>` 出发，必须各写各的分支，不能共用一个 `resolve_session()`。

#### 1.4.7 帮助/版本/错误：必须绕过 clap 的 `exit`
`err.exit()` 直接终止进程，进程内 L4 用例拿不到返回值。做法：

```rust
match Cli::try_parse_from(argv) {
    Ok(cli) => dispatch(cli),
    Err(e) if e.use_stderr() => { e.print().ok(); 2 }          // 用法错误
    Err(e) => { e.print().ok(); 0 }                            // --help / --version
}
```

`use_stderr()` 为 `false` 正是 `DisplayHelp`/`DisplayVersion`——与 argparse 一致（help/version → stdout，exit 0）。**不要**自己判断 `kind()` 之后再手写 `println!`，否则丢掉 clap 的 usage 行。

`parser.error(...)`（`cli.py:1126-1127`）的等价物：

```rust
let mut cmd = Cli::command();
return cmd.error(ErrorKind::ArgumentConflict, msg).print().map(|_| 2).unwrap_or(2);
```

注意：argparse 打的是 `usage: ...` 然后 `freehand: error: msg`；clap 是 `error: msg` 然后 `Usage: ...`。**顺序与前缀不同，退出码相同（2）**——归入可接受差异（§4.4），但 `msg` 本体必须逐字一致。

#### 1.4.8 默认值不出现在 help 里
argparse 没启用 `ArgumentDefaultsHelpFormatter`（`cli.py:1002` 用默认构造），所以 `--limit 30` 这类默认值**不显示**；clap 默认显示 `[default: 30]`。
→ 对所有带默认值的参数加 `hide_default_value(true)`（或在 derive 上用属性逐个标）。真正要显示的默认值都写在 help 字符串里：`--port` 的 "(default 1455)"（`cli.py:1032`）、`--days` 的 "(default 7)"（`1102`）、gc 的 "(default 30)"（`1108-1109`）、`--timeout` 的 "(default 120)"（`1090`）——照抄文本即可，不要让 clap 再补一遍。

#### 1.4.9 非 UTF-8 参数
Python 侧 `sys.argv` 是 `str`（surrogateescape），最终都会落成文件路径或任务文本。
Rust 建议：`-p/--print`、`mcp add` 的 `argv`、`-o/--output` 用 `OsString`/`PathBuf`；其余（ID、service、url、JSON 参数）用 `String`。`String` 解析失败时 clap 报 "invalid UTF-8" exit 2——比 Python 更早失败，但只发生在非 UTF-8 输入，可接受并记录在 Windows/边界差异表里。

#### 1.4.10 退出码不由 clap 决定
`--help`/`--version` → 0；解析错误 → 2；**业务失败一律由命令函数返回**（03 §6）。别给 clap 加 `error_exit_code` 之类的东西。

#### 1.4.11 Windows 早退分支要删
`cli.py:992-1001` 在 `win32` 且没有 `-h/--help/--version` 时打 5 行 WSL2 指引并 `return 2`。Rust 是原生 Windows 二进制（05-plan M9），这条**不能照搬**。
→ 删除该分支；把"POSIX 工具是否存在"下沉到 `doctor` 的 shell 行（`cli.py:846-847`）。若要保留提示，只能是 warning 且不能改退出码——需要决策方拍板（03 §1.5(c) 已标为待定）。

---

### 1.5 分发骨架（顺序即语义）

`main` 的步骤在 `cli.py:1122-1147`，Rust 必须保持同样顺序：

```
1. commands = set(sub.choices)                               1122
2. (rest, first) = first_message(argv, commands)             1123
3. args = parse(rest)                                        1124  → 解析失败 exit 2，不再往下
4. if first.is_some() && task.is_some(): error(2)            1126-1127
5. if command != web: read_settings() else 跳过              1128-1134
      SettingsError → stderr: msg; return 2
6. if command.is_some(): return cmd(args)                    1135-1136
7. overrides = 只收真值: model/effort/provider/api_base/api_key_env   1137-1140
8. if provider == "openai-chat" && !(api_base && session_model):     1141-1144
      stderr: 长文案; return 2
9. if task.is_some(): run_print(task, cwd, overrides, json, cont, resume)  1145-1146
10. else run_interactive(cwd, args, overrides)                        1147
```

五个易被"整理"掉的点：

- **第 4 步在第 5 步之前**：冲突时不读 settings 就退 2。顺序反了，坏 config 会把"一次给两个任务"的报错盖成 SettingsError。
- **第 5 步 `web` 豁免**（`cli.py:1130`）：浏览器恢复面板必须能在坏 config 下打开。写成"所有命令都校验"会让 `freehand web` 在用户写坏 `config.json` 时彻底打不开——这是**恢复路径**，不是普通命令。
- **第 8 步只在无子命令时执行**：`freehand --provider openai-chat sessions` 是合法的 `sessions`，不会被拦。写成"parse 后就校验"会改变一堆命令的行为。
- **第 8 步用的是 `session_model`**（顶层 `--model`），不是 `check.model`；且缺一不可（`api_base` **和** `model`）。
- **`overrides` 只收真值**（`if v`）：`--api-base ""` 会被丢弃。Rust 用 `filter(|s| !s.is_empty())`，不要用 `Option::is_some()`。

`run_interactive` 的第一句是 tty 检查（`cli.py:687-689`），它在建会话之前：

```rust
if !stdin_is_tty() {
    eprintln!("The interactive session needs a terminal; use `freehand -p \"<task>\"` for scripts.");
    return 2;
}
```

Rust 无 `isatty` 标准库 → `std::io::IsTerminal`（1.70+）。注意 `stdin` 被判定，不是 stdout。

---

### 1.6 输出层：把"渲染"从"命令逻辑"里剥出来

Python 这一层是隐式的：命令函数直接 `print`，测试靠 `capsys` 截流（`tests/test_setup.py:23`）。Rust 没有 `capsys`，必须显式设计三层，否则 L4 只能全程子进程，慢且难注入时钟。

**第 1 层：agent → 界面（已有事件契约）**
`ui.py:3043` 把 `renderer` 挂到 `agent.observer`；`Renderer` 与 `JsonEvents` 都是"可调用对象"，且都实现了 `gap/close_line/settle`（`ui.py:3022-3026` 给 `JsonEvents` 的空实现正是为了让调用点不用分支，`3069-3070`）。

```rust
pub trait Observer {
    fn event(&mut self, kind: &str, data: &serde_json::Value);
    fn gap(&mut self, _why: &str) {}
    fn close_line(&mut self) {}
    fn settle(&mut self, _finished: bool) {}
}
```

`JsonEvents` 与 `HumanRenderer` 各一个实现；`run_headless` 只认 `&mut dyn Observer`。**不变量**：`gap/close_line/settle` 必须在两条路径上都被调用同样次数，因为 `--json` 下它们是 no-op、在人类路径下它们决定空行——顺序一乱，快照就崩（§3.5）。

**第 2 层：命令 → stdout/stderr**

```rust
pub trait Out {
    fn line(&mut self, s: &str);        // print(s)          → s + "\n"
    fn write(&mut self, s: &str);       // sys.stdout.write  → 原样
    fn flush(&mut self);
}
pub struct Ctx<'a> {
    pub out:  &'a mut dyn Out,          // stdout
    pub err:  &'a mut dyn Out,          // stderr
    pub input:&'a mut dyn BufRead,
    pub cwd: PathBuf, pub home: PathBuf,
    pub env: EnvView,                   // 注入的环境，别直接 std::env
    pub clock: &'a dyn Clock,           // now()；session 命名、gc 阈值、status 的 token 过期
    pub ids: &'a dyn IdGen,             // 会话目录名、host_id
}
pub type Cmd = fn(&mut Ctx, &Args) -> i32;
```

四个 stdin 消费者必须在同一个 `input` 上排队（顺序不能并发）：
`-p -`（`cli.py:89-90`）、`sessions rm` 的确认（`cli.py:89`）、`mcp call ... -`（`cli.py:89`）、`read_secret` 的管道分支（`cli.py:86`）。

**第 3 层：纯格式函数**（这是 L1/L2 夹具的落点，不碰 IO）

```rust
pub fn sessions_row(r: &SessionRow) -> String;          // cli.py:584-585
pub fn stats_report(by: &BTreeMap<String, Totals>, by_model: bool) -> Vec<String>;  // stats.py:134-150
pub fn doctor_row(mark: char, label: &str, detail: &str) -> String;                // cli.py:834-835
pub fn trace_header(..) -> String;  pub fn trace_row(..) -> String;                // cli.py:631-643
pub fn fmt_bytes(n: u64) -> String;                                               // cli.py:814-819
pub fn py_repr_str(s: &str) -> String;                                            // 03 §6 的 !r 8 处
```

命令函数里**只允许**出现 `ctx.out.line(&render_x(..))`，不许出现 `format!` 拼表。这样 L4 的快照失败能立刻指出是"数据错"还是"版式错"。

**`py_repr_str` 是唯一需要小心的格式化**：Python `!r` 对 `str` 给单引号 + 反斜杠转义。出现位置（全部）：`cli.py:427, 510, 557, 602, 687, 705, 712, 739`。ASCII 的 session id / server 名 / 工具名只需包单引号；`'` 与 `\` 要转义。**`sessions rm` 不带 id 时 `args.id` 是 `None`**，`f"{args.id!r}"` 得到字面量 `None`（无引号）——所以输出是 `No single session matches None (see \`freehand sessions\`).`（`cli.py:555-557`）。Rust 必须显式保留这个 None 分支，别统一成 `''`。

---

### 1.7 两条流与刷新点

| 内容 | 流 | 出处 |
|---|---|---|
| 子命令的**数据**（列表、导出文本、JSON 结果） | stdout | 各 `print` |
| 子命令的**错误** | stderr | 03 §6 |
| headless 的**最终回答** | stdout（rc==0）/ stderr（rc!=0） | `cli.py:464-466` |
| headless 的**活动 + 收尾状态行** | stderr | `ui.py:3078-3080` |
| `sessions rm` 的提问 | stdout（**无换行**，读 stdin 前必须 flush） | `cli.py:569` |
| `--json` 事件 | stdout，**每条 flush** | `ui.py:3002-3004` |
| `web --json` / `web --background` | stdout 单行，`flush=True` | `cli.py:763, 775` |

Rust 侧写死的规则：
1. `StdoutOut` 用 `LineWriter`/`BufWriter`，但 `write()` 之后若紧接读 stdin（`sessions rm`、`read_secret`）**必须** `flush()`。
2. `--json` 的每条事件 `writeln!` + `flush()`；否则管道对端按行读会卡住。
3. 所有 `eprintln!` 走 `StderrOut`，不经过 stdout 的缓冲，避免顺序倒置（Python 的 `print(file=sys.stderr)` 也是无缓冲行）。
4. **stdout 永不着色**（03 §0）：JSON 与数据行不许有任何 ANSI；人类渲染器只在 stderr 且 `stderr.is_terminal()` 时才上色。

---

## 2. headless 路径（`-p`）

### 2.1 `run_print` 的逐步实现（`cli.py:569-625`）

```
run_print(task, cwd, overrides, as_json, cont, resume):
  1  if task.strip() == "-": task = stdin.read_all()                418-419
  2  if task.strip().is_empty(): stderr("No task: ..."); return 2    420-422
  3  d = None
  4  if resume 非空: d = session.find(resume)                        424-428
        d == None → stderr("No single session matches '<x>' (see `freehand sessions --all`)."); return 2
  5  elif cont || resume.is_some():                                  429-434
        d = for_cwd(cwd, interactive_only=false)[0] 或 None
        None 时 stderr("No earlier session in this directory; starting a new one.")
  6  console = stderr 侧渲染器; json_out = as_json ? stdout : None   435-436
  7  if d is Some:                                                   437-443
        bound = overrides ∩ {provider, api_base, api_key_env}
        if bound 非空: stderr("Ignored for a resumed session: --provider, --api-base.")
        rc, summary = run_headless(d, console, json_out, message=task.trim(), overrides=overrides ∖ bound)
  8  else (新会话):                                                  445-463
        trusted = session.trust(cwd) == Some(true)
        if !trusted && (project_files 非空 || skills(cwd) != skills(cwd, project=false)):
            stderr(UNTRUSTED_HEADLESS)      // 446：存在"仅项目级"的指令或 skill 才提示
        d = session.create(cwd, interactive=false, overrides)
        agent.load_config()
        problem = credentials_problem(agent.cfg)
        if problem:                                                449-460
            rmtree(d); rmtree(trace_dir(d))
            stderr(problem)
            if as_json: stdout(一行 {"type":"result","status":"error","summary":problem}) + flush
            return 2
        write(d/"task.md", context_block(cwd, project=trusted) + task.trim() + "\n")   461-462
        rc, summary = run_headless(d, console, json_out)
  9  if summary 非空: print(summary, stdout if rc==0 else stderr)     464-466
 10  return rc
```

六个要点：

- **`task.strip() == "-"`**，不是 `task == "-"`：`-p " - "` 也从 stdin 读（`cli.py:418`）。随后空检查用 `strip()`（`420`）。
- **写入 `task.md` 的是 `task.strip()`**（`461-462`），但 `-c/--resume` 分支传的是 `message=task.strip()`（`442`）——两处都 trim，别一处不 trim。
- **`task.md` 内容 = `context_block(...) + task + "\n"`**，且 `context_block` 的 `project` 取自 `trust`（`445/461`）。**不要**在 Rust 侧再包一层 `<task>`。
- **凭据失败的清理是"删两个目录"**：会话目录 + `calltrace.trace_dir(d)`（`454-456`）。漏掉 trace 会在 `freehand sessions` 里留下一份孤儿 trace，直到 `gc`（`cli.py:905-912`）。
- **凭据失败的 `--json` 输出在 stderr 文案之后**（`457-459`），且只有 `type/status/summary` 三个字段——**没有** `schema`，因为它不在 `run_headless` 里，是 CLI 自己的兜底行。Rust 不要"补全"字段。
- **最终 summary 的落流**取决于 `rc`：rc==0 → stdout，否则 stderr（`466`）。所以 `-p` 失败时，回答在 stderr，脚本里的 `$(...)` 拿不到（这正是注释 `465` 的意图）。

### 2.2 会话选择矩阵（把 03 §3.2 摊成代码路径）

| `resume` | `cont` | 分支 | 行为 | 行号 |
|---|---|---|---|---|
| `Some("abc")` | 任意 | 第 4 步 | `find("abc")`；找不到 → 2 | 424-428 |
| `Some("")` | false | 第 5 步 | `resume.is_some()` 真 → 最近会话；没有 → 提示后建新 | 429-434 |
| `Some("")` | true | 第 5 步 | 同上 | 429-434 |
| `None` | true | 第 5 步 | 最近会话；没有 → 提示后建新 | 429-434 |
| `None` | false | 第 8 步 | 新会话 | 445-463 |

续跑时的 bound 覆盖（`cli.py:438-443`）：只忽略 `provider/api_base/api_key_env`，`model/effort` **生效**（`443` 的过滤）。stderr 的 flags 拼接是 `--` + 把 `_` 换成 `-`（`440`），顺序固定为 `provider, api_base, api_key_env`。

交互路径的 bound 处理不同：它把非 bound 的 override 直接写进 `app.agent.cfg`（`cli.py:546-548`），不重建会话。两条别共用。

### 2.3 `run_headless` 与 `result.md`

`ui.py:3032-3081` 的骨架：

```
agent = Agent(session_dir); agent.log_to_stderr = false          3036-3037
workdir = cfg.workdir or cwd                                     3038
hooks.attach(agent, session_dir, workdir)                        3039
renderer = json_out ? JsonEvents(json_out) : Renderer(...)       3040-3042
agent.observer = renderer                                        3043
if json: emit {"type":"session","schema":1,"id":dir.name,
               "path":abs,"version":__version__,"resumed":message!=None}   3044-3046
try:
  if message is None:  rc = agent.run(); status/summary = meta    3048-3050
  else:                start(); cfg.update(overrides)             3051-3053
                       problem = credentials_problem(cfg) → 2     3054-3060
                       status, summary = submit(message)          3061
                       rc = status in {error, stopped_usage_limit} ? 1 : 0   3062
except KeyboardInterrupt: interrupted; finish("interrupted", "interrupted by the user"); 130   3063-3068
settle(); close_line()                                           3069-3070
if json: emit {"type":"result", status, summary, session, model, usage{7 键}}; return rc, ""    3072-3077
gap("done"); stderr(status_text(agent) + " · " + status + " · session " + dir); return rc, str(summary)  3078-3081
```

**`result.md` 只由 `Agent::finish` 写**（`agent.py:1583-1591`）：

```rust
pub fn finish(&mut self, status: &str, summary: &str) {
    // agent.py:1586
    std::fs::write(self.log_dir.join("result.md"),
        format!("# {status}\n\n{summary}\n"))?;
    ...
}
```

- `log_dir` 是 `<session>/log`（不是会话根）。`status` 取值集合：`done/replied/error/stopped_usage_limit/stopped_max_turns/stopped_refusal/interrupted/running/idle`（03 §3.4）。
- **不要**用 serde 美化、不要加尾随空格、不要 `trim_end()`。`# {status}\n\n{summary}\n` 就是字节契约（L2）。
- `agent.run()` 自己会 `finish`（`agent.py:1618`）；`submit` 路径不会——所以 `-c` 续跑的 session 在 `ui.py` 里是 `status=idle`（`tests/test_setup.py:197`）。Rust 照抄：`run()` 内 finish，`submit()` 只更新 meta。
- `result.md` 与 stdout **不是**同一个东西：前者是 summary，后者也是 summary，但前者带 `# status` 头且落在会话里；`--json` 时 stdout 一个字节都没有。

### 2.4 `--json` 事件流

**首行**（`ui.py:3044-3046`）：

```json
{"type":"session","schema":1,"id":"<目录名>","path":"<绝对路径>","version":"0.1.4","resumed":false}
```

字段一个都不能少：`schema` 是 `JSON_SCHEMA=1`（`ui.py:3029`），`path` 必须绝对，`resumed` 必须布尔（由 `message is not None` 决定——**注意首跑的 `-p` 是 false，续跑是 true**，`tests/test_setup.py:228-232` 锁了）。

**中间事件**（`ui.py:3006-3020`）——映射表在 03 §3.7，Rust 侧只需记住"`transcript_edit` 要摊平成 `type:"context_edit"` 且保留其全部字段"（`3017-3018`），以及 `tool_end.result` 要 `str()`（`3016`）。`ensure_ascii=false`（`3003`）——中文不转义，Rust 用 serde_json 默认即可（serde 不转义非 ASCII）。

**末行**（`ui.py:3072-3076`）：

```json
{"type":"result","status":"done","summary":"…","session":"<绝对路径>","model":"…",
 "usage":{"model_calls":..,"tool_calls":..,"input_tokens":..,"cached_tokens":..,
          "cache_write_tokens":..,"output_tokens":..,"cost_usd":..}}
```

`usage` 的 7 个键**全部保留**，即使值为 null（Python `meta.get(k)` 缺键给 `None`）。少一个键就是 schema 破坏。

### 2.5 为什么 `--json` 必须返回空 summary

`ui.py:3072-3077` 在发出 `result` 事件后 `return rc, ""`；`cli.py:464` 是 `if summary:`——空串为假，于是**不再打印**。

这不是省事，是**输出可解析性**：summary 已经在 `result.summary` 里；若再 `print(summary)`，stdout 上会出现一行**不是 JSON 的裸文本**，`jq -c .` / `JSON.parse` 立刻失败，而 stdout 里"逐行 JSON"的承诺（`cli.py:1007-1008` 的 help）就破了。

Rust 里这个"空"必须显式建模，别用 `Option<String>` 的 `Some("")`，更别让 `run_headless` 把 summary 透出来：

```rust
// run_headless 返回 (i32, String)，--json 时第二项恒为 ""
Ok((rc, String::new())) if as_json => ...
// run_print 末尾
if !summary.is_empty() { ctx.out_or_err(rc == 0).line(&summary); }
```

**测试必须断言 stdout 的每一行都能被解析成 JSON**，且最后一行是 `type=="result"`——只断言"包含 result"抓不到多出来的裸文本。

### 2.6 退出码

| 情形 | rc | 出处 |
|---|---|---|
| 正常完成 / `stopped_max_turns` / `stopped_refusal` | 0 | `agent.py:1619`、`ui.py:3062` |
| `error` / `stopped_usage_limit` | 1 | 同上 |
| 空任务、会话匹配不到、`openai-chat` 缺参数、SettingsError、新会话无凭据 | 2 | `cli.py:422/428/1144/1134/460` |
| ^C | 130 | `ui.py:3068` |

`submit` 路径的 `replied` 是 0（不在错误集合里），`run` 路径的 `done` 是 0。

### 2.7 ^C 的实现差异

Python 靠 `KeyboardInterrupt`（`ui.py:3063`）。Rust：
- Unix：主线程装 `SIGINT`（`signal-hook`/`tokio::signal`），置 `CancellationToken`，**不要**直接 `exit(130)`——必须走 `agent.interrupted(); agent.finish("interrupted", "interrupted by the user")` 再返回 130，否则 `result.md` 不写、transcript 半截。
- Windows：`SetConsoleCtrlHandler`/`ctrlc` crate；`CTRL_C_EVENT` 的默认行为会直接杀进程，必须接管。
- 若 ^C 发生在 `run_headless` 之外（例如 `login` 的 `getpass`），Python 是 `except (EOFError, KeyboardInterrupt): print(); return 1`（`cli.py:125-127`）——**不是 130**。两处别统一。

---

## 3. `web` 与 `daemon.py`（桌面端 sidecar 的基础）

### 3.1 两个模式的分工

`cmd_web`（`cli.py:933-970`）四个分支，顺序即优先级：

| argv | 行为 | 行号 |
|---|---|---|
| `--daemon` | `daemon.serve(cwd)`：**后台服务本体**，无 stdout，写 `web.json` | 759-760 |
| `--background` | `daemon.ensure(cwd)`：**客户端模式**，stdout 一行 4 字段 JSON | 761-767 |
| `--json` | 前台起服务，stdout 一行 `{"url","version"}`，不打开浏览器 | 774-775 |
| 默认 | 前台起服务，stdout 两行提示 + `webbrowser.open` | 776-781 |

**`--json` 与 `--background` 的字段集不同**（`{"url","version"}` vs `{"url","version","reused","stale"}`，`cli.py:763/775`）。03 §2.9 已标；实现时就是两个不同的 struct，别抽公共基类。

`--daemon` 是 `argparse.SUPPRESS`（`cli.py:1204`），`help` 里不出现，但**必须可运行**，否则 `ensure` spawn 不出来。

绑端口失败的错误用的是 `args.port` 而非实际端口（`cli.py:771`）——`--port 0` 时文案是 `Could not listen on 127.0.0.1:0 (...)`。照抄。

### 3.2 `web.json` 契约

`daemon.state_path()` = `$FREEHAND_HOME/web.json`（`daemon.py:30-31`）。写入内容（`daemon.py:130-131`）：

```json
{"url":"http://127.0.0.1:<port>/?token=<32 字符>","token":"<same>","pid":12345,
 "build":"<16 hex>","version":"0.1.4","started":1750000000.123}
```

- 权限 **0600**，原子写：临时文件 `.{name}.{pid}.tmp` → `write/flush/fsync` → `os.replace` → `chmod 0600`（`daemon.py:132-141`）。
- `read_state()` 只在"能解析成 dict 且 `url` 与 `token` 都非空"时才认（`daemon.py:51-56`）。
- `url` 里带 token；`_call` 取值前先 `url.split("/?",1)[0]` 去掉它（`daemon.py:60`）——token 走 `Authorization: Bearer`，**不是** query。
- 服务端 `/api/ping` 回 `{"build","version","busy","pid"}`（`server.py:784-786`）；`busy = hub.busy() or terminals_running()`。

Rust 的 `WebState` 用 `#[derive(Serialize, Deserialize)]`，字段顺序照上面写（落盘字节会被测试比对）。

### 3.3 `ensure` 状态机（`daemon.py:76-121`）

```
build = build_id()
state = read_state()
answer = state ? ping(state) : None
if answer is not None:
    if answer.build == build:                    → {url, __version__, reused:true,  stale:false}   84-85
    if answer.busy:                              → {url, answer.version, reused:true, stale:true} 86-87
    # 旧 build 且空闲：替换
    try POST /api/shutdown                       88-92（吞掉不完整响应）
    等最多 10s，每 100ms ping 一次直到不通         93-95
mkdir(home, 0700)
if web.log 存在且 > 5_000_000: rename → web.log.1  96-102（OSError 吞掉）
log = open(web.log, O_WRONLY|O_CREAT|O_APPEND, 0600)   103
spawn([exe, "web", "--daemon"], cwd, stdin=null, stdout=log, stderr=log, new_session)  105-107
等最多 45s（START_TIMEOUT_S），每 100ms 读 state：
    state.build == build && ping(state) 通 → {url, __version__, reused:false, stale:false}  108-113
超时 → RuntimeError("the background server did not start; see {log_path}: {tail5}")        114-121
```

三个细节：
- **复用同 build 时 `version` 取本地 `__version__`**（`85`），**busy 保留旧服务时取服务端的 `version`**（`87`）。别统一。
- 超时文案的 `detail`：读 `web.log` 最后 5 行，`" | "` 连接，前缀 `": "`；读失败就不带（`114-120`）。
- 轮询是 **100ms**，不是退避。45s 是 CLI 侧超时；桌面端另有一个 45s（`desktop/main.js:95-96`），两者独立。

### 3.4 `serve` 生命周期（`daemon.py:124-165`）

```
httpd, hub = server.make_server(cwd, 0)        127    // 端口 0：内核分配
build = build_id(); hub.build = build          128-129
写 web.json（0600，原子）                        130-141
watchdog 线程：每 min(30, IDLE_S/4) 秒检查 hub.idle_for() >= IDLE_S → httpd.shutdown()   143-149
hub.on_shutdown = → shutdown 线程               150
SIGTERM → shutdown 线程                         151-152
serve_forever()
finally:
    interrupt 所有 controller                     156-157
    join worker（15s）                            158-160
    server_close()                                161
    若 web.json.pid == 本进程 → unlink            162-164
```

`IDLE_S` 默认 600，`FREEHAND_WEB_IDLE_S` 覆盖（`daemon.py:26`）——**测试钩子，必须保留**。
`hub.idle_for()` 的定义在 `server.py:234-241`：有 controller busy、有 SSE listener（页面开着）、或有终端在跑 → 返回 0 并刷新 `active`；否则返回 `now - active`。**这是 daemon 能被复用的前提**，属于 server crate 的契约。

### 3.5 `build_id`（`daemon.py:34-48`）

```
FREEHAND_WEB_BUILD 有值 → 直接用它（测试用，36-37）
frozen → 先 hash 可执行文件（40-43）
再按相对路径排序 hash 包内所有非 .pyc / 非 __pycache__ 文件（44-47）
取 sha256 前 16 hex
```

Rust 的等价（推荐**运行时 hash `current_exe()`**）：静态资源在 M6 已确定是"启动时内存快照"，会被嵌进二进制，所以"可执行文件变了" ≡ "代码或前端变了"，与 Python 的 `rglob` 语义等价，且不需要 build.rs 知道目录结构。
- 必须保留 `FREEHAND_WEB_BUILD` 覆盖，否则 `test_daemon.py:34/42` 那类"同一台机器上假造两个 build"的用例无法移植。
- 代价：每次 `web --background` 读一遍几十 MB 的自身 → 约 100ms，可接受；如要更快，加进程内缓存（同一进程只会调一次）。

### 3.6 Rust 落地要点

| Python | Rust |
|---|---|
| `subprocess.Popen(..., start_new_session=True)`（`daemon.py:107`） | Unix：`pre_exec(|| libc::setsid())` 或 `CommandExt::process_group(0)`；Windows：`CREATE_NEW_PROCESS_GROUP | DETACHED_PROCESS` |
| `os.open(log, O_APPEND, 0o600)` | `OpenOptions::new().append(true).create(true).mode(0o600)`（Unix 用 `OpenOptionsExt`；Windows 无 mode，靠父目录 ACL） |
| `os.replace` 原子替换 | `std::fs::rename`（Unix 原子；**Windows 目标存在会失败**，需先 `RemoveFile` 或用 `ReplaceFileW`） |
| `os.chmod(path, 0o600)` | Unix 同；Windows 跳过并让 `doctor` 的权限行只在本平台输出 |
| `signal(SIGTERM, ...)` | `signal-hook`：SIGTERM/SIGINT；Windows 用 `ctrlc` + `/api/shutdown` 为主路径 |
| `http.client` + `urllib.request`，3s 超时 | `reqwest::blocking`（`timeout(3s)`）或裸 `TcpStream` + 手写 HTTP/1.1；**必须**能识别"响应被截断"（`test_daemon.py:70-75`），即读到 EOF 而 `Content-Length` 未满 → 当作不可用 |
| `secrets.token_urlsafe(24)`（`server.py:221`） | `rand` + base64url，32 字符；与 server crate 共用 |
| `os.getpid()` | `std::process::id()` |

**不要**把 `ensure` 写成 async：CLI 是同步入口，`web --background` 的语义就是"阻塞到服务可达或 45s 超时"。

### 3.7 与桌面端的启动契约（不可破坏）

`desktop/main.js:91-112`：

```
spawn(bin, ["web", "--background"], {cwd, stdio:["ignore","pipe","pipe"]})
45s 超时（95-96）
exit 时：out.split("\n")[0] → JSON.parse → new URL(...)
  校验 protocol=="http:" && hostname=="127.0.0.1" && searchParams.get("token") 非空
  任一不满足 → reject（104-105）
失败时把 stderr 尾部 4000 字符作为错误（99, 108）
```

因此 Rust 侧必须保证：
1. **首行就是 JSON**，之前不能有任何 banner/警告（`web.log` 之外）。
2. `url` 形如 `http://127.0.0.1:<port>/?token=<t>`（`server.py:1147-1148`）。
3. 失败信息走 **stderr**，且 `--background` 的失败**不**往 stdout 写半行 JSON。
4. 子进程 **exit code 0** 才被桌面端当作"JSON 有效"（100-109 在 `exit` 回调里解析）；`--background` 成功必须 0（`cli.py:767`）。

### 3.8 daemon 的测试钩子（必须保留）

| 变量 | 作用 | 出处 |
|---|---|---|
| `FREEHAND_WEB_IDLE_S` | 空闲秒数；测试设 1 秒 | `daemon.py:26` |
| `FREEHAND_WEB_BUILD` | 覆盖 build id，模拟"装了新版" | `daemon.py:36-37` |
| `FREEHAND_HOME` | `web.json` 与 `web.log` 的根 | `daemon.py:31` |

---

## 4. 验证方案

### 4.1 L4 快照台架

**目录**

```
tests/cli/
  golden/<case>/{argv.json, stdin.txt, exit, stdout, stderr}   # 由 Python 生成，人工不手写
  paths.rs            # 归一化管线（两侧共用同一份实现）
  run_inproc.rs       # 进程内 run()：注入 Clock/IdGen/stdin
  run_subprocess.rs   # assert_cmd：真二进制，验流分离与退出码
```

**期望值来源**：`tools/gen_cli_golden.py` —— 用 **Python 原版**在**同一套夹具沙箱**里跑每条 argv，记录 `{argv, cwd, env, stdin, exit, stdout, stderr}`，再过**同一个归一化器**后落盘。这与 playbook §1 的规矩一致：期望值只能由原版产生（人工写期望会被自己的实现带偏）。Rust 测试用同样的 sandbox 布局跑同样 argv，比归一化后的三件套。

**固定项清单**（缺一个就会假失败）：

| 项 | 固定成 | 为什么 |
|---|---|---|
| `FREEHAND_HOME` | `<tmp>/home` | `sessions_dir`/`settings_path`/`web.json` 全在下面（`session.py:114/122`、`daemon.py:31`） |
| `HOME` / `USERPROFILE` | `<tmp>/user` | `stats` 读 `~/.codex`、`~/.claude`（`stats.py:85/104`）；`doctor` 的 home |
| cwd | `<tmp>/work` | `sessions list` 按 cwd 过滤（`cli.py:579`）、`trace` 找最近会话（`599`） |
| `TZ` | `UTC` | `sessions` 的 `strftime("%Y-%m-%d %H:%M")`（`cli.py:582`） |
| `COLUMNS` | `80` | rich 的（潜在）换行 |
| `NO_COLOR` / 管道 | 设 `NO_COLOR=1` 且两端都是 pipe | 人类渲染器只在 tty 上色（03 §0） |
| `PATH` | `<tmp>/bin` 只含**假** `git/bash/sh/node/wl-paste/xclip/uv/pipx` | `doctor`（`839-866`）与 `update`（`983`）都在查 PATH；真机上的 git 版本会让快照漂 |
| 全部 `*_API_KEY`、`SSH_*`、`*_PROXY`、`VISUAL`、`EDITOR` | **删除** | `status`（`221-222`）、`doctor`（`861-865`）、`login` 的远程提示（`145`） |
| 时钟 | 进程内注入；子进程用 `TZ` + 归一化 | 会话目录名 `%Y%m%d-%H%M%S-<6hex>`、`gc` 的 cutoff（`880`）、`status` 的 token 过期（`216`） |
| UUID | 进程内注入；子进程归一化 | `meta.session_id`、`auth` 的 `host_id` |
| 文件大小 / mtime | 夹具里写固定字节数、`filetime` 固定 mtime | `doctor` 的 disk 行、`gc` 的阈值 |

**归一化规则**（两侧同一实现；顺序从上到下）：

| # | 规则 | 目标 |
|---|---|---|
| 1 | 把 `tmp` 根的真实字符串（含 Windows `\` 与大小写变体）替换成 `<ROOT>` | 绝对路径 |
| 2 | `(?m)^Home: .*$` 之外，把 `<tmp>/home` → `<HOME>`、`<tmp>/work` → `<WORK>` | |
| 3 | 会话目录名 `\d{8}-\d{6}-[0-9a-f]{6}` → `<SESSION>` | `session.create` 命名 |
| 4 | UUID `[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}` → `<UUID>` | |
| 5 | 列表时间列 `\d{4}-\d{2}-\d{2} \d{2}:\d{2}` → `<WHEN>` | `cli.py:582` |
| 6 | `127\.0\.0\.1:\d+` → `127.0.0.1:<PORT>` | web / daemon |
| 7 | `^Freehand (\S+) doctor \(.*\)$` → 保留前半，括号内 → `<ENV>` | Python 版本号在 Rust 上不存在 |
| 8 | `token=[A-Za-z0-9_-]{20,}` → `token=<TOKEN>` | `server.py:221` |
| 9 | `\bpid\b"?:?\s*\d+` 只在断言 `web.json` 时用字段类型比较，不进快照 | |

第 7 条是**必须承认的不可对齐**：`doctor` 首行含 `sys.platform` 与 `Python {version}`（`cli.py:837`）。Rust 侧建议打印 `{platform}, Rust {version}` 并在此行归一化；`platform` 三个取值要映射成 Python 的 `linux`/`darwin`/`win32`，别用 `std::env::consts::OS` 的 `macos`/`windows`（否则连前缀都不等价）。

**运行方式的两分**：

| 层 | 手段 | 覆盖 |
|---|---|---|
| 进程内 | `run(argv)` + `Capture` 输出 + 注入 Clock/IdGen/stdin | 约 70% 的数据命令用例；快、可注入 |
| 子进程 | `assert_cmd` 跑真二进制 | `--help`/`--version`/退出码、真 stdout/stderr 分离、`--json` 的 flush、`^C` 130、daemon 自 spawn |

进程内**不能**替代子进程：`--json` 的"每条 flush"、`x=$(freehand -p ...)` 的流分离、`input()` prompt 的无换行时序，只有真进程测得到。

### 4.2 三层测试分工（对应 01-alignment 的 L1–L4）

| 层 | 测什么 | 手段 | 断言 |
|---|---|---|---|
| L1 | `fmt_bytes`、`py_repr_str`、`sessions_row`、`stats_report`、`doctor_row`、`trace_table` | 纯函数 + 固定 structure | 字符串逐字节（列宽、千分位、`{'':{width}}` 的空格数） |
| L2 | `result.md`、`task.md`、`context_block`、`status_text` | 固定 meta 文件驱动 | 逐字节，含 `# {status}\n\n{summary}\n` |
| L3 | 请求体/流（不在本文） | 假 SSE 服务器 | 见 providers 手册 |
| L4 | 命令输出 + 退出码 + `--json` 流 | 本文 §4.1 的台架 | 归一化后逐字节 |

**命令逻辑与渲染解耦的收益**就体现在这里：L1 用纯函数跑几百个 fixture 只要毫秒；L4 只跑真实 argv，失败时能二分"是数据算错还是流走错"。

### 4.3 逐命令测试表

约定：`exit` 后是 `stdout` / `stderr` 的关键期望；格式细节引用 03 的小节。夹具缩写见下表。

**夹具**

| 名 | 内容 |
|---|---|
| `H0` | 空 `FREEHAND_HOME`，无凭据，`config.json` 不存在 |
| `HBAD` | `config.json` = 非法 JSON 两行 |
| `S1` | `sessions/<固定 id>/`：cwd=`<WORK>`，`meta` = {model_calls:3, input_tokens:1_234_567, output_tokens:45_678, status:idle}，title=`Refactor parser` |
| `T1` | `S1` + `trace/<id>/` 两个 request、hash 全对 |
| `T1B` | 同 `T1`，第 2 个 request 的 body 被改过（hash 不符） |
| `SK` | 用户级 skill `release` + 项目级 `db-migrations`（项目未信任） |
| `M1` | `mcp_servers`：`files`（stdio，`--persistent`）、`docs`（url） |
| `ST` | Freehand 1 个会话 + `<HOME>/.codex/.../rollout-x.jsonl` + `<HOME>/.claude/projects/p/a.jsonl` |
| `SSE` | 假 Responses 服务：脚本化 SSE |

**A. 入口 / 全局**

| # | argv | 夹具 | exit | 期望 |
|---|---|---|---|---|
| A-1 | `--version` | H0 | 0 | `freehand 0.1.4\n`；stderr 空（03 §1.1） |
| A-2 | `-V` | H0 | 2 | **拒绝**（Python 没有 `-V`） |
| A-3 | `-h`；`--help` | H0 | 0 | stdout 含全部 15 个命令名与 `usage`；stderr 空 |
| A-4 | （无参数，非 tty） | H0 | 2 | stderr `The interactive session needs a terminal; ...`（`cli.py:527-529`） |
| A-5 | `help` | H0 | 2 | 同上（**不是**帮助！`help` 是首消息，见 §1.4.2） |
| A-6 | `sessions` | HBAD | 2 | stderr 含 `is not valid JSON (line 2, column ` 与 `Fix it`；**文件未被改写**（`cli.py:1128-1134`，`tests/test_setup.py:18-29`） |
| A-7 | `web --json` | HBAD | 0（随后被 kill） | 坏 config 不阻断（`cli.py:1130`） |
| A-8 | `--prov anthropic status` | H0 | 1 | 缩写生效，等价 `--provider`（§1.4.3） |
| A-9 | `--provider openai-chat -p x` | H0 | 2 | stderr 03 §1.4 的长文案（`cli.py:1141-1144`） |
| A-10 | `--provider openai-chat sessions` | H0 | 0 | 子命令不受该校验影响（校验只在无命令时） |
| A-11 | `-p t "fix it"` | H0 | 2 | 解析后的冲突检查 → 2；`msg` = `give the task once: after -p, or as 'fix it' without -p`（`cli.py:1126-1127`，§1.4.7） |

**B. `login` / `logout` / `status`**

| # | argv | 夹具/输入 | exit | 期望 |
|---|---|---|---|---|
| B-1 | `login openai` | stdin=`sk-x\n` | 0 | stdout 逐行 = 03 §2.1 的 4 段；`auth.json` 0600（`cli.py:96-119`） |
| B-2 | `login openai` | stdin=空 | 1 | stderr `No key given; nothing was saved.`（`128-130`） |
| B-3 | `login openai` | stdin EOF | 1 | stdout 仅一个空行（`125-127`） |
| B-4 | `login` | SSE 不可达 | 1 | stderr 先可能有一行远程提示，再 `Sign-in failed: …`（`159-167`） |
| B-5 | `login` | `SSH_CONNECTION=…` | 1 | stderr 含 `ssh -L 1455:127.0.0.1:1455`；**不打开浏览器**（`142-151, 164`） |
| B-6 | `login --key-env GW` | stdin=`k\n` | 0 | stdout 含 `"api_key_env": "GW"`（`107-108`） |
| B-7 | `login openai --default` | stdin=`k\n` | 0 | `config.json.provider == "openai-responses"`（`114-118`） |
| B-8 | `logout openai` | 有 key / 无 key | 0 | `Removed the saved OpenAI API key.` / `No OpenAI API key is saved.`（`188-189`） |
| B-9 | `status` | H0 | 1 | 03 §2.3 全部行；**任何 key 明文都不出现**（`tests/test_setup.py:74`） |

**C. `models`**

| # | argv | 夹具 | exit | 期望 |
|---|---|---|---|---|
| C-1 | `models --sync --catalog-url <fake>` | 返回 3 条 | 0 | `Synced 3 model entries into <HOME>/models.json.`（`cli.py:243-244`） |
| C-2 | `models --sync` | 关闭 | 0 | `Catalog sync is disabled ...`（`246`） |
| C-3 | `models` | 无 provider 地址 | 1 | stderr `This provider has no address of its own: set "api_base" in config.json.`（`254-256`） |
| C-4 | `models` | name≠slug | 0 | `slug  (name)` 两个空格（`276`） |

**D. `sessions`**

| # | argv | 夹具 | exit | 期望 |
|---|---|---|---|---|
| D-1 | `sessions` | 无会话 | 0 | `No sessions here yet.`（`587`） |
| D-2 | `sessions --all` | 空 | 0 | `No sessions yet.` |
| D-3 | `sessions` | `S1` | 0 | 一帧固定列宽行（`584-585`）：`{id}  {when}  {calls:>4} calls  {in:>6.2f}M in  {title}` |
| D-4 | `sessions --all` | `S1` | 0 | 行尾追加两空格 + cwd（`583`） |
| D-5 | `sessions --limit 0` | `S1` | 0 | 无行、无空态（`580` 切片为空但 `rows` 非空） |
| D-6 | `sessions export <id>` | `S1` | 0 | 导出文本原样 + 一个换行（`567`） |
| D-7 | `sessions export <id> -o x.md` | `S1` | 0 | `Exported to x.md`；文件内容 = 导出文本（`564-565`） |
| D-8 | `sessions export <id> -o x.html` | `S1` | 0 | 自动走 HTML（`561`） |
| D-9 | `sessions export nope` | — | 1 | `No single session matches 'nope' (see \`freehand sessions\`).`（`557`） |
| D-10 | `sessions rm`（无 id） | `S1` | 1 | **`No single session matches None (see …)`**（`557`，`None!r`） |
| D-11 | `sessions rm <id>`，输入 `n` | `S1` | 1 | stdout 只有 prompt（无换行），无 `Deleted` |
| D-12 | `sessions rm <id>`，输入 `yes` | `S1` | 1 | **`yes` 不算确认**（`569` 只认 `"y"`） |
| D-13 | `sessions rm <id> -y` | `S1`+trace | 0 | `Deleted <id>`；会话目录与 trace 目录都没了（`573-575`） |

**E. `trace`**

| # | argv | 夹具 | exit | 期望 |
|---|---|---|---|---|
| E-1 | `trace`（本目录无会话） | H0 | 1 | `No session here yet (pass a session ID).`（`602-603`） |
| E-2 | `trace <id>` | 无 trace | 1 | `<id> has no call trace: sessions record one from this version of Freehand on.`（`606-608`） |
| E-3 | `trace <id> --request 2` | `T1` | 0 | `json.dumps(body, indent=1, ensure_ascii=False) + "\n"` 原样（`613, 619`） |
| E-4 | `trace <id> --request 9` | `T1` | 1 | `No request 9; this session has 1 to 2.`（`610-612`） |
| E-5 | `trace <id> --request 2 -o f` | `T1B` | 0 | `Request 2 written to f (it does NOT match the recorded hash)`（`616-617`） |
| E-6 | `trace <id> --verify` | `T1` | 0 | `2 of 2 requests rebuild exactly as sent`（`622-623`） |
| E-7 | `trace <id> --verify` | `T1B` | 1 | 同上 + `; these do not: 2`（`624`） |
| E-8 | `trace <id>` | `T1` | 0 | 03 §2.6 的汇总行 + 表头 + 行（`631-643`）；`·` 是 U+00B7 |

**F. `skills`**

| # | argv | 夹具 | exit | 期望 |
|---|---|---|---|---|
| F-1 | `skills` | 空 | 0 | `No skills. …` + 每行两空格缩进的目录（`656-659`） |
| F-2 | `skills` | `SK`，未信任 | 0 | 只有 `release`，末尾 `This folder is not trusted, ...`（`660-661`） |
| F-3 | `skills` | `SK`，已信任 | 0 | 两个 skill；条目 = `name  description[:100]\n    path`（`654-655`） |

**G. `mcp`**

| # | argv | 夹具 | exit | 期望 |
|---|---|---|---|---|
| G-1 | `mcp` | 空 | 0 | 03 §2.8.1 的长提示（`678-680`） |
| G-2 | `mcp` | `M1` | 0 | `files  <cmd> <args> (persistent)` / `docs  <url>`（`675-677`） |
| G-3 | `mcp list --timeout 5` | `M1` | 2 | **`--timeout` 只属于 tools/call**（`1089-1090`） |
| G-4 | `mcp add x --header NOEQ --url u` | — | 2 | `'NOEQ' is not NAME=VALUE.`（`684-688`）；env 先于 header 检查 |
| G-5 | `mcp add "bad name" --url u` | — | 2 | `A server's name is letters, digits, \`_\`, \`.\` and \`-\`.`（`690-692`） |
| G-6 | `mcp add x --url u -- cmd` | — | 2 | `Give either --url URL or, after \`--\`, the command that starts the server.`（`693-695`） |
| G-7 | `mcp add x` | — | 2 | 同上（两者都空） |
| G-8 | `mcp add x -- cmd --flag -- y` | — | 0 | **`argv == ["cmd","--flag","--","y"]`**；落盘 spec 的 `command/args` 一致（`696-699`） |
| G-9 | `mcp add x --url u --header A=1 --header A=2` | — | 0 | 后者覆盖（`dict`），`headers={"A":"2"}`（`689`） |
| G-10 | `mcp remove nope` | `M1` | 1 | `No MCP server is called 'nope'.`（`704-706`） |
| G-11 | `mcp tools nope` | `M1` | **2** | `No MCP server is called 'nope'; there are: files, docs.`（`710-714`）——与 G-10 的 1 不同，别统一 |
| G-12 | `mcp tools files` | `M1`+假服务 | 0 | 每行 `name  desc首行[:160]`；空则 `files offers no tools.`（`744-749`） |
| G-13 | `mcp tools files --json` | 同上 | 0 | 一个多行 JSON（`734-735`） |
| G-14 | `mcp tools files nope` | 同上 | 1 | `files has no tool 'nope'; it has: echo, fail.`（`738-741`） |
| G-15 | `mcp call files echo '{bad'` | 同上 | 2 | `The arguments are not valid JSON (...).`（`720-724`） |
| G-16 | `mcp call files echo '[1]'` | 同上 | 2 | `The arguments must be a JSON object, e.g. '{"path": "README.md"}'.`（`725-727`） |
| G-17 | `mcp call files fail` | 同上 | 1 | 结果文本打到 **stdout**，返回 1（`730-732`） |
| G-18 | `mcp call files echo -` | stdin JSON | 0 | 从 stdin 读（`719`） |
| G-19 | `mcp _daemon files` | `M1` | 长驻 | 不在 `-h` 里，但可运行（`1078-1079`） |

**H. `web` / daemon**

| # | argv | 夹具 | exit | 期望 |
|---|---|---|---|---|
| H-1 | `web --json --port 0` | H0 | 0（kill） | 首行 `{"url":"http://127.0.0.1:<p>/?token=…","version":"0.1.4"}`，已 flush（`774-775`） |
| H-2 | `web --port <占用>` | — | 1 | `Could not listen on 127.0.0.1:<port> (...).`（`768-772`） |
| H-3 | `web --background` | 无服务 | 0 | 一行 4 字段；`reused:false, stale:false`；`web.json` 0600（`daemon.py:34-47`） |
| H-4 | `web --background`（第二次） | 服务在 | 0 | `reused:true, stale:false` |
| H-5 | `web --background` | `FREEHAND_WEB_BUILD=a`→`b`，空闲 | 0 | 旧服务被 shutdown，返回新 url（`daemon.py:88-95`） |
| H-6 | `web --background` | 同上但 `busy:true` | 0 | `reused:true, stale:true`，且**没有** shutdown 请求（`86-87`） |
| H-7 | `web --daemon` | H0 | 0（SIGTERM） | 无 stdout；`web.json` 存在；进程退出后文件被删（`daemon.py:162-164`） |
| H-8 | `web --daemon` + `FREEHAND_WEB_IDLE_S=1` | — | 0 | 约 1–2s 后自行退出、`web.json` 消失（`daemon.py:143-149`） |
| H-9 | `web` | H0 | 0（^C） | 两行提示（`777-778`）；不传 `--no-open` 时尝试打开浏览器（测试里替身） |

**I. `stats`**

| # | argv | 夹具 | exit | 期望 |
|---|---|---|---|---|
| I-1 | `stats` | 空 | 0 | 标题行（`cli.py:956`）+ `Nothing recorded in this period.`（`959-960`） |
| I-2 | `stats` | `ST` | 0 | 表头 + 组行；列宽 `>8/>6/>7.2/>6/>7.3`；`width=max(len+[8])`（`stats.py:143-149`） |
| I-3 | `stats --by-model` | `ST` | 0 | 组名 `Tool · model`（`stats.py:138`） |
| I-4 | `stats --days 30` | `ST` | 0 | `last 30 days`（`{days:g}`，`cli.py:956`） |
| I-5 | 无价模型 | `ST` | 0 | 金额后 ` + unpriced`（`stats.py:147`） |

**J. `doctor`**

| # | argv | 夹具 | exit | 期望 |
|---|---|---|---|---|
| J-1 | `doctor` | 全绿 | 0 | 6 组行，顺序固定（`cli.py:838-872`）；`label:<16` |
| J-2 | `doctor` | 无 git / 无 shell | 0 | 前者 `!`（不置错，`834`），后者 `✗`（`847`）→ **1** |
| J-3 | `doctor` | auth.json 0644 | 1 | `mode 0o644 (too open; run \`chmod 600 <path>\`)`（`854-859`） |
| J-4 | `doctor` | disk > 1e9 | 0 | `!` + ` — run \`freehand gc\``（`872`）——`!` 不置错 |

**K. `gc`**

| # | argv | 夹具 | exit | 期望 |
|---|---|---|---|---|
| K-1 | `gc --dry-run` | 空 | 0 | `Nothing to clean (threshold: 30 days).`（`949`） |
| K-2 | `gc --dry-run` | 有旧 trash | 0 | `  would remove trash/<n> (<size>)` + `Would free <size>.`（`889, 947`） |
| K-3 | `gc` | 同上 | 0 | `removed` / `Freed`；文件真删（`890-894`） |
| K-4 | `gc --days 0` | 刚写的 trash | 0 | 阈值 0 也会命中（`880` 的 `max(0.0, days)`） |

**L. `update`**

| # | argv | 夹具 | exit | 期望 |
|---|---|---|---|---|
| L-1 | `update` | 源码 checkout | 0 | `… runs from a source checkout at …; update it with git pull.`（`979-982`） |
| L-2 | `update` | 假 `uv` 不在 PATH | 1 | `Freehand was installed with uv, which is not on PATH. Run: uv tool upgrade freehand-ai`（`983-985`） |
| L-3 | `update` | 假 `uv` 在 PATH | 假进程码 | `Freehand 0.1.4: uv tool upgrade freehand-ai`，return = 子进程码（`986-987`） |

**M. `check`**

| # | argv | 夹具 | exit | 期望 |
|---|---|---|---|---|
| M-1 | `check` | 无凭据 | 1 | stderr = `credentials_problem` 原文（`334-337`） |
| M-2 | `check --provider openai-responses --api-base <fake> --api-key-env K --model m` | 假 SSE | 0/1 | 03 §2.14 的逐行；`--effort` 显示 `low`（默认） |
| M-3 | `--provider … --api-base … check` | 同上 | 同上 | 顶层三项**继承**到 check（`1116-1118`，`tests/test_ux_matrix.py:92-100`） |
| M-4 | `--effort high check` | 同上 | 同上 | 输出仍是 `reasoning effort low`（§1.4.5 的真差异） |
| M-5 | `check` | 模型列表为空且无 `--model` | 1 | stderr `Pass --model MODEL (none configured and model list returned none).`（`350-352`） |

**N. headless**

| # | argv | 夹具 | exit | 期望 |
|---|---|---|---|---|
| N-1 | `-p "say hi"` | `SSE` | 0 | stdout 只有回答 + `\n`；stderr 有活动与收尾行 |
| N-2 | `-p ""` | — | 2 | `No task: ...`（`420-422`） |
| N-3 | `-p -` | stdin 空 | 2 | 同上 |
| N-4 | `-p -` | stdin 多行 | 0 | 请求里的首条消息以 stdin 全文结尾（`tests/test_setup.py:213`） |
| N-5 | `-p x` | 无凭据 | 2 | stderr = problem；`sessions/` 与 `trace/` **都空**（`454-456`） |
| N-6 | `-p x --json` | 无凭据 | 2 | stderr = problem；stdout **一行** `{"type":"result","status":"error","summary":…}`（`458-459`） |
| N-7 | `-p x --json` | `SSE` | 0 | 首行 `session`（6 字段：`type/schema/id/path/version/resumed`）+ 中间事件 + 末行 `result`；**每行可解析**；无裸文本（§2.5） |
| N-8 | `-c -p y --json` | 已有会话 | 0 | 首行 `resumed:true`；末行 `status:"replied"`（`tests/test_setup.py:231-232`） |
| N-9 | `--resume nope -p x` | — | 2 | `No single session matches 'nope' (see \`freehand sessions --all\`).`（`427-428`） |
| N-10 | `--resume -p x` | 有会话 | 0 | 续最近会话，**不报空串错误**（§1.4.4） |
| N-11 | `-c -p x` | 无会话 | 0 | stderr `No earlier session in this directory; starting a new one.`，然后新会话（`433-434`） |
| N-12 | `-c --provider p -p x` | 有会话 | 0 | stderr `Ignored for a resumed session: --provider.`（`438-441`） |
| N-13 | `-p x`（^C） | `SSE` 慢 | 130 | `result.md` = `# interrupted\n\ninterrupted by the user\n`（`ui.py:3063-3068`） |
| N-14 | `freehand "fix it"`（PTY） | `SSE` | 0 退出 | 发出的首条消息以 `fix it` 结尾（`tests/test_fullscreen.py:89-108`） |

**O. 交互边界**

| # | argv | 夹具 | exit | 期望 |
|---|---|---|---|---|
| O-1 | （无参数，非 tty） | H0 | 2 | 同 A-4 |
| O-2 | `--resume`（非 tty） | H0 | 2 | 先撞 tty 检查（`527`），**不**弹选择器 |
| O-3 | `--resume sessions` | H0 | 2 | 非 tty → 2；在 PTY 下是"按前缀 `sessions` 恢复"（`cli.py:483-484` 与 argparse 的贪婪） |
| O-4 | `-c`（非 tty） | H0 | 2 | 同 O-1（tty 检查在最前） |

> G-8、N-7、N-10、A-5、D-10、D-12、M-4 是这张表里**最值得先写**的 7 条：它们各自代表一个"看起来能跑、其实已经漂"的陷阱。

### 4.4 帮助文本怎么算"等价"

argparse 的版式（`usage:` 小写、子命令名内联、无默认值、`error:` 前置 `freehand:`）与 clap 4 的版式（`Usage:`、`[COMMAND]`、`[default: …]`、`tip:`）**不可能逐字节相同**。把"等价"定义成可判定的四条，而不是一句"看起来一样"：

| 判据 | 怎么测 | 必须 |
|---|---|---|
| ① 命令面 | 从 `--help` 抽取子命令名集合，与当前 15 个逐一比对，**且顺序一致** | ✅ 严格 |
| ② 参数面 | 每个子命令 `-h` 的输出里，出现该命令**全部**选项串（含 `-p/--print`、`-o/--output`、`-y/--yes`、`--fork-session`），且**不出现**其它命令的选项 | ✅ 严格 |
| ③ 文案 | `cli.py:1024-1110` 的 help 字符串逐条作为**子串**出现在对应行（含手动写的 "(default 1455)" 等） | ✅ 严格 |
| ④ 版式 | usage 行前缀、换行位置、`[default:]`、错误信息顺序 | ❌ 允许不同，写进 `docs` 的差异表 |

另外三条硬检查：
- `freehand --help` 与每个 `freehand <cmd> --help` 都必须 **exit 0 且只写 stdout**（`argparse` 的行为）。
- `_daemon` 与 `web --daemon` **不得**出现在任何 `--help` 里（`hide(true)` 对应 `SUPPRESS`）。
- `freehand help` **不得**变成帮助（§1.4.2）——这条比"帮助文本像不像"重要得多，因为它决定了一条命令是否存在。

**不要**为了通过 ④ 去魔改 clap 的输出（例如 `override_usage` 手拼整个 usage 字符串）：那会随 clap 升级漂，且一旦加命令就忘改。把 ④ 明确列为"已知差异"，在 CI 里只断言 ①②③。

### 4.5 daemon 的验证

单测（进程内，把传输层抽成 trait，对应 `tests/test_daemon.py` 的 monkeypatch）：

| 用例 | 做法 | 断言 |
|---|---|---|
| 复用 | 假 ping 返回同 build | `reused:true, stale:false`，且**不发** shutdown |
| 忙时保留 | 假 ping 返回 `busy:true` + 旧 build | `reused:true, stale:true`，version 来自**服务端**，不发 shutdown |
| 空闲替换 | 假 ping 返回旧 build + 不 busy | 发 shutdown，轮询到不通，然后 spawn |
| 截断响应 | shutdown 的响应读一半就断 | 当成不可用继续走（`test_daemon.py:21-47`） |
| 超时 | 子进程永不起 | `RuntimeError`，消息含 `web.log` 路径与末 5 行（`daemon.py:114-121`） |
| 原子写 | 检查临时文件 | 目录里无 `.tmp` 残留；`web.json` 0600 |
| 空闲退出 | `FREEHAND_WEB_IDLE_S=1` | 约 1–2s 内 `web.json` 消失（`daemon.py:143-149`） |
| 单实例 | 并发两次 `ensure` | 不允许出现两个 `web.json` 写入者（Python 靠 `os.replace` 的最后写入者 + pid 校验，`162-164`；Rust 建议加文件锁） |

集成（真进程）：H-3…H-8 已覆盖。**端口与 pid 不进快照**，只断言形状：`http://127.0.0.1:\d+/\?token=[A-Za-z0-9_-]{32}`。

### 4.6 headless 的验证

**假 provider 的最小契约**（与 `tests/fakes.py` 同形状，由测试持有）：
- `POST /v1/responses`，请求体记录进 `requests`；
- 按脚本回 SSE：`response.output_item.done`（tool call）、`response.output_text.delta`、`response.completed`；
- 支持"下一轮不同回答"的队列（`tests/fakes.py` 的 `[[say("a")], [say("b")]]`）。

断言清单（N-1…N-13 之外）：
- `<session>/task.md` == `context_block(work, project=trusted) + task + "\n"`，**结尾只有一个 `\n`**（`cli.py:461-462`）；
- `<session>/log/result.md` == `# done\n\n<reply>\n`（`agent.py:1586`）；
- `meta.json.status` 与 `result.md` 的第一行一致；
- `--json` 时把 stdout 全量 `split_lines().map(serde_json::from_str)`，**零失败**；
- stderr 里不含 `\x1b[`；
- 无凭据时 `sessions/` 与 `trace/` 下**没有任何残留目录**（`454-456`）。

**^C（N-13）**：Unix 专用（Windows 的 CTRL_C 语义不同，单列）。做法：起子进程 → 等 stderr 出现活动行 → `kill(pid, SIGINT)` → 等退出 → 断言 130 与 `result.md`。给足超时，别用固定 `sleep`。

### 4.7 周边模块的落点（不是命令，但会被 CLI 拉起）

| 模块 | 谁调用 | 落点 | 验证 |
|---|---|---|---|
| `hooks.py` | `ui.run_headless`（`ui.py:3039`）与交互入口；**`cli.py` 本身不 import** | `freehand-hooks` crate，`attach(agent, session_dir, workdir)` | 见下 4 条 |
| `stats.py` | 仅 `cmd_stats`（`cli.py:1156-1164`） | `freehand-cli/src/cmd/stats.rs` + 纯 `report()` | I-1…I-5 |
| `terminal_child.py` | 仅 `server` 的浏览器内终端（`terminals.py:35`），**CLI 不引用** | 与 TUI 手册同批；`portable-pty` / `libc::ioctl(TIOCSCTTY)` | 不属 CLI 验收 |
| `usercommands.py` / `suggestions.py` / `brand.py` | 仅 TUI / web（03 §5.6 已确认 CLI 无引用） | 不进 `freehand-cli` | 不属 CLI 验收 |

`hooks.py` 的实现要点（全部有行号）：
- `EVENTS = ("on_session_start","pre_bash","post_bash","post_turn")`（`hooks.py:23`），`DEFAULT_TIMEOUT_S=15.0`、`MAX_TIMEOUT_S=120.0`（24-25）。
- `configured()` 只读**用户** `config.json` 的 `hooks`，绝不读仓库（`hooks.py:28-49`）；单条可以是 str 或 dict；`timeout_s` 被夹到 `[1, 120]`（43-48）。
- `run_event`：`shell=True`（→ POSIX 上是 `/bin/sh -c`，**不是** bash）、stdin 一行 JSON（`ensure_ascii=False`）、`cwd` 若不存在则 `None`、超时/OSError 都只在 `blocking` 时返回原因（52-75）。
- `blocking` 只有 `pre_bash`；非零退出取 `stderr or stdout`，**截 1000 字符**，空则 `hook exited with status N`（72-74）。
- `attach` 挂 `agent.pre_bash_hook`/`post_bash_hook` 并在会话开始时触发 `on_session_start`（78-91）；`post_bash` 的 `duration_s` 四舍五入到 3 位（86-87）。

验证（5 条）：合法 JSON 事件体逐字节（事件名 + payload 键）、`pre_bash` 非零退出 → 模型看到的原因、超时文案 `hook timed out after 10s`、`configured` 对 str/dict/list/垃圾输入的四类容错、仓库里的 `AGENTS.md` **不能**配置 hook（写一个带 `hooks` 的仓库文件，断言不执行）。
Rust 注意：`timeout_s:g`（`hooks.py:66`）对 10.0 输出 `10`；`shell=True` 在 Windows 上要映射成 `cmd /C` 并在差异表里记录（上游不支持 Windows，属 M9 扩张）。

---

## 5. 最容易写错的 5 点（含后果）

### 5.1 `result.md` 由 `Agent::finish` 写，不是 CLI 的产物

- 事实：`agent.py:1583-1591`，路径 `<session>/log/result.md`，内容 `format!("# {status}\n\n{summary}\n")`（`1586`）；调用点在 `agent.py:1618`（`run()`）与 `ui.py:3067`（^C）。
- 错误写法：在 `run_print` 末尾把 summary 写进 `<session>/result.md` 或 cwd 的 `result.md`；或者 `-p` 时把 `log/result.md` 当"输出文件"再写一遍；或者用 serde 美化（`{"status":…}`）。
- 后果：`sessions export`（`session.export_markdown`）、`freehand trace`、Web 的会话页都读这个文件；位置或字节一变，**存量会话全部显示错**，且 L2 夹具（01-alignment §L2）同时红。最隐蔽的是"多写一份"：会话里出现两个 `result.md`，续跑时读到旧的。

### 5.2 `--json` 与 summary 互斥

- 事实：`ui.py:3072-3077` 发完 `result` 事件 `return rc, ""`；`cli.py:464` 的 `if summary:` 因此不打印。
- 错误写法：`run_headless` 正常返回 summary，`run_print` 照常 `print`；或"贴心地"在 `result` 后再打一行人类可读小结。
- 后果：stdout 变成"JSONL + 一行裸文本"，`jq`/`JSON.parse` 直接失败；下游自动化把裸文本当事件解析时报 `Unexpected token`。同时 `result.summary` 与多出来的那行内容重复，用户会以为是两次回答。**另一个同源错误**：`result` 事件少写 `usage` 里的键（`ui.py:3075-3076`），或首行 `session` 漏 `schema`/`resumed`——这是 schema 破坏，`JSON_SCHEMA` 的约定就失效了（`ui.py:3029`）。

### 5.3 `add` 不是顶层命令，`mcp` 不带动作 = `list`

- 事实：`mcp` 是顶层，`add/remove/tools/call/list/_daemon` 是它的子解析器（`cli.py:1063-1090`）；`action = args.action or "list"`（`673`）。
- 错误写法：把 `add` 提升成顶层命令（"反正用户会这么敲"）；或让 `freehand mcp` 报错要求子命令。
- 后果：命令面从 15 变 16（0.1.4 已是 15），`first_message` 的 `commands` 集合跟着变（`cli.py:1122`）——`freehand add something` 不再被当首消息，行为与文档/脚本不符；`freehand mcp` 从"列出服务器"变成 exit 2，而 03 §2.8.1 的空态文案（`678-680`）正是写给这条命令的。`_daemon` 若忘了 `hide`，帮助里多一条内部命令；若忘了保留，`persistent` 模式（`mcp.py:290`）整个失效。

### 5.4 两个预处理：`first_message` 与 `mcp add --` 预切分

- 事实：`cli.py:470-501`；采集顺序 `commands → first_message → parse`（`1122-1124`）；冲突报错 `1126-1127`。
- 错误写法：直接 `Cli::parse_from(argv)`，把首词当 "unrecognized subcommand"；或用 clap 的 `trailing_var_arg` 一次吃掉 `--` 之后的所有内容，结果 `mcp add x -- cmd -- a` 里的第二个 `--` 丢失，或 `--flag` 被当选项拒绝。
- 后果：`freehand "fix the failing test"` —— 上游最常见的一条命令 —— 直接报错；`mcp add NAME -- COMMAND [ARGS...]` 带 `--flag`/`--` 的命令行无法保存，MCP 服务器起不来。还有三个次生错误：`VALUE_OPTIONS` 用前缀匹配（丢掉 `--model=m "task"` 的首词）、`--resume` 的"可选 ID"不吃（`--resume 2026 -p x` 把 `2026` 当首消息）、以及 `-p` 与首词同时给时不报 2。

### 5.5 `--resume` 的 `const=""` 真值分叉，以及 `check` 的 flag 继承

- 事实：`--resume` 是 `nargs="?"` + `const=""`（`cli.py:1011-1012`）；headless 用 `if resume:`（`424`）→ 空串走 `elif ... resume is not None`（`429`）→ 视作 `-c`；交互用 `args.resume or None`（`531`）→ 空串变 `None` → 弹选择器。`check` 的 `--provider/--api-base/--api-key-env` 是 `SUPPRESS`（`1116-1118`），靠"顶层同名参数幸存"继承；`--effort` 非 SUPPRESS 且默认 `low`（`1120`），于是顶层 `--effort` **被忽略**。
- 错误写法：`Option<String>` 直接 `match`（`Some("")` 时去 `find("")` 报 `No single session matches ''`）；把 `check` 的四项合并成一个结构体并给默认值（默认值会盖掉顶层）；或让 `--effort` 也继承（"看起来更一致"）。
- 后果：`freehand --resume -p "继续"` 从"续最近的会话"变成 exit 2，脚本直接断；`freehand --provider anthropic check` 会连到**默认 provider**（`tests/test_ux_matrix.py:92-100` 正是为这条加的回归），表现为 401 或打错端点；`freehand --effort high check` 悄悄变成 low，`check` 的结论（推理强度相关的那几行）与实际请求不符。

---

## 6. 次要但会返工的清单

| 点 | 事实 | 怎么错 |
|---|---|---|
| `sessions rm` 不带 id | `{args.id!r}` 对 `None` 打印 `None`（`cli.py:557`） | 统一成 `''` → 文案变 `matches ''` |
| `yes` 不算确认 | `.lower() != "y"`（`569`） | 接受 `yes` → 多删会话 |
| `doctor` 的 `!` 不置错 | 只有 `passed is False` 才 `ok=False`（`832-834`） | 把 `!` 当失败 → exit 1 |
| `mcp tools` 未知 server 是 2，`mcp remove` 是 1 | `712-714` vs `704-706` | 统一成一个码 |
| `--json` / `--model` 不是 global | argparse 里顶层参数只在子命令前有效 | 在 clap 加 `global(true)` → `freehand sessions --json` 被接受 |
| `sessions --limit` 默认 30 | `cli.py:1051` | 默认无限 → 大目录输出爆掉 |
| `gc` 与 `stats` 的 `{days:g}` | `cli.py:949/956` | 用 `{}` 打 `30.0`/`7.0` |
| `_fmt_bytes` 的 GB 上限 | `cli.py:991-996`：`unit == "GB"` 时不再进位 | 用现成 humanize → `1.0 TB` |
| `login` 的 port 默认写死在 help 里 | `cli.py:1032`；`auth.DEFAULT_PORT` | 默认值改了但文案没改 |
| `web --daemon` 失败时的端口文案 | 用 `args.port`（可能是 0，`cli.py:771`） | 用实际端口 → 文案不同 |
| `mcp add` 的 env 错误先于 header | `cli.py:684-689` 的循环顺序 | 顺序反了 → 首个错误不同 |
| `check` 的 `--effort` 只有 3 档 | `cli.py:1120` vs `1016` | 复用 5 档 enum → 接受 `xhigh` |

---

## 7. 完成判定（本模块）

同时满足才算完（对齐 06-playbook §6）：

1. §4.3 的 A/B/D/G/H/N 六组全绿，其中 G-8、N-7、N-10、A-5、D-10、M-4 必须**先写**（它们锁的是同一份 Python 语义）；
2. `docs/03-interfaces-cli.md` 的每条格式串至少被一个断言覆盖，且断言来自 `gen_cli_golden.py`，没有手写期望；
3. `--json` 的 stdout 全量可解析、无裸行；`result.md` 与 `<session>/log/result.md` 字节相等；
4. daemon 的复用/替换/忙时保留/空闲退出四条路径在**进程内**单测里有覆盖，另有至少一条真进程集成；
5. §5 的五个错误各有一个"反例测试"（故意按错误写法实现时测试必须红）——这是唯一能证明手册被执行的方式；
6. Windows 上与上游不可比的部分（§1.4.11、§4.1 第 7 条归一化、`hooks` 的 `cmd /C`）已在差异表中逐条登记。
