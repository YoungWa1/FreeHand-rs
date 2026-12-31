//! Proxy tunnelling and the replaying stream wrapper used by the WebSocket client.

use std::pin::Pin;
use std::task::{Context, Poll};

use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, ReadBuf};
use tokio::net::TcpStream;
use url::Url;

use crate::ws_tls::tls_config;

use super::WsError;

/// The two bytes HTTP requires between header lines, named so no source escaping can alter them.
const CRLF: &str = "\r\n";

/// `"(host, port)"` with IPv6 literals bracketed (`wsclient._connect`).
pub fn connect_authority(host: &str, port: u16) -> String {
    if host.contains(':') {
        format!("[{host}]:{port}")
    } else {
        format!("{host}:{port}")
    }
}

fn proxy_bypassed(host: &str) -> bool {
    if host.is_empty() || matches!(host, "127.0.0.1" | "localhost" | "::1") {
        return true;
    }
    let no_proxy = std::env::var("NO_PROXY")
        .or_else(|_| std::env::var("no_proxy"))
        .unwrap_or_default();
    no_proxy
        .split(',')
        .map(str::trim)
        .filter(|item| !item.is_empty())
        .any(|item| {
            item == "*"
                || item.eq_ignore_ascii_case(host)
                || (item.starts_with('.') && host.to_ascii_lowercase().ends_with(&item.to_ascii_lowercase()))
        })
}

/// `_proxy_for` (`wsclient._proxy_for`): an HTTP proxy for this host/scheme, unless loopback or `NO_PROXY`.
pub fn proxy_for(scheme: &str, host: &str) -> Option<Url> {
    if proxy_bypassed(host) {
        return None;
    }
    let secure = matches!(scheme, "wss" | "https");
    let names: &[&str] = if secure {
        &[
            "HTTPS_PROXY",
            "https_proxy",
            "ALL_PROXY",
            "all_proxy",
            "HTTP_PROXY",
            "http_proxy",
        ]
    } else {
        &["HTTP_PROXY", "http_proxy", "ALL_PROXY", "all_proxy"]
    };
    for name in names {
        let Ok(value) = std::env::var(name) else { continue };
        let Ok(url) = Url::parse(&value) else { continue };
        if matches!(url.scheme(), "http" | "https") {
            return Some(url);
        }
    }
    None
}

/// A stream that replays some bytes before the bytes the peer actually sends.
///
/// The CONNECT reply and the tunnel payload arrive in one TCP segment often enough that a block read of the reply
/// head has to be able to hand the bytes past `\r\n\r\n` back: they are the first bytes of the TLS handshake (or, for
/// `ws://`, of the first WebSocket frame), so swallowing them would break the tunnel. The prefix is empty on the direct
/// path, which keeps one [`Socket`] type for both branches.
pub struct Prefixed<S> {
    prefix: Vec<u8>,
    consumed: usize,
    inner: S,
}

impl<S> Prefixed<S> {
    pub(super) fn new(prefix: Vec<u8>, inner: S) -> Self {
        Self {
            prefix,
            consumed: 0,
            inner,
        }
    }
}

impl<S: AsyncRead + Unpin> AsyncRead for Prefixed<S> {
    fn poll_read(self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &mut ReadBuf<'_>) -> Poll<std::io::Result<()>> {
        let this = self.get_mut();
        if this.consumed < this.prefix.len() {
            let take = (this.prefix.len() - this.consumed).min(buf.remaining());
            buf.put_slice(&this.prefix[this.consumed..this.consumed + take]);
            this.consumed += take;
            return Poll::Ready(Ok(()));
        }
        Pin::new(&mut this.inner).poll_read(cx, buf)
    }
}

impl<S: AsyncWrite + Unpin> AsyncWrite for Prefixed<S> {
    fn poll_write(self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &[u8]) -> Poll<std::io::Result<usize>> {
        Pin::new(&mut self.get_mut().inner).poll_write(cx, buf)
    }

    fn poll_write_vectored(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        bufs: &[std::io::IoSlice<'_>],
    ) -> Poll<std::io::Result<usize>> {
        Pin::new(&mut self.get_mut().inner).poll_write_vectored(cx, bufs)
    }

    fn is_write_vectored(&self) -> bool {
        self.inner.is_write_vectored()
    }

    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.get_mut().inner).poll_flush(cx)
    }

    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.get_mut().inner).poll_shutdown(cx)
    }
}

/// The offset just past the `\r\n\r\n` that ends an HTTP reply head, if it is in `head`.
fn head_end(head: &[u8]) -> Option<usize> {
    head.windows(4)
        .position(|window| window == b"\r\n\r\n")
        .map(|start| start + 4)
}

/// `urllib.parse.unquote` for proxy credentials (F13): `%XX` escapes are decoded as UTF-8, `+` stays literal.
pub fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let hex = |byte: u8| match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    };
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let (Some(high), Some(low)) = (hex(bytes[i + 1]), hex(bytes[i + 2])) {
                out.push(high * 16 + low);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// The stream a CONNECT tunnel runs over: plain TCP for an `http://` proxy, TLS for an `https://` proxy (F13).
pub enum ProxyTunnel {
    Plain(Prefixed<TcpStream>),
    Tls(Box<Prefixed<tokio_rustls::client::TlsStream<TcpStream>>>),
}

impl AsyncRead for ProxyTunnel {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        match self.get_mut() {
            ProxyTunnel::Plain(stream) => Pin::new(stream).poll_read(cx, buf),
            ProxyTunnel::Tls(stream) => Pin::new(stream.as_mut()).poll_read(cx, buf),
        }
    }
}

impl AsyncWrite for ProxyTunnel {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        buf: &[u8],
    ) -> std::task::Poll<std::io::Result<usize>> {
        match self.get_mut() {
            ProxyTunnel::Plain(stream) => Pin::new(stream).poll_write(cx, buf),
            ProxyTunnel::Tls(stream) => Pin::new(stream.as_mut()).poll_write(cx, buf),
        }
    }

    fn poll_flush(self: Pin<&mut Self>, cx: &mut std::task::Context<'_>) -> std::task::Poll<std::io::Result<()>> {
        match self.get_mut() {
            ProxyTunnel::Plain(stream) => Pin::new(stream).poll_flush(cx),
            ProxyTunnel::Tls(stream) => Pin::new(stream.as_mut()).poll_flush(cx),
        }
    }

    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut std::task::Context<'_>) -> std::task::Poll<std::io::Result<()>> {
        match self.get_mut() {
            ProxyTunnel::Plain(stream) => Pin::new(stream).poll_shutdown(cx),
            ProxyTunnel::Tls(stream) => Pin::new(stream.as_mut()).poll_shutdown(cx),
        }
    }
}

/// Send the CONNECT request on an established (plain or TLS) proxy connection and read its reply head.
async fn proxy_connect_handshake<S: AsyncRead + AsyncWrite + Unpin>(
    mut stream: S,
    proxy: &Url,
    host: &str,
    port: u16,
) -> Result<(S, Vec<u8>), WsError> {
    let authority = connect_authority(host, port);
    let mut request = format!("CONNECT {authority} HTTP/1.1{CRLF}Host: {authority}{CRLF}");
    if !proxy.username().is_empty() {
        use base64::Engine as _;
        let password = proxy.password().unwrap_or("");
        // `urllib.parse.unquote(p.username)` / `unquote(p.password or "")` (F13).
        let credentials = format!("{}:{}", percent_decode(proxy.username()), percent_decode(password));
        let encoded = base64::engine::general_purpose::STANDARD.encode(credentials.as_bytes());
        request.push_str(&format!("Proxy-Authorization: Basic {encoded}{CRLF}"));
    }
    request.push_str(CRLF);
    request.push_str(CRLF);
    stream
        .write_all(request.as_bytes())
        .await
        .map_err(|error| WsError::Io(error.to_string()))?;
    stream.flush().await.map_err(|error| WsError::Io(error.to_string()))?;
    let mut head = Vec::new();
    let mut chunk = [0u8; 4096];
    // Whatever one block read took past the head is the tunnel's first payload — the TLS handshake or the first frame.
    let rest = loop {
        let read = stream
            .read(&mut chunk)
            .await
            .map_err(|error| WsError::Io(error.to_string()))?;
        if read == 0 {
            return Err(WsError::Closed("the proxy closed during CONNECT".to_string()));
        }
        let scanned = head.len().saturating_sub(3);
        head.extend_from_slice(&chunk[..read]);
        if let Some(end) = head_end(&head[scanned..]) {
            break head.split_off(scanned + end);
        }
        if head.len() > 65_536 {
            return Err(WsError::Closed("proxy CONNECT response too large".to_string()));
        }
    };
    let first = String::from_utf8_lossy(&head).lines().next().unwrap_or("").to_string();
    let status = first
        .split_whitespace()
        .nth(1)
        .and_then(|code| code.parse::<u16>().ok())
        .unwrap_or(0);
    if status != 200 {
        return Err(WsError::Handshake {
            status: if status == 0 { 502 } else { status },
            body: first,
        });
    }
    Ok((stream, rest))
}

/// `_connect`'s CONNECT branch (`wsclient._connect`): tunnel to the target and leave the stream ready for TLS.
///
/// An `https://` proxy is wrapped in TLS before CONNECT, as upstream `ssl.create_default_context()` does (F13);
/// its default port is 443, an `http://` proxy defaults to 8080. The reply head is read in blocks and whatever a
/// block read took past the head is replayed by [`Prefixed`] to the handshake instead of being dropped.
pub async fn connect_through_proxy(proxy: &Url, host: &str, port: u16) -> Result<ProxyTunnel, WsError> {
    let proxy_host = proxy
        .host_str()
        .ok_or_else(|| WsError::Protocol("the proxy URL names no host".to_string()))?;
    let proxy_port = match proxy.scheme() {
        "https" => proxy.port().unwrap_or(443),
        _ => proxy.port().unwrap_or(8080),
    };
    let tcp = TcpStream::connect((proxy_host, proxy_port))
        .await
        .map_err(|error| WsError::Io(error.to_string()))?;
    if proxy.scheme() == "https" {
        let server_name = rustls::pki_types::ServerName::try_from(proxy_host.to_string())
            .map_err(|_| WsError::Protocol("the proxy host is not a valid TLS server name".to_string()))?;
        let config = tls_config().map_err(tls_config_error)?;
        let tls = tokio_rustls::TlsConnector::from(config)
            .connect(server_name, tcp)
            .await
            .map_err(|error| WsError::Io(error.to_string()))?;
        let (tls, rest) = proxy_connect_handshake(tls, proxy, host, port).await?;
        Ok(ProxyTunnel::Tls(Box::new(Prefixed::new(rest, tls))))
    } else {
        let (tcp, rest) = proxy_connect_handshake(tcp, proxy, host, port).await?;
        Ok(ProxyTunnel::Plain(Prefixed::new(rest, tcp)))
    }
}

pub(super) fn tls_config_error(err: crate::ws_tls::TlsError) -> WsError {
    WsError::Io(format!("the TLS root certificates could not be loaded: {err}"))
}
