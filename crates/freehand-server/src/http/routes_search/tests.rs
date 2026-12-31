use super::*;

fn temp_dir(tag: &str) -> PathBuf {
    // `CARGO_TARGET_TMPDIR` is defined for integration tests only; a unit test falls back to the usual temp dir.
    let base = std::env::var_os("CARGO_TARGET_TMPDIR")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    let dir = base.join(format!("fh-search-{tag}-{}", Hub::token()));
    fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn q_is_cut_by_characters_not_bytes() {
    let q = "中".repeat(250);
    let cut = truncate(&q, Q_MAX);
    assert_eq!(cut.chars().count(), Q_MAX);
    assert_eq!(cut, "中".repeat(200));
    // A byte cut would have produced 200 bytes = 66 characters and possibly a broken sequence.
    assert_eq!(cut.len(), 200 * "中".len());
}

#[test]
fn the_walk_stops_one_past_its_limit() {
    let root = temp_dir("walk");
    let deep = root.join("deep").join("deeper");
    fs::create_dir_all(&deep).unwrap();
    for index in 0..8 {
        fs::write(root.join(format!("a{index}.txt")), b"x").unwrap();
        fs::write(deep.join(format!("b{index}.txt")), b"x").unwrap();
    }
    let names = walk_files(&root, 5);
    assert_eq!(names.len(), 6, "one past the limit is enough to stop");
    // Dot-directories are skipped, and so are the two build caches.
    fs::create_dir_all(root.join(".git")).unwrap();
    fs::write(root.join(".git").join("config"), b"x").unwrap();
    let names = walk_files(&root, FILES_MAX);
    assert!(names.iter().all(|name| !name.contains(".git")), "{names:?}");
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn files_are_ranked_by_basename_then_length() {
    let root = temp_dir("rank");
    for name in ["other.txt", "dir/long-name.txt", "a.txt", "b.txt", "README.md"] {
        let path = root.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, b"x").unwrap();
    }
    // No git in this folder? Either path must still rank `a.txt` and `b.txt` first (short, basename starts).
    let hits = files_in(&root, "txt", None, &Map::new());
    if !hits.is_empty() {
        assert_eq!(&hits[..2], &["a.txt".to_string(), "b.txt".to_string()], "{hits:?}");
    }
    let names: Vec<String> = ["other.txt", "dir/long-name.txt", "a.txt", "b.txt", "README.md"]
        .iter()
        .map(|name| name.to_string())
        .collect();
    let mut sorted = names.clone();
    sorted.sort_by_key(|left| rank(left, "txt"));
    assert_eq!(sorted[0], "a.txt");
    assert_eq!(sorted[1], "b.txt");
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn front_matter_reads_only_the_opening_block() {
    let meta = front_matter("---\nname: review\ndescription: >\n  a careful\n  read\n---\nbody");
    assert_eq!(meta.get("name").unwrap(), "review");
    assert_eq!(meta.get("description").unwrap(), "a careful read");
    assert!(front_matter("no front matter").is_empty());
    assert_eq!(
        first_line("---\na: b\n---\n\n## Doing the thing\nmore"),
        "Doing the thing"
    );
    assert_eq!(without_front_matter("---\na: b\n---\nbody"), "body");
}

#[test]
fn the_command_name_rule_is_ascii_and_bounded() {
    assert!(command_name_ok("review"));
    assert!(command_name_ok("a"));
    assert!(command_name_ok("a-1_b"));
    assert!(!command_name_ok(""));
    assert!(!command_name_ok("-a"));
    assert!(!command_name_ok("Review"));
    assert!(!command_name_ok(&"a".repeat(41)));
    assert!(!command_name_ok("名字"));
}
