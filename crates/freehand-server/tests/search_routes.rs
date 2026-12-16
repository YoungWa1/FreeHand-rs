//! M6: the search and listing routes (`G9`, `G10`, `G12`, `G13`, `G26`).
//!
//! | # | route | what is checked |
//! |---|---|---|
//! | G9 | `/api/archived?path=` / `?no_project=1` | the archived rows, the `interactive` filter, the empty `path` |
//! | G10 | `/api/commands` | builtins, skills, files, the `kind` set, name order, `PAGE_COMMANDS`, 400/404 |
//! | G12 | `/api/search?q=` | title/project/journal hits, the excerpt with case kept, Chinese, the 200-character cut |
//! | G13 | `/api/files?q=` | ranking, the 30-row cap, `[]` without a folder, 400 |
//! | G26 | `/api/sessions/{sid}/models` | the cached list and the session's `current`, 404, 502 |
//!
//! Every fixture is under `CARGO_TARGET_TMPDIR`; the sessions root, the FreeHand home and the settings file are all
//! injected, so no test reads or writes `~/.freehand`. The folders that `G13` scans are turned into their own git
//! repository first (`git init`, best effort), so the test does not depend on the surrounding checkout's ignore
//! rules; when git is missing the walk fallback picks up the same files.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::time::Duration;

use axum::body::Body;
use axum::http::{header, Method, Request, StatusCode};
use axum::Router;
use serde_json::{json, Value};
use tower::ServiceExt;

use freehand_server::http::routes_search::{FILES_MAX, Q_MAX};
use freehand_server::server::router_shared;
use freehand_server::{Hub, ServerConfig};

const PORT: u16 = 47825;
#[allow(dead_code)] // kept beside the cookie-shaped fixture that some cases still build
const TOKEN_COOKIE: &str = "freehand_token_47825";

struct Fixture {
    hub: Arc<Hub>,
    root: PathBuf,
    workspace: PathBuf,
    home: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let root = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("freehand-m6s-{}", Hub::token()));
        let workspace = root.join("workspace-alpha");
        let home = root.join("home");
        for dir in [&workspace, &home, &root.join("sessions")] {
            fs::create_dir_all(dir).expect("temp dir");
        }
        git_init(&workspace);
        let settings = root.join("config.json");
        // The workspace is trusted, so `G10` includes the project's own command files. The key is the one
        // `session.trust` looks up, which is the git root of the folder — not necessarily the folder itself.
        let project = freehand_server::control::project_key(&workspace);
        fs::write(
            &settings,
            serde_json::to_vec(&json!({ "web_theme": "dark", "projects": { project: "trusted" } })).expect("settings"),
        )
        .expect("config.json");

        let config = ServerConfig {
            ping: Duration::from_millis(50),
            web_dir: None,
            ..ServerConfig::default()
        };
        let mut hub = Hub::new(workspace.clone(), "test-build", "0.1.3", config);
        hub.set_port(PORT);
        hub.settings_path = Some(settings);
        hub.sessions_root = Some(root.join("sessions"));
        hub.freehand_home = Some(home.clone());
        hub.auth_json = Some(home.join("auth.json"));
        Self {
            hub: Arc::new(hub),
            root,
            workspace,
            home,
        }
    }

    fn app(&self) -> Router {
        router_shared(self.hub.clone())
    }

    fn write(&self, relative: &str, body: &str) -> PathBuf {
        let path = self.workspace.join(relative);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).expect("parent");
        }
        fs::write(&path, body).expect("write");
        path
    }

    fn write_home(&self, relative: &str, body: &str) -> PathBuf {
        let path = self.home.join(relative);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).expect("parent");
        }
        fs::write(&path, body).expect("write");
        path
    }

    /// One session folder with a turn and (optionally) a journal the search reads.
    fn seed_session(&self, sid: &str, title: &str, project: Option<&Path>, archived: bool, journal: &str) -> PathBuf {
        let dir = self.hub.sessions_root().join(sid);
        fs::create_dir_all(dir.join(".state")).expect("state");
        fs::create_dir_all(dir.join("log")).expect("log");
        let folder = project.map(|path| path.to_string_lossy().into_owned());
        let cwd = self.workspace.to_string_lossy().into_owned();
        fs::write(
            dir.join("session.json"),
            serde_json::to_vec(&json!({
                "id": sid,
                "title": title,
                "cwd": cwd,
                "project": folder,
                "created": "2026-12-04T13:00:00+0800",
                "interactive": true,
                "archived": archived,
            }))
            .expect("session"),
        )
        .expect("session.json");
        fs::write(dir.join(".state").join("meta.json"), br#"{"turn":1}"#).expect("meta");
        fs::write(
            dir.join("config.json"),
            serde_json::to_vec(&json!({ "provider": "openai-responses", "model": "gpt-6.1-sol" })).expect("config"),
        )
        .expect("config.json");
        fs::write(dir.join("log").join("journal.jsonl"), journal).expect("journal");
        dir
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

/// `git init -q`, best effort: with no git the source falls back to `os.walk` and so does this port.
fn git_init(dir: &Path) {
    let _ = Command::new("git").args(["init", "-q"]).current_dir(dir).output();
}

fn signed(path: &str, hub: &Hub) -> Request<Body> {
    Request::builder()
        .method(Method::GET)
        .uri(path)
        .header(header::HOST, format!("127.0.0.1:{PORT}"))
        .header(header::AUTHORIZATION, format!("Bearer {}", hub.token))
        .body(Body::empty())
        .expect("request")
}

async fn call(app: &Router, path: &str, hub: &Hub) -> (StatusCode, Value) {
    let response = app.clone().oneshot(signed(path, hub)).await.expect("response");
    let status = response.status();
    let body = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("body");
    let value = if body.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&body).expect("json body")
    };
    (status, value)
}

fn encode(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        if ch.is_ascii_alphanumeric() || "-_.~/\\:".contains(ch) {
            out.push(ch);
        } else {
            let mut buffer = [0_u8; 4];
            for byte in ch.encode_utf8(&mut buffer).as_bytes() {
                out.push_str(&format!("%{byte:02X}"));
            }
        }
    }
    out
}

fn encode_path(path: &Path) -> String {
    encode(&path.to_string_lossy())
}

// ---- G9: archived -------------------------------------------------------------------------------------------------

#[tokio::test]
async fn archived_lists_a_projects_archived_sessions_with_the_sidebar_fields() {
    let fixture = Fixture::new();
    let workspace = fixture.workspace.clone();
    fixture.seed_session(
        "20261204-130000-arch1",
        "Old plans",
        Some(&workspace),
        true,
        "{\"kind\":\"user\",\"text\":\"hi\"}\n",
    );
    // Neither archived nor in this project: left out.
    fixture.seed_session(
        "20261204-130001-arch2",
        "Live one",
        Some(&workspace),
        false,
        "{\"kind\":\"user\",\"text\":\"hi\"}\n",
    );
    let elsewhere = fixture.root.join("elsewhere");
    fs::create_dir_all(&elsewhere).unwrap();
    fixture.seed_session(
        "20261204-130002-arch3",
        "Another project",
        Some(&elsewhere),
        true,
        "{\"kind\":\"user\",\"text\":\"hi\"}\n",
    );
    // Archived but not interactive: never listed anywhere.
    let dir = fixture.seed_session(
        "20261204-130003-arch4",
        "Headless",
        Some(&workspace),
        true,
        "{\"kind\":\"user\",\"text\":\"hi\"}\n",
    );
    let mut info: Value = serde_json::from_slice(&fs::read(dir.join("session.json")).unwrap()).unwrap();
    info["interactive"] = json!(false);
    fs::write(dir.join("session.json"), serde_json::to_vec(&info).unwrap()).unwrap();

    let (status, body) = call(
        &fixture.app(),
        &format!("/api/archived?path={}", encode_path(&workspace)),
        &fixture.hub,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let hits = body["hits"].as_array().expect("hits");
    assert_eq!(hits.len(), 1, "{body}");
    let row = &hits[0];
    assert_eq!(row["id"], "20261204-130000-arch1");
    assert_eq!(row["title"], "Old plans");
    assert_eq!(row["project"], "workspace-alpha");
    assert_eq!(row["archived"], true);
    assert_eq!(row["pinned"], false);
    assert_eq!(row["calls"], 1);
    for key in ["updated", "asked", "branch", "busy"] {
        assert!(row.get(key).is_some(), "missing {key}: {row}");
    }
    assert!(row.get("line").is_none(), "the archived row is not a search hit");
}

#[tokio::test]
async fn archived_with_no_project_selects_only_the_loose_ones_and_a_missing_path_is_empty() {
    let fixture = Fixture::new();
    fixture.seed_session(
        "20261204-130010-loose",
        "No project",
        None,
        true,
        "{\"kind\":\"user\",\"text\":\"hi\"}\n",
    );
    fixture.seed_session(
        "20261204-130011-inproj",
        "In project",
        Some(&fixture.workspace),
        true,
        "{\"kind\":\"user\",\"text\":\"hi\"}\n",
    );

    let (status, body) = call(&fixture.app(), "/api/archived?no_project=1", &fixture.hub).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let hits = body["hits"].as_array().expect("hits");
    assert_eq!(hits.len(), 1, "{body}");
    assert_eq!(hits[0]["id"], "20261204-130010-loose");
    assert_eq!(hits[0]["project"], "No project");

    // `str(query.get("path") or "")` is the empty string, which matches no session here.
    let (status, body) = call(&fixture.app(), "/api/archived", &fixture.hub).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["hits"], json!([]), "{body}");
}

// ---- G10: commands ------------------------------------------------------------------------------------------------

#[tokio::test]
async fn commands_come_from_builtins_skills_and_command_files() {
    let fixture = Fixture::new();
    fixture.write_home("commands/deploy.md", "---\ndescription: ship it\n---\nbody\n");
    fixture.write_home("commands/help.md", "a page command, so it must not appear\n");
    fixture.write_home(
        "skills/review/SKILL.md",
        "---\nname: review\ndescription: a careful read\n---\nFollow it.\n",
    );
    fixture.write(
        ".freehand/commands/myproj.md",
        "---\ndescription: the project's own\n---\nbody\n",
    );

    let (status, body) = call(
        &fixture.app(),
        &format!("/api/commands?cwd={}", encode_path(&fixture.workspace)),
        &fixture.hub,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let commands = body["commands"].as_array().expect("commands");
    let rows: Vec<(String, String, String)> = commands
        .iter()
        .map(|row| {
            (
                row["name"].as_str().unwrap_or("").to_string(),
                row["description"].as_str().unwrap_or("").to_string(),
                row["kind"].as_str().unwrap_or("").to_string(),
            )
        })
        .collect();
    assert_eq!(
        rows,
        vec![
            ("deploy".into(), "ship it".into(), "file".into()),
            (
                "init".into(),
                "write an AGENTS.md for this repository".into(),
                "builtin".into()
            ),
            ("myproj".into(), "the project's own".into(), "file".into()),
            // The skill replaces the built-in of the same name, as `usercommands.available` documents.
            ("review".into(), "a careful read".into(), "skill".into()),
        ],
        "{body}"
    );
    // Only those three kinds exist.
    for row in commands {
        let kind = row["kind"].as_str().unwrap_or("");
        assert!(matches!(kind, "builtin" | "skill" | "file"), "{kind}");
    }
}

#[tokio::test]
async fn commands_400_for_a_missing_folder_before_the_404_for_an_unknown_session() {
    let fixture = Fixture::new();
    let missing = fixture.root.join("no-such-folder");
    let path = format!("/api/commands?cwd={}&session=bogus", encode_path(&missing));
    let (status, body) = call(&fixture.app(), &path, &fixture.hub).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert!(
        body["error"].as_str().unwrap_or("").contains("does not exist."),
        "{body}"
    );

    let (status, body) = call(&fixture.app(), "/api/commands?session=bogus", &fixture.hub).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    assert_eq!(body["error"], "No such session.");
}

// ---- G12: search --------------------------------------------------------------------------------------------------

#[tokio::test]
async fn search_finds_titles_projects_and_journal_lines_with_case_kept() {
    let fixture = Fixture::new();
    fixture.seed_session(
        "20261204-130020-title",
        "The Zebra report",
        Some(&fixture.workspace),
        false,
        "{\"kind\":\"user\",\"text\":\"unrelated\"}\n",
    );
    fixture.seed_session(
        "20261204-130021-journal",
        "Something else",
        Some(&fixture.workspace),
        false,
        "{\"kind\":\"user\",\"text\":\"hello\"}\n{\"kind\":\"assistant\",\"text\":\"A line about the ZeBra crossing\"}\n",
    );

    let (status, body) = call(&fixture.app(), "/api/search?q=zebra", &fixture.hub).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let hits = body["hits"].as_array().expect("hits");
    assert_eq!(hits.len(), 2, "{body}");
    for hit in hits {
        if hit["id"] == "20261204-130020-title" {
            assert_eq!(hit["line"], "", "a title hit carries no line");
        } else {
            // The excerpt keeps the reply's own spelling; the match itself was case-insensitive.
            assert_eq!(hit["line"], "A line about the ZeBra crossing", "{hit}");
        }
    }

    // The project's folder name is offered as well.
    let (status, body) = call(&fixture.app(), "/api/search?q=alpha", &fixture.hub).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let projects = body["projects"].as_array().expect("projects");
    assert!(
        projects.iter().any(|project| project["name"] == "workspace-alpha"
            && project["path"].as_str().unwrap_or("").ends_with("workspace-alpha")),
        "{body}"
    );
}

#[tokio::test]
async fn search_excerpts_past_forty_characters_and_reads_chinese() {
    let fixture = Fixture::new();
    let long = format!("{}Needle at the end", "x".repeat(60));
    fixture.seed_session(
        "20261204-130030-long",
        "Far match",
        Some(&fixture.workspace),
        false,
        &format!("{{\"kind\":\"assistant\",\"text\":\"{long}\"}}\n"),
    );
    let chinese = "这是一个中文句子，用来测试中文搜索。";
    fixture.seed_session(
        "20261204-130031-cn",
        "CN session",
        Some(&fixture.workspace),
        false,
        &format!("{{\"kind\":\"user\",\"text\":\"{chinese}\"}}\n"),
    );

    let (status, body) = call(&fixture.app(), "/api/search?q=needle", &fixture.hub).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let hits = body["hits"].as_array().expect("hits");
    assert_eq!(hits.len(), 1, "{body}");
    let line = hits[0]["line"].as_str().expect("line");
    assert!(line.starts_with('…'), "the match is past 40 characters: {line}");
    assert!(line.ends_with("Needle at the end"), "{line}");

    let (status, body) = call(
        &fixture.app(),
        &format!("/api/search?q={}", encode("中文")),
        &fixture.hub,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let hits = body["hits"].as_array().expect("hits");
    assert_eq!(hits.len(), 1, "{body}");
    assert_eq!(hits[0]["id"], "20261204-130031-cn");
    assert_eq!(hits[0]["line"], chinese);
}

#[tokio::test]
async fn search_cuts_q_to_two_hundred_characters() {
    let fixture = Fixture::new();
    // 210 copies: the first 200 are inside it, all 300 of the query are not.
    let haystack = "中".repeat(210);
    fixture.seed_session(
        "20261204-130040-cut",
        "Long query",
        Some(&fixture.workspace),
        false,
        &format!("{{\"kind\":\"user\",\"text\":\"{haystack}\"}}\n"),
    );
    let query = "中".repeat(300);
    let (status, body) = call(
        &fixture.app(),
        &format!("/api/search?q={}", encode(&query)),
        &fixture.hub,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let hits = body["hits"].as_array().expect("hits");
    assert_eq!(hits.len(), 1, "q is cut to {Q_MAX} characters: {body}");
    assert!(
        !hits[0]["line"].as_str().unwrap_or("").is_empty(),
        "the cut query still finds the line: {body}"
    );
}

#[tokio::test]
async fn search_400_when_the_folder_is_not_there() {
    let fixture = Fixture::new();
    let missing = fixture.root.join("gone");
    let (status, body) = call(
        &fixture.app(),
        &format!("/api/search?q=x&cwd={}", encode_path(&missing)),
        &fixture.hub,
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert!(
        body["error"].as_str().unwrap_or("").contains("does not exist."),
        "{body}"
    );
}

// ---- G13: the `@` file list ---------------------------------------------------------------------------------------

#[tokio::test]
async fn files_are_ranked_best_first_and_capped_at_thirty() {
    let fixture = Fixture::new();
    let folder = fixture.root.join("files");
    fs::create_dir_all(&folder).expect("files");
    git_init(&folder);
    for index in 0..10 {
        fs::write(folder.join(format!("s{index}.txt")), b"x").expect("short name");
    }
    for index in 0..30 {
        fs::write(folder.join(format!("longer-file-name-{index}.txt")), b"x").expect("long name");
    }

    let (status, body) = call(
        &fixture.app(),
        &format!("/api/files?cwd={}&q=.txt", encode_path(&folder)),
        &fixture.hub,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let files: Vec<String> = body["files"]
        .as_array()
        .expect("files")
        .iter()
        .map(|value| value.as_str().unwrap_or("").to_string())
        .collect();
    assert_eq!(files.len(), 30, "at most 30 are shown: {body}");
    // Short basenames sort first (`len(name)` is the last key), then the longer ones.
    assert_eq!(files[0], "s0.txt", "{files:?}");
    assert_eq!(files[9], "s9.txt", "{files:?}");
    assert!(files[10].starts_with("longer-file-name-"), "{files:?}");
}

#[tokio::test]
async fn files_without_a_folder_are_empty_and_a_missing_one_is_400() {
    let fixture = Fixture::new();
    let (status, body) = call(&fixture.app(), "/api/files?no_project=1&q=txt", &fixture.hub).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["files"], json!([]), "No project has no folder to scan: {body}");

    let missing = fixture.root.join("nope");
    let (status, body) = call(
        &fixture.app(),
        &format!("/api/files?cwd={}&q=txt", encode_path(&missing)),
        &fixture.hub,
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert!(
        body["error"].as_str().unwrap_or("").contains("does not exist."),
        "{body}"
    );
}

#[test]
fn files_max_is_twenty_thousand() {
    // `FILES_MAX` (`server.FILES_MAX`) is part of the contract: the walk stops there, never at "everything".
    assert_eq!(FILES_MAX, 20_000);
    assert_eq!(Q_MAX, 200);
}

/// `git ls-files -z` (`server.Hub.files`): a name with a space, a quote or non-ASCII bytes comes back as the name
/// itself, not Git's quoted/escaped spelling of it. (A backslash and a tab are not representable in a Windows file
/// name; `-z` is what keeps them verbatim on POSIX.)
#[tokio::test]
async fn files_with_spaces_quotes_and_non_ascii_names_are_not_escaped() {
    let fixture = Fixture::new();
    let folder = fixture.workspace.clone();
    let names = ["with space.txt", "quote's.txt", "说明 笔记.txt"];
    for name in names {
        fs::write(folder.join(name), b"x").expect("file");
    }
    let app = fixture.app();

    let (status, body) = call(
        &app,
        &format!("/api/files?cwd={}&q=.txt", encode_path(&folder)),
        &fixture.hub,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let files: Vec<&str> = body["files"]
        .as_array()
        .expect("files")
        .iter()
        .filter_map(Value::as_str)
        .collect();
    for name in names {
        assert!(files.contains(&name), "{name:?} is listed verbatim: {files:?}");
    }
    assert!(
        files.iter().all(|name| !name.starts_with('"')),
        "no quoted paths: {files:?}"
    );
}

// ---- G26: an open session's models --------------------------------------------------------------------------------

#[tokio::test]
async fn session_models_read_the_cached_list_and_the_sessions_current_model() {
    let fixture = Fixture::new();
    let sid = "20261204-130050-models";
    fixture.seed_session(
        sid,
        "Models",
        Some(&fixture.workspace),
        false,
        "{\"kind\":\"user\",\"text\":\"hi\"}\n",
    );
    // Upstream takes the list from the connection profile, not the installation-wide `models.json`.
    let session_config = fixture.hub.sessions_root().join(sid).join("config.json");
    fs::write(
        &session_config,
        serde_json::to_vec(&json!({
            "provider": "openai-responses",
            "model": "gpt-6.1-sol",
            "connection_id": "current",
        }))
        .unwrap(),
    )
    .unwrap();
    fs::write(
        fixture.root.join("config.json"),
        serde_json::to_vec(&json!({
            "connections": {
                "current": {
                    "name": "Current connection",
                    "config": { "provider": "openai-responses" },
                    "models": ["gpt-a", "gpt-b"],
                }
            }
        }))
        .unwrap(),
    )
    .unwrap();

    let (status, body) = call(&fixture.app(), &format!("/api/sessions/{sid}/models"), &fixture.hub).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body.as_object().expect("object").keys().collect::<Vec<_>>(),
        vec!["models", "current", "models_scope", "efforts"],
        "ui.models_reply's four keys (`ui.models_reply`)"
    );
    assert_eq!(body["current"], "gpt-6.1-sol");
    let models: Vec<&str> = body["models"]
        .as_array()
        .expect("models")
        .iter()
        .filter_map(Value::as_str)
        .collect();
    assert_eq!(models, vec!["gpt-a", "gpt-b"], "{body}");
    assert_eq!(body["models_scope"].as_str().expect("scope").len(), 64);
}

/// An open session with no saved list falls back to the installation's catalogue when its config cannot list models
/// itself (upstream's `can_list` is false for a Responses config with no key), and names each listed model's efforts.
#[tokio::test]
async fn session_models_404_for_an_unknown_session_and_the_catalogue_without_a_saved_list() {
    let fixture = Fixture::new();
    let (status, body) = call(&fixture.app(), "/api/sessions/nope/models", &fixture.hub).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    assert_eq!(body["error"], "No such session.");

    let settings = fixture.root.join("config.json");
    fs::write(&settings, br#"{"model_catalog_url":""}"#).expect("settings");

    let sid = "20261204-130051-models";
    fixture.seed_session(
        sid,
        "No cache",
        Some(&fixture.workspace),
        false,
        "{\"kind\":\"user\",\"text\":\"hi\"}\n",
    );
    let (status, body) = call(&fixture.app(), &format!("/api/sessions/{sid}/models"), &fixture.hub).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["current"], "gpt-6.1-sol");
    assert!(
        !body["models"].as_array().expect("models").is_empty(),
        "the price-table catalogue answers: {body}"
    );
    assert_eq!(
        body["efforts"]["gpt-6.1-sol"],
        json!(["low", "medium", "high", "xhigh", "max"])
    );
}

/// A config whose service would have to be asked for its list (a Chat endpoint, a gateway, a signed-in ChatGPT plan)
/// answers the 502 `connections.discovery_error` classifies: this build performs no per-service discovery.
#[tokio::test]
async fn session_models_502_network_when_the_service_would_be_asked_over_the_network() {
    let fixture = Fixture::new();
    let sid = "20261204-130052-chat";
    fixture.seed_session(
        sid,
        "Chat",
        Some(&fixture.workspace),
        false,
        "{\"kind\":\"user\",\"text\":\"hi\"}\n",
    );
    let config = fixture.hub.sessions_root().join(sid).join("config.json");
    fs::write(
        &config,
        serde_json::to_vec(&json!({
            "provider": "openai-chat",
            "model": "deepseek-v4-pro",
            "api_base": "https://chat.invalid/v1",
        }))
        .expect("config"),
    )
    .expect("config.json");

    let (status, body) = call(&fixture.app(), &format!("/api/sessions/{sid}/models"), &fixture.hub).await;
    assert_eq!(status, StatusCode::BAD_GATEWAY, "{body}");
    assert_eq!(body["code"], "discovery_network");
    assert_eq!(
        body["error"],
        "Could not reach the service. Check the address, network and TLS certificates."
    );
    assert_eq!(body.as_object().expect("object").len(), 2, "the ApiError envelope");
}
