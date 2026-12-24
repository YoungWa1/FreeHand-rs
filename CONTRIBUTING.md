# 参与开发

1. 先读 [`AGENTS.md`](AGENTS.md)、[`docs/README.md`](docs/README.md) 与 [`docs/25-build-test-release.md`](docs/25-build-test-release.md)。
2. 任何实现都应回到上游 Python（`UPSTREAM.lock` 钉住的 0.1.6，`vendor/freehand-0.1.6/`）逐行对照后独立编写；**不要**移植 `freehand-rs-main` 参考项目代码。
3. 提交前必须通过：
   - `cargo fmt --all --check`
   - `cargo clippy --workspace --all-targets -- -D warnings -D clippy::undocumented_unsafe_blocks`
   - `cargo test -p freehand-gates --test gates repository_static_checks_pass`
   - `cargo test -p freehand-gates --test gates parity_guard_passes`
   - `cargo test -p freehand-gates --test gates acceptance_gate_passes`
   - 相关 crate 的 `cargo test`；桌面/前端改动跑 `npm test --prefix desktop` 与 `node --test tools/web-tests/*.test.mjs`
   （本机通过 `pwsh -File build.ps1 <action> ...` 注入 MSVC 环境，见 `docs/25` §1）。
4. 同步台账与差异登记：`docs/07-reconciliation.md` 新条目、`docs/10` §14、`docs/16` §7、`docs/18-implementation-differences.md`（语言实现差异必须登记并给上游升级复核点）、`docs/README.md` 状态段；验收新增/修改条目引用 `docs/11-acceptance.md` 编号。
5. 提交说明写清行为变化、验证命令与结果；不要提交构建产物、`dist/`、`target/`、私钥或凭据（`.gitignore` 已覆盖）。
6. 结构约定（IT-13）：新代码不新增超过 1,000 行的生产文件；改动巨型文件只减不增；纯重构一次只做一类、行为不变并补测试；公共能力优先复用 `freehand_core::jsonpy` / `freehand_core::gate` 等既有实现。
7. PR 模板见 `.github/PULL_REQUEST_TEMPLATE.md`；安全漏洞请按 [`SECURITY.md`](SECURITY.md) 私下报告。
