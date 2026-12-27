//! Repository acceptance gates (docs/11-acceptance.md criteria), the Rust port of the archived `tools/acceptance.py`
//! (docs/18 L-87). Every criterion runs here; ones without a mechanical check stay `manual` with a clear reason.
//!
//! Run: `cargo test -p freehand-gates --test gates acceptance_gate_passes`; report form:
//! `cargo run -p freehand-gates -- acceptance [--strict] [--json] [--out FILE]`
//! Exit codes: 0 no auto-fail, 1 `--strict` with auto-fail, 2 modelling does not match the document.

use crate::util::{read_text, sha256_hex, walk};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use regex::Regex;
use serde_json::Value;
use sha2::{Digest, Sha256};

const PASS: &str = "auto-pass";
const FAIL: &str = "auto-fail";
const MANUAL: &str = "manual";
const UNKNOWN: &str = "unknown";

#[derive(Clone)]
pub struct Outcome {
    pub status: &'static str,
    pub evidence: String,
    pub strength: &'static str,
    pub reason: String,
}

fn ok(evidence: impl Into<String>, strength: &'static str) -> Outcome {
    Outcome {
        status: PASS,
        evidence: evidence.into(),
        strength,
        reason: String::new(),
    }
}

fn bad(evidence: impl Into<String>, strength: &'static str) -> Outcome {
    Outcome {
        status: FAIL,
        evidence: evidence.into(),
        strength,
        reason: String::new(),
    }
}

fn manual(reason: impl Into<String>, evidence: impl Into<String>) -> Outcome {
    Outcome {
        status: MANUAL,
        evidence: evidence.into(),
        strength: "none",
        reason: reason.into(),
    }
}

/// Read-only view of the checkout with per-run caches (same contract as `Repo` in acceptance.py).
struct Repo {
    root: PathBuf,
    texts: BTreeMap<String, String>,
    json: BTreeMap<String, Value>,
}

impl Repo {
    fn new(root: &Path) -> Self {
        Repo {
            root: root.to_path_buf(),
            texts: BTreeMap::new(),
            json: BTreeMap::new(),
        }
    }

    fn text(&mut self, rel: &str) -> String {
        self.texts
            .entry(rel.to_string())
            .or_insert_with(|| read_text(&self.root.join(rel)))
            .clone()
    }

    fn exists(&self, rel: &str) -> bool {
        self.root.join(rel).is_file()
    }

    fn fixture(&mut self, name: &str) -> Value {
        let rel = format!("tests/fixtures/{name}");
        if !self.json.contains_key(name) {
            let parsed = serde_json::from_str(&self.text(&rel)).unwrap_or(Value::Null);
            self.json.insert(name.to_string(), parsed);
        }
        self.json.get(name).cloned().unwrap_or(Value::Null)
    }

    fn server_sources(&self) -> Vec<PathBuf> {
        let mut out = Vec::new();
        walk(&self.root.join("crates/freehand-server/src"), "rs", &mut out);
        out.sort();
        out
    }

    fn server_text(&self) -> String {
        self.server_sources()
            .iter()
            .map(|p| read_text(p))
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn test_text(&mut self, krate: &str, name: &str) -> String {
        self.text(&format!("crates/{krate}/tests/{name}"))
    }
}

// ----------------------------------------------------------------------------------------------------------------------
// 判据文档解析（编号与标题的唯一来源）

fn parse_criteria(repo: &mut Repo) -> Vec<(String, String)> {
    let text = repo.text("docs/11-acceptance.md");
    let re = Regex::new(r"(?m)^\|\s*`?((?:P0|A)-[A-Z0-9]+-\d{2})`?\s*\|\s*(.*?)\s*\|").unwrap();
    let mut rows = Vec::new();
    let mut seen = BTreeSet::new();
    for cap in re.captures_iter(&text) {
        let cid = cap[1].to_string();
        if seen.contains(&cid) {
            continue;
        }
        seen.insert(cid.clone());
        rows.push((cid, cap[2].trim().to_string()));
    }
    rows
}

fn strip_markdown(text: &str) -> String {
    let re = Regex::new(r"`([^`]*)`").unwrap();
    let text = re.replace_all(text, "$1").replace("**", "");
    Regex::new(r"\s+").unwrap().replace_all(&text, " ").trim().to_string()
}

mod checks_contract;
mod checks_exec;
mod checks_runtime;
mod exec_cli;
mod exec_headless;
mod exec_session;
mod exec_web;
use checks_contract::*;
use checks_exec::*;
use checks_runtime::*;
use exec_web::check_exec_web;

// ----------------------------------------------------------------------------------------------------------------------
// 建模：判据 → 检查 / 人工理由 / 无法机械化理由

fn auto_entry(cid: &str) -> Option<(&'static str, Option<&str>)> {
    Some(match cid {
        // 2026-12-27 实判升级（`checks_exec.rs`）：这些判据不再是"测试/夹具存在"，而是起真实进程断言行为。
        c if EXEC_CLI.contains(&c) => ("exec_cli", Some(c)),
        c if EXEC_HEADLESS.contains(&c) => ("exec_headless", Some(c)),
        c if EXEC_WEB.contains(&c) => ("exec_web", Some(c)),
        "P0-BE-01" => ("web_boot", Some("01")),
        "P0-BE-02" => ("web_boot", Some("02")),
        "P0-BE-03" => ("web_boot", Some("03")),
        "P0-BE-05" => ("bash_boot", Some("05")),
        "P0-BE-06" => ("bash_boot", Some("06")),
        "P0-BE-07" => ("web_boot", Some("07")),
        "P0-BE-04" => ("auth_403", None),
        c if c.starts_with("P0-SH-")
            || c.starts_with("P0-IPC-")
            || c.starts_with("P0-DR-")
            || c.starts_with("P0-PK-")
            || c.starts_with("P0-FE-") =>
        {
            ("p0_ui", Some(c))
        }
        "A-M0-01" => ("fixtures_present", None),
        "A-M0-02" => ("upstream_baseline", None),
        "A-M0-03" => ("doc_test_counts", None),
        "A-M1-01" => ("fixture_contract", Some("pricing")),
        "A-M1-02" => ("fixture_contract", Some("base_model")),
        "A-M1-03" => ("fixture_contract", Some("tool_specs")),
        "A-M1-04" => ("fixture_contract", Some("default_config")),
        "A-M1-05" => ("fixture_contract", Some("prompt")),
        "A-M1-06" => ("fixture_contract", Some("truncate")),
        "A-M1-07" => ("fixture_contract", Some("invalid")),
        "A-M1-08" => ("fixture_contract", Some("error_detail")),
        "A-M1-09" => ("fixture_contract", Some("estimate")),
        "A-M1-10" => ("fixture_contract", Some("image_size")),
        c if c.starts_with("A-M2-") => ("m2", Some(c)),
        c if c.starts_with("A-M3-") && c != "A-M3-12" => ("m3", Some(c)),
        "A-M3-12" => ("harbor_golden", None),
        "A-M4-07" => ("m4_help", None),
        c if c.starts_with("A-M4-") && c != "A-M4-07" => ("m4", Some(c)),
        "A-M5-06" => ("tui_golden", None),
        c if matches!(c, "A-M5-01" | "A-M5-02" | "A-M5-03" | "A-M5-04" | "A-M5-05" | "A-M5-07") => ("m5", Some(c)),
        c if c.starts_with("A-M7-") => ("m7", Some(c)),
        "A-M6-01" => ("route_contract", None),
        "A-M6-02" => ("m6_sse", Some("02")),
        "A-M6-03" => ("m6_sse", Some("03")),
        "A-M6-04" => ("m6_sse", Some("04")),
        "A-M6-05" => ("m6_sse", Some("05")),
        "A-M6-06" => ("static_assets", None),
        "A-M6-07" => ("auth_contract", None),
        "A-M6-08" => ("error_codes", None),
        "A-M6-09" => ("web_parity", None),
        "A-M8-01" => ("m8", Some("actions")),
        "A-M8-02" => ("m8", Some("confirm")),
        "A-M8-03" => ("m8", Some("snapshots")),
        "A-M8-04" => ("m8", Some("tools_gate")),
        "A-M8-05" => ("m8", Some("mcp")),
        "A-M8-06" => ("m8", Some("meter")),
        "A-M8-07" => ("m8", Some("export")),
        c if c.starts_with("A-M9-") => ("m9", Some(c)),
        _ => return None,
    })
}

/// 2026-12-22 起 119 条判据全部有机械检查器；三条原“不可机械判定”的判据已重写为可观测期望（见 docs/11）。
fn no_mechanism(_cid: &str) -> Option<&'static str> {
    None
}

fn manual_reason(cid: &str) -> &'static str {
    if cid.starts_with("P0-BE") {
        "P0-BE-01..07 均由 web_boot / bash_boot 运行时检查覆盖；找不到 freehand 二进制或 bash、或 bash 在本会话无法启动时记 manual。"
    } else if cid.starts_with("P0-SH") {
        "需启动 Electron 桌面窗口（标题/URL/进程数/单实例），GUI 行为无法在无头脚本判定。"
    } else if cid.starts_with("P0-IPC") {
        "需从页面调用 Electron preload IPC 并观察窗口、文件与通知；需交互式应用与真实窗口。"
    } else if cid.starts_with("P0-DR") {
        "需在 GUI 内拖拽/粘贴文件，观察附件绝对路径与顺序；无自动化拖拽入口。"
    } else if cid.starts_with("P0-PK") {
        "需实际打包/安装/更新 feed（签名、安装器、进程退出）；静态源码无法代替。"
    } else if cid.starts_with("P0-FE") {
        "需解包安装产物或运行 web 服务做功能回放；源侧哈希由 A-M6-09 覆盖。"
    } else if cid.starts_with("A-M2") {
        "需固定 SSE 假服务器逐字节回放请求/响应并跑 cargo test；本脚本只读静态证据，未执行传输层。"
    } else if cid.starts_with("A-M3") {
        "需端到端 headless 运行（假 provider）并 diff transcript/journal/meta/状态行；本脚本不运行 agent。"
    } else if cid.starts_with("A-M4") {
        "需运行 freehand CLI 并与上游逐字节 diff stdout/退出码；本脚本不执行 CLI。"
    } else if cid.starts_with("A-M5") {
        "需真实 TTY/GUI 键位与渲染回放（40+ 键位、23 斜杠命令、折叠/resize）；脚本无法模拟终端。"
    } else if cid.starts_with("A-M6") {
        "需运行 SSE 服务端观察首帧/心跳/断线补发/并发 seq；属运行时时序，非静态可判。"
    } else if cid.starts_with("A-M7") {
        "需启动 Electron 桌面与 Rust 后端，观察 web.json 复用/替换、崩溃恢复与终端面板。"
    } else if cid.starts_with("A-M9") {
        "需 Windows 实机进程树、剪贴板/取图、会话锁；A-M9-06 的证据是 Windows 上跑出的 parity 全量报告（2026-12-09 由 WSL2 改口径，不要求 WSL2 发行版），未跑 parity 时为 manual。"
    } else {
        "本脚本未建模该条判据（默认人工）；如需自动化请补检查器并登记理由。"
    }
}

fn evaluate(root: &Path, repo: &mut Repo, cid: &str) -> Outcome {
    if let Some(reason) = no_mechanism(cid) {
        // The three criteria whose wording cannot be decided mechanically are kept as explicit manual items with the
        // reason spelled out, instead of an `unknown` bucket that `--strict` reports separately from manual (R4 §4.4).
        return manual(
            format!("原判据不可机械判定，降级为人工验收（重新定义判据后才能自动化）：{reason}"),
            "",
        );
    }
    if let Some((name, param)) = auto_entry(cid) {
        let checked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| -> Outcome {
            match name {
                "auth_403" => check_auth_403(repo),
                "exec_cli" => check_exec_cli(repo, root, param.unwrap_or("")),
                "exec_headless" => check_exec_headless(repo, root, param.unwrap_or("")),
                "exec_web" => check_exec_web(root, param.unwrap_or("")),
                "web_boot" => check_web_boot(root, param.unwrap_or("")),
                "bash_boot" => check_bash_boot(param.unwrap_or("")),
                "fixtures_present" => check_fixtures_present(repo),
                "upstream_baseline" => check_upstream_baseline(root, repo),
                "doc_test_counts" => check_doc_test_counts(repo),
                "fixture_contract" => check_fixture_contract(repo, param.unwrap_or("")),
                "harbor_golden" => check_harbor_golden(repo),
                "tui_golden" => check_tui_golden(repo),
                "route_contract" => check_route_contract(repo),
                "static_assets" => check_static_assets(root, repo),
                "auth_contract" => check_auth_contract(repo),
                "error_codes" => check_error_codes(repo),
                "web_parity" => check_web_parity(root, repo),
                "m8" => check_m8(repo, param.unwrap_or("")),
                "p0_ui" => check_p0_ui(root, repo, param.unwrap_or("")),
                "m4_help" => check_m4_help(repo),
                "m5" => check_m5(repo, param.unwrap_or("")),
                "m7" => check_m7(repo, param.unwrap_or("")),
                "m2" => check_m2(repo, param.unwrap_or("")),
                "m3" => check_m3(repo, param.unwrap_or("")),
                "m4" => check_m4(repo, param.unwrap_or("")),
                "m6_sse" => check_m6_sse(repo, param.unwrap_or("")),
                "m9" => check_m9(repo, param.unwrap_or("")),
                other => bad(format!("未知检查器 {other}"), "static"),
            }
        }));
        return match checked {
            Ok(outcome) => outcome,
            Err(_) => bad(format!("检查器 {name} 执行失败（panic），按失败处理"), "runtime"),
        };
    }
    manual(manual_reason(cid), "")
}

// ----------------------------------------------------------------------------------------------------------------------
// Output

fn display_width(text: &str) -> usize {
    text.chars().map(|ch| if (ch as u32) > 0x2E7F { 2 } else { 1 }).sum()
}

fn pad(text: &str, width: usize) -> String {
    let gap = width.saturating_sub(display_width(text));
    format!("{text}{}", " ".repeat(gap))
}

fn truncate(text: &str, width: usize) -> String {
    if display_width(text) <= width {
        return text.to_string();
    }
    let mut out = String::new();
    let mut used = 0usize;
    for ch in text.chars() {
        let step = if (ch as u32) > 0x2E7F { 2 } else { 1 };
        if used + step > width.saturating_sub(1) {
            break;
        }
        out.push(ch);
        used += step;
    }
    out.push('…');
    out
}

struct Row {
    id: String,
    title: String,
    status: &'static str,
    evidence: String,
    strength: &'static str,
    reason: String,
}

fn render_table(rows: &[Row]) -> String {
    let status_label = |row: &Row| {
        if row.status == PASS && row.strength == "existence" {
            "existence"
        } else {
            row.status
        }
    };
    let id_width = rows.iter().map(|r| display_width(&r.id)).max().unwrap_or(0) + 2;
    let status_width = rows.iter().map(|r| display_width(status_label(r))).max().unwrap_or(0) + 2;
    let mut lines = vec![
        format!("{}{}证据", pad("编号", id_width), pad("状态", status_width)),
        format!(
            "{}{}{}",
            "-".repeat(id_width),
            "-".repeat(status_width),
            "-".repeat(100)
        ),
    ];
    for row in rows {
        let detail = if !row.evidence.is_empty() {
            row.evidence.clone()
        } else {
            row.reason.clone()
        };
        lines.push(format!(
            "{}{}{}",
            pad(&row.id, id_width),
            pad(status_label(row), status_width),
            truncate(&detail, 118)
        ));
    }
    lines.join("\n")
}

/// `cargo run -p freehand-gates -- acceptance [--strict] [--json] [--out FILE]`; returns the process exit code.
pub fn run(root: &Path, args: &[String]) -> i32 {
    let mut json_mode = false;
    let mut strict = false;
    let mut out_file: Option<String> = None;
    let mut it = args.iter();
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--json" => json_mode = true,
            "--strict" => strict = true,
            "--out" => out_file = it.next().cloned(),
            other => {
                eprintln!("未知参数：{other}\n用法: cargo run -p freehand-gates -- acceptance [--strict] [--json] [--out FILE]");
                return 2;
            }
        }
    }
    let mut repo = Repo::new(root);
    let criteria = parse_criteria(&mut repo);
    let known: BTreeSet<&str> = criteria.iter().map(|(c, _)| c.as_str()).collect();
    let mut modelled: BTreeSet<String> = BTreeSet::new();
    for cid in &known {
        if auto_entry(cid).is_some() || no_mechanism(cid).is_some() {
            modelled.insert(cid.to_string());
        }
    }
    let orphans: Vec<&String> = modelled.iter().filter(|c| !known.contains(c.as_str())).collect();
    if criteria.len() != 119 || !orphans.is_empty() {
        eprintln!(
            "建模与文档对不上：文档 {} 条（应为 119），未知编号 {orphans:?}",
            criteria.len()
        );
        return 2;
    }
    let mut rows: Vec<Row> = Vec::new();
    for (cid, title) in &criteria {
        let outcome = evaluate(root, &mut repo, cid);
        rows.push(Row {
            id: cid.clone(),
            title: strip_markdown(title),
            status: outcome.status,
            evidence: outcome.evidence,
            strength: outcome.strength,
            reason: outcome.reason,
        });
    }
    let count = |status: &str| rows.iter().filter(|r| r.status == status).count();
    // IT-5（2026-12-24）：existence 档只证明“测试/夹具存在”，不再计入 auto-pass；实判只统计 static/runtime。
    let existence_n = rows
        .iter()
        .filter(|r| r.status == PASS && r.strength == "existence")
        .count();
    let pass = rows
        .iter()
        .filter(|r| r.status == PASS && r.strength != "existence")
        .count();
    let (fail, manual_n, unknown_n) = (count(FAIL), count(MANUAL), count(UNKNOWN));
    let auto_total = pass + fail;
    let mut warnings = Vec::new();
    if unknown_n > 0 {
        warnings.push(format!(
            "{unknown_n} 条判据表述不可机械化（unknown），需人重新定义判据后才能自动判定"
        ));
    }
    if auto_total < 25 {
        warnings.push(format!("自动判据只有 {auto_total} 条，低于要求的 25 条"));
    }
    let text = if json_mode {
        let criteria_json: Vec<Value> = rows
            .iter()
            .map(|r| {
                serde_json::json!({
                    "id": r.id,
                    "title": r.title,
                    "status": r.status,
                    "evidence": r.evidence,
                    "strength": r.strength,
                    "reason": r.reason,
                })
            })
            .collect();
        let payload = serde_json::json!({
            "generated_by": "cargo run -p freehand-gates -- acceptance (port of tools/acceptance.py)",
            "doc": "docs/11-acceptance.md",
            "criteria_count": rows.len(),
            "summary": { PASS: pass, "existence": existence_n, FAIL: fail, MANUAL: manual_n, UNKNOWN: unknown_n },
            "auto_total": auto_total,
            "existence_total": existence_n,
            "warnings": warnings,
            "criteria": criteria_json,
        });
        serde_json::to_string_pretty(&payload).unwrap_or_default()
    } else {
        let mut lines = vec![
            "FreeHand 验收自查 — docs/11-acceptance.md（119 条判据）".to_string(),
            String::new(),
            render_table(&rows),
            String::new(),
            format!(
                "汇总：auto-pass（实判）{pass} · existence 待人工 {existence_n} · auto-fail {fail} · manual {manual_n} · unknown {unknown_n}（合计 {}）",
                rows.len()
            ),
            format!("实判自动判据 {auto_total} 条（static / runtime 两档，详见 --json 的 strength）；existence 档 {existence_n} 条单独列出，不计入 auto-pass。"),
            "auto-pass 只表示本脚本能机械判定的部分成立（static/runtime）；existence 档只核对测试/夹具存在与关键断言，不计入通过，也不代替 cargo test；manual 的理由逐条写在上面。".to_string(),
        ];
        for warning in &warnings {
            lines.push(format!("warning: {warning}"));
        }
        if fail > 0 {
            lines.push(String::new());
            lines.push("auto-fail：".to_string());
            for row in rows.iter().filter(|r| r.status == FAIL) {
                lines.push(format!("  {}  {}", row.id, row.evidence));
            }
        }
        lines.push(String::new());
        if strict {
            lines.push(format!(
                "strict: {}",
                if fail > 0 { "FAIL（存在 auto-fail）" } else { "PASS" }
            ));
        } else {
            lines.push("（未加 --strict；加 --strict 时 auto-fail 会退出 1）".to_string());
        }
        lines.join("\n")
    };
    println!("{text}");
    if let Some(path) = out_file {
        if let Err(error) = std::fs::write(&path, format!("{text}\n")) {
            eprintln!("无法写入 {path}：{error}");
        } else {
            eprintln!("已写入 {path}（UTF-8）");
        }
    }
    if strict && fail > 0 {
        1
    } else {
        0
    }
}

mod m2;
mod m3;
mod m4;
mod m6;
mod m9;
use m2::*;
use m3::*;
use m4::*;
use m6::*;
use m9::*;
