//! 验收判据的档位基线（`acceptance-baseline.json`）：防止判据从实判（`static`/`runtime`）悄悄退回人工或降档。
//!
//! 基线记录每条判据“代码里应有的最强档位”：`static`/`runtime` 项必须保持同档或更强的 auto-pass；只有登记在
//! `env_degradable` 里的项（依赖可选环境：desktop/dist、jsdom、node、freehand 二进制、交互式桌面、MSYS bash/PTY
//! 等）允许降档或退为 `manual`。`auto-fail` 与 `skipped` 不在这里计分——失败由其它断言处理。

use std::collections::BTreeSet;

use serde_json::Value;

fn tier_rank(tier: &str) -> u8 {
    match tier {
        "runtime" => 2,
        "static" => 1,
        _ => 0, // existence / none / unknown
    }
}

/// 对照 `report`（`acceptance --json` 输出）与 `baseline`，返回所有基线回归的描述；空表示没有回归。
pub fn baseline_regressions(report: &Value, baseline: &Value) -> Vec<String> {
    let Some(tiers) = baseline.get("tiers").and_then(Value::as_object) else {
        return vec!["acceptance baseline 缺少 tiers 对象".to_string()];
    };
    let env_degradable: BTreeSet<&str> = baseline
        .get("env_degradable")
        .and_then(Value::as_array)
        .map(|rows| rows.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    let mut rows = std::collections::BTreeMap::new();
    if let Some(criteria) = report.get("criteria").and_then(Value::as_array) {
        for row in criteria {
            let Some(id) = row.get("id").and_then(Value::as_str) else {
                continue;
            };
            let status = row.get("status").and_then(Value::as_str).unwrap_or("");
            let strength = row.get("strength").and_then(Value::as_str).unwrap_or("");
            rows.insert(id, (status, strength));
        }
    }
    let mut regressions = Vec::new();
    for (id, tier) in tiers {
        let Some(tier) = tier.as_str() else {
            continue;
        };
        if tier != "static" && tier != "runtime" {
            continue; // manual 基线不要求实判。
        }
        let Some(&(status, strength)) = rows.get(id.as_str()) else {
            continue; // 报告中缺失的判据由 criteria_count / 建模校验处理。
        };
        let allowed = env_degradable.contains(id.as_str());
        match status {
            "auto-pass" => {
                if tier_rank(strength) < tier_rank(tier) && !allowed {
                    regressions.push(format!(
                        "{id}：基线档位 {tier}，报告为 auto-pass/{strength}（档位降级；若依赖可选环境请登记 env_degradable）"
                    ));
                }
            }
            "manual" if !allowed => {
                regressions.push(format!(
                    "{id}：基线档位 {tier}，报告为 manual（非 env_degradable 项不能退回人工）"
                ));
            }
            _ => {} // auto-fail / skipped / unknown 由其它断言处理。
        }
    }
    regressions
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn baseline_flags_downgrades_and_manual_but_honours_env_degradable() {
        let baseline = json!({
            "version": 1,
            "tiers": {
                "S-OK": "static",
                "R-OK": "runtime",
                "R-DOWN": "runtime",
                "S-DOWN": "static",
                "R-ENV": "runtime",
                "R-MANUAL-ENV": "runtime",
                "R-MANUAL-BAD": "runtime",
                "R-FAIL": "runtime",
                "M-ONE": "manual"
            },
            "env_degradable": ["R-ENV", "R-MANUAL-ENV"]
        });
        let report = json!({
            "criteria": [
                {"id": "S-OK", "status": "auto-pass", "strength": "static"},
                {"id": "R-OK", "status": "auto-pass", "strength": "runtime"},
                {"id": "R-DOWN", "status": "auto-pass", "strength": "static"},
                {"id": "S-DOWN", "status": "auto-pass", "strength": "existence"},
                {"id": "R-ENV", "status": "auto-pass", "strength": "static"},
                {"id": "R-MANUAL-ENV", "status": "manual", "strength": "none"},
                {"id": "R-MANUAL-BAD", "status": "manual", "strength": "none"},
                {"id": "R-FAIL", "status": "auto-fail", "strength": "runtime"},
                {"id": "M-ONE", "status": "manual", "strength": "none"}
            ]
        });
        let regressions = baseline_regressions(&report, &baseline);
        assert!(
            regressions.iter().any(|line| line.contains("R-DOWN")),
            "runtime→static downgrade must be caught: {regressions:?}"
        );
        assert!(
            regressions.iter().any(|line| line.contains("S-DOWN")),
            "static→existence downgrade must be caught: {regressions:?}"
        );
        assert!(
            regressions.iter().any(|line| line.contains("R-MANUAL-BAD")),
            "manual without env_degradable must be caught: {regressions:?}"
        );
        for allowed in ["S-OK", "R-OK", "R-ENV", "R-MANUAL-ENV", "R-FAIL", "M-ONE"] {
            assert!(
                !regressions.iter().any(|line| line.contains(allowed)),
                "{allowed} must not be reported: {regressions:?}"
            );
        }
        assert_eq!(regressions.len(), 3, "{regressions:?}");
        assert!(baseline_regressions(&report, &json!({})).len() == 1);
    }
}
