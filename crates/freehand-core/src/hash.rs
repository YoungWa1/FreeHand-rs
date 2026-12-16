//! SHA-256 as lower-case hex.
//!
//! Four crates used to keep a private copy of this function; two of them (`chat.rs`, `convert.rs`) carried a
//! hand-written SHA-256 because `sha2` was believed to be absent, which it is not. One spelling keeps
//! `transcript_sha`, call-trace blob names and tool-id hashes identical by construction.

use sha2::{Digest, Sha256};

/// `hashlib.sha256(bytes).hexdigest()`: the lower-case hex spelling Python prints.
pub fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(64);
    for byte in digest {
        out.push_str(&format!("{byte:02x}"));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_the_known_digests() {
        assert_eq!(
            sha256_hex(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        // The transcript hashes its bytes, not its characters: a CJK string is UTF-8 on the wire.
        assert_eq!(sha256_hex("中文".as_bytes()).len(), 64);
    }
}
