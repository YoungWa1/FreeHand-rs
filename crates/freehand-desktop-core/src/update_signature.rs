//! Update-manifest signatures (R2 / `docs/audit/Z` 2026-12-18).
//!
//! A release publishes `update-manifest.json` (the version and each installer asset's SHA-256) beside a detached
//! ed25519 signature `update-manifest.json.sig` (hex, 128 characters). The shell carries the public key and, when
//! a release publishes the manifest, verifies it and checks the installer against the manifest's SHA-256.
//! Since 2026-12-23 the manifest is optional for automatic installs: a release without one is checked against its
//! asset digest (`sha256` in the feed), and an update with neither is installed without a digest check.
//! `FREEHAND_ALLOW_UNSIGNED_UPDATE=1` remains the explicit switch for local installers and non-release URLs.

use ring::signature::{UnparsedPublicKey, ED25519};
use serde_json::Value;

/// The manifest asset published beside the installer in a GitHub release.
pub const MANIFEST_ASSET: &str = "update-manifest.json";
/// The detached ed25519 signature of [`MANIFEST_ASSET`] (hex, 128 characters).
pub const MANIFEST_SIG_ASSET: &str = "update-manifest.json.sig";

/// The development public key (ed25519, 32 bytes hex). The matching private key never lives in the repository
/// (`tools/release.ps1` reads it from the PEM file named by `FREEHAND_UPDATE_SIGN_KEY`), and
/// `FREEHAND_UPDATE_PUBKEY` overrides this key for tests and local feeds (debug builds only).
pub const DEVELOPMENT_PUBKEY_HEX: &str = "f1c47e5cdca70f1a4e4caa6b36ff53b8ca9b1576e991d9c6e1e04e0b0c6cb06a";

/// The key this build verifies update manifests with. It is the development key until a release replaces it; the
/// package build's `build.rs` warns when a release is built with the placeholder still in place.
pub const UPDATE_PUBKEY_HEX: &str = DEVELOPMENT_PUBKEY_HEX;

/// Whether this build still verifies updates with the development key (the release checklist reads this).
pub fn update_public_key_is_development() -> bool {
    UPDATE_PUBKEY_HEX.eq_ignore_ascii_case(DEVELOPMENT_PUBKEY_HEX)
}

/// Decode hex text (surrounding whitespace allowed) into bytes.
pub fn decode_hex(text: &str) -> Option<Vec<u8>> {
    let text = text.trim();
    if !text.len().is_multiple_of(2) {
        return None;
    }
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len() / 2);
    let mut i = 0;
    while i < bytes.len() {
        let hi = (bytes[i] as char).to_digit(16)?;
        let lo = (bytes[i + 1] as char).to_digit(16)?;
        out.push(((hi << 4) | lo) as u8);
        i += 2;
    }
    Some(out)
}

/// The public key to verify with: `FREEHAND_UPDATE_PUBKEY` (hex) when it names a 32-byte key, else the embedded
/// [`UPDATE_PUBKEY_HEX`].
pub fn update_public_key() -> Vec<u8> {
    // An override key is a development aid only (F73): a release build always verifies with the embedded key, so
    // inheriting FREEHAND_UPDATE_PUBKEY from the environment cannot swap it.
    #[cfg(debug_assertions)]
    if let Some(key) = std::env::var("FREEHAND_UPDATE_PUBKEY")
        .ok()
        .and_then(|value| decode_hex(&value))
        .filter(|key| key.len() == 32)
    {
        return key;
    }
    decode_hex(UPDATE_PUBKEY_HEX).unwrap_or_default()
}

/// Verify `manifest` bytes against a detached hex ed25519 signature; on success return the parsed JSON manifest.
pub fn verify_manifest(manifest: &[u8], signature_hex: &str, pubkey: &[u8]) -> Result<Value, String> {
    let signature = decode_hex(signature_hex).ok_or_else(|| "the update manifest signature is not hex".to_string())?;
    if signature.len() != 64 {
        return Err(format!(
            "the update manifest signature has {} bytes, expected 64",
            signature.len()
        ));
    }
    if pubkey.len() != 32 {
        return Err("the update public key is not 32 bytes".to_string());
    }
    UnparsedPublicKey::new(&ED25519, pubkey)
        .verify(manifest, &signature)
        .map_err(|_| "the update manifest signature does not match: refusing to install this update".to_string())?;
    serde_json::from_slice(manifest).map_err(|error| format!("the update manifest is not JSON: {error}"))
}

/// The expected SHA-256 of an installer asset in a verified manifest (`{version, assets:[{name, sha256}]}`).
pub fn manifest_sha256(manifest: &Value, asset_name: &str) -> Option<String> {
    manifest.get("assets")?.as_array()?.iter().find_map(|asset| {
        let name = asset.get("name")?.as_str()?;
        let sha = asset.get("sha256")?.as_str()?;
        (name.eq_ignore_ascii_case(asset_name) && !sha.is_empty()).then(|| sha.to_string())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A test-only seed (32 bytes) and the public key it derives to (`Ed25519KeyPair` does not expose the public
    /// key; the constant was computed from the same seed with Node's crypto).
    const TEST_SEED: [u8; 32] = [7u8; 32];
    const TEST_PUBKEY_HEX: &str = "ea4a6c63e29c520abef5507b132ec5f9954776aebebe7b92421eea691446d22c";

    fn test_public_key() -> Vec<u8> {
        decode_hex(TEST_PUBKEY_HEX).expect("test public key")
    }

    fn signed(manifest: &[u8]) -> String {
        let key = ring::signature::Ed25519KeyPair::from_seed_unchecked(&TEST_SEED).expect("key");
        let signature = key.sign(manifest);
        signature.as_ref().iter().map(|byte| format!("{byte:02x}")).collect()
    }

    #[test]
    fn a_signed_manifest_verifies_and_its_asset_sha256_is_found() {
        let bytes = br#"{"version":"0.1.5.44","assets":[{"name":"FreeHand_0.1.5.44_x64-setup.exe","sha256":"aa"}]}"#;
        let signature = signed(bytes);
        let manifest = verify_manifest(bytes, &signature, &test_public_key()).expect("verifies");
        assert_eq!(manifest["version"], "0.1.5.44");
        assert_eq!(
            manifest_sha256(&manifest, "freehand_0.1.5.44_X64-SETUP.exe").as_deref(),
            Some("aa")
        );
    }

    #[test]
    fn a_tampered_manifest_or_signature_is_refused() {
        let bytes = br#"{"version":"0.1.5.44","assets":[]}"#;
        let signature = signed(bytes);
        let public = test_public_key();
        let tampered = br#"{"version":"9.9.9","assets":[]}"#;
        assert!(verify_manifest(tampered, &signature, &public).is_err());
        assert!(verify_manifest(bytes, "not-hex", &public).is_err());
        assert!(verify_manifest(bytes, &"00".repeat(64), &public).is_err());
        assert!(verify_manifest(bytes, &signature, &[0u8; 16]).is_err());
    }

    #[test]
    fn the_embedded_public_key_is_a_32_byte_key() {
        // The placeholder is a valid 32-byte key, so a release built without replacing it would verify manifests
        // signed by the holder of the development seed; the build script warns about exactly that state.
        assert_eq!(
            update_public_key_is_development(),
            UPDATE_PUBKEY_HEX == DEVELOPMENT_PUBKEY_HEX
        );
        let key = decode_hex(UPDATE_PUBKEY_HEX).expect("hex");
        assert_eq!(key.len(), 32);
        let public = update_public_key();
        assert_eq!(public.len(), 32);
        assert_eq!(decode_hex("abzz"), None);
    }
}
