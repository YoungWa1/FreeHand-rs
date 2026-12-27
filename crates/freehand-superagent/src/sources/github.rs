//! `github` Source (§4.2/§4.3): polls with the `gh` CLI under an isolated `GH_CONFIG_DIR=<state>/gh`.
//!
//! Polls the bot account's notifications, subscribed Threads (comments / reviews / PR state) and optionally the
//! receive-all switches. Every Trigger id is derived from GitHub's native id, so re-polling and restarts never
//! duplicate a Ticket. Tokens live only in `gh`'s own configuration; nothing here writes one to the database/log.

use std::path::PathBuf;

use serde_json::{json, Value};

use crate::model::*;

use super::github_util::{login_of, url_encode, user_is_bot, GhError, GhErrorKind, NOTIFICATION_REASONS};
pub(crate) use super::github_util::{mentions, parse_iso8601, parse_thread_key, repo_from_api_url, run_gh};
use super::{PollError, PollReport, SendCtx, SendOutcome, Source, SourceCtx, SourceEnv};

pub struct GithubSource {
    cli: String,
    repository: String,
    gh_dir: PathBuf,
}

impl GithubSource {
    pub fn new(env: &SourceEnv) -> GithubSource {
        let cfg = env.cfg();
        let cfg = &cfg.sources.github;
        GithubSource {
            cli: if cfg.cli.trim().is_empty() {
                "gh".to_string()
            } else {
                cfg.cli.clone()
            },
            repository: cfg.repository.trim().to_string(),
            gh_dir: env.gh_config_dir(),
        }
    }

    fn api(&self, args: &[&str], stdin_text: Option<&str>, now: f64) -> Result<String, GhError> {
        let mut full: Vec<String> = Vec::with_capacity(args.len() + 1);
        full.push("api".to_string());
        full.extend(args.iter().map(|arg| arg.to_string()));
        run_gh(&self.cli, &self.gh_dir, &full, stdin_text, now)
    }

    fn api_json(&self, endpoint: &str, now: f64) -> Result<Value, GhError> {
        let text = self.api(&[endpoint], None, now)?;
        serde_json::from_str(&text)
            .map_err(|error| GhError::other(format!("gh api {endpoint}: invalid JSON ({error})")))
    }

    /// The logged-in login name, cached in `sources.state.login`.
    fn login(&self, state: &mut Value, now: f64) -> Result<String, GhError> {
        if let Some(login) = state
            .get("login")
            .and_then(Value::as_str)
            .filter(|text| !text.is_empty())
        {
            return Ok(login.to_string());
        }
        let value = self.api_json("user", now)?;
        let login = value
            .get("login")
            .and_then(Value::as_str)
            .filter(|text| !text.is_empty())
            .map(str::to_string)
            .ok_or_else(|| GhError::other("gh api user returned no login"))?;
        if !state.is_object() {
            *state = json!({});
        }
        state["login"] = json!(login);
        Ok(login)
    }

    /// Count a source-level failure and turn it into a PollError (rate limit keeps its reset time).
    fn fail(&self, cx: &mut SourceCtx<'_>, error: GhError, now: f64) -> PollError {
        if !cx.state.is_object() {
            cx.state = json!({});
        }
        let failures = cx.state.get("failures").and_then(Value::as_u64).unwrap_or(0) + 1;
        cx.state["failures"] = json!(failures);
        if let GhErrorKind::RateLimited { until } = error.kind {
            cx.state["rate_limit_until"] = json!(until);
        }
        if failures >= 3 {
            cx.set_health("github", "error", &error.message);
        }
        error.to_poll_error(now)
    }
}

impl GithubSource {
    /// Map one notification into its immutable Trigger(s): the newest comment when one triggered it, else the
    /// issue/PR body, else (for `ci_activity`) a CI-scope Trigger.
    fn notification_triggers(&self, item: &Value, login: &str, now: f64) -> Result<Vec<Trigger>, GhError> {
        let reason = item.get("reason").and_then(Value::as_str).unwrap_or("");
        if !NOTIFICATION_REASONS.contains(&reason) {
            return Ok(Vec::new());
        }
        let id = item.get("id").and_then(Value::as_str).unwrap_or("").to_string();
        let updated_at = item.get("updated_at").and_then(Value::as_str).unwrap_or("").to_string();
        let subject = item.get("subject").cloned().unwrap_or_else(|| json!({}));
        let subject_url = subject.get("url").and_then(Value::as_str).unwrap_or("");
        let repo = item
            .get("repository")
            .and_then(|repository| repository.get("full_name"))
            .and_then(Value::as_str)
            .map(str::to_string)
            .or_else(|| repo_from_api_url(subject_url))
            .unwrap_or_else(|| self.repository.clone());
        let number = subject_url
            .rsplit('/')
            .next()
            .filter(|part| part.chars().all(|ch| ch.is_ascii_digit()))
            .unwrap_or("0")
            .to_string();
        let thread_key = format!("github:{repo}#{number}");
        if reason == "ci_activity" {
            let trigger = Trigger {
                id: format!("github:notif-ci:{id}:{updated_at}"),
                source_id: "github".into(),
                thread_keys: vec![thread_key],
                kind: "ci".into(),
                actor: String::new(),
                actor_kind: "ci".into(),
                addressed: false,
                body: format!("CI activity on {repo}#{number} ({reason})"),
                raw: json!({"repo": repo, "number": number, "scope": "ci", "title": subject.get("title").cloned().unwrap_or(Value::Null)}),
                at: parse_iso8601(&updated_at).unwrap_or(now),
                received_at: now,
                disposition: "new".into(),
            };
            return Ok(vec![trigger]);
        }
        let issue = self.api_json(&format!("repos/{repo}/issues/{number}"), now)?;
        let title = issue.get("title").and_then(Value::as_str).unwrap_or("").to_string();
        let issue_body = issue.get("body").and_then(Value::as_str).unwrap_or("").to_string();
        let issue_url = issue.get("html_url").and_then(Value::as_str).unwrap_or("").to_string();
        let issue_author = login_of(issue.get("user").unwrap_or(&Value::Null));
        let issue_type = issue
            .get("user")
            .and_then(|user| user.get("type"))
            .and_then(Value::as_str)
            .unwrap_or("User");
        let is_pull =
            subject.get("type").and_then(Value::as_str) == Some("PullRequest") || issue.get("pull_request").is_some();
        let scope = if is_pull { "pulls" } else { "issues" };
        let addressed_base = matches!(reason, "mention" | "assign" | "review_requested")
            || mentions(&format!("{title}\n{issue_body}"), login);
        // Prefer the newest comment that triggered the notification (newer than updated_at - 2 min).
        let comments = self
            .api_json(&format!("repos/{repo}/issues/{number}/comments?per_page=30"), now)
            .unwrap_or(Value::Null);
        if let Some(comment) = comments.as_array().and_then(|items| items.last()) {
            let author = login_of(comment.get("user").unwrap_or(&Value::Null));
            let created = comment.get("created_at").and_then(Value::as_str).unwrap_or("");
            let fresh = parse_iso8601(&updated_at)
                .map(|updated| parse_iso8601(created).map(|at| at >= updated - 120.0).unwrap_or(true))
                .unwrap_or(true);
            if author != login && fresh {
                let kind = if user_is_bot(
                    &author,
                    comment
                        .get("user")
                        .and_then(|user| user.get("type"))
                        .and_then(Value::as_str)
                        .unwrap_or(""),
                ) {
                    "bot"
                } else {
                    "human"
                };
                let body = comment.get("body").and_then(Value::as_str).unwrap_or("").to_string();
                return Ok(vec![Trigger {
                    id: format!(
                        "github:comment:{}",
                        comment.get("id").and_then(Value::as_u64).unwrap_or(0)
                    ),
                    source_id: "github".into(),
                    thread_keys: vec![thread_key],
                    kind: "comment".into(),
                    actor: author,
                    actor_kind: kind.into(),
                    addressed: reason == "mention" || mentions(&body, login) || mentions(&title, login),
                    body: truncate_utf8(&body, RAW_MAX_BYTES),
                    raw: json!({"title": title, "repo": repo, "number": number, "url": comment.get("html_url").cloned().unwrap_or(Value::Null), "scope": "comments"}),
                    at: parse_iso8601(created).unwrap_or(now),
                    received_at: now,
                    disposition: "new".into(),
                }]);
            }
        }
        let actor_kind = if user_is_bot(&issue_author, issue_type) {
            "bot"
        } else {
            "human"
        };
        Ok(vec![Trigger {
            id: format!("github:issue:{}", issue.get("id").and_then(Value::as_u64).unwrap_or(0)),
            source_id: "github".into(),
            thread_keys: vec![thread_key],
            kind: if is_pull { "pull".into() } else { "issue".into() },
            actor: issue_author,
            actor_kind: actor_kind.into(),
            addressed: addressed_base,
            body: truncate_utf8(&issue_body, RAW_MAX_BYTES),
            raw: json!({"title": title, "repo": repo, "number": number, "url": issue_url, "scope": scope}),
            at: parse_iso8601(issue.get("created_at").and_then(Value::as_str).unwrap_or("")).unwrap_or(now),
            received_at: now,
            disposition: "new".into(),
        }])
    }
}

impl GithubSource {
    /// Poll one subscribed Thread from its stored cursors: comments, PR reviews and the PR state transition.
    fn poll_thread(
        &self,
        entry: &Value,
        thread_key: &str,
        login: &str,
        now: f64,
    ) -> Result<(Vec<Trigger>, Value), GhError> {
        let Some((repo, number)) = parse_thread_key(thread_key) else {
            return Err(GhError::other(format!("not a github thread key: {thread_key}")));
        };
        let mut entry = if entry.is_object() { entry.clone() } else { json!({}) };
        let issue = self.api_json(&format!("repos/{repo}/issues/{number}"), now)?;
        let title = issue.get("title").and_then(Value::as_str).unwrap_or("").to_string();
        let html_url = issue.get("html_url").and_then(Value::as_str).unwrap_or("").to_string();
        let is_pr = issue.get("pull_request").is_some();
        let mut triggers: Vec<Trigger> = Vec::new();
        let since = entry
            .get("comments_since")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let endpoint = format!(
            "repos/{repo}/issues/{number}/comments?per_page=100{}",
            if since.is_empty() {
                String::new()
            } else {
                format!("&since={}", url_encode(&since))
            }
        );
        if let Ok(Value::Array(items)) = self.api_json(&endpoint, now) {
            let mut max_since = since.clone();
            for comment in items {
                let created = comment
                    .get("created_at")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                if !since.is_empty() && created.as_str() <= since.as_str() {
                    continue;
                }
                if created > max_since {
                    max_since = created.clone();
                }
                let author = login_of(comment.get("user").unwrap_or(&Value::Null));
                if author.is_empty() || author == login {
                    continue;
                }
                let user_type = comment
                    .get("user")
                    .and_then(|user| user.get("type"))
                    .and_then(Value::as_str)
                    .unwrap_or("");
                let body = comment.get("body").and_then(Value::as_str).unwrap_or("").to_string();
                triggers.push(Trigger {
                    id: format!("github:comment:{}", comment.get("id").and_then(Value::as_u64).unwrap_or(0)),
                    source_id: "github".into(),
                    thread_keys: vec![thread_key.to_string()],
                    kind: "comment".into(),
                    actor: author.clone(),
                    actor_kind: if user_is_bot(&author, user_type) { "bot" } else { "human" }.into(),
                    addressed: mentions(&body, login),
                    body: truncate_utf8(&body, RAW_MAX_BYTES),
                    raw: json!({"title": title, "repo": repo, "number": number, "url": comment.get("html_url").cloned().unwrap_or(Value::Null), "scope": "comments"}),
                    at: parse_iso8601(&created).unwrap_or(now),
                    received_at: now,
                    disposition: "new".into(),
                });
            }
            if !max_since.is_empty() {
                entry["comments_since"] = json!(max_since);
            }
        }
        if is_pr {
            let review_since = entry
                .get("review_since")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let endpoint = format!("repos/{repo}/pulls/{number}/reviews?per_page=100");
            if let Ok(Value::Array(items)) = self.api_json(&endpoint, now) {
                let mut max_since = review_since.clone();
                for review in items {
                    let submitted = review
                        .get("submitted_at")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string();
                    if submitted.is_empty() || (!review_since.is_empty() && submitted.as_str() <= review_since.as_str())
                    {
                        continue;
                    }
                    if submitted > max_since {
                        max_since = submitted.clone();
                    }
                    let author = login_of(review.get("user").unwrap_or(&Value::Null));
                    if author.is_empty() || author == login {
                        continue;
                    }
                    let body = review
                        .get("body")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .trim()
                        .to_string();
                    let state = review.get("state").and_then(Value::as_str).unwrap_or("COMMENTED");
                    let text = if body.is_empty() {
                        format!("PR review state: {state}")
                    } else {
                        body
                    };
                    triggers.push(Trigger {
                        id: format!("github:review:{}", review.get("id").and_then(Value::as_u64).unwrap_or(0)),
                        source_id: "github".into(),
                        thread_keys: vec![thread_key.to_string()],
                        kind: "review".into(),
                        actor: author.clone(),
                        actor_kind: if user_is_bot(&author, review.get("user").and_then(|user| user.get("type")).and_then(Value::as_str).unwrap_or("")) { "bot" } else { "human" }.into(),
                        addressed: mentions(&text, login),
                        body: truncate_utf8(&text, RAW_MAX_BYTES),
                        raw: json!({"title": title, "repo": repo, "number": number, "url": review.get("html_url").cloned().unwrap_or(Value::Null), "scope": "comments"}),
                        at: parse_iso8601(&submitted).unwrap_or(now),
                        received_at: now,
                        disposition: "new".into(),
                    });
                }
                if !max_since.is_empty() {
                    entry["review_since"] = json!(max_since);
                }
            }
            let merged = issue
                .get("pull_request")
                .and_then(|pull| pull.get("merged_at"))
                .and_then(Value::as_str)
                .is_some();
            let state_text = if merged {
                "merged".to_string()
            } else {
                issue.get("state").and_then(Value::as_str).unwrap_or("").to_string()
            };
            let previous = entry.get("pr_state").and_then(Value::as_str).unwrap_or("").to_string();
            if !state_text.is_empty() && !previous.is_empty() && previous != state_text {
                let updated = issue.get("updated_at").and_then(Value::as_str).unwrap_or("");
                triggers.push(Trigger {
                    id: format!("github:pr-state:{number}:{state_text}:{updated}"),
                    source_id: "github".into(),
                    thread_keys: vec![thread_key.to_string()],
                    kind: "ci".into(),
                    actor: String::new(),
                    actor_kind: "ci".into(),
                    addressed: false,
                    body: format!("PR {repo}#{number} state changed {previous} -> {state_text}"),
                    raw: json!({"title": title, "repo": repo, "number": number, "url": html_url, "scope": "ci"}),
                    at: parse_iso8601(updated).unwrap_or(now),
                    received_at: now,
                    disposition: "new".into(),
                });
            }
            if !state_text.is_empty() {
                entry["pr_state"] = json!(state_text);
            }
        }
        entry["title"] = json!(title);
        entry["url"] = json!(html_url);
        entry["failures"] = json!(0);
        entry["last_error"] = Value::Null;
        Ok((triggers, entry))
    }
}

impl GithubSource {
    fn advance_since(state: &mut Value, key: &str, candidate: &str) {
        if candidate.is_empty() {
            return;
        }
        let current = state.get(key).and_then(Value::as_str).unwrap_or("").to_string();
        if candidate > current.as_str() {
            state[key] = json!(candidate);
        }
    }

    /// The optional "observe everything" switches (`receiveAll`, default off, §4.2/§4.3).
    fn receive_all(
        &self,
        state: &mut Value,
        login: &str,
        now: f64,
        flags: &crate::policy::ReceiveAll,
    ) -> Result<Vec<Trigger>, GhError> {
        let repo = self.repository.clone();
        if repo.is_empty() {
            return Ok(Vec::new());
        }
        if !state.is_object() {
            *state = json!({});
        }
        let mut out: Vec<Trigger> = Vec::new();
        if flags.issues || flags.pulls {
            let since = state
                .get("observe_issues_since")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let endpoint = format!(
                "repos/{repo}/issues?state=all&sort=updated&direction=desc&per_page=30{}",
                if since.is_empty() {
                    String::new()
                } else {
                    format!("&since={}", url_encode(&since))
                }
            );
            if let Value::Array(items) = self.api_json(&endpoint, now)? {
                for item in items {
                    let is_pr = item.get("pull_request").is_some();
                    if (is_pr && !flags.pulls) || (!is_pr && !flags.issues) {
                        continue;
                    }
                    let updated = item.get("updated_at").and_then(Value::as_str).unwrap_or("").to_string();
                    Self::advance_since(state, "observe_issues_since", &updated);
                    let created = item.get("created_at").and_then(Value::as_str).unwrap_or("").to_string();
                    if !since.is_empty() && created.as_str() <= since.as_str() {
                        continue;
                    }
                    let actor = login_of(item.get("user").unwrap_or(&Value::Null));
                    if actor == login {
                        continue;
                    }
                    let user_type = item
                        .get("user")
                        .and_then(|user| user.get("type"))
                        .and_then(Value::as_str)
                        .unwrap_or("");
                    let number = item.get("number").and_then(Value::as_u64).unwrap_or(0).to_string();
                    let title = item.get("title").and_then(Value::as_str).unwrap_or("").to_string();
                    let body = item.get("body").and_then(Value::as_str).unwrap_or("").to_string();
                    out.push(Trigger {
                            id: format!("github:issue:{}", item.get("id").and_then(Value::as_u64).unwrap_or(0)),
                            source_id: "github".into(),
                            thread_keys: vec![format!("github:{repo}#{number}")],
                            kind: if is_pr { "pull".into() } else { "issue".into() },
                            actor: actor.clone(),
                            actor_kind: if user_is_bot(&actor, user_type) { "bot" } else { "human" }.into(),
                            addressed: mentions(&format!("{title}\n{body}"), login),
                            body: truncate_utf8(&body, RAW_MAX_BYTES),
                            raw: json!({"title": title, "repo": repo, "number": number, "url": item.get("html_url").cloned().unwrap_or(Value::Null), "scope": if is_pr { "pulls" } else { "issues" }}),
                            at: parse_iso8601(&created).unwrap_or(now),
                            received_at: now,
                            disposition: "new".into(),
                        });
                }
            }
        }
        if flags.comments {
            let since = state
                .get("observe_comments_since")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let endpoint = format!(
                "repos/{repo}/issues/comments?per_page=50&sort=updated&direction=desc{}",
                if since.is_empty() {
                    String::new()
                } else {
                    format!("&since={}", url_encode(&since))
                }
            );
            if let Value::Array(items) = self.api_json(&endpoint, now)? {
                for item in items {
                    let updated = item.get("updated_at").and_then(Value::as_str).unwrap_or("").to_string();
                    Self::advance_since(state, "observe_comments_since", &updated);
                    let created = item.get("created_at").and_then(Value::as_str).unwrap_or("").to_string();
                    if !since.is_empty() && created.as_str() <= since.as_str() {
                        continue;
                    }
                    let actor = login_of(item.get("user").unwrap_or(&Value::Null));
                    if actor == login {
                        continue;
                    }
                    let user_type = item
                        .get("user")
                        .and_then(|user| user.get("type"))
                        .and_then(Value::as_str)
                        .unwrap_or("");
                    let issue_url = item.get("issue_url").and_then(Value::as_str).unwrap_or("");
                    let number = issue_url
                        .rsplit('/')
                        .next()
                        .filter(|part| part.chars().all(|ch| ch.is_ascii_digit()))
                        .unwrap_or("0")
                        .to_string();
                    let body = item.get("body").and_then(Value::as_str).unwrap_or("").to_string();
                    out.push(Trigger {
                            id: format!("github:comment:{}", item.get("id").and_then(Value::as_u64).unwrap_or(0)),
                            source_id: "github".into(),
                            thread_keys: vec![format!("github:{repo}#{number}")],
                            kind: "comment".into(),
                            actor: actor.clone(),
                            actor_kind: if user_is_bot(&actor, user_type) { "bot" } else { "human" }.into(),
                            addressed: mentions(&body, login),
                            body: truncate_utf8(&body, RAW_MAX_BYTES),
                            raw: json!({"repo": repo, "number": number, "url": item.get("html_url").cloned().unwrap_or(Value::Null), "scope": "comments"}),
                            at: parse_iso8601(&created).unwrap_or(now),
                            received_at: now,
                            disposition: "new".into(),
                        });
                }
            }
        }
        if flags.ci {
            let since = state
                .get("observe_ci_since")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let value = self.api_json(&format!("repos/{repo}/actions/runs?per_page=20"), now)?;
            if let Some(items) = value.get("workflow_runs").and_then(Value::as_array) {
                for run in items {
                    let created = run.get("created_at").and_then(Value::as_str).unwrap_or("").to_string();
                    Self::advance_since(state, "observe_ci_since", &created);
                    if !since.is_empty() && created.as_str() <= since.as_str() {
                        continue;
                    }
                    let number = run
                        .get("pull_requests")
                        .and_then(Value::as_array)
                        .and_then(|pulls| pulls.first())
                        .and_then(|pull| pull.get("number"))
                        .and_then(Value::as_u64)
                        .unwrap_or(0)
                        .to_string();
                    let name = run
                        .get("name")
                        .and_then(Value::as_str)
                        .unwrap_or("workflow")
                        .to_string();
                    let run_number = run.get("run_number").and_then(Value::as_u64).unwrap_or(0);
                    let status = run.get("status").and_then(Value::as_str).unwrap_or("");
                    let conclusion = run.get("conclusion").and_then(Value::as_str).unwrap_or("none");
                    let branch = run.get("head_branch").and_then(Value::as_str).unwrap_or("");
                    out.push(Trigger {
                        id: format!("github:ci:{}", run.get("id").and_then(Value::as_u64).unwrap_or(0)),
                        source_id: "github".into(),
                        thread_keys: vec![format!("github:{repo}#{number}")],
                        kind: "ci".into(),
                        actor: String::new(),
                        actor_kind: "ci".into(),
                        addressed: false,
                        body: format!("CI {name} #{run_number} on {branch}: status={status} conclusion={conclusion}"),
                        raw: json!({"title": name, "repo": repo, "number": number, "scope": "ci"}),
                        at: parse_iso8601(&created).unwrap_or(now),
                        received_at: now,
                        disposition: "new".into(),
                    });
                }
            }
        }
        Ok(out)
    }
}

fn set_thread_entry(state: &mut Value, key: &str, entry: Value) {
    if !state.is_object() {
        *state = json!({});
    }
    if !state.get("threads").map(Value::is_object).unwrap_or(false) {
        state["threads"] = json!({});
    }
    if let Some(map) = state.get_mut("threads").and_then(Value::as_object_mut) {
        map.insert(key.to_string(), entry);
    }
}

fn set_thread_failure(state: &mut Value, key: &str, failures: u64, message: &str) {
    if !state.is_object() {
        *state = json!({});
    }
    if !state.get("threads").map(Value::is_object).unwrap_or(false) {
        state["threads"] = json!({});
    }
    if let Some(map) = state.get_mut("threads").and_then(Value::as_object_mut) {
        let entry = map.entry(key.to_string()).or_insert_with(|| json!({}));
        if !entry.is_object() {
            *entry = json!({});
        }
        entry["failures"] = json!(failures);
        entry["last_error"] = json!(message);
    }
}

impl Source for GithubSource {
    fn kind(&self) -> &'static str {
        "github"
    }

    fn validate(&self, config: &Value) -> Result<(), Vec<String>> {
        let mut problems = Vec::new();
        let repo = config.get("repository").and_then(Value::as_str).unwrap_or("");
        let parts: Vec<&str> = repo.split('/').collect();
        if parts.len() != 2 || parts.iter().any(|part| part.is_empty()) {
            problems.push("repository must be owner/name".to_string());
        }
        let cli = config.get("cli").and_then(Value::as_str).unwrap_or("gh");
        if cli.trim().is_empty() {
            problems.push("cli is empty".to_string());
        }
        if problems.is_empty() {
            Ok(())
        } else {
            Err(problems)
        }
    }

    fn poll(&mut self, cx: &mut SourceCtx<'_>) -> Result<PollReport, PollError> {
        let now = cx.now;
        if !cx.state.is_object() {
            cx.state = json!({});
        }
        if cx
            .state
            .get("rate_limit_until")
            .and_then(Value::as_f64)
            .map(|until| until > now)
            .unwrap_or(false)
        {
            return Ok(PollReport {
                received: 0,
                detail: "rate limited; waiting for reset".into(),
            });
        }
        let login = match self.login(&mut cx.state, now) {
            Ok(login) => login,
            Err(error) => return Err(self.fail(cx, error, now)),
        };
        let mut errors: Vec<String> = Vec::new();
        let since = cx
            .state
            .get("notifications_since")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let endpoint = format!(
            "notifications?all=false&per_page=50{}",
            if since.is_empty() {
                String::new()
            } else {
                format!("&since={}", url_encode(&since))
            }
        );
        match self.api_json(&endpoint, now) {
            Ok(Value::Array(items)) => {
                let mut max_since = since.clone();
                for item in items {
                    let reason = item.get("reason").and_then(Value::as_str).unwrap_or("");
                    if !NOTIFICATION_REASONS.contains(&reason) {
                        continue;
                    }
                    match self.notification_triggers(&item, &login, now) {
                        Ok(triggers) => {
                            let updated = item.get("updated_at").and_then(Value::as_str).unwrap_or("");
                            if updated > max_since.as_str() {
                                max_since = updated.to_string();
                            }
                            for trigger in triggers {
                                cx.receive(trigger);
                            }
                        }
                        Err(error) => errors.push(error.message),
                    }
                }
                cx.state["notifications_since"] = json!(max_since);
            }
            Ok(_) => errors.push("notifications: unexpected response".into()),
            Err(error) => return Err(self.fail(cx, error, now)),
        }
        for key in cx.subscribed_threads() {
            if !key.starts_with("github:") {
                continue;
            }
            let snapshot = cx
                .state
                .get("threads")
                .and_then(|threads| threads.get(key.as_str()))
                .cloned()
                .unwrap_or_else(|| json!({}));
            match self.poll_thread(&snapshot, &key, &login, now) {
                Ok((triggers, entry)) => {
                    set_thread_entry(&mut cx.state, &key, entry);
                    for trigger in triggers {
                        cx.receive(trigger);
                    }
                }
                Err(error) => {
                    let failures = snapshot.get("failures").and_then(Value::as_u64).unwrap_or(0) + 1;
                    set_thread_failure(&mut cx.state, &key, failures, &error.message);
                    errors.push(format!("{key}: {}", error.message));
                }
            }
        }
        let flags = cx.env.cfg().policy.sources.github.receive_all.clone();
        if flags.any() {
            let mut state = cx.state.clone();
            match self.receive_all(&mut state, &login, now, &flags) {
                Ok(triggers) => {
                    cx.state = state;
                    for trigger in triggers {
                        cx.receive(trigger);
                    }
                }
                Err(error) => {
                    cx.state = state;
                    errors.push(format!("receiveAll: {}", error.message));
                }
            }
        }
        cx.state["last_poll"] = json!(now);
        cx.state["failures"] = json!(0);
        let thread_failed = cx
            .state
            .get("threads")
            .and_then(Value::as_object)
            .map(|map| {
                map.values()
                    .any(|entry| entry.get("failures").and_then(Value::as_u64).unwrap_or(0) >= 3)
            })
            .unwrap_or(false);
        if errors.is_empty() {
            cx.set_health("github", "ok", "");
            Ok(PollReport {
                received: cx.received,
                detail: format!("poll ok (login={login})"),
            })
        } else {
            let detail = errors.join("; ");
            cx.set_health("github", if thread_failed { "error" } else { "warn" }, &detail);
            Ok(PollReport {
                received: cx.received,
                detail,
            })
        }
    }

    fn send(&mut self, cx: &SendCtx<'_>, channel: &str, text: &str) -> SendOutcome {
        let Some((repo, number)) = parse_thread_key(channel) else {
            return SendOutcome::Gone(format!("not a github thread channel: {channel}"));
        };
        let endpoint = format!("repos/{repo}/issues/{number}/comments");
        let body = json!({"body": text}).to_string();
        let args = vec![
            "api".to_string(),
            "-X".to_string(),
            "POST".to_string(),
            endpoint,
            "--input".to_string(),
            "-".to_string(),
        ];
        match run_gh(&self.cli, &self.gh_dir, &args, Some(&body), cx.now) {
            Ok(_) => SendOutcome::Sent,
            Err(error) => match error.kind {
                GhErrorKind::NotFound => SendOutcome::Gone(error.message),
                GhErrorKind::RateLimited { until } => {
                    SendOutcome::Retry(format!("{} (rate limited until {until:.0})", error.message))
                }
                _ => SendOutcome::Retry(error.message),
            },
        }
    }

    fn thread_context(&self, thread: &ThreadRow) -> Option<String> {
        let text = format!("{} {}", thread.title, thread.url).trim().to_string();
        if text.is_empty() {
            None
        } else {
            Some(text)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::github_util::classify_failure;
    use super::*;

    #[test]
    fn iso8601_parser_matches_utc_epochs() {
        assert_eq!(parse_iso8601("1970-01-01T00:00:00Z"), Some(0.0));
        let day = parse_iso8601("2026-01-02T00:00:00Z").unwrap();
        assert_eq!(parse_iso8601("2026-01-01T00:00:00Z").unwrap(), day - 86400.0);
        assert!(parse_iso8601("2026-12-24T12:00:00Z").unwrap() > parse_iso8601("2026-12-24T11:59:59Z").unwrap());
        assert!(parse_iso8601("not a date").is_none());
    }

    #[test]
    fn mention_detection_respects_login_boundaries() {
        assert!(mentions("hey @alice!", "alice"));
        assert!(mentions("@ALICE please", "alice"));
        assert!(!mentions("@alicex hi", "alice"));
        assert!(!mentions("no mention", "alice"));
        assert!(mentions("@alice", "alice"));
        assert!(!mentions("@alice", ""));
    }

    #[test]
    fn thread_keys_and_api_urls_parse() {
        assert_eq!(
            parse_thread_key("github:owner/repo#12"),
            Some(("owner/repo".into(), "12".into()))
        );
        assert_eq!(
            parse_thread_key("github:owner/repo#0"),
            Some(("owner/repo".into(), "0".into()))
        );
        assert!(parse_thread_key("localfile:demo").is_none());
        assert!(parse_thread_key("github:owner/repo#x").is_none());
        assert_eq!(
            repo_from_api_url("https://api.github.com/repos/owner/repo/issues/12"),
            Some("owner/repo".into())
        );
        assert!(repo_from_api_url("https://api.github.com/other").is_none());
        assert!(url_encode("2026-01-01T00:00:00Z").contains("%3A"));
    }

    #[test]
    fn gh_failures_classify_404_403_and_auth() {
        let not_found = classify_failure("exit status: 1", "gh: HTTP 404: Not Found", 100.0);
        assert_eq!(not_found.kind, GhErrorKind::NotFound);
        let limited = classify_failure(
            "exit status: 1",
            "gh: HTTP 403: API rate limit exceeded\nx-ratelimit-reset: 1234",
            100.0,
        );
        assert_eq!(limited.kind, GhErrorKind::RateLimited { until: 1234.0 });
        let limited_no_header = classify_failure("exit status: 1", "HTTP 429 too many requests", 100.0);
        assert_eq!(limited_no_header.kind, GhErrorKind::RateLimited { until: 160.0 });
        let auth = classify_failure("exit status: 1", "HTTP 401: Bad credentials", 100.0);
        assert_eq!(auth.kind, GhErrorKind::Auth);
    }

    #[test]
    fn thread_state_helpers_keep_objects_well_formed() {
        let mut state = Value::Null;
        set_thread_entry(
            &mut state,
            "github:o/r#1",
            json!({"comments_since": "2026-01-01T00:00:00Z"}),
        );
        assert_eq!(
            state["threads"]["github:o/r#1"]["comments_since"],
            "2026-01-01T00:00:00Z"
        );
        set_thread_failure(&mut state, "github:o/r#2", 3, "boom");
        assert_eq!(state["threads"]["github:o/r#2"]["failures"], 3);
        assert_eq!(state["threads"]["github:o/r#2"]["last_error"], "boom");
    }
}
