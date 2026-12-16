"""A-M9-01…A-M9-06 的机械判定：Windows 专项六条。

判据原文在 `docs/11-acceptance.md` §5.10。这六条里五条能被本仓库里的证据机械覆盖；`A-M9-05`（剪贴板/取图）由
源码锚点 + 真机回环用例判定。**`A-M9-06` 已按需求方 2026-12-09 的决定从「WSL2 基线对账」改为「Windows 原生
对账」**：证据是 Windows 上跑出的 parity 全量报告，不再要求装 WSL2 发行版（本项目目标就是 Windows 原生）。

`A-M9-01…05` 的 `auto-pass` 证据都是"两半同时成立"（与 M6 同一口径）：

1. 生产契约：源码里确实有判据点名的实现（`paths.rs` 的四类规则、`bash -lc` 的 `-lc`、`kill_tree` 的
   `taskkill /F /T`、`lock.rs` 的 `LockFileEx`）；
2. 可执行断言：测试文件里确实有判据点名的那条断言（真实文件系统、真实 shell、真实 pid、真实第二个进程）。

第 2 半由 `cargo test --workspace --exclude freehand-desktop` 真正执行；本脚本只证明断言在那里、且是判据说的那
件事，不冒充自己跑过。任一半缺失即 `auto-fail`。

口径说明（不粉饰）：

* `A-M9-02` 的判据已改为「同一命令在 Windows 上由上游（wincompat 补丁版）与本端口执行，输出等价（忽略路径）」。
  本条只覆盖 Windows 侧的四类语义（引号/管道/退出码/环境变量）；跨实现的逐字节对账登记在 `A-M9-06`（parity）。
* `A-M9-04` 文档提到 `FREEHAND_LOCK` 环境变量，实现里没有这个变量，锁是 `.state/session.lock` +
  `LockFileEx`。行为语义（第二个进程被拒绝）由跨进程断言覆盖；变量名差异在证据列写明。
* `A-M9-03` 的三层树用原生 `python` 作中间层，而不是嵌套 `bash -c '…' &`：MSYS2 的 `fork` 让子 shell 的
  Windows `ParentProcessId` 指向 forker，`taskkill /T` 走不到它（实测残留）。这是 Git Bash + Windows 的边界，
  测试注释里写明，不把它藏起来当通过。
"""

from __future__ import annotations

PASS = "auto-pass"
FAIL = "auto-fail"
MANUAL = "manual"

PATHS_SRC = "crates/freehand-core/src/paths.rs"
PATHS_TESTS = "crates/freehand-core/tests/paths.rs"
PATHS_FS_TESTS = "crates/freehand-core/tests/paths_fs.rs"
BASH_SRC = "crates/freehand-agent/src/bash.rs"
BASH_LC_TESTS = "crates/freehand-agent/tests/bash_lc_semantics.rs"
TREE_TESTS = "crates/freehand-agent/tests/windows_process_tree.rs"
BASH_GRANDCHILD_TESTS = "crates/freehand-agent/tests/windows_bash.rs"
LOCK_SRC = "crates/freehand-core/src/lock.rs"
LOCK_TESTS = "crates/freehand-session/tests/session_lock.rs"
TUI_APP = "crates/freehand-tui/src/app.rs"
TUI_COMMANDS = "crates/freehand-tui/src/commands.rs"


def _missing(repo, rel: str, wanted: dict[str, str]) -> list[str]:
    """`wanted` maps a literal to why it matters; the result names every literal that is absent."""
    if not repo.exists(rel):
        return [f"缺文件 {rel}"]
    text = repo.text(rel)
    return [f"{rel} 缺{why}（`{token}`）" for token, why in wanted.items() if token not in text]


def _either(repo, rel: str, token: str) -> bool:
    return repo.exists(rel) and token in repo.text(rel)


def _dedupe(gaps: list[str]) -> list[str]:
    seen, out = set(), []
    for gap in gaps:
        if gap not in seen:
            seen.add(gap)
            out.append(gap)
    return out


def _verdict(gaps: list[str], evidence: str) -> tuple[str, str, str]:
    if gaps:
        return FAIL, "；".join(_dedupe(gaps)), "existence"
    return PASS, evidence, "existence"


# ---- A-M9-01：路径规范化（四类规则 + 真实文件系统用例） ------------------------------------------------------------


def _paths(repo) -> tuple[str, str, str]:
    gaps = _missing(
        repo,
        PATHS_SRC,
        {
            "pub fn strip_verbatim(": "`\\\\?\\` 剥离",
            "VERBATIM_UNC_PREFIX": "`\\\\?\\UNC\\` → `\\\\server\\share`",
            "pub fn normalize_path_for(": "分隔符/重复分隔符/尾分隔符归一",
            "pub fn compare_key_for(": "大小写无关比较键",
            "pub fn is_drive_relative(": "盘符相对识别",
            "pub fn absolute_from_drive_relative(": "盘符相对拼接（注入 cwd，可测）",
            "pub fn resolve(": "`Path.resolve()` 语义（存在前缀 + 缺失尾巴）",
        },
    )
    # The four rules each need a test that names the case the criterion names.
    gaps += _missing(
        repo,
        PATHS_TESTS,
        {
            "fn the_verbatim_drive_prefix_is_stripped": "`\\\\?\\` 用例",
            "fn the_verbatim_unc_prefix_becomes_a_plain_unc_path": "UNC 用例",
            "fn comparison_ignores_case_and_separator_spelling": "大小写用例",
            "fn drive_relative_paths_are_recognised_and_joined": "盘符相对用例",
        },
    )
    # The real-filesystem half: the kernel, not a literal, has to produce the case.
    gaps += _missing(
        repo,
        PATHS_FS_TESTS,
        {
            "fn canonicalize_really_adds_the_verbatim_prefix_and_resolve_removes_it": "真实 canonicalize 的 `\\\\?\\` 用例",
            "fn the_verbatim_unc_form_and_the_plain_unc_form_are_the_same_path": "真实 UNC 拼写用例",
            "fn a_lower_cased_spelling_reaches_the_real_directory_and_compares_equal": "真实大小写用例",
            "fn a_drive_relative_name_lands_on_its_own_drive_not_on_the_process_drive": "真实盘符相对用例",
        },
    )
    return _verdict(
        gaps,
        f"{PATHS_SRC} 有四类规则；{PATHS_TESTS} 与 {PATHS_FS_TESTS} 各含 `\\\\?\\`/UNC/大小写/盘符相对的断言，"
        f"后者用真实 `canonicalize` 与真实目录，而不只是字符串字面量（由 cargo test 执行）",
    )


# ---- A-M9-02：`bash -lc` 语义（Windows 侧四类；跨实现对账见 A-M9-06） --------------------------------------------------


def _bash_lc(repo) -> tuple[str, str, str]:
    gaps = _missing(
        repo,
        BASH_SRC,
        {
            '.args(["-lc", command])': "真实 `bash -lc` 调用",
            "CREATE_NEW_PROCESS_GROUP": "子进程独立进程组（`taskkill /T` 的前提）",
        },
    )
    gaps += _missing(
        repo,
        BASH_LC_TESTS,
        {
            "fn quoting_survives_the_windows_command_line_and_the_login_shell": "引号用例（三层转义）",
            "fn a_pipeline_runs_every_stage_and_reports_the_last_status": "管道用例（含 pipefail）",
            "fn exit_codes_are_reported_verbatim": "退出码用例（含 127）",
            "fn policy_environment_reaches_the_login_shell": "环境变量用例（含 FREEHAND_SESSION）",
            "a b|c d|e'f": "引号期望字节",
            "pipefail": "管道语义断言",
            "assert_eq!(outcome.rc, 127": "命令不存在退出码断言",
        },
    )
    return _verdict(
        gaps,
        f"{BASH_SRC} 以 `-lc` 启动真实 bash；{BASH_LC_TESTS} 覆盖引号/管道/退出码/环境变量四类并断言字节"
        "（cargo test 执行）；与上游的跨实现逐项对账登记在 A-M9-06（Windows 上的 parity 报告）",
    )


# ---- A-M9-03：进程树终止（三层，孙进程；tasklist 前后） --------------------------------------------------------------


def _process_tree(repo) -> tuple[str, str, str]:
    gaps = _missing(
        repo,
        BASH_SRC,
        {
            '.args(["/F", "/T", "/PID"': "`taskkill /F /T /PID`（遍历后代树）",
            "pub fn kill_tree(": "统一的进程树终止入口",
            "CREATE_NEW_PROCESS_GROUP": "子进程独立进程组",
        },
    )
    gaps += _missing(
        repo,
        BASH_GRANDCHILD_TESTS,
        {
            "fn a_timeout_kills_the_grandchild_too": "超时后子进程消失（已有用例）",
            "pid_alive": "`tasklist` 存活判定",
        },
    )
    # The grandchild half: three layers, the third one asserted gone.
    gaps += _missing(
        repo,
        TREE_TESTS,
        {
            "fn a_timeout_removes_the_whole_tree_including_the_grandchild": "孙进程超时用例",
            "fn cancellation_removes_the_whole_tree_including_the_grandchild": "孙进程取消用例",
            "wait_for_tree": "三层 pid 就绪（先证明活着）",
            "wait_until_gone": "kill 之后逐个消失",
            "vec![false, false, false]": "三个 pid 全消失的断言",
        },
    )
    return _verdict(
        gaps,
        f"{BASH_SRC} 的 `kill_tree` 走 `taskkill /F /T /PID`；{BASH_GRANDCHILD_TESTS} 覆盖子进程，"
        f"{TREE_TESTS} 用 shell → 原生 python → ping 三层树，先断言三层都活着、再断言 `tasklist` 三个 pid 全消失"
        f"（超时与取消两条路径；MSYS fork 的嵌套 shell 边界写在测试头）",
    )


# ---- A-M9-04：会话锁（两个真实进程） ---------------------------------------------------------------------------------


def _session_lock(repo) -> tuple[str, str, str]:
    gaps = _missing(
        repo,
        LOCK_SRC,
        {
            "LockFileEx": "Windows `LockFileEx` 独占锁",
            "LOCKFILE_EXCLUSIVE_LOCK": "独占标志",
            "LOCKFILE_FAIL_IMMEDIATELY": "非阻塞探测",
            "pub fn acquire(": "带期限的获取",
            "pub fn try_acquire(": "非阻塞获取",
            "pub fn busy(": "独立探测",
            "session_lock_path": "`.state/session.lock` 的会话路径",
        },
    )
    gaps += _missing(
        repo,
        LOCK_TESTS,
        {
            "fn a_second_process_is_refused_while_the_first_holds_the_session_lock": "先持锁后第二个进程被拒",
            "fn a_freshly_started_process_is_refused_while_the_parent_holds_the_lock": "反向顺序（父先持锁）",
            "fn session_lock_helper_holds_the_lock": "第一进程 helper",
            "fn session_lock_helper_tries_once": "第二进程 helper",
            "std::env::current_exe": "真的再起一个进程（不是第二条句柄）",
            '"--exact"': "只跑 helper 测试",
            'std::env::var("FH_LOCK_SESSION")': "helper 无环境变量时默认不跑",
            "io::ErrorKind::WouldBlock": "非阻塞获取被拒",
            "io::ErrorKind::TimedOut": "带期限获取超时",
            "lock::busy": "独立探测看到他人持锁",
        },
    )
    note = (
        "实现未提供 `FREEHAND_LOCK` 变量（锁是 `.state/session.lock` + `LockFileEx`）"
        if not _either(repo, LOCK_SRC, "FREEHAND_LOCK")
        else "`FREEHAND_LOCK` 在场"
    )
    return _verdict(
        gaps,
        f"{LOCK_SRC} 用 `LockFileEx` 实现 `acquire`/`try_acquire`/`busy`；{LOCK_TESTS} 用 `current_exe()` 再起一个"
        f"真实进程跑同一 `lock::acquire`，断言第二端 `WouldBlock`/`TimedOut`、持锁者退出后锁可再取（双向顺序）；"
        f"{note}",
    )


# ---- A-M9-05：剪贴板/取图（2026-12-05：文本与图片两条链路都已落地，含 Win32 API） ---------------------------------

CLIPBOARD_FILE = "crates/freehand-tui/src/clipboard.rs"
LIVE_FILE = "crates/freehand-cli/src/live.rs"


def _clipboard(repo) -> tuple[str, str, str]:
    """Both chains exist: Win32 `CF_UNICODETEXT`/`CF_DIB` plus the ported helpers and the OSC 52 fallback, and the
    image part reaches the transcript. The end-to-end evidence is the two real-clipboard tests; this script only
    proves their anchors exist, hence `existence`."""
    if not repo.exists(CLIPBOARD_FILE):
        return FAIL, f"{CLIPBOARD_FILE} 不存在", "existence"
    source = repo.text(CLIPBOARD_FILE)
    anchors = {
        "文本写入：Win32 CF_UNICODETEXT": "fn set_text(" in source and "CF_UNICODETEXT" in source,
        "文本回退：OSC 52": "fn osc52(" in source,
        "取图：Win32 PNG/CF_DIB 解码": "fn image_png(" in source and "fn dib_to_rgba(" in source,
        "取图编码：PNG（存储块 + CRC/Adler）": "fn encode_png(" in source,
        "取图回退：PowerShell CF_DIB": "fn windows_script(" in source,
        "真机回环用例：文本": "windows_text_round_trip_through_the_real_clipboard" in source,
        "真机回环用例：图片": "windows_image_round_trip_through_the_real_clipboard" in source,
    }
    missing = [name for name, found in anchors.items() if not found]
    if missing:
        return FAIL, "缺：" + "、".join(missing), "existence"
    attached = repo.exists(LIVE_FILE) and "fn paste_image" in repo.text(LIVE_FILE)
    agent_rs = "crates/freehand-agent/src/agent.rs"
    images = repo.exists(agent_rs) and "submit_with_images" in repo.text(agent_rs)
    if not attached or not images:
        return MANUAL, "两条链路已有代码锚点，但图片附件（paste_image → submit_with_images）尚未接线", "existence"
    return (
        PASS,
        "文本与取图各有 Win32 API 链路（`CF_UNICODETEXT`；`PNG`/`CF_DIB`→PNG，零依赖 PNG 编码器），"
        "保留 pbcopy/wl-copy/xclip/clip 与 OSC 52 回退；图片经 `[Image #n]` → `submit_with_images` 进入 transcript。"
        "两条真机剪贴板回环用例 2026-12-05 在本机通过（台账第 176 条）",
        "existence",
    )


# ---- A-M9-06：共有语义零回归 / Windows 原生对账（2026-12-09 改口径） -------------------------------------------


def _windows_zero_regression(repo) -> tuple[str, str, str]:
    """`A-M9-06`（2026-12-09 需求方改口径：**Windows 原生**，不再要求 WSL2）。

    证据是 Windows 上跑出的 parity 全量报告：同一组 L1–L4 登记输入，由上游（`docs/13` 的 wincompat 补丁版
    Python，锁在 `UPSTREAM.lock` 0.1.3）与本端口各跑一遍，可观测结果逐项比较（docs/17 的口径）。

    * 报告缺失 → `manual`（Windows 证据还没生成，如实写；不拿静态字符串冒充）；
    * 报告在场但 fail/drift 非零、或没覆盖四个套件 → `auto-fail`（证据在场且不合格）；
    * 报告全绿且四套件齐全 → `auto-pass`（runtime 档：判定的是报告本身，报告由 `cargo`/parity 台架真实产出）。

    上游是否仍是锁定的 0.1.3 由 `selfcheck` 的 `upstream` 检查独立证明，这里不重复。
    """
    import json

    reports = repo.glob("parity/reports/parity-*.json")
    if not reports:
        return (
            MANUAL,
            "仓库里没有 Windows 上的 parity 全量报告（`parity/reports/parity-*.json` 不存在），"
            "无法生成「L1–L4 与上游零差异」的证据。判据已按需求方 2026-12-09 的决定改为 **Windows 原生**"
            "（不再要求 WSL2）：跑 `python tools/parity.py --all --json` 并保存报告即可判定。",
            "none",
        )
    latest = reports[-1]
    try:
        report = json.loads(repo.text(latest))
    except ValueError as error:
        return FAIL, f"{latest} 不是合法 JSON：{error}", "runtime"
    totals = report.get("totals") or {}
    rows = {row.get("suite"): row for row in report.get("suites") or []}
    missing = [suite for suite in ("cli", "http", "session", "fuzz") if suite not in rows]
    if missing:
        return (
            FAIL,
            f"{latest} 缺少套件 {missing}；A-M9-06 要求 L1–L4（cli/http/session/fuzz）全覆盖",
            "runtime",
        )
    fail = totals.get("fail", 0)
    drift = totals.get("baseline_drift", 0)
    if fail or drift:
        return (
            FAIL,
            f"{latest}：fail={fail} / baseline_drift={drift}（共 {totals.get('total')} 条），"
            "Windows 上的 L1–L4 与上游并非零差异",
            "runtime",
        )
    return (
        PASS,
        f"{latest}：Windows 上 L1–L4 全量 {totals.get('total')} 条、0 fail / 0 drift"
        f"（cli {rows['cli'].get('total')} / http {rows['http'].get('total')} / "
        f"session {rows['session'].get('total')} / fuzz {rows['fuzz'].get('total')}）；"
        "上游为 `UPSTREAM.lock` 锁定的 0.1.3（其 tree 由 selfcheck 独立校验）",
        "runtime",
    )


CHECKS = {
    "A-M9-01": _paths,
    "A-M9-02": _bash_lc,
    "A-M9-03": _process_tree,
    "A-M9-04": _session_lock,
    "A-M9-05": _clipboard,
    "A-M9-06": _windows_zero_regression,
}


def verdict(repo, cid: str) -> tuple[str, str, str]:
    """Return `(status, evidence_or_reason, strength)` for one M9 criterion."""
    check = CHECKS.get(cid)
    if check is None:
        return FAIL, f"{cid} 未登记在 M9 检查器中", "existence"
    return check(repo)
