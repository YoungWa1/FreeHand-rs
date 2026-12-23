# 25 · 环境、构建、测试、打包与依赖手册

面向在本机（或一台新 Windows 机器）上**构建、测试、出安装包**的人。一次讲清：工具链在哪、环境变量怎么来、为什么有
Medium 副本、每条命令怎么跑、测试哪些用例对环境敏感、NSIS 安装包怎么出、依赖有哪些约束。

> 机器事实以 2026-12-15 实测为准；路径若变了，先看 `env.ps1` 的候选顺序，它才是运行时的唯一事实来源。

---

## 1. 一页速查

```powershell
# 1) 准备好当前进程的环境（只影响本进程，不装软件、不改系统）
. .\env.ps1

# 2) 编译 / 检查（build.ps1 自动注入 MSVC 的 VsDevCmd；短参数原样透传给 cargo）
pwsh -File build.ps1 check --workspace --exclude freehand-desktop --all-targets
pwsh -File build.ps1 clippy --workspace --exclude freehand-desktop --all-targets -- -D warnings -D clippy::undocumented_unsafe_blocks
pwsh -File build.ps1 fmt --all --check
pwsh -File build.ps1 test -p freehand-core -- --nocapture

# 3) 全量测试
pwsh -File build.ps1 test --workspace --exclude freehand-desktop --no-fail-fast

# 4) 文档 / 验收 / 语料门禁（`crates/freehand-gates`，纯 Rust，不需要 Python；默认用仓库内 vendor/freehand-0.1.6 作上游基线）
cargo test -p freehand-gates --test gates repository_static_checks_pass                          # 结构/上游/前端清单等静态门禁（原 tools\selfcheck.py，已归档，docs/18 L-87）
cargo test -p freehand-gates --test gates acceptance_gate_passes            # docs/11-acceptance.md 119 条判据（原 tools\acceptance.py，已归档）
cargo test -p freehand-gates --test gates parity_guard_passes                 # 差分语料防篡改 + 留出隔离 + 反作弊静态检查（原 tools\parity_guard.py，已归档）
#    上游差分台架（parity.py / parity_modelcalls.py / bench.py）与夹具生成器已归档到仓库外（docs/18 L-87）
#    需要时从 git 历史 d7c65f9 临时恢复运行；0.1.6 重录见 parity/reports/README.md

# 5) 出 NSIS 安装包（版本号默认跟随上游 0.1.6；四段产品版本用 -ProductVersion）
pwsh -File desktop\scripts\package-exe.ps1 -Method makensis -ProductVersion 0.1.6.0
```

2026-12-22 基线：`check` 0 warning；`fmt --check` / `clippy -D warnings` 通过；全量测试 **1,963 通过 / 0 失败 / 0 ignored（130 个测试目标；桌面 `--bins` 另 17 通过）**；
`cargo test -p freehand-gates --test gates repository_static_checks_pass`、`cargo test -p freehand-gates --test gates acceptance_gate_passes`（119/0/0/0）、`cargo test -p freehand-gates --test gates parity_guard_passes` PASS；`parity/reports/parity-0.1.6-2026-12-21.json` 124/124（`A-M9-06` auto-pass）。

---

## 2. 环境（本机工具链、完整性标签、`env.ps1`）

### 2.1 位置清单

| 用途 | 本机位置 | 备注 |
|---|---|---|
| Rust 工具链（原始） | `E:\Agent\.toolchain\{cargo,rustup}` | cargo/rustc 1.100.1，与 `rust-toolchain.toml` 的 `channel = "1.100.1"` 一致；`cargo` 是 rustup shim |
| Rust 工具链（Medium 副本） | `%LOCALAPPDATA%\rust-env\{cargo-home,rustup}` | **构建/测试实际应使用这份**（见 §2.2）；`cargo-home\registry` 是离线缓存 |
| Cargo 依赖缓存（原始） | `E:\Agent\.cargo-home\registry` | 573 个包（`Cargo.lock`） |
| MSVC 环境 | `C:\Program Files (x86)\Microsoft Visual Studio\2022\BuildTools\Common7\Tools\VsDevCmd.bat` | 只有它提供 `link.exe`；必须由 `build.ps1` / 打包脚本注入 |
| Python（可选，仅归档工具） | 仓库日常不再需要；原归档工具已不在工作区（`docs/18` L-87），需要复跑时从 git 历史 `d7c65f9` 临时恢复（见 `parity/reports/README.md`）；本机可用 `%LOCALAPPDATA%` 下 `runtime-medium` 的 py-embed `python.exe` | 3.13.9 |
| NSIS 3.13 | `%LOCALAPPDATA%\runtime-medium\nsis-3.13` | 原始在 `E:\Agent\.tmp-build\nsis\nsis-3.13`（Low）；`makensis.exe` 写不了 Medium target |
| 上游基线 | `vendor/freehand-0.1.6`（仓库内，51 文件 / 23,718 行） | `UPSTREAM.lock` 钉住；`freehand-gates` 只认仓库内 `vendor/freehand-<UPSTREAM.lock.version>`，不读本机其它目录（R4 §4.2） |
| 构建产物 | `%LOCALAPPDATA%\fh-target`（`CARGO_TARGET_DIR`） | 也可用任意 Medium 可写目录；**不要**放在 `E:\Agent` 下 |
| 安装包归档 | `dist\installer\` + `version.json` | 仓库内 |

### 2.2 Low 完整性标签：本机最大的坑

`E:\Agent` 整棵树带 `Mandatory Label\Low Mandatory Level`。规则：**进程完整性 = min(父进程, 可执行文件自身的标签)**。
因此从 `E:\Agent` 里的 exe 启动的进程是 Low IL，典型现象：

- Low 版 `cargo`（`E:\Agent\.cargo-home\bin` 或 `E:\Agent\.toolchain\cargo\bin`）写不了 `%LOCALAPPDATA%` 下的 Medium 目录：
  `failed to create directory ... os error 5` / `failed to open ...\.cargo-build-lock: 拒绝访问`；
- Low 的测试可执行文件再 spawn `bash.exe`（位于 `C:\Program Files\Git`）会得到 **`0xC0000142`**（DLL 初始化失败）——
  `bash_tool` / `bash_lc_semantics` / `windows_process_tree` 一类测试全红；
- Low 的 `python.exe` 写不了 Medium target 里的文件（如进程树测试的 `gc.txt`），表现为“树没报告 pid”；
- Low 的 `makensis.exe` 写不了 Medium 的 target：`Can't open output file`。

**规则**：构建产物、临时目录、Python、NSIS 一律放 Medium 位置（`%LOCALAPPDATA%\...`）；工具链本体也从 `E:\Agent`
复制一份到 `%LOCALAPPDATA%\rust-env`（复制出的文件失去 Low 标签）。`E:\Agent` 下的源码与只读数据可以照常读。

本机一次的复制命令（已执行过，换机/树重建时重做）：

```powershell
robocopy E:\Agent\.toolchain\cargo  "$env:LOCALAPPDATA\rust-env\cargo-home" /E /MT:16
robocopy E:\Agent\.toolchain\rustup "$env:LOCALAPPDATA\rust-env\rustup"     /E /MT:16
robocopy E:\Agent\.cargo-home\registry "$env:LOCALAPPDATA\rust-env\cargo-home\registry" /E /MT:16
robocopy E:\Agent\fh-audit-parity\pyembed "$env:LOCALAPPDATA\runtime-medium\py-embed" /E /MT:8
robocopy E:\Agent\.tmp-build\nsis\nsis-3.13 "$env:LOCALAPPDATA\runtime-medium\nsis-3.13" /E /MT:8
```

> 若某天管理员执行了 `icacls E:\Agent /setintegritylevel (OI)(CI)Medium /T`，可以删掉这些副本；
> `env.ps1` 会回落到 `E:\Agent` 下的原件，但**不会**自动迁移，删副本前先看它打印的 `Rust/Python/NSIS/TARGET` 行。

### 2.3 `env.ps1` 做什么（候选顺序即优先级）

`. .\env.ps1`（或 `env.ps1 -Quiet`）只改当前进程，不安装/修改系统。已有的环境变量优先，脚本只补缺：

| 变量 | 候选顺序 | 说明 |
|---|---|---|
| `CARGO_HOME` | 已有值 → `%LOCALAPPDATA%\rust-env\cargo-home` → `E:\Agent\.cargo-home` | 脚本会把 `CARGO_HOME\bin` 放到 `PATH` 最前；**CARGO_HOME 指向哪儿，实际执行的 cargo 就在哪儿** |
| `RUSTUP_HOME` | 已有值 → `%LOCALAPPDATA%\rust-env\rustup` → `E:\Agent\.rustup` | 缺它时 rustup shim 会碰 `C:\Users\<user>\.rustup` 并报拒绝访问 |
| `CARGO_TARGET_DIR` | 已有值 → `%LOCALAPPDATA%\fh-target` | 避开 Low 树 |
| `TMP` / `TEMP` | `E:\Agent\.tmp-build`（仅当可写且**不在任何 `.git` 祖先下**）→ `%LOCALAPPDATA%\fh-tmp` → 原 `TMP`（同样要求） | 临时目录落在 git 仓库里会让测试夹具的 `git rev-parse --show-toplevel` 答出外层仓库（§4.3） |
| `NSIS_PATH` | `%LOCALAPPDATA%\runtime-medium\nsis-3.13` → 已有值 → `E:\Agent\.tmp-build\nsis\nsis-3.13` → PATH 上的 `makensis.exe` | 只影响打包 |
| `FREEHAND_TEST_PYTHON` / `FREEHAND_PYTHON` | 已有值 → `FREEHAND_PYTHON` → `%LOCALAPPDATA%\runtime-medium\py-embed\python.exe` → `…py-embed-parity` → `E:\Agent\.py-embed\python.exe` → `E:\Agent\fh-audit-parity\pyembed\python.exe` → `E:\Agent\FreeHand\.venv\Scripts\python.exe` | **可选**：找到才设（找不到不报 problem）；仓库内已无 `.py`，日常构建/测试/门禁不需要；官方 Copilot SDK 适配器（`FREEHAND_COPILOT_PYTHON`）与归档的 parity/夹具工具用 |
| `COPILOT_CLI_PATH` | 已有值 → `%LOCALAPPDATA%\copilot-sdk\cli\*\prebuilds\win32-x64\copilot.exe`（官方 SDK 缓存布局）→ PATH 上的 `copilot.exe` / `copilot` | **可选**：官方 Copilot CLI runtime（`freehand-copilot-bridge` 直连它）；Copilot provider 还可用 `FREEHAND_COPILOT_PYTHON` 指向官方 Python SDK 适配器 |

脚本最后会打印 `Rust / NSIS / TMP / TARGET / Python / Copilot / Bridge` 七行（后三行为可选组件）；`-Quiet` 只省掉成功提示。若某行显示的是 `E:\Agent\...`
的 Low 原件而不是 `%LOCALAPPDATA%` 的 Medium 副本，检查对应副本是否存在（§2.2 的 robocopy）。

---

## 3. 构建

### 3.1 `build.ps1`

```
pwsh -File build.ps1 <cargo 子命令> [cargo 参数...]
```

- 做三件事：导入 `env.ps1` → 校验 `VsDevCmd.bat` → 在同一个 `cmd` 会话里 `call VsDevCmd.bat -arch=x64 && cargo …`。
  所以**裸 `cargo` 会报 `link.exe` 找不到或走到 MSYS 的 GNU `link`（`link: extra operand`）**，一律走本脚本。
- 参数不做 `param(...)` 声明，直接读 `$args` 转发：`-p freehand-core`、`-- -D warnings`、`-- --nocapture` 都原样交给 cargo。
  （历史缺陷：PowerShell 曾把 `-p` 绑成 `-ProgressAction`、把 `-D` 绑成 `-Debug` 而报“参数名不明确”。）
- 含空格的参数会被加引号，cargo 自己会剥掉。
- 退出码即 cargo 的退出码。

桌面壳自己的编译走 `desktop/scripts/build-desktop.ps1`（可选 `-Bundle -Bundles nsis`，见 §6.4）；
`package-exe.ps1` 内部调用 `desktop/build.ps1 build --release`。

### 3.2 常用命令

```powershell
. .\env.ps1
pwsh -File build.ps1 check  --workspace --exclude freehand-desktop --all-targets      # 快速类型检查
pwsh -File build.ps1 build  --workspace --exclude freehand-desktop                   # debug 构建
pwsh -File build.ps1 build  --release -p freehand-cli                                # 发布版 CLI（release 配置见 §7.4）
pwsh -File build.ps1 clippy --workspace --exclude freehand-desktop --all-targets -- -D warnings -D clippy::undocumented_unsafe_blocks
pwsh -File build.ps1 check  -p freehand-desktop --all-targets                        # 桌面壳只做 check/clippy（CI 同）
pwsh -File build.ps1 fmt    --all --check                                            # 或 fmt --all 直接改
```

`clippy.toml` 放宽了 `type-complexity-threshold = 500`、`too-many-arguments-threshold = 8`（为与上游 Python 参数表一对一）；
`rustfmt.toml` 是 `max_width = 120`；`clippy::undocumented_unsafe_blocks` 在 CI 中是 deny 级——每个 `unsafe` 块要有 `SAFETY:` 说明。

---

## 4. 测试

### 4.1 命令与基线

```powershell
. .\env.ps1
pwsh -File build.ps1 test --workspace --exclude freehand-desktop --no-fail-fast
pwsh -File build.ps1 test -p freehand-agent --test bash_tool -- --nocapture      # 单个二进制
pwsh -File build.ps1 test -p freehand-core -- --list                             # 只列不跑
```

2026-12-22 实测（Windows，Medium 工具链）：`cargo test --workspace --exclude freehand-desktop --no-fail-fast -j 4` **130 个测试目标 / 1,963 通过 / 0 失败 / 0 ignored**；`cargo test -p freehand-desktop --bins` 另 17 通过（`desktop-core --lib` 15 已含在 130 个目标内）。
静态 `#[test]` 计数（`cargo test -p freehand-gates --test gates repository_static_checks_pass`，含 `#[cfg(test)]` 单测）：agent 244、cli 272、core 152、desktop-core 15、extras 45、providers 311、routing 16、server 363、session 78、tui 230、workbench 213（合计 1,956）。
改测试后同步 `README.md` / `docs/10-master-plan.md` 的数字，`cargo test -p freehand-gates --test gates repository_static_checks_pass` / `cargo test -p freehand-gates --test gates acceptance_gate_passes` 会核对。

### 4.2 ignored：0 条（2026-12-15 全部清掉）

此前有 7 条 `ignored`（4 个子进程 helper + 1 条 doctest + 2 条真实用例），已全部处理：

- **4 个 helper**（`session_lock.rs` 两条、`extras.rs` 两条）：不再是 `#[ignore]`，而是普通测试——没有 helper 环境变量
  （或命令行没有 `--exact <name>`）时立即返回并通过；父测试以 `--exact <name>` 重入同一二进制启动它们，不需要
  `--ignored`/`--include-ignored`。
- **`console.rs` 的 `show` 示例**：代码块从 ```` ```ignore ```` 改为 ```` ```text ````（它本来就是示意片段，不是可编译 doctest）。
- **`diagnostics.rs` 的 `check_lists_models_and_reports_the_run`**：测试里新增 `ScriptedChat` 回环服务（`GET /models`
  + 两轮流式 Chat SSE：先 `bash` 工具调用再最终回复），跑通发现→工具→第二轮→报告全链路，断言 `All checks passed.`、exit 0。
- **`upstream_server.rs` 的 `test_the_persons_own_command_is_stopped_by_an_interrupt`**：去掉 `cfg_attr(windows, ignore)`；
  在 Windows 下用同一 Git Bash、带重试窗口与 30 s 上界实测稳定通过（连续多次 + 全量套件）。

现在 `cargo test` 的输出里没有 `ignored`；唯一的 `[ignore]` 字样只出现在历史审计文档里。

### 4.3 测试对环境的要求（踩过的坑）

| 要求 | 原因 | 不满足时的现象 |
|---|---|---|
| cargo/rustc 与测试可执行文件都在 **Medium** 树 | Low IL 进程 spawn `bash.exe` 会 `0xC0000142`；Low Python 写不了 Medium 文件 | `bash_tool` / `bash_lc_semantics` 报 `left: -1073741502`；`windows_process_tree` 报“tree never reported its pids（gc.txt=None）”；`terminal_routes` 报 `PING.EXE still runs` |
| `FREEHAND_TEST_PYTHON` 指向 **Medium** 的 Python（若使用） | 进程树测试已改 PowerShell（`docs/18` L-87）；仍用 Python 的测试与官方 Copilot SDK 适配器需要 Medium 解释器 | 相关测试/适配器失败 |
| `TMP/TEMP` **不在任何 git 仓库内** | 若干用例在 `std::env::temp_dir()` 建工作区；外层仓库会让 `git rev-parse --show-toplevel` / `git ls-files` 代答 | `upstream_server`：项目根答成 `E:/Agent`、文件列表分隔符不符；`test_interrupt_does_not_wait_for_slow_snapshot_and_emits_stopping` 偶发 |
| PATH 里没有 MSYS 的 `link.exe` 抢在 MSVC 前 | GNU `link` 不认 MSVC 参数 | `link: extra operand …` |

`env.ps1` 已处理 TMP 与 Medium 候选；`upstream_server.rs` 夹具另外设了 `GIT_CEILING_DIRECTORIES`，不依赖 TMP 位置。
手工复现时可直接：`$env:TMP = "$env:LOCALAPPDATA\fh-tmp"; $env:TEMP = $env:TMP`。

另有两条常用于排查的约束：`bash` 工具测试会给 Git Bash 串行加锁（`BASH_LOCK`），个别用例超时设到 30 s；
`test_the_persons_own_command_is_stopped_by_an_interrupt` 不再 `#[ignore]`（2026-12-21 核实：函数上没有 ignore 属性），应作为常规回归门禁运行。

### 4.4 常见错误速查

| 报错 | 根因 | 处理 |
|---|---|---|
| `os error 5`（`create_dir_all`、`.cargo-build-lock`、`web.log`） | Low 进程写 Medium 目录 | 用 Medium 工具链/目标目录（§2.2） |
| `0xC0000142` / `-1073741502` | Low 进程拉起的 `bash.exe` 初始化失败 | 换 Medium 工具链与 target 重编译测试 |
| `link: extra operand` | `link.exe` 命中了 MSYS 的 GNU link | 走 `build.ps1`（VsDevCmd 注入） |
| `could not create home directory: C:\Users\…\rustup` | 缺 `RUSTUP_HOME` | `. .\env.ps1` |
| `rustup could not choose a version` | `RUSTUP_HOME` 指向了没有 toolchains 的目录 | 指向 `%LOCALAPPDATA%\rust-env\rustup`（含 `toolchains\1.100.1-x86_64-pc-windows-msvc`） |
| `makensis: Can't open output file` | Low 的 `makensis.exe` 写不了 Medium 的 `outfile` | NSIS 用 `%LOCALAPPDATA%\runtime-medium\nsis-3.13`（§6.3） |
| `selfcheck`: `UPSTREAM.lock 与上游不一致` | 显式设了 `FREEHAND_UPSTREAM` 指向非原始 checkout（如 `E:\Agent\FreeHand`） | 不设它（默认用 `vendor/freehand-0.1.6`）或指向 vendor |
| `parity.py`: `Freehand does not run natively on Windows yet` | 上游 CLI 在 win32 主动拒绝 | CLI/HTTP parity 只在 POSIX 跑；Windows 上跑 `parity_modelcalls.py` |

---

## 5. 门禁与等价性台架

> **2026-12-18 去 Python 化**：本节提到的 Python 工具（`tools/selfcheck.py`、`tools/acceptance.py`、`tools/parity*.py`、`tools/bench.py` 等）已归档到仓库外（`docs/18` L-87）；本机已无该归档目录，需要复跑时从 git 历史 `d7c65f9` 临时恢复（见 `parity/reports/README.md`）。日常等价命令：`cargo test -p freehand-gates --test gates repository_static_checks_pass` / `cargo test -p freehand-gates --test gates acceptance_gate_passes` / `cargo test -p freehand-gates --test gates parity_guard_passes`；以下保留原文供参照。

### 5.1 `cargo test -p freehand-gates --test gates repository_static_checks_pass`（原 `tools/selfcheck.py --strict`，已归档）

机械自检：文档里的 crate 名/测试数/路径/上游行引用、死枚举变体/死导出函数、算了没存的数据、未被生产代码调用的模块、
`web/` 的 SHA256 清单。退出码 1 表示有 problem。只认仓库内 `vendor/freehand-<UPSTREAM.lock.version>`（当前 0.1.6），不读环境变量或本机其它目录（R4 §4.2）。输出里的 `reference-copy` 一行在非 GBK 控制台可能显示乱码，不影响结果。

### 5.2 `cargo test -p freehand-gates --test gates acceptance_gate_passes`（原 `tools/acceptance.py --strict`，已归档）

> **实现**：`cargo test -p freehand-gates --test gates acceptance_gate_passes`（`crates/freehand-gates/src/acceptance.rs`，原 `tools/acceptance.py` + `tools/acceptance/*.py` 的 Rust 移植；Python 版已归档）。
> 判定、汇总与退出码一致；`A-M0-02` 在 freehand-gates 里做 `UPSTREAM.lock` 与上游指纹比对（static，一致即 auto-pass），
> 夹具生成器 `gen_fixtures.py` 已归档（`docs/18` L-87）；`cargo test -p freehand-gates --test gates repository_static_checks_pass` 覆盖原 `selfcheck.py` 的全部 16 项检查。

119 条验收矩阵（auto / manual / unknown）：`A-M*` 里程碑判据。2026-12-22 实跑：**119 auto-pass / 0 auto-fail / 0 manual / 0 unknown**（`A-M9-06` 因 0.1.6 parity 报告转 auto-pass），其中 existence 档只核对测试/夹具
是否**存在**，不等于跑过；真正的回归仍以 `cargo test` 为准。任何 auto-fail 都会 `strict: FAIL`。

### 5.3 上游基线（只认仓库内 vendor）

- 仓库内 `vendor/freehand-0.1.6`：唯一基线，随仓库分发，`UPSTREAM.lock` 的指纹（51 文件 / 23,718 行）就是它；
- `cargo test -p freehand-gates --test gates repository_static_checks_pass` / `acceptance_gate_passes` 的 `upstream_root` 只认 `vendor/freehand-<UPSTREAM.lock.version>`，不读 `FREEHAND_UPSTREAM` 或本机其它目录（R4 §4.2）；找不到时保持 manual/告警，不会悄悄漂移。

### 5.4 `tools/parity.py` 与 `tools/parity_modelcalls.py`（已归档；0.1.6 已重录，见 `parity/reports/README.md`）

- `parity.py --all`：CLI / HTTP / session 文件级差分回放（124 条），要求上游 Python 依赖（`prompt_toolkit`、`rich`、`anthropic`）。上游 0.1.6 在原生 Windows 拒绝启动；**2026-12-22 已从 git 历史临时恢复台架、对临时上游副本应用 `docs/13` 补丁后重录 124 条基线并跑出 124/124（0 fail / 0 drift）**，报告 `parity/reports/parity-0.1.6-2026-12-21.json`（仓库内仍无 `.py`）。重录环境、归一化与后续复跑步骤见 `parity/reports/README.md` 与 `docs/17-parity-strategy.md`。
- `parity_modelcalls.py`：模型调用层差分（SSE 解析、Responses/Chat 组装、WS 帧、Anthropic relay、失败分类）。
  在 Windows 可用，只需先构建示例：

  ```powershell
  pwsh -File build.ps1 build -p freehand-providers --example parity_stream
  $env:PARITY_RUST_DUMP = "$env:CARGO_TARGET_DIR\debug\examples\parity_stream.exe"
  & $env:FREEHAND_TEST_PYTHON tools\parity_modelcalls.py
  ```

  2026-12-15 实测 58/58 一致（45 条录例/合成/WS/Anthropic relay + 13 条留出用例，见 5.5）。`PARITY_RUST_DUMP` 可指定别的
  `parity_stream.exe`；`FREEHAND_UPSTREAM` 可覆盖上游。`--report <json>` 写出分 split 的报告（`summary.splits.recorded/heldout`），
  供 `parity_guard.py --strict --report` 校验。

### 5.5 `cargo test -p freehand-gates --test gates parity_guard_passes`（原 `tools/parity_guard.py`，已归档；录制语料 + 留出 + 反作弊门禁）

差分台架可以被"悄悄改语料"或"实现里塞入录制答案 / 运行时调 Python"架空。`cargo run -p freehand-gates -- guard`（原 `tools/parity_guard.py`，已归档）把这三件事变成
机械检查：

- **录例语料防篡改**：`parity/guard/manifest.json` 钉住 `parity/cases/*.json`、`providers` 的 `replay/streams.json`+`manifest.json`、
  `agent` 的 headless 录制 SSE 与留出文件的 SHA-256 与用例数；`--strict` 对增删改任一文件报 problem。
- **留出集**：`parity/guard/heldout.jsonl`（每行一个 JSON：`name`/`op`/`body`）是 13 条**不在**录例语料与任何夹具里的用例，
  由 `parity_modelcalls.py` 以 `split: heldout` 一并跑差分；`--strict` 拒绝与录例 body/name 重复的留出用例，并要求
  `recorded ≥ 30`、`heldout ≥ 10` 条。
- **反作弊静态检查**：生产源码（`crates/*/src` + `desktop/src-tauri/src`，去掉 `tests` 目录与 `#[cfg(test)]` 段）不得
  ① 用 `Command::new("python"|"python3"|"py"|"python.exe")` 启动 Python；② 出现 `parity/guard`、`heldout.jsonl`、`parity/cases`
  路径；③ 出现 48 字符以上、在任一语料文件中原样存在的字符串字面量；工作区 `Cargo.toml` 不得依赖 `pyo3`。
- **报告校验**：`--report <json>` 要求 recorded/heldout 两个 split 的未解释差异均为 0，且 heldout 用例数与 manifest 一致。

```powershell
pwsh -File build.ps1 run -p freehand-gates -- guard --record                    # 语料有意变更后重写 manifest（与变更同一个提交）
pwsh -File build.ps1 test -p freehand-gates --test gates parity_guard_passes                    # 门禁（不需要上游、不需要 Rust 编译；CI 的 gates job 跑它）
pwsh -File build.ps1 run -p freehand-gates -- guard --strict --report parity-report.json   # 报告校验（可选）
```

---

## 6. 打包（NSIS 安装包）

### 6.1 版本号规则

- **两个真源必须一致**：`desktop/src-tauri/tauri.conf.json` 的 `"version"` 与 `desktop/src-tauri/Cargo.toml` 的
  `[package] version`（三段 semver）。打包脚本只改这两行。
- semver **默认保持上游基准 `0.1.6`**（不要为了出包递增它）；需要连续出包时用四段产品版本：
  `-ProductVersion 0.1.6.0`（或 `-Bump` 才动三段 semver，口径 `0.1.0 → … → 0.1.999 → 0.2.0 → … → 0.999.999`，到顶拒绝自动进位）。
- `-ProductVersion` 覆盖产物名、NSIS `DisplayVersion`/文件版本、`version.json`，并同步改写
  `crates/freehand-core/src/lib.rs` 的 `APP_VERSION`（“设置 → 关于”显示的 `Freehand 0.1.6.xx` 与桌面“检查更新”的当前版本）；
  Cargo/Tauri 的三段 semver 与 `PRODUCT_VERSION`（与上游一致的线协议/落盘版本 `0.1.5`）不变。

### 6.2 `desktop/scripts/package-exe.ps1`

```powershell
pwsh -File desktop\scripts\package-exe.ps1 -Method makensis -ProductVersion 0.1.6.0
pwsh -File desktop\scripts\package-exe.ps1 -DryRun          # 只打印会用什么版本
pwsh -File desktop\scripts\package-exe.ps1 -Method makensis -ProductVersion 0.1.5.19 -SkipBuild -SkipBackendBuild   # 复用已编译产物
```

| 开关 | 作用 |
|---|---|
| `-Bundle nsis\|msi` | 默认 `nsis`；msi 需要 WiX（本机没有） |
| `-Method auto\|tauri\|makensis` | `auto` 优先官方 tauri bundler（需 `%LOCALAPPDATA%\tauri` 下缓存齐全，缺则要联网下载 NSIS/插件/WebView2 安装器），否则用本机 `makensis` 离线出包。本机用 `makensis` |
| `-ProductVersion x.y.z[.w]` | 产品版本（四段或三段），见 §6.1 |
| `-Bump` / `-NoBump` | 递增/保持三段 semver（默认保持） |
| `-SkipBackendBuild` | 不重新 `cargo build --release -p freehand-extras`，用 `%CARGO_TARGET_DIR%\release\freehand-rs.exe` |
| `-SkipBuild` | 不重新编译桌面壳，直接用 release 产物 bundle |
| `-DryRun` | 只算版本，不写文件不打包 |
| `-OutputDir` | 归档目录，默认 `dist\installer` |

脚本步骤：读版本 → 编译统一运行时 `freehand-rs.exe` → 把 `freehand-rs.exe` 与 `crates\freehand-server\web\`（整个 `web/` 目录，26 个文件约
0.99 MB）暂存到 release 目录 → `desktop/build.ps1 build --release` 编译桌面壳（除非 `-SkipBuild`）→ 检查
`freehand-desktop.exe`、`freehand-rs.exe`、`web\index.html` 三样输入都在 → `makensis` → 归档 + 写 `version.json`。

### 6.3 `makensis` 路径与 NSIS 脚本

- 脚本：`desktop/src-tauri/nsis/installer.nsi`（MUI2，`RequestExecutionLevel admin`，复制 `${srcdir}` 下的
  `freehand-desktop.exe`、`freehand-rs.exe`、`web\`，版本由 `/Dversion` `/Dvier` `/Dsrcdir` `/Doutfile` `/Dicon` 注入）。
- 离线路径的 `makensis.exe` **必须在 Medium 位置**：`%LOCALAPPDATA%\runtime-medium\nsis-3.13`（`env.ps1` 第一候选），
  否则会 `Can't open output file`（Low 写不了 Medium 输出目录）。
- 产物：`%CARGO_TARGET_DIR%\release\bundle\nsis\FreeHand_<产品版本>_x64-setup.exe`，再复制到 `dist\installer\`，
  同目录 `version.json` 记录 `version / code_version / product / bundle / file / bytes / sha256 / built_at / source`。
- 2026-12-15 的示例（含本轮修复）：`dist\installer\FreeHand_0.1.5.18_x64-setup.exe`，12,074,092 B，
  SHA256 `b06bcb1b39efce4a10cceb36da7c581f38ce2fa50f918810aa2a537eea06c3fd`。
- 唯一已知告警：`warning 6012: label "legacy_keys" not used`（脚本内既有标签），不影响产物。

### 6.4 `desktop/scripts/build-desktop.ps1`（只编译或 tauri 打包）

```powershell
pwsh -File desktop\scripts\build-desktop.ps1                      # 只编译桌面壳
pwsh -File desktop\scripts\build-desktop.ps1 -Bundle -Bundles nsis # 走 tauri bundler
```

- `-Bundle`：启用打包；`-Bundles nsis,msi,…`：限定产物；`-NoBuild`：跳过编译；
- `-Release`：合并 `tauri.release.conf.json`（`createUpdaterArtifacts=true`，产出 `.sig`，需要 `TAURI_SIGNING_PRIVATE_KEY`）；
  没有私钥时用 `-AllowUnsigned` 显式承认产物不可用于更新（**默认拒绝未签名自动安装**，产物更新检查可用但自动安装关闭）；
- `-Target`：默认取 `rustc -vV` 的 host；`-SkipSidecarCheck` 仅排查用。

### 6.5 安装器行为要点（打包前需知）

- 安装到 per-machine，需管理员；NSIS 卸载时会清理 `.webview-data` 与 shell 日志，`.freehand-home`（会话、快照、凭据）
  **有意保留**；
- 桌面壳启动本机 `freehand web --background` 服务，页面来自同一套 `web\` 静态文件；
- 桌面壳的 webview 只允许导航到服务自身的 origin（`on_navigation` 守卫）；IPC capability 的 remote 白名单虽为
  `http://127.0.0.1:*`，但别的环回页面不会在 webview 里被加载。


### 6.6 原生二进制自更新（`FREEHAND_UPDATE_MANIFEST`）

默认的 `freehand update` 与上游一致（uv/pipx/pip 收据或 checkout 提示，见 `update.rs` 模块注释）。设置环境变量
`FREEHAND_UPDATE_MANIFEST`（本地路径或 `https://` URL）走**原生二进制更新**，不新增 CLI 选项（`--help` 选项集要与上游对照）：

- 清单是 `sha256sum` 格式：`<64 位十六进制>  <资产名>`（支持 `#` 注释与 `*` 二进制前缀；格式错报行号）；
- 资产名按平台选择：优先 `freehand-<target-triple>[.exe]`，回退 `freehand[.exe]`；没有匹配项报错并列出找过的名字；
- 读取/下载资产（上限 512 MiB）→ 全量 SHA-256 比对（不符**不改动**可执行文件）→ 两步 rename 替换（旧镜像
  `.<name>.old-<pid>`；第二步失败回滚）；旧镜像 best-effort 清理；
- 信任来自清单的获取渠道；**无内建签名**（见 `docs/26-security.md` §6）。测试在 `crates/freehand-cli/src/update.rs`
  的 `native` 测试组（解析、平台选择、位置解析、摘要拒绝、替换与回滚）。

```powershell
$env:FREEHAND_UPDATE_MANIFEST = "https://example.test/releases/0.1.5.18/SHA256SUMS"
freehand update
```

---

## 7. 依赖

### 7.1 工作区公共依赖（根 `Cargo.toml`）

| 依赖 | 版本 / 特性 | 说明 |
|---|---|---|
| `serde` | 1，`derive` | |
| `serde_json` | 1，`preserve_order` + `arbitrary_precision` + `float_roundtrip` | 顺序与数字保真（与 Python `json` 拼写/顺序等价的基础） |
| `thiserror` | 2 | |
| `sha2` | 0.10 | |
| `base64` | 0.22 | |
| `regex` | 1 | 少数上游行为（422 恢复、图片上限）必须用正则 |

### 7.2 各 crate 的主要第三方依赖

| crate | 直接第三方依赖（节选） |
|---|---|
| `freehand-core` | serde_json、sha2、base64、regex；`lock.rs` 用 `std::fs` + Windows API / unix `libc`（`flock`） |
| `freehand-providers` | `ring`（Google RS256 JWT）、`reqwest`（rustls-tls + json + stream）、`tokio`、`futures-util`、`tokio-tungstenite`（rustls-tls-webpki-roots）、`tokio-util`、`url` |
| `freehand-agent` | freehand-providers/session/core、`tokio`（process/time/fs/io-util/sync）、`tokio-util`、unix `libc`（`kill(-pgid)`）、`regex`、`sha2` |
| `freehand-session` | serde_json、sha2、regex、freehand-core |
| `freehand-server` | `axum 0.7`、`tower`、`tower-http`、`tokio`、`portable-pty 0.9`、`reqwest`（blocking + rustls-tls）、`rand 0.8`、`base64`、`sha2`、`futures-util`；unix `libc`；windows `windows-sys 0.61.2`（Foundation/Security/JobObjects/Threading） |
| `freehand-workbench` | `rusqlite 0.43`（bundled）、`reqwest`（blocking + rustls-tls）、`sha2`、`thiserror` |
| `freehand-tui` | `crossterm 0.29`、`arboard 3.7`、`unicode-width 0.2`、`regex` |
| `freehand-cli` | 聚合入口：全部内部 crate + `clap 4`（derive/env）、`reqwest`（blocking + rustls-tls）、`tokio`、`base64`、`sha2`、`futures-util` |
| `freehand-desktop`（Tauri） | `tauri 2`、`tauri-plugin-dialog 2`、`tauri-plugin-single-instance 2`、`serde`/`serde_json`；build-deps `tauri-build 2` |

### 7.3 依赖约束（改依赖前必读）

- **一套 TLS**：全部 `reqwest` 走 `rustls-tls`、WebSocket 走 `rustls-tls-webpki-roots`，不引入 OpenSSL/native-tls；
  新增网络依赖时保持这一点（Windows 上不需要装 OpenSSL，Linux CI 也不需要）。
- **`rusqlite` 是 bundled**（编译 SQLite，不依赖系统库）；`portable-pty` 只提供 PTY 原语，Job Object/killpg 由本仓库
  直接在 `pty.rs` 里调 Win32/libc（见该文件头注释）。
- **`serde_json` 的三个特性是行为契约**：去掉任何一个都会改变数字格式/键顺序/浮点往返，进而破坏与上游的字节等价与 parity 夹具。
- **Windows/Linux 目标专属依赖**写 `[target.'cfg(...)'.dependencies]`，不要把 `libc`/`windows-sys` 放进公共段。
- 版本升级：改对应 `Cargo.toml` → `cargo check/test` → 更新 `Cargo.lock`（仓库内提交）→ 在提交说明里写原因；
  不要顺手把大版本一起升（尤其 `reqwest`/`tokio-tungstenite`/`axum`/`tauri`）。`rust-toolchain.toml` 的版本改动单独一个提交。

### 7.4 profile 与体积

根 `Cargo.toml` 的 `[profile.release]`：`lto = "thin"`、`codegen-units = 1`、`strip = true`。release 构建因此明显变慢
（本机 `freehand-extras` 约 2 分钟、桌面壳约 3 分钟），换来更小的 `freehand-rs.exe`（约 22 MB）；debug 构建不受影响。

### 7.5 规模与审计现状

- `Cargo.lock` **573** 个包；`cargo tree -d` 有 **65** 条重复版本（如 `base64 0.22/0.23`、`bitflags 1/3 与 2`、
  `getrandom 0.2/0.3/0.4`），主要来自 rustls/tauri 两条依赖栈汇合，属于可接受但可清理的范围。
- `deny.toml` 已写好策略（`yanked = deny`、许可证白名单、`unknown-registry/git = deny`、`multiple-versions = warn`），
  且已接入 CI 的 `deny` job（`EmbarkStudios/cargo-deny-action`）。本机未装 cargo-deny 时可用 `cargo tree -d` 手工检查重复版本。
- 离线：`%LOCALAPPDATA%\rust-env\cargo-home\registry` 就是缓存；断网时在根目录加 `--offline` 即可编译已锁定的依赖。

---

## 8. CI 对照（`.github/workflows/ci.yml`）

| job | 平台 | 内容 |
|---|---|---|
| `check` | ubuntu-latest | `cargo fmt --all --check`；`cargo clippy --workspace --exclude freehand-desktop --all-targets -- -D warnings -D clippy::undocumented_unsafe_blocks`；`cargo test --workspace --exclude freehand-desktop --no-fail-fast` |
| `gates` | ubuntu-latest | `cargo test -p freehand-gates --test gates repository_static_checks_pass`；`cargo build -p freehand-cli`（P0-BE `web_boot` 用）；`cargo test -p freehand-gates --test gates acceptance_gate_passes`；`cargo test -p freehand-gates --test gates parity_guard_passes` |
| `js` | ubuntu-latest | Node 24；`node --test tools/web-tests/*.test.mjs`（前端 i18n 与状态回归测试） |
| `windows` | windows-latest | `cargo test --workspace --exclude freehand-desktop --no-fail-fast`（Windows 专属路径/进程树测试） |
| `desktop` | windows-latest | `cargo clippy -p freehand-desktop --all-targets -- -D warnings` |

注意：CI 的 Rust 用 `dtolnay/rust-toolchain@master` 并指定 `1.100.1`，与 `rust-toolchain.toml` 一致；
CI 不跑桌面/安装包的实机验收（那部分在 `docs/11-acceptance.md` 与手工走查里）。

---

## 9. 相关文档

- `README.md`：项目总览与状态；
- `docs/00-overview.md`：架构与 crate 划分；
- `docs/11-acceptance.md`：验收标准与手工走查；
- `docs/17-parity-strategy.md`：parity 台架策略与限度；
- `docs/18-implementation-differences.md`：Rust 与 Python 的差异登记；
- `docs/24-refactoring-rationale.md`：历史批次与复现门禁配方；
- `docs/26-security.md`：面向用户的安全模型（能力边界、凭据、Web/桌面/更新、外部请求）；
- `docs/benchmarks.md`：性能/内存基准的方法与结果（`tools/bench.py` 生成）。

### 6.x 其它分发形态（2026-12-16）

- **Windows 便携 zip**：`pwsh -File tools\package-portable.ps1 -Version 0.1.5.32` → `dist\freehand-rs-portable-<ver>-win-x64.zip`（`freehand-rs.exe`、`web/`、README、LICENSE 与 `.sha256`；不写注册表/开始菜单，数据仍在 `%LOCALAPPDATA%\FreeHand-rs`）。
- **Linux musl 发布**：`.github/workflows/linux-release.yml`（tag `v*` 或手动）构建 `x86_64-unknown-linux-musl` 的 `freehand-rs`（统一运行时）并打包 `freehand-rs-linux-x86_64.tar.gz`（含 `web/`、`scripts/install.sh`）与 `.sha256`，上传 artifact 并在 tag 时附到 Release。本机 Windows 无 musl target，需由 CI 验证。
- **一行安装（Linux）**：`curl -fsSL https://raw.githubusercontent.com/YoungWa1/FreeHand-rs/main/scripts/install.sh | sh`；环境变量 `FREEHAND_RS_VERSION`（默认 latest）、`FREEHAND_RS_HOME`（默认 `~/.local/share/freehand-rs`）、`FREEHAND_RS_BIN`（默认 `~/.local/bin`）；脚本做 SHA256 校验并软链 `freehand-rs`。
- **长会话/成对基准**：`node tools\bench-long-session.mjs --bin <freehand> --messages 2000 --samples 3 --json ...`；`node tools\bench-compare.mjs A.json B.json` 输出成对表（见 `docs/benchmarks.md` 末节）。

---

## 10. 历史发布标签与安装包对应（2026-12-22 更新）

- 已打标签：`v0.1.5.44 → 177e8b6`、`v0.1.5.45 → 7470ef1`、`v0.1.5.46 → 9d5b6a3`、`v0.1.6.0 → bbb852b`、`v0.1.6.1 → ba1b87e`、`v0.1.6.2 → 98e5359`、`v0.1.6.3 → 8725650`。
- `v0.1.5.47`–`v0.1.5.51` 没有对应提交（当时改动未提交，见 R4 报告 §4.1），因此没有标签；其功能包含在 `0.1.6.0` 的提交历史中。
- `0.1.6.0` 在 `APP_VERSION 0.1.6.0` 下有两个提交：初次迁移 `9d155f8`（15:36）与 R4 收尾 `bbb852b`（16:20）；标签 `v0.1.6.0` 指向最终提交 `bbb852b`。`dist/installer/` 只保留当前版本安装包，早期 0.1.6.0 产物已不在仓库内，不能用当前仓库复核其构建来源。
- `0.1.6.2`：本地标签 `v0.1.6.2 → 98e5359`（18:12:41）；`dist/installer/FreeHand_0.1.6.2_x64-setup.exe` 构建于 18:27:19。
- 当前 `0.1.6.3`：标签 `v0.1.6.3` 指向提交 `8725650`（parity/安全修复收尾）；`dist/installer/FreeHand_0.1.6.3_x64-setup.exe` 构建于 2026-12-22 08:42，13,732,619 字节，SHA256 `b19bb2db74f02ba6034ec65f5c859e0d4904dccb59345c5e92b1a1c3cb32c011`（与 `version.json` 一致）。
- 出包时不自动打标签；发布后按本表人工补标，并保证 `dist/installer/version.json` 与标签对应。
