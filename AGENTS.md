# freehand-rs 工作约定（记忆）

本文件是本仓库的长期约定，后续会话先读它再动手。

## 本机环境：只绕通，不动已装软件

**要求（需求方 2026-12-09 明确）**：处理本机构建/测试环境时，**不要安装、升级、卸载或修改任何已装软件**，包括但不限于：

- 不装/换 NSIS、不装 Visual Studio 组件、不改 Windows SDK/注册表/系统 PATH；
- 不改动 `C:\Windows\py.exe`、系统 Python、`E:\Agent\FreeHand\.venv`（其 uv trampoline 已损坏，属已知缺陷，**不要试图修复它**）；Python 工具已于 2026-12-18 归档到仓库外 `E:\Agent\FreeHand-rs-python-archive\`，日常构建/测试/门禁不再需要 Python（`docs/18` L-87）；
- 不额外 `rustup toolchain install`、不修改全局 `~/.cargo` / `~/.rustup`；
- 缺什么就用**已存在的**东西绕开（见下），绕不开就如实报告并停下，不要自行安装。

**一条命令准备好（新开 shell 即可，已实测）**：

```powershell
. E:\Agent\freehand-rs\env.ps1     # 设好下面全部路径（只影响当前进程，不装软件、不改系统）
```

`build.ps1`、`desktop\scripts\build-desktop.ps1`、`desktop\scripts\package-exe.ps1` 都会**自动**引用
`env.ps1`，所以它们裸用也能成功；手工 export 变量仍然有效（`env.ps1` 优先尊重已有值）。

**关于本机的 Low 完整性标签（2026-12-09 实测，已绕开）**：`E:\Agent` 整棵树带
`Mandatory Label\Low Mandatory Level`，继承下来的 exe 以 **Low IL** 运行：写不了 `%TEMP%`（`LNK1104`）、
MSYS 的 bash 建不了 `\BaseNamedObjects`（`0xC0000022`，terminal/tools_gate 全红）。改标签要管理员，因此：

- 工具链用 **Medium 树的副本** `%LOCALAPPDATA%\rust-env\{cargo-home,rustup}`（与 `E:\Agent\.cargo-home`、
  `.rustup` 内容一致，2026-12-09 复制；`env.ps1` 自动优先它）；
- 构建产物放 `CARGO_TARGET_DIR=%LOCALAPPDATA%\fh-target`（同一棵树，可写、Medium）；
- 若将来以管理员修了标签（`icacls E:\Agent /setintegritylevel (OI)(CI)Medium /T`），可以删掉副本与
  `CARGO_TARGET_DIR` 覆盖，`env.ps1` 会自动回落到 `E:\Agent` 下的原件。

**已实测可用、直接复用即可（均为本机已有，无须安装）**：

| 用途 | 路径 / 用法 |
|---|---|
| Rust 工具链 | 优先 `CARGO_HOME=%LOCALAPPDATA%\rust-env\cargo-home`、`RUSTUP_HOME=%LOCALAPPDATA%\rust-env\rustup`；回落 `E:\Agent\.cargo-home` / `E:\Agent\.rustup`（cargo 1.100.1 / rustc 1.100.1）。缺 `RUSTUP_HOME` 时 cargo 会报 `could not create home directory: C:\Users\<user>\.rustup: 拒绝访问` |
| 构建目录 | `CARGO_TARGET_DIR=%LOCALAPPDATA%\fh-target`（`env.ps1` 自动设；原因见上） |
| MSVC 环境 | 只有 `VsDevCmd` 提供；统一走 `pwsh -File build.ps1 <action> ...`（脚本内注入，裸 `cargo` 会报 `link.exe` 找不到） |
| 临时目录 | 默认 `%TEMP%` 即可；`env.ps1` 只在不可写或 POSIX 形态时改到 `E:\Agent\.tmp-build` |
| Python（可选） | 归档目录 `E:\Agent\FreeHand-rs-python-archive\`（原 `tools/` 与夹具生成器）；仓库内已无 `.py`，日常构建/测试/门禁不需要 Python；`env.ps1` 找到 Python 时设 `FREEHAND_PYTHON`/`FREEHAND_TEST_PYTHON`（可选，不报 problem）；Copilot 的官方 Python SDK 适配器用 `FREEHAND_COPILOT_PYTHON`（缺失则 SKIP）；可选 `COPILOT_CLI_PATH` 指向官方 Copilot CLI runtime（`docs/18` L-87） |
| NSIS 安装包 | `E:\Agent\.tmp-build\nsis\nsis-3.13`；打包脚本已能自动发现，**不必手设 `NSIS_PATH`**；不打安装包时不要碰 |

**关于"伪失败"**：以前在 `E:\Agent` 下构建时，`bash -lc` 子进程测试会以 `0xC0000142`/`0xC0000022` 失败、链接器报 `LNK1104`。**根因已经查清并绕开**（Low IL，见上）：用 Medium 工具链副本 + `CARGO_TARGET_DIR` 后这些测试真实通过，所以在当前配置下它们**不是**伪失败——如果再出现，先查 `env.ps1` 是否生效（`pwsh -File .\env.ps1` 的 TARGET/Rust 行），不要靠改业务代码迁就环境。

## 其它工作约定

- 与需求方沟通、内部思考统一用**中文**。
- 目标驱动：一个目标内的收尾按 `docs/10-master-plan.md` §14.3 的顺序推进，每次提交同步台账（`docs/07-reconciliation.md` 新条目、`docs/10` §14、`docs/16` §7、`docs/README.md` 状态段）。
- 提交前跑 `cargo test -p freehand-gates --test gates repository_static_checks_pass`（+ `cargo test -p freehand-gates --test gates parity_guard_passes`）与相关 crate 的 `cargo test`（经 `build.ps1`），不得凭"看起来对"就提交。
- 不为了"让测试过"修改上游基准 `E:\Agent\FreeHand`（见 `docs/16` §6.3）。
- **语言实现差异必须登记**：同一行为在 Rust 与 Python 中写法不同的点（例如 `Command::creation_flags` 是赋值而 Python 的 `creationflags` 是位或），同一次提交里写进 `docs/18-implementation-differences.md`，并给出"上游升级时怎么复核"。追上游升级前先逐条复核该表。

## 参考项目：只读，绝对不移植

`E:\Agent\freehand-rs-main`（`zylbeyondlimits/freehand-rs`）**只作为阅读参考**，用于理解问题、比较思路、发现
我们漏掉的场景。**禁止**把它的代码复制、改写后移植、或把它的行为当作正确基准；即使它是 MIT 许可也不改变这条。

- 任何实现都必须回到**上游 Python（`UPSTREAM.lock` 钉住的 `E:\Agent\FreeHand`）**逐行对照后独立编写。
- 参考项目与上游不一致时，一律以上游为准；参考项目的“改进”不是需求。
- `cargo test -p freehand-gates --test gates repository_static_checks_pass` 的 `reference-copy` 检查会扫描长逻辑行：与本机参考项目逐字相同即报 problem。
- 新实现若确实参考了它的某个**方法/结构**，在提交说明与对应 `docs/audit/F-reference.md` 中写明“只借思路”，
  但不得出现成段相同代码。
