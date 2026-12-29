//! 把 `pty` 的终端操作挂到 `freehand_control::terminals` 上（`Hub` 通过它询问/关闭终端）。
//!
//! 单独放一个文件：`pty.rs` 已在文件长度基线（1168 行）上，挂接代码不增加它的行数。

use crate::pty::{close_all, close_owned, running, running_owned};
use freehand_control::terminals::{install, TerminalHost};

struct PtyTerminalHost;

impl TerminalHost for PtyTerminalHost {
    fn running(&self) -> bool {
        running()
    }

    fn running_owned(&self, owner: &str) -> bool {
        running_owned(owner)
    }

    fn close_owned(&self, owner: &str) {
        close_owned(owner);
    }

    fn close_all(&self) {
        close_all();
    }
}

/// 安装宿主（幂等）。
pub(crate) fn install_host() {
    install(PtyTerminalHost);
}
