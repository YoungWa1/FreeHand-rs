//! 集成终端宿主挂点：`Hub`（本 crate）通过它询问/关闭 `freehand-server::pty` 的终端，而两个 crate 不互相依赖。
//!
//! `freehand-server::pty` 在首个终端启动时安装 [`TerminalHost`] 实现；未安装（没有终端、或只使用控制层的构建）
//! 时视为没有终端：`running()` 为 false，关闭操作为空操作。

use std::sync::OnceLock;

/// pty 层向 Hub 提供的四个操作（`running` / `running_owned` / `close_owned` / `close_all`）。
pub trait TerminalHost: Send + Sync {
    fn running(&self) -> bool;
    fn running_owned(&self, owner: &str) -> bool;
    fn close_owned(&self, owner: &str);
    fn close_all(&self);
}

static HOST: OnceLock<Box<dyn TerminalHost>> = OnceLock::new();

/// 由 `freehand-server::pty` 安装（幂等，第一次为准）。
pub fn install(host: impl TerminalHost + 'static) {
    let _ = HOST.set(Box::new(host));
}

/// `workbench.terminals_running()`：还有活着的集成终端。
pub fn running() -> bool {
    HOST.get().is_some_and(|host| host.running())
}

/// `any(t.owner == sid and t.process.poll() is None ...)`（`server.Hub.remove`）：该会话还有活着的终端。
pub fn running_owned(owner: &str) -> bool {
    HOST.get().is_some_and(|host| host.running_owned(owner))
}

/// `server.Hub.remove`：关闭该会话拥有的终端。
pub fn close_owned(owner: &str) {
    if let Some(host) = HOST.get() {
        host.close_owned(owner);
    }
}

/// `workbench.close()`（`server.Hub` 的关闭钩子）：关闭全部终端。
pub fn close_all() {
    if let Some(host) = HOST.get() {
        host.close_all();
    }
}
