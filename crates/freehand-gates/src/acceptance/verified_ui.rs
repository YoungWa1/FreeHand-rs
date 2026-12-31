//! 桌面壳 / IPC / 拖拽 / 打包 / 前端判据（`P0-SH-*` / `P0-IPC-*` / `P0-DR-*` / `P0-PK-*` / `P0-FE-*`）。
//!
//! 口径：只有**真正执行**的测试/库函数才算 auto-pass：
//! * `P0-SH-01/02/03`：`four_entry_smoke::entry_desktop_window_opens_and_the_backend_outlives_it`（真实 Electron 窗口
//!   + 真实后端进程）；如果在没有交互式桌面/已有实例运行时按策略跳过，记 `manual` 并把跳过原因写出来；
//! * `P0-PK-02/03/04`：`desktop/test/{updates,background-updates}.test.mjs`（真实执行更新验签、篡改拒绝、自动检查
//!   与后台安装逻辑），要求 `desktop/dist/build-manifest.json` 与 `desktop/src/**/*.ts` 的内容哈希一致；
//! * `P0-FE-02`：`tools/web-tests` 的 dom/i18n/turn-fold/frontend-state 测试 + `turn_engine` 集成测试。
//!
//! 其余需要交互式桌面窗口、系统对话框、真实拖拽/粘贴、安装包安装卸载的条目明确记 `manual` 并写清所需环境；
//! 不用“源码里存在字符串”冒充通过。

use super::*;
use std::rc::Rc;

fn p0_manual(cid: &str, what: &str, environment: &str, script: &str) -> Outcome {
    let mut reason = format!("{cid} 需{what}；门禁无法在无头环境观察该行为。所需环境：{environment}。");
    if !script.is_empty() {
        reason.push_str(&format!("可执行检查：{script}。"));
    }
    manual(reason, "")
}

/// 按 `desktop/dist/build-manifest.json` 的源文件 sha256 判断 dist 是否由当前 `desktop/src/**/*.ts` 构建而来。
fn desktop_dist_check(src: &Path, dist: &Path) -> Result<(), String> {
    let mut files = Vec::new();
    crate::util::walk(src, "ts", &mut files);
    if files.is_empty() {
        return Err("desktop/src 下没有 .ts 源文件".to_string());
    }
    let manifest_path = dist.join("build-manifest.json");
    let manifest_text = std::fs::read_to_string(&manifest_path).map_err(|error| {
        format!("无法读取 desktop/dist/build-manifest.json（{error}）；需要执行 npm run build --prefix desktop")
    })?;
    let manifest: Value = serde_json::from_str(&manifest_text)
        .map_err(|error| format!("desktop/dist/build-manifest.json 不是合法 JSON：{error}"))?;
    if manifest.get("schema").and_then(Value::as_u64) != Some(1) {
        return Err(
            "desktop/dist/build-manifest.json 的 schema 不是 1；需要重新执行 npm run build --prefix desktop"
                .to_string(),
        );
    }
    let sources = manifest
        .get("sources")
        .and_then(Value::as_object)
        .ok_or_else(|| "desktop/dist/build-manifest.json 缺少 sources 对象".to_string())?;
    let mut seen = std::collections::BTreeSet::new();
    for path in files {
        let relative = path
            .strip_prefix(src)
            .unwrap_or(&path)
            .to_string_lossy()
            .replace('\\', "/");
        let key = format!("src/{relative}");
        seen.insert(key.clone());
        let bytes = std::fs::read(&path).map_err(|error| format!("无法读取 {key}：{error}"))?;
        let actual = crate::util::sha256_hex(&bytes);
        match sources.get(&key).and_then(Value::as_str) {
            None => {
                return Err(format!(
                    "desktop/dist/build-manifest.json 未列出 {key}（新增源文件）；需要重新执行 npm run build --prefix desktop"
                ))
            }
            Some(expected) if expected != actual => {
                return Err(format!(
                    "desktop/dist/build-manifest.json 中 {key} 的哈希与当前源码不一致（dist 已过期）；需要重新执行 npm run build --prefix desktop"
                ))
            }
            Some(_) => {}
        }
        let js_rel = format!("{}.js", relative.strip_suffix(".ts").unwrap_or(&relative));
        if !dist.join(&js_rel).is_file() {
            return Err(format!(
                "desktop/dist/{js_rel} 缺失（需要先在 CI desktop job 执行 npm ci && npm run build）"
            ));
        }
    }
    if let Some(stale) = sources.keys().find(|key| !seen.contains(key.as_str())) {
        return Err(format!(
            "desktop/dist/build-manifest.json 列出了已不存在的源文件 {stale}；需要重新执行 npm run build --prefix desktop"
        ));
    }
    Ok(())
}

/// `desktop/dist/*.js` 必须存在且与 `desktop/src/**/*.ts` 的内容哈希一致（CI desktop job 先 `npm ci && npm run build`）。
fn desktop_dist_ready(root: &Path) -> Result<(), String> {
    let src = root.join("desktop/src");
    if !src.is_dir() {
        return Err(format!("无法读取 desktop/src：{} 不存在", src.display()));
    }
    desktop_dist_check(&src, &root.join("desktop/dist"))
}

struct NodeFile {
    dir: &'static str,
    file: &'static str,
    names: &'static [&'static str],
}

fn node_parts(repo: &Repo, files: &[NodeFile]) -> Vec<RunPart<'static>> {
    let mut parts = Vec::new();
    for spec in files {
        let run: Rc<TestRun> = repo.runner.node_file(spec.dir, spec.file);
        parts.push(RunPart { run, names: spec.names });
    }
    parts
}

pub(super) fn check_p0_ui(root: &Path, repo: &mut Repo, cid: &str) -> Outcome {
    match cid {
        "P0-SH-01" | "P0-SH-02" | "P0-SH-03" => {
            let what = match cid {
                "P0-SH-01" => "Electron 窗口出现、标题含 FreeHand-rs、页面加载服务 URL",
                "P0-SH-02" => "页面内 /api/ping 返回真实后端数据",
                _ => "关闭窗口后后端进程仍存活、/api/ping 仍 200",
            };
            let names: &[&str] = &["entry_desktop_window_opens_and_the_backend_outlives_it"];
            let suite = repo.runner.cargo_suite("freehand-cli", CargoTarget::Test("four_entry_smoke"));
            suite_outcome(cid, &format!("{what}（真实 Electron 壳 + 后端进程）"), suite, names)
        }
        "P0-SH-04" => p0_manual(
            cid,
            "启动已打包 Electron 壳两次并核对 requestSingleInstanceLock 交棒（进程数不增、窗口聚焦到已有实例）",
            "Windows 交互式桌面会话、无其他 FreeHand 实例、已构建 desktop/dist-app/win-unpacked",
            "pwsh -NoProfile -File tools/acceptance/desktop-runtime.ps1 -Scenario single-instance",
        ),
        "P0-SH-06" => p0_manual(
            cid,
            "杀掉后端进程并观察 keepServer 在连续 2 次 ping 失败后 60s 内重启服务、页面重放恢复",
            "Windows 交互式桌面会话、已构建 desktop/dist-app/win-unpacked、可观察窗口与 web.json",
            "pwsh -NoProfile -File tools/acceptance/desktop-runtime.ps1 -Scenario watchdog",
        ),
        "P0-SH-05" => bad(
            "P0-SH-05 应由 exec_web 真实服务检查处理（建模错误：走到了 p0_ui 分派）".to_string(),
            "static",
        ),
        "P0-IPC-01" => desktop_node_check(
            root,
            repo,
            cid,
            "preload 暴露 platform/quitFreehand 与主进程通道注册（electron mock）",
            &[NodeFile {
                dir: "desktop",
                file: "test/ipc-main.test.mjs",
                names: &[
                    "P0-IPC-01: preload exposes platform per OS and quitFreehand only on Windows",
                    "P0-IPC-01/platform: main registers every preload channel and only Windows registers quit-freehand",
                ],
            }],
        ),
        "P0-IPC-02" => p0_manual(
            cid,
            "页面调用 pickFolder() 并操作系统目录选择对话框（选择/取消）核对返回路径或 null",
            "交互式桌面 + 可编程目录选择对话框（Windows UI 自动化或人工）",
            "人工或 UI 自动化操作 dialog.showOpenDialog",
        ),
        "P0-IPC-03" => p0_manual(
            cid,
            "页面调用 setShortcuts(keys) 并实际按一次快捷键观察对应命令触发",
            "交互式桌面 + 已构建 Electron 壳（菜单/快捷键事件）",
            "",
        ),
        "P0-IPC-04" => p0_manual(
            cid,
            "页面调用 saveAs(name) 并在保存对话框后核对文件确实写入且内容一致",
            "交互式桌面 + 系统保存对话框（人工或 UI 自动化选择路径）",
            "",
        ),
        "P0-IPC-05" => p0_manual(
            cid,
            "页面调用 restartService() 后 60s 内 /api/ping 的 pid 变化",
            "交互式桌面 + 已构建 Electron 壳与 freehand 运行时（重启链路服务侧已由 web_command::restart_changes_port_and_token 覆盖，Electron IPC 路径需真实壳）",
            "",
        ),
        "P0-IPC-06" => desktop_node_check(
            root,
            repo,
            cid,
            "checkUpdates 返回结构并忽略页面传入的安装 URL（electron mock）",
            &[NodeFile {
                dir: "desktop",
                file: "test/ipc-main.test.mjs",
                names: &["P0-IPC-06: checkUpdates returns the upstream-shaped status and installUpdate ignores page-supplied URLs"],
            }],
        ),
        "P0-IPC-07" | "P0-IPC-08" => desktop_node_check(
            root,
            repo,
            cid,
            "saveUIState/ackUIState 落盘与确认（electron mock）",
            &[NodeFile {
                dir: "desktop",
                file: "test/ipc-main.test.mjs",
                names: &["P0-IPC-07/08: saveUIState writes draft recovery (+ mirrors auto-check) and ackUIState acknowledges it"],
            }],
        ),
        "P0-IPC-09" | "P0-IPC-10" => desktop_node_check(
            root,
            repo,
            cid,
            "lastFolder/rememberFolder 仅保留存在目录、null 清除（electron mock）",
            &[NodeFile {
                dir: "desktop",
                file: "test/ipc-main.test.mjs",
                names: &["P0-IPC-09/10: rememberFolder/lastFolder persist only existing directories and null clears the choice"],
            }],
        ),
        "P0-IPC-11" => p0_manual(
            cid,
            "页面调用 attention()/focus() 并观察窗口闪烁/置前",
            "交互式桌面 + 可观察窗口焦点/闪烁",
            "",
        ),
        "P0-IPC-12" => p0_manual(
            cid,
            "页面调用 notify(title, body, id, look) 观察通知窗口内容与点击置前",
            "交互式桌面 + 可观察通知窗口与点击",
            "",
        ),
        "P0-IPC-13" => p0_manual(
            cid,
            "页面调用 pathFor/thumbnailFor/onCommand 并核对拖入文件路径、缩略图与菜单 (name, value)",
            "交互式桌面 + 真实文件拖拽/菜单命令事件",
            "",
        ),
        "P0-IPC-14" => desktop_node_check(
            root,
            repo,
            cid,
            "语言设置持久化 zh/en 并重建菜单标签（electron mock）",
            &[NodeFile {
                dir: "desktop",
                file: "test/ipc-main.test.mjs",
                names: &["P0-IPC-14: language messages persist zh/en and rebuild the menu labels"],
            }],
        ),
        "P0-DR-01" => p0_manual(
            cid,
            "在 GUI 中拖入单个文件并核对附件带正确绝对路径",
            "交互式桌面 + 文件管理器拖拽（Electron webUtils.getPathForFile 需真实 File 路径）",
            "",
        ),
        "P0-DR-02" => p0_manual(
            cid,
            "在 GUI 中一次拖入多个文件并核对每个路径与顺序",
            "交互式桌面 + 真实多文件拖拽",
            "",
        ),
        "P0-DR-03" => p0_manual(
            cid,
            "在 GUI 中拖入文件夹并核对只作为路径进入附件、不递归读取内容",
            "交互式桌面 + 真实目录拖拽",
            "",
        ),
        "P0-DR-04" => p0_manual(
            cid,
            "通过页面 #attach 文件选择器选择二进制文件并核对附件带路径",
            "交互式桌面 + 系统文件选择对话框（人工或 UI 自动化）",
            "",
        ),
        "P0-DR-05" => p0_manual(
            cid,
            "在 GUI 中粘贴图片并核对图片进入附件且缩略图正常",
            "交互式桌面 + 系统剪贴板图片 + 可观察页面缩略图",
            "",
        ),
        "P0-PK-01" => p0_manual(
            cid,
            "产出安装包并在一次性 Windows 环境安装、启动、卸载并核对无残留进程",
            "Windows 打包机（Node 24 + npm ci --prefix desktop + electron-builder + NSIS makensis）与一次性安装/卸载环境",
            "desktop/scripts/build-desktop.ps1 && desktop/scripts/package-exe.ps1，然后安装包静默安装/卸载核对",
        ),
        "P0-PK-02" => {
            let updated = [
                NodeFile { dir: "desktop", file: "test/updates.test.mjs", names: &[
                    "a GitHub release maps to the feed shape and keeps signed manifest URLs",
                    "a signed manifest verifies against the expected key and a tampered manifest or signature is refused",
                    "a signed newer update is offered, downloaded, verified and kept for restart",
                    "a verified download stops the service before launching the installer, clears nothing yet and ignores its URL",
                ]},
                NodeFile { dir: "desktop", file: "test/background-updates.test.mjs", names: &[
                    "background: a newer release is downloaded into the private cache and becomes ready on Windows",
                    "background: apply waits for an idle service, saves drafts, stops it and installs silently",
                ]},
            ];
            desktop_node_check(root, repo, cid, "更新检测/下载/签名与摘要校验/安装器启动", &updated)
        }
        "P0-PK-03" => {
            let updated = [
                NodeFile { dir: "desktop", file: "test/updates.test.mjs", names: &[
                    "a signed manifest verifies against the expected key and a tampered manifest or signature is refused",
                    "a mismatched digest is discarded together with its private temp directory",
                    "an update with neither a signed manifest nor a feed SHA-256 is refused before download",
                    "a foreign release URL is refused for automatic installation",
                    "installer paths are limited to the updates folder or temp directory",
                    "a packaged build without a release key refuses a signed manifest instead of using the dev key",
                ]},
                NodeFile { dir: "desktop", file: "test/background-updates.test.mjs", names: &[
                    "background: a cached file that fails verification is downloaded again; a bad download is never queued",
                ]},
            ];
            desktop_node_check(root, repo, cid, "篡改产物/伪签名/无摘要时拒绝安装并丢弃下载物", &updated)
        }
        "P0-PK-04" => {
            let updated = [
                NodeFile { dir: "desktop", file: "test/updates.test.mjs", names: &[
                    "automatic checks default on and only an explicit off value disables them",
                    "the automatic-update decision covers signed, unsigned, older, disabled and pending updates",
                    "an unsigned newer update is not offered or downloaded by the automatic check",
                    "turning automatic checks off makes no request at all",
                    "an older release is never offered",
                ]},
                NodeFile { dir: "desktop", file: "test/background-updates.test.mjs", names: &[
                    "background: unusable feeds are skipped without downloading",
                ]},
            ];
            desktop_node_check(root, repo, cid, "启动自动检查决策（签名/资产摘要/关闭/旧版本均安静）", &updated)
        }
        "P0-FE-01" => {
            let parity = check_web_parity(root, repo);
            if parity.status != PASS {
                return bad(format!("P0-FE-01 源侧 web/ 与上游一致性不通过：{}", parity.evidence), "static");
            }
            let reason = format!(
                "P0-FE-01 需对比打包产物里的 web/ 与上游：源侧 vendored web/ 已与上游逐一 SHA256 对上（{}），打包脚本拷贝同一目录，但门禁不能产出安装包去解包核对。所需环境：Windows 打包机（ npm ci --prefix desktop + electron-builder + NSIS ）执行 package-exe.ps1 后解包 resources/app.asar 或安装目录 electron/web 与上游逐文件比对。",
                parity.evidence
            );
            manual(reason, "")
        }
        "P0-FE-02" => {
            if !root.join("tools/web-tests/node_modules/jsdom").is_dir() {
                return manual(
                    "P0-FE-02 的前端测试需要 jsdom：tools/web-tests/node_modules 未安装。所需环境：Node 24 + `npm ci --prefix tools/web-tests`（CI js job）",
                    "",
                );
            }
            let web: &[NodeFile] = &[
                NodeFile { dir: "tools/web-tests", file: "dom.test.mjs", names: &["markdown and code blocks escape model- and file-authored HTML"] },
                NodeFile { dir: "tools/web-tests", file: "i18n.test.mjs", names: &["interface strings switch to Chinese and back"] },
                NodeFile { dir: "tools/web-tests", file: "turn-fold.test.mjs", names: &["K-1: a plain reply inside the live turn box survives the end-of-turn fold"] },
                NodeFile { dir: "tools/web-tests", file: "frontend-state.test.mjs", names: &["a failed send restores by conversation and never assigns over newer input"] },
            ];
            let turn: &[&str] = &["a_message_starts_a_turn_and_the_page_sees_the_sequence"];
            let mut parts = node_parts(repo, web);
            let turn_run = repo.runner.cargo("freehand-server", CargoTarget::Test("turn_engine"), turn);
            parts.push(RunPart { run: turn_run, names: turn });
            combine_runs(cid, "浏览器端核心路径（DOM/i18n/折叠/状态 + turn 引擎事件序列）", parts)
        }
        other => bad(format!("未知 P0 判据：{other}"), "static"),
    }
}

fn desktop_node_check(root: &Path, repo: &Repo, cid: &str, summary: &str, files: &[NodeFile]) -> Outcome {
    if let Err(reason) = desktop_dist_ready(root) {
        return manual(format!("{cid} 的桌面更新测试未运行：{reason}"), "");
    }
    combine_runs(cid, summary, node_parts(repo, files))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn desktop_fixture(tag: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|age| age.as_nanos())
            .unwrap_or(0);
        let root = std::env::temp_dir().join(format!("fh-desktop-dist-{tag}-{}-{nanos}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("desktop/src")).unwrap();
        std::fs::create_dir_all(root.join("desktop/dist")).unwrap();
        root
    }

    fn write_manifest(root: &Path, sources: &[(&str, &str)]) {
        let map: serde_json::Map<String, Value> = sources
            .iter()
            .map(|(key, hash)| (key.to_string(), serde_json::json!(hash)))
            .collect();
        let manifest = serde_json::json!({"schema": 1, "sources": map});
        std::fs::write(root.join("desktop/dist/build-manifest.json"), manifest.to_string()).unwrap();
    }

    #[test]
    fn desktop_dist_manifest_detects_fresh_stale_unlisted_and_missing_outputs() {
        let root = desktop_fixture("manifest");
        let desktop = root.join("desktop");
        let ts = b"export const x = 1;\n";
        std::fs::write(desktop.join("src/updates.ts"), ts).unwrap();
        std::fs::write(desktop.join("dist/updates.js"), b"exports.x = 1;\n").unwrap();
        write_manifest(&root, &[("src/updates.ts", &crate::util::sha256_hex(ts))]);
        assert!(desktop_dist_ready(&root).is_ok(), "fresh manifest must pass");

        // Source edited without rebuilding: the stored sha256 no longer matches.
        std::fs::write(desktop.join("src/updates.ts"), b"export const x = 2;\n").unwrap();
        let stale = desktop_dist_ready(&root).unwrap_err();
        assert!(stale.contains("哈希与当前源码不一致"), "{stale}");
        std::fs::write(desktop.join("src/updates.ts"), ts).unwrap();

        // New source file not listed in the manifest.
        std::fs::write(desktop.join("src/new.ts"), b"export {};\n").unwrap();
        std::fs::write(desktop.join("dist/new.js"), b"").unwrap();
        let unlisted = desktop_dist_ready(&root).unwrap_err();
        assert!(unlisted.contains("未列出 src/new.ts"), "{unlisted}");
        std::fs::remove_file(desktop.join("src/new.ts")).unwrap();
        std::fs::remove_file(desktop.join("dist/new.js")).unwrap();

        // Compiled output missing.
        std::fs::remove_file(desktop.join("dist/updates.js")).unwrap();
        let missing = desktop_dist_ready(&root).unwrap_err();
        assert!(missing.contains("dist/updates.js 缺失"), "{missing}");
        std::fs::write(desktop.join("dist/updates.js"), b"exports.x = 1;\n").unwrap();

        // Manifest missing altogether.
        std::fs::remove_file(desktop.join("dist/build-manifest.json")).unwrap();
        let no_manifest = desktop_dist_ready(&root).unwrap_err();
        assert!(no_manifest.contains("build-manifest.json"), "{no_manifest}");
        let _ = std::fs::remove_dir_all(&root);
    }
}
