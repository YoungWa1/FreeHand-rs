use super::*;

// ----------------------------------------------------------------------------------------------------------------------
// auth.json (`runtime/auth.py`'s `Store`, cut to the three reads these routes make)

/// `auth.Store` over the hub's FreeHand home: `active`/`accounts`/`api_keys` in `auth.json`.
pub(crate) struct AuthStore {
    pub(super) path: PathBuf,
}

impl AuthStore {
    pub(crate) fn new(hub: &Hub) -> Self {
        AuthStore {
            path: freehand_session::paths::auth_json_under(&hub.freehand_home()),
        }
    }

    /// `auth.Store._locked()`: the same `auth.lock` the CLI `Store` takes, held across every read-modify-write
    /// of `auth.json` so a refresh or key save cannot overwrite another writer's rotated tokens (F42).
    pub(crate) fn lock(&self) -> Result<freehand_core::lock::Guard, RouteError> {
        let lock_path = self.path.with_file_name("auth.lock");
        if let Some(parent) = lock_path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        freehand_core::lock::acquire_path(&lock_path, 10_000).map_err(|error| {
            RouteError::api(
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("{} cannot be locked ({error}).", self.path.display()),
            )
        })
    }

    /// `Store.load` (`auth.Store.load`): a missing file is an empty document; one that is not an object is an error,
    /// because carrying on would overwrite credentials it could not read.
    pub(crate) fn load(&self) -> Result<Map<String, Value>, RouteError> {
        let text = match freehand_core::fsutil::read_text(&self.path) {
            Ok(text) => text,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Map::new()),
            Err(error) => {
                return Err(RouteError::api(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    format!("{} cannot be read ({error}).", self.path.display()),
                ))
            }
        };
        match serde_json::from_str::<Value>(&text) {
            Ok(mut value @ Value::Object(_)) => {
                freehand_core::secrets::reveal_document(&mut value);
                if freehand_core::secrets::has_unrevealed_secrets(&value) {
                    return Err(RouteError::api(
                        StatusCode::INTERNAL_SERVER_ERROR,
                        format!(
                            "{} contains a DPAPI-sealed credential that this Windows user cannot unseal; sign in again",
                            self.path.display()
                        ),
                    ));
                }
                Ok(value.as_object().cloned().unwrap_or_default())
            }
            Ok(_) => Err(RouteError::api(
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("{} must hold a JSON object ({{...}}).", self.path.display()),
            )),
            Err(error) => Err(RouteError::api(
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("{} is not valid JSON ({error}).", self.path.display()),
            )),
        }
    }

    /// `Store.active()` (`auth.Store.active`): the record the `active` subject points at.
    pub(crate) fn active(&self) -> Option<Value> {
        let data = self.load().ok()?;
        let subject = data.get("active").and_then(Value::as_str)?;
        data.get("accounts")
            .and_then(Value::as_object)
            .and_then(|accounts| accounts.get(subject))
            .cloned()
    }

    /// `Store.has_login()` (`auth.Store.has_login`): a refresh token *and* the plan scope.
    pub(crate) fn has_login(&self) -> bool {
        self.active()
            .map(|account| truthy(account.get("refresh_token")) && truthy(account.get("plan_usage")))
            .unwrap_or(false)
    }

    /// `Store.api_keys()` (`auth.Store.api_keys`): one per environment-variable name, empty strings dropped.
    pub(crate) fn api_keys(&self) -> BTreeMap<String, String> {
        self.load()
            .ok()
            .and_then(|data| data.get("api_keys").and_then(Value::as_object).cloned())
            .map(|keys| {
                keys.into_iter()
                    .filter_map(|(name, value)| {
                        value
                            .as_str()
                            .filter(|key| !key.is_empty())
                            .map(|key| (name, key.to_string()))
                    })
                    .collect()
            })
            .unwrap_or_default()
    }

    /// `Store.set_api_key(name, value)` (`auth.py:...`): save or remove one key, keeping the rest of the file.
    ///
    /// 0.1.5 (`connections.mutate`) requires a named variable: a key saved under `""` can never be read back, and
    /// the person is told what to do instead of losing it silently.
    pub(crate) fn set_api_key(&self, name: &str, value: Option<&str>) -> Result<(), RouteError> {
        let _guard = self.lock()?;
        if name.trim().is_empty() {
            return Err(RouteError::api(
                StatusCode::BAD_REQUEST,
                "Name the environment variable that holds the key for this address.",
            ));
        }
        let mut data = self.load()?;
        let mut keys = data
            .get("api_keys")
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default();
        match value {
            Some(key) => {
                keys.insert(name.to_string(), json!(key));
            }
            None => {
                keys.remove(name);
            }
        }
        data.insert("api_keys".into(), Value::Object(keys));
        self.save(&data)
    }

    /// `Store.save` (`auth.Store.save`): a private atomic write, so an interrupted save keeps the old tokens.
    pub(crate) fn save(&self, data: &Map<String, Value>) -> Result<(), RouteError> {
        if let Some(parent) = self.path.parent() {
            fs::create_dir_all(parent).map_err(|error| {
                RouteError::api(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    format!("{} cannot be read ({error}).", self.path.display()),
                )
            })?;
        }
        let mut stored = Value::Object(data.clone());
        freehand_core::secrets::protect_for_save(&mut stored, Some(&self.path)).map_err(|error| {
            RouteError::api(
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("{}: {error}", self.path.display()),
            )
        })?;
        let text = serde_json::to_string_pretty(&stored)
            .map(|text| text + "\n")
            .map_err(|error| {
                RouteError::api(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    format!("{} cannot be written ({error}).", self.path.display()),
                )
            })?;
        // Unique temporary + fsync (`freehand_core::fsutil`): the CLI writes the same file.
        freehand_core::fsutil::write_atomic_unique(&self.path, text.as_bytes()).map_err(|error| {
            RouteError::api(
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("{} cannot be written ({error}).", self.path.display()),
            )
        })?;
        // `auth.Store._write_private`: only this user reads the credential file (F75); same ACL as the CLI (IT-10).
        private_permissions(&self.path);
        Ok(())
    }
}

/// The `auth.json` store the server's OAuth flow writes to: the hub's FreeHand home, the same files and bytes
/// the CLI's `Store` uses (`$FREEHAND_HOME/auth.json`, `auth.lock`, `host_id`).
pub(crate) struct ServerAuthStore {
    root: PathBuf,
}

impl ServerAuthStore {
    pub(crate) fn new(root: &Path) -> Self {
        ServerAuthStore {
            root: root.to_path_buf(),
        }
    }

    fn auth_path(&self) -> PathBuf {
        freehand_session::paths::auth_json_under(&self.root)
    }

    fn lock_path(&self) -> PathBuf {
        freehand_session::paths::auth_lock_under(&self.root)
    }

    fn host_id_path(&self) -> PathBuf {
        freehand_session::paths::host_id_under(&self.root)
    }
}

/// Owner-only ACL/permissions for credentials and the home directory: Unix `0600`, Windows `icacls` to the
/// current user (plus SYSTEM/Administrators with `(OI)(CI)` on the parent). The CLI uses the same helper
/// (`freehand_core::fsutil::restrict_owner`, `docs/30` IT-10).
pub(super) fn private_permissions(path: &Path) {
    freehand_core::fsutil::restrict_owner(path, false);
    if let Some(parent) = path.parent() {
        if parent.is_dir() {
            freehand_core::fsutil::restrict_owner(parent, true);
        }
    }
}

impl freehand_providers::oauth::LoginStore for ServerAuthStore {
    fn host_id(&self) -> Result<String, freehand_providers::oauth::AuthError> {
        let path = self.host_id_path();
        if let Ok(text) = freehand_core::fsutil::read_text(&path) {
            let value = text.trim();
            if value.starts_with("urn:uuid:") {
                return Ok(value.to_string());
            }
        }
        let _ = std::fs::create_dir_all(&self.root);
        let value = format!("urn:uuid:{}", freehand_providers::oauth::uuid4());
        freehand_core::fsutil::write_atomic_unique(
            &path,
            format!(
                "{value}
"
            )
            .as_bytes(),
        )
        .map_err(freehand_providers::oauth::AuthError::from)?;
        private_permissions(&path);
        Ok(value)
    }

    fn active(&self) -> Result<Option<Value>, freehand_providers::oauth::AuthError> {
        let data = self.load()?;
        Ok(data
            .get("active")
            .and_then(Value::as_str)
            .and_then(|subject| data.get("accounts").and_then(|accounts| accounts.get(subject)))
            .filter(|account| account.is_object())
            .cloned())
    }

    fn load(&self) -> Result<Value, freehand_providers::oauth::AuthError> {
        let path = self.auth_path();
        let mut data = match freehand_core::fsutil::read_text(&path) {
            Ok(text) => serde_json::from_str::<Value>(&text).map_err(|error| {
                freehand_providers::oauth::AuthError::new(format!(
                    "{} is not valid JSON ({error}). Fix it, or move the file away.",
                    path.display()
                ))
            })?,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Value::Object(serde_json::Map::new()),
            Err(error) => {
                return Err(freehand_providers::oauth::AuthError::new(format!(
                    "{} cannot be read ({error}).",
                    path.display()
                )))
            }
        };
        freehand_core::secrets::reveal_document(&mut data);
        if freehand_core::secrets::has_unrevealed_secrets(&data) {
            return Err(freehand_providers::oauth::AuthError::new(format!(
                "{} contains a DPAPI-sealed credential that this Windows user cannot unseal; sign in again",
                path.display()
            )));
        }
        let Some(object) = data.as_object_mut() else {
            return Err(freehand_providers::oauth::AuthError::new(format!(
                "{} must hold a JSON object ({{...}}). Fix it, or move the file away.",
                path.display()
            )));
        };
        object.entry("active").or_insert(Value::Null);
        object
            .entry("accounts")
            .or_insert_with(|| Value::Object(serde_json::Map::new()));
        Ok(data)
    }

    fn save(&self, data: &Value) -> Result<(), freehand_providers::oauth::AuthError> {
        let _ = std::fs::create_dir_all(&self.root);
        let path = self.auth_path();
        // Sealed like the CLI `Store` (`secrets::protect_for_save`): with FREEHAND_ENCRYPT_AUTH=1 a new token is
        // sealed (and a sealed file is never downgraded to plaintext) — F75.
        let mut stored = data.clone();
        freehand_core::secrets::protect_for_save(&mut stored, Some(&path))
            .map_err(freehand_providers::oauth::AuthError::new)?;
        let text = freehand_session::store::py_dumps_indent_ascii(&stored);
        freehand_core::fsutil::write_atomic_unique(&path, text.as_bytes())
            .map_err(freehand_providers::oauth::AuthError::from)?;
        private_permissions(&path);
        Ok(())
    }

    fn lock(&self, timeout_ms: u64) -> Result<freehand_core::lock::Guard, freehand_providers::oauth::AuthError> {
        let _ = std::fs::create_dir_all(&self.root);
        freehand_core::lock::acquire_path(&self.lock_path(), timeout_ms)
            .map_err(freehand_providers::oauth::AuthError::from)
    }
}
