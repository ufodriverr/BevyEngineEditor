//! Minimal blocking HTTP/1.1 client: one JSON POST per connection, plain `http://` only.
//! The editor listens on localhost, so this is all we need (no TLS, no proxies).

use std::io::{Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::time::Duration;

#[derive(Clone, Debug)]
pub struct Endpoint {
    pub url: String,
    pub host: String,
    pub port: u16,
    pub path: String,
}

impl Endpoint {
    pub fn parse(url: &str) -> Result<Self, String> {
        let url = url.trim().trim_end_matches('/').to_string();
        let rest = url
            .strip_prefix("http://")
            .ok_or_else(|| format!("unsupported URL '{url}': only http://host:port is supported"))?;
        let (authority, path) = match rest.find('/') {
            Some(i) => (&rest[..i], rest[i..].to_string()),
            None => (rest, "/".to_string()),
        };
        let (host, port) = match authority.rsplit_once(':') {
            Some((h, p)) if !h.ends_with(']') || h.starts_with('[') => {
                (h.to_string(), p.parse::<u16>().map_err(|_| format!("bad port in URL '{url}'"))?)
            }
            _ => (authority.to_string(), 80),
        };
        if host.is_empty() {
            return Err(format!("missing host in URL '{url}'"));
        }
        let host = host.trim_start_matches('[').trim_end_matches(']').to_string();
        Ok(Self { url, host, port, path })
    }
}

#[derive(Debug)]
pub enum HttpError {
    /// Nothing is listening (connection refused / timed out / host not found).
    Connect(String),
    /// Connected, but the exchange failed.
    Io(String),
}

impl std::fmt::Display for HttpError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            HttpError::Connect(e) | HttpError::Io(e) => f.write_str(e),
        }
    }
}

/// POST `body` (JSON) and return `(status, body)`.
pub fn post_json(ep: &Endpoint, body: &[u8], timeout: Duration) -> Result<(u16, Vec<u8>), HttpError> {
    let addrs: Vec<_> = (ep.host.as_str(), ep.port)
        .to_socket_addrs()
        .map_err(|e| HttpError::Connect(format!("cannot resolve {}: {e}", ep.host)))?
        .collect();
    let mut last_err = None;
    let mut stream = None;
    for addr in &addrs {
        match TcpStream::connect_timeout(addr, Duration::from_secs(2)) {
            Ok(s) => {
                stream = Some(s);
                break;
            }
            Err(e) => last_err = Some(e),
        }
    }
    let mut stream = stream.ok_or_else(|| {
        HttpError::Connect(match last_err {
            Some(e) => format!("cannot connect to {}: {e}", ep.url),
            None => format!("cannot connect to {}: no address", ep.url),
        })
    })?;
    let io = |e: std::io::Error| HttpError::Io(format!("HTTP request to {} failed: {e}", ep.url));
    stream.set_read_timeout(Some(timeout)).map_err(io)?;
    stream.set_write_timeout(Some(Duration::from_secs(10))).map_err(io)?;
    let _ = stream.set_nodelay(true);

    let host_header = if ep.host.contains(':') { format!("[{}]:{}", ep.host, ep.port) } else { format!("{}:{}", ep.host, ep.port) };
    let head = format!(
        "POST {} HTTP/1.1\r\nHost: {host_header}\r\nContent-Type: application/json\r\nAccept: application/json\r\n\
         Content-Length: {}\r\nConnection: close\r\n\r\n",
        ep.path,
        body.len()
    );
    stream.write_all(head.as_bytes()).map_err(io)?;
    stream.write_all(body).map_err(io)?;
    stream.flush().map_err(io)?;

    // Read the head.
    let mut buf = Vec::with_capacity(8192);
    let mut chunk = [0u8; 16384];
    let head_end = loop {
        if let Some(i) = find(&buf, b"\r\n\r\n") {
            break i;
        }
        let n = stream.read(&mut chunk).map_err(io)?;
        if n == 0 {
            return Err(HttpError::Io(format!("{} closed the connection without a response", ep.url)));
        }
        buf.extend_from_slice(&chunk[..n]);
    };
    let head = String::from_utf8_lossy(&buf[..head_end]).to_string();
    let mut lines = head.split("\r\n");
    let status_line = lines.next().unwrap_or_default();
    let status: u16 = status_line
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse().ok())
        .ok_or_else(|| HttpError::Io(format!("bad HTTP status line from {}: {status_line:?}", ep.url)))?;
    let mut content_length = None;
    let mut chunked = false;
    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            let (k, v) = (k.trim().to_ascii_lowercase(), v.trim());
            if k == "content-length" {
                content_length = v.parse::<usize>().ok();
            } else if k == "transfer-encoding" && v.to_ascii_lowercase().contains("chunked") {
                chunked = true;
            }
        }
    }
    let mut body_bytes = buf[head_end + 4..].to_vec();

    if let (Some(len), false) = (content_length, chunked) {
        while body_bytes.len() < len {
            let n = stream.read(&mut chunk).map_err(io)?;
            if n == 0 {
                return Err(HttpError::Io(format!("{} closed the connection mid-response", ep.url)));
            }
            body_bytes.extend_from_slice(&chunk[..n]);
        }
        body_bytes.truncate(len);
        return Ok((status, body_bytes));
    }
    if chunked {
        loop {
            if let Some(decoded) = decode_chunked(&body_bytes)? {
                return Ok((status, decoded));
            }
            let n = stream.read(&mut chunk).map_err(io)?;
            if n == 0 {
                return Err(HttpError::Io(format!("{} closed the connection mid-response", ep.url)));
            }
            body_bytes.extend_from_slice(&chunk[..n]);
        }
    }
    // No length: read until the server closes.
    stream.read_to_end(&mut body_bytes).map_err(io)?;
    Ok((status, body_bytes))
}

fn find(hay: &[u8], needle: &[u8]) -> Option<usize> {
    hay.windows(needle.len()).position(|w| w == needle)
}

/// Decode a chunked body; `Ok(None)` if more data is needed.
fn decode_chunked(data: &[u8]) -> Result<Option<Vec<u8>>, HttpError> {
    let mut out = Vec::new();
    let mut pos = 0;
    loop {
        let Some(line_end) = find(&data[pos..], b"\r\n") else { return Ok(None) };
        let size_str = String::from_utf8_lossy(&data[pos..pos + line_end]).to_string();
        let size_str = size_str.split(';').next().unwrap_or("").trim().to_string();
        let size = usize::from_str_radix(&size_str, 16)
            .map_err(|_| HttpError::Io(format!("bad chunk size {size_str:?} in HTTP response")))?;
        pos += line_end + 2;
        if size == 0 {
            return Ok(Some(out));
        }
        if data.len() < pos + size + 2 {
            return Ok(None);
        }
        out.extend_from_slice(&data[pos..pos + size]);
        pos += size + 2;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_urls() {
        let e = Endpoint::parse("http://127.0.0.1:15702").unwrap();
        assert_eq!((e.host.as_str(), e.port, e.path.as_str()), ("127.0.0.1", 15702, "/"));
        let e = Endpoint::parse("http://localhost:8080/rpc/").unwrap();
        assert_eq!((e.host.as_str(), e.port, e.path.as_str()), ("localhost", 8080, "/rpc"));
        let e = Endpoint::parse("http://[::1]:9000").unwrap();
        assert_eq!((e.host.as_str(), e.port), ("::1", 9000));
        assert!(Endpoint::parse("https://x").is_err());
    }

    #[test]
    fn chunked() {
        assert_eq!(decode_chunked(b"5\r\nhello\r\n6\r\n world\r\n0\r\n\r\n").unwrap().unwrap(), b"hello world");
        assert!(decode_chunked(b"5\r\nhel").unwrap().is_none());
    }
}
