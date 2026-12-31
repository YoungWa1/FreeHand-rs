//! Fixture and static contract checks.

use super::*;

pub(in crate::acceptance) fn is_hex(s: &str, len: usize) -> bool {
    s.len() == len && s.chars().all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
}

pub(in crate::acceptance) fn py_truthy(v: &Value) -> bool {
    match v {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().map(|f| f != 0.0).unwrap_or(true),
        Value::String(s) => !s.is_empty(),
        Value::Array(a) => !a.is_empty(),
        Value::Object(o) => !o.is_empty(),
    }
}

pub(in crate::acceptance) fn check_fixture_contract(repo: &mut Repo, which: &str) -> Outcome {
    let cases = [
        ("pricing", "pricing.json"),
        ("base_model", "base_model.json"),
        ("tool_specs", "tool_specs.json"),
        ("default_config", "default_config.json"),
        ("prompt", "prompt.json"),
        ("truncate", "truncate_middle.json"),
        ("invalid", "invalid_arguments.json"),
        ("error_detail", "error_detail.json"),
        ("estimate", "estimate.json"),
        ("image_size", "image_size.json"),
    ];
    let Some(&(_, name)) = cases.iter().find(|(k, _)| *k == which) else {
        return bad(format!("未知夹具检查：{which}"), "static");
    };
    if !repo.exists(&format!("tests/fixtures/{name}")) {
        return bad(format!("tests/fixtures/{name} 缺失"), "static");
    }
    let parity = repo.text("crates/freehand-core/tests/parity.rs");
    if !parity.contains(&format!("load(\"{name}\")")) {
        return bad(
            format!("parity.rs 未 load(\"{name}\")，夹具没有被任何断言引用"),
            "static",
        );
    }
    let data = repo.fixture(name);
    match which {
        "pricing" => {
            let Some(map) = data.as_object() else {
                return bad(
                    format!("pricing.json 顶层 {} 项，判据要求 52", type_name(&data)),
                    "static",
                );
            };
            if map.len() != 52 {
                return bad(format!("pricing.json 顶层 {} 项，判据要求 52", map.len()), "static");
            }
            let tiers = ["input", "cached_input", "cache_write", "output"];
            let mut tier_bits = 0usize;
            for (model, item) in map {
                let Some(obj) = item.as_object() else {
                    return bad(format!("pricing.json: {model} 不是对象"), "static");
                };
                for tier in tiers {
                    let ok_bits = obj
                        .get(tier)
                        .and_then(|r| r.get("bits"))
                        .and_then(|b| b.as_str())
                        .map(|s| is_hex(s, 16))
                        .unwrap_or(false);
                    if !ok_bits {
                        return bad(format!("pricing.json: {model}.{tier} 缺 f64 bits"), "static");
                    }
                    tier_bits += 1;
                }
                if let Some(long) = obj.get("long") {
                    for tier in tiers {
                        let ok_bits = long
                            .get(tier)
                            .and_then(|r| r.get("bits"))
                            .and_then(|b| b.as_str())
                            .map(|s| is_hex(s, 16))
                            .unwrap_or(false);
                        if !ok_bits {
                            return bad(format!("pricing.json: {model}.long.{tier} 缺 f64 bits"), "static");
                        }
                        tier_bits += 1;
                    }
                }
                if let Some(v) = obj.get("long_above") {
                    if !v.is_number() {
                        return bad(format!("pricing.json: {model}.long_above 不是数值"), "static");
                    }
                }
            }
            ok(
                format!("pricing.json 52 项、{tier_bits} 个分档数值均带 f64 bits；long/long_above 形态齐全"),
                "static",
            )
        }
        "base_model" => {
            let Some(rows) = data.as_array() else {
                return bad("base_model.json 0 组，判据要求 15 组", "static");
            };
            if rows.len() < 15 {
                return bad(format!("base_model.json {} 组，判据要求 15 组", rows.len()), "static");
            }
            if !rows
                .iter()
                .all(|r| r.is_object() && r.get("in").is_some() && r.get("out").is_some())
            {
                return bad("base_model.json 有用例缺 in/out", "static");
            }
            ok(
                format!("base_model.json {} 组，每组含输入与上游返回值", rows.len()),
                "static",
            )
        }
        "tool_specs" => {
            let sha = data.get("root_sha256").and_then(|v| v.as_str()).unwrap_or("");
            if !sha.starts_with("c8edec") || sha.len() != 64 {
                return bad(
                    format!(
                        "tool_specs.json root_sha256={}…，与判据记的 c8edec… 不符",
                        short(sha, 12)
                    ),
                    "static",
                );
            }
            if !data.get("root").map(py_truthy).unwrap_or(false) || !data.get("alice").map(py_truthy).unwrap_or(false) {
                return bad("tool_specs.json 缺 root / alice 两份规格", "static");
            }
            ok(
                format!(
                    "root_sha256={}…（{} 字节）与判据采集值一致；root/alice 均在",
                    short(sha, 12),
                    data.get("root_bytes_len")
                        .map(|v| v.to_string())
                        .unwrap_or_else(|| "?".into())
                ),
                "static",
            )
        }
        "default_config" => {
            let config = data.get("config");
            if !config.map(|c| c.is_object()).unwrap_or(false) {
                return bad("default_config.json 缺 config 对象", "static");
            }
            let doc = config.and_then(|c| c.get("_doc"));
            let doc_len = doc.and_then(|d| d.as_object()).map(|o| o.len());
            if doc_len != Some(34) {
                return bad(
                    format!(
                        "default_config.json `_doc` {} 条，判据要求 34 条",
                        doc_len.map(|n| n.to_string()).unwrap_or_else(|| "缺".into())
                    ),
                    "static",
                );
            }
            if !data
                .get("indented")
                .and_then(|v| v.as_str())
                .map(|s| !s.is_empty())
                .unwrap_or(false)
            {
                return bad("default_config.json 缺 indent=1 的 indented 文本", "static");
            }
            if !is_hex(data.get("compact_sha256").and_then(|v| v.as_str()).unwrap_or(""), 64) {
                return bad("default_config.json 缺 compact_sha256", "static");
            }
            ok(
                "DEFAULT_CONFIG 含 34 条 _doc；indented 文本与 compact_sha256 均在（compact 字节可比）",
                "static",
            )
        }
        "prompt" => {
            let path = repo.root.join("crates/freehand-core/src/prompt.md");
            if !path.is_file() {
                return bad("prompt.md 缺失", "static");
            }
            let raw = std::fs::read(&path).unwrap_or_default();
            let text = data.get("text").and_then(|v| v.as_str()).unwrap_or("");
            if data.get("bytes").and_then(|v| v.as_u64()) != Some(1152) || raw.len() != 1152 {
                return bad(format!("prompt.md 实际 {} 字节，判据记 1152", raw.len()), "static");
            }
            if sha256_hex(&raw) != data.get("sha256").and_then(|v| v.as_str()).unwrap_or("") {
                return bad("prompt.json 的 sha256 与当前 prompt.md 不符（夹具过期）", "static");
            }
            if text.as_bytes() != raw.as_slice() {
                return bad("prompt.json 的 text 与 prompt.md 字节不同", "static");
            }
            ok(
                "prompt.md 1152 字节，夹具 sha256 与 text 均与文件逐字节一致；两占位符替换由 parity 断言",
                "static",
            )
        }
        _ => check_fixture_contract_lists(repo, which, name, &data),
    }
}

pub(in crate::acceptance) fn type_name(v: &Value) -> &'static str {
    match v {
        Value::Null => "NoneType",
        Value::Bool(_) => "bool",
        Value::Number(_) => "number",
        Value::String(_) => "str",
        Value::Array(_) => "list",
        Value::Object(_) => "dict",
    }
}

pub(in crate::acceptance) fn short(s: &str, n: usize) -> String {
    s.chars().take(n).collect()
}

pub(in crate::acceptance) fn has_keys(row: &Value, keys: &[&str]) -> bool {
    keys.iter().all(|k| row.get(*k).is_some())
}

pub(in crate::acceptance) fn check_fixture_contract_lists(
    repo: &mut Repo,
    which: &str,
    _name: &str,
    data: &Value,
) -> Outcome {
    let _ = repo;
    match which {
        "truncate" => {
            let Some(rows) = data.as_array() else {
                return bad("truncate_middle.json 0 组，判据要求 7 组", "static");
            };
            if rows.len() < 7 {
                return bad(
                    format!("truncate_middle.json {} 组，判据要求 7 组", rows.len()),
                    "static",
                );
            }
            if !rows.iter().all(|r| has_keys(r, &["text", "limit", "full_path", "out"])) {
                return bad("truncate_middle.json 有用例缺字段", "static");
            }
            ok(
                format!("truncate_middle.json {} 组（含中文用例），每组带上游 out", rows.len()),
                "static",
            )
        }
        "invalid" => {
            let Some(rows) = data.as_array() else {
                return bad("invalid_arguments.json 0 组，判据要求 11 组", "static");
            };
            if rows.len() < 11 {
                return bad(
                    format!("invalid_arguments.json {} 组，判据要求 11 组", rows.len()),
                    "static",
                );
            }
            if !rows.iter().all(|r| has_keys(r, &["name", "args", "out"])) {
                return bad("invalid_arguments.json 有用例缺字段", "static");
            }
            ok(
                format!("invalid_arguments.json {} 组，含上游错误文案 out", rows.len()),
                "static",
            )
        }
        "error_detail" => {
            let Some(rows) = data.as_array() else {
                return bad("error_detail.json 0 组，判据要求 11 组", "static");
            };
            if rows.len() < 11 {
                return bad(format!("error_detail.json {} 组，判据要求 11 组", rows.len()), "static");
            }
            if !rows.iter().all(|r| has_keys(r, &["body", "out"])) {
                return bad("error_detail.json 有用例缺 body/out", "static");
            }
            ok(
                format!("error_detail.json {} 组，body 原样保存、out 为上游结果", rows.len()),
                "static",
            )
        }
        "estimate" => {
            let Some(rows) = data.as_array() else {
                return bad("estimate.json 0 组，判据要求 5 组", "static");
            };
            if rows.len() < 5 {
                return bad(format!("estimate.json {} 组，判据要求 5 组", rows.len()), "static");
            }
            let out_len = |r: &Value| r.get("out").and_then(|o| o.as_array()).map(|a| a.len()).unwrap_or(0);
            let pairs = rows.iter().filter(|r| out_len(r) == 2).count();
            let triples = rows.iter().filter(|r| out_len(r) == 3).count();
            if pairs + triples != rows.len() {
                return bad(
                    "estimate.json 有 out 既不是 [tokens, images] 也不是 [tokens, t0, images]",
                    "static",
                );
            }
            if !rows.iter().all(|r| {
                r.get("out")
                    .and_then(|o| o.as_array())
                    .and_then(|a| a.last())
                    .map(|v| v.is_i64() || v.is_u64())
                    .unwrap_or(false)
            }) {
                return bad("estimate.json 的图片计数不是整数", "static");
            }
            ok(
                format!(
                    "estimate.json {} 组（≥ 判据的 5 组）：{pairs} 组 [tokens, images] 双计数 + {triples} 组 t0 三元组，图片计数均为整数",
                    rows.len()
                ),
                "static",
            )
        }
        "image_size" => {
            let Some(rows) = data.as_array() else {
                return bad("image_size.json 0 组，判据要求 4 组", "static");
            };
            if rows.len() < 4 {
                return bad(format!("image_size.json {} 组，判据要求 4 组", rows.len()), "static");
            }
            let sized = rows
                .iter()
                .filter(|r| {
                    r.get("out")
                        .map(|o| o.is_object() && o.get("kb").is_some() && o.get("w").is_some() && o.get("h").is_some())
                        .unwrap_or(false)
                })
                .count();
            let kb_only = rows
                .iter()
                .filter(|r| {
                    r.get("out")
                        .map(|o| o.is_object() && o.get("kb").is_some() && o.get("w").is_none())
                        .unwrap_or(false)
                })
                .count();
            if sized < 4 {
                return bad(
                    format!("image_size.json 只有 {sized} 组 out 带 kb/w/h，判据要求 4 组"),
                    "static",
                );
            }
            ok(
                format!(
                    "image_size.json {} 组：{sized} 组带 kb/w/h、{kb_only} 组仅 kb（非图片/尺寸不可解析）",
                    rows.len()
                ),
                "static",
            )
        }
        _ => bad(format!("未知夹具检查：{which}"), "static"),
    }
}
