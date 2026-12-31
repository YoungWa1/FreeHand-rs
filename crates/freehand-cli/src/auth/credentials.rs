//! Credential storage (`auth.Store`): `auth.json`, `auth.lock`, `host_id`, and API-key resolution.

use super::helpers::{active_account, private_dir, restrict, uuid4};
use super::*;

/// `auth.Store`: `$FREEHAND_HOME` (or a root injected by a test) and the three files under it.
#[derive(Debug, Clone)]
pub struct Store {
    root: PathBuf,
}

impl oauth::LoginStore for Store {
    fn host_id(&self) -> Result<String, AuthError> {
        Store::host_id(self)
    }

    fn active(&self) -> Result<Option<Value>, AuthError> {
        Store::active(self)
    }

    fn load(&self) -> Result<Value, AuthError> {
        Store::load(self)
    }

    fn save(&self, data: &Value) -> Result<(), AuthError> {
        Store::save(self, data)
    }

    fn lock(&self, timeout_ms: u64) -> Result<freehand_core::lock::Guard, AuthError> {
        Store::lock(self, timeout_ms)
    }
}

impl Store {
    /// The person's own tree, `auth.home()` (`auth.home`).
    pub fn new() -> Self {
        Store { root: paths::home() }
    }

    /// A store over another root; the test seam, the same one `Store(root)` gives upstream (`auth.Store`).
    pub fn at(root: impl Into<PathBuf>) -> Self {
        Store { root: root.into() }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// `{root}/auth.json`.
    pub fn path(&self) -> PathBuf {
        paths::auth_json_under(&self.root)
    }

    /// `{root}/auth.lock` — the refresh lock's carrier, always empty (`auth.Store.api_keys`).
    pub fn lock_path(&self) -> PathBuf {
        paths::auth_lock_under(&self.root)
    }

    /// `{root}/host_id` — one `urn:uuid:...` line (`auth.Store.host_id`).
    pub fn host_id_path(&self) -> PathBuf {
        paths::host_id_under(&self.root)
    }

    /// `Store.load`: `{"active": …, "accounts": {…}, "api_keys": {…}}`, with the first two keys defaulted.
    ///
    /// A missing file is an empty document and *not* an error (`auth.Store.load`); a file that is not a JSON object
    /// is an error, because upstream raises there too and carrying on would overwrite credentials it could not read.
    pub fn load(&self) -> Result<Value, AuthError> {
        let path = self.path();
        let mut data = match freehand_core::fsutil::read_text(&path) {
            Ok(text) => serde_json::from_str::<Value>(&text).map_err(|err| {
                AuthError::new(format!(
                    "{} is not valid JSON ({err}). Fix it, or move the file away.",
                    path.display()
                ))
            })?,
            Err(err) if err.kind() == io::ErrorKind::NotFound => Value::Object(Map::new()),
            Err(err) => return Err(AuthError::new(format!("{} cannot be read ({err}).", path.display()))),
        };
        let object = match &mut data {
            Value::Object(map) => map,
            _ => {
                return Err(AuthError::new(format!(
                    "{} must hold a JSON object ({{...}}). Fix it, or move the file away.",
                    path.display()
                )))
            }
        };
        object.entry("active").or_insert(Value::Null);
        object.entry("accounts").or_insert_with(|| Value::Object(Map::new()));
        // R3 (2026-12-18): unseal the credential fields for the caller (Windows DPAPI envelopes, legacy plain
        // values pass through unchanged — `freehand_core::secrets`).
        freehand_core::secrets::reveal_document(&mut data);
        if freehand_core::secrets::has_unrevealed_secrets(&data) {
            return Err(AuthError::new(format!(
                "{} contains a DPAPI-sealed credential that this Windows user cannot unseal (it belongs to another user or is corrupt). Sign in again or restore the file from a backup.",
                path.display()
            )));
        }
        Ok(data)
    }

    /// `Store.save`: `json.dumps(data, indent=1) + "\n"`, written atomically with `0600` (`auth.Store.save`).
    pub fn save(&self, data: &Value) -> Result<(), AuthError> {
        private_dir(&self.root)?;
        // R3: with `FREEHAND_ENCRYPT_AUTH=1` the secret fields are sealed before the document reaches the disk
        // (`freehand_core::secrets`); by default the bytes stay the upstream plain contract (`docs/18` L-79).
        let mut stored = data.clone();
        freehand_core::secrets::protect_for_save(&mut stored, Some(&self.path())).map_err(AuthError::new)?;
        let text = freehand_session::store::py_dumps_indent_ascii(&stored);
        self.write_private(&self.path(), &text)?;
        Ok(())
    }

    /// The active account record, or `None` (`auth.Store.active`).
    pub fn active(&self) -> Result<Option<Value>, AuthError> {
        let data = self.load()?;
        Ok(active_account(&data))
    }

    /// Whether the active account holds a refresh token *and* the plan scope (`auth.Store.active`).
    pub fn has_login(&self) -> bool {
        match self.active() {
            Ok(Some(account)) => {
                py_truthy(account.get("refresh_token").unwrap_or(&Value::Null))
                    && py_truthy(account.get("plan_usage").unwrap_or(&Value::Null))
            }
            _ => false,
        }
    }

    /// `api_keys()`: the saved keys, one per environment-variable name, empty strings dropped.
    ///
    /// An unreadable or corrupt file degrades to `{}` here, as upstream's `except (OSError, ValueError)` does
    /// (`auth.Store.api_keys`): reading keys must not stop a command that only wanted to look.
    pub fn api_keys(&self) -> BTreeMap<String, String> {
        match self.load() {
            Ok(data) => match data.get("api_keys") {
                Some(Value::Object(map)) => map
                    .iter()
                    .filter_map(|(name, value)| {
                        value
                            .as_str()
                            .filter(|key| !key.is_empty())
                            .map(|key| (name.clone(), key.to_string()))
                    })
                    .collect(),
                _ => BTreeMap::new(),
            },
            Err(_) => BTreeMap::new(),
        }
    }

    /// `set_api_key(name, value)`: save or remove one key under the refresh lock; `true` when anything changed.
    pub fn set_api_key(&self, name: &str, value: Option<&str>) -> Result<bool, AuthError> {
        self.set_api_key_with_timeout(name, value, LOCK_TIMEOUT_MS)
    }

    /// [`Store::set_api_key`] with the lock deadline spelled out, so a test can prove a held lock is reported.
    pub fn set_api_key_with_timeout(
        &self,
        name: &str,
        value: Option<&str>,
        timeout_ms: u64,
    ) -> Result<bool, AuthError> {
        let _guard = self.lock(timeout_ms)?;
        let mut data = self.load()?;
        let mut keys = match data.get("api_keys") {
            Some(Value::Object(map)) => map.clone(),
            _ => Map::new(),
        };
        if value.is_none() && !keys.contains_key(name) {
            return Ok(false);
        }
        match value {
            Some(key) => {
                keys.insert(name.to_string(), Value::String(key.to_string()));
            }
            None => {
                keys.remove(name);
            }
        }
        if let Some(object) = data.as_object_mut() {
            object.insert("api_keys".to_string(), Value::Object(keys));
        }
        self.save(&data)?;
        Ok(true)
    }

    /// Take `auth.lock` for a credential read-modify-write (`auth.Store.has_login`).
    ///
    /// The lock file is created under the private root; on Windows this build *does* lock, where Python takes none
    /// (`docs/02-runtime-session-auth.md` §6.3) — an added guarantee, recorded in the module docs.
    pub fn lock(&self, timeout_ms: u64) -> Result<lock::Guard, AuthError> {
        private_dir(&self.root)?;
        lock::acquire_path(&self.lock_path(), timeout_ms).map_err(AuthError::from)
    }

    /// `host_id()`: the stable per-install `urn:uuid:...`, created once (`auth.Store.host_id`).
    pub fn host_id(&self) -> Result<String, AuthError> {
        let path = self.host_id_path();
        if let Ok(text) = freehand_core::fsutil::read_text(&path) {
            let value = text.trim();
            if value.starts_with("urn:uuid:") {
                return Ok(value.to_string());
            }
        }
        private_dir(&self.root)?;
        let value = format!("urn:uuid:{}", uuid4());
        self.write_private(&path, &format!("{value}\n"))?;
        Ok(value)
    }

    /// `_write_private` (`auth.Store._write_private`): private temp file, fsync, rename, `0600`.
    ///
    /// The temporary name carries the process and thread ids, as upstream's does (0.2.1); two threads of one process
    /// writing at once must not share a temporary file.
    pub(super) fn write_private(&self, path: &Path, text: &str) -> Result<(), AuthError> {
        let name = path
            .file_name()
            .map(|part| part.to_string_lossy().into_owned())
            .unwrap_or_else(|| "auth".to_string());
        let tmp = path.with_file_name(private_temp_name(&name));
        let mut options = fs::OpenOptions::new();
        options.write(true).create(true).truncate(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options.open(&tmp)?;
        file.write_all(text.as_bytes())?;
        file.flush()?;
        file.sync_all()?;
        drop(file);
        fs::rename(&tmp, path)?;
        restrict(path, false);
        Ok(())
    }
}

impl Default for Store {
    fn default() -> Self {
        Store::new()
    }
}

/// `f".{name}.{pid}.{threading.get_ident()}.tmp"`: a per-thread temporary name beside the target file.
pub(super) fn private_temp_name(name: &str) -> String {
    let thread = format!("{:?}", std::thread::current().id()).replace(['(', ')'], "");
    format!(".{name}.{}.{thread}.tmp", std::process::id())
}

impl Store {
    /// `Store.access_token(force_refresh)` (`auth.Store.access_token`) over the real HTTPS client and the system clock.
    ///
    /// This is the seam the model-call path reads: a caller that has a `Store` asks for a token and gets one back
    /// whether or not a refresh was needed. `TokenError::NeedLogin` means only `freehand login` can fix it; the
    /// message already tells the person that.
    pub fn access_token(&self, force_refresh: bool) -> Result<String, TokenError> {
        oauth::access_token(self, &oauth::REAL_HTTP, &oauth::SYSTEM_CLOCK, force_refresh)
    }
}

/// The credential a model call would use, in upstream's order: explicit, `api_key_env`, saved (`providers.api_key`,
/// `providers.api_key`).
///
/// Deliberately delegates to [`send::api_key`] rather than repeating the three steps: `send.rs` already owns that
/// contract, and a second copy would drift from it.
pub fn resolve_api_key(
    store: &Store,
    provider: Provider,
    explicit: Option<&str>,
    api_key_env: Option<&str>,
) -> Option<String> {
    let mut cfg = SendConfig::new(provider, Value::Object(Map::new()));
    cfg.api_key = explicit.map(str::to_string);
    if let Some(env) = api_key_env.filter(|name| !name.is_empty()) {
        cfg.api_key_env = Some(env.to_string());
        cfg.stored_api_key = store.api_keys().get(env).cloned();
    }
    // No variable named means no implicit provider key here: callers pass the name only when the address is the
    // provider's own (0.1.5 `providers.key_env`); an explicit token still wins above.
    send::api_key(&cfg)
}

/// `providers.request_key(env_name)` (0.1.6): validate the selected key before it reaches an HTTP header. HTTP header
/// errors can include the entire value, so a non-ASCII or control character rejects it with upstream's sentence.
pub fn validate_api_key(key: Option<String>, env_name: &str) -> Result<Option<String>, String> {
    if let Some(key) = key.as_deref() {
        if key.is_empty() || !key.chars().all(|ch| ch.is_ascii() && !ch.is_ascii_control()) {
            return Err(format!(
                "Invalid API key for {env_name}; check the value for unexpected characters."
            ));
        }
    }
    Ok(key)
}

/// [`resolve_api_key`] followed by [`validate_api_key`]: the CLI's `providers.request_key(env)`.
pub fn request_key(store: &Store, provider: Provider, api_key_env: Option<&str>) -> Result<Option<String>, String> {
    let env_name = api_key_env
        .map(str::to_string)
        .unwrap_or_else(|| provider.api_key_env().to_string());
    let key = resolve_api_key(store, provider, None, api_key_env);
    validate_api_key(key, &env_name)
}
