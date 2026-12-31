//! `login` (`cli.cmd_login`): API keys, Google Cloud services and the ChatGPT sign-in.

use super::chatgpt::login_chatgpt;
use super::connections::set_default_provider;
use super::copilot_login::login_copilot;
use super::helpers::{env_set, load_settings, read_line_text, read_secret_line};
use super::*;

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

/// What `login`/`logout` act on when the target is an API key: the label shown and the variable's name.
pub(super) struct KeyTarget {
    pub(super) label: String,
    pub(super) var: String,
    /// `--key-env NAME` (or the top-level `--api-key-env`): upstream prints the extra "name it in the settings" line.
    pub(super) custom: bool,
}

/// `key_target` (`cli.key_target`): `--key-env` wins over the service table.
pub(super) fn key_target(service: &str, key_env: Option<&str>) -> Option<KeyTarget> {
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

/// `auth.google_problem` as this build can answer it: see [`freehand_providers::google::problem`]
/// for the documented substitution of "the credential file exists and parses" for "the `google-auth` package is
/// importable".
pub fn google_problem() -> Option<String> {
    freehand_providers::google::problem()
}
