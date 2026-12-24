//! 按配置复用的 blocking HTTP client（IT-11，2026-12-24）：避免每次模型发现、MCP 与目录请求都重建连接池与 TLS 会话。
//!
//! 只缓存不可变配置（超时毫秒 + 是否带目录 User-Agent）；`redirect` 固定为不跟随，调用方设置的请求头/凭据仍在每次请求上传。

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use reqwest::blocking::Client;

fn cache() -> &'static Mutex<HashMap<(u64, bool), Client>> {
    static CACHE: OnceLock<Mutex<HashMap<(u64, bool), Client>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

/// 返回复用的 blocking Client（不跟随重定向；`with_user_agent` 为真时带 `freehand-rs` 目录 UA）。
pub fn client(timeout: Duration, with_user_agent: bool) -> Result<Client, reqwest::Error> {
    let key = (timeout.as_millis().min(u128::from(u64::MAX)) as u64, with_user_agent);
    if let Ok(map) = cache().lock() {
        if let Some(client) = map.get(&key) {
            return Ok(client.clone());
        }
    }
    let mut builder = Client::builder()
        .timeout(timeout)
        .redirect(reqwest::redirect::Policy::none());
    if with_user_agent {
        builder = builder.user_agent(crate::catalog::USER_AGENT);
    }
    let client = builder.build()?;
    if let Ok(mut map) = cache().lock() {
        map.insert(key, client.clone());
    }
    Ok(client)
}
