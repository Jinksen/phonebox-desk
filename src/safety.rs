//! Logic that handles untrusted input, kept free of GTK so it can be unit-tested on its own:
//!
//! - a tiny HTTP/1.1 client for the local PhoneBox agent on `127.0.0.1:8765`,
//! - the URI check that keeps the embedded WebView on the agent's own pages,
//! - validation of the log path reported by the agent,
//! - parsing of the agent's JSON API (`/api/info`, `/api/charge`),
//! - parsing and sanity checks for output pulled from the phone over `adb`
//!   (`dumpsys battery`, `adb devices -l`, screenshots),
//! - a process runner with a timeout and an output cap, for `adb` and `systemctl`.
//!
//! Threat model: while the agent is not running, *any* local process (even one owned by
//! another user) can bind `127.0.0.1:8765`. Every response from the "agent" is therefore
//! treated as untrusted input: sizes and timeouts are capped, parsing never panics, and
//! nothing the agent returns is opened or executed without validation.

use std::io::{Read, Write};
use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4, TcpStream};
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc;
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
/// end in `.log` and be a regular file (not a symlink). The resolved path must stay under
/// the user's home directory, so a symlinked parent cannot point outside it. Anything else
/// returns `None`, and the caller falls back to a fixed path.
pub fn safe_log_path(candidate: &str, home: &Path) -> Option<PathBuf> {
    let p = Path::new(candidate);
    if !p.is_absolute() || p.components().any(|c| matches!(c, Component::ParentDir)) {
        return None;
    }
    if p.extension().and_then(|e| e.to_str()) != Some("log") {
        return None;
    }
    let meta = std::fs::symlink_metadata(p).ok()?;
    if !meta.file_type().is_file() {
        return None;
    }
    // Resolve parents too: `/home/me/link/agent.log` must not open a file outside home.
    let real = std::fs::canonicalize(p).ok()?;
    let home = std::fs::canonicalize(home).ok()?;
    if !real.starts_with(&home) || real.extension().and_then(|e| e.to_str()) != Some("log") {
        return None;
    }
    Some(real)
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
    /// Battery temperature in °C, `None` if unknown.
    pub temp_c: Option<f32>,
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
        temp_c: temp_raw.map(|t| t as f32 / 10.0),
        plugged,
    })
}

/// USB state of the phone as seen by `adb devices -l`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UsbState {
    /// No USB-attached device is listed.
    NoDevice,
    /// The phone is attached but hasn't accepted this computer's RSA key yet.
    Unauthorized,
    /// The phone is attached but adb can't talk to it.
    Offline,
    /// The phone is attached and ready for adb commands.
    Ready,
    /// Any other state adb reports (`recovery`, `sideload`, `bootloader`, ...).
    Other,
}

/// Parses the output of `adb devices -l`. Only USB-attached devices (a `usb:` token) count,
/// so emulators and network (`adb connect`) devices are ignored. With several USB devices,
/// `Ready` wins if any is ready, otherwise the first one's state is returned.
pub fn parse_adb_devices(text: &str) -> UsbState {
    let mut first: Option<UsbState> = None;
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('*') || line.starts_with("List of devices") {
            continue;
        }
        let mut tokens = line.split_whitespace();
        let (Some(_serial), Some(state)) = (tokens.next(), tokens.next()) else {
            continue;
        };
        if !tokens.any(|t| t.starts_with("usb:")) {
            continue;
        }
        let st = match state {
            "device" => UsbState::Ready,
            "unauthorized" => UsbState::Unauthorized,
            "offline" => UsbState::Offline,
            _ => UsbState::Other,
        };
        if st == UsbState::Ready {
            return st;
        }
        first.get_or_insert(st);
    }
    first.unwrap_or(UsbState::NoDevice)
}

// ------------------------------------------------------------------ agent JSON API

/// Agent and phone state, derived from `GET /api/info`.
#[derive(Debug, Clone, PartialEq)]
pub enum Status {
    /// No (valid) answer on 127.0.0.1:8765: the agent isn't running or is unreachable.
    AgentDown,
    Up {
        /// Agent version (`version`).
        version: String,
        /// Whether the phone is connected to the agent (`connected`).
        connected: bool,
        /// How the phone is connected, e.g. "USB" (`via`).
        via: String,
        /// First problem the agent reports (`usbProblem`, `webviewProblem`, `appMissing`).
        problem: Option<String>,
        /// Path of the agent's log file (`logPath`). Untrusted, see `safe_log_path`.
        log_path: Option<String>,
        /// USB state of the phone from `adb devices -l`. Never set by [`parse_info`];
        /// the caller fills it in.
        usb: Option<UsbState>,
    },
}

/// Parses the body of `GET /api/info`. Invalid JSON yields [`Status::AgentDown`].
pub fn parse_info(body: &str) -> Status {
    let Ok(v) = serde_json::from_str::<serde_json::Value>(body) else {
        return Status::AgentDown;
    };
    let s = |k: &str| v.get(k).and_then(|x| x.as_str()).map(str::to_owned);
    let problem = ["usbProblem", "webviewProblem"].iter().find_map(|k| s(k)).or_else(|| {
        v.get("appMissing")
            .and_then(|a| a.as_array())
            .filter(|a| !a.is_empty())
            .map(|_| "The PhoneBox app is missing on the phone".to_owned())
    });
    Status::Up {
        version: s("version").unwrap_or_else(|| "?".into()),
        connected: v.get("connected").and_then(|x| x.as_bool()).unwrap_or(false),
        via: s("via").unwrap_or_default(),
        problem,
        log_path: s("logPath"),
        usb: None,
    }
}

/// Parses the body of `GET /api/charge`. Needs `phone.level`; `phone.temp` and
/// `phone.plugged` are optional.
pub fn parse_charge(body: &str) -> Option<PhoneBattery> {
    let v = serde_json::from_str::<serde_json::Value>(body).ok()?;
    let phone = v.get("phone")?;
    let level = phone.get("level")?.as_u64()?.min(100) as u8;
    let temp_c = phone
        .get("temp")
        .and_then(|x| x.as_f64())
        .map(|t| t as f32)
        .filter(|t| t.is_finite());
    let plugged = phone.get("plugged").and_then(|x| x.as_bool()).unwrap_or(false);
    Some(PhoneBattery { level, temp_c, plugged })
}

// ------------------------------------------------------------------ external processes

/// Cap on captured stderr; anything beyond it is dropped silently.
const MAX_STDERR: usize = 64 * 1024;
/// How often the child is polled for exit.
const POLL_INTERVAL: Duration = Duration::from_millis(25);
/// Extra time to collect the pipe readers after the child exits.
const READER_GRACE: Duration = Duration::from_millis(500);

/// Reads `r` to the end. With `fail_on_overflow`, more than `cap` bytes is an error;
/// otherwise the excess is read and discarded (so the child never blocks on a full pipe).
fn read_capped(mut r: impl Read, cap: usize, fail_on_overflow: bool) -> Result<Vec<u8>, ()> {
    let mut buf = Vec::new();
    let mut chunk = [0u8; 8192];
    loop {
        match r.read(&mut chunk) {
            Ok(0) => return Ok(buf),
            Ok(n) => {
                if buf.len() + n > cap {
                    if fail_on_overflow {
                        return Err(());
                    }
                    let room = cap - buf.len();
                    buf.extend_from_slice(&chunk[..room]);
                } else {
                    buf.extend_from_slice(&chunk[..n]);
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => return Ok(buf),
        }
    }
}

/// Runs `cmd args` with stdin closed, a wall-clock `timeout` and at most `max_stdout`
/// bytes of stdout. Returns stdout on a successful exit. Errors: spawn failure, timeout,
/// oversized output, or a failed exit (then the trimmed stderr, or the exit status if
/// stderr is empty). The child is killed on timeout or oversized output. Pipe readers run
/// on their own threads and are waited for only until the deadline (plus a short grace),
/// so a daemon that inherits the pipes can't hang the caller. Blocking.
pub fn run_bounded(cmd: &str, args: &[&str], timeout: Duration, max_stdout: usize) -> Result<Vec<u8>, String> {
    let start = Instant::now();
    let deadline = start + timeout;
    let mut child = Command::new(cmd)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("{cmd}: {e}"))?;

    let (out_tx, out_rx) = mpsc::channel();
    if let Some(out) = child.stdout.take() {
        std::thread::spawn(move || {
            let _ = out_tx.send(read_capped(out, max_stdout, true));
        });
    }
    let (err_tx, err_rx) = mpsc::channel();
    if let Some(err) = child.stderr.take() {
        std::thread::spawn(move || {
            let _ = err_tx.send(read_capped(err, MAX_STDERR, false));
        });
    }

    let kill = |child: &mut std::process::Child| {
        let _ = child.kill();
        let _ = child.wait();
    };
    let timed_out = || format!("{cmd} timed out after {}s", timeout.as_secs_f64());

    let mut stdout_res: Option<Result<Vec<u8>, ()>> = None;
    let status = loop {
        if stdout_res.is_none()
            && let Ok(r) = out_rx.try_recv()
        {
            stdout_res = Some(r);
        }
        if matches!(stdout_res, Some(Err(()))) {
            kill(&mut child);
            return Err("output too large".into());
        }
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => {}
            Err(e) => {
                kill(&mut child);
                return Err(format!("{cmd}: {e}"));
            }
        }
        if Instant::now() >= deadline {
            kill(&mut child);
            return Err(timed_out());
        }
        std::thread::sleep(POLL_INTERVAL);
    };

    let collect_by = deadline.max(Instant::now()) + READER_GRACE;
    let left = || collect_by.saturating_duration_since(Instant::now());
    let stdout = match stdout_res {
        Some(r) => r,
        None => out_rx.recv_timeout(left()).map_err(|_| timed_out())?,
    }
    .map_err(|()| "output too large".to_string())?;

    if status.success() {
        return Ok(stdout);
    }
    let stderr = err_rx
        .recv_timeout(left())
        .ok()
        .and_then(Result::ok)
        .unwrap_or_default();
    let msg = String::from_utf8_lossy(&stderr).trim().to_string();
    if msg.is_empty() {
        Err(format!("{cmd} exited with {status}"))
    } else {
        Err(msg)
    }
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

        let real = std::fs::canonicalize(&log).unwrap();
        assert_eq!(safe_log_path(log.to_str().unwrap(), &dir), Some(real));
        assert!(safe_log_path(other.to_str().unwrap(), &dir).is_none());
        assert!(safe_log_path(link.to_str().unwrap(), &dir).is_none());
        assert!(safe_log_path("agent.log", &dir).is_none());
        assert!(safe_log_path(&format!("{}/../x.log", dir.display()), &dir).is_none());
        assert!(safe_log_path(log.to_str().unwrap(), Path::new("/nonexistent-home")).is_none());
        // A directory symlink under home must not make an outside .log look local.
        let outside = std::env::temp_dir().join(format!("pbd-test-out-{}", std::process::id()));
        std::fs::create_dir_all(&outside).unwrap();
        let escaped = outside.join("escaped.log");
        std::fs::write(&escaped, "x").unwrap();
        let hop = dir.join("hop");
        std::os::unix::fs::symlink(&outside, &hop).unwrap();
        assert!(safe_log_path(hop.join("escaped.log").to_str().unwrap(), &dir).is_none());
        std::fs::remove_dir_all(&outside).unwrap();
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
                temp_c: Some(31.2),
                plugged: true
            })
        );
        let unplugged = "  AC powered: false\n  USB powered: false\n  level: 250\n";
        assert_eq!(
            parse_dumpsys_battery(unplugged),
            Some(PhoneBattery {
                level: 100,
                temp_c: None,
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

    #[test]
    fn info_parsing() {
        let full = r#"{"version":"1.2.3","connected":true,"via":"USB","usbProblem":"cable",
            "webviewProblem":"old webview","appMissing":["x"],"logPath":"/home/u/a.log"}"#;
        assert_eq!(
            parse_info(full),
            Status::Up {
                version: "1.2.3".into(),
                connected: true,
                via: "USB".into(),
                problem: Some("cable".into()),
                log_path: Some("/home/u/a.log".into()),
                usb: None,
            }
        );
        assert_eq!(
            parse_info("{}"),
            Status::Up {
                version: "?".into(),
                connected: false,
                via: String::new(),
                problem: None,
                log_path: None,
                usb: None,
            }
        );
        assert_eq!(parse_info("not json"), Status::AgentDown);
        assert_eq!(parse_info(""), Status::AgentDown);
    }

    #[test]
    fn info_problem_precedence() {
        let problem = |body: &str| match parse_info(body) {
            Status::Up { problem, .. } => problem,
            Status::AgentDown => panic!("unexpected AgentDown"),
        };
        assert_eq!(
            problem(r#"{"webviewProblem":"wv","appMissing":["a"]}"#).as_deref(),
            Some("wv")
        );
        assert_eq!(
            problem(r#"{"usbProblem":5,"appMissing":["a"]}"#).as_deref(),
            Some("The PhoneBox app is missing on the phone")
        );
        assert_eq!(problem(r#"{"appMissing":[]}"#), None);
        assert_eq!(problem(r#"{"appMissing":"yes"}"#), None);
    }

    #[test]
    fn charge_parsing() {
        assert_eq!(
            parse_charge(r#"{"phone":{"level":55,"temp":31,"plugged":true}}"#),
            Some(PhoneBattery {
                level: 55,
                temp_c: Some(31.0),
                plugged: true
            })
        );
        assert_eq!(
            parse_charge(r#"{"phone":{"level":55,"temp":31.5}}"#),
            Some(PhoneBattery {
                level: 55,
                temp_c: Some(31.5),
                plugged: false
            })
        );
        assert_eq!(
            parse_charge(r#"{"phone":{"level":300,"temp":"hot"}}"#),
            Some(PhoneBattery {
                level: 100,
                temp_c: None,
                plugged: false
            })
        );
        assert!(parse_charge(r#"{"phone":{"temp":30}}"#).is_none());
        assert!(parse_charge(r#"{"phone":{"level":-1}}"#).is_none());
        assert!(parse_charge(r#"{"level":50}"#).is_none());
        assert!(parse_charge("garbage").is_none());
    }

    #[test]
    fn adb_devices_parsing() {
        let header = "List of devices attached\n";
        assert_eq!(parse_adb_devices(""), UsbState::NoDevice);
        assert_eq!(parse_adb_devices(header), UsbState::NoDevice);
        assert_eq!(
            parse_adb_devices(&format!(
                "* daemon not running; starting now at tcp:5037\n* daemon started successfully\n{header}\
                 0123456789ABCDEF       unauthorized usb:1-1 transport_id:3\n\n"
            )),
            UsbState::Unauthorized
        );
        assert_eq!(
            parse_adb_devices(&format!(
                "{header}R58M123  device usb:3-2 product:x model:y device:z transport_id:1\n"
            )),
            UsbState::Ready
        );
        assert_eq!(
            parse_adb_devices(&format!(
                "{header}emulator-5554 device product:sdk model:sdk device:generic transport_id:1\n\
                 192.168.1.5:5555 device product:x model:y device:z transport_id:2\n"
            )),
            UsbState::NoDevice
        );
        assert_eq!(
            parse_adb_devices(&format!(
                "{header}emulator-5554 device product:sdk transport_id:1\n\
                 AAA offline usb:1-1 transport_id:2\n\
                 BBB unauthorized usb:1-2 transport_id:3\n"
            )),
            UsbState::Offline
        );
        assert_eq!(
            parse_adb_devices(&format!(
                "{header}AAA offline usb:1-1\nBBB device usb:1-2 transport_id:3\n"
            )),
            UsbState::Ready
        );
        assert_eq!(parse_adb_devices("AAA recovery usb:1-1\n"), UsbState::Other);
        assert_eq!(parse_adb_devices("lonely\n usb:1-1\n"), UsbState::NoDevice);
    }

    #[test]
    fn run_bounded_success() {
        let out = run_bounded("echo", &["hello"], Duration::from_secs(5), 1024).unwrap();
        assert_eq!(out, b"hello\n");
    }

    #[test]
    fn run_bounded_failure_reports_stderr_or_status() {
        let err = run_bounded("sh", &["-c", "echo boom >&2; exit 3"], Duration::from_secs(5), 1024).unwrap_err();
        assert_eq!(err, "boom");
        let err = run_bounded("sh", &["-c", "exit 4"], Duration::from_secs(5), 1024).unwrap_err();
        assert!(err.starts_with("sh exited with"), "{err}");
    }

    #[test]
    fn run_bounded_times_out() {
        let start = Instant::now();
        let err = run_bounded("sleep", &["5"], Duration::from_millis(200), 1024).unwrap_err();
        assert!(err.contains("timed out"), "{err}");
        assert!(start.elapsed() < Duration::from_secs(2));
    }

    #[test]
    fn run_bounded_rejects_large_output() {
        let err = run_bounded("head", &["-c", "100000", "/dev/zero"], Duration::from_secs(5), 1000).unwrap_err();
        assert_eq!(err, "output too large");
        // Exactly at the cap is fine.
        assert_eq!(
            run_bounded("head", &["-c", "1000", "/dev/zero"], Duration::from_secs(5), 1000)
                .unwrap()
                .len(),
            1000
        );
    }

    #[test]
    fn run_bounded_missing_binary() {
        let err = run_bounded("/nonexistent/phonebox-no-such-bin", &[], Duration::from_secs(1), 10).unwrap_err();
        assert!(err.starts_with("/nonexistent/phonebox-no-such-bin: "), "{err}");
    }
}
