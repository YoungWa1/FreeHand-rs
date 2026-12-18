//! Credential sealing for `auth.json` (R3 / `docs/audit/Z` 2026-12-18).
//!
//! `auth.json` stores API keys (`api_keys`) and OAuth token fields (`access_token`, `refresh_token`, `id_token`).
//! On Windows each value is sealed with DPAPI (`CryptProtectData`, current-user scope) and stored as
//! `dpapi:v1:<base64>`; reading accepts both sealed values and legacy plain text, so an existing `auth.json`
//! keeps working and is migrated on the next save. Other platforms keep the plain value (the file's `0600` mode
//! and directory ACL are the protection there — `docs/26-security.md`).
//!
//! The rules live here, beside the file format's other pure helpers, so the CLI `Store`, the provider-side
//! ChatGPT token reader and the agent's key lookup all decode the same way.

use serde_json::Value;

/// The envelope prefix of a DPAPI-sealed value (`dpapi:v1:<base64>`).
pub const DPAPI_PREFIX: &str = "dpapi:v1:";

/// Account fields that hold secrets (the refresh flow keeps all three).
const TOKEN_FIELDS: [&str; 3] = ["access_token", "refresh_token", "id_token"];

/// Seal `value` for storage: Windows seals a non-empty plain value with DPAPI and returns `dpapi:v1:<base64>`;
/// elsewhere (or if sealing fails) the value is stored as it is. An empty value or one already sealed is returned
/// unchanged.
pub fn protect(value: &str) -> String {
    if value.is_empty() || value.starts_with(DPAPI_PREFIX) {
        return value.to_string();
    }
    #[cfg(windows)]
    {
        if let Some(blob) = dpapi::protect(value.as_bytes()) {
            use base64::Engine as _;
            return format!(
                "{DPAPI_PREFIX}{}",
                base64::engine::general_purpose::STANDARD.encode(blob)
            );
        }
    }
    value.to_string()
}

/// Read a stored value: a `dpapi:v1:` envelope is unsealed; anything else is legacy plain text and comes back
/// unchanged. `None` means a sealed value could not be unsealed (a different Windows user, a corrupt envelope).
pub fn reveal(value: &str) -> Option<String> {
    let Some(encoded) = value.strip_prefix(DPAPI_PREFIX) else {
        return Some(value.to_string());
    };
    #[cfg(windows)]
    {
        use base64::Engine as _;
        let blob = base64::engine::general_purpose::STANDARD.decode(encoded).ok()?;
        let plain = dpapi::unprotect(&blob)?;
        String::from_utf8(plain).ok()
    }
    #[cfg(not(windows))]
    {
        let _ = encoded;
        None
    }
}

/// Unseal the secret fields of an `auth.json` document in place (`api_keys` values and the token fields of every
/// account). Returns whether anything changed.
pub fn reveal_document(document: &mut Value) -> bool {
    transform_secrets(document, |value| reveal(value).unwrap_or_else(|| value.to_string()))
}

/// Seal the secret fields of an `auth.json` document in place. Returns whether anything changed.
pub fn protect_document(document: &mut Value) -> bool {
    transform_secrets(document, protect)
}

/// Whether saving seals the secret fields: `FREEHAND_ENCRYPT_AUTH=1` (or `true`/`dpapi`). Off by default, so
/// `auth.json` keeps the upstream byte contract with the Python runtime (`docs/18` L-79); reading always accepts
/// sealed values, whichever way the file was written.
pub fn sealing_enabled() -> bool {
    std::env::var("FREEHAND_ENCRYPT_AUTH")
        .map(|value| {
            matches!(
                value.trim().to_ascii_lowercase().as_str(),
                "1" | "true" | "yes" | "dpapi"
            )
        })
        .unwrap_or(false)
}

/// Seal on save only when [`sealing_enabled`] is true; otherwise the document is left as it is (upstream bytes).
pub fn protect_document_if_enabled(document: &mut Value) -> bool {
    if sealing_enabled() {
        protect_document(document)
    } else {
        false
    }
}

fn transform_secrets(document: &mut Value, transform: impl Fn(&str) -> String) -> bool {
    let Some(root) = document.as_object_mut() else {
        return false;
    };
    let mut changed = false;
    if let Some(Value::Object(keys)) = root.get_mut("api_keys") {
        for value in keys.values_mut() {
            if let Some(text) = value.as_str() {
                let next = transform(text);
                if next != text {
                    *value = Value::String(next);
                    changed = true;
                }
            }
        }
    }
    if let Some(Value::Object(accounts)) = root.get_mut("accounts") {
        for account in accounts.values_mut() {
            let Some(map) = account.as_object_mut() else {
                continue;
            };
            for field in TOKEN_FIELDS {
                let Some(Value::String(text)) = map.get(field).cloned() else {
                    continue;
                };
                let next = transform(&text);
                if next != text {
                    map.insert(field.to_string(), Value::String(next));
                    changed = true;
                }
            }
        }
    }
    changed
}

#[cfg(windows)]
mod dpapi {
    //! The two DPAPI calls (`crypt32`) and `LocalFree` (`kernel32`), current-user scope, no UI prompt.

    use std::ffi::c_void;
    use std::ptr;

    #[repr(C)]
    struct DataBlob {
        cb_data: u32,
        pb_data: *mut u8,
    }

    #[link(name = "crypt32")]
    extern "system" {
        fn CryptProtectData(
            p_in: *const DataBlob,
            sz_desc: *const u16,
            p_entropy: *const DataBlob,
            pv_reserved: *mut c_void,
            p_prompt: *mut c_void,
            flags: u32,
            p_out: *mut DataBlob,
        ) -> i32;
        fn CryptUnprotectData(
            p_in: *const DataBlob,
            ppsz_name: *mut *mut u16,
            p_entropy: *const DataBlob,
            pv_reserved: *mut c_void,
            p_prompt: *mut c_void,
            flags: u32,
            p_out: *mut DataBlob,
        ) -> i32;
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn LocalFree(hmem: *mut c_void) -> *mut c_void;
    }

    const CRYPTPROTECT_UI_FORBIDDEN: u32 = 0x1;

    /// Take ownership of a DPAPI output blob: copy it and free it.
    ///
    /// SAFETY: `blob` is the `DataBlob` an API call just filled (non-null `pb_data` of `cb_data` bytes, allocated
    /// by the API with `LocalAlloc`), and `LocalFree` is the matching release.
    unsafe fn take_blob(blob: &DataBlob) -> Option<Vec<u8>> {
        if blob.pb_data.is_null() || blob.cb_data == 0 {
            return None;
        }
        // SAFETY: the API guarantees `pb_data` points at `cb_data` readable bytes.
        let bytes = std::slice::from_raw_parts(blob.pb_data, blob.cb_data as usize).to_vec();
        // SAFETY: `LocalFree` on the pointer the API allocated (it is not used again).
        LocalFree(blob.pb_data as *mut c_void);
        Some(bytes)
    }

    pub fn protect(plain: &[u8]) -> Option<Vec<u8>> {
        let input = DataBlob {
            cb_data: plain.len() as u32,
            pb_data: plain.as_ptr() as *mut u8,
        };
        let mut output = DataBlob {
            cb_data: 0,
            pb_data: ptr::null_mut(),
        };
        // SAFETY: `input` describes the readable slice `plain`; `output` is a valid out-parameter; optional
        // parameters are null; `CRYPTPROTECT_UI_FORBIDDEN` keeps the call silent under a service/shell thread.
        let ok = unsafe {
            CryptProtectData(
                &input,
                ptr::null(),
                ptr::null(),
                ptr::null_mut(),
                ptr::null_mut(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            )
        };
        if ok == 0 {
            return None;
        }
        // SAFETY: the call succeeded, so `output` is a valid `LocalAlloc`ed blob owned by us.
        unsafe { take_blob(&output) }
    }

    pub fn unprotect(sealed: &[u8]) -> Option<Vec<u8>> {
        let input = DataBlob {
            cb_data: sealed.len() as u32,
            pb_data: sealed.as_ptr() as *mut u8,
        };
        let mut output = DataBlob {
            cb_data: 0,
            pb_data: ptr::null_mut(),
        };
        // SAFETY: `input` describes the readable slice `sealed`; `output` is a valid out-parameter; no name,
        // entropy or prompt is requested; the UI flag keeps the call silent.
        let ok = unsafe {
            CryptUnprotectData(
                &input,
                ptr::null_mut(),
                ptr::null(),
                ptr::null_mut(),
                ptr::null_mut(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            )
        };
        if ok == 0 {
            return None;
        }
        // SAFETY: the call succeeded, so `output` is a valid `LocalAlloc`ed blob owned by us.
        unsafe { take_blob(&output) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn protect_and_reveal_round_trip() {
        let plain = "sk-test-123";
        let sealed = protect(plain);
        #[cfg(windows)]
        {
            assert_ne!(sealed, plain, "DPAPI seals the value");
            assert!(sealed.starts_with(DPAPI_PREFIX));
            assert_eq!(reveal(&sealed).as_deref(), Some(plain));
        }
        #[cfg(not(windows))]
        assert_eq!(sealed, plain);
        assert_eq!(reveal("plain-value").as_deref(), Some("plain-value"));
        assert_eq!(protect(&sealed), sealed);
        assert_eq!(protect(""), "");
        assert_eq!(reveal("").as_deref(), Some(""));
    }

    #[test]
    fn documents_round_trip_through_the_envelope() {
        let mut doc = json!({
            "active": "a",
            "accounts": {"a": {"refresh_token": "r", "access_token": "t", "plan_usage": true, "expires_at": 1}},
            "api_keys": {"K": "sk", "EMPTY": ""}
        });
        protect_document(&mut doc);
        #[cfg(windows)]
        {
            assert!(doc["api_keys"]["K"].as_str().unwrap_or("").starts_with(DPAPI_PREFIX));
            assert!(doc["accounts"]["a"]["refresh_token"]
                .as_str()
                .unwrap_or("")
                .starts_with(DPAPI_PREFIX));
            assert_eq!(
                doc["accounts"]["a"]["plan_usage"],
                json!(true),
                "non-secret fields stay as they are"
            );
            assert_eq!(doc["accounts"]["a"]["expires_at"], json!(1));
        }
        assert!(reveal_document(&mut doc), "unsealing changes the values back");
        assert!(!reveal_document(&mut doc), "a second pass changes nothing");
        assert_eq!(doc["api_keys"]["K"], json!("sk"));
        assert_eq!(doc["accounts"]["a"]["refresh_token"], json!("r"));
        assert_eq!(doc["accounts"]["a"]["access_token"], json!("t"));
        assert_eq!(doc["accounts"]["a"]["plan_usage"], json!(true));
    }

    #[test]
    fn a_sealed_value_that_cannot_be_unsealed_stays_as_it_was() {
        // A corrupt envelope (or one sealed by another Windows user) does not reveal and is left in place.
        let mut doc = json!({"api_keys": {"K": "dpapi:v1:AAAA"}});
        assert!(!reveal_document(&mut doc));
        assert_eq!(doc["api_keys"]["K"], json!("dpapi:v1:AAAA"));
        assert_eq!(reveal("dpapi:v1:not-base64!!"), None);
        assert_eq!(reveal("dpapi:v1:"), None);
    }
}
