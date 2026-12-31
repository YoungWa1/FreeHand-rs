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
