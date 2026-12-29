# freehand-rs 工作约定（记忆）

本文件是本仓库的长期约定，后续会话先读它再动手。

## 本机环境（摘要；完整说明见 `docs/25-build-test-release.md` §1）

- **只绕通，不动已装软件**：不安装/升级/卸载/修改任何已装软件（NSIS、VS 组件、Windows SDK/注册表/系统 PATH、`C:\Windows\py.exe`、系统 Python、`E:\Agent\FreeHand\.venv`）；不额外 `rustup toolchain install`、不改全局 `~/.cargo`/`~/.rustup`；缺什么就用已存在的绕开，绕不开如实报告并停下。
- 一条命令准备：`. .\env.ps1`（`build.ps1`、`desktop\scripts\*.ps1` 会自动引用）。本机 `E:\Agent` 的 Low IL 绕过、Medium 工具链副本、`CARGO_TARGET_DIR=%LOCALAPPDATA%\fh-target`、临时目录与 NSIS 位置见 `docs/25` §1 与 `env.ps1`。
- 之前见过的子进程/链接器“伪失败”根因是 Low IL，已由 `env.ps1` 绕开；再出现先查 `env.ps1` 是否生效，不要靠改业务代码迁就环境。

## 其它工作约定

- 与需求方沟通、内部思考统一用**中文**。
- 目标驱动：一个目标内的收尾按 `docs/10-master-plan.md` §14.3 的顺序推进，每次提交同步台账（`docs/07-reconciliation.md` 新条目、`docs/10` §14、`docs/16` §7、`docs/README.md` 状态段）。
- 提交前跑 `cargo test -p freehand-gates --test gates repository_static_checks_pass`（+ `cargo test -p freehand-gates --test gates parity_guard_passes`）与相关 crate 的 `cargo test`（经 `build.ps1`），不得凭"看起来对"就提交。
- 不为了"让测试过"修改上游基准 `E:\Agent\FreeHand`（见 `docs/16` §6.3）。
- **语言实现差异必须登记**：同一行为在 Rust 与 Python 中写法不同的点（例如 `Command::creation_flags` 是赋值而 Python 的 `creationflags` 是位或），同一次提交里写进 `docs/18-implementation-differences.md`，并给出"上游升级时怎么复核"。追上游升级前先逐条复核该表。
- **结构约定（IT-13）**：新代码不新增超过 1,000 行的生产文件；改动巨型文件只减不增；纯重构一次只做一类、行为不变并补测试；公共错误类型与事件常量优先复用（如 `freehand_core::jsonpy`、`freehand_core::gate`）。
  - **口径**：行数按 `str::lines().count()`（读者看到的行数，末尾换行不额外算一行）；统计范围是 `crates/**/*.rs` 里的**生产文件**——排除 `tests/` 目录下的文件与 `tests.rs`，`src/bin/` 的二进制（例如 `freehand-extras/src/bin/freehand_copilot_bridge.rs`）**不排除**，它们同样编进 crate，整目录豁免会放过真正的二进制。
  - **既有超线文件登记豁免**：`crates/freehand-gates/file-length-allowlist.json` 记录每个既有超线文件当时的行数当基线；基线是上限不是目标——**只减不增**，动它就顺手把超出的部分拆出去。新文件超 1,000 行一律不许进清单，直接拆。
  - **清单不许腐烂**：文件回落到 1,000 行以内、或已删除，必须从清单里移除（门禁会报 problem）。
  - **门禁**：`cargo test -p freehand-gates --test gates repository_static_checks_pass` 的 `check::check_file_length`（摘要行 `[file-length] N grandfathered, N over baseline, N new over limit`）。

## 参考项目：只读，绝对不移植

`E:\Agent\freehand-rs-main`（`zylbeyondlimits/freehand-rs`）**只作为阅读参考**，用于理解问题、比较思路、发现
我们漏掉的场景。**禁止**把它的代码复制、改写后移植、或把它的行为当作正确基准；即使它是 MIT 许可也不改变这条。

- 任何实现都必须回到**上游 Python（`UPSTREAM.lock` 钉住的 `E:\Agent\FreeHand`）**逐行对照后独立编写。
- 参考项目与上游不一致时，一律以上游为准；参考项目的“改进”不是需求。
- `cargo test -p freehand-gates --test gates repository_static_checks_pass` 的 `reference-copy` 检查会扫描长逻辑行：与本机参考项目逐字相同即报 problem。
- 新实现若确实参考了它的某个**方法/结构**，在提交说明与对应 `docs/audit/F-reference.md` 中写明“只借思路”，
  但不得出现成段相同代码。
