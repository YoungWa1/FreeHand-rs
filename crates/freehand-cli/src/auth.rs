//! `login`, `logout`, `status`: what this installation is signed in to.
//!
//! Ported from `runtime/auth.py` (`Store`, `logout`, `_clear_tokens`) and the three command arms of `cli.py`
//! (`cli.read_secret`). The on-disk layout is a contract with the Python runtime: the same `$FREEHAND_HOME/auth.json`,
//! the same `auth.lock` and `host_id`, the same field names and the same `indent=1` bytes, so a credential saved by
//! either runtime is the one the other reads.
//!
//! What this build does, and what it deliberately does not:
//!
//! * API keys (`login openai`, `login anthropic`, … or `--api-key-env NAME`) are saved under the environment
//!   variable's name in `auth.json:api_keys`, exactly as upstream does (`auth.login`, `cli.read_secret`).
//! * The ChatGPT browser sign-in (PKCE S256, loopback callback, code exchange, ID-token checks) lives in `oauth.rs`
//!   and is what `login` defaults to; `auth.json` is written with the same fields, order and `indent=1` bytes as
//!   the Python runtime, so either runtime reads the other's sign-in.
//! * `logout` revokes the refresh token first (discovery document, then the revocation endpoint, with upstream's
//!   1/2/3-second retries) and then clears the four token fields; the issued `client_id` stays for a later sign-in.
//! * `Store::access_token` maintains the access token with the 300-second margin and upstream's double check under
//!   `auth.lock`; a terminal refresh error clears the tokens and reports that `freehand login` is required.
//! * `set_default_provider` belongs to settings (`session.py`), not to auth; `login <service>` saves the key and
//!   leaves `config.json` alone. That difference is stated in the module docs, not silently papered over.
//! * The `--port`, `--no-browser`, `--new-account` and `--default` flags upstream declares on `login` are not on
//!   this build's `clap` surface yet (`main.rs` is another workstream's file); the library entry points carry the
//!   same settings (`oauth::Deps::port`, `open_browser`, `new_account`), so wiring the flags is additive.
//!
//! `oauth.rs` is declared here rather than in `main.rs` so that `tests/credentials.rs`, which compiles this file on
//! its own through `#[path]`, still sees a self-contained module tree.
//! * `status` has no `--json` here because upstream has none: `cmd_status` never reads `args.json` (`cli.cmd_status`).
//!
//! File permissions: `auth.json`, `host_id` and their temporary files are created `0600` and the directory `0700` on
//! Unix. Windows has no mode bits — `chmod` there is a no-op — so the file inherits the profile directory's ACL and
//! is additionally restricted to the current user with `icacls /inheritance:r /grant:r <user>:F`; a failed `icacls`
//! is not fatal, because the profile directory is already user-private on a normal install.

// `Store::at`, `has_login`, `host_id` and `resolve_api_key` are the rest of the ported `Store` API: the headless
// run and the provider call layer are the callers that are still being written in parallel, and each of them is
// exercised by `tests/m4_auth.rs` today. Keeping them public is the point; the warning would only say "not wired
// yet".
#![allow(dead_code)]

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::{self, BufRead, IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde_json::{Map, Value};

use freehand_core::py::py_str;
use freehand_core::py::truthy as py_truthy;
use freehand_providers::provider::Provider;
use freehand_providers::send::{self, SendConfig};
use freehand_session::{lock, paths, store};

/// The browser sign-in and the token lifecycle, shared with the web server through `freehand-providers::oauth`.
pub use freehand_providers::oauth;

pub use oauth::{AuthError, TokenError};

/// What `login` reads (`cli.main`). It lives beside the command's implementation rather than in `main.rs`
/// because the integration tests include this file on its own (`#[path = "../src/auth.rs"]`), and it must resolve
/// there too.
#[derive(Debug, Clone)]
pub struct LoginArgs {
    pub service: Option<String>,
    pub key_env: Option<String>,
    pub default: bool,
    pub region: Option<String>,
    pub resource: Option<String>,
    pub deployment: Option<String>,
    pub project: Option<String>,
    pub new_account: bool,
    pub port: u16,
    pub no_browser: bool,
    pub allow_plaintext: bool,
}

impl Default for LoginArgs {
    fn default() -> Self {
        LoginArgs {
            service: None,
            key_env: None,
            default: false,
            region: None,
            resource: None,
            deployment: None,
            project: None,
            new_account: false,
            port: DEFAULT_PORT,
            no_browser: false,
            allow_plaintext: false,
        }
    }
}

/// Where a ChatGPT plan's usage is managed; printed by `status` and by a successful sign-in (`auth.USER_AGENT`).
pub const USAGE_URL: &str = "https://chatgpt.com/settings/usage";

/// How long a credential write waits for the refresh lock; `flock` upstream waits forever, but a CLI held open
/// forever is worse than a clear error, and refreshes are short.
const LOCK_TIMEOUT_MS: u64 = 30_000;

/// `cli.update_command`: argparse's default for `login --port`.
pub const DEFAULT_PORT: u16 = oauth::DEFAULT_PORT;

/// `KEY_SERVICES` (`cli.update_command`): the service names `login`/`logout` accept, their label and the environment
/// variable the key stands in for. 0.1.3 adds the two Bedrock and two Azure presets.
///
/// Upstream's tuples also name a provider class, which decides the default provider a `login --default` writes; that
/// comes from [`crate::service::provider_of`] here, one table for both.
pub(crate) const KEY_SERVICES: &[(&str, &str, &str)] = &[
    ("openai", "OpenAI", "OPENAI_API_KEY"),
    ("anthropic", "Anthropic", "ANTHROPIC_API_KEY"),
    ("openrouter", "OpenRouter", "OPENROUTER_API_KEY"),
    ("aimlapi", "AI/ML API", "AIMLAPI_API_KEY"),
    ("gemini", "Google Gemini", "GEMINI_API_KEY"),
    ("deepseek", "DeepSeek", "DEEPSEEK_API_KEY"),
    ("kimi", "Moonshot Kimi", "MOONSHOT_API_KEY"),
    ("kimi-cn", "Moonshot Kimi (CN)", "MOONSHOT_API_KEY"),
    ("qwen", "Alibaba Qwen", "DASHSCOPE_API_KEY"),
    ("qwen-cn", "Alibaba Qwen (CN)", "DASHSCOPE_API_KEY"),
    ("zai", "Z.ai GLM", "ZAI_API_KEY"),
    ("zhipu", "Zhipu GLM (CN)", "ZHIPU_API_KEY"),
    ("minimax", "MiniMax", "MINIMAX_API_KEY"),
    ("minimax-cn", "MiniMax (CN)", "MINIMAX_API_KEY"),
    ("xai", "xAI", "XAI_API_KEY"),
    ("groq", "Groq", "GROQ_API_KEY"),
    ("mistral", "Mistral", "MISTRAL_API_KEY"),
    ("bedrock", "Amazon Bedrock", "AWS_BEARER_TOKEN_BEDROCK"),
    ("bedrock-openai", "Bedrock (OpenAI API)", "AWS_BEARER_TOKEN_BEDROCK"),
    ("azure", "Azure OpenAI", "AZURE_OPENAI_API_KEY"),
    ("azure-claude", "Azure Foundry Claude", "ANTHROPIC_FOUNDRY_API_KEY"),
];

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
        let mut data = match fs::read_to_string(&path) {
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
        if let Ok(text) = fs::read_to_string(&path) {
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
    /// The temporary name carries the process id exactly as upstream's does; a second process of the same pid is
    /// impossible, so the lack of a random suffix costs nothing.
    fn write_private(&self, path: &Path, text: &str) -> Result<(), AuthError> {
        let name = path
            .file_name()
            .map(|part| part.to_string_lossy().into_owned())
            .unwrap_or_else(|| "auth".to_string());
        let tmp = path.with_file_name(format!(".{name}.{}.tmp", std::process::id()));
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

/// `freehand status` (`cli.login_key`): every credential Freehand could use, none of them shown.
pub fn status() -> Result<i32, String> {
    status_with(&Store::new())
}

/// [`status`] over an injected store, printing to standard output.
pub fn status_with(store: &Store) -> Result<i32, String> {
    let (lines, code) = status_lines(store).map_err(|err| err.to_string())?;
    let mut out = io::stdout().lock();
    for line in &lines {
        let _ = writeln!(out, "{line}");
    }
    Ok(code)
}

/// The exact lines `status` prints, and its exit code (`0` when a credential was found, else `1`).
pub fn status_lines(store: &Store) -> Result<(Vec<String>, i32), AuthError> {
    let mut lines = Vec::new();
    let account = store.active()?;
    let signed_in = account
        .as_ref()
        .map(|acct| py_truthy(acct.get("refresh_token").unwrap_or(&Value::Null)))
        .unwrap_or(false);
    if let Some(acct) = account.as_ref().filter(|_| signed_in) {
        lines.push(format!("Signed in with ChatGPT as {}", who(acct)));
        if py_truthy(acct.get("plan_usage").unwrap_or(&Value::Null)) {
            lines.push(plan_line());
        } else {
            lines.push(
                "Plan usage is not enabled for this sign-in; run `freehand login` again and allow it.".to_string(),
            );
        }
        let left = py_float(acct.get("expires_at").unwrap_or(&Value::Null)) - now_secs();
        if left > 0.0 {
            lines.push(format!(
                "Access token: valid for {} min (refreshed automatically)",
                (left / 60.0).floor() as i64
            ));
        } else {
            lines.push("Access token: expired (refreshed automatically)".to_string());
        }
    } else {
        lines.push("Not signed in with ChatGPT (`freehand login`).".to_string());
    }

    let saved = store.api_keys();
    let mut names: BTreeSet<String> = KEY_SERVICES.iter().map(|(_, _, var)| var.to_string()).collect();
    names.extend(saved.keys().cloned());
    let mut found: Vec<(String, &'static str)> = Vec::new();
    for name in names {
        if env_set(&name) {
            found.push((name, "environment"));
        } else if saved.contains_key(&name) {
            found.push((name, "saved"));
        }
    }
    for (name, where_) in &found {
        lines.push(format!("API key {name}: {where_}"));
    }
    if found.is_empty() {
        lines
            .push("No API keys (`freehand login openai`, `freehand login anthropic`, or the environment).".to_string());
    }

    // `cli.cmd_status`: the official Copilot runtime. `ready` reads the runtime's cached sign-in under the same home
    // `auth.json` lives in, so the line appears exactly when a request would find a credential there.
    let copilot_ready = crate::copilot::ready(store.root());
    if copilot_ready {
        lines.push("GitHub Copilot: configured (official runtime verifies credentials when used).".to_string());
    }

    let settings = load_settings(store.root());
    let provider = match settings.get("provider") {
        Some(value) if py_truthy(value) => py_str(value),
        _ => freehand_providers::RESPONSES.to_string(),
    };
    let gateway = settings.get("gateway").map(py_truthy).unwrap_or(false)
        && settings
            .get("gateway")
            .and_then(|gw| gw.get("api_base"))
            .map(py_truthy)
            .unwrap_or(false);
    lines.push(format!(
        "Provider of new sessions: {provider}{}",
        if gateway {
            " (through the gateway in config.json)"
        } else {
            ""
        }
    ));
    lines.push(format!("Credentials: {}", store.path().display()));

    // `cli.cmd_status`: any credential at all makes `status` succeed.
    Ok((
        lines,
        if signed_in || !found.is_empty() || copilot_ready {
            0
        } else {
            1
        },
    ))
}

/// `cmd_login` (`cli.cmd_login`): copilot, then the Google Cloud services, then an API key, then ChatGPT — upstream's
/// order, and upstream's sentences at every step.
pub fn login(args: &LoginArgs) -> Result<i32, String> {
    let store = Store::new();
    let tty = io::stdin().is_terminal();
    let mut input = io::stdin().lock();
    login_with(&store, args, &mut input, &mut io::stdout(), &mut io::stderr(), tty)
}

/// [`login`] with the store, the input and the two output streams injected, so the text and the files can be asserted.
pub fn login_with(
    store: &Store,
    args: &LoginArgs,
    input: &mut dyn BufRead,
    out: &mut dyn Write,
    err: &mut dyn Write,
    tty: bool,
) -> Result<i32, String> {
    let service = args.service.as_deref().unwrap_or("chatgpt");
    // `cli.login_copilot`: the first three branches ignore `--key-env` when it is absent.
    if service == crate::copilot::PROVIDER && args.key_env.is_none() {
        return login_copilot(store, args, out, err);
    }
    if crate::service::google_services()
        .iter()
        .any(|(name, _)| *name == service)
        && args.key_env.is_none()
    {
        return login_google(store, args, input, out, err, tty);
    }
    if let Some(target) = key_target(service, args.key_env.as_deref()) {
        return login_key(store, args, &target, input, out, err, tty);
    }
    // argparse rejects a service outside `choices` before any handler runs (`cli.update_command`); a direct caller of
    // this seam gets the same refusal instead of an unintended browser sign-in.
    if service != "chatgpt" {
        let names: Vec<&str> = std::iter::once("chatgpt")
            .chain(KEY_SERVICES.iter().map(|(name, _, _)| *name))
            .collect();
        return Err(format!(
            "Sign-in failed: unknown service {service}; choose from {}.",
            names.join(", ")
        ));
    }
    login_chatgpt(store, args, out, err)
}

/// `login_key` (`cli.login_key`): the places and the deployment name first, then the key, then `save_key`'s advice.
fn login_key(
    store: &Store,
    args: &LoginArgs,
    target: &KeyTarget,
    input: &mut dyn BufRead,
    out: &mut dyn Write,
    err: &mut dyn Write,
    tty: bool,
) -> Result<i32, String> {
    let service = args.service.as_deref().unwrap_or("");
    let preset = if args.key_env.is_some() {
        None
    } else {
        crate::service::preset(service)
    };
    let places = match ask_places(args, &target.label, input, out, err, tty)? {
        Some(places) => places,
        None => return Ok(1),
    };
    let model = if preset.map(|preset| preset.deployment).unwrap_or(false) {
        let offered = preset.and_then(|preset| preset.model).unwrap_or("");
        let asked = match args.deployment.clone() {
            Some(deployment) => deployment,
            None => read_line(&format!("{} deployment name", target.label), offered, input, out, tty)?,
        };
        Some(asked.trim().to_string())
    } else {
        None
    };
    if tty {
        // `read_secret`: a key typed without echo, on stderr, never an argument.
        let _ = write!(err, "{} API key (not shown): ", target.label);
        let _ = err.flush();
    }
    // On a terminal the key is read with echo off (`cli.read_secret read_secret`); a pipe keeps the ordinary reader so
    // scripts and tests still feed a line.
    let key = if tty {
        read_secret_line()?
    } else {
        read_line_text(input)?
    };
    if key.is_empty() {
        let _ = writeln!(err, "No key given; nothing was saved.");
        return Ok(1);
    }
    // `key_target` returns the provider as `None` for every `--key-env` target (`cli.key_target`), so a custom
    // variable never switches the default provider; only a named service does.
    let provider = if args.key_env.is_some() {
        None
    } else {
        crate::service::provider_of(service)
    };
    let (said, other_default) = save_key(
        store,
        &target.label,
        provider,
        &target.var,
        &key,
        args.default,
        Some(service),
        Some(&places),
        model.as_deref(),
    )?;
    for line in &said {
        let _ = writeln!(out, "{line}");
    }
    if other_default {
        let extra = crate::service::service_settings(service, Some(&places), model.as_deref())?;
        let mut flags = format!("--provider {}", provider.unwrap_or(""));
        if let Some(base) = extra.get("api_base") {
            flags.push_str(&format!(" --api-base {base} --api-key-env {}", target.var));
        }
        if preset.map(|preset| preset.deployment).unwrap_or(false) {
            if let Some(model) = extra.get("model") {
                flags.push_str(&format!(" --model {model}"));
            }
        }
        let _ = writeln!(
            out,
            "Use it with `freehand {flags}`, or make it the default: `freehand login {service} --default`."
        );
    }
    Ok(0)
}

/// `save_key` (`cli.save_key`): save the key in `auth.json` and, when it is the only credential there is or
/// `--default` was given, make its provider the one new sessions use. Returns what to tell the person, and whether
/// another provider is still the default.
#[allow(clippy::too_many_arguments)]
pub(crate) fn save_key(
    store: &Store,
    label: &str,
    provider: Option<&str>,
    name: &str,
    key: &str,
    default: bool,
    service: Option<&str>,
    places: Option<&std::collections::BTreeMap<String, String>>,
    model: Option<&str>,
) -> Result<(Vec<String>, bool), String> {
    let others = store.has_login()
        || crate::copilot::ready(store.root())
        || KEY_SERVICES
            .iter()
            .any(|(_, _, var)| env_set(var) || store.api_keys().contains_key(*var));
    store.set_api_key(name, Some(key)).map_err(|error| error.to_string())?;
    let mut said = vec![format!(
        "Saved in {} (only your account can read it). It is used when {name} is not set in the environment.",
        store.path().display()
    )];
    let Some(provider) = provider else {
        said.push(format!(
            "Name it in the settings that use it: \"api_key_env\": \"{name}\"."
        ));
        return Ok((said, false));
    };
    let extra = crate::service::service_settings(service.unwrap_or(""), places, model)?;
    let settings = load_settings(store.root());
    let settings = settings.as_object().cloned().unwrap_or_default();
    let current = settings
        .get("provider")
        .map(py_str)
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| freehand_providers::RESPONSES.to_string());
    // `same_service` compares everything but the model: a deployment name alone does not make another connection.
    let same_service = current == provider
        && extra
            .iter()
            .filter(|(key, _)| key.as_str() != "model")
            .all(|(key, value)| settings.get(key).map(py_str).as_deref() == Some(value.as_str()));
    if default || (!same_service && !others) {
        let dropped = set_default_provider(store.root(), provider, &extra)?;
        said.push(if dropped.is_empty() {
            format!("New sessions use {label}.")
        } else {
            format!(
                "New sessions use {label} (removed the previous provider's {} from {}).",
                dropped.join(", "),
                paths::settings_path_under(store.root()).display()
            )
        });
        return Ok((said, false));
    }
    // A custom `--key-env` target has no provider to offer; only a real service reaches this point.
    Ok((said, !same_service))
}

/// `session.set_default_provider` → `connections.switch_provider` (`session.set_default_provider`, `connections.switch_provider`):
/// write the provider with its preset keys as the active connection profile, reusing the profile with the same
/// identity, and report the removed provider settings for the CLI notice.
fn set_default_provider(
    root: &Path,
    name: &str,
    extra: &std::collections::BTreeMap<String, String>,
) -> Result<Vec<String>, String> {
    // `config.lock` is the settings lock, ordered before every `Custom` carrier; only the wait budget is spelled
    // out here, the ten-second open budget is the shared default (`LockTimeouts`).
    let _guard = lock::acquire_ordered(
        lock::LockKind::Config,
        &paths::config_lock_under(root),
        lock::LockTimeouts {
            wait: Duration::from_millis(LOCK_TIMEOUT_MS),
            ..lock::DEFAULT_TIMEOUTS
        },
    )
    .map_err(|error| format!("could not lock the settings ({error})"))?;
    let mut data = match load_settings(root) {
        Value::Object(map) => map,
        _ => Map::new(),
    };
    materialize(&mut data);
    let mut config = Map::new();
    config.insert("provider".into(), Value::String(name.to_string()));
    for (key, value) in extra {
        config.insert(key.clone(), Value::String(value.clone()));
    }
    let flat = flat_config(&data);
    let changed = identity(&config) != identity(&flat);
    let dropped: Vec<String> = if changed {
        PROVIDER_SETTINGS
            .iter()
            .filter(|key| data.contains_key(**key) && !config.contains_key(**key))
            .map(|key| (*key).to_string())
            .collect()
    } else {
        Vec::new()
    };
    let wanted = identity(&config);
    let found = data.get("connections").and_then(Value::as_object).and_then(|profiles| {
        profiles.iter().find_map(|(cid, profile)| {
            let config = profile.get("config")?.as_object()?;
            (identity(config) == wanted).then(|| cid.clone())
        })
    });
    match found {
        Some(cid) => activate(&mut data, &cid),
        None => {
            let cid = random_connection_id();
            let label = label(&config);
            if let Some(profiles) = data.get_mut("connections").and_then(Value::as_object_mut) {
                profiles.insert(cid.clone(), serde_json::json!({"name": label, "config": config}));
            }
            activate(&mut data, &cid);
        }
    }
    write_settings(root, &Value::Object(data))?;
    Ok(dropped)
}

/// `session.CONNECTION_SETTINGS`.
const CONNECTION_SETTINGS: &[&str] = &[
    "provider",
    "gateway",
    "reasoning_effort",
    "model",
    "api_base",
    "auth",
    "api_key_env",
    "request_extra",
    "context_window",
    "max_output_tokens",
    "model_options",
    "service_tier",
];

/// `session.PROVIDER_SETTINGS`: what a provider switch drops when it changes the connection.
const PROVIDER_SETTINGS: &[&str] = &[
    "model",
    "api_base",
    "auth",
    "api_key_env",
    "request_extra",
    "context_window",
    "max_output_tokens",
    "model_options",
    "service_tier",
];

/// `connections.config_of`: the flat settings that describe the active connection.
fn flat_config(data: &Map<String, Value>) -> Map<String, Value> {
    let mut config = Map::new();
    for key in CONNECTION_SETTINGS {
        if let Some(value) = data.get(*key) {
            config.insert((*key).to_string(), value.clone());
        }
    }
    config
}

/// `providers.get(name).api_base` / `.api_key_env` (`providers.Copilot`, providers.Anthropic.params): the four providers this
/// build knows answer, Copilot included (its address is the class attribute, never a request URL). A provider this
/// build does not know falls back to empty strings, like upstream's `api_base`/`api_key_env` lookup on an exception.
fn provider_parts(name: &str) -> (String, String) {
    match Provider::parse(name) {
        Some(provider) => (provider.api_base().to_string(), provider.api_key_env().to_string()),
        None => (String::new(), String::new()),
    }
}

/// `connections.identity`.
fn identity(config: &Map<String, Value>) -> (String, String, String, String, Value) {
    let name = config
        .get("provider")
        .and_then(Value::as_str)
        .filter(|name| !name.is_empty())
        .unwrap_or(freehand_providers::RESPONSES)
        .to_string();
    let (provider_base, provider_env) = provider_parts(&name);
    let base = config
        .get("api_base")
        .map(py_str)
        .filter(|value| !value.is_empty())
        .unwrap_or(provider_base.clone())
        .trim_end_matches('/')
        .to_string();
    let mut mode = config
        .get("auth")
        .map(py_str)
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| "auto".to_string());
    if mode == "auto" && (name != freehand_providers::RESPONSES || base != provider_base.trim_end_matches('/')) {
        mode = "api_key".to_string();
    }
    let env = config
        .get("api_key_env")
        .map(py_str)
        .filter(|value| !value.is_empty())
        .unwrap_or(provider_env);
    (
        name,
        base,
        env,
        mode,
        config.get("gateway").cloned().unwrap_or(Value::Null),
    )
}

/// `connections.label`: a saved connection's name.
fn label(config: &Map<String, Value>) -> String {
    if config.get("provider").and_then(Value::as_str) == Some(crate::copilot::PROVIDER) {
        return "GitHub Copilot".to_string();
    }
    if config.get("gateway").is_some_and(py_truthy) {
        return "Gateway".to_string();
    }
    let (name, base, env, _, _) = identity(config);
    for (service, _, _) in KEY_SERVICES {
        if let Some(preset) = crate::service::preset(service) {
            if preset.provider == name {
                let preset_base = preset.api_base.unwrap_or("").trim_end_matches('/');
                if !preset_base.is_empty() && preset_base == base && preset.api_key_env == Some(env.as_str()) {
                    return preset.label.to_string();
                }
            }
        }
    }
    "Current connection".to_string()
}

/// `connections.materialize`: the profile structure exists after an explicit write only.
fn materialize(data: &mut Map<String, Value>) {
    if !data.get("connections").map(Value::is_object).unwrap_or(false) {
        data.insert("connections".into(), Value::Object(Map::new()));
    }
    let active = data
        .get("active_connection")
        .and_then(Value::as_str)
        .map(str::to_string);
    let known = active
        .as_deref()
        .map(|cid| {
            data.get("connections")
                .and_then(Value::as_object)
                .map(|profiles| profiles.contains_key(cid))
                .unwrap_or(false)
        })
        .unwrap_or(false);
    if !known {
        let taken = data
            .get("connections")
            .and_then(Value::as_object)
            .map(|profiles| profiles.contains_key("current"))
            .unwrap_or(false);
        let cid = if taken {
            random_connection_id()
        } else {
            "current".to_string()
        };
        let config = flat_config(data);
        let name = label(&config);
        if let Some(profiles) = data.get_mut("connections").and_then(Value::as_object_mut) {
            profiles.insert(cid.clone(), serde_json::json!({"name": name, "config": config}));
        }
        data.insert("active_connection".into(), Value::String(cid));
    }
    sync_connection(data);
}

/// `connections.activate`: point at one profile and copy it over the flat settings.
fn activate(data: &mut Map<String, Value>, cid: &str) {
    sync_connection(data);
    let config = data
        .get("connections")
        .and_then(Value::as_object)
        .and_then(|profiles| profiles.get(cid))
        .and_then(|profile| profile.get("config"))
        .cloned()
        .unwrap_or_else(|| Value::Object(Map::new()));
    for key in CONNECTION_SETTINGS {
        data.remove(*key);
    }
    if let Value::Object(config) = config {
        for (key, value) in config {
            data.insert(key, value);
        }
    }
    data.entry("provider".to_string())
        .or_insert_with(|| Value::String(freehand_providers::RESPONSES.to_string()));
    data.insert("active_connection".into(), Value::String(cid.to_string()));
}

/// `session.sync_connection`: keep the active profile in step with the flat settings.
fn sync_connection(data: &mut Map<String, Value>) {
    let Some(cid) = data
        .get("active_connection")
        .and_then(Value::as_str)
        .map(str::to_string)
    else {
        return;
    };
    let mut config = Map::new();
    for key in CONNECTION_SETTINGS {
        if let Some(value) = data.get(*key) {
            config.insert((*key).to_string(), value.clone());
        }
    }
    if let Some(profiles) = data.get_mut("connections").and_then(Value::as_object_mut) {
        if let Some(profile) = profiles.get_mut(&cid).and_then(Value::as_object_mut) {
            profile.insert("config".into(), Value::Object(config));
        }
    }
}

/// `uuid.uuid4().hex[:12]`, the connection ID upstream generates.
fn random_connection_id() -> String {
    let mut bytes = [0u8; 6];
    if !fill_random(&mut bytes) {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|age| age.as_nanos())
            .unwrap_or(0);
        for (index, byte) in bytes.iter_mut().enumerate() {
            *byte = (nanos >> (index * 8)) as u8;
        }
    }
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// `session.write_settings`: through a temporary file, so an interrupted write leaves the old
/// settings.
fn write_settings(root: &Path, data: &Value) -> Result<(), String> {
    let path = paths::settings_path_under(root);
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let text = store::py_dumps_indent_ascii(data) + "\n";
    // Shared between CLIs and the server, so the temporary name must be unique (`freehand_core::fsutil`).
    freehand_core::fsutil::write_atomic_unique(&path, text.as_bytes())
        .map_err(|error| format!("could not write {}: {error}", path.display()))
}

/// `read_line` (`cli.read_line`): a line typed at a terminal, or *offered* when nothing is typed or nobody is there.
fn read_line(
    prompt: &str,
    offered: &str,
    input: &mut dyn BufRead,
    out: &mut dyn Write,
    tty: bool,
) -> Result<String, String> {
    if !tty {
        return Ok(offered.to_string());
    }
    if offered.is_empty() {
        let _ = write!(out, "{prompt}: ");
    } else {
        let _ = write!(out, "{prompt} [{offered}]: ");
    }
    let _ = out.flush();
    let mut line = String::new();
    input.read_line(&mut line).map_err(|error| error.to_string())?;
    let line = line.trim();
    Ok(if line.is_empty() {
        offered.to_string()
    } else {
        line.to_string()
    })
}

/// `ask_places` (`cli.ask_places`): the places a service's address leaves open, from the flags or typed at a
/// terminal; `None` (having said why) when one is missing or malformed.
fn ask_places(
    args: &LoginArgs,
    label: &str,
    input: &mut dyn BufRead,
    out: &mut dyn Write,
    err: &mut dyn Write,
    tty: bool,
) -> Result<Option<std::collections::BTreeMap<String, String>>, String> {
    let mut places = std::collections::BTreeMap::new();
    if args.key_env.is_some() {
        return Ok(Some(places));
    }
    let service = args.service.as_deref().unwrap_or("");
    for (place, offered) in crate::service::service_places(service) {
        let given = match place.as_str() {
            "region" => args.region.clone(),
            "resource" => args.resource.clone(),
            "project" => args.project.clone(),
            _ => None,
        };
        let value = match given.filter(|value| !value.is_empty()) {
            Some(value) => value.trim().to_string(),
            None => read_line(&format!("{label} {place}"), &offered, input, out, tty)?,
        };
        if let Some(problem) = crate::service::place_problem(&place, &value) {
            let advice = if value.is_empty() {
                format!(" Pass --{place}.")
            } else {
                String::new()
            };
            let _ = writeln!(err, "{problem}{advice}");
            return Ok(None);
        }
        places.insert(place, value);
    }
    Ok(Some(places))
}

/// `login_google` (`cli.login_google`): Vertex AI is signed by the person's Google Cloud sign-in, which Google's own
/// tools keep (`gcloud auth application-default login`). Nothing is saved but the project and the service: the
/// credential file stays where Google put it, and [`google_problem`] says what is still missing.
fn login_google(
    store: &Store,
    args: &LoginArgs,
    input: &mut dyn BufRead,
    out: &mut dyn Write,
    err: &mut dyn Write,
    tty: bool,
) -> Result<i32, String> {
    let service = args.service.as_deref().unwrap_or("");
    let Some(label) = crate::service::google_services()
        .iter()
        .find(|(name, _)| *name == service)
        .map(|(_, label)| *label)
    else {
        return Ok(1);
    };
    let provider = crate::service::provider_of(service).unwrap_or(freehand_providers::CHAT);
    let problem = google_problem();
    // Upstream checks the optional `google-auth` package here; this build never needs it, so `GOOGLE_INSTALL` is
    // never returned by `google_problem` (documented in `freehand_providers::google`). The branch is kept so the
    // behaviour is the same if a future build grows that dependency.
    if problem.as_deref() == Some(GOOGLE_INSTALL) {
        let _ = writeln!(err, "{GOOGLE_INSTALL}");
        return Ok(1);
    }
    let places = match ask_places(args, label, input, out, err, tty)? {
        Some(places) => places,
        None => return Ok(1),
    };
    let extra = crate::service::service_settings(service, Some(&places), None)?;
    let dropped = set_default_provider(store.root(), provider, &extra)?;
    let project = places.get("project").map(String::as_str).unwrap_or_default();
    let _ = writeln!(
        out,
        "New sessions use {label} in the project {project}{}",
        if dropped.is_empty() {
            ".".to_string()
        } else {
            format!(
                " (removed the previous provider's {} from {}).",
                dropped.join(", "),
                paths::settings_path_under(store.root()).display()
            )
        }
    );
    if let Some(problem) = problem {
        let _ = writeln!(err, "{problem}");
    }
    Ok(0)
}

// ---- the terminal interface's sign-in helpers ---------------------------------------------------------------- //

/// `/login`'s key row for the TUI: save the key and make the service the default, the same `save_key` the command
/// line uses (`ui.Interactive.command`). The returned lines are what the interface prints in its own scrollback.
pub(crate) fn tui_login_key(
    service: &str,
    key: &str,
    places: Option<&std::collections::BTreeMap<String, String>>,
    model: Option<&str>,
) -> Result<Vec<String>, String> {
    let Some((label, provider, name)) = KEY_SERVICES.iter().find(|entry| entry.0 == service) else {
        return Err(format!("unknown service {service}"));
    };
    let store = Store::new();
    let (said, _) = save_key(
        &store,
        label,
        Some(provider),
        name,
        key,
        true,
        Some(service),
        places,
        model,
    )?;
    Ok(said)
}

/// `/login`'s Vertex rows: only the project is asked for; the credential is the Google Cloud sign-in
/// (`ui.Interactive.login`). Returns the lines the interface prints.
pub(crate) fn tui_login_google(
    service: &str,
    places: &std::collections::BTreeMap<String, String>,
) -> Result<Vec<String>, String> {
    let Some((label, _)) = crate::service::google_services()
        .iter()
        .find(|(name, _)| *name == service)
        .map(|(name, label)| (*name, *label))
    else {
        return Err(format!("unknown service {service}"));
    };
    let provider = crate::service::provider_of(service).unwrap_or(freehand_providers::CHAT);
    let extra = crate::service::service_settings(service, Some(places), None)?;
    let dropped = set_default_provider(Store::new().root(), provider, &extra)?;
    let project = places.get("project").map(String::as_str).unwrap_or_default();
    let mut lines = vec![format!(
        "New sessions use {label} in the project {project}{}",
        if dropped.is_empty() {
            ".".to_string()
        } else {
            format!(" (removed the previous provider's {})", dropped.join(", "))
        }
    )];
    if let Some(problem) = google_problem() {
        lines.push(problem);
    }
    Ok(lines)
}

/// `/login`'s Copilot row (`ui.Interactive.login`): the storage question is asked by the interface first; this performs
/// the device sign-in and returns the captured output, and whether it completed.
pub(crate) fn tui_login_copilot() -> (Vec<String>, bool) {
    tui_login_copilot_notify(&mut |_| {})
}

/// [`tui_login_copilot`] with every output line handed to `notify` as it is written (F32): the TUI runs this on
/// a worker thread so the device code and browser URL appear immediately while the interface stays responsive.
pub(crate) fn tui_login_copilot_notify(notify: &mut dyn FnMut(&str)) -> (Vec<String>, bool) {
    use std::cell::RefCell;
    use std::rc::Rc;

    struct SinkState<'a> {
        buffer: Vec<u8>,
        lines: Vec<String>,
        notify: &'a mut dyn FnMut(&str),
    }
    impl<'a> SinkState<'a> {
        fn feed(&mut self, bytes: &[u8]) {
            self.buffer.extend_from_slice(bytes);
            while let Some(position) = self.buffer.iter().position(|byte| *byte == b'\n') {
                let raw: Vec<u8> = self.buffer.drain(..=position).collect();
                let line = String::from_utf8_lossy(&raw[..raw.len().saturating_sub(1)])
                    .trim_end_matches('\r')
                    .to_string();
                (self.notify)(&line);
                self.lines.push(line);
            }
        }
        fn flush_partial(&mut self) {
            if !self.buffer.is_empty() {
                let raw = std::mem::take(&mut self.buffer);
                let line = String::from_utf8_lossy(&raw).trim_end_matches('\r').to_string();
                (self.notify)(&line);
                self.lines.push(line);
            }
        }
    }
    struct Writer<'a>(Rc<RefCell<SinkState<'a>>>);
    impl Write for Writer<'_> {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            self.0.borrow_mut().feed(buf);
            Ok(buf.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    let store = Store::new();
    let args = LoginArgs {
        service: Some("copilot".to_string()),
        allow_plaintext: true,
        default: true,
        ..LoginArgs::default()
    };
    let mut invoke = crate::copilot::RealInvoke;
    let state = Rc::new(RefCell::new(SinkState {
        buffer: Vec::new(),
        lines: Vec::new(),
        notify,
    }));
    let mut out = Writer(Rc::clone(&state));
    let mut err = Writer(Rc::clone(&state));
    let code = login_copilot_with(&store, &args, &mut out, &mut err, &mut invoke).unwrap_or(1);
    drop(out);
    drop(err);
    let mut state = state.borrow_mut();
    state.flush_partial();
    let lines = std::mem::take(&mut state.lines);
    (lines, code == 0)
}

/// `/logout`'s ChatGPT revocation for the TUI (`ui.Interactive.command`): the same call the command line makes, with the
/// result split the way the interface prints it.
pub(crate) fn tui_logout_chatgpt(store: &Store) -> (bool, bool) {
    match oauth::logout(store, &oauth::REAL_HTTP, &oauth::SYSTEM_CLOCK) {
        Ok(revoked) => (true, revoked),
        Err(_) => (false, false),
    }
}

/// `auth.google_problem` as this build can answer it: see [`freehand_providers::google::problem`]
/// for the documented substitution of "the credential file exists and parses" for "the `google-auth` package is
/// importable".
pub use freehand_providers::google::INSTALL as GOOGLE_INSTALL;

pub fn google_problem() -> Option<String> {
    freehand_providers::google::problem()
}

/// `login_copilot` (`cli.login_copilot`): the official runtime signs in, printing the device code it hands back and
/// opening the browser unless `--no-browser` was given; without the runtime, upstream's failure sentence and exit 1
/// is what a person sees.
fn login_copilot(store: &Store, args: &LoginArgs, out: &mut dyn Write, err: &mut dyn Write) -> Result<i32, String> {
    let mut invoke = crate::copilot::RealInvoke;
    login_copilot_with(store, args, out, err, &mut invoke)
}

/// [`login_copilot`] with the bridge operation injected, so the device-code notice, the success text and `--default`
/// can be asserted on a machine without a Python interpreter or a GitHub account.
pub(crate) fn login_copilot_with(
    store: &Store,
    args: &LoginArgs,
    out: &mut dyn Write,
    err: &mut dyn Write,
    invoke: &mut dyn crate::copilot::CopilotInvoke,
) -> Result<i32, String> {
    // `cli.login_copilot` (0.1.4): the runtime's keychain is off, so the sign-in would be a file; ask first.
    if !args.allow_plaintext {
        let storage = freehand_session::paths::home().join("copilot-sdk");
        let _ = writeln!(
            out,
            "Freehand runs the official Copilot runtime with its system keychain turned off, so your GitHub sign-in is kept in a file under {} instead of the keychain.",
            storage.display()
        );
        let _ = out.flush();
        if !std::io::IsTerminal::is_terminal(&std::io::stdin()) {
            let _ = writeln!(
                err,
                "Copilot sign-in needs your agreement to that: pass --allow-plaintext, or use a supported environment token; see docs/copilot.md."
            );
            return Ok(1);
        }
        let _ = write!(out, "Keep the sign-in in that file? [y/N] ");
        let _ = out.flush();
        let mut answer = String::new();
        let agreed = std::io::stdin().read_line(&mut answer).is_ok()
            && matches!(answer.trim().to_lowercase().as_str(), "y" | "yes");
        if !agreed {
            let _ = writeln!(out, "Nothing was saved.");
            return Ok(1);
        }
    }
    let _ = writeln!(
        out,
        "Starting the official Copilot runtime (first use may download it)."
    );
    let _ = out.flush();
    // `notify` (`cli.login_copilot.notify`): the device code arrives as `{"login": {"url", "code"}}`.
    let no_browser = args.no_browser;
    let result = {
        let mut notify = |message: &Value| {
            let Some(data) = message.get("login").filter(|value| py_truthy(value)) else {
                return;
            };
            let url = data.get("url").map(py_str).unwrap_or_default();
            let code = data.get("code").map(py_str).unwrap_or_default();
            let _ = writeln!(out, "Open {url} and enter code {code}.");
            let _ = out.flush();
            if !no_browser {
                oauth::open_url(&url);
            }
        };
        let mut data = serde_json::Map::new();
        data.insert("allow_plaintext".to_string(), Value::Bool(true));
        invoke.invoke_data(
            store.root(),
            "login",
            Some(&data),
            Some(&mut notify),
            crate::copilot::LOGIN_TIMEOUT,
        )
    };
    match result {
        Ok(result) => {
            if !py_truthy(result.get("authenticated").unwrap_or(&Value::Null)) {
                let _ = writeln!(err, "GitHub Copilot sign-in was not completed.");
                return Ok(1);
            }
            let login = result
                .get("login")
                .and_then(Value::as_str)
                .filter(|login| !login.is_empty())
                .unwrap_or("your GitHub account");
            let _ = writeln!(out, "Signed in with GitHub Copilot as {login}.");
            let _ = writeln!(
                out,
                "Requests use your Copilot subscription and are subject to its usage limits and billing."
            );
            if args.default {
                let _ = set_default_provider(
                    store.root(),
                    crate::copilot::PROVIDER,
                    &std::collections::BTreeMap::new(),
                )?;
            } else {
                let _ = writeln!(
                    out,
                    "Use `freehand --provider copilot`, or sign in with --default for new sessions."
                );
            }
            Ok(0)
        }
        Err(error) => {
            let _ = writeln!(err, "Copilot sign-in failed: {error}");
            Ok(1)
        }
    }
}

/// `cmd_login`'s ChatGPT arm (`cli.cmd_login`) over the real browser, HTTPS client, clock and RNG.
///
/// Exit codes are upstream's: 0 signed in, 1 when the sign-in failed or the plan scope was not granted. `--port`,
/// `--new-account` and `--no-browser` are the 0.1.3 flags; they reach the injected `oauth::Deps`.
fn login_chatgpt(store: &Store, args: &LoginArgs, out: &mut dyn Write, err: &mut dyn Write) -> Result<i32, String> {
    let hint = remote_sign_in(args.port);
    let mut deps = oauth::Deps::real();
    deps.port = args.port;
    deps.new_account = args.new_account;
    if args.no_browser || hint.is_some() {
        // `--no-browser`, or a browser that is on another computer: print the link and start nothing.
        deps.open_browser = None;
    }
    login_chatgpt_with(store, &deps, hint.as_deref(), out, err)
}

/// [`login_chatgpt`] with the browser, HTTP and output injected, so the printed contract can be asserted offline.
pub(crate) fn login_chatgpt_with(
    store: &Store,
    deps: &oauth::Deps,
    hint: Option<&str>,
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> Result<i32, String> {
    if let Some(hint) = hint {
        let _ = writeln!(err, "{hint}");
    }
    let (account, first) = match oauth::login(store, deps) {
        Ok(result) => result,
        Err(error) => {
            let _ = writeln!(err, "Sign-in failed: {error}");
            return Ok(1);
        }
    };
    let _ = writeln!(out, "Signed in with ChatGPT as {}.", who(&account));
    if !py_truthy(account.get("plan_usage").unwrap_or(&Value::Null)) {
        let _ = writeln!(
            out,
            "Plan usage was not granted, so Freehand cannot use your ChatGPT plan with this sign-in. Run \
             `freehand login` again and allow it, or use your own API key (`freehand login openai`)."
        );
        return Ok(1);
    }
    if first {
        // The source string ends with a newline and `print` adds another; the blank line is part of the contract.
        let _ = writeln!(
            out,
            "\nYou're using your ChatGPT plan\nFreehand's requests count toward your ChatGPT plan usage. You can \
             cap Freehand's weekly share or check your usage at {}\n",
            USAGE_URL
        );
    }
    let _ = writeln!(out, "{}", plan_line());
    Ok(0)
}

/// `cli.remote_sign_in`: on a machine whose browser is elsewhere the loopback callback cannot
/// be reached, so upstream prints what to do and does not try to open a browser. `None` on an ordinary install.
fn remote_sign_in(port: u16) -> Option<String> {
    let env_set = |name: &str| std::env::var_os(name).map(|value| !value.is_empty()).unwrap_or(false);
    if env_set("SSH_CONNECTION") || env_set("SSH_TTY") {
        return Some(format!(
            "This is a remote machine: the sign-in ends at 127.0.0.1:{port} here. Forward that port from your own \
             computer first (ssh -L {port}:127.0.0.1:{port} <this host>), then open the link there."
        ));
    }
    if Path::new("/.dockerenv").exists() || Path::new("/run/.containerenv").exists() {
        return Some(format!(
            "This is a container: the sign-in ends at 127.0.0.1:{port} inside it, which your browser cannot \
             reach. Sign in on your own machine instead (see docs/container.md), or publish the port."
        ));
    }
    None
}

/// [`login_with`] for a caller that only knows the service and `--key-env`: the tests and the older M4 seams use it.
pub fn run_login(
    store: &Store,
    service: Option<&str>,
    key_env: Option<&str>,
    input: &mut dyn BufRead,
    out: &mut dyn Write,
    err: &mut dyn Write,
    tty: bool,
) -> Result<i32, String> {
    let args = LoginArgs {
        service: service.map(str::to_string),
        key_env: key_env.map(str::to_string),
        ..LoginArgs::default()
    };
    login_with(store, &args, input, out, err, tty)
}

/// `freehand logout [service]` (`cli.cmd_login`): copilot, then an API key, then the ChatGPT sign-in, in upstream's
/// order.
pub fn logout(service: Option<&str>, key_env: Option<&str>) -> Result<i32, String> {
    let store = Store::new();
    let name = service.unwrap_or("chatgpt");
    if name == crate::copilot::PROVIDER && key_env.is_none() {
        let mut invoke = crate::copilot::RealInvoke;
        return logout_copilot(&store, &mut io::stdout(), &mut io::stderr(), &mut invoke);
    }
    if key_target(name, key_env).is_some() || name != "chatgpt" {
        return run_logout(&store, service, key_env, &mut io::stdout());
    }
    logout_chatgpt(&store)
}

/// `cmd_logout`'s copilot arm (`cli.cmd_logout`): the SDK runtime really signs out; without it, upstream's failure
/// sentence and exit 1 is the honest answer.
fn logout_copilot(
    store: &Store,
    out: &mut dyn Write,
    err: &mut dyn Write,
    invoke: &mut dyn crate::copilot::CopilotInvoke,
) -> Result<i32, String> {
    match invoke.invoke(store.root(), "logout", None, crate::copilot::DEFAULT_TIMEOUT) {
        Ok(result) => {
            let _ = writeln!(
                out,
                "Removed the active Copilot-managed sign-in. Credentials are managed by the official SDK runtime."
            );
            if py_truthy(result.get("authenticated").unwrap_or(&Value::Null)) {
                let _ = writeln!(
                    out,
                    "Another credential source remains active; check COPILOT_GITHUB_TOKEN, GH_TOKEN and gh auth."
                );
            }
            let _ = writeln!(
                out,
                "To revoke authorization, use GitHub Settings > Applications > Authorized OAuth Apps."
            );
            Ok(0)
        }
        Err(error) => {
            let _ = writeln!(err, "Copilot sign-out failed: {error}");
            Ok(1)
        }
    }
}

/// `cmd_logout`'s ChatGPT arm (`cli.cmd_logout`) with the revocation call upstream makes.
fn logout_chatgpt(store: &Store) -> Result<i32, String> {
    logout_chatgpt_with(store, &oauth::REAL_HTTP, &oauth::SYSTEM_CLOCK, &mut io::stdout())
}

/// [`logout_chatgpt`] with the HTTP client, clock and output injected, so the two sentences can be asserted offline.
pub(crate) fn logout_chatgpt_with(
    store: &Store,
    http: &dyn oauth::HttpClient,
    clock: &dyn oauth::Clock,
    out: &mut dyn Write,
) -> Result<i32, String> {
    let signed_in = store
        .active()
        .map_err(|err| err.to_string())?
        .map(|account| py_truthy(account.get("refresh_token").unwrap_or(&Value::Null)))
        .unwrap_or(false);
    if !signed_in {
        let _ = writeln!(out, "Not signed in.");
        return Ok(0);
    }
    let revoked = oauth::logout(store, http, clock).map_err(|err| err.to_string())?;
    if revoked {
        let _ = writeln!(out, "Signed out; the refresh token was revoked.");
    } else {
        let _ = writeln!(
            out,
            "Signed out locally, but revocation could not be confirmed. To be sure, disconnect Freehand in \
             ChatGPT Settings > Security and login > Sign in with ChatGPT."
        );
    }
    Ok(0)
}

/// [`logout`] with the store and the output stream injected.
pub fn run_logout(
    store: &Store,
    service: Option<&str>,
    key_env: Option<&str>,
    out: &mut dyn Write,
) -> Result<i32, String> {
    let service = service.unwrap_or("chatgpt");
    if let Some(target) = key_target(service, key_env) {
        let removed = store.set_api_key(&target.var, None).map_err(|err| err.to_string())?;
        let _ = writeln!(
            out,
            "{}",
            if removed {
                format!("Removed the saved {} API key.", target.label)
            } else {
                format!("No {} API key is saved.", target.label)
            }
        );
        return Ok(0);
    }
    let data = store.load().map_err(|err| err.to_string())?;
    let has_token = active_account(&data)
        .as_ref()
        .map(|acct| py_truthy(acct.get("refresh_token").unwrap_or(&Value::Null)))
        .unwrap_or(false);
    if !has_token {
        let _ = writeln!(out, "Not signed in.");
        return Ok(0);
    }
    // `_clear_tokens` keeps `client_id`, `subject`, `email`, `host_id` and `saved_at`: only these four go
    // (`auth._clear_tokens`), which is what lets a later sign-in reuse the issued client ID.
    let mut data = data;
    if let Some(acct) = account_mut(&mut data) {
        for key in ["access_token", "refresh_token", "id_token", "expires_at"] {
            if let Some(object) = acct.as_object_mut() {
                object.remove(key);
            }
        }
    }
    store.save(&data).map_err(|err| err.to_string())?;
    let _ = writeln!(
        out,
        "Signed out locally, but revocation could not be confirmed. To be sure, disconnect Freehand in ChatGPT \
         Settings > Security and login > Sign in with ChatGPT."
    );
    Ok(0)
}

/// What `login`/`logout` act on when the target is an API key: the label shown and the variable's name.
struct KeyTarget {
    label: String,
    var: String,
    /// `--key-env NAME` (or the top-level `--api-key-env`): upstream prints the extra "name it in the settings" line.
    custom: bool,
}

/// `key_target` (`cli.key_target`): `--key-env` wins over the service table.
fn key_target(service: &str, key_env: Option<&str>) -> Option<KeyTarget> {
    if let Some(name) = key_env.filter(|name| !name.is_empty()) {
        return Some(KeyTarget {
            label: name.to_string(),
            var: name.to_string(),
            custom: true,
        });
    }
    KEY_SERVICES
        .iter()
        .find(|(name, _, _)| *name == service)
        .map(|(_, label, var)| KeyTarget {
            label: (*label).to_string(),
            var: (*var).to_string(),
            custom: false,
        })
}

/// `plan_line()` (`cli.plan_line`), the same middle dot included.
pub fn plan_line() -> String {
    format!("Using ChatGPT plan \u{b7} Manage usage: {USAGE_URL}")
}

/// One line of input, stripped as Python's `str.strip()` does; the end of input reads as an empty key.
fn read_line_text(input: &mut dyn BufRead) -> Result<String, String> {
    let mut line = String::new();
    input.read_line(&mut line).map_err(|err| err.to_string())?;
    Ok(line.trim().to_string())
}

/// `read_secret` (`cli.read_secret`): one line typed with the terminal's echo off.
///
/// The prompt says "not shown", so the terminal must not echo the key into the scrollback. The console mode is
/// restored before returning, and on a pipe the caller keeps the ordinary reader.
#[cfg(windows)]
fn read_secret_line() -> Result<String, String> {
    use std::io::Write as _;

    #[link(name = "kernel32")]
    extern "system" {
        fn GetStdHandle(which: u32) -> *mut std::ffi::c_void;
        fn GetConsoleMode(handle: *mut std::ffi::c_void, mode: *mut u32) -> i32;
        fn SetConsoleMode(handle: *mut std::ffi::c_void, mode: u32) -> i32;
    }
    const STD_INPUT_HANDLE: u32 = 0xFFFF_FFF6; // -10 as a DWORD
    const ENABLE_ECHO_INPUT: u32 = 0x0004;

    // SAFETY: Win32 console/process call on a process-global handle; every return value is checked before use.
    let input = unsafe { GetStdHandle(STD_INPUT_HANDLE) };
    if input.is_null() {
        return Err("standard input is not a console".to_string());
    }
    let mut mode = 0u32;
    // SAFETY: Win32 console/process call on a process-global handle; every return value is checked before use.
    if unsafe { GetConsoleMode(input, &mut mode) } == 0 {
        return Err("the console mode could not be read".to_string());
    }
    // SAFETY: Win32 console/process call on a process-global handle; every return value is checked before use.
    unsafe { SetConsoleMode(input, mode & !ENABLE_ECHO_INPUT) };
    let mut line = String::new();
    let read = std::io::stdin().read_line(&mut line);
    // SAFETY: Win32 console/process call on a process-global handle; every return value is checked before use.
    unsafe { SetConsoleMode(input, mode) };
    let _ = writeln!(std::io::stdout());
    read.map_err(|err| format!("could not read the key: {err}"))?;
    Ok(line.trim().to_string())
}

/// `read_secret` on Unix: `stty` is already how this build talks to the terminal, so the secret path uses it too.
#[cfg(not(windows))]
fn read_secret_line() -> Result<String, String> {
    // `freehand_core::win::command` is the same constructor every other child process in the port uses (on Unix it is
    // a plain `Command`, on Windows it hides the console window).
    let status = |args: &[&str]| {
        let mut command = freehand_core::win::command("stty");
        command.args(args).status()
    };
    let _ = status(&["-echo"]);
    let mut line = String::new();
    let read = std::io::stdin().read_line(&mut line);
    let _ = status(&["echo"]);
    read.map_err(|err| format!("could not read the key: {err}"))?;
    Ok(line.trim().to_string())
}

/// `load_settings()`: `config.json`, or `{}` when it is missing or cannot be used (`session.load_settings`).
fn load_settings(root: &Path) -> Value {
    match fs::read_to_string(paths::settings_path_under(root)) {
        Ok(text) => match serde_json::from_str::<Value>(&text) {
            Ok(value @ Value::Object(_)) => value,
            _ => Value::Object(Map::new()),
        },
        Err(_) => Value::Object(Map::new()),
    }
}

/// `data["accounts"].get(data["active"])` (`auth.Store.active`); `active` is a subject string or `null`.
fn active_account(data: &Value) -> Option<Value> {
    let subject = data.get("active")?.as_str()?;
    data.get("accounts")?
        .get(subject)
        .filter(|account| account.is_object())
        .cloned()
}

/// The active account inside a loaded document, mutable, for `_clear_tokens`.
fn account_mut(data: &mut Value) -> Option<&mut Value> {
    let subject = data.get("active")?.as_str()?.to_string();
    data.get_mut("accounts")?.get_mut(&subject)
}

/// `acct.get("email") or acct["subject"]` (`cli.remote_sign_in`), without the `KeyError` upstream would raise on a record
/// that has neither.
fn who(account: &Value) -> String {
    match account.get("email") {
        Some(email) if py_truthy(email) => py_str(email),
        _ => account
            .get("subject")
            .map(py_str)
            .unwrap_or_else(|| "(unknown)".to_string()),
    }
}

/// `float(acct.get("expires_at") or 0)`: a missing value is 0, and a value that is not a number is treated as 0
/// here instead of raising as Python would.
fn py_float(value: &Value) -> f64 {
    match value {
        Value::Number(number) => number.as_f64().unwrap_or(0.0),
        Value::String(text) => text.trim().parse().unwrap_or(0.0),
        _ => 0.0,
    }
}

fn now_secs() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs_f64())
        .unwrap_or(0.0)
}

fn env_set(name: &str) -> bool {
    std::env::var_os(name).map(|value| !value.is_empty()).unwrap_or(false)
}

/// Create `root` with `0700` on Unix when it is new (`auth.get_json`); an existing directory keeps its mode, as
/// `mkdir(mode=…)` does.
fn private_dir(root: &Path) -> io::Result<()> {
    let existed = root.exists();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        fs::DirBuilder::new().recursive(true).mode(0o700).create(root)?;
    }
    #[cfg(not(unix))]
    {
        fs::create_dir_all(root)?;
    }
    if !existed {
        restrict(root, true);
    }
    Ok(())
}

/// Make `path` readable by its owner only.
///
/// Unix: `0600` for a file, `0700` for a directory. Windows: no mode bits exist, so the ACL is replaced with a
/// full-control entry for the current user; the profile directory's inheritable ACL already keeps `%USERPROFILE%`
/// private, so a failure here is not fatal.
///
/// Directories grant `(OI)(CI)` to the user **and** to SYSTEM and Administrators. Without the inheritance flags the
/// directory's later children got the creating process's *default* DACL instead: when the app was started elevated
/// (the admin installer's Finish page does that), that DACL named only Administrators/SYSTEM, so WebView2's data
/// directory could not be created (`无法创建数据目录`, 2026-12-15). `docs/18` L-65.
pub(crate) fn restrict(path: &Path, directory: bool) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = if directory { 0o700 } else { 0o600 };
        let _ = fs::set_permissions(path, fs::Permissions::from_mode(mode));
    }
    #[cfg(windows)]
    {
        if std::env::var_os("FREEHAND_SKIP_ACL").is_some() {
            return;
        }
        let user = match (std::env::var("USERDOMAIN"), std::env::var("USERNAME")) {
            (Ok(domain), Ok(name)) if !domain.is_empty() && !name.is_empty() => format!("{domain}\\{name}"),
            (_, Ok(name)) if !name.is_empty() => name,
            _ => return,
        };
        let mut icacls = std::process::Command::new("icacls");
        // `icacls` is a console program: a GUI-hosted backend would otherwise flash a console window for it.
        freehand_core::win::hide_console(&mut icacls);
        icacls.arg(path).arg("/inheritance:r");
        if directory {
            icacls
                .arg("/grant:r")
                .arg(format!("{user}:(OI)(CI)F"))
                .arg("/grant:r")
                .arg("*S-1-5-18:(OI)(CI)F")
                .arg("/grant:r")
                .arg("*S-1-5-32-544:(OI)(CI)F");
        } else {
            icacls.arg("/grant:r").arg(format!("{user}:F"));
        }
        let _ = icacls
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status();
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = (path, directory);
    }
}

/// `uuid.uuid4()` as `urn:uuid:…`: version 4, RFC 4122 variant.
fn uuid4() -> String {
    let mut bytes = [0u8; 16];
    if !fill_random(&mut bytes) {
        // No system source: mix the clock and the process so the value is still unique to this install.
        let mixed = now_secs().to_bits() ^ (std::process::id() as u64) << 32 ^ 0x9E37_79B9_7F4A_7C15;
        let mut state = mixed | 1;
        for byte in bytes.iter_mut() {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            *byte = (state & 0xFF) as u8;
        }
    }
    bytes[6] = (bytes[6] & 0x0F) | 0x40;
    bytes[8] = (bytes[8] & 0x3F) | 0x80;
    let hex: String = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
    format!(
        "{}-{}-{}-{}-{}",
        &hex[0..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..32]
    )
}

// ----------------------------------------------------------------------------------------------------------------------
// Model discovery (`auth.list_models`, `cli.cmd_models` and `cli.cmd_check`)

/// One model a credential may use: the slug the API takes, and the name to show when it differs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelEntry {
    pub slug: String,
    pub name: String,
}

/// Why a model list could not be fetched, in the categories `connections.discovery_error` maps to fixed sentences
/// (`connections.discovery_error`): a numeric status, a timeout, a network failure, or "this service has no list".
#[derive(Debug, Clone)]
pub struct ListError {
    pub status: Option<u16>,
    pub timeout: bool,
    pub network: bool,
    /// A message for the sentence categories that keep one (credentials, sign-in); empty otherwise.
    pub detail: String,
}

impl ListError {
    pub fn unknown(detail: impl Into<String>) -> Self {
        ListError {
            status: None,
            timeout: false,
            network: false,
            detail: detail.into(),
        }
    }
}

/// `connections.discovery_error`'s sentence for this error.
pub fn discovery_message(error: &ListError) -> String {
    if let Some(status) = error.status {
        return match status {
            401 => "Authentication failed (HTTP 401). Check the API key or sign in again.".to_string(),
            403 => "Access denied (HTTP 403). Check this credential's permissions.".to_string(),
            404 | 405 => format!(
                "Model list endpoint not found or unsupported (HTTP {status}). Check the address; a model ID can \
                 still be entered manually."
            ),
            408 | 504 => "Connection check timed out. Try again later.".to_string(),
            other => format!("The service could not list models (HTTP {other}). Try again later."),
        };
    }
    if error.timeout {
        return "Connection check timed out. Try again later.".to_string();
    }
    if error.network {
        return "Could not reach the service. Check the address, network and TLS certificates.".to_string();
    }
    if !error.detail.is_empty() {
        return error.detail.clone();
    }
    "Could not load models. This service may not support model discovery; a model ID can still be entered manually."
        .to_string()
}

/// `auth.list_models`: the models this credential may use, in the server's order. The ChatGPT plan
/// answers `{"models": [...]}` (slug/display_name/visibility), an API key the standard `{"data": [{"id": ...}]}`.
///
/// The HTTP client is built per call because a discovery list must never hang a command: upstream's default timeout is
/// five seconds, and the CLI passes that everywhere it is not deliberately longer.
pub fn list_models(token: &str, api_base: &str, provider: &str) -> Result<Vec<ModelEntry>, ListError> {
    list_models_with_timeout(token, api_base, provider, 5.0)
}

/// [`list_models`] with the timeout named, which `check` does not shorten and the desktop app may raise.
///
/// The request runs on its own thread: `reqwest::blocking` builds (and drops) a Tokio runtime, and dropping one from
/// inside this binary's `#[tokio::main]` context panics. A plain thread has no runtime to conflict with, and a model
/// list is a short, self-contained call.
pub fn list_models_with_timeout(
    token: &str,
    api_base: &str,
    provider: &str,
    timeout: f64,
) -> Result<Vec<ModelEntry>, ListError> {
    let url = models_url(api_base, provider);
    let token = token.to_string();
    let provider = provider.to_string();

    std::thread::spawn(move || request_models(&url, &token, &provider, timeout))
        .join()
        .unwrap_or_else(|_| Err(ListError::unknown("")))
}

/// The page a model list is fetched from.
///
/// * OpenAI-compatible services: `auth.list_models`'s `GET {api_base}/models`, which is also what
///   the Bedrock Chat route's `/openai/v1` base and Azure's `/openai/v1` base would answer if they listed one.
/// * Anthropic, including Bedrock's and Foundry's `/anthropic` bases: upstream refreshes its list through the SDK's
///   `client.models.list(limit=1000)` (`session.refresh_models`, `anthropic/resources/models.py:172`), which posts
///   `GET {base}/v1/models?limit=1000` with `x-api-key` and `anthropic-version`. The search is the one upstream's
///   address arithmetic produces, so the first real endpoint for each service is the one asked.
pub fn models_url(api_base: &str, provider: &str) -> String {
    let base = api_base.trim_end_matches('/');
    if provider == freehand_providers::ANTHROPIC {
        format!("{base}/v1/models?limit=1000")
    } else {
        format!("{base}/models")
    }
}

/// The blocking half of [`list_models_with_timeout`].
fn request_models(url: &str, token: &str, provider: &str, timeout: f64) -> Result<Vec<ModelEntry>, ListError> {
    if url.trim_end_matches('/') == "/models" {
        return Err(ListError::unknown(""));
    }
    let client = reqwest::blocking::Client::builder()
        .timeout(std::time::Duration::from_secs_f64(timeout.max(0.001)))
        .build()
        .map_err(|error| ListError::unknown(error.to_string()))?;
    let mut request = client.get(url).header("Accept", "application/json");
    if provider == freehand_providers::ANTHROPIC {
        request = request
            .header("x-api-key", token)
            .header("anthropic-version", "2023-06-01");
    } else {
        request = request.header("Authorization", format!("Bearer {token}"));
    }
    let response = match request.send() {
        Ok(response) => response,
        Err(error) => {
            return Err(ListError {
                status: None,
                timeout: error.is_timeout(),
                network: error.is_connect() || error.is_request(),
                detail: String::new(),
            })
        }
    };
    let status = response.status();
    if !status.is_success() {
        return Err(ListError {
            status: Some(status.as_u16()),
            timeout: false,
            network: false,
            detail: String::new(),
        });
    }
    let body = response.text().map_err(|_| ListError::unknown(""))?;
    let data: Value = serde_json::from_str(&body).map_err(|_| ListError::unknown(""))?;
    if let Some(models) = data.get("models").and_then(Value::as_array) {
        return Ok(models
            .iter()
            .filter(|model| {
                model
                    .get("visibility")
                    .and_then(Value::as_str)
                    .map(|visibility| visibility == "list")
                    .unwrap_or(true)
            })
            .filter_map(|model| {
                let slug = model.get("slug").and_then(Value::as_str)?.to_string();
                if slug.is_empty() {
                    return None;
                }
                let name = model
                    .get("display_name")
                    .and_then(Value::as_str)
                    .filter(|name| !name.is_empty())
                    .unwrap_or(&slug)
                    .to_string();
                Some(ModelEntry { slug, name })
            })
            .collect());
    }
    let models = data.get("data").and_then(Value::as_array).cloned().unwrap_or_default();
    Ok(models
        .iter()
        .filter_map(|model| {
            let slug = model.get("id").and_then(Value::as_str)?.to_string();
            if slug.is_empty() {
                return None;
            }
            Some(ModelEntry {
                slug: slug.clone(),
                name: slug,
            })
        })
        .collect())
}

#[cfg(unix)]
fn fill_random(buffer: &mut [u8]) -> bool {
    use std::io::Read;
    match fs::File::open("/dev/urandom") {
        Ok(mut source) => source.read_exact(buffer).is_ok(),
        Err(_) => false,
    }
}

#[cfg(windows)]
fn fill_random(buffer: &mut [u8]) -> bool {
    use std::ffi::c_void;
    #[link(name = "bcrypt")]
    extern "system" {
        fn BCryptGenRandom(algorithm: *mut c_void, bytes: *mut u8, count: u32, flags: u32) -> i32;
    }
    /// `BCRYPT_USE_SYSTEM_PREFERRED_RNG`.
    const SYSTEM_PREFERRED_RNG: u32 = 0x0000_0002;
    // SAFETY: `buffer` is a live mutable slice and the call writes at most `len` bytes into it; the status is
    // checked before the bytes are used.
    let status = unsafe {
        BCryptGenRandom(
            std::ptr::null_mut(),
            buffer.as_mut_ptr(),
            buffer.len() as u32,
            SYSTEM_PREFERRED_RNG,
        )
    };
    status >= 0
}

#[cfg(not(any(unix, windows)))]
fn fill_random(_buffer: &mut [u8]) -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `session.refresh_models`: Anthropic lists through the SDK's `client.models.list`, whose
    /// path is `/v1/models` with `limit=1000`; everything else is the plain `GET {api_base}/models` of
    /// `auth.list_models`. A Bedrock or Foundry `/anthropic` base and a gateway's base without `/v1` all get the SDK
    /// path, so their first request is the one upstream would make.
    #[test]
    fn models_url_follows_the_api_the_provider_speaks() {
        assert_eq!(
            models_url("https://api.anthropic.com", "anthropic"),
            "https://api.anthropic.com/v1/models?limit=1000"
        );
        assert_eq!(
            models_url("https://bedrock-runtime.us-east-1.amazonaws.com/anthropic", "anthropic"),
            "https://bedrock-runtime.us-east-1.amazonaws.com/anthropic/v1/models?limit=1000"
        );
        assert_eq!(
            models_url("https://contoso-ai.services.ai.azure.com/anthropic/", "anthropic"),
            "https://contoso-ai.services.ai.azure.com/anthropic/v1/models?limit=1000"
        );
        assert_eq!(
            models_url("https://contoso-ai.openai.azure.com/openai/v1/", "openai-responses"),
            "https://contoso-ai.openai.azure.com/openai/v1/models"
        );
        assert_eq!(
            models_url(
                "https://bedrock-runtime.us-east-1.amazonaws.com/openai/v1",
                "openai-chat"
            ),
            "https://bedrock-runtime.us-east-1.amazonaws.com/openai/v1/models"
        );
    }

    #[test]
    fn key_target_prefers_the_custom_name_over_the_service_table() {
        let custom = key_target("openai", Some("MY_KEY")).unwrap();
        assert_eq!(custom.var, "MY_KEY");
        assert!(custom.custom);
        let table = key_target("openai", None).unwrap();
        assert_eq!(table.var, "OPENAI_API_KEY");
        assert_eq!(table.label, "OpenAI");
        assert!(!table.custom);
        assert!(key_target("chatgpt", None).is_none());
    }

    #[test]
    fn a_plain_status_reads_as_upstream_when_nothing_is_stored() {
        let dir = std::env::temp_dir().join(format!("fh-auth-unit-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let store = Store::at(&dir);
        let (lines, code) = status_lines(&store).unwrap();
        assert_eq!(lines[0], "Not signed in with ChatGPT (`freehand login`).");
        assert!(lines.iter().any(|line| line.starts_with("Credentials: ")));
        assert!(code == 0 || code == 1);
        let _ = fs::remove_dir_all(&dir);
    }

    // ---- `login copilot` / `logout copilot` / `status` with the runtime's operation injected ----------------------

    /// A [`crate::copilot::CopilotInvoke`] that answers with a fixed result and records the operations asked for.
    struct FakeCopilot {
        answer: Result<Value, crate::copilot::CopilotError>,
        notice: Option<Value>,
        seen: Vec<String>,
    }

    impl crate::copilot::CopilotInvoke for FakeCopilot {
        fn invoke(
            &mut self,
            _home: &Path,
            operation: &str,
            notify: Option<&mut dyn FnMut(&Value)>,
            _timeout: std::time::Duration,
        ) -> Result<Value, crate::copilot::CopilotError> {
            self.seen.push(operation.to_string());
            if let (Some(notice), Some(notify)) = (self.notice.clone(), notify) {
                notify(&notice);
            }
            self.answer.clone()
        }
    }

    fn copilot_scratch(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("fh-auth-copilot-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn login_copilot_prints_the_device_code_then_upstreams_success_lines() {
        let dir = copilot_scratch("login");
        let store = Store::at(&dir);
        let mut invoke = FakeCopilot {
            answer: Ok(serde_json::json!({"authenticated": true, "login": "octocat"})),
            notice: Some(serde_json::json!({
                "login": {"url": "https://github.com/login/device", "code": "ABCD-1234"}
            })),
            seen: Vec::new(),
        };
        let args = LoginArgs {
            service: Some("copilot".to_string()),
            no_browser: true,
            allow_plaintext: true,
            ..LoginArgs::default()
        };
        let mut out = Vec::new();
        let mut err = Vec::new();
        let code = login_copilot_with(&store, &args, &mut out, &mut err, &mut invoke).unwrap();
        assert_eq!(code, 0);
        assert_eq!(invoke.seen, ["login"]);
        assert_eq!(
            String::from_utf8(out).unwrap(),
            "Starting the official Copilot runtime (first use may download it).\n\
             Open https://github.com/login/device and enter code ABCD-1234.\n\
             Signed in with GitHub Copilot as octocat.\n\
             Requests use your Copilot subscription and are subject to its usage limits and billing.\n\
             Use `freehand --provider copilot`, or sign in with --default for new sessions.\n"
        );
        assert!(err.is_empty());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn login_copilot_default_writes_the_provider_and_skips_the_use_hint() {
        let dir = copilot_scratch("default");
        let store = Store::at(&dir);
        let mut invoke = FakeCopilot {
            answer: Ok(serde_json::json!({"authenticated": true, "login": ""})),
            notice: None,
            seen: Vec::new(),
        };
        let args = LoginArgs {
            service: Some("copilot".to_string()),
            default: true,
            no_browser: true,
            allow_plaintext: true,
            ..LoginArgs::default()
        };
        let mut out = Vec::new();
        let mut err = Vec::new();
        let code = login_copilot_with(&store, &args, &mut out, &mut err, &mut invoke).unwrap();
        assert_eq!(code, 0);
        let out = String::from_utf8(out).unwrap();
        // An empty `login` falls back to upstream's wording, not to an empty name.
        assert!(
            out.contains("Signed in with GitHub Copilot as your GitHub account."),
            "{out}"
        );
        assert!(!out.contains("Use `freehand --provider copilot`"), "{out}");
        let settings = load_settings(&dir);
        assert_eq!(settings["provider"], serde_json::json!("copilot"));
        assert_eq!(
            settings["connections"][settings["active_connection"].as_str().unwrap()]["name"],
            serde_json::json!("GitHub Copilot")
        );
        assert!(err.is_empty());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn login_copilot_reports_an_incomplete_sign_in_and_a_runtime_failure() {
        let dir = copilot_scratch("login-fail");
        let store = Store::at(&dir);
        let args = LoginArgs {
            service: Some("copilot".to_string()),
            no_browser: true,
            allow_plaintext: true,
            ..LoginArgs::default()
        };

        let mut invoke = FakeCopilot {
            answer: Ok(serde_json::json!({"authenticated": false})),
            notice: None,
            seen: Vec::new(),
        };
        let mut out = Vec::new();
        let mut err = Vec::new();
        let code = login_copilot_with(&store, &args, &mut out, &mut err, &mut invoke).unwrap();
        assert_eq!(code, 1);
        assert_eq!(
            String::from_utf8(err).unwrap(),
            "GitHub Copilot sign-in was not completed.\n"
        );
        assert!(!out.is_empty(), "the runtime's starting line is printed first");

        let mut invoke = FakeCopilot {
            answer: Err(crate::copilot::CopilotError::new(crate::copilot::INSTALL)),
            notice: None,
            seen: Vec::new(),
        };
        let mut out = Vec::new();
        let mut err = Vec::new();
        let code = login_copilot_with(&store, &args, &mut out, &mut err, &mut invoke).unwrap();
        assert_eq!(code, 1);
        assert_eq!(
            String::from_utf8(err).unwrap(),
            format!("Copilot sign-in failed: {}\n", crate::copilot::INSTALL)
        );
        assert_eq!(
            load_settings(&dir),
            serde_json::json!({}),
            "a failed sign-in changes no settings"
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn logout_copilot_prints_upstreams_two_or_three_lines() {
        let dir = copilot_scratch("logout");
        let store = Store::at(&dir);

        // Another credential source still active: the second sentence appears.
        let mut invoke = FakeCopilot {
            answer: Ok(serde_json::json!({"authenticated": true})),
            notice: None,
            seen: Vec::new(),
        };
        let mut out = Vec::new();
        let mut err = Vec::new();
        let code = logout_copilot(&store, &mut out, &mut err, &mut invoke).unwrap();
        assert_eq!(code, 0);
        assert_eq!(invoke.seen, ["logout"]);
        assert_eq!(
            String::from_utf8(out).unwrap(),
            "Removed the active Copilot-managed sign-in. Credentials are managed by the official SDK runtime.\n\
             Another credential source remains active; check COPILOT_GITHUB_TOKEN, GH_TOKEN and gh auth.\n\
             To revoke authorization, use GitHub Settings > Applications > Authorized OAuth Apps.\n"
        );
        assert!(err.is_empty());

        // Nothing remains: upstream prints two lines.
        let mut invoke = FakeCopilot {
            answer: Ok(serde_json::json!({"authenticated": false})),
            notice: None,
            seen: Vec::new(),
        };
        let mut out = Vec::new();
        let mut err = Vec::new();
        logout_copilot(&store, &mut out, &mut err, &mut invoke).unwrap();
        assert_eq!(
            String::from_utf8(out).unwrap(),
            "Removed the active Copilot-managed sign-in. Credentials are managed by the official SDK runtime.\n\
             To revoke authorization, use GitHub Settings > Applications > Authorized OAuth Apps.\n"
        );

        // A runtime failure is upstream's sign-out sentence and exit 1.
        let mut invoke = FakeCopilot {
            answer: Err(crate::copilot::CopilotError::new(crate::copilot::INSTALL)),
            notice: None,
            seen: Vec::new(),
        };
        let mut out = Vec::new();
        let mut err = Vec::new();
        let code = logout_copilot(&store, &mut out, &mut err, &mut invoke).unwrap();
        assert_eq!(code, 1);
        assert_eq!(
            String::from_utf8(err).unwrap(),
            format!("Copilot sign-out failed: {}\n", crate::copilot::INSTALL)
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn request_key_trims_and_rejects_unexpected_characters() {
        let dir = std::env::temp_dir().join(format!("fh-auth-key-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let store = Store::at(&dir);
        store.set_api_key("FH_TEST_REQUEST_KEY", Some("  sk-ok  ")).unwrap();
        assert_eq!(
            request_key(&store, Provider::Responses, Some("FH_TEST_REQUEST_KEY")).unwrap(),
            Some("sk-ok".to_string())
        );
        store.set_api_key("FH_TEST_REQUEST_KEY", Some("sk-bad\u{7f}")).unwrap();
        assert_eq!(
            request_key(&store, Provider::Responses, Some("FH_TEST_REQUEST_KEY")),
            Err("Invalid API key for FH_TEST_REQUEST_KEY; check the value for unexpected characters.".to_string())
        );
        store.set_api_key("FH_TEST_REQUEST_KEY", Some("sk-é")).unwrap();
        assert!(request_key(&store, Provider::Responses, Some("FH_TEST_REQUEST_KEY")).is_err());
        // A whitespace-only key is invalid, not "no key".
        store.set_api_key("FH_TEST_REQUEST_KEY", Some("   ")).unwrap();
        assert!(request_key(&store, Provider::Responses, Some("FH_TEST_REQUEST_KEY")).is_err());
        // No key configured at all is not an error.
        assert_eq!(
            request_key(&store, Provider::Responses, Some("FH_TEST_MISSING_KEY")).unwrap(),
            None
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn aimlapi_is_listed_next_to_openrouter_in_presets() {
        let ids: Vec<&str> = KEY_SERVICES.iter().map(|entry| entry.0).collect();
        assert_eq!(
            ids.iter().position(|id| *id == "aimlapi"),
            ids.iter().position(|id| *id == "openrouter").map(|at| at + 1)
        );
        let preset = crate::service::preset("aimlapi").expect("aimlapi is a login service");
        assert_eq!(preset.label, "AI/ML API");
        assert_eq!(preset.provider, "openai-chat");
        assert_eq!(preset.api_key_env, Some("AIMLAPI_API_KEY"));
        assert_eq!(preset.api_base, Some("https://api.aimlapi.com/v1"));
        assert_eq!(preset.model, Some("anthropic/claude-opus-5.5"));
    }

    #[test]
    fn status_lists_a_ready_copilot_runtime_and_succeeds_on_it_alone() {
        let dir = copilot_scratch("status");
        let store = Store::at(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::write(
            dir.join(freehand_core::copilot::STATUS_FILE),
            r#"{"authenticated": true, "login": "octocat"}"#,
        )
        .unwrap();
        // The interpreter probe is what `ready` needs; a test cannot install the SDK, so the answer is pinned for the
        // duration of this test and dropped afterwards (the probe would say false again with no variable set).
        freehand_core::copilot::set_available_cache(Some(true));
        let (lines, code) = status_lines(&store).unwrap();
        freehand_core::copilot::set_available_cache(None);
        assert!(
            lines
                .iter()
                .any(|line| line == "GitHub Copilot: configured (official runtime verifies credentials when used)."),
            "{lines:?}"
        );
        assert_eq!(
            code, 0,
            "a Copilot sign-in alone makes `status` succeed (cli.cmd_status)"
        );
        let _ = fs::remove_dir_all(&dir);
    }
}
