use super::runner::{run_command_timeout, DEFAULT_COMMAND_TIMEOUT};
use super::*;

pub(super) fn rust_routes(repo: &Repo) -> BTreeSet<(String, String)> {
    let mut routes = BTreeSet::new();
    let route_re = Regex::new(r#"\.route\(\s*"([^"]+)"\s*,"#).unwrap();
    let param_re = Regex::new(r":([A-Za-z_][A-Za-z0-9_]*)").unwrap();
    let get_re = Regex::new(r"^\s*get\(").unwrap();
    let post_re = Regex::new(r"^\s*post\(").unwrap();
    for path in repo.server_sources() {
        let text = read_text(&path);
        for cap in route_re.captures_iter(&text) {
            let route_path = cap[1].to_string();
            let mut i = cap.get(0).unwrap().end();
            let bytes = text.as_bytes();
            let mut depth = 1i32;
            let chain_start = i;
            while i < bytes.len() && depth > 0 {
                match bytes[i] {
                    b'(' => depth += 1,
                    b')' => depth -= 1,
                    _ => {}
                }
                i += 1;
            }
            let chain = &text[chain_start..i.saturating_sub(1).max(chain_start)];
            let get = get_re.is_match(chain) || chain.contains(".get(");
            let post = post_re.is_match(chain) || chain.contains(".post(");
            let mut methods = Vec::new();
            if get {
                methods.push("GET");
            }
            if post {
                methods.push("POST");
            }
            if methods.is_empty() {
                continue;
            }
            let normalised = param_re.replace_all(&route_path, "{}").into_owned();
            for method in methods {
                routes.insert((method.to_string(), normalised.clone()));
            }
        }
    }
    routes
}

pub(super) fn doc_routes(repo: &mut Repo) -> Vec<(String, String, String)> {
    let text = repo.text("docs/archive/03-interfaces-server.md");
    let start = text.find("## 4. 完整路由表").unwrap_or(0);
    let end = text.find("### 4.3").unwrap_or(text.len());
    let section = &text[start..end.max(start)];
    let re = Regex::new(r"(?m)^\|\s*([GP]\d+)\s*\|\s*`([A-Z]+)\s+([^`]+)`").unwrap();
    let mut rows = Vec::new();
    for cap in re.captures_iter(section) {
        let path = cap[3].split('?').next().unwrap_or("").trim().to_string();
        rows.push((cap[1].to_string(), cap[2].to_string(), path));
    }
    rows
}

pub(super) const ROUTE_SKIP: &[&str] = &["G0", "G1", "G28", "P26"];

pub(super) fn normalise_doc_path(path: &str) -> String {
    Regex::new(r"\{[A-Za-z_][A-Za-z0-9_]*\}")
        .unwrap()
        .replace_all(path, "{}")
        .into_owned()
}

pub(super) fn check_route_contract(repo: &mut Repo) -> Outcome {
    let declared = doc_routes(repo);
    let mut expected: BTreeSet<String> = (0..28).map(|i| format!("G{i}")).collect();
    expected.insert("G29".into());
    expected.extend((1..26).map(|i| format!("P{i}")));
    expected.insert("P27".into());
    let got: BTreeSet<String> = declared.iter().map(|(id, _, _)| id.clone()).collect();
    if got != expected {
        let missing: Vec<&String> = expected.difference(&got).collect();
        let extra: Vec<&String> = got.difference(&expected).collect();
        return bad(format!("路由表解析不完整：缺 {missing:?} 多 {extra:?}"), "static");
    }
    let rust = rust_routes(repo);
    let mut missing = Vec::new();
    for (rid, method, path) in &declared {
        if ROUTE_SKIP.contains(&rid.as_str()) {
            continue;
        }
        let wanted = (method.clone(), normalise_doc_path(path));
        if !rust.contains(&wanted)
            && path.ends_with(".svg")
            && rust.contains(&(method.clone(), normalise_doc_path(&path[..path.len() - 4])))
        {
            continue;
        }
        if !rust.contains(&wanted) {
            missing.push(format!("{rid} {method} {path}"));
        }
    }
    if !missing.is_empty() {
        return bad(format!("缺少注册：{}", missing.join("；")), "static");
    }
    let server = repo.text("crates/freehand-server/src/server.rs");
    let placeholders = Regex::new(r"unimplemented_(?:get|post_route)\s*\(")
        .unwrap()
        .find_iter(&server)
        .count();
    if placeholders > 0 {
        return bad(
            format!("server.rs 路由表仍有 {placeholders} 处 unimplemented_* 501 占位"),
            "static",
        );
    }
    let mut drifted: Vec<String> = Vec::new();
    let routes_text = repo.text("crates/freehand-server/src/http/routes_session.rs");
    if let Some(cap) = Regex::new(r"(?s)pub fn unimplemented_paths\(\)[^{]*\{(.*?)\n\}")
        .unwrap()
        .captures(&routes_text)
    {
        for m in Regex::new(r#""(/api/[^"]+)""#).unwrap().captures_iter(&cap[1]) {
            let wanted = normalise_doc_path(&m[1]);
            if rust.iter().any(|(_, p)| normalise_doc_path(p) == wanted) {
                drifted.push(m[1].to_string());
            }
        }
    }
    let note = if drifted.is_empty() {
        String::new()
    } else {
        format!(
            "；`unimplemented_paths()` 仍列 {} 条已接线路径（死清单漂移，非路由 501）",
            drifted.len()
        )
    };
    let mut per_file: BTreeMap<String, usize> = BTreeMap::new();
    for path in repo.server_sources() {
        let count = read_text(&path).matches("StatusCode::NOT_IMPLEMENTED").count();
        if count > 0 {
            per_file.insert(
                path.file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or_default()
                    .to_string(),
                count,
            );
        }
    }
    let business_note = if per_file.is_empty() {
        String::new()
    } else {
        let where_: Vec<String> = per_file
            .iter()
            .map(|(name, count)| format!("{name} {count} 处"))
            .collect();
        format!(
            "；非路由代码另有 501：{}（worktree / workbench terminal start / dead 辅助函数，属 M8 未实现）",
            where_.join("、")
        )
    };
    let api_count = declared
        .iter()
        .filter(|(rid, _, _)| !ROUTE_SKIP.contains(&rid.as_str()))
        .count();
    ok(
        format!("文档 57 条编号（G0–G29 + P1–P27，其中 G28/P26 为 404 兜底）：{api_count} 条 API 路由全部在 Rust 中按方法注册；路由级 501 占位 0 处{business_note}{note}"),
        "static",
    )
}

/// 本地新增（非上游）web 文件，登记在 `patches/web-ui.json` 的 `local_additions`。
/// 它们不经过 `patches/web-ui.patch` 重放，改由 `MANIFEST.json` 钉住 sha256/bytes。
pub(super) fn web_local_additions(root: &Path) -> Vec<String> {
    let path = root.join("patches/web-ui.json");
    let Ok(text) = std::fs::read_to_string(&path) else {
        return Vec::new();
    };
    let Ok(registry) = serde_json::from_str::<Value>(&text) else {
        return Vec::new();
    };
    registry
        .get("local_additions")
        .and_then(|v| v.as_array())
        .map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_string)).collect())
        .unwrap_or_default()
}

pub(super) fn check_static_assets(root: &Path, repo: &mut Repo) -> Outcome {
    let web = repo.root.join("crates/freehand-server/web");
    let manifest_path = web.join("MANIFEST.json");
    if !manifest_path.is_file() {
        return bad("crates/freehand-server/web/MANIFEST.json 缺失", "static");
    }
    let manifest: Value = serde_json::from_str(&read_text(&manifest_path)).unwrap_or(Value::Null);
    let rows = manifest
        .get("files")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    let mut mismatches = Vec::new();
    let mut whitelist = 0usize;
    let mut non_root = 0usize;
    for row in &rows {
        let rel = row.get("path").and_then(|v| v.as_str()).unwrap_or("");
        let path = web.join(rel);
        if !path.is_file() {
            mismatches.push(format!("{rel} 缺失"));
            continue;
        }
        let data = std::fs::read(&path).unwrap_or_default();
        if sha256_hex(&data) != row.get("sha256").and_then(|v| v.as_str()).unwrap_or("") {
            mismatches.push(format!("{rel} 哈希不符"));
        }
        let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("");
        if [".html", ".js", ".css", ".svg"].contains(&format!(".{ext}").as_str()) {
            whitelist += 1;
            if path.file_name().and_then(|n| n.to_str()) != Some("index.html") {
                non_root += 1;
            }
        }
    }
    if !mismatches.is_empty() {
        return bad(
            mismatches.iter().take(6).cloned().collect::<Vec<_>>().join("；"),
            "static",
        );
    }
    let static_rs = repo.text("crates/freehand-control/src/static.rs");
    if !static_rs.contains("if name == \"index.html\"") {
        return bad("static.rs 未把 index.html 映射到 /（/index.html 可能被服务）", "static");
    }
    let server = repo.text("crates/freehand-server/src/server.rs");
    let Some(fallback) = Regex::new(r"(?s)async fn fallback\(.*?\n\}").unwrap().find(&server) else {
        return bad("server.rs: fallback 未找到", "static");
    };
    if fallback.as_str().contains("index.html") {
        return bad("fallback 引用了 index.html，像 SPA 回退", "static");
    }
    if !server.contains("fn not_found") {
        return bad("server.rs: not_found 未找到", "static");
    }
    let reply = repo.text("crates/freehand-control/src/http/reply.rs");
    if !reply.contains("headers.append(header::CACHE_CONTROL") {
        return bad(
            "reply.rs 用 insert 写 Cache-Control，第二值会被吞（不是双头）",
            "static",
        );
    }
    let mut upstream_note = String::new();
    if let Some(up) = upstream_root(root) {
        let upstream_web = up.join("src/freehand/web");
        let upstream_count = std::fs::read_dir(&upstream_web)
            .into_iter()
            .flatten()
            .flatten()
            .filter(|e| {
                let p = e.path();
                let ext = p.extension().and_then(|x| x.to_str()).unwrap_or("");
                p.is_file() && [".html", ".js", ".css", ".svg"].contains(&format!(".{ext}").as_str())
            })
            .count();
        let local_additions = web_local_additions(root);
        let local_whitelist = local_additions
            .iter()
            .filter(|name| {
                rows.iter()
                    .any(|row| row.get("path").and_then(|v| v.as_str()) == Some(name.as_str()))
            })
            .count();
        if upstream_count + local_whitelist != whitelist {
            return bad(
                format!("vendored 白名单 {whitelist} 个，上游 {upstream_count} 个 + 本地新增 {local_whitelist} 个（local_additions）"),
                "static",
            );
        }
        upstream_note =
            format!("，与上游 web/ {upstream_count} 个 + 本地新增 {local_whitelist} 个（local_additions）一致");
    }
    ok(
        format!(
            "MANIFEST {} 个文件哈希全等；白名单 {whitelist} 个（{non_root} 个非根地址 + index.html→/）{upstream_note}；/index.html 不在表；fallback 无 SPA 回退；Cache-Control 用 append 保双头",
            rows.len()
        ),
        "static",
    )
}

pub(super) fn check_auth_contract(repo: &mut Repo) -> Outcome {
    let auth = repo.text("crates/freehand-server/src/http/auth.rs");
    let checks = [
        ("Host", auth.contains("host_is_own")),
        ("Origin", auth.contains("header::ORIGIN")),
        ("Content-Type", auth.contains("header::CONTENT_TYPE")),
        ("token", auth.contains("AUTHORIZATION") && auth.contains("Bearer")),
        (
            "ticket",
            auth.contains("ticket_allows") && auth.contains("allowed_read"),
        ),
    ];
    let missing: Vec<&str> = checks.iter().filter(|(_, p)| !p).map(|(n, _)| *n).collect();
    if !missing.is_empty() {
        return bad(format!("auth.rs 缺少检查：{}", missing.join(", ")), "static");
    }
    let server = repo.text("crates/freehand-server/src/server.rs");
    let host = server.find("auth::host_is_own(&headers, &hub)");
    // 0.2.1: the static snapshot (STATIC + LANGUAGE_PACKS) is looked up through `StaticFiles::lookup`.
    let static_at = server.find("hub.static_files.lookup(&original)");
    let read = server.find("auth::allowed_read(&headers, &uri, &hub)");
    let (Some(host), Some(static_at), Some(read)) = (host, static_at, read) else {
        return bad(
            "server.rs: 找不到 Host 检查、静态文件分支或 allowed_read 调用",
            "static",
        );
    };
    if !(host < static_at && static_at < read) {
        return bad("0.1.4 顺序应为 Host → 静态文件 → 鉴权（GET ticket/Token）", "static");
    }
    ok(
        "auth.rs 检查 Host → Origin → Content-Type → token/ticket；server.rs 为 Host → 静态 → 鉴权",
        "static",
    )
}

pub(super) fn check_error_codes(repo: &Repo) -> Outcome {
    let text = repo.server_text();
    let codes = [
        (403, "StatusCode::FORBIDDEN"),
        (409, "StatusCode::CONFLICT"),
        (400, "StatusCode::BAD_REQUEST"),
        (500, "StatusCode::INTERNAL_SERVER_ERROR"),
    ];
    let counts: Vec<(u16, usize)> = codes.iter().map(|(c, t)| (*c, text.matches(t).count())).collect();
    let missing: Vec<String> = counts
        .iter()
        .filter(|(_, n)| *n == 0)
        .map(|(c, _)| c.to_string())
        .collect();
    if !missing.is_empty() {
        return bad(
            format!("以下状态码在 http 层没有返回路径：{}", missing.join(", ")),
            "static",
        );
    }
    if !text.contains("reply::unexpected") {
        return bad("500 缺少统一错误壳（reply::unexpected）", "static");
    }
    let get = |code: u16| counts.iter().find(|(c, _)| *c == code).map(|(_, n)| *n).unwrap_or(0);
    ok(
        format!(
            "http 层状态码返回路径：403×{}, 409×{}, 400×{}, 500×{}（unexpected 统一壳）",
            get(403),
            get(409),
            get(400),
            get(500)
        ),
        "static",
    )
}

pub(super) fn check_web_parity(root: &Path, repo: &mut Repo) -> Outcome {
    let web = repo.root.join("crates/freehand-server/web");
    let Some(up) = upstream_root(root) else {
        return bad(
            "上游 baseline（vendor/freehand-<UPSTREAM.lock version>）缺失，无法比对 vendored web/ 与上游的 SHA256",
            "static",
        );
    };
    let upstream_web = up.join("src/freehand/web");
    if !upstream_web.is_dir() {
        return bad(format!("上游 web/ 不存在：{}", upstream_web.display()), "static");
    }
    let registry_path = repo.root.join("patches/web-ui.json");
    let mut patched: Vec<String> = Vec::new();
    let mut local_additions: Vec<String> = Vec::new();
    let mut patch_file: Option<PathBuf> = None;
    if registry_path.is_file() {
        let Ok(registry) = serde_json::from_str::<Value>(&read_text(&registry_path)) else {
            return bad("patches/web-ui.json 无法解析", "static");
        };
        patched = registry
            .get("files")
            .and_then(|v| v.as_array())
            .map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_string)).collect())
            .unwrap_or_default();
        local_additions = registry
            .get("local_additions")
            .and_then(|v| v.as_array())
            .map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_string)).collect())
            .unwrap_or_default();
        patch_file = Some(
            repo.root
                .join(registry.get("patch").and_then(|v| v.as_str()).unwrap_or("")),
        );
        if !patched.is_empty() && !patch_file.as_ref().unwrap().is_file() {
            return bad(
                format!(
                    "patches/web-ui.json 登记的补丁不存在：{}",
                    patch_file.as_ref().unwrap().display()
                ),
                "static",
            );
        }
    }
    let list = |dir: &Path, skip_manifest: bool| -> BTreeMap<String, PathBuf> {
        std::fs::read_dir(dir)
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.path())
            .filter(|p| {
                p.is_file() && !(skip_manifest && p.file_name().and_then(|n| n.to_str()) == Some("MANIFEST.json"))
            })
            .filter_map(|p| Some((p.file_name()?.to_string_lossy().into_owned(), p)))
            .collect()
    };
    let ours = list(&web, true);
    let theirs = list(&upstream_web, false);
    let missing: Vec<&String> = theirs.keys().filter(|k| !ours.contains_key(*k)).collect();
    let extra: Vec<&String> = ours
        .keys()
        .filter(|k| !theirs.contains_key(*k) && !local_additions.contains(*k))
        .collect();
    let present_additions: Vec<&String> = local_additions.iter().filter(|k| ours.contains_key(*k)).collect();
    let missing_additions: Vec<&String> = local_additions.iter().filter(|k| !ours.contains_key(*k)).collect();
    let upstream_additions: Vec<&String> = local_additions.iter().filter(|k| theirs.contains_key(*k)).collect();
    let differing: Vec<String> = ours
        .keys()
        .filter(|k| theirs.contains_key(*k))
        .filter(|k| {
            sha256_hex(&std::fs::read(&ours[*k]).unwrap_or_default())
                != sha256_hex(&std::fs::read(&theirs[*k]).unwrap_or_default())
        })
        .cloned()
        .collect();
    let plain_differing: Vec<&String> = differing.iter().filter(|n| !patched.contains(*n)).collect();
    if !missing.is_empty()
        || !extra.is_empty()
        || !plain_differing.is_empty()
        || !missing_additions.is_empty()
        || !upstream_additions.is_empty()
    {
        return bad(
            format!(
                "与上游 web/ 不相等（且未登记在 patches/web-ui.json）：缺 {missing:?} 多 {extra:?} 不同 {plain_differing:?}；local_additions 缺失 {missing_additions:?} / 与上游同名 {upstream_additions:?}"
            ),
            "static",
        );
    }
    if !patched.is_empty() {
        let patch_file = patch_file.unwrap();
        let tmp = std::env::temp_dir().join(format!("freehand-gates-webparity-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        if std::fs::create_dir_all(&tmp).is_err() {
            return bad("无法创建临时目录重放 patches/web-ui.patch", "runtime");
        }
        for name in &patched {
            if !theirs.contains_key(name) {
                let _ = std::fs::remove_dir_all(&tmp);
                return bad(format!("patches/web-ui.json 登记了上游没有的文件：{name}"), "static");
            }
            let _ = std::fs::copy(&theirs[name], tmp.join(name));
        }
        let mut apply = std::process::Command::new("git");
        apply
            .args([
                "-c",
                "core.autocrlf=false",
                "-c",
                "core.eol=lf",
                "apply",
                "--unsafe-paths",
            ])
            .arg(&patch_file)
            .current_dir(&tmp)
            .env("GIT_CEILING_DIRECTORIES", tmp.parent().unwrap_or(&tmp))
            .stdin(std::process::Stdio::null());
        let applied = run_command_timeout(&mut apply, DEFAULT_COMMAND_TIMEOUT);
        match applied {
            Ok(out) if out.status.success() => {
                for name in &patched {
                    let a = std::fs::read(tmp.join(name)).unwrap_or_default();
                    let b = std::fs::read(&ours[name]).unwrap_or_default();
                    if sha256_hex(&a) != sha256_hex(&b) {
                        let _ = std::fs::remove_dir_all(&tmp);
                        return bad(
                            format!("{name} 与“上游原文 + patches/web-ui.patch”的结果不一致（请重放补丁）"),
                            "static",
                        );
                    }
                }
            }
            Ok(out) => {
                let text = String::from_utf8_lossy(&out.stderr).into_owned();
                let first = text.lines().next().unwrap_or("").to_string();
                let detail = if first.is_empty() {
                    format!("git apply exit {:?}", out.status.code())
                } else {
                    first
                };
                let _ = std::fs::remove_dir_all(&tmp);
                return bad(
                    format!("登记补丁 patches/web-ui.patch 无法干净应用到上游 web/ 原文：{detail}（上游升级后按 docs/18 L-68 复核并重放补丁、更新 MANIFEST.json）"),
                    "static",
                );
            }
            Err(_) => {
                let _ = std::fs::remove_dir_all(&tmp);
                return bad("无法运行 git apply 校验 patches/web-ui.patch", "runtime");
            }
        }
        let _ = std::fs::remove_dir_all(&tmp);
    }
    if patched.is_empty() && present_additions.is_empty() {
        ok(
            format!(
                "vendored web/ 的 {} 个文件与上游 web/ 逐一 SHA256 相等（不含 MANIFEST.json）",
                ours.len()
            ),
            "static",
        )
    } else {
        ok(
            format!(
                "vendored web/ 的 {} 个文件：{} 个与上游逐一 SHA256 相等；{} 个为登记本地补丁 {}（上游原文 + patches/web-ui.patch == 本目录，登记 docs/18 L-68）；{} 个为登记本地新增 {}（local_additions，只由 MANIFEST.json 校验哈希）；不含 MANIFEST.json",
                ours.len(),
                ours.len() - patched.len() - present_additions.len(),
                patched.len(),
                patched.join(", "),
                present_additions.len(),
                present_additions.iter().map(|s| s.as_str()).collect::<Vec<_>>().join(", ")
            ),
            "static",
        )
    }
}
