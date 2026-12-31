//! `--setup`: an interactive wizard that writes `extras.json` and saves the API key through the existing
//! `freehand login <service> --key-env <NAME>` flow (so `auth.json` keeps its upstream format and 0600 ACL).

use std::io::{BufRead, Write};
use std::path::Path;

use freehand_routing::config::{self, Approval, Route};

pub struct Preset {
    pub key: &'static str,
    pub label: &'static str,
    pub provider: &'static str,
    pub api_base: &'static str,
    pub api_key_env: &'static str,
    pub model: &'static str,
    /// Service name passed to `freehand login` (only used to label the prompt; `--key-env` decides the key slot).
    pub login_service: &'static str,
    /// Default daily call budget offered by the wizard (free-tier channels); `None` = unlimited.
    pub budget: Option<u64>,
    /// A channel that has no generic default model requires the person to type a model slug.
    pub require_model: bool,
}

pub const PRESETS: &[Preset] = &[
    Preset {
        key: "openai",
        label: "OpenAI（Responses API；密钥存到 OPENAI_API_KEY）",
        provider: "openai-responses",
        api_base: "",
        api_key_env: "OPENAI_API_KEY",
        model: "gpt-6.1-sol",
        login_service: "openai",
        budget: None,
        require_model: false,
    },
    Preset {
        key: "anthropic",
        label: "Anthropic（Claude API）",
        provider: "anthropic",
        api_base: "",
        api_key_env: "ANTHROPIC_API_KEY",
        model: "",
        login_service: "anthropic",
        budget: None,
        require_model: false,
    },
    Preset {
        key: "openrouter",
        label: "OpenRouter（OpenAI 兼容）",
        provider: "openai-chat",
        api_base: "https://openrouter.ai/api/v1",
        api_key_env: "OPENROUTER_API_KEY",
        model: "",
        login_service: "openai",
        budget: None,
        require_model: false,
    },
    Preset {
        key: "custom",
        label: "自定义 OpenAI 兼容网关（本地/自建/其他云）",
        provider: "openai-chat",
        api_base: "http://127.0.0.1:8000/v1",
        api_key_env: "GATEWAY_API_KEY",
        model: "",
        login_service: "openai",
        budget: None,
        require_model: false,
    },
    Preset {
        key: "openrouter-free",
        label: "OpenRouter 免费模型（openrouter.ai/keys 免费 key；模型名带 :free，默认日预算 50）",
        provider: "openai-chat",
        api_base: "https://openrouter.ai/api/v1",
        api_key_env: "OPENROUTER_API_KEY",
        model: "",
        login_service: "openai",
        budget: Some(50),
        require_model: true,
    },
    Preset {
        key: "modelscope",
        label: "魔搭 ModelScope 免费额度（modelscope.cn 免费 key，默认日预算 2000）",
        provider: "openai-chat",
        api_base: "https://api-inference.modelscope.cn/v1",
        api_key_env: "MODELSCOPE_API_TOKEN",
        model: "deepseek-ai/DeepSeek-V4.1-Flash",
        login_service: "openai",
        budget: Some(2000),
        require_model: true,
    },
];

/// Turn off terminal echo for the duration of one line when standard input is a console (F53). A piped or
/// in-memory reader is unaffected.
struct EchoGuard {
    #[cfg(windows)]
    handle: *mut std::ffi::c_void,
    #[cfg(windows)]
    original: u32,
    #[cfg(unix)]
    active: bool,
}

impl EchoGuard {
    fn disable() -> Self {
        #[cfg(windows)]
        {
            #[link(name = "kernel32")]
            extern "system" {
                fn GetStdHandle(which: u32) -> *mut std::ffi::c_void;
                fn GetConsoleMode(handle: *mut std::ffi::c_void, mode: *mut u32) -> i32;
                fn SetConsoleMode(handle: *mut std::ffi::c_void, mode: u32) -> i32;
            }
            const STD_INPUT_HANDLE: u32 = 0xFFFF_FFF6;
            const ENABLE_ECHO_INPUT: u32 = 0x0004;
            // SAFETY: Win32 console/process calls on process-global handles; every return value is checked.
            let handle = unsafe { GetStdHandle(STD_INPUT_HANDLE) };
            let mut original = 0u32;
            // SAFETY: `original` is a valid out-pointer for the call.
            let ok = !handle.is_null() && unsafe { GetConsoleMode(handle, &mut original) } != 0;
            if ok {
                // SAFETY: the handle and mode came from GetConsoleMode above.
                unsafe { SetConsoleMode(handle, original & !ENABLE_ECHO_INPUT) };
            }
            Self { handle, original }
        }
        #[cfg(unix)]
        {
            use std::io::IsTerminal as _;
            let mut active = false;
            if std::io::stdin().is_terminal() {
                let _ = std::process::Command::new("stty")
                    .args(["-echo"])
                    .stdin(std::process::Stdio::inherit())
                    .status();
                active = true;
            }
            Self { active }
        }
    }
}

impl Drop for EchoGuard {
    fn drop(&mut self) {
        #[cfg(windows)]
        {
            #[link(name = "kernel32")]
            extern "system" {
                fn SetConsoleMode(handle: *mut std::ffi::c_void, mode: u32) -> i32;
            }
            if !self.handle.is_null() && self.original != 0 {
                // SAFETY: the handle and the saved mode came from this process's own console.
                unsafe { SetConsoleMode(self.handle, self.original) };
            }
        }
        #[cfg(unix)]
        {
            if self.active {
                let _ = std::process::Command::new("stty")
                    .args(["echo"])
                    .stdin(std::process::Stdio::inherit())
                    .status();
            }
        }
    }
}

/// Read one line without echoing it when the input is a console (F53). Looks the same to the caller as [`ask`]
/// with an empty default.
fn ask_secret(input: &mut dyn BufRead, out: &mut dyn Write, prompt: &str) -> Result<String, String> {
    let _ = write!(out, "{prompt}: ");
    let _ = out.flush();
    let guard = EchoGuard::disable();
    let mut line = String::new();
    let read = input.read_line(&mut line);
    drop(guard);
    let _ = writeln!(out);
    match read {
        Ok(0) | Err(_) => Err("输入结束，向导已取消（未写入任何配置）".to_string()),
        Ok(_) => Ok(line.trim().to_string()),
    }
}

fn ask(input: &mut dyn BufRead, out: &mut dyn Write, prompt: &str, default: &str) -> Result<String, String> {
    if default.is_empty() {
        let _ = write!(out, "{prompt}: ");
    } else {
        let _ = write!(out, "{prompt} [{default}]: ");
    }
    let _ = out.flush();
    let mut line = String::new();
    // EOF is an abort, not "accept the default" (X F10): piped empty input used to silently choose a provider and
    // turn the approval gate on.
    match input.read_line(&mut line) {
        Ok(0) | Err(_) => return Err("输入结束，向导已取消（未写入任何配置）".to_string()),
        Ok(_) => {}
    }
    let answer = line.trim();
    if answer.is_empty() {
        Ok(default.to_string())
    } else {
        Ok(answer.to_string())
    }
}

/// Run the wizard. `save_key(service, env_name, key)` stores the key (production: `freehand login --key-env`).
pub fn run(
    home: &Path,
    input: &mut dyn BufRead,
    out: &mut dyn Write,
    save_key: &mut dyn FnMut(&str, &str, &str) -> Result<(), String>,
) -> Result<(), String> {
    let _ = writeln!(
        out,
        "FreeHand-rs 设置向导（结果写入 {}）",
        config::config_path(home).display()
    );
    let _ = writeln!(
        out,
        "可随时直接编辑该文件；不加开关时核心行为与上游 freehand 完全一致。\n"
    );
    for (index, preset) in PRESETS.iter().enumerate() {
        let _ = writeln!(out, "  {}. {}", index + 1, preset.label);
    }
    let choice = ask(input, out, "选择提供商", "1")?;
    let index = choice
        .parse::<usize>()
        .ok()
        .filter(|n| (1..=PRESETS.len()).contains(n))
        .unwrap_or(1)
        - 1;
    let preset = &PRESETS[index];

    let api_base = ask(input, out, "API base（留空用默认）", preset.api_base)?;
    let mut model = ask(input, out, "模型（留空用默认）", preset.model)?;
    if preset.require_model && model.is_empty() {
        for _ in 0..3 {
            let _ = writeln!(out, "该渠道没有通用默认模型：请填写免费模型名（见服务商模型列表）。");
            model = ask(input, out, "模型", "")?;
            if !model.is_empty() {
                break;
            }
        }
        if model.is_empty() {
            return Err(format!("渠道 {} 需要模型名，未填写", preset.key));
        }
    }
    let api_key_env = ask(input, out, "密钥环境变量名", preset.api_key_env)?;
    let key = ask_secret(input, out, "API key（留空则跳过保存；已存在环境变量也可留空）")?;

    let mut saved_key = false;

    let default_budget = preset.budget.map(|budget| budget.to_string()).unwrap_or_default();
    let budget_text = ask(input, out, "每日调用预算（次数，留空不限）", &default_budget)?;
    let daily_budget = if budget_text.is_empty() {
        None
    } else {
        Some(
            budget_text
                .parse::<u64>()
                .ok()
                .filter(|budget| *budget > 0)
                .ok_or_else(|| format!("日预算必须是正整数或留空：{budget_text}"))?,
        )
    };
    let gate_answer = ask(
        input,
        out,
        "启用危险命令审批门？（拒绝 rm -rf / 强推等；--yolo 可临时放行）[Y/n]",
        "y",
    )?;
    let gate_enabled = !matches!(gate_answer.to_ascii_lowercase().as_str(), "n" | "no");

    // A broken extras.json is an error, never silently reset and overwritten (F51): nothing has been saved yet, so
    // the person can repair or move the file and run --setup again.
    let mut extras = config::load(home).map_err(|error| {
        format!(
            "无法读取现有配置 {}：{error}。请修复或移走该文件后重新运行 --setup（未写入任何配置）",
            config::config_path(home).display()
        )
    })?;
    let route = Route {
        name: preset.key.to_string(),
        provider: preset.provider.to_string(),
        api_base,
        api_key_env: api_key_env.clone(),
        model,
        priority: 1,
        daily_budget,
        cooldown_s: 60,
    };
    extras.setup_version = 1;
    extras.default_route = Some(route.name.clone());
    if let Some(existing) = extras.routes.iter_mut().find(|r| r.name == route.name) {
        *existing = route;
    } else {
        extras.routes.push(route);
    }
    extras.approval = Approval {
        enabled: gate_enabled,
        mode: "deny".to_string(),
        extra_patterns: extras.approval.extra_patterns,
    };
    // Every answer is collected and validated before anything is written (X F10): a rejected budget used to leave
    // the API key already saved in auth.json.
    if !key.is_empty() {
        save_key(preset.login_service, &api_key_env, &key)?;
        saved_key = true;
    }
    // 0.2.2.5: if the config write fails after the key was saved, say exactly that instead of only surfacing the
    // IO error (the key is already in auth.json and a retry with the same answers completes the setup).
    if let Err(error) = config::save(home, &extras) {
        if saved_key {
            return Err(format!(
                "{error}（密钥已保存到 auth.json，但 extras.json 未写入；重试 `freehand-rs --setup` 即可完成）"
            ));
        }
        return Err(error);
    }

    let _ = writeln!(out, "\n已写入 {}", config::config_path(home).display());
    if saved_key {
        let _ = writeln!(out, "密钥已保存到 auth.json（变量 {api_key_env}）。");
    } else {
        let _ = writeln!(
            out,
            "未保存密钥：可设置环境变量 {api_key_env}，或稍后运行 `freehand login openai --key-env {api_key_env}`。"
        );
    }
    let _ = writeln!(
        out,
        "审批门：{}",
        if gate_enabled {
            "已启用（--yolo 临时放行）"
        } else {
            "未启用"
        }
    );
    let _ = writeln!(
        out,
        "开始使用：freehand-rs -p \"你的任务\"    （其余参数原样传给 freehand）"
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    fn temp_home(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("fh-extras-setup-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn a_scripted_custom_gateway_writes_the_route_and_saves_the_key() {
        let home = temp_home("custom");
        let mut input = Cursor::new(b"4\nhttp://127.0.0.1:9000/v1\nmy-model\nMY_GW_KEY\nsecret-key\n\nn\n".to_vec());
        let mut out = Vec::new();
        let mut calls = Vec::new();
        run(&home, &mut input, &mut out, &mut |service, env, key| {
            calls.push((service.to_string(), env.to_string(), key.to_string()));
            Ok(())
        })
        .unwrap();
        assert_eq!(
            calls,
            vec![("openai".to_string(), "MY_GW_KEY".to_string(), "secret-key".to_string())]
        );
        let extras = config::load(&home).unwrap();
        let route = &extras.routes[0];
        assert_eq!(route.name, "custom");
        assert_eq!(route.provider, "openai-chat");
        assert_eq!(route.api_base, "http://127.0.0.1:9000/v1");
        assert_eq!(route.model, "my-model");
        assert_eq!(route.api_key_env, "MY_GW_KEY");
        assert_eq!(extras.default_route.as_deref(), Some("custom"));
        assert!(!extras.approval.enabled, "answer n disables the gate");
        assert!(!String::from_utf8(out).unwrap().contains("未保存密钥"));
    }

    #[test]
    fn defaults_work_with_empty_answers_and_no_key_skips_the_save() {
        let home = temp_home("defaults");
        let mut input = Cursor::new(b"\n\n\n\n\n\n\n".to_vec());
        let mut out = Vec::new();
        let mut called = false;
        run(&home, &mut input, &mut out, &mut |_, _, _| {
            called = true;
            Ok(())
        })
        .unwrap();
        assert!(!called, "an empty key must not call the login helper");
        let extras = config::load(&home).unwrap();
        assert_eq!(extras.routes[0].name, "openai");
        assert_eq!(extras.routes[0].api_key_env, "OPENAI_API_KEY");
        assert_eq!(extras.routes[0].model, "gpt-6.1-sol");
        assert!(extras.approval.enabled, "the gate defaults to on in the wizard");
        assert!(String::from_utf8(out).unwrap().contains("freehand-rs -p"));
    }

    #[test]
    fn a_failed_key_save_is_reported_and_keeps_the_rest_clean() {
        let home = temp_home("failkey");
        let mut input = Cursor::new(b"1\n\n\n\nsecret\n\ny\n".to_vec());
        let mut out = Vec::new();
        let error = run(&home, &mut input, &mut out, &mut |_, _, _| {
            Err("no freehand binary".into())
        })
        .unwrap_err();
        assert!(error.contains("no freehand binary"));
        assert!(
            !config::config_path(&home).exists(),
            "nothing is written when saving the key fails"
        );
    }

    #[test]
    fn the_openrouter_free_preset_requires_a_model_and_defaults_to_a_daily_budget() {
        let home = temp_home("free");
        let mut input = Cursor::new(b"5\n\n\nsome/model:free\n\n\n\nn\n".to_vec());
        let mut out = Vec::new();
        let mut called = false;
        run(&home, &mut input, &mut out, &mut |_, _, _| {
            called = true;
            Ok(())
        })
        .unwrap();
        assert!(!called);
        let extras = config::load(&home).unwrap();
        let route = &extras.routes[0];
        assert_eq!(route.name, "openrouter-free");
        assert_eq!(route.provider, "openai-chat");
        assert_eq!(route.api_base, "https://openrouter.ai/api/v1");
        assert_eq!(route.model, "some/model:free");
        assert_eq!(route.api_key_env, "OPENROUTER_API_KEY");
        assert_eq!(route.daily_budget, Some(50));
        let text = String::from_utf8(out).unwrap();
        assert!(text.contains("该渠道没有通用默认模型"), "{text}");
    }

    #[test]
    fn a_bad_daily_budget_is_refused_before_anything_is_written() {
        let home = temp_home("badbudget");
        let mut input = Cursor::new(b"4\n\nm\nK\n\ngarbage\n\n".to_vec());
        let mut out = Vec::new();
        let error = run(&home, &mut input, &mut out, &mut |_, _, _| Ok(())).unwrap_err();
        assert!(error.contains("日预算必须是正整数或留空"), "{error}");
        assert!(!config::config_path(&home).exists());
    }
}
