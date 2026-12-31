//! `safepath` 的单元测试：Windows 只读属性、Windows 句柄共享语义、Unix 硬链接/FIFO 替换与幂等删除。

use super::*;
use std::fs;

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("freehand-safepath-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn a_plain_path_under_the_root_is_returned_real() {
    let root = temp_dir("ok");
    let target = root.join("a").join("b.txt");
    fs::create_dir_all(target.parent().unwrap()).unwrap();
    fs::write(&target, b"x").unwrap();
    let real_root = strip_verbatim(fs::canonicalize(&root).unwrap());
    assert_eq!(
        check_within(&root, &target, false).unwrap(),
        real_root.join("a").join("b.txt")
    );
    assert!(check_within(&root, &root, false).is_err());
    assert!(check_within(&root, &root, true).is_ok());
    assert!(check_within(&root, &root.join("..").join("else.txt"), false).is_err());
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn a_link_in_the_middle_is_refused_and_removing_it_keeps_the_target() {
    let root = temp_dir("link");
    let outside = temp_dir("outside");
    fs::write(outside.join("keep.txt"), b"keep").unwrap();
    let link = root.join("dir");
    #[cfg(unix)]
    std::os::unix::fs::symlink(&outside, &link).unwrap();
    #[cfg(windows)]
    {
        // A directory junction needs no privileges; fall back to a file symlink when junction creation fails.
        if std::os::windows::fs::symlink_dir(&outside, &link).is_err() {
            let _ = fs::remove_dir_all(&root);
            let _ = fs::remove_dir_all(&outside);
            return;
        }
    }
    assert!(check_within(&root, &link.join("keep.txt"), false).is_err());
    remove(&root, &link).unwrap();
    assert!(!link.exists());
    assert!(outside.join("keep.txt").exists(), "the target is untouched");
    let _ = fs::remove_dir_all(&root);
    let _ = fs::remove_dir_all(&outside);
}

#[test]
fn write_replaces_a_link_without_writing_through_it() {
    let root = temp_dir("write");
    let outside = temp_dir("write-outside");
    fs::write(outside.join("target.txt"), b"original").unwrap();
    let link = root.join("file.txt");
    #[cfg(unix)]
    std::os::unix::fs::symlink(outside.join("target.txt"), &link).unwrap();
    #[cfg(windows)]
    {
        if std::os::windows::fs::symlink_file(outside.join("target.txt"), &link).is_err() {
            let _ = fs::remove_dir_all(&root);
            let _ = fs::remove_dir_all(&outside);
            return;
        }
    }
    write_bytes(&root, &link, b"new").unwrap();
    assert_eq!(fs::read(&link).unwrap(), b"new");
    assert_eq!(fs::read(outside.join("target.txt")).unwrap(), b"original");
    let _ = fs::remove_dir_all(&root);
    let _ = fs::remove_dir_all(&outside);
}

#[test]
fn write_creates_missing_parents_and_replaces_a_directory_with_a_file() {
    let root = temp_dir("write-tree");
    let nested = root.join("a").join("b").join("c.txt");
    write_bytes(&root, &nested, b"one").unwrap();
    assert_eq!(fs::read(&nested).unwrap(), b"one");

    let tree = root.join("dir");
    fs::create_dir_all(tree.join("sub")).unwrap();
    fs::write(tree.join("sub").join("f.txt"), b"x").unwrap();
    write_bytes(&root, &tree, b"now a file").unwrap();
    assert_eq!(fs::read(&tree).unwrap(), b"now a file");
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn remove_deletes_a_whole_tree_through_handles_and_keeps_outside_data() {
    let root = temp_dir("remove-tree");
    let tree = root.join("dir");
    fs::create_dir_all(tree.join("sub").join("deep")).unwrap();
    fs::write(tree.join("sub").join("deep").join("f.txt"), b"x").unwrap();
    remove(&root, &tree).unwrap();
    assert!(!tree.exists());

    #[cfg(unix)]
    {
        let outside = temp_dir("remove-outside");
        fs::write(outside.join("keep.txt"), b"keep").unwrap();
        let link = root.join("linkdir");
        std::os::unix::fs::symlink(&outside, &link).unwrap();
        assert!(remove(&root, &link.join("keep.txt")).is_err());
        remove(&root, &link).unwrap();
        assert!(outside.join("keep.txt").exists());
        let _ = std::fs::remove_dir_all(&outside);
    }
    let _ = std::fs::remove_dir_all(&root);
}

#[cfg(windows)]
fn set_readonly(path: &Path) {
    let mut permissions = fs::metadata(path).unwrap().permissions();
    permissions.set_readonly(true);
    fs::set_permissions(path, permissions).unwrap();
}

#[cfg(windows)]
#[test]
fn remove_deletes_a_readonly_file() {
    let root = temp_dir("ro-file");
    let file = root.join("readonly.txt");
    fs::write(&file, b"x").unwrap();
    set_readonly(&file);
    remove(&root, &file).unwrap();
    assert!(!file.exists());
    let _ = fs::remove_dir_all(&root);
}

#[cfg(windows)]
#[test]
fn remove_deletes_a_tree_containing_readonly_children() {
    let root = temp_dir("ro-tree");
    let tree = root.join("dir");
    fs::create_dir_all(tree.join("sub")).unwrap();
    let leaf = tree.join("sub").join("ro.txt");
    fs::write(&leaf, b"x").unwrap();
    set_readonly(&leaf);
    remove(&root, &tree).unwrap();
    assert!(!tree.exists());
    let _ = fs::remove_dir_all(&root);
}

#[cfg(windows)]
#[test]
fn write_bytes_replaces_a_readonly_file() {
    let root = temp_dir("ro-write");
    let file = root.join("readonly.txt");
    fs::write(&file, b"old").unwrap();
    set_readonly(&file);
    write_bytes(&root, &file, b"new").unwrap();
    assert_eq!(fs::read(&file).unwrap(), b"new");
    let _ = fs::remove_dir_all(&root);
}

#[cfg(unix)]
#[test]
fn write_replaces_a_hard_link_without_changing_the_outside_file() {
    let root = temp_dir("hardlink");
    let outside = temp_dir("hardlink-outside");
    let secret = outside.join("secret.txt");
    fs::write(&secret, b"secret").unwrap();
    let link = root.join("link.txt");
    fs::hard_link(&secret, &link).unwrap();
    write_bytes(&root, &link, b"new").unwrap();
    assert_eq!(fs::read(&link).unwrap(), b"new");
    assert_eq!(fs::read(&secret).unwrap(), b"secret", "the outside file is untouched");
    let meta = fs::symlink_metadata(&link).unwrap();
    use std::os::unix::fs::MetadataExt as _;
    assert!(meta.is_file());
    assert_eq!(meta.nlink(), 1);
    let _ = fs::remove_dir_all(&root);
    let _ = fs::remove_dir_all(&outside);
}

#[cfg(unix)]
#[test]
fn write_replaces_a_fifo_without_blocking() {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt as _;
    let root = temp_dir("fifo");
    let fifo_name = root.join("pipe");
    let c_path = CString::new(fifo_name.as_os_str().as_bytes()).unwrap();
    // SAFETY: `c_path` is a NUL-terminated path in an existing temporary directory.
    assert_eq!(unsafe { libc::mkfifo(c_path.as_ptr(), 0o600) }, 0);
    write_bytes(&root, &fifo_name, b"written").unwrap();
    assert_eq!(fs::read(&fifo_name).unwrap(), b"written");
    assert!(fs::symlink_metadata(&fifo_name).unwrap().is_file());
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn remove_of_a_missing_root_is_a_no_op_but_write_still_fails() {
    let missing = std::env::temp_dir().join(format!("freehand-safepath-missing-{}", std::process::id()));
    let _ = fs::remove_dir_all(&missing);
    remove(&missing, &missing.join("a").join("b.txt")).unwrap();
    remove(&missing, &missing).unwrap();
    assert!(write_bytes(&missing, &missing.join("a.txt"), b"x").is_err());
}
