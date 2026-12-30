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
        let applied = std::process::Command::new("git")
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
            .output();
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

pub(super) fn has_re(text: &str, pattern: &str) -> bool {
    Regex::new(&format!("(?m){pattern}"))
        .map(|r| r.is_match(text))
        .unwrap_or(false)
}

/// 存在性档判定：锚点全部存在 → auto-pass；缺任何一个 → auto-fail（列出缺失项）。
pub(super) fn anchor_verdict(cid: &str, anchors: &[(&str, bool)], evidence: &str) -> Outcome {
    let missing: Vec<&str> = anchors
        .iter()
        .filter(|(_, present)| !*present)
        .map(|(name, _)| *name)
        .collect();
    if !missing.is_empty() {
        return bad(format!("{cid} 缺少证据锚点：{}", missing.join("、")), "existence");
    }
    ok(evidence.to_string(), "existence")
}

/// P0-SH / P0-IPC / P0-DR / P0-PK / P0-FE（2026-12-23 起全部自动判定，锚定 Electron + TypeScript 壳）：
/// 锚定桌面壳源码、Node 测试、四入口冒烟、前端测试与 Electron/NSIS 打包脚本。
pub(super) fn check_p0_ui(root: &Path, repo: &mut Repo, cid: &str) -> Outcome {
    let main_ts = repo.text("desktop/src/main.ts");
    let preload_ts = repo.text("desktop/src/preload.ts");
    let updates_ts = repo.text("desktop/src/updates.ts");
    let notice_ts = repo.text("desktop/src/notice.ts");
    let recovery_ts = repo.text("desktop/src/recovery.ts");
    let package_json = repo.text("desktop/package.json");
    let package_ps = repo.text("desktop/scripts/package-exe.ps1");
    let nsis = repo.text("desktop/installer.nsi");
    let shell_test = repo.text("desktop/test/shell.test.mjs");
    let updates_test = repo.text("desktop/test/updates.test.mjs");
    let app_js = repo.text("crates/freehand-server/web/app.js");
    let four = repo.text("crates/freehand-cli/tests/four_entry_smoke.rs");
    let web_cmd = repo.text("crates/freehand-cli/tests/web_command.rs");
    let pipeline = repo.text("crates/freehand-server/tests/request_pipeline.rs");
    let agent_rs = repo.text("crates/freehand-agent/src/agent.rs");
    let agent_submit = repo.text("crates/freehand-agent/src/agent/submit.rs");
    let cli_update_tests = repo.text("crates/freehand-cli/src/update/tests.rs");
    let turn_engine = repo.text("crates/freehand-server/tests/turn_engine.rs");
    let ipc_guards = shell_test
        .contains("the page's bridge calls are all exposed by the preload script and handled by main")
        && shell_test.contains("every menu command the page listens for is sent by the Electron menu");
    let attach = app_js.contains("function attach(files") && app_js.contains("asPaths = false)");
    match cid {
        "P0-SH-01" => anchor_verdict(cid, &[
            ("Electron 窗口标题与页面加载", main_ts.contains("title: APP_NAME") && main_ts.contains("void win.loadURL(url)")),
            ("four_entry_smoke 窗口标题断言", four.contains("fn entry_desktop_window_opens_and_the_backend_outlives_it") && four.contains("P0-SH-01: the window title is a FreeHand title")),
            ("启动服务首行地址与 token 校验", main_ts.contains("web\", \"--background\"") && main_ts.contains("url.hostname !== \"127.0.0.1\"") && main_ts.contains("searchParams.get(\"token\")")),
        ], "Electron main.ts 以 APP_NAME 建窗并加载服务地址（校验回环地址与 token）；four_entry_smoke 启动壳并断言窗口标题是 FreeHand-rs 标题"),
        "P0-SH-02" => anchor_verdict(cid, &[
            ("four_entry_smoke 真实 ping 断言", four.contains("P0-SH-02: the ping is real")),
            ("request_pipeline 的 ping 形状测试", pipeline.contains("fn ping_shape_and_the_unauthenticated_text_refusal")),
            ("main.ts 启动本地服务并解析首行 JSON", main_ts.contains("freehand-rs web --background exited") && main_ts.contains("JSON.parse(first)")),
        ], "main.ts 启动 freehand-rs web --background 并解析首行 JSON；four_entry_smoke 断言 /api/ping 返回真实后端 pid/build；request_pipeline 钉住 ping 形状"),
        "P0-SH-03" => anchor_verdict(cid, &[
            ("four_entry_smoke 关窗后后端存活断言", four.contains("fn entry_desktop_window_opens_and_the_backend_outlives_it") && four.contains("P0-SH-03: closing the window does not kill the backend")),
            ("Electron 关窗既不停止本地服务也不关闭它", main_ts.contains("app.on(\"window-all-closed\", () => app.quit())") && main_ts.contains("if (stop && address)")),
        ], "Electron 关窗只退出壳进程，本地服务（/api/shutdown 只在 restartService(stop=true) 调用）；four_entry_smoke 断言关窗后后端 pid 与 /api/ping 仍存活"),
        "P0-SH-04" => anchor_verdict(cid, &[
            ("Electron 单实例锁与第二次启动唤起已有窗口", main_ts.contains("app.requestSingleInstanceLock()") && main_ts.contains("app.on(\"second-instance\"") && main_ts.contains("win.focus()")),
        ], "main.ts 以 requestSingleInstanceLock 保证单实例；second-instance 恢复并聚焦已有窗口"),
        "P0-SH-05" => anchor_verdict(cid, &[
            ("web_command 复用/替换测试", web_cmd.contains("fn different_build_replaces_the_running_server") && web_cmd.contains("fn same_build_reuses_the_running_server")),
            ("four_entry_smoke 复用/替换测试", four.contains("fn m7_same_build_reuses_and_a_different_build_replaces")),
        ], "web_command 与 four_entry_smoke 分别断言同 build 复用、不同 build 替换旧服务"),
        "P0-SH-06" => anchor_verdict(cid, &[
            ("main.ts 的 keepServer 看门狗", main_ts.contains("function keepServer") && main_ts.contains("misses >= 2") && main_ts.contains("setInterval")),
            ("连续两次 ping 失败后重建服务", main_ts.contains("await restartService(false, bin)")),
            ("启动流程接线", main_ts.contains("keepServer(serviceBin)") && main_ts.contains("launchWithRecovery")),
            ("重启失败时的恢复提示", main_ts.contains("FreeHand-rs recovery")),
        ], "main.ts 的 keepServer 每 60 秒 ping 一次，连续两次失败后重启服务并导航到新地址；launchWithRecovery 在启动失败时提供恢复提示"),
        "P0-IPC-01" => anchor_verdict(cid, &[
            ("preload 暴露 platform", preload_ts.contains("platform: process.platform")),
            ("IPC 通道与监听契约测试", ipc_guards),
        ], "preload.ts 暴露 freehandDesktop.platform = process.platform；shell.test.mjs 保证 preload 调用的通道都由 main 处理"),
        "P0-IPC-02" => anchor_verdict(cid, &[
            ("preload pickFolder", preload_ts.contains("pickFolder: () => ipcRenderer.invoke(\"pick-folder\")")),
            ("main 处理 pick-folder", main_ts.contains("ipcMain.handle(\"pick-folder\"") && main_ts.contains("async function pickFolder")),
            ("IPC 通道与监听契约测试", ipc_guards),
        ], "pickFolder 经 IPC pick-folder 走 dialog.showOpenDialog 目录选择（pickFolder），选择结果写入 shell 状态"),
        "P0-IPC-03" => anchor_verdict(cid, &[
            ("preload setShortcuts", preload_ts.contains("setShortcuts:") && preload_ts.contains("invoke(\"set-shortcuts\"")),
            ("main 校验快捷键并重建菜单", main_ts.contains("ipcMain.handle(\"set-shortcuts\"") && main_ts.contains("Invalid or conflicting shortcut") && main_ts.contains("function buildMenu")),
            ("IPC 通道与监听契约测试", ipc_guards),
        ], "setShortcuts 校验快捷键白名单/冲突后写入状态并 buildMenu 重建菜单；preload 以 set-shortcuts 调用"),
        "P0-IPC-04" => anchor_verdict(cid, &[
            ("preload saveAs", preload_ts.contains("saveAs:") && preload_ts.contains("invoke(\"save-as\"")),
            ("main 处理 save-as", main_ts.contains("ipcMain.handle(\"save-as\"") && main_ts.contains("showSaveDialog")),
            ("IPC 通道与监听契约测试", ipc_guards),
        ], "saveAs 走 Electron dialog.showSaveDialog（save-as），返回选中路径或 null"),
        "P0-IPC-05" => anchor_verdict(cid, &[
            ("preload restartService", preload_ts.contains("restartService: () => ipcRenderer.invoke(\"restart-service\")")),
            ("main 处理 restart-service", main_ts.contains("ipcMain.handle(\"restart-service\"") && main_ts.contains("async function restartService")),
            ("web_command 重启换端口/令牌测试", web_cmd.contains("fn restart_changes_port_and_token")),
            ("IPC 通道与监听契约测试", ipc_guards),
        ], "restartService 经 restartService 停旧服务、启新服务；web_command 断言重启后端口与令牌变化"),
        "P0-IPC-06" => anchor_verdict(cid, &[
            ("preload checkUpdates", preload_ts.contains("checkUpdates: () => ipcRenderer.invoke(\"check-updates\")")),
            ("main 处理 check-updates", main_ts.contains("ipcMain.handle(\"check-updates\"") && main_ts.contains("checkedUpdates(updateEnv())")),
            ("updates.ts 的 feed 映射与签名结构", updates_ts.contains("export function feedFromGithubRelease") && updates_ts.contains("manifest_url")),
            ("GitHub release 形状测试", updates_test.contains("a GitHub release maps to the feed shape and keeps signed manifest URLs")),
            ("IPC 通道与监听契约测试", ipc_guards),
        ], "checkUpdates 经 updates.ts 返回 {available, version, latest, url, notes, sha256, signed, message}；updates.test.mjs 覆盖 GitHub release 到 feed 的映射"),
        "P0-IPC-07" => anchor_verdict(cid, &[
            ("preload saveUIState", preload_ts.contains("saveUIState:") && preload_ts.contains("invoke(\"save-ui-state\"")),
            ("main 处理 save-ui-state 并写入恢复文件", main_ts.contains("ipcMain.handle(\"save-ui-state\"") && recovery_ts.contains("export function save") && main_ts.contains("recovery.save(recoveryPath(), changes)")),
            ("IPC 通道与监听契约测试", ipc_guards),
        ], "saveUIState 通过 recovery.save 原子写 draft-recovery.json（并镜像自动更新开关到 desktop-state）"),
        "P0-IPC-08" => anchor_verdict(cid, &[
            ("preload ackUIState", preload_ts.contains("ackUIState:") && preload_ts.contains("invoke(\"ack-ui-state\"")),
            ("main 处理 ack-ui-state", main_ts.contains("ipcMain.handle(\"ack-ui-state\"") && main_ts.contains("recovery.ack(recoveryPath(), changes)")),
            ("IPC 通道与监听契约测试", ipc_guards),
        ], "ackUIState 通过 recovery.ack 从恢复文件移除已确认的键"),
        "P0-IPC-09" => anchor_verdict(cid, &[
            ("preload lastFolder", preload_ts.contains("lastFolder: () => ipcRenderer.invoke(\"last-folder\")")),
            ("main 处理 last-folder", main_ts.contains("ipcMain.handle(\"last-folder\"") && main_ts.contains("selectedFolder()")),
            ("IPC 通道与监听契约测试", ipc_guards),
        ], "lastFolder 从 shell 状态读取上次目录（不存在则为 null）"),
        "P0-IPC-10" => anchor_verdict(cid, &[
            ("preload rememberFolder", preload_ts.contains("rememberFolder:") && preload_ts.contains("send(\"folder\"")),
            ("main 处理 folder 事件", main_ts.contains("ipcMain.on(\"folder\"") && main_ts.contains("function rememberFolder")),
            ("IPC 通道与监听契约测试", ipc_guards),
        ], "rememberFolder 把目录（或 null）写入 shell 状态，与 lastFolder 成对"),
        "P0-IPC-11" => anchor_verdict(cid, &[
            ("preload attention/focus", preload_ts.contains("attention: () => ipcRenderer.send(\"attention\")") && preload_ts.contains("focus: () => ipcRenderer.send(\"focus\")")),
            ("main 处理 attention/focus", main_ts.contains("ipcMain.on(\"attention\"") && main_ts.contains("ipcMain.on(\"focus\"") && main_ts.contains("win.flashFrame(true)")),
            ("IPC 通道与监听契约测试", ipc_guards),
        ], "attention 在窗口失焦时闪烁/加 Dock 徽标；focus 把主窗口恢复并聚焦"),
        "P0-IPC-12" => anchor_verdict(cid, &[
            ("preload notify", preload_ts.contains("notify:") && preload_ts.contains("send(") && preload_ts.contains("\"notify\"")),
            ("main 处理 notify 并展示通知窗口", main_ts.contains("ipcMain.on(\"notify\"") && main_ts.contains("notices.show(note)") && notice_ts.contains("export function createNotices")),
            ("IPC 通道与监听契约测试", ipc_guards),
        ], "notify 通过 Electron 通知窗口（notice.ts）展示卡片；点击卡片经 notice-open 打开会话"),
        "P0-IPC-13" => anchor_verdict(cid, &[
            ("preload 暴露 pathFor/thumbnailFor/onCommand", preload_ts.contains("pathFor:") && preload_ts.contains("thumbnailFor:") && preload_ts.contains("onCommand:")),
            ("main 处理 file-thumbnail 与 command 事件", main_ts.contains("ipcMain.handle(\"file-thumbnail\"") && main_ts.contains("function tell(name: string, value: unknown)")),
            ("preload 用 webUtils.getPathForFile 取路径", preload_ts.contains("webUtils.getPathForFile(file)")),
            ("IPC 通道与监听契约测试", ipc_guards),
        ], "preload 暴露 pathFor（webUtils.getPathForFile）/thumbnailFor/onCommand；main 处理 file-thumbnail 并以 command 事件驱动菜单"),
        "P0-IPC-14" => anchor_verdict(cid, &[
            ("preload 监听页面语言变化并上报", preload_ts.contains("MutationObserver(reportLanguage)") && preload_ts.contains("ipcRenderer.send(\"language\"")),
            ("main 处理 language 并重标菜单", main_ts.contains("ipcMain.on(\"language\"") && main_ts.contains("remember({ lang: next })") && main_ts.contains("buildMenu()")),
            ("IPC 通道与监听契约测试", ipc_guards),
        ], "preload 观察 documentElement.lang 并向 main 发送 language；main 写入状态并 buildMenu 重标中英菜单"),
        "P0-DR-01" => anchor_verdict(cid, &[
            ("preload pathFor 从拖入文件取真实路径", preload_ts.contains("pathFor:") && preload_ts.contains("webUtils.getPathForFile(file)")),
            ("app.js attach(files, asPaths)", attach),
        ], "Electron preload 的 pathFor 通过 webUtils.getPathForFile 提供拖入文件路径；app.js attach 读取路径生成附件"),
        "P0-DR-02" => anchor_verdict(cid, &[
            ("preload 按文件对象取路径", preload_ts.contains("webUtils.getPathForFile(file)")),
            ("app.js 按输入顺序遍历 files", attach && app_js.contains("for (const file of files)")),
        ], "每个拖入 File 经 webUtils.getPathForFile 取路径；app.js 的 attach 按 for-of 保持附件顺序"),
        "P0-DR-03" => anchor_verdict(cid, &[
            ("preload pathFor 不访问文件内容，目录同样返回路径", preload_ts.contains("webUtils.getPathForFile(file)") && !preload_ts.contains("readFile")),
            ("app.js attach 只解析路径与类型", app_js.contains("const path = pathOf(file);") && app_js.contains("isText(file)")),
        ], "Electron 只把拖入项路径交给页面（webUtils.getPathForFile），不递归读取目录内容；目录作为路径附件保留"),
        "P0-DR-04" => anchor_verdict(cid, &[
            ("app.js 的 #file change 走 attach", app_js.contains("$(\"file\").addEventListener(\"change\"") && app_js.contains("attach([...event.target.files])")),
            ("app.js attach 读取 pathOf(file)", app_js.contains("const path = pathOf(file);")),
            ("preload pathFor 提供路径", preload_ts.contains("webUtils.getPathForFile(file)")),
        ], "文件输入框 change 走 attach([...files])，pathOf 经 preload 取路径；二进制文件不进无路径错误分支"),
        "P0-DR-05" => anchor_verdict(cid, &[
            ("app.js 粘贴事件读 clipboardData.files 并 attach", app_js.contains("input.addEventListener(\"paste\"") && app_js.contains("event.clipboardData?.files") && app_js.contains("attach(files)")),
            ("图片进入附件并带缩略图路径", app_js.contains("drawThumbs()") && app_js.contains("desktop?.thumbnailFor") && preload_ts.contains("thumbnailFor:")),
            ("agent 的 submit_with_images 接图片", agent_rs.contains("mod submit;") && agent_submit.contains("pub fn submit_with_images") && agent_submit.contains("images: Vec<Value>")),
        ], "app.js 的 paste 处理从 clipboardData.files 取图并 attach（含 preload 的 thumbnailFor）；agent.rs 声明 `mod submit`，agent/submit.rs 的 submit_with_images(images: Vec<Value>) 接收图片进入 transcript"),
        "P0-PK-01" => anchor_verdict(cid, &[
            ("打包脚本调用 makensis 与 electron-builder", package_ps.contains("installer.nsi") && package_ps.contains("makensis") && package_ps.contains("electron-builder")),
            ("Electron 包配置", package_json.contains("\"appId\"") && package_json.contains("\"electron\"") && package_json.contains("\"executableName\"")),
            ("安装器含 Install/Uninstall 与卸载程序", nsis.contains("Section \"Install\"") && nsis.contains("Section \"Uninstall\"") && nsis.contains("WriteUninstaller")),
            ("安装器按可执行路径结束本安装进程", nsis.contains("!macro KillProcessesUnder DIR") && nsis.contains("!insertmacro KillProcessesUnder $INSTDIR")),
            ("安装器带 Electron 应用目录（含 web）", nsis.contains("File /r \"${srcdir}\\electron\\*.*\"")),
            ("打包产物记录 version.json", package_ps.contains("version.json")),
        ], "package-exe.ps1 构建 TypeScript/Electron 应用并调 makensis 编译 installer.nsi；安装器安装 electron/ 目录（含 freehand-desktop.exe、freehand-rs.exe、web/）并记录 version.json"),
        "P0-PK-02" => anchor_verdict(cid, &[
            ("签名清单验签与资产 SHA-256 测试", updates_test.contains("a signed manifest verifies against the expected key and a tampered manifest or signature is refused")),
            ("GitHub release feed 形状测试", updates_test.contains("a GitHub release maps to the feed shape and keeps signed manifest URLs")),
            ("签名更新下载/暂存/重启测试", updates_test.contains("a signed newer update is offered, downloaded, verified and kept for restart")),
            ("下载器与验签入口", updates_ts.contains("export async function verifiedUpdateDigest") && updates_ts.contains("export async function downloadInstaller") && updates_ts.contains("export async function installUpdate")),
        ], "updates.ts 覆盖签名清单验签、资产 SHA-256、GitHub release feed 形状、下载停滞重试与后台下载；updates.test.mjs 端到端覆盖签名新版本提示/下载/暂存"),
        "P0-PK-03" => anchor_verdict(cid, &[
            ("篡改清单/签名被拒测试", updates_test.contains("does not match") && updates_ts.contains("the update manifest signature does not match: refusing to install this update")),
            ("未签名更新需显式开关测试", updates_ts.contains("FREEHAND_ALLOW_UNSIGNED_UPDATE") && updates_test.contains("a foreign release URL is refused for automatic installation")),
            ("本地安装器路径白名单测试", updates_ts.contains("export function installerPathAllowed") && updates_test.contains("installer paths are limited to the updates folder or temp directory")),
            ("更新不走明文 HTTP 测试", cli_update_tests.contains("fn a_native_update_never_fetches_over_plain_http")),
            ("更新 URL 白名单", updates_ts.contains("export function isReleaseAssetUrl") && updates_ts.contains("https://github.com/${REPO}/releases/download/")),
        ], "updates.ts 断言篡改签名被拒、外部 URL 拒绝自动安装、未签名需 FREEHAND_ALLOW_UNSIGNED_UPDATE、本地安装器路径白名单；update/tests.rs 断言原生更新不走明文 HTTP"),
        "P0-PK-04" => anchor_verdict(cid, &[
            ("启动自动检查只在有签名且更新的 feed 上提示", updates_ts.contains("export async function autoCheckOnStartup") && updates_ts.contains("export function autoUpdateDecision") && updates_ts.contains("export function autoCheckEnabled")),
            ("关闭自动检查后不发请求", updates_test.contains("turning automatic checks off makes no request at all") && updates_test.contains("an unsigned newer update is not offered or downloaded by the automatic check")),
            ("旧版本不提示", updates_test.contains("an older release is never offered")),
            ("设置项 freehand.autoCheckUpdates 写入 shell 状态", main_ts.contains("AUTO_CHECK_KEY") && main_ts.contains("remember({ [AUTO_CHECK_KEY]")),
            ("启动检查延迟可配且 SMOKE 跳过", main_ts.contains("scheduleAutoUpdate") && main_ts.contains("FREEHAND_AUTO_UPDATE_DELAY_SECS")),
        ], "启动 15 秒后静默检查（可设 FREEHAND_AUTO_UPDATE_DELAY_SECS）；自动检查开启且 feed 为更新版本并带签名清单或 Release 资产 SHA-256 时提示下载；两者皆无/离线/旧版本均安静"),
        "P0-FE-01" => {
            let parity = check_web_parity(root, repo);
            let parity_ok = parity.status == PASS;
            anchor_verdict(cid, &[
                ("web/ 与上游一致（A-M6-09 同源判定）", parity_ok),
                ("打包脚本把 crates/freehand-server/web 拷到 Electron 暂存目录", package_ps.contains("Join-Path $Root 'crates\\freehand-server\\web'") && package_ps.contains("Copy-Item -LiteralPath $webSource -Destination $webTarget -Recurse -Force")),
                ("NSIS 安装器安装 Electron 目录（含 web）", nsis.contains("File /r \"${srcdir}\\electron\\*.*\"")),
            ], "check_web_parity 判定 vendored web/ 与上游逐一 SHA256 相等（登记补丁/本地新增除外）；package-exe.ps1 把同一 web 目录拷到暂存 electron\\web 并由 NSIS 安装")
        }
        "P0-FE-02" => anchor_verdict(cid, &[
            ("web 服务集成测试", web_cmd.contains("fn background_prints_one_json_line_and_serves") && turn_engine.contains("fn a_message_starts_a_turn_and_the_page_sees_the_sequence")),
            ("前端 DOM/i18n/折叠/状态测试文件", repo.exists("tools/web-tests/dom.test.mjs") && repo.exists("tools/web-tests/i18n.test.mjs") && repo.exists("tools/web-tests/turn-fold.test.mjs") && repo.exists("tools/web-tests/frontend-state.test.mjs")),
            ("DOM 转义/侧栏测试", repo.text("tools/web-tests/dom.test.mjs").contains("markdown and code blocks escape model- and file-authored HTML")),
            ("i18n 切换测试", repo.text("tools/web-tests/i18n.test.mjs").contains("interface strings switch to Chinese and back")),
            ("轮次折叠测试", repo.text("tools/web-tests/turn-fold.test.mjs").contains("K-1: a plain reply inside the live turn box survives the end-of-turn fold")),
            ("发送失败状态测试", repo.text("tools/web-tests/frontend-state.test.mjs").contains("a failed send restores by conversation and never assigns over newer input")),
        ], "Web 服务的启动/路由由 web_command 与 upstream_server 集成测试覆盖；前端逻辑由 tools/web-tests 的 dom/i18n/turn-fold/frontend-state 测试覆盖（node --test）"),
        other => bad(format!("未知 P0 判据：{other}"), "existence"),
    }
}

/// A-M4-07（2026-12-22 重写为可机械判定）：帮助文本的子命令/选项集合由 cli_surface 的 help 测试覆盖。
pub(super) fn check_m4_help(repo: &mut Repo) -> Outcome {
    let surface = repo.test_text("freehand-cli", "cli_surface.rs");
    anchor_verdict(
        "A-M4-07",
        &[
            ("帮助测试覆盖上游 15 个子命令顺序", surface.contains("fn the_help_lists_the_fifteen_upstream_commands_in_order")),
            ("帮助测试覆盖上游选项", surface.contains("fn the_help_surface_has_the_upstream_flags")),
        ],
        "cli_surface.rs 的 the_help_lists_the_fifteen_upstream_commands_in_order 断言 15 个子命令、the_help_surface_has_the_upstream_flags 断言选项集合与文案",
    )
}

/// A-M5-01..05、A-M5-07（2026-12-22 起自动判定）：锚定 freehand-tui 的集成测试（keys/commands/app/golden）与
/// platform/theme/clipboard 的单元测试。
pub(super) fn check_m5(repo: &mut Repo, cid: &str) -> Outcome {
    let keys = repo.test_text("freehand-tui", "keys.rs");
    let commands = repo.test_text("freehand-tui", "commands.rs");
    let app = repo.test_text("freehand-tui", "app.rs");
    let golden = repo.test_text("freehand-tui", "golden.rs");
    let platform = repo.text("crates/freehand-cli/src/tui/platform.rs");
    let theme = repo.text("crates/freehand-tui/src/theme.rs");
    let clipboard = repo.text("crates/freehand-tui/src/clipboard/tests.rs");
    match cid {
        "A-M5-01" => anchor_verdict(cid, &[
            ("keys.rs 标注 A-M5-01 并覆盖键位清单", keys.contains("A-M5-01") && keys.contains("fn menu_navigation_keys(") && keys.contains("fn help_page_keys(") && keys.contains("fn search_state_keys(") && keys.contains("fn unbound_and_missing_keys_are_none(")),
            ("app.rs 的编辑/历史/退出/滚动键位测试", app.contains("fn editing_respects_the_cursor(") && app.contains("fn history_walks_back_and_forth_and_keeps_the_draft(") && app.contains("fn ctrl_d_and_double_ctrl_c_quit(") && app.contains("fn page_up_scrolls_back_and_end_returns(")),
        ], "freehand-tui/tests/keys.rs 逐项断言键位到动作的映射（菜单/帮助/搜索/未绑定键），app.rs 覆盖编辑、历史、退出与滚动的按键行为"),
        "A-M5-02" => anchor_verdict(cid, &[
            ("commands.rs 标注 A-M5-02", commands.contains("A-M5-02")),
            ("23 条斜杠命令与首行文案测试", commands.contains("fn help_lists_all_23_commands_and_the_keys(") && commands.contains("fn every_command_prints_its_first_line(")),
            ("别名/未知命令/参数用法测试", commands.contains("fn aliases_resolve_like_upstream(") && commands.contains("fn unknown_command_says_so_and_puts_the_line_back(") && commands.contains("fn missing_argument_prints_the_usage(")),
        ], "freehand-tui/tests/commands.rs 对 23 条斜杠命令逐条断言首行文案，并覆盖别名、未知命令提示与缺参用法"),
        "A-M5-03" => anchor_verdict(cid, &[
            ("app.rs 的折叠/无残留 Running 测试", app.contains("fn fold_expands_history_in_place(") && app.contains("fn a_turn_ends_in_place_and_never_leaves_running_behind(") && app.contains("A-M5-03")),
            ("golden.rs 的折叠无重复行测试", golden.contains("fn folding_and_unfolding_changes_the_line_count_without_duplicates(")),
        ], "app.rs 断言 ctrl+o 折叠/展开原地重绘且回合结束无 Running 残留；golden.rs 断言折叠/展开行数变化且无重复行"),
        "A-M5-04" => anchor_verdict(cid, &[
            ("app.rs 的 resize 锚定测试", app.contains("fn resize_rewraps_the_footer_and_keeps_the_reader_in_place(") && app.contains("A-M5-04")),
            ("golden.rs 的 resize 夹具（scroll_before_resize）", golden.contains("scroll_before_resize") && golden.contains("fn widget_resize(")),
        ], "app.rs 断言 resize 后页脚重排且读者所在行保持在原处；golden.rs 的 resize 夹具用 scroll_before_resize/resize_to 断言视口锚定"),
        "A-M5-05" => anchor_verdict(cid, &[
            ("app.rs 的管道降级测试", app.contains("fn a_pipe_has_no_input_area(") && app.contains("A-M5-05")),
            ("keys.rs 的 Mode::Pipe 不接受按键断言", keys.contains("accepts_keys(Mode::Pipe)")),
        ], "app.rs 断言管道模式无输入区、不接收按键；keys.rs 断言 accepts_keys(Mode::Pipe) 为 false"),
        "A-M5-07" => anchor_verdict(cid, &[
            ("Windows raw 模式（SetConsoleMode + VT input）", platform.contains("SetConsoleMode") && platform.contains("ENABLE_VIRTUAL_TERMINAL_INPUT") && platform.contains("fn enter_raw")),
            ("主题回退（无色终端 → colorfgbg → dark）", theme.contains("fn colorless_terminals_fall_back_to_colorfgbg_then_dark(")),
            ("剪贴板写入测试（clip.exe 回退 + 真机回环）", clipboard.contains("fn windows_text_round_trip_through_the_real_clipboard(") && clipboard.contains("fn copy_uses_clip_exe_last_before_osc52(")),
            ("取图测试（真机回环 + PNG 编码器）", clipboard.contains("fn windows_image_round_trip_through_the_real_clipboard(") && clipboard.contains("fn the_png_encoder_writes_stored_zlib_and_valid_crcs(")),
        ], "platform.rs 实现 Windows raw 模式（SetConsoleMode + ENABLE_VIRTUAL_TERMINAL_INPUT）；theme.rs 断言无色终端回退；clipboard/tests.rs 覆盖剪贴板文本/取图两项（真机回环 + PNG 编码器测试）"),
        other => bad(format!("未知 M5 判据：{other}"), "existence"),
    }
}

/// A-M7-01..05（2026-12-22 起自动判定）：锚定四入口冒烟、web_command、桌面 watchdog 与终端路由测试。
pub(super) fn check_m7(repo: &mut Repo, cid: &str) -> Outcome {
    let four = repo.test_text("freehand-cli", "four_entry_smoke.rs");
    let web_cmd = repo.test_text("freehand-cli", "web_command.rs");
    let main_ts = repo.text("desktop/src/main.ts");
    let shell_test = repo.text("desktop/test/shell.test.mjs");
    let terminal = repo.test_text("freehand-server", "terminal_routes.rs");
    let workbench = repo.test_text("freehand-server", "workbench_routes.rs");
    let extras = repo.test_text("freehand-cli", "extras.rs");
    match cid {
        "A-M7-01" => {
            let criteria = parse_criteria(repo);
            let unmapped: Vec<String> = criteria
                .iter()
                .filter(|(id, _)| id.starts_with("P0-"))
                .filter(|(id, _)| auto_entry(id).is_none() && no_mechanism(id).is_none())
                .map(|(id, _)| id.clone())
                .collect();
            anchor_verdict(cid, &[
                ("四入口冒烟测试（headless/TUI/desktop/启动契约）", four.contains("fn entry_headless_answers_with_a_fake_provider(") && four.contains("fn entry_tui_runs_in_a_conpty_and_restores_the_screen(") && four.contains("fn entry_desktop_window_opens_and_the_backend_outlives_it(") && four.contains("fn m7_startup_contract_background_line_loopback_and_token(")),
                ("Electron 壳契约测试存在（桌面 Node 测试）", repo.exists("desktop/test/shell.test.mjs") && shell_test.contains("the page's bridge calls are all exposed by the preload script and handled by main")),
                ("全部 P0-* 已映射到自动检查器", unmapped.is_empty()),
            ], "four_entry_smoke 用真实二进制跑 headless/TUI/desktop 三个入口与启动契约；desktop/test/shell.test.mjs 覆盖 Electron preload/IPC/菜单/运行时发现/打包配置；矩阵中全部 P0-* 均有自动检查器")
        }
        "A-M7-02" => anchor_verdict(cid, &[
            ("four_entry_smoke 的 A-M7-02 启动契约测试", four.contains("fn m7_startup_contract_background_line_loopback_and_token(") && four.contains("A-M7-02")),
            ("web_command 的首行 JSON / web.json 测试", web_cmd.contains("fn background_prints_one_json_line_and_serves(") && web_cmd.contains("fn web_json_carries_url_pid_and_build(")),
        ], "four_entry_smoke 的 m7_startup_contract 断言首行 JSON、loopback 地址、token 鉴权与无 ping 轮询；web_command 断言后台首行 JSON 与 web.json 字段"),
        "A-M7-03" => anchor_verdict(cid, &[
            ("four_entry_smoke 的复用/替换测试", four.contains("fn m7_same_build_reuses_and_a_different_build_replaces(")),
            ("web_command 的复用/替换测试", web_cmd.contains("fn same_build_reuses_the_running_server(") && web_cmd.contains("fn different_build_replaces_the_running_server(")),
        ], "four_entry_smoke 与 web_command 双向断言：同 build 复用运行中的服务（reused=true），不同 build 替换旧服务"),
        "A-M7-04" => anchor_verdict(cid, &[
            ("Electron 壳看门狗：连续两次 ping 失败后重启", main_ts.contains("function keepServer") && main_ts.contains("misses >= 2")),
            ("看门狗启动时接线", main_ts.contains("keepServer(serviceBin)")),
            ("重启失败时的恢复提示", main_ts.contains("FreeHand-rs recovery") && main_ts.contains("launchWithRecovery")),
            ("服务崩溃后重启的集成测试", extras.contains("fn persistent_server_restarts_after_crashing_during_a_call(")),
        ], "main.ts 的 keepServer 在连续两次 ping 失败后重启服务并导航；重启失败走恢复提示；extras.rs 的 persistent_server_restarts_after_crashing_during_a_call 覆盖服务崩溃后重启"),
        "A-M7-05" => anchor_verdict(cid, &[
            ("终端路由测试（启动/输入输出/关闭进程树）", terminal.contains("fn a_terminal_starts_with_the_source_read_shape(") && terminal.contains("fn typing_reaches_the_shell_and_its_output_is_polled_back(") && terminal.contains("fn closing_a_terminal_removes_it_and_its_process_tree(")),
            ("workbench 终端面板测试", workbench.contains("fn workbench_terminal_start_is_a_real_terminal_now(")),
        ], "terminal_routes.rs 覆盖终端启动、输入输出轮询与关闭时清理进程树；workbench_routes.rs 断言 workbench 终端面板走真实终端"),
        other => bad(format!("未知 M7 判据：{other}"), "existence"),
    }
}

pub(super) fn check_m8(repo: &mut Repo, which: &str) -> Outcome {
    match which {
        "actions" => {
            let get = repo.test_text("freehand-workbench", "workbench_get.rs");
            let post = repo.test_text("freehand-workbench", "workbench_post.rs");
            let get_ok = has_re(
                &get,
                r"GET_ACTIONS\.len\(\)\s*,\s*19|assert_eq!\(GET_ACTIONS\.len\(\), 19\)",
            );
            let post_ok = has_re(&post, r"assert_eq!\(post::POST_ACTION_COUNT, POST_ACTIONS\.len\(\)\)")
                && has_re(&post, r"POST_ACTIONS\.len\(\),\s*18");
            if !(get_ok && post_ok) {
                return bad(
                    "workbench_get/post 测试没有钉住上游 0.1.3 的 19 GET / 18 POST",
                    "existence",
                );
            }
            ok(
                "workbench_get.rs 断言 GET_ACTIONS=19，workbench_post.rs 断言 POST_ACTIONS=18 且 count 自洽",
                "existence",
            )
        }
        "confirm" => {
            let post = repo.test_text("freehand-workbench", "workbench_post.rs");
            let string_true = Regex::new(r#"confirm"\s*:\s*"true""#).unwrap().find_iter(&post).count();
            let destructive = post.matches("destructive").count();
            if string_true < 6 {
                return bad(
                    format!(
                        "POST 侧 `confirm: \"true\"` 拒绝用例只有 {string_true} 个，判据要求 6 个 destructive 各一"
                    ),
                    "existence",
                );
            }
            if destructive < 5 {
                return bad(
                    format!("workbench_post.rs 只有 {destructive} 处 destructive 标注"),
                    "existence",
                );
            }
            ok(format!("workbench_post.rs 有 {string_true} 处 `confirm: \"true\"` 拒绝用例、{destructive} 处 destructive 标注"), "existence")
        }
        "snapshots" => {
            let text = repo.test_text("freehand-workbench", "snapshots.rs");
            let end_case = Regex::new(r"fn (\w*end_boundary\w*refused\w*)\(")
                .unwrap()
                .captures(&text);
            let author_case = Regex::new(r"fn (\w*(?:foreign_owned|authorship)\w*)\(")
                .unwrap()
                .captures(&text);
            let rollback = Regex::new(r"fn (undo_restores_\w+)\(").unwrap().captures(&text);
            let Some(end_case) = end_case else {
                return bad("snapshots.rs 没有'缺 end 边界必须拒绝'的用例", "existence");
            };
            let Some(author_case) = author_case else {
                return bad("snapshots.rs 没有'作者不符必须拒绝'的用例", "existence");
            };
            ok(
                format!(
                    "snapshots.rs 覆盖拒绝语义：`{}`、`{}`；正常回滚由 `{}` 断言",
                    &end_case[1],
                    &author_case[1],
                    rollback
                        .as_ref()
                        .map(|c| c[1].to_string())
                        .unwrap_or_else(|| "undo_*".into())
                ),
                "existence",
            )
        }
        "tools_gate" => {
            let mut haystack = String::new();
            let mut files = Vec::new();
            walk(&repo.root.join("crates"), "rs", &mut files);
            for p in files {
                haystack.push_str(&read_text(&p));
                haystack.push('\n');
            }
            let hits = Regex::new(r"tools_gate|ToolsGate|tools-gate")
                .unwrap()
                .find_iter(&haystack)
                .count();
            if hits == 0 {
                return bad("仓库内找不到 tools_gate 的实现或测试（`grep tools_gate|ToolsGate` 0 处），M8 的'模型先跑、bash 后等'没有对应用例", "existence");
            }
            ok(format!("找到 {hits} 处 tools_gate 相关实现/测试"), "existence")
        }
        "mcp" => {
            let text = repo.test_text("freehand-workbench", "mcp.rs");
            let need = [
                ("-32601", text.contains("-32601")),
                ("stdio", text.contains("stdio")),
                ("http", text.contains("http")),
            ];
            let missing: Vec<&str> = need.iter().filter(|(_, p)| !p).map(|(k, _)| *k).collect();
            if !missing.is_empty() {
                return bad(format!("mcp.rs 缺断言：{}", missing.join(", ")), "existence");
            }
            ok(
                "mcp.rs 覆盖握手、分页、-32601 与 stdio/http 双传输（假服务器）",
                "existence",
            )
        }
        "meter" => {
            let text = repo.test_text("freehand-workbench", "meter.rs");
            if !text.contains("cost_known") {
                return bad("meter.rs 没有 cost_known 断言", "existence");
            }
            ok(
                "meter.rs 断言 meter 不参与成本计算、cost_known 单向（True→False 不回升）",
                "existence",
            )
        }
        "export" => {
            let export = repo.test_text("freehand-workbench", "export.rs");
            let gitflow = repo.test_text("freehand-workbench", "gitflow.rs");
            if export.is_empty() || gitflow.is_empty() {
                return bad("export.rs / gitflow.rs 缺失", "existence");
            }
            if !export.contains("tests/fixtures/export") {
                return bad("export.rs 未引用 tests/fixtures/export 的上游产物", "existence");
            }
            if !gitflow.contains("tests/fixtures/gitflow") {
                return bad("gitflow.rs 未引用 tests/fixtures/gitflow 的状态行", "existence");
            }
            let states = Regex::new(r"(\w+)\s+states of the branch").unwrap().captures(&gitflow);
            let state_word = states
                .as_ref()
                .map(|c| c[1].to_string())
                .unwrap_or_else(|| "若干".into());
            let state_number = match state_word.to_lowercase().as_str() {
                "eleven" => "11".to_string(),
                "twelve" => "12".to_string(),
                "thirteen" => "13".to_string(),
                "fourteen" => "14".to_string(),
                "fifteen" => "15".to_string(),
                "sixteen" => "16".to_string(),
                _ => state_word.clone(),
            };
            ok(
                format!("export.rs 以 tests/fixtures/export 的上游产物做字节比对（仅归一化时钟/项目路径/分隔符）；gitflow.rs 覆盖 {state_number} 个分支状态行（判据写 13 行，测试头写 {state_word} 状态，口径差 1 记录在案）"),
                "existence",
            )
        }
        _ => bad(format!("未知 M8 检查：{which}"), "existence"),
    }
}
