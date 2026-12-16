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
    },
    Preset {
        key: "anthropic",
        label: "Anthropic（Claude API）",
        provider: "anthropic",
        api_base: "",
        api_key_env: "ANTHROPIC_API_KEY",
        model: "",
        login_service: "anthropic",
    },
    Preset {
        key: "openrouter",
        label: "OpenRouter（OpenAI 兼容）",
        provider: "openai-chat",
        api_base: "https://openrouter.ai/api/v1",
        api_key_env: "OPENROUTER_API_KEY",
        model: "",
        login_service: "openai",
    },
    Preset {
        key: "custom",
        label: "自定义 OpenAI 兼容网关（本地/自建/其他云）",
        provider: "openai-chat",
        api_base: "http://127.0.0.1:8000/v1",
        api_key_env: "GATEWAY_API_KEY",
        model: "",
        login_service: "openai",
    },
];

fn ask(input: &mut dyn BufRead, out: &mut dyn Write, prompt: &str, default: &str) -> String {
    if default.is_empty() {
        let _ = write!(out, "{prompt}: ");
    } else {
        let _ = write!(out, "{prompt} [{default}]: ");
    }
    let _ = out.flush();
    let mut line = String::new();
    if input.read_line(&mut line).is_err() {
        return default.to_string();
    }
    let answer = line.trim();
    if answer.is_empty() {
        default.to_string()
    } else {
        answer.to_string()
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
    let choice = ask(input, out, "选择提供商", "1");
    let index = choice
        .parse::<usize>()
        .ok()
        .filter(|n| (1..=PRESETS.len()).contains(n))
        .unwrap_or(1)
        - 1;
    let preset = &PRESETS[index];

    let api_base = ask(input, out, "API base（留空用默认）", preset.api_base);
    let model = ask(input, out, "模型（留空用默认）", preset.model);
    let api_key_env = ask(input, out, "密钥环境变量名", preset.api_key_env);
    let key = ask(input, out, "API key（留空则跳过保存；已存在环境变量也可留空）", "");

    let mut saved_key = false;
    if !key.is_empty() {
        save_key(preset.login_service, &api_key_env, &key)?;
        saved_key = true;
    }

    let gate_answer = ask(
        input,
        out,
        "启用危险命令审批门？（拒绝 rm -rf / 强推等；--yolo 可临时放行）[Y/n]",
        "y",
    );
    let gate_enabled = !matches!(gate_answer.to_ascii_lowercase().as_str(), "n" | "no");

    let mut extras = config::load(home).unwrap_or_default();
    let route = Route {
        name: preset.key.to_string(),
        provider: preset.provider.to_string(),
        api_base,
        api_key_env: api_key_env.clone(),
        model,
        priority: 1,
        daily_budget: None,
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
    config::save(home, &extras)?;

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
        let mut input = Cursor::new(b"4\nhttp://127.0.0.1:9000/v1\nmy-model\nMY_GW_KEY\nsecret-key\nn\n".to_vec());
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
        let mut input = Cursor::new(b"\n\n\n\n\n\n".to_vec());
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
        let mut input = Cursor::new(b"1\n\n\n\nsecret\ny\n".to_vec());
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
}
