//! Logic that handles untrusted input, kept free of GTK so it can be unit-tested on its own:
//!
//! - a tiny HTTP/1.1 client for the local PhoneBox agent on `127.0.0.1:8765`,
//! - the URI check that keeps the embedded WebView on the agent's own pages,
//! - validation of the log path reported by the agent,
//! - parsing and sanity checks for output pulled from the phone over `adb`.
//!
//! Threat model: while the agent is not running, *any* local process (even one owned by
//! another user) can bind `127.0.0.1:8765`. Every response from the "agent" is therefore
//! treated as untrusted input: sizes and timeouts are capped, parsing never panics, and
//! nothing the agent returns is opened or executed without validation.

use std::io::{Read, Write};
use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4, TcpStream};
use std::path::{Component, Path, PathBuf};
use std::time::{Duration, Instant};

/// Address of the PhoneBox agent's local settings server. The agent binds it to loopback only.
pub const AGENT_IP: Ipv4Addr = Ipv4Addr::LOCALHOST;
pub const AGENT_PORT: u16 = 8765;
/// The agent's browser-based settings UI, shown inside the app's WebView.
pub const SETTINGS_URL: &str = "http://127.0.0.1:8765/";

/// Upper bound on a whole response (headers + body).
const MAX_RESPONSE: usize = 256 * 1024;
/// Wall-clock limit for reading a response (not just for a single `read` call).
const READ_DEADLINE: Duration = Duration::from_secs(3);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(2);
const WRITE_TIMEOUT: Duration = Duration::from_secs(2);

// ------------------------------------------------------------------ HTTP client

/// `GET path` on the local agent. Returns the body on `200 OK`, otherwise `None`.
pub fn http_get_local(path: &str) -> Option<String> {
    http_request_local("GET", path)
}

/// `POST path` with an empty body on the local agent. Same limits as [`http_get_local`].
pub fn http_post_local(path: &str) -> Option<String> {
    http_request_local("POST", path)
}

/// Minimal HTTP/1.1 request to the agent, built on `std` only (an HTTP crate isn't worth
/// it for a handful of loopback calls). Both the response size and the total read time
/// are bounded, so a slow or endless server can neither block a worker thread forever
/// nor exhaust memory.
fn http_request_local(method: &str, path: &str) -> Option<String> {
    // Reject anything that could break the request line (CRLF / header injection).
    if !path.starts_with('/') || path.bytes().any(|b| b.is_ascii_control() || b == b' ') {
        return None;
    }
    let addr = SocketAddr::V4(SocketAddrV4::new(AGENT_IP, AGENT_PORT));
    let mut s = TcpStream::connect_timeout(&addr, CONNECT_TIMEOUT).ok()?;
    s.set_write_timeout(Some(WRITE_TIMEOUT)).ok()?;
    let body_header = if method == "POST" { "Content-Length: 0\r\n" } else { "" };
    write!(
        s,
        "{method} {path} HTTP/1.1\r\nHost: {AGENT_IP}:{AGENT_PORT}\r\nUser-Agent: phonebox-desk\r\n{body_header}Connection: close\r\n\r\n"
    )
    .ok()?;

    let deadline = Instant::now() + READ_DEADLINE;
    let mut buf = Vec::new();
    let mut chunk = [0u8; 8192];
    loop {
        let left = deadline
            .checked_duration_since(Instant::now())
            .filter(|d| !d.is_zero())?;
        s.set_read_timeout(Some(left)).ok()?;
        match s.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => {
                if buf.len() + n > MAX_RESPONSE {
                    return None;
                }
                buf.extend_from_slice(&chunk[..n]);
            }
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => return None,
        }
    }
    parse_response(&buf)
}

/// Parses a raw HTTP response and returns the (de-chunked, UTF-8) body, only for status 200.
pub fn parse_response(raw: &[u8]) -> Option<String> {
    let sep = raw.windows(4).position(|w| w == b"\r\n\r\n")?;
    let head = std::str::from_utf8(&raw[..sep]).ok()?;
    let body = &raw[sep + 4..];
    let status_line = head.lines().next()?;
    let mut parts = status_line.split_whitespace();
    let (proto, code) = (parts.next()?, parts.next()?);
    if !matches!(proto, "HTTP/1.1" | "HTTP/1.0") || code != "200" {
        return None;
    }
    let chunked = head.lines().skip(1).any(|l| {
        l.split_once(':').is_some_and(|(k, v)| {
            k.trim().eq_ignore_ascii_case("transfer-encoding") && v.to_ascii_lowercase().contains("chunked")
        })
    });
    let body = if chunked { dechunk(body)? } else { body.to_vec() };
    String::from_utf8(body).ok()
}

/// Decodes `Transfer-Encoding: chunked` on raw bytes. Chunk sizes count bytes, so slicing
/// a `&str` here could cut a multi-byte character in half and panic. Working on `&[u8]`
/// and converting once at the end avoids that. Truncated or malformed input yields `None`.
pub fn dechunk(mut rest: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    loop {
        let eol = rest.windows(2).position(|w| w == b"\r\n")?;
        let line = std::str::from_utf8(&rest[..eol]).ok()?;
        let size_str = line.split(';').next()?.trim(); // ignore chunk extensions
        let size = usize::from_str_radix(size_str, 16).ok()?;
        rest = &rest[eol + 2..];
        if size == 0 {
            return Some(out);
        }
        if rest.len() < size || out.len() + size > MAX_RESPONSE {
            return None;
        }
        out.extend_from_slice(&rest[..size]);
        rest = rest[size..].strip_prefix(b"\r\n")?;
    }
}

// ------------------------------------------------------------------ validation

/// Is `uri` a page of the local agent? Compares the *parsed* scheme, host and port (not a
/// string prefix) and rejects user-info, so `http://127.0.0.1:8765@evil.com/` and
/// `http://127.0.0.1:8765.evil.com/` never pass.
pub fn is_agent_uri(uri: &str) -> bool {
    let Ok(u) = glib::Uri::parse(uri, glib::UriFlags::NONE) else {
        return false;
    };
    u.scheme().eq_ignore_ascii_case("http")
        && u.userinfo().is_none()
        && u.host().is_some_and(|h| h == AGENT_IP.to_string())
        && u.port() == i32::from(AGENT_PORT)
}

/// Validates the log path reported by the agent (`logPath` in `/api/info`) before it is
/// handed to the desktop's "open with default app". It must be absolute, contain no `..`,
/// live under the user's home directory, end in `.log` and be a regular file (not a
/// symlink). Anything else returns `None`, and the caller falls back to a fixed path.
pub fn safe_log_path(candidate: &str, home: &Path) -> Option<PathBuf> {
    let p = Path::new(candidate);
    if !p.is_absolute() || p.components().any(|c| matches!(c, Component::ParentDir)) {
        return None;
    }
    if !p.starts_with(home) || p.extension().and_then(|e| e.to_str()) != Some("log") {
        return None;
    }
    let meta = std::fs::symlink_metadata(p).ok()?;
    meta.file_type().is_file().then(|| p.to_path_buf())
}

// ------------------------------------------------------------------ phone (adb) output

/// Does the output of `adb exec-out screencap -p` look like a PNG? adb can print errors to
/// stdout, and those must not end up saved as a `.png`.
pub fn looks_like_png(data: &[u8]) -> bool {
    data.len() > 64 && data.starts_with(b"\x89PNG\r\n\x1a\n")
}

/// Phone battery state, from the agent's `/api/charge` or from `adb shell dumpsys battery`.
#[derive(Debug, Clone, PartialEq)]
pub struct PhoneBattery {
    /// Charge level in percent, clamped to 0–100.
    pub level: u8,
    /// Battery temperature in °C (0.0 if unknown).
    pub temp_c: f32,
    /// True while USB or AC power is connected.
    pub plugged: bool,
}

/// Parses the output of `dumpsys battery`. Android reports `temperature` in tenths of a
/// degree Celsius. Returns `None` if there is no usable `level:` line.
pub fn parse_dumpsys_battery(text: &str) -> Option<PhoneBattery> {
    let mut level: Option<u8> = None;
    let mut temp_raw = None;
    let mut plugged = false;
    for line in text.lines() {
        let line = line.trim();
        if let Some(v) = line.strip_prefix("level:") {
            level = v.trim().parse::<u32>().ok().map(|n| n.min(100) as u8);
        } else if let Some(v) = line.strip_prefix("temperature:") {
            temp_raw = v.trim().parse::<i32>().ok();
        } else if line == "USB powered: true" || line == "AC powered: true" {
            plugged = true;
        }
    }
    Some(PhoneBattery {
        level: level?,
        temp_c: temp_raw.map(|t| t as f32 / 10.0).unwrap_or(0.0),
        plugged,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dechunk_splits_multibyte_char_across_chunks() {
        // "ž" = C5 BE, split across two chunks
        let raw = b"2\r\na\xC5\r\n2\r\n\xBEb\r\n0\r\n\r\n";
        assert_eq!(dechunk(raw).unwrap(), "ažb".as_bytes());
    }

    #[test]
    fn dechunk_rejects_truncated_and_garbage() {
        assert!(dechunk(b"10\r\nshort\r\n").is_none());
        assert!(dechunk(b"zz\r\nabc\r\n0\r\n\r\n").is_none());
        assert!(dechunk(b"3\r\nabcX0\r\n\r\n").is_none());
        assert!(dechunk(b"ffffffffffffffffffff\r\n").is_none());
    }

    #[test]
    fn parse_response_works() {
        let r = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n4;x=y\r\n{\"a\"\r\n3\r\n:1}\r\n0\r\n\r\n";
        assert_eq!(parse_response(r).unwrap(), "{\"a\":1}");
        assert_eq!(parse_response(b"HTTP/1.0 200 OK\r\n\r\nok").unwrap(), "ok");
        assert!(parse_response(b"HTTP/1.1 2000 OK\r\n\r\nx").is_none());
        assert!(parse_response(b"HTTP/1.1 404 Not Found\r\n\r\nx").is_none());
        assert!(parse_response(b"HTTP/1.1 200 OK\r\n\r\n\xFF").is_none());
    }

    #[test]
    fn agent_uri_check() {
        assert!(is_agent_uri("http://127.0.0.1:8765/"));
        assert!(is_agent_uri("http://127.0.0.1:8765"));
        assert!(is_agent_uri("http://127.0.0.1:8765/x?y=1#z"));
        assert!(!is_agent_uri("http://127.0.0.1:8765@evil.com/"));
        assert!(!is_agent_uri("http://user@127.0.0.1:8765/"));
        assert!(!is_agent_uri("http://127.0.0.1:87650/"));
        assert!(!is_agent_uri("http://127.0.0.1:8765.evil.com/"));
        assert!(!is_agent_uri("http://localhost:8765/"));
        assert!(!is_agent_uri("http://127.0.0.1/"));
        assert!(!is_agent_uri("https://127.0.0.1:8765/"));
        assert!(!is_agent_uri("file:///etc/passwd"));
        assert!(!is_agent_uri("javascript:alert(1)"));
        assert!(!is_agent_uri(""));
    }

    #[test]
    fn log_path_check() {
        let dir = std::env::temp_dir().join(format!("pbd-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let log = dir.join("agent.log");
        std::fs::write(&log, "x").unwrap();
        let other = dir.join("evil.desktop");
        std::fs::write(&other, "x").unwrap();
        let link = dir.join("link.log");
        let _ = std::os::unix::fs::symlink(&other, &link);

        assert_eq!(safe_log_path(log.to_str().unwrap(), &dir), Some(log.clone()));
        assert!(safe_log_path(other.to_str().unwrap(), &dir).is_none());
        assert!(safe_log_path(link.to_str().unwrap(), &dir).is_none());
        assert!(safe_log_path("agent.log", &dir).is_none());
        assert!(safe_log_path(&format!("{}/../x.log", dir.display()), &dir).is_none());
        assert!(safe_log_path(log.to_str().unwrap(), Path::new("/nonexistent-home")).is_none());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn png_check() {
        let mut png = b"\x89PNG\r\n\x1a\n".to_vec();
        png.resize(100, 0);
        assert!(looks_like_png(&png));
        assert!(!looks_like_png(b"error: no devices/emulators found"));
    }

    #[test]
    fn dumpsys_battery_parsing() {
        let out = "Current Battery Service state:\n  AC powered: false\n  USB powered: true\n  \
                   status: 2\n  level: 87\n  scale: 100\n  temperature: 312\n";
        assert_eq!(
            parse_dumpsys_battery(out),
            Some(PhoneBattery {
                level: 87,
                temp_c: 31.2,
                plugged: true
            })
        );
        let unplugged = "  AC powered: false\n  USB powered: false\n  level: 250\n";
        assert_eq!(
            parse_dumpsys_battery(unplugged),
            Some(PhoneBattery {
                level: 100,
                temp_c: 0.0,
                plugged: false
            })
        );
        assert!(parse_dumpsys_battery("error: no devices/emulators found").is_none());
        assert!(parse_dumpsys_battery("  level: -5\n").is_none());
    }

    #[test]
    fn http_rejects_bad_paths() {
        assert!(http_post_local("api/goto/next").is_none());
        assert!(http_post_local("/api/goto/next\r\n").is_none());
        assert!(http_post_local("/api/goto next").is_none());
        assert!(http_get_local("/api/info\r\nX: y").is_none());
    }
}
