//! Pure admission / authorization rules (§5.1-5.4). No I/O.
//!
//! Mirrors the prototype's two layers: the deterministic Gate (lists, admission table, strengths, accept mode)
//! and the Policy version (rules + acceptMode + each Source's policy section; source connection and execution
//! settings stay out). `engine.rs` calls these functions and persists their results.

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::model::{canonical_json, sha256_hex, AcceptMode, Mandate, Strength};

/// One enabled/disabled evaluation rule (§5.1). `instructions` reach the Worker as part of its task text.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct Rule {
    pub id: String,
    pub title: String,
    pub when: String,
    pub instructions: String,
    pub enabled: bool,
}

impl Default for Rule {
    fn default() -> Self {
        Self {
            id: String::new(),
            title: String::new(),
            when: String::new(),
            instructions: String::new(),
            enabled: true,
        }
    }
}

/// One admission table's three cells (prototype 002 §Admission): listed-unaddressed, unlisted-addressed,
/// unlisted-unaddressed → `explicit` / `inferred` / `ignore`. Defaults: listed-unaddressed inferred, rest ignore.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default, rename_all = "camelCase")]
pub struct AdmissionTable {
    pub listed_unaddressed: String,
    pub unlisted_addressed: String,
    pub unlisted_unaddressed: String,
}

impl Default for AdmissionTable {
    fn default() -> Self {
        Self {
            listed_unaddressed: "inferred".into(),
            unlisted_addressed: "ignore".into(),
            unlisted_unaddressed: "ignore".into(),
        }
    }
}

impl AdmissionTable {
    pub fn cell(&self, listed: bool, addressed: bool) -> &str {
        match (listed, addressed) {
            (true, false) => &self.listed_unaddressed,
            (false, true) => &self.unlisted_addressed,
            (false, false) => &self.unlisted_unaddressed,
            // A listed person who addresses the agent is explicit by §5.2 rule 1; this cell is never consulted.
            (true, true) => "explicit",
        }
    }
}

/// Four receive scopes of a GitHub source (issues / pulls / comments / ci).
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct AdmissionTables {
    pub issues: AdmissionTable,
    pub pulls: AdmissionTable,
    pub comments: AdmissionTable,
    pub ci: AdmissionTable,
}

impl AdmissionTables {
    pub fn for_scope(&self, scope: &str) -> &AdmissionTable {
        match scope {
            "pulls" => &self.pulls,
            "comments" => &self.comments,
            "ci" => &self.ci,
            _ => &self.issues,
        }
    }
}

/// Optional "observe everything" switches (default off, prototype 006 §Management API).
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default, rename_all = "camelCase")]
pub struct ReceiveAll {
    pub issues: bool,
    pub pulls: bool,
    pub comments: bool,
    pub ci: bool,
}

impl ReceiveAll {
    pub fn any(&self) -> bool {
        self.issues || self.pulls || self.comments || self.ci
    }
    pub fn for_scope(&self, scope: &str) -> bool {
        match scope {
            "issues" => self.issues,
            "pulls" => self.pulls,
            "comments" => self.comments,
            "ci" => self.ci,
            _ => false,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct GithubPolicy {
    pub allowed: Vec<String>,
    pub bots: Vec<String>,
    pub admission: AdmissionTables,
    #[serde(rename = "receiveAll")]
    pub receive_all: ReceiveAll,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct LocalfilePolicy {
    pub allowed: Vec<String>,
    pub bots: Vec<String>,
    pub admission: AdmissionTable,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct PolicySources {
    pub github: GithubPolicy,
    pub localfile: LocalfilePolicy,
}

/// The `policy` section of `superagent.json`.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct PolicyConfig {
    pub rules: Vec<Rule>,
    pub sources: PolicySources,
}

impl PolicyConfig {
    pub fn enabled_rules(&self) -> Vec<&Rule> {
        self.rules
            .iter()
            .filter(|rule| rule.enabled && !rule.id.is_empty())
            .collect()
    }
    pub fn rule(&self, id: &str) -> Option<&Rule> {
        self.rules.iter().find(|rule| rule.id == id)
    }
}

/// Policy version = sha256 of canonical `{rules, acceptMode, sources[].policy}` (§5.1). Source connection
/// settings and executor settings are not part of it.
pub fn policy_version(policy: &PolicyConfig, accept_mode: AcceptMode) -> String {
    let snapshot = json!({
        "rules": policy.rules,
        "acceptMode": accept_mode.as_str(),
        "sources": policy.sources,
    });
    sha256_hex(canonical_json(&snapshot).as_bytes())
}

/// Input to the deterministic Gate (§5.2).
#[derive(Debug, Clone)]
pub struct GateInput<'a> {
    pub source_kind: &'a str,
    pub actor: &'a str,
    pub actor_kind: &'a str,
    pub addressed: bool,
    pub scope: &'a str,
    /// An existing Ticket's Thread this Trigger belongs to (follow-up rule 3).
    pub has_ticket_on_thread: bool,
    pub accept_mode: AcceptMode,
    pub policy: &'a PolicyConfig,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GateResult {
    pub strength: Strength,
    pub basis: &'static str,
    pub reason: String,
    pub scope_row: String,
}

fn listed(names: &[String], actor: &str) -> bool {
    names.iter().any(|name| name.eq_ignore_ascii_case(actor))
}

fn from_cell(cell: &str) -> Option<Strength> {
    match cell {
        "explicit" => Some(Strength::Explicit),
        "inferred" => Some(Strength::Inferred),
        _ => None,
    }
}

fn receive_all(policy: &PolicyConfig, source_kind: &str, scope: &str) -> bool {
    match source_kind {
        "github" => policy.sources.github.receive_all.for_scope(scope),
        _ => false,
    }
}

/// Deterministic first layer (§5.2 rules 1-6).
pub fn gate(input: &GateInput<'_>) -> GateResult {
    let (table, allowed, bots): (&AdmissionTable, &[String], &[String]) = if input.source_kind == "github" {
        (
            input.policy.sources.github.admission.for_scope(input.scope),
            &input.policy.sources.github.allowed,
            &input.policy.sources.github.bots,
        )
    } else {
        (
            &input.policy.sources.localfile.admission,
            &input.policy.sources.localfile.allowed,
            &input.policy.sources.localfile.bots,
        )
    };
    let scope_row = if input.source_kind == "github" {
        input.scope.to_string()
    } else {
        "localfile".to_string()
    };
    match input.actor_kind {
        "human" => {
            let is_listed = listed(allowed, input.actor);
            let cell = table.cell(is_listed, input.addressed);
            let value = if is_listed && input.addressed {
                Strength::Explicit
            } else if is_listed {
                from_cell(cell).unwrap_or(Strength::None)
            } else if input.has_ticket_on_thread {
                // Follow-up on an existing Ticket's Thread: default inferred, bypassing the table default
                // unless the cell explicitly grants explicit (prototype 002 §Strength, rule 3).
                if cell == "explicit" {
                    Strength::Explicit
                } else {
                    Strength::Inferred
                }
            } else {
                from_cell(cell).unwrap_or(Strength::None)
            };
            finish(value, input, scope_row, is_listed)
        }
        "bot" => {
            let is_listed = listed(bots, input.actor);
            let allowed_bot =
                is_listed && (input.addressed || receive_all(input.policy, input.source_kind, input.scope));
            let value = if allowed_bot {
                Strength::Inferred
            } else {
                Strength::None
            };
            finish(value, input, scope_row, is_listed)
        }
        "ci" => {
            // CI has no sender: only the third cell of the row can admit it (default ignore).
            let value = from_cell(&table.unlisted_unaddressed).unwrap_or(Strength::None);
            finish(value, input, scope_row, false)
        }
        _ => finish(Strength::None, input, scope_row, false),
    }
}

fn finish(strength: Strength, input: &GateInput<'_>, scope_row: String, is_listed: bool) -> GateResult {
    let (strength, reason) = match strength {
        Strength::None => (
            Strength::None,
            format!(
                "not admitted (actor={} kind={} addressed={} listed={} scope={})",
                input.actor, input.actor_kind, input.addressed, is_listed, input.scope
            ),
        ),
        Strength::Explicit => (
            Strength::Explicit,
            format!("explicit: actor {} is allowed and addressed", input.actor),
        ),
        Strength::Inferred => (
            Strength::Inferred,
            format!("inferred: actor {} qualified via {}", input.actor, scope_row),
        ),
    };
    let basis = match (input.actor_kind, strength, input.addressed) {
        ("human", Strength::Explicit, true) if is_listed => "addressed",
        ("human", _, _) if input.has_ticket_on_thread && !is_listed => "followup",
        ("bot", Strength::Inferred, _) => "bot",
        _ => "admission",
    };
    // acceptMode=off turns every inferred candidate into none; explicit still passes.
    let (final_strength, final_reason) =
        if matches!(strength, Strength::Inferred) && input.accept_mode == AcceptMode::Off {
            (
                Strength::None,
                format!("{reason}; suppressed because acceptMode is off"),
            )
        } else {
            (strength, reason)
        };
    GateResult {
        strength: final_strength,
        basis,
        reason: final_reason,
        scope_row,
    }
}

/// Rule keyword overlap: ASCII words >= 3 chars plus non-ASCII bigrams. Deterministic shortcut only (§5.3):
/// an inferred candidate that shares no keyword with any enabled rule is ignored without a model call.
fn keywords(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut current = String::new();
    let push_word = |word: &str, out: &mut Vec<String>| {
        if word.chars().count() >= 3 {
            out.push(word.to_ascii_lowercase());
        }
    };
    for ch in text.chars() {
        if ch.is_ascii_alphanumeric() {
            current.push(ch);
        } else {
            push_word(&current, &mut out);
            current.clear();
        }
    }
    push_word(&current, &mut out);
    let chars: Vec<char> = text.chars().filter(|ch| !ch.is_ascii()).collect();
    for pair in chars.windows(2) {
        if pair[0] != pair[1] {
            out.push(pair.iter().collect());
        }
    }
    out
}

fn rule_text(rule: &Rule) -> String {
    format!("{} {} {} {}", rule.id, rule.title, rule.when, rule.instructions)
}

/// Enabled rules whose text has keyword overlap with `body`.
pub fn prefilter_rules<'a>(policy: &'a PolicyConfig, body: &str) -> Vec<&'a Rule> {
    let body_words = keywords(body);
    if body_words.is_empty() {
        return Vec::new();
    }
    policy
        .enabled_rules()
        .into_iter()
        .filter(|rule| keywords(&rule_text(rule)).iter().any(|word| body_words.contains(word)))
        .collect()
}

/// Revalidation before resuming an ended (not person-stopped) Ticket (prototype 002 §Revalidation before resume).
#[derive(Debug, Clone)]
pub struct RevalidateInput<'a> {
    pub mandate: &'a Mandate,
    pub source_enabled: bool,
    pub policy: &'a PolicyConfig,
    pub accept_mode: AcceptMode,
    /// Gate recomputed for this message (used for admission/bot based mandates).
    pub current: &'a GateResult,
    pub actor_kind: &'a str,
}

pub fn revalidate(input: &RevalidateInput<'_>) -> Result<(), String> {
    if !input.source_enabled {
        return Err("source is not listening to this Thread any more".to_string());
    }
    if input.actor_kind != "human" {
        return Err("only a person's message can resume an ended Ticket".to_string());
    }
    if input.mandate.strength == Strength::Explicit && input.mandate.basis == "addressed" {
        return Ok(());
    }
    if input.mandate.basis == "followup" {
        return Ok(());
    }
    match input.mandate.strength {
        Strength::Explicit => {
            if input.current.strength == Strength::Explicit {
                Ok(())
            } else {
                Err("the admission basis no longer grants explicit".to_string())
            }
        }
        Strength::Inferred => {
            if input.accept_mode != AcceptMode::Auto {
                return Err("acceptMode is not auto".to_string());
            }
            if matches!(input.mandate.basis.as_str(), "admission" | "bot") && input.current.strength == Strength::None {
                return Err("the admission/bot basis no longer qualifies".to_string());
            }
            for id in &input.mandate.rules {
                match input.policy.rule(id) {
                    Some(rule) if rule.enabled => {}
                    Some(_) => return Err(format!("rule {id} is disabled")),
                    None => return Err(format!("rule {id} no longer exists")),
                }
            }
            if input.mandate.rules.is_empty() {
                return Err("the mandate has no matched rule to resume under".to_string());
            }
            Ok(())
        }
        Strength::None => Err("the mandate has no strength".to_string()),
    }
}

/// The `Value` snapshot stored in `policy_versions.snapshot` for audit queries.
pub fn policy_snapshot(policy: &PolicyConfig, accept_mode: AcceptMode) -> Value {
    json!({"rules": policy.rules, "acceptMode": accept_mode.as_str(), "sources": policy.sources})
}

#[cfg(test)]
mod tests {
    use super::*;

    fn policy() -> PolicyConfig {
        let mut p = PolicyConfig::default();
        p.sources.github.allowed = vec!["Alice".into()];
        p.sources.github.bots = vec!["dependabot[bot]".into()];
        p.sources.localfile.allowed = vec!["youngwa".into()];
        p
    }

    fn gate_human(
        p: &PolicyConfig,
        actor: &str,
        addressed: bool,
        scope: &str,
        followup: bool,
        mode: AcceptMode,
    ) -> GateResult {
        gate(&GateInput {
            source_kind: "github",
            actor,
            actor_kind: "human",
            addressed,
            scope,
            has_ticket_on_thread: followup,
            accept_mode: mode,
            policy: p,
        })
    }

    #[test]
    fn listed_and_unlisted_strengths_follow_section_5_2() {
        let p = policy();
        let explicit = gate_human(&p, "alice", true, "comments", false, AcceptMode::Observe);
        assert_eq!(explicit.strength, Strength::Explicit);
        assert_eq!(explicit.basis, "addressed");
        let listed_plain = gate_human(&p, "alice", false, "comments", false, AcceptMode::Observe);
        assert_eq!(listed_plain.strength, Strength::Inferred);
        let unlisted = gate_human(&p, "mallory", true, "comments", false, AcceptMode::Auto);
        assert_eq!(unlisted.strength, Strength::None);
        let followup = gate_human(&p, "mallory", true, "comments", true, AcceptMode::Auto);
        assert_eq!(followup.strength, Strength::Inferred);
        assert_eq!(followup.basis, "followup");
        let followup_off = gate_human(&p, "mallory", false, "comments", true, AcceptMode::Off);
        assert_eq!(followup_off.strength, Strength::None);
        // Explicit survives acceptMode=off.
        let explicit_off = gate_human(&p, "alice", true, "comments", false, AcceptMode::Off);
        assert_eq!(explicit_off.strength, Strength::Explicit);
    }

    #[test]
    fn admission_table_overrides_defaults() {
        let mut p = policy();
        p.sources.github.admission.comments.unlisted_addressed = "explicit".into();
        p.sources.github.admission.comments.listed_unaddressed = "ignore".into();
        let explicit = gate_human(&p, "mallory", true, "comments", false, AcceptMode::Observe);
        assert_eq!(explicit.strength, Strength::Explicit);
        let listed = gate_human(&p, "alice", false, "comments", false, AcceptMode::Observe);
        assert_eq!(listed.strength, Strength::None);
        // Unknown table values fall back to none.
        p.sources.github.admission.comments.unlisted_addressed = "weird".into();
        assert_eq!(
            gate_human(&p, "mallory", true, "comments", false, AcceptMode::Observe).strength,
            Strength::None
        );
    }

    #[test]
    fn bots_and_ci_follow_their_rows() {
        let p = policy();
        let bot = gate(&GateInput {
            source_kind: "github",
            actor: "dependabot[bot]",
            actor_kind: "bot",
            addressed: true,
            scope: "comments",
            has_ticket_on_thread: false,
            accept_mode: AcceptMode::Auto,
            policy: &p,
        });
        assert_eq!(bot.strength, Strength::Inferred);
        assert_eq!(bot.basis, "bot");
        let unknown_bot = gate(&GateInput {
            source_kind: "github",
            actor: "other[bot]",
            actor_kind: "bot",
            addressed: true,
            scope: "comments",
            has_ticket_on_thread: false,
            accept_mode: AcceptMode::Auto,
            policy: &p,
        });
        assert_eq!(unknown_bot.strength, Strength::None);
        // Listed bot that neither @s nor is in a receive-all scope is not inferred.
        let quiet_bot = gate(&GateInput {
            source_kind: "github",
            actor: "dependabot[bot]",
            actor_kind: "bot",
            addressed: false,
            scope: "comments",
            has_ticket_on_thread: false,
            accept_mode: AcceptMode::Auto,
            policy: &p,
        });
        assert_eq!(quiet_bot.strength, Strength::None);
        let ci = gate(&GateInput {
            source_kind: "github",
            actor: "",
            actor_kind: "ci",
            addressed: false,
            scope: "ci",
            has_ticket_on_thread: false,
            accept_mode: AcceptMode::Auto,
            policy: &p,
        });
        assert_eq!(ci.strength, Strength::None);
        let mut admit_ci = policy();
        admit_ci.sources.github.admission.ci.unlisted_unaddressed = "inferred".into();
        let ci2 = gate(&GateInput {
            source_kind: "github",
            actor: "",
            actor_kind: "ci",
            addressed: false,
            scope: "ci",
            has_ticket_on_thread: false,
            accept_mode: AcceptMode::Auto,
            policy: &admit_ci,
        });
        assert_eq!(ci2.strength, Strength::Inferred);
    }

    #[test]
    fn receive_all_makes_listed_bots_qualify() {
        let mut p = policy();
        p.sources.github.receive_all.comments = true;
        let quiet_bot = gate(&GateInput {
            source_kind: "github",
            actor: "dependabot[bot]",
            actor_kind: "bot",
            addressed: false,
            scope: "comments",
            has_ticket_on_thread: false,
            accept_mode: AcceptMode::Auto,
            policy: &p,
        });
        assert_eq!(quiet_bot.strength, Strength::Inferred);
    }

    #[test]
    fn policy_version_covers_policy_and_accept_mode_only() {
        let p = policy();
        let v1 = policy_version(&p, AcceptMode::Observe);
        let mut connection_changed = p.clone();
        connection_changed.sources.github.allowed[0] = "bob".into();
        assert_ne!(policy_version(&connection_changed, AcceptMode::Observe), v1);
        let mut rules_changed = p.clone();
        rules_changed.rules.push(Rule {
            id: "fix".into(),
            title: "t".into(),
            when: "w".into(),
            instructions: "".into(),
            enabled: true,
        });
        assert_ne!(policy_version(&rules_changed, AcceptMode::Observe), v1);
        assert_ne!(policy_version(&p, AcceptMode::Auto), v1);
        assert_eq!(policy_version(&p, AcceptMode::Observe), v1);
    }

    #[test]
    fn rule_prefilter_needs_a_shared_keyword() {
        let mut p = policy();
        p.rules = vec![Rule {
            id: "fix-issue".into(),
            title: "修 Issue / 小改动".into(),
            when: "Issue 请求修 bug、改文案、补测试".into(),
            instructions: "先复现，只改最小范围".into(),
            enabled: true,
        }];
        assert!(!prefilter_rules(&p, "hello there, how is the weather").contains(&&p.rules[0]));
        assert!(prefilter_rules(&p, "请帮我修复一个 bug 并补测试").contains(&&p.rules[0]));
        p.rules[0].enabled = false;
        assert!(prefilter_rules(&p, "请帮我修复一个 bug 并补测试").is_empty());
    }

    #[test]
    fn revalidation_enforces_basis_rules() {
        let mut p = policy();
        p.rules = vec![Rule {
            id: "r1".into(),
            title: "t".into(),
            when: "w".into(),
            instructions: "".into(),
            enabled: true,
        }];
        let mandate = Mandate {
            policy_version: "v".into(),
            strength: Strength::Inferred,
            scope: vec![],
            rules: vec!["r1".into()],
            sender: "alice".into(),
            source: "github".into(),
            scope_row: "comments".into(),
            basis: "admission".into(),
        };
        let ok_gate = GateResult {
            strength: Strength::Inferred,
            basis: "admission",
            reason: String::new(),
            scope_row: "comments".into(),
        };
        let none_gate = GateResult {
            strength: Strength::None,
            ..ok_gate.clone()
        };
        let base = RevalidateInput {
            mandate: &mandate,
            source_enabled: true,
            policy: &p,
            accept_mode: AcceptMode::Auto,
            current: &ok_gate,
            actor_kind: "human",
        };
        assert!(revalidate(&base).is_ok());
        assert!(revalidate(&RevalidateInput {
            accept_mode: AcceptMode::Observe,
            ..base.clone()
        })
        .is_err());
        assert!(revalidate(&RevalidateInput {
            source_enabled: false,
            ..base.clone()
        })
        .is_err());
        assert!(revalidate(&RevalidateInput {
            actor_kind: "bot",
            ..base.clone()
        })
        .is_err());
        assert!(revalidate(&RevalidateInput {
            current: &none_gate,
            ..base.clone()
        })
        .is_err());
        let mut disabled_policy = p.clone();
        disabled_policy.rules[0].enabled = false;
        let disabled_base = RevalidateInput {
            mandate: &mandate,
            source_enabled: true,
            policy: &disabled_policy,
            accept_mode: AcceptMode::Auto,
            current: &ok_gate,
            actor_kind: "human",
        };
        assert!(revalidate(&disabled_base).is_err());
        let explicit = Mandate {
            strength: Strength::Explicit,
            basis: "addressed".into(),
            rules: vec![],
            ..mandate.clone()
        };
        assert!(revalidate(&RevalidateInput {
            mandate: &explicit,
            source_enabled: true,
            policy: &p,
            accept_mode: AcceptMode::Off,
            current: &none_gate,
            actor_kind: "human"
        })
        .is_ok());
    }
}
