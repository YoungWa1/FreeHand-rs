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
pwsh -File build.ps1 check --workspace --all-targets
pwsh -File build.ps1 clippy --workspace --all-targets -- -D warnings -D clippy::undocumented_unsafe_blocks
pwsh -File build.ps1 fmt --all --check
pwsh -File build.ps1 test -p freehand-core -- --nocapture

# 3) 全量 Rust 测试
pwsh -File build.ps1 test --workspace --no-fail-fast

# 3b) 前端与桌面（Electron + TypeScript）
node --test tools/web-tests/*.test.mjs                      # 前端（25 项）
npm test --prefix desktop                                   # 桌面：tsc 严格类型检查 + Node 测试（49 项）
pwsh -File desktop\scripts\build-desktop.ps1                 # 编译 Rust release 运行时 + Electron 解包应用

# 4) 文档 / 验收 / 语料门禁（`crates/freehand-gates`，纯 Rust，不需要 Python；默认用仓库内 vendor/freehand-0.2.2 作上游基线）
cargo test -p freehand-gates --test gates repository_static_checks_pass                          # 结构/上游/前端清单等静态门禁（原 tools\selfcheck.py，已归档，docs/18 L-87）
cargo test -p freehand-gates --test gates acceptance_gate_passes            # docs/11-acceptance.md 119 条判据（原 tools\acceptance.py，已归档）
cargo test -p freehand-gates --test gates parity_guard_passes                 # 差分语料防篡改 + 留出隔离 + 反作弊静态检查（原 tools\parity_guard.py，已归档）
#    上游差分台架（parity.py / parity_modelcalls.py / bench.py）与夹具生成器已归档到仓库外（docs/18 L-87）
#    需要时从 git 历史 d7c65f9 临时恢复运行；0.2.2 重录见 parity/reports/README.md
#    现行性能门禁入口：node --test tools/perf/perf-suite.test.mjs 与 node tools/perf/perf-suite.mjs（bench.py 仅历史）

# 5) 出 NSIS 安装包（版本号默认跟随上游 0.2.2；四段产品版本用 -ProductVersion）
pwsh -File desktop\scripts\package-exe.ps1 -ProductVersion 0.2.2
```

2026-12-23 基线：`check` 0 warning；`fmt --check` / `clippy -D warnings` 通过；Rust 全量 **1,969 passed / 0 failed / 0 ignored（133 个测试结果集）**；前端测试 **25/25**；桌面 Electron+TS 测试 **34/34**；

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
| 上游基线 | `vendor/freehand-0.2.2`（仓库内，62 文件 / 29,785 行；2026-12-30 由 0.2.1 升级） | `UPSTREAM.lock` 钉住；`freehand-gates` 只认仓库内 `vendor/freehand-<UPSTREAM.lock.version>`，不读本机其它目录（R4 §4.2） |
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

桌面壳是 Electron + TypeScript：`desktop\scripts\build-desktop.ps1` 编译 Rust release 运行时并调 `npm run build`（tsc）+ `electron-builder --win dir --x64`（见 §6.4）；`package-exe.ps1` 内部复用同一脚本的编译产物。

### 3.2 常用命令

```powershell
. .\env.ps1
pwsh -File build.ps1 check  --workspace --all-targets                                 # 快速类型检查
pwsh -File build.ps1 build  --workspace                                               # debug 构建
pwsh -File build.ps1 build  --release -p freehand-cli                                # 发布版 CLI（release 配置见 §7.4）
pwsh -File build.ps1 clippy --workspace --all-targets -- -D warnings -D clippy::undocumented_unsafe_blocks
npm --prefix desktop run typecheck                                                    # 桌面壳（Electron + TS）严格类型检查（CI 同）
pwsh -File build.ps1 fmt    --all --check                                            # 或 fmt --all 直接改
```

`clippy.toml` 放宽了 `type-complexity-threshold = 500`、`too-many-arguments-threshold = 8`（为与上游 Python 参数表一对一）；
`rustfmt.toml` 是 `max_width = 120`；`clippy::undocumented_unsafe_blocks` 在 CI 中是 deny 级——每个 `unsafe` 块要有 `SAFETY:` 说明。

---

## 4. 测试

### 4.1 命令与基线

```powershell
. .\env.ps1
pwsh -File build.ps1 test --workspace --no-fail-fast
node --test tools/web-tests/*.test.mjs                                                # 前端测试（25 项）
npm --prefix desktop test                                                             # 桌面 Electron+TS 测试（49 项）
pwsh -File build.ps1 test -p freehand-agent --test bash_tool -- --nocapture      # 单个二进制
pwsh -File build.ps1 test -p freehand-core -- --list                             # 只列不跑
```

2026-12-23 实测（Windows，Medium 工具链）：`cargo test --workspace --no-fail-fast` **1,969 passed / 0 failed / 0 ignored（133 个测试结果集）**；桌面壳为 Electron + TypeScript：`npm test --prefix desktop` **34/34 通过**；前端 `node --test tools/web-tests/*.test.mjs` **25/25 通过**。
2026-12-24 迭代实跑（Windows，Medium 工具链，清除桌面壳设置的 `FREEHAND_ENCRYPT_AUTH`）：`cargo test --workspace --no-fail-fast` **2,047 passed / 0 failed / 0 ignored（142 个测试结果集）**；gates 4/4；桌面壳 `npm test --prefix desktop` **45/45**；前端 **25/25**；静态 `#[test]` 计数 2,030。
2026-12-27 上游 0.2.0 同步（`docs/18` L-124、台账 `docs/07` 333）后全量 `cargo test --workspace --no-fail-fast`（`-j 4`）实跑 **2,277 passed / 0 failed / 0 ignored（150 个测试结果集）**；静态 `#[test]` 2,149（不含 `freehand-gates` 的 11 个开发者工具测试；下列分 crate 含 gates 合计 2,160；2026-12-29 清理 104 项）；`freehand-agent` 279、`freehand-cli` 312、`freehand-core` 177、`freehand-extras` 46、`freehand-gates` 11、`freehand-providers` 324、`freehand-routing` 17、`freehand-server` 390、`freehand-session` 93、`freehand-tui` 257、`freehand-workbench` 254。
静态 `#[test]` 计数沿革：**2,019**（2026-12-23 移除 `desktop/src-tauri` 与 `freehand-desktop-core` 后由 1,970 减去 33 个桌面测试属性，再加 `lifecycle_probe` 4 项与 `extras` 1 项；2026-12-24 迭代新增 11 个（审批门绕过样本 2、TUI `!command` 审批门 1、workbench 终端审批门 1、SSE 混合换行分帧 1、bash 默认剔除密钥环境变量 2、TUI slam 3、`live` `transcript_edit` 1）→ 2,030；2026-12-25 F1–F5 回归 +17 → 2,047；2026-12-27 审查修复 +28 + `restrict_once` 回归 1 → 2,076；2026-12-27 上游 0.2.0 同步 +177 → **2,253**；2026-12-29 清理 104 项 → **2,149**（口径同 README：不含 `freehand-gates` 的 11 个开发者工具测试；含 gates 全树 2,160）。分 crate 明细以 `cargo run -p freehand-gates -- check` 报告为准）。
2026-12-30 上游 0.2.2 同步（`docs/18` L-133、台账 `docs/07` 352）后静态 `#[test]` 计数以 README 当前状态为准（不含 `freehand-gates` 的 18 个开发者工具测试、含 gates 全树 2,405；分 crate：agent 316、cli 332、control 45、core 189、extras 52、providers 345、routing 20、server 394、session 130、tui 278、workbench 286、gates 18；2026-12-30 已发布 v0.2.2：更新清单 ed25519 签名、安装包无 Authenticode）。2026-12-30 此前已用 0.2.1 源码重建并发布 v0.2.1（无签名清单）。2026-12-30 全量修复后：验收机械化（90 auto-pass static 19/runtime 71 + 29 manual + 0 existence + `--strict-all`）、macOS 全量测试/Windows 平台验收/Linux musl 冒烟/性能工作流、发布脚本可选 Authenticode 签名与 commit 后源码包、`release-tests` mock 13/13；0.2.2 同步并重录 parity 后全量 `cargo test --workspace --no-fail-fast` **2,426 passed / 0 failed / 0 ignored（150 个结果集）**、桌面 49/49、前端 25/25、fmt/clippy 与三门禁通过；静态 `#[test]` 中 gates 自身 18 个（lib 14 + tests/gates.rs 4），含 gates 2,405。

2026-12-31 R7 第七轮修复后（以工作区实测为准）：全量 `cargo test --workspace --no-fail-fast` **2,445 passed / 0 failed / 0 ignored（151 结果集）**；静态 `#[test]` 2,402（不含 gates）/2,425（含 gates 23）；发布自测 `release-flow.test.mjs` 15/15、性能自测 `perf-suite.test.mjs` 9/9、桌面测试 `npm test --prefix desktop` 59/59、前端 25/25；性能基线 `benchmarks/perf-baseline-0.2.2-win-release.json` 为本机 0.2.2 Windows release 实测（win32 x64 / i7-11700F / 64GB RAM / Node 24；`web_background_to_ping` p50 138.22ms、`long_session_read_warm` p50 9.65ms、daemon peak RSS ≈11.7MiB；冷启动单样本已标注）。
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
`web/` 的 SHA256 清单、**IT-13 生产文件行数（`file-length`：未登记文件 >1,000 行、登记文件超过其基线、登记文件回落到 ≤1,000 行未移出、清单指向已删除文件都会报 problem；豁免清单 `crates/freehand-gates/file-length-allowlist.json`，初始 30 个既有文件为基线，只减不增）**。退出码 1 表示有 problem。只认仓库内 `vendor/freehand-<UPSTREAM.lock.version>`（当前 0.2.2），不读环境变量或本机其它目录（R4 §4.2）。输出里的 `reference-copy` 一行在非 GBK 控制台可能显示乱码，不影响结果。

### 5.2 `cargo test -p freehand-gates --test gates acceptance_gate_passes`（原 `tools/acceptance.py --strict`，已归档）

> **实现**：`cargo test -p freehand-gates --test gates acceptance_gate_passes`（`crates/freehand-gates/src/acceptance.rs`，原 `tools/acceptance.py` + `tools/acceptance/*.py` 的 Rust 移植；Python 版已归档）。
> 判定、汇总与退出码一致；`A-M0-02` 在 freehand-gates 里做 `UPSTREAM.lock` 与上游指纹比对（static，一致即 auto-pass），
> 夹具生成器 `gen_fixtures.py` 已归档（`docs/18` L-87）；`cargo test -p freehand-gates --test gates repository_static_checks_pass` 覆盖原 `selfcheck.py` 的全部 16 项检查。

119 条验收矩阵（auto / manual / unknown）：`A-M*` 里程碑判据。2026-12-30 上游 0.2.2 同步及 parity 重录后实跑：**90 auto-pass（static 19 / runtime 71）/ 0 existence / 29 manual / 0 auto-fail / 0 unknown**（`A-M9-06` 由 `parity-0.2.2-2026-12-30.json` 实判）；`--strict-all` 对 29 条交互式桌面/安装器 manual 返回失败。门禁运行时调用真实 `cargo test`/`node --test` 子进程并校验 7 组 122 个 golden 哈希；`existence` 不再作为通过档。任何 auto-fail 都会 `strict: FAIL`。

**可选依赖跳过（allow-list，2026-12-24；2026-12-27 增补）**：`skip_without_dependency` 只允许以下环境缺失项：桌面壳未打包产物（`four_entry_smoke` 的窗口/桌面项）、**自动化/CI 会话里 Electron 启动即中止 `0x80000003`（无可用 window station，`four_entry_smoke::electron_cannot_open_a_window` 只认这一个退出码，其它退出码仍是失败；`FREEHAND_REQUIRE_DEPS=1` 时照常失败）**、剪贴板/取图、Copilot 真机运行时（`FREEHAND_COPILOT_PYTHON`/官方 CLI 缺失）、上游 checkout 相关项（`A-M9-06` 的 parity 报告由已录报告承担）。2026-12-27 起全量 workspace 测试在本机为 **0 failed**（该桌面冒烟打印 `SKIP ...` 后通过）。CI 的 `test` 步骤输出 `SKIP count` 并写入 step summary；新增跳过项必须在台账说明。
是否**存在**，不等于跑过；真正的回归仍以 `cargo test` 为准。任何 auto-fail 都会 `strict: FAIL`。

### 5.3 上游基线（只认仓库内 vendor）

- 仓库内 `vendor/freehand-0.2.2`：唯一基线，随仓库分发，`UPSTREAM.lock` 的指纹（62 文件 / 29,785 行 / tree `1f4a9ef5…`）就是它；`vendor/freehand-0.2.1`、`vendor/freehand-0.2.0` 与 `vendor/freehand-0.1.6` 为历史基线（旧文档锚点仍可用它们复核）；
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
- **反作弊静态检查**：生产源码（`crates/*/src`，去掉 `tests` 目录与 `#[cfg(test)]` 段；桌面壳为 Electron+TypeScript，不在该 Rust 扫描内）不得
  ① 用 `Command::new("python"|"python3"|"py"|"python.exe")` 启动 Python；② 出现 `parity/guard`、`heldout.jsonl`、`parity/cases`
  路径；③ 出现 48 字符以上、在任一语料文件中原样存在的字符串字面量；工作区 `Cargo.toml` 不得依赖 `pyo3`。
- **报告校验**：`--report <json>` 要求 recorded/heldout 两个 split 的未解释差异均为 0，且 heldout 用例数与 manifest 一致。

```powershell
pwsh -File build.ps1 run -p freehand-gates -- guard --record                    # 语料有意变更后重写 manifest（与变更同一个提交）
pwsh -File build.ps1 test -p freehand-gates --test gates parity_guard_passes                    # 门禁（不需要上游、不需要 Rust 编译；CI 的 gates job 跑它）
pwsh -File build.ps1 run -p freehand-gates -- guard --strict --report parity-report.json   # 报告校验（可选）
```

---

## 6. 打包（Electron + TypeScript 壳 + NSIS 安装包）

> 2026-12-23 起桌面壳为 **Electron + TypeScript**：源码在 `desktop\src\*.ts`，`tsc` 编译到 `desktop\dist\*.js`，
> `electron-builder` 产出解包应用，最后由 `desktop\installer.nsi`（本机 `makensis`）打包。Tauri 壳
> （`desktop\src-tauri`）与 `crates\freehand-desktop-core` 已删除；旧 Tauri 打包说明只在 git 历史与
> `docs/archive/` 中保留。

### 6.1 版本号规则

- `desktop\package.json` 的 `version`：三段 semver，Electron / electron-builder 使用；保持上游 track（当前 `0.2.2`）。
- `desktop\package.json` 的 `freehandProductVersion`：产品版本（当前 `0.2.2`，与上游一致的三段；也可用四段“上游 track + 构建号”）；`-ProductVersion` 写入它并同步
  `crates\freehand-core\src\lib.rs` 的 `APP_VERSION`（“关于”面板、`--version` 与更新比较的当前版本；单测允许多一段构建号）。
- `-Bump` 才会递增三段 semver（口径 `0.1.0 → … → 0.1.999 → 0.2.0 → … → 0.999.999`，到顶拒绝自动进位）；默认不改 semver。
- 更新验签公钥：`desktop\src\updates.ts` 的 `RELEASE_UPDATE_PUBKEY_HEX`（64 位 hex）；打包门禁要求它是有效的 32 字节公钥且
  不得等于开发占位公钥；换公钥用 `-UpdatePubkey <hex>` 写入。**用户要求无签名发布时不设置签名私钥、不上传
  `update-manifest.json(.sig)`**，桌面更新回退 Release 资产 SHA-256（见 §6.5 与 `docs/26` §5）。

### 6.2 `desktop/scripts/package-exe.ps1`

> 发布闸门（R7-06）：`tools/release.ps1` 正式模式拒绝 `-SkipTests`/`-SkipBuild`；如确需跳过，必须显式 `-AllowSkipGate -Reason "原因"`，原因与跳过项会写入日志、`GITHUB_STEP_SUMMARY`（CI）、Release body 与 `dist/release-gate.json`。`-DryRun` 仍可无副作用预览。Authenticode 当前仍为无证书默认不签名（风险接受；采购证书后用 `-SignPfx`/`-SignCertThumbprint -RequireSigning`，私钥不入库由 `Assert-NoPrivateKeyInRepo` 检查）。

```powershell
pwsh -File desktop\scripts\package-exe.ps1 -ProductVersion 0.2.2
pwsh -File desktop\scripts\package-exe.ps1 -DryRun                       # 只打印会用什么版本
pwsh -File desktop\scripts\package-exe.ps1 -ProductVersion 0.2.2 -SkipBuild -SkipBackendBuild   # 复用已编译产物
```

| 开关 | 作用 |
|---|---|
| `-Bundle nsis` | 目前只支持 NSIS（`msi` 由 electron-builder 另行配置） |
| `-ProductVersion x.y.z[.w]` | 产品版本（三段或四段），写入 `freehandProductVersion` 与 `APP_VERSION` |
| `-Bump` | 递增三段 semver（默认保持） |
| `-UpdatePubkey <hex>` | 写入 `RELEASE_UPDATE_PUBKEY_HEX`（发布用 ed25519 公钥） |
| `-SignPfx <file>` / `-SignPfxPassword <pwd>`（或 `FREEHAND_SIGN_PFX_PASSWORD`） | 用 PFX 做 Authenticode 签名（`signtool /fd sha256 /tr <TimestampUrl> /td sha256 /f <pfx>`）；密码不写入文件 |
| `-SignCertThumbprint <hex>` | 用当前用户证书存储中的证书指纹签名（`signtool /sha1`）；与 `-SignPfx` 二选一 |
| `-TimestampUrl <url>` | RFC3161 时间戳（默认 `http://timestamp.digicert.com`） |
| `-RequireSigning` | 无证书/找不到 signtool 时失败（不再输出无签名包） |
| `-SkipBackendBuild` | 不重新 `cargo build --release -p freehand-extras`，用 `%CARGO_TARGET_DIR%\release` |
| `-SkipBuild` | 不重新编译 Electron 解包应用（复用 `desktop\dist-app\win-unpacked`） |
| `-SkipGates` | 跳过发布门禁（fmt / clippy / workspace 测试 / 前端测试 / 桌面测试）；`tools/release.ps1` 已先跑门禁，打包时传它 |
| `-SkipNpmInstall` | `desktop\node_modules` 已存在时不自动 `npm ci` |
| `-DryRun` | 只算版本，不写文件不打包（同时输出签名/无签名状态） |
| `-OutputDir` | 归档目录，默认 `dist\installer` |

脚本步骤：读版本 → 编译统一运行时 `freehand-rs.exe`（cargo workspace，含 `freehand-copilot-bridge.exe`）→
`npm run build`（`tsc`）→ `electron-builder --win dir --x64` 产出 `desktop\dist-app\win-unpacked\` →
把 `freehand-rs.exe`、`freehand-copilot-bridge.exe`、`crates\freehand-server\web\` 复制进 `win-unpacked` 并同步一份到
`%CARGO_TARGET_DIR%\electron-app\win-unpacked`（Medium 目录，Low 树里 Electron 不能直接启动）→
暂存 `desktop\dist-app\stage\electron\` →（可选 Authenticode：先签 stage 内 `freehand-rs.exe`/`freehand-copilot-bridge.exe`/`freehand-desktop.exe`）→ `makensis` 编译 `desktop\installer.nsi` →（可选签最终安装包）→ 签后计算 SHA256/bytes 写 `version.json`。`tools/release.ps1` 透传 `-SignPfx/-SignPfxPassword/-SignCertThumbprint/-TimestampUrl/-RequireSigning`；未提供证书时保持无签名并打印警告，`-RequireSigning` 则失败。

### 6.3 `makensis` 路径与 NSIS 脚本

- 脚本：`desktop\installer.nsi`（MUI2，`RequestExecutionLevel admin`，安装 `${srcdir}\electron\*.*` 到 `$INSTDIR`；
  含 `freehand-desktop.exe`、`freehand-rs.exe`、`freehand-copilot-bridge.exe`、`web\`、Electron 的 `resources\`/locales/DLL）。
- 离线路径的 `makensis.exe` 必须在 Medium 位置：`%LOCALAPPDATA%\runtime-medium\nsis-3.13`（`env.ps1` 第一候选），
  否则会 `Can't open output file`。
- 产物：`dist\installer\FreeHand_<产品版本>_x64-setup.exe` + `dist\installer\version.json`
  （`version / code_version / product / bundle / file / bytes / sha256 / built_at / source`）。
- 安装器升级：静默安装与“直接覆盖安装”都会先 `KillProcessesUnder $INSTDIR`（结束该安装目录下的 Electron/运行时进程），
  再覆盖文件；旧品牌（`FreeHand`）与旧的每用户安装（`%LOCALAPPDATA%\FreeHand`）先清理/卸载。
- 二进制目前默认**没有代码签名证书**（electron-builder 输出 `no code signing certificate configured, signing is skipped`）：
  未提供 `-SignPfx`/`-SignCertThumbprint` 时安装包与 `.exe` **未做 Authenticode 签名**，首次运行 Windows 会弹 SmartScreen。
  提供证书参数后 `package-exe.ps1` 用 `signtool` 签 stage 内三个 exe 与最终 NSIS 包（签后才算 `version.json` 的 SHA/bytes）；`-RequireSigning` 保证不会静默产出未签名包。
  **安装前请核对 SHA256**：`Get-FileHash -Algorithm SHA256 dist\installer\FreeHand_<产品版本>_x64-setup.exe`（或 `certutil -hashfile <文件> SHA256`）
  的结果必须等于 Release 页与 `dist\installer\version.json` 的 `sha256` 字段；不一致就不要安装。

### 6.4 `desktop/scripts/build-desktop.ps1`

```powershell
pwsh -File desktop\scripts\build-desktop.ps1                 # 编译 Rust release 运行时 + Electron 解包应用（含运行时/web 副本）
pwsh -File desktop\scripts\build-desktop.ps1 -TestOnly       # 只跑 desktop 的 npm test（tsc + node --test）
pwsh -File desktop\scripts\build-desktop.ps1 -SkipBackendBuild
```

- 参数：`-SkipBackendBuild`（跳过 `cargo build --release -p freehand-extras`）、`-SkipNpmInstall`（跳过缺依赖时的 `npm ci`）、
  `-TestOnly`（只做 `npm test`）。
- 产物：`desktop\dist-app\win-unpacked\`（`freehand-desktop.exe` + `resources\app.asar` + 运行时 + `web\`），以及
  `%CARGO_TARGET_DIR%\electron-app\win-unpacked\` 的 Medium 副本（冒烟/本机运行用）。
- electron-builder 优先使用本机缓存的官方 Electron zip（`%LOCALAPPDATA%\electron\Cache\*\electron-v<版本>-win32-x64.zip`，经 `-c.electronDist` 传入）；缓存存在时构建不需要访问 github.com。
- 直接运行解包壳：`desktop\dist-app\win-unpacked\freehand-desktop.exe`（或 Medium 副本）；壳会从自身/祖先目录、
  `CARGO_TARGET_DIR`、`%LOCALAPPDATA%\fh-target`、`E:\fh-target` 找到 `freehand-rs.exe`，也可用 `FREEHAND_BIN` 指定。

### 6.5 安装器与桌面壳行为要点

- 安装到 per-machine（`$PROGRAMFILES64\FreeHand-rs`），需管理员；卸载清理 Electron 应用负载、`.webview-data`/`.electron`
  缓存与 shell 日志，`.freehand-home`（会话、凭据、草稿恢复）**有意保留**。
- 桌面壳（`desktop\src\main.ts`）启动 `freehand-rs web --background`，页面来自服务端 `web\` 静态快照；关窗不会停止后端服务
  （运行中的 turn 继续），再次打开恢复状态。单实例由 `app.requestSingleInstanceLock()` + `second-instance` 聚焦已有窗口保证。
- 壳只允许主窗口停留在服务 origin（`will-navigate` 守卫），外部链接交给系统浏览器；`contextIsolation: true`、`sandbox: true`、
  `nodeIntegration: false`，页面只看到 preload 暴露的 `window.freehandDesktop`。
- 自动更新：启动约 15 秒后静默检查（`FREEHAND_AUTO_UPDATE_DELAY_SECS` 可调，设置项 `freehand.autoCheckUpdates` 默认开启，
  关闭后不发请求）；feed 为更新版本且带签名清单**或** Release 资产 `sha256`（64 位 hex）时提示并后台下载，两者皆无/离线/旧版本安静。
  手动检查仍返回 `{available, version, latest, url, notes, sha256, signed, message}`；下载先验清单（有则用清单 SHA-256），
  否则用 Release Feed 的 `sha256`；都没有时拒绝安装。远端只接受本项目 Release 资产 URL，本地安装器需
  `FREEHAND_ALLOW_UNSIGNED_UPDATE=1` 且位于临时目录或 home 的 `updates\`。下载完成记为 `pendingUpdate`，重启提示后安装。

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
| `desktop`（Electron + TypeScript） | `electron 45.3.4`、`electron-builder ^26`、`typescript 5.9.3`、`@types/node`；`overrides` 钉安全修复版 `minimatch@>=7 <11.0.1` → `^11.0.10`、`tar@<=8.0.1` → `^8.0.5`（lock 中现为 `minimatch` 11.0.31、`tar` 8.2.3，上游 0.2.2 #1296/#1325）；无 Electron 运行时业务依赖；NSIS 安装器由 `desktop\installer.nsi` + 本机 `makensis` 产出 |

### 7.3 依赖约束（改依赖前必读）

- **一套 TLS**：全部 `reqwest` 走 `rustls-tls`、WebSocket 走 `rustls-tls-webpki-roots`，不引入 OpenSSL/native-tls；
  新增网络依赖时保持这一点（Windows 上不需要装 OpenSSL，Linux CI 也不需要）。
- **`rusqlite` 是 bundled**（编译 SQLite，不依赖系统库）；`portable-pty` 只提供 PTY 原语，Job Object/killpg 由本仓库
  直接在 `pty.rs` 里调 Win32/libc（见该文件头注释）。
- **`serde_json` 的三个特性是行为契约**：去掉任何一个都会改变数字格式/键顺序/浮点往返，进而破坏与上游的字节等价与 parity 夹具。
- **Windows/Linux 目标专属依赖**写 `[target.'cfg(...)'.dependencies]`，不要把 `libc`/`windows-sys` 放进公共段。
- 版本升级：改对应 `Cargo.toml` → `cargo check/test` → 更新 `Cargo.lock`（仓库内提交）→ 在提交说明里写原因；
  不要顺手把大版本一起升（尤其 `reqwest`/`tokio-tungstenite`/`axum`）。`rust-toolchain.toml` 的版本改动单独一个提交。桌面 Electron 依赖（`electron` 45.3.4、`electron-builder` 26、`typescript` 5.9.3）锁在 `desktop/package-lock.json`。

### 7.4 profile 与体积

根 `Cargo.toml` 的 `[profile.release]`：`lto = "thin"`、`codegen-units = 1`、`strip = true`。release 构建因此明显变慢
（本机 `freehand-extras` 约 2 分钟、桌面壳约 3 分钟），换来更小的 `freehand-rs.exe`（约 22 MB）；debug 构建不受影响。

### 7.5 规模与审计现状

- `Cargo.lock` **288** 个包（Tauri 壳与 `freehand-desktop-core` 删除后显著收敛）；重复版本用 `cargo tree -d` 随时查看。
  桌面 Electron 依赖在 `desktop/package-lock.json` 中单独锁定（electron 45.3.4、electron-builder 26、typescript 5.9.3、@types/node）。
- `deny.toml` 已写好策略（`yanked = deny`、许可证白名单、`unknown-registry/git = deny`、`multiple-versions = warn`），
  且已接入 CI 的 `deny` job（`EmbarkStudios/cargo-deny-action`）。本机未装 cargo-deny 时可用 `cargo tree -d` 手工检查重复版本。
- 离线：`%LOCALAPPDATA%\rust-env\cargo-home\registry` 就是缓存；断网时在根目录加 `--offline` 即可编译已锁定的依赖。

---

## 8. CI 对照（`.github/workflows/ci.yml`）

| job | 平台 | 内容 |
|---|---|---|
| `check` | ubuntu-latest | `cargo fmt --all --check`；`cargo clippy --workspace --all-targets -- -D warnings -D clippy::undocumented_unsafe_blocks`；`cargo test --workspace --no-fail-fast` |
| `gates` | ubuntu-latest | 安装 Node 24 + `npm ci --prefix tools/web-tests`（jsdom）；`cargo test -p freehand-gates --test gates repository_static_checks_pass` / `parity_guard_passes` / `acceptance_gate_passes`；`cargo build -p freehand-cli`；验收输出写入 step summary |
| `js` | ubuntu-latest | Node 24；`node --test tools/web-tests/*.test.mjs`；`node --test tools/perf/perf-suite.test.mjs` |
| `windows` / `windows-platform` | windows-latest | 全量 `cargo test --workspace --no-fail-fast`；平台验收安装 Node 24 + jsdom/desktop 依赖并构建 `desktop/dist`，`FREEHAND_REQUIRE_DEPS=1`，验收计数写入 step summary，含运行时/进程树/安装器 DryRun |
| `desktop` | windows-latest | Node 24：`npm ci`；`npm test`（tsc 严格检查 + Node 测试，当前 59 项）；`npx electron-builder --win dir --x64`；完整 Electron+NSIS 打包为 `workflow_dispatch` 手动 job |
| `macos` | macos-latest | 从仅 `cargo check` 升级为 `cargo test --workspace --no-fail-fast`（输出 SKIP 计数） |
| `perf`（`.github/workflows/perf.yml`） | ubuntu-latest + windows-latest 矩阵（定时/手动） | `tools/perf/perf-suite.mjs`（CLI 冷/暖、web 启动、2,000 条长会话读写/导出、RSS；p50/p95）；基线下载/校验 fail-closed（仅 `bootstrap=true` 显式重建并标记），阈值默认 15% + 逐用例绝对余量，环境校验更严格；上传 90 天 artifact |
| `linux-release.yml` | ubuntu | musl 发布前增加解包 `--version`、包内容、真实 `web --background`、Bearer `/api/ping` 与关闭冒烟 |

注意：CI 的 Rust 用 `dtolnay/rust-toolchain@master` 并指定 `1.100.1`，与 `rust-toolchain.toml` 一致；另有 `tools`（perf 自测 + release-tests mock）与 `release-preflight`（dispatch/tag 时 fmt/clippy/三门禁/`release.ps1 -DryRun`）job。CI 不跑桌面/安装包的实机验收（那部分在 `docs/11-acceptance.md` 与手工走查里）；YAML 改动在本地仅做静态解析，远端运行由推送后 CI 验证。

---

## 9. 相关文档

- `README.md`：项目总览与状态；
- `docs/00-overview.md`：架构与 crate 划分；
- `docs/11-acceptance.md`：验收标准与手工走查；
- `docs/17-parity-strategy.md`：parity 台架策略与限度；
- `docs/18-implementation-differences.md`：Rust 与 Python 的差异登记；
- `docs/24-refactoring-rationale.md`：历史批次与复现门禁配方；
- `docs/26-security.md`：面向用户的安全模型（能力边界、凭据、Web/桌面/更新、外部请求）；
- `docs/benchmarks.md`：性能/内存基准的方法与结果（现行入口 `tools/perf/perf-suite.mjs`；旧 `tools/bench.py` 已归档）。

### 6.x 其它分发形态（2026-12-16）

- **Windows 便携 zip**：`pwsh -File tools\package-portable.ps1 -Version 0.1.5.32` → `dist\freehand-rs-portable-<ver>-win-x64.zip`（`freehand-rs.exe`、`web/`、README、LICENSE 与 `.sha256`；不写注册表/开始菜单，数据仍在 `%LOCALAPPDATA%\FreeHand-rs`）。
- **Linux musl 发布**：`.github/workflows/linux-release.yml`（tag `v*` 或手动）构建 `x86_64-unknown-linux-musl` 的 `freehand-rs`（统一运行时）并打包 `freehand-rs-linux-x86_64.tar.gz`（含 `web/`、`scripts/install.sh`）与 `.sha256`，上传 artifact 并在 tag 时附到 Release。本机 Windows 无 musl target，需由 CI 验证。
- **一行安装（Linux）**：`curl -fsSL https://raw.githubusercontent.com/YoungWa1/FreeHand-rs/main/scripts/install.sh | sh`；环境变量 `FREEHAND_RS_VERSION`（默认 latest）、`FREEHAND_RS_HOME`（默认 `~/.local/share/freehand-rs`）、`FREEHAND_RS_BIN`（默认 `~/.local/bin`）；脚本做 SHA256 校验并软链 `freehand-rs`。
- **长会话/成对基准**：现行 `tools/perf/perf-suite.mjs`（cold/warm、长会话、RSS、基线阈值；示例与 0.2.2 实测基线见 `benchmarks/`）；历史 `bench-long-session.mjs` / `bench-compare.mjs` 仅作归档参考（见 `docs/benchmarks.md` 末节）。

---

## 10. 历史发布标签与安装包对应（2026-12-24 更新）

- 已打标签：`v0.1.5.44 → 177e8b6`、`v0.1.5.45 → 7470ef1`、`v0.1.5.46 → 9d5b6a3`、`v0.1.6.0 → bbb852b`、`v0.1.6.1 → ba1b87e`、`v0.1.6.2 → 98e5359`、`v0.1.6.3 → 8725650`。
- `v0.1.5.47`–`v0.1.5.51` 没有对应提交（当时改动未提交，见 R4 报告 §4.1），因此没有标签；其功能包含在 `0.1.6.0` 的提交历史中。
- `0.1.6.0` 在 `APP_VERSION 0.1.6.0` 下有两个提交：初次迁移 `9d155f8`（15:36）与 R4 收尾 `bbb852b`（16:20）；标签 `v0.1.6.0` 指向最终提交 `bbb852b`。`dist/installer/` 只保留当前版本安装包，早期 0.1.6.0 产物已不在仓库内，不能用当前仓库复核其构建来源。
- `0.1.6.2`：本地标签 `v0.1.6.2 → 98e5359`（18:12:41）；`dist/installer/FreeHand_0.1.6.2_x64-setup.exe` 构建于 18:27:19。
- 当前 `0.1.6.3`：标签 `v0.1.6.3` 指向提交 `8725650`（parity/安全修复收尾）；`dist/installer/FreeHand_0.1.6.3_x64-setup.exe` 构建于 2026-12-22 08:42，13,732,619 字节，SHA256 `b19bb2db74f02ba6034ec65f5c859e0d4904dccb59345c5e92b1a1c3cb32c011`（与 `version.json` 一致）。
- 当前 `0.1.6.14`：标签 `v0.1.6.14` 指向提交 `ef6fd5e`（`release: v0.1.6.14 (unsigned)`）；`dist/installer/FreeHand_0.1.6.14_x64-setup.exe` 156,537,420 字节，SHA256 `3197bdba4c14a84d2e24f402dc3acda468503f09a044c38daa938a8502acfdcc`；源码包 `dist/freehand-rs-src-0.1.6.14.zip` 8,175,020 字节，SHA256 `c373390355ea800501cc240a70796167e709327ffb98c73a4ceb79e9bada8299`；无签名清单发布（无 `update-manifest.json/.sig`）；Release `https://github.com/YoungWa1/FreeHand-rs/releases/tag/v0.1.6.14`。
- 当前 `0.1.6.15`：标签 `v0.1.6.15` 指向提交 `4a58fd9`（`release: v0.1.6.15 (unsigned)`）；`dist/installer/FreeHand_0.1.6.15_x64-setup.exe` 156,538,269 字节，SHA256 `4024140b5619d3b73a56d2864adf2f5e99043950be8dc12a276e8416b05f823c`；源码包 `dist/freehand-rs-src-0.1.6.15.zip` 8,177,760 字节，SHA256 `a105e32de9c9d01c1b9aee6be89d76b11220724bc566296bc00c3c4b87e36b7d`；无签名清单发布（无 `update-manifest.json/.sig`）；Release `https://github.com/YoungWa1/FreeHand-rs/releases/tag/v0.1.6.15`；修复 Windows 系统代理下更新器不下载（台账 320）。
- 当前 `0.1.6.16`：标签 `v0.1.6.16` 指向提交 `18805e2`（`release: v0.1.6.16 (unsigned)`），GitHub Release `https://github.com/YoungWa1/FreeHand-rs/releases/tag/v0.1.6.16`；`dist/installer/FreeHand_0.1.6.16_x64-setup.exe` 157,580,537 字节，SHA256 `5437a96be147a36265efdc64ed8875a3fda638aeda049b9ce570d9091728920f`（built_at 2026-12-27T16:40:12+08:00，含 R1–R9/S-1–S-7、IT-13 行数门禁、验收实判 46/73）；源码包 `dist/freehand-rs-src-0.1.6.16.zip` 8,506,126 字节，SHA256 `349181d2547e8bb723af8a7e1c3eaa8a439258c3af7958459fb284ef80bd47cf`。
- 当前 `0.2.0`：标签 `v0.2.0` 指向提交 `262f5dd`（`release: v0.2.0 (unsigned)`；2026-12-30 补建本地标签并对齐远端，见 `docs/07` 349/350），GitHub Release `https://github.com/YoungWa1/FreeHand-rs/releases/tag/v0.2.0`；`dist/installer/FreeHand_0.2.0_x64-setup.exe` 157,898,151 字节，SHA256 `081a9e8e573c2cce41569b8505b38ffe41066b2960d265a0ec8102af42384c6b`（built_at 2026-12-28T08:40:37+08:00，同步上游 0.2.0）；源码包 `dist/freehand-rs-src-0.2.0.zip` 10,573,532 字节，SHA256 `c6b5adeee8a37e81f56858b1facd4033d6d068458d3f376a6704dada23df7af8`。产品版本 `PRODUCT_VERSION`/`APP_VERSION` = 0.2.0（与上游 0.2.0 对齐）。
- 当前 `0.2.0.1`：标签 `v0.2.0.1` 指向发布台账提交（`docs(release): 记录 v0.2.0.1 发布台账与校验值`），GitHub Release `https://github.com/YoungWa1/FreeHand-rs/releases/tag/v0.2.0.1`；`dist/installer/FreeHand_0.2.0.1_x64-setup.exe` 157,898,012 字节，SHA256 `73ec395df7c4c6895206f5f545049a853f0a2fc043431ecb861252f32e2c7d95`（built_at 2026-12-28T20:12:47+08:00；用独立目标目录 `C:/Users/Admin/AppData/Local/fh-target-release-0201` 构建，避开运行中的 `freehand-rs.exe` 占用共享 release 目标导致的 os error 5）；源码包 `dist/freehand-rs-src-0.2.0.1.zip` 10,627,054 字节，SHA256 `41c3b1c10c6a50d79555a695400e06f3799ac773551f71cac8e5eb9aae25d916`。产品版本 `APP_VERSION` = 0.2.0.1（四段：上游 track `PRODUCT_VERSION`/`VERSION` = 0.2.0 + 构建号），代码 semver `0.2.0`。
- 当前 `0.2.0.2`：标签 `v0.2.0.2` 指向发布台账提交（`docs(release): 记录 v0.2.0.2 发布台账与校验值`），GitHub Release `https://github.com/YoungWa1/FreeHand-rs/releases/tag/v0.2.0.2`；`dist/installer/FreeHand_0.2.0.2_x64-setup.exe` 157,898,104 字节，SHA256 `b6b1e3e8a5f5a5887d690232620563a19aa756cb2429262e00a63a63227fdd2a`（built_at 2026-12-28T20:41:20+08:00）；源码包 `dist/freehand-rs-src-0.2.0.2.zip` 10,631,265 字节，SHA256 `26c775059faf679fbe23b1c5aa636229df2e8d49609da58d2c28b1d51ef71d35`。产品版本 `APP_VERSION` = 0.2.0.2（四段：上游 track `PRODUCT_VERSION`/`VERSION` = 0.2.0 + 构建号），代码 semver `0.2.0`。修复桌面自动更新（静默安装 + 静默安装后自动重启）。
- 当前 `0.2.0.3`：标签 `v0.2.0.3` 指向发布台账提交（`docs(release): 记录 v0.2.0.3 发布台账与校验值`），GitHub Release `https://github.com/YoungWa1/FreeHand-rs/releases/tag/v0.2.0.3`；`dist/installer/FreeHand_0.2.0.3_x64-setup.exe` 156,873,081 字节，SHA256 `4bb0c02ac9acccb151d3f6e257074ccbc5eb571320381a217d5eaa4487543fe6`（built_at 2026-12-29T09:32:53+08:00）；源码包 `dist/freehand-rs-src-0.2.0.3.zip` 10,311,095 字节，SHA256 `440404077b40ad9cb4f7ab94f778eb680630415906972818772ce757bc69bb0d`。产品版本 `APP_VERSION` = 0.2.0.3（四段：上游 track `PRODUCT_VERSION`/`VERSION` = 0.2.0 + 构建号），代码 semver `0.2.0`。移除已下线的常驻层模块并清理文档。
- 当前 `0.2.0.4`：标签 `v0.2.0.4` 指向发布台账提交（`docs(release): 记录 v0.2.0.4 发布台账与校验值`），GitHub Release `https://github.com/YoungWa1/FreeHand-rs/releases/tag/v0.2.0.4`；`dist/installer/FreeHand_0.2.0.4_x64-setup.exe` 156,873,073 字节，SHA256 `3769927d274774a3680300e311ec45efaf24a790fdd5c272c634f23ec033cc5a`（built_at 2026-12-29T09:48:26+08:00）；源码包 `dist/freehand-rs-src-0.2.0.4.zip` 10,311,613 字节，SHA256 `964fd660e6eb51c12bdc039036262ba7d7b379b8109ba28972df4a32e8a8c78a`。产品版本 `APP_VERSION` = 0.2.0.4（四段：上游 track `PRODUCT_VERSION`/`VERSION` = 0.2.0 + 构建号），代码 semver `0.2.0`。界面去掉「排队/插入」字样，只保留排队消息行「插入」按钮（撤回左侧）。
- 当前 `0.2.0.5`：标签 `v0.2.0.5` 指向发布台账提交（`docs(release): 记录 v0.2.0.5 发布台账与校验值`），GitHub Release `https://github.com/YoungWa1/FreeHand-rs/releases/tag/v0.2.0.5`；`dist/installer/FreeHand_0.2.0.5_x64-setup.exe` 156,873,071 字节，SHA256 `cc825a1c6eb929e1f388d02c07b2c1f6cc2b6efe0b6479b66bc51d27f8078832`（built_at 2026-12-29T10:15:37+08:00）；源码包 `dist/freehand-rs-src-0.2.0.5.zip` 10,313,215 字节，SHA256 `eb95e2155eba337cad34ee8b1d4e6f4139e2d65f0f7174a125f4f0b48da9d4b3`。产品版本 `APP_VERSION` = 0.2.0.5（四段：上游 track `PRODUCT_VERSION`/`VERSION` = 0.2.0 + 构建号），代码 semver `0.2.0`。修复安装器误删 `freehand-rs.exe`（安装后桌面使用安装目录运行时与新页面）。
- 当前 `0.2.0.6`：标签 `v0.2.0.6` 指向发布台账提交（`docs(release): 记录 v0.2.0.6 发布台账与校验值`），GitHub Release `https://github.com/YoungWa1/FreeHand-rs/releases/tag/v0.2.0.6`；`dist/installer/FreeHand_0.2.0.6_x64-setup.exe` 156,873,248 字节，SHA256 `52dacd44df56e5fe429d3473a6d68fd7c0f3207af331a439aa0874686cf07c99`（built_at 2026-12-29T10:37:01+08:00）；源码包 `dist/freehand-rs-src-0.2.0.6.zip` 10,316,840 字节，SHA256 `6a91527ff030583a7b6d4338f103c82b0637c7a973b8fb9cf18fbf1d174420b1`。产品版本 `APP_VERSION` = 0.2.0.6（四段：上游 track `PRODUCT_VERSION`/`VERSION` = 0.2.0 + 构建号），代码 semver `0.2.0`。点击「插入」后「插入」与「撤回」按钮都置灰。
- 当前 `0.2.0.7`（2026-12-30 补录；2026-12-31 核对远端未查到该标签，本地标签已补打到 `3d2eca3`，未推送）：标签 `v0.2.0.7` 指向提交 `3d2eca3`（`release: v0.2.0.7 (unsigned)`，`APP_VERSION` 0.2.0.6→0.2.0.7）；`dist/installer/FreeHand_0.2.0.7_x64-setup.exe` 156,872,429 字节，SHA256 `e8b811779566123d93ee3147fae9793fc1ae0de51c423d2de920f35aa8605991`（built_at 2026-12-29T11:42:51+08:00，取文件 mtime）；无源码 zip、无独立 CHANGELOG/台账条目，同日被 `0.2.0.8` 取代。
- 当前 `0.2.0.8`：标签 `v0.2.0.8` 指向发布台账提交（`docs(release): 记录 v0.2.0.8 发布台账与校验值`），GitHub Release `https://github.com/YoungWa1/FreeHand-rs/releases/tag/v0.2.0.8`；`dist/installer/FreeHand_0.2.0.8_x64-setup.exe` 156,911,714 字节，SHA256 `b94481692ddbfda9692584c0f09750a1cfa0d3fee4611ab0e174d05833f2bac5`（built_at 2026-12-29T15:09:41+08:00）；源码包 `dist/freehand-rs-src-0.2.0.8.zip` 10,429,365 字节，SHA256 `da64c7684d79ebfd2cb3b6389b2a8826708583135052beb5346b73b72b5e4856`。产品版本 `APP_VERSION` = 0.2.0.8（四段：上游 track `PRODUCT_VERSION`/`VERSION` = 0.2.0 + 构建号），代码 semver `0.2.0`。安全加固、控制层抽取（`freehand-control`）与等价强类型化。
- 当前已发布 `0.2.2.1`（2026-12-31，第七轮源码审查修复）：标签 `v0.2.2.1` → `d6d542c`（`release: v0.2.2.1`），GitHub Release https://github.com/YoungWa1/FreeHand-rs/releases/tag/v0.2.2.1；`dist/installer/FreeHand_0.2.2.1_x64-setup.exe` 158,007,888 B（SHA256 `80a23e0b78a2e9098f5b1e88d73c55d2b1e0365f2cf407d063a0c26940e1cf6c`）（built_at 2026-12-31T10:44:35+08:00，version.json 一致）；源码包 `dist/freehand-rs-src-0.2.2.1.zip` 16,431,842 B（SHA256 `fd10cf44797999b0cf458d80ee0a3327d7a3dfac7dfe4523c7320943a9b5f1c6`）；更新清单 `update-manifest.json` 196 B（SHA256 `65b7a292368beebfa4f668ea03e186fbe80c350e1bc73a891b60e01bcc5ae565`） + `update-manifest.json.sig` 128 B（SHA256 `180e507966a2313b587e28b669adb2f07a78be2a8a6b7efd38bba3ce1db17105`）（ed25519 签名，上传回读校验通过）；安装包/二进制无 Authenticode 证书；产品版本 `VERSION`/`PRODUCT_VERSION` = 0.2.2，`APP_VERSION`/`freehandProductVersion` = 0.2.2.1。
- 上一版已发布 `0.2.2`：标签 `v0.2.2` 指向提交 `aab8bba`（`release: v0.2.2`），GitHub Release https://github.com/YoungWa1/FreeHand-rs/releases/tag/v0.2.2；`dist/installer/FreeHand_0.2.2_x64-setup.exe` 157,951,867 字节，SHA256 `f09b3837a0976220e27418cfac46e655d355d717217a965c49eab82520068978`（built_at 2026-12-30T20:38:22+08:00）；源码包 `dist/freehand-rs-src-0.2.2.zip` 16,377,119 字节，SHA256 `e59b47edfb310ab0f94d4906ecf3cff86ce7f195b682033dfaf11882fc4825f3`；附签名清单 `update-manifest.json`(192 B, SHA256 `14aecd54…e8b3`) + `update-manifest.json.sig`(128 B, SHA256 `38d62b72…2f36`)，ed25519 公钥同内嵌 `1f0c72e4…b160`；安装包/二进制无 Authenticode 证书。产品版本 `VERSION`/`PRODUCT_VERSION`/`APP_VERSION` = 0.2.2，workspace/桌面 semver = 0.2.2。
- 上一版 `0.2.1`：标签 `v0.2.1` 指向提交 `5a06d1d`（`release: v0.2.1`），GitHub Release https://github.com/YoungWa1/FreeHand-rs/releases/tag/v0.2.1；`dist/installer/FreeHand_0.2.1_x64-setup.exe` 157,769,438 字节，SHA256 `86fa79c61f9baac61e83f6e9f954d6a86e6a0176b29c421c62f2bc8d1ba66c99`（built_at 2026-12-30T15:31:29+08:00）；源码包 `dist/freehand-rs-src-0.2.1.zip` 13,639,660 字节，SHA256 `82182dbef1a849898deead3a817d3f24fb327161370065d585b4e03dba99d334`；无签名清单（无 `update-manifest.json/.sig`）。产品版本 `VERSION`/`PRODUCT_VERSION`/`APP_VERSION` = 0.2.1，workspace/桌面 semver = 0.2.1。2026-12-30 已同步上游 0.2.2 并发布 v0.2.2（最新已发布产物见上）。
- 出包时不自动打标签；发布后按本表人工补标，并保证 `dist/installer/version.json` 与标签对应。
