//! 夹具/golden 的清单与内容哈希（`golden_hashes.json`）。
//!
//! 上游 golden / fixture 是期望值来源；只“存在且非空”不能证明它们没被改过。这里把每个分组下每个文件的
//! sha256 钉在 crate 源码里：缺文件或字节被改都直接 auto-fail（`static`），防止“把期望值改成实现输出”或
//! “删掉 golden 让测试空过”。重新录制上游基线时才更新这张表，且必须同步说明。

use super::*;
use std::sync::OnceLock;

static TABLE: OnceLock<BTreeMap<String, BTreeMap<String, String>>> = OnceLock::new();

/// 读取并缓存 `golden_hashes.json` 的分组表（组名 → 相对路径 → sha256）。
pub(super) fn table() -> &'static BTreeMap<String, BTreeMap<String, String>> {
    TABLE.get_or_init(|| {
        let raw: Value = serde_json::from_str(include_str!("golden_hashes.json")).unwrap_or(Value::Null);
        let mut groups = BTreeMap::new();
        if let Some(nodes) = raw.get("groups").and_then(Value::as_object) {
            for (group, entries) in nodes {
                let mut map = BTreeMap::new();
                if let Some(files) = entries.as_object() {
                    for (path, hash) in files {
                        if let Some(hex) = hash.as_str() {
                            map.insert(path.clone(), hex.to_string());
                        }
                    }
                }
                groups.insert(group.clone(), map);
            }
        }
        groups
    })
}

/// 校验一张（路径 → sha256）表：缺文件、哈希不符都进问题列表。返回 `（文件数, 总字节）`。
pub(super) fn verify_entries(root: &Path, entries: &BTreeMap<String, String>) -> (usize, u64, Vec<String>) {
    let mut problems = Vec::new();
    let mut bytes = 0u64;
    let mut count = 0usize;
    for (rel, expected) in entries {
        match std::fs::read(root.join(rel)) {
            Ok(data) => {
                count += 1;
                bytes += data.len() as u64;
                let actual = sha256_hex(&data);
                if actual != *expected {
                    problems.push(format!(
                        "{rel} 内容哈希不符（期望 {}… 实际 {}…）",
                        short(expected, 12),
                        short(&actual, 12)
                    ));
                }
            }
            Err(_) => problems.push(format!("{rel} 缺失")),
        }
    }
    (count, bytes, problems)
}

/// 校验一个命名分组；通过时返回给证据串用的摘要，失败时返回 `auto-fail`。
pub(super) fn check_group(root: &Path, cid: &str, group: &str) -> Result<String, Outcome> {
    let Some(entries) = table().get(group) else {
        return Err(bad(
            format!("golden_hashes.json 没有分组 {group}（{cid} 的期望值来源无法校验）"),
            "static",
        ));
    };
    if entries.is_empty() {
        return Err(bad(format!("golden_hashes.json 分组 {group} 为空"), "static"));
    }
    let (count, bytes, problems) = verify_entries(root, entries);
    if !problems.is_empty() {
        let shown: Vec<String> = problems.iter().take(6).cloned().collect();
        let more = if problems.len() > 6 {
            format!("（另有 {} 处）", problems.len() - 6)
        } else {
            String::new()
        };
        return Err(bad(
            format!(
                "{cid} 的 golden/fixture 清单或内容哈希校验失败（{} 处）：{}{more}",
                problems.len(),
                shown.join("；")
            ),
            "static",
        ));
    }
    Ok(format!(
        "{group} 分组 {count} 个 golden 文件（共 {bytes} 字节）清单与 sha256 全部匹配"
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn scratch(tag: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|age| age.as_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!("fh-hash-{tag}-{}-{nanos}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn verify_entries_accepts_an_intact_file_and_rejects_tamper_or_missing() {
        let dir = scratch("entries");
        let file = dir.join("golden.txt");
        std::fs::write(&file, b"expected bytes").unwrap();
        let mut entries = BTreeMap::new();
        entries.insert("golden.txt".to_string(), sha256_hex(b"expected bytes"));
        let (count, bytes, problems) = verify_entries(&dir, &entries);
        assert_eq!(count, 1);
        assert_eq!(bytes, 14);
        assert!(problems.is_empty(), "{problems:?}");

        std::fs::write(&file, b"tampered bytes").unwrap();
        let (_, _, problems) = verify_entries(&dir, &entries);
        assert_eq!(problems.len(), 1, "tamper must be reported: {problems:?}");
        assert!(problems[0].contains("哈希不符"), "{problems:?}");

        std::fs::remove_file(&file).unwrap();
        let (count, _, problems) = verify_entries(&dir, &entries);
        assert_eq!(count, 0);
        assert_eq!(problems.len(), 1);
        assert!(problems[0].contains("缺失"), "{problems:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn check_group_fails_closed_for_unknown_group_missing_and_tampered_golden() {
        let dir = scratch("group");
        assert!(
            check_group(&dir, "A-TEST-01", "no-such-group").is_err(),
            "unknown group must fail"
        );
        // An empty tree has none of the real pinned files: every group must fail with missing files.
        let outcome = check_group(&dir, "A-TEST-01", "fixtures").unwrap_err();
        assert_eq!(outcome.status, FAIL);
        assert!(outcome.evidence.contains("缺失"), "{}", outcome.evidence);
        // A tampered copy of a real pinned fixture fails even though the file exists.
        let real = repo_root_for_tests();
        let rel = table()["fixtures"].keys().next().expect("fixtures group is non-empty");
        let target = dir.join(rel);
        std::fs::create_dir_all(target.parent().unwrap()).unwrap();
        let mut data = std::fs::read(real.join(rel)).unwrap();
        data.push(b' ');
        std::fs::write(&target, data).unwrap();
        let (_, _, problems) = verify_entries(&dir, &table()["fixtures"]);
        assert!(
            problems.iter().any(|p| p.contains(rel) && p.contains("哈希不符")),
            "{problems:?}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn repo_root_for_tests() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
    }

    #[test]
    fn pinned_table_covers_the_core_fixture_manifest() {
        let real = repo_root_for_tests();
        let entries = &table()["fixtures"];
        let (count, _, problems) = verify_entries(&real, entries);
        assert!(
            problems.is_empty(),
            "repo fixtures drifted from the pinned table: {problems:?}"
        );
        assert_eq!(count, entries.len());
        assert!(entries.contains_key("tests/fixtures/GENERATORS.json"));
        assert!(entries.contains_key("tests/fixtures/harbor_cost.json"));
        assert!(entries.contains_key("tests/fixtures/pricing.json"));
    }
}
