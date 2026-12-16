//! `A-M9-01` — the four path rules exercised against the real filesystem, not only against string literals.
//!
//! `tests/paths.rs` pins the expected spellings (measured against Python 3.14 on this machine). This file asks the
//! other question: does the code hold when the path comes from `canonicalize`, from a differently-cased spelling, or
//! from a drive-relative name the process never normalised? Each test therefore creates a real directory and lets
//! Windows answer.
//!
//! The four rules, one anchor per rule:
//!
//! 1. `\\?\` — `canonicalize` really does add it on Windows; [`resolve`] really does take it off.
//! 2. UNC — `\\?\UNC\server\share` is the same path as `\\server\share`, and the two leading separators survive.
//! 3. Case — a lower-cased spelling reaches the real directory and compares equal to the on-disk spelling.
//! 4. Drive-relative — `C:relative` lands on `C:`, not on the process's current drive.

use std::path::{Path, PathBuf};

use freehand_core::paths::{
    absolute_from_drive_relative, compare_key_for, normalize_path, normalize_path_for, resolve, same_path,
    strip_verbatim,
};

/// A scratch directory under `CARGO_TARGET_TMPDIR`, removed before use so a rerun starts clean.
fn scratch(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("paths-fs").join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create scratch");
    dir
}

/// Rule 1, real: the platform hands out verbatim paths; the normal form must not keep the prefix.
#[cfg(windows)]
#[test]
fn canonicalize_really_adds_the_verbatim_prefix_and_resolve_removes_it() {
    let dir = scratch("verbatim");
    let sub = dir.join("sub");
    std::fs::create_dir_all(&sub).expect("create sub");
    std::fs::write(sub.join("file.txt"), b"x").expect("write");

    let canonical = std::fs::canonicalize(&sub).expect("canonicalize");
    let canonical_text = canonical.to_string_lossy().into_owned();
    assert!(
        canonical_text.starts_with(r"\\?\"),
        "the Windows canonical form is expected to be verbatim; got {canonical_text}"
    );

    let resolved = resolve(&sub).to_string_lossy().into_owned();
    assert!(
        !resolved.starts_with(r"\\?\"),
        "resolve must strip the prefix it was handed: {resolved}"
    );
    assert_eq!(
        resolved,
        strip_verbatim(&canonical_text),
        "resolve must agree with strip_verbatim"
    );

    // A missing tail keeps its spelling but still loses the prefix (`resolve(strict=False)`).
    let missing = resolve(&sub.join("not-yet").join("file.txt"))
        .to_string_lossy()
        .into_owned();
    assert!(!missing.starts_with(r"\\?\"), "verbatim prefix leaked: {missing}");
    assert!(missing.ends_with(r"\sub\not-yet\file.txt"), "got {missing}");

    let _ = std::fs::remove_dir_all(&dir);
}

/// Rule 2, real input: the verbatim UNC form and the ordinary one are one path, and both spellings are left with
/// exactly two leading separators.
#[test]
fn the_verbatim_unc_form_and_the_plain_unc_form_are_the_same_path() {
    let verbatim = r"\\?\UNC\localhost\C$\Windows";
    let plain = r"\\localhost\C$\Windows";

    assert_eq!(strip_verbatim(verbatim), plain);
    assert_eq!(normalize_path_for(verbatim, true), plain);
    assert_eq!(normalize_path_for(plain, true), plain);
    assert!(same_path(verbatim, plain), "the two spellings must compare equal");
    assert_eq!(compare_key_for(verbatim, true), compare_key_for(plain, true));

    // Repeated separators collapse, but the pair that opens a UNC path is not a repeat.
    assert_eq!(normalize_path(r"\\\\localhost\\C$\Windows"), plain);
    // A device path is not a UNC path and is not rewritten into one.
    assert_eq!(normalize_path(r"\\.\COM1"), r"\\.\COM1");
    // The verbatim strip is platform-independent (a Windows path is also parsed on a Unix host); only the separator
    // and case rules depend on the platform.
    assert_eq!(normalize_path_for(verbatim, false), plain);
}

/// Rule 3, real: Windows resolves a differently-cased spelling to the directory that exists, and the comparison key
/// says the two spellings are one path. `canonicalize` preserves the on-disk spelling, so the resolved tail proves the
/// kernel, not the test, did the folding.
#[cfg(windows)]
#[test]
fn a_lower_cased_spelling_reaches_the_real_directory_and_compares_equal() {
    let dir = scratch("case");
    let real = dir.join("CaseDir").join("Inner");
    std::fs::create_dir_all(&real).expect("create");

    let spelled_lower = format!("{}\\casedir\\inner", dir.display());
    let resolved = resolve(Path::new(&spelled_lower)).to_string_lossy().into_owned();
    let on_disk = std::fs::canonicalize(&real)
        .expect("canonicalize")
        .to_string_lossy()
        .into_owned();
    let on_disk_plain = strip_verbatim(&on_disk);

    assert_eq!(
        resolved, on_disk_plain,
        "the kernel's spelling is the resolved spelling"
    );
    assert!(resolved.ends_with(r"\CaseDir\Inner"), "got {resolved}");
    assert!(same_path(&spelled_lower, &on_disk_plain));
    assert_eq!(
        compare_key_for(&spelled_lower, true),
        compare_key_for(&on_disk_plain, true)
    );
    assert_ne!(compare_key_for(r"C:\a", true), compare_key_for(r"C:\b", true));

    let _ = std::fs::remove_dir_all(&dir);
}

/// Rule 4, real: `C:foo` is bound to drive C, so the process's own working directory must not be used. The gate's
/// working directory is on `E:`, which is exactly the case that exposes a wrong implementation.
#[cfg(windows)]
#[test]
fn a_drive_relative_name_lands_on_its_own_drive_not_on_the_process_drive() {
    let cwd = std::env::current_dir().expect("current dir");
    let cwd_text = cwd.to_string_lossy().into_owned();
    assert!(
        !cwd_text.to_ascii_lowercase().starts_with("c:"),
        "this assertion needs a working directory outside C:, got {cwd_text}"
    );

    let resolved = resolve(Path::new("C:relative")).to_string_lossy().into_owned();
    assert_eq!(
        resolved, r"C:\relative",
        "`C:relative` must not follow the process to {cwd_text}"
    );
    assert!(Path::new(&resolved).is_absolute());
    assert!(!resolved.starts_with(r"\\?\"));
    assert!(!resolved.contains('.'), "no dot segments may survive: {resolved}");

    let root = resolve(Path::new("C:")).to_string_lossy().into_owned();
    assert_eq!(root, r"C:\", "`C:` alone is that drive's current directory");

    // With a known directory on the same drive, the injected rule is the one that applies (no process state).
    assert_eq!(
        absolute_from_drive_relative(r"C:work\sub", Some(Path::new(r"C:\Users\Ada"))),
        PathBuf::from(r"C:\Users\Ada\work\sub")
    );
}

/// The rules compose on a real path: mixed separators are unified in the resolved form, and a trailing separator is
/// gone while the drive root keeps it.
#[cfg(windows)]
#[test]
fn resolve_unifies_the_separators_of_a_real_directory() {
    let dir = scratch("separators");
    let sub = dir.join("sub");
    std::fs::create_dir_all(&sub).expect("create sub");

    let mixed = format!("{}/sub/", dir.display().to_string().replace('\\', "/"));
    let resolved = resolve(Path::new(&mixed)).to_string_lossy().into_owned();
    assert!(!resolved.contains('/'), "mixed separators survived: {resolved}");
    assert!(!resolved.ends_with('\\'), "a trailing separator survived: {resolved}");
    assert!(resolved.ends_with(r"\sub"), "got {resolved}");
    assert_eq!(normalize_path(r"C:\"), r"C:\", "the drive root keeps its separator");

    let _ = std::fs::remove_dir_all(&dir);
}
