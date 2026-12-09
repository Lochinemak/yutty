//! Dialing the first hop: directly, or through an HTTP CONNECT or SOCKS5
//! proxy (docs/protocol/forwarding.md §2).

use std::net::IpAddr;

use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::TcpStream;
use zeroize::Zeroizing;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProxyKind {
    Http,
    Socks5,
}

#[derive(Clone)]
pub struct ProxySpec {
    pub kind: ProxyKind,
    pub host: String,
    pub port: u16,
    /// Proxy authentication: HTTP Basic, or SOCKS5 username/password.
    pub username: Option<String>,
    pub password: Option<Zeroizing<String>>,
}

#[derive(Debug, thiserror::Error)]
pub enum DialError {
    #[error("{0}")]
    Io(#[from] std::io::Error),
    /// The proxy answered but would not connect us.
    #[error("{0}")]
    Refused(String),
}

/// Opens a TCP stream to `host:port`, through `proxy` when one is given.
pub async fn dial(host: &str, port: u16, proxy: Option<&ProxySpec>) -> Result<TcpStream, DialError> {
    let Some(p) = proxy else {
        let s = TcpStream::connect((host, port)).await?;
        s.set_nodelay(true)?;
        return Ok(s);
    };
    let mut s = TcpStream::connect((p.host.as_str(), p.port)).await?;
    s.set_nodelay(true)?;
    match p.kind {
        ProxyKind::Http => http_connect(&mut s, host, port, p).await?,
        ProxyKind::Socks5 => socks5_connect(&mut s, host, port, p).await?,
    }
    Ok(s)
}

fn authority(host: &str, port: u16) -> String {
    if host.contains(':') && !host.starts_with('[') {
        format!("[{host}]:{port}")
    } else {
        format!("{host}:{port}")
    }
}

/// HTTP/1.1 CONNECT. The response is read byte by byte: the SSH server
/// speaks first, so its banner may follow the headers in the same packet.
pub async fn http_connect<S: AsyncRead + AsyncWrite + Unpin>(
    s: &mut S,
    host: &str,
    port: u16,
    p: &ProxySpec,
) -> Result<(), DialError> {
    let target = authority(host, port);
    let mut req = Zeroizing::new(format!("CONNECT {target} HTTP/1.1\r\nHost: {target}\r\n"));
    if let Some(user) = &p.username {
        let pw = p.password.as_ref().map(|p| p.as_str()).unwrap_or("");
        let creds = Zeroizing::new(format!("{user}:{pw}"));
        req.push_str("Proxy-Authorization: Basic ");
        req.push_str(&base64(creds.as_bytes()));
        req.push_str("\r\n");
    }
    req.push_str("\r\n");
    s.write_all(req.as_bytes()).await?;
    s.flush().await?;

    let mut head = Vec::new();
    let mut b = [0u8; 1];
    while !head.ends_with(b"\r\n\r\n") {
        if head.len() > 16 * 1024 {
            return Err(DialError::Refused("the proxy's reply is too long".into()));
        }
        if s.read(&mut b).await? == 0 {
            return Err(DialError::Refused("the proxy closed the connection".into()));
        }
        head.push(b[0]);
    }
    let status_line = head.split(|&c| c == b'\n').next().unwrap_or_default();
    let status_line = String::from_utf8_lossy(status_line).trim().to_string();
    let code = status_line.split_whitespace().nth(1).and_then(|c| c.parse::<u16>().ok());
    match code {
        Some(200..=299) => Ok(()),
        Some(407) => Err(DialError::Refused("the proxy rejected its credentials (407)".into())),
        _ => Err(DialError::Refused(format!("the proxy refused: {status_line}"))),
    }
}

/// SOCKS5 (RFC 1928) CONNECT, with username/password auth (RFC 1929)
/// when credentials are set. Names are sent for the proxy to resolve.
pub async fn socks5_connect<S: AsyncRead + AsyncWrite + Unpin>(
    s: &mut S,
    host: &str,
    port: u16,
    p: &ProxySpec,
) -> Result<(), DialError> {
    let refused = |m: &str| DialError::Refused(m.to_string());
    let with_auth = p.username.is_some();
    if with_auth {
        s.write_all(&[5, 2, 0x00, 0x02]).await?;
    } else {
        s.write_all(&[5, 1, 0x00]).await?;
    }
    let mut r = [0u8; 2];
    s.read_exact(&mut r).await?;
    if r[0] != 5 {
        return Err(refused("the proxy does not speak SOCKS5"));
    }
    match r[1] {
        0x00 => {}
        0x02 if with_auth => {
            let user = p.username.as_deref().unwrap_or("").as_bytes();
            let pw = p.password.as_ref().map(|p| p.as_bytes()).unwrap_or(b"");
            if user.len() > 255 || pw.len() > 255 {
                return Err(refused("proxy username or password is too long for SOCKS5"));
            }
            let mut msg = Zeroizing::new(Vec::with_capacity(3 + user.len() + pw.len()));
            msg.push(1);
            msg.push(user.len() as u8);
            msg.extend_from_slice(user);
            msg.push(pw.len() as u8);
            msg.extend_from_slice(pw);
            s.write_all(&msg).await?;
            s.read_exact(&mut r).await?;
            if r[1] != 0 {
                return Err(refused("the proxy rejected its credentials"));
            }
        }
        0x02 => return Err(refused("the proxy needs a username and password")),
        _ => return Err(refused("the proxy accepts none of our authentication methods")),
    }

    let mut req = vec![5, 1, 0];
    match host.trim_matches(|c| c == '[' || c == ']').parse::<IpAddr>() {
        Ok(IpAddr::V4(ip)) => {
            req.push(1);
            req.extend_from_slice(&ip.octets());
        }
        Ok(IpAddr::V6(ip)) => {
            req.push(4);
            req.extend_from_slice(&ip.octets());
        }
        Err(_) => {
            if host.len() > 255 {
                return Err(refused("host name is too long for SOCKS5"));
            }
            req.push(3);
            req.push(host.len() as u8);
            req.extend_from_slice(host.as_bytes());
        }
    }
    req.extend_from_slice(&port.to_be_bytes());
    s.write_all(&req).await?;

    let mut head = [0u8; 4];
    s.read_exact(&mut head).await?;
    if head[1] != 0 {
        return Err(DialError::Refused(format!("the proxy could not connect: {}", socks_reply(head[1]))));
    }
    let addr_len = match head[3] {
        1 => 4,
        4 => 16,
        3 => {
            let mut l = [0u8; 1];
            s.read_exact(&mut l).await?;
            l[0] as usize
        }
        _ => return Err(refused("the proxy sent a malformed reply")),
    };
    let mut rest = vec![0u8; addr_len + 2];
    s.read_exact(&mut rest).await?;
    Ok(())
}

pub(crate) fn socks_reply(code: u8) -> &'static str {
    match code {
        1 => "general failure",
        2 => "not allowed by ruleset",
        3 => "network unreachable",
        4 => "host unreachable",
        5 => "connection refused",
        6 => "TTL expired",
        7 => "command not supported",
        8 => "address type not supported",
        _ => "unknown error",
    }
}

/// Standard base64 with padding, for HTTP Basic credentials.
fn base64(data: &[u8]) -> Zeroizing<String> {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = Zeroizing::new(String::with_capacity(data.len().div_ceil(3) * 4));
    for c in data.chunks(3) {
        let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
        for (i, shift) in [18, 12, 6, 0].into_iter().enumerate() {
            out.push(if i <= c.len() { T[(n >> shift & 63) as usize] as char } else { '=' });
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_matches_rfc4648() {
        for (i, o) in [("", ""), ("f", "Zg=="), ("fo", "Zm8="), ("foo", "Zm9v"), ("foob", "Zm9vYg=="), ("fooba", "Zm9vYmE="), ("foobar", "Zm9vYmFy")] {
            assert_eq!(base64(i.as_bytes()).as_str(), o);
        }
    }

    #[test]
    fn authority_brackets_ipv6() {
        assert_eq!(authority("::1", 22), "[::1]:22");
        assert_eq!(authority("h", 22), "h:22");
    }
}
