//! 结束一次 OAuth loopback 回调连接。
//!
//! 写完 HTTP 响应后仅 `drop` socket 在 Windows 上可能发出 RST，把对端（浏览器或 `oauth_login` 测试的
//! 回环客户端）还没读完的响应丢掉——高负载下表现为偶发的空响应。这里先半关闭写端（FIN），再短暂读取
//! 对端剩余数据直到其关闭或超时，避免带着未读数据关闭触发 RST。

use std::io::{Read, Write};
use std::net::{Shutdown, TcpStream};
use std::time::Duration;

/// 写出响应并半关闭写端，短暂排空对端剩余数据（超时 100 ms）。
pub(crate) fn reply(mut stream: TcpStream, response: Vec<u8>) {
    let _ = stream.write_all(&response);
    let _ = stream.flush();
    let _ = stream.shutdown(Shutdown::Write);
    let _ = stream.set_read_timeout(Some(Duration::from_millis(100)));
    let mut sink = [0u8; 256];
    while let Ok(count) = stream.read(&mut sink) {
        if count == 0 {
            break;
        }
    }
}
