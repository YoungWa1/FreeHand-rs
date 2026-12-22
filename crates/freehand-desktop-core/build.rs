//! Build-time guard for the update-signing key.
//!
//! `UPDATE_PUBKEY_HEX` ships as the development public key until a release replaces it. A release built without
//! replacing it would accept manifests signed by whoever holds the development seed, so the build prints a loud
//! cargo warning (visible in CI logs and local builds) instead of letting the state pass unnoticed.

use std::path::Path;

fn quoted(source: &str, name: &str) -> Option<String> {
    let start = source.find(&format!("const {name}: &str = \""))? + format!("const {name}: &str = \"").len();
    let rest = &source[start..];
    let end = rest.find('"')?;
    Some(rest[..end].to_string())
}

fn main() {
    println!("cargo:rerun-if-changed=src/update_signature.rs");
    if std::env::var("PROFILE").unwrap_or_default() != "release" {
        return;
    }
    let Ok(source) = std::fs::read_to_string(Path::new("src/update_signature.rs")) else {
        return;
    };
    let key = quoted(&source, "UPDATE_PUBKEY_HEX").or_else(|| quoted(&source, "DEVELOPMENT_PUBKEY_HEX"));
    let dev = quoted(&source, "DEVELOPMENT_PUBKEY_HEX");
    match (key, dev) {
        (Some(key), Some(dev)) if key.eq_ignore_ascii_case(&dev) => {
            println!(
                "cargo:warning=freehand-desktop-core: UPDATE_PUBKEY_HEX is still the DEVELOPMENT public key; \
                 replace it (or point it at the release-key constant) before publishing this release"
            );
        }
        _ => {}
    }
}
