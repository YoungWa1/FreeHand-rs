//! Guard the file-by-file 0.1.5 refactor ledger against upstream drift.
//!
//! The ledger (`docs/audit/0.1.5-file-by-file-refactor.md`) lists 46 modules. This test recomputes the same
//! inventory from the canonical 0.1.5 checkout (`FREEHAND_UPSTREAM_0_1_5` or
//! `E:\Agent\FreeHand\FreeHand-0.1.5`); it is ignored unless requested, because the checkout is an optional local
//! dependency. When run without the checkout it fails loudly instead of passing silently.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use serde_json::Value;

fn sha256_hex(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    hasher.finalize().iter().map(|byte| format!("{byte:02x}")).collect()
}

fn count_functions(text: &str) -> usize {
    text.lines()
        .filter(|line| {
            let trimmed = line.trim_start();
            trimmed.starts_with("def ") || trimmed.starts_with("async def ")
        })
        .count()
}

#[test]
#[ignore = "requires a local FreeHand 0.1.5 checkout (FREEHAND_UPSTREAM_0_1_5 or E:\\Agent\\FreeHand\\FreeHand-0.1.5)"]
fn upstream_0_1_5_manifest_matches_the_refactor_ledger() {
    let base = std::env::var_os("FREEHAND_UPSTREAM_0_1_5")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"E:\Agent\FreeHand\FreeHand-0.1.5"));
    let nested = base.join("src").join("freehand");
    let root = if nested.is_dir() { nested } else { base };
    assert!(
        root.is_dir(),
        "FreeHand 0.1.5 checkout not found at {} (set FREEHAND_UPSTREAM_0_1_5)",
        root.display()
    );
    let root = root.as_path();
    let fixture: Value = serde_json::from_str(
        &fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/upstream_0_1_5_manifest.json"))
            .expect("manifest fixture"),
    )
    .expect("manifest json");
    let expected: BTreeMap<String, (u64, usize, String)> = fixture
        .as_array()
        .expect("array")
        .iter()
        .map(|row| {
            (
                row["path"].as_str().expect("path").to_string(),
                (
                    row["lines"].as_u64().expect("lines"),
                    row["functions"].as_u64().expect("functions") as usize,
                    row["sha256"].as_str().expect("sha").to_string(),
                ),
            )
        })
        .collect();

    let mut found: BTreeMap<String, (u64, usize, String)> = BTreeMap::new();
    fn walk(dir: &Path, root: &Path, out: &mut BTreeMap<String, (u64, usize, String)>) {
        for entry in fs::read_dir(dir).expect("read").flatten() {
            let path = entry.path();
            if path.is_dir() {
                walk(&path, root, out);
            } else if path.extension().and_then(|ext| ext.to_str()) == Some("py") {
                let bytes = fs::read(&path).expect("read");
                let text = String::from_utf8_lossy(&bytes);
                let relative = path
                    .strip_prefix(root)
                    .expect("relative")
                    .to_string_lossy()
                    .replace(char::from(92), "/");
                out.insert(
                    relative,
                    (
                        text.lines().count() as u64 + u64::from(!text.is_empty()),
                        count_functions(&text),
                        sha256_hex(&bytes),
                    ),
                );
            }
        }
    }
    walk(root, root, &mut found);
    assert_eq!(found.len(), expected.len(), "module count changed");
    assert_eq!(
        found, expected,
        "a 0.1.5 module changed; update the ledger and this fixture deliberately"
    );
}
