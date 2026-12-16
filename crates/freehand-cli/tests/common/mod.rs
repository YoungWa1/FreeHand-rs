//! Helpers shared verbatim by more than one of `freehand-cli`'s integration tests.
//!
//! Only items whose bodies were byte-identical in every file that had them live here. A helper that looks the same
//! but differs — a different temporary-directory tag, a different set of removed variables, a different message —
//! stays in the file that needs that difference, because folding it in here would change what that file asserts.
//!
//! Every test target compiles this module on its own, so a target that needs only one helper leaves the rest unused;
//! `allow(dead_code)` is for that, not for anything the product does.

#![allow(dead_code)]

use std::collections::BTreeSet;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::process::Output;
use std::thread;

use serde_json::{json, Value};

pub fn stdout(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).replace("\r\n", "\n")
}

pub fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).replace("\r\n", "\n")
}

// ----------------------------------------------------------------------------------------------------------------------
// The loopback model: a body and a status, no real API

pub struct Mock {
    pub url: String,
}

pub fn mock(status: &'static str, content_type: &'static str, body: String) -> Mock {
    let listener = TcpListener::bind("127.0.0.1:0").expect("a loopback port");
    let port = listener.local_addr().unwrap().port();
    thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { break };
            let _ = answer(&mut stream, status, content_type, &body);
        }
    });
    Mock {
        url: format!("http://127.0.0.1:{port}/v1"),
    }
}

pub fn answer(stream: &mut TcpStream, status: &str, content_type: &str, body: &str) -> std::io::Result<()> {
    let mut buffer = Vec::new();
    let mut chunk = [0u8; 4096];
    loop {
        let read = stream.read(&mut chunk)?;
        if read == 0 {
            break;
        }
        buffer.extend_from_slice(&chunk[..read]);
        if let Some(head_end) = buffer.windows(4).position(|window| window == b"\r\n\r\n") {
            let head = String::from_utf8_lossy(&buffer[..head_end]).to_string();
            let length = head
                .lines()
                .find_map(|line| {
                    let (key, value) = line.split_once(':')?;
                    key.eq_ignore_ascii_case("content-length")
                        .then(|| value.trim().parse::<usize>().ok())
                        .flatten()
                })
                .unwrap_or(0);
            let start = head_end + 4;
            while buffer.len() < start + length {
                let read = stream.read(&mut chunk)?;
                if read == 0 {
                    break;
                }
                buffer.extend_from_slice(&chunk[..read]);
            }
            break;
        }
    }
    let payload = body.as_bytes();
    let head = format!(
        "HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        payload.len()
    );
    stream.write_all(head.as_bytes())?;
    stream.write_all(payload)?;
    stream.flush()
}

/// A complete Responses object, enough for `send::check_json_reply` and the turn loop.
pub fn completed_reply(text: &str) -> String {
    json!({
        "id": "resp_1",
        "object": "response",
        "status": "completed",
        "model": "gpt-test",
        "output": [{"type": "message", "role": "assistant",
                    "content": [{"type": "output_text", "text": text}]}],
        "usage": {"input_tokens": 10, "cached_tokens": 0, "output_tokens": 4, "total_tokens": 14},
    })
    .to_string()
}

pub fn key_set(value: &Value) -> BTreeSet<String> {
    value
        .as_object()
        .map(|map| map.keys().cloned().collect())
        .unwrap_or_default()
}

pub fn set(names: &[&str]) -> BTreeSet<String> {
    names.iter().map(|name| name.to_string()).collect()
}
