//! 进程级共享的 Tokio runtime（IT-11，2026-12-24）：替代每个请求/建议/turn 现场新建 current_thread runtime。
//!
//! `block_on` 在调用线程上驱动 future，因此调用方仍须位于阻塞线程（`spawn_blocking`/普通线程），
//! 不能在 Tokio 上下文内调用（与旧代码的约束相同）。

use std::future::Future;
use std::sync::OnceLock;

/// 共享的 multi-thread runtime（2 个 worker 线程，只负责 IO/timer 驱动）。
fn shared() -> Result<&'static tokio::runtime::Runtime, String> {
    static RUNTIME: OnceLock<Result<tokio::runtime::Runtime, String>> = OnceLock::new();
    let result = RUNTIME.get_or_init(|| {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .thread_name("freehand-shared-runtime")
            .build()
            .map_err(|error| error.to_string())
    });
    match result {
        Ok(runtime) => Ok(runtime),
        Err(error) => Err(error.clone()),
    }
}

/// 在共享 runtime 上阻塞运行 future；runtime 构建失败时返回错误信息。
pub fn block_on<F: Future>(future: F) -> Result<F::Output, String> {
    shared().map(|runtime| runtime.block_on(future))
}
