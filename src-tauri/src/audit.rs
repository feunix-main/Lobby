//! Structured audit log for debugging Lobby on the user's PC.
//!
//! One append-only text file (`logs/lobby.log` in the app data
//! directory, beside `roster.json`), rotated at 2 MiB keeping
//! three files total. Every line is
//! `ISO-8601-UTC seq=N level=info event=name key=value ...` so it
//! can be read by eye or grepped. A background writer thread owns
//! the file: callers only format a line and hand it to a channel,
//! so logging never blocks the UI or a command, and any write
//! failure degrades silently instead of breaking the app.
//!
//! Privacy is enforced here, not trusted to callers: every line
//! passes through [`redact`] before it is written, which strips
//! secret-shaped values (long hex/base64 runs, values of
//! key/token/password/cookie/auth fields, email addresses, and
//! URL query strings). Callers still must never pass secrets,
//! config contents, page content, or chat content; redaction is
//! the second line of defense. Clean-room, MIT.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{channel, Sender};
use std::sync::OnceLock;

/// Rotate once the active file would grow past this size.
pub const MAX_FILE_BYTES: u64 = 2 * 1024 * 1024;
/// Files kept in total: `lobby.log`, `lobby.log.1`, `lobby.log.2`.
pub const KEEP_FILES: usize = 3;
/// Bounds for the Logs view snapshot.
pub const SNAPSHOT_MAX_LINES: usize = 500;
pub const SNAPSHOT_MAX_BYTES: usize = 256 * 1024;

enum Msg {
    Line(String),
    Flush(Sender<()>),
}

static SENDER: OnceLock<Sender<Msg>> = OnceLock::new();
static SEQ: AtomicU64 = AtomicU64::new(0);

pub fn log_file_name(index: usize) -> String {
    if index == 0 {
        "lobby.log".to_string()
    } else {
        format!("lobby.log.{index}")
    }
}

/// Start the writer thread. Called once during setup with the
/// `logs` directory inside the app data directory. A second call
/// is a no-op. Failure to create the directory or file leaves
/// logging disabled; the app runs exactly as before.
pub fn init(dir: PathBuf) {
    if SENDER.get().is_some() {
        return;
    }
    let (tx, rx) = channel::<Msg>();
    if SENDER.set(tx).is_err() {
        return;
    }
    std::thread::spawn(move || {
        let _ = std::fs::create_dir_all(&dir);
        let mut size = std::fs::metadata(dir.join(log_file_name(0)))
            .map(|m| m.len())
            .unwrap_or(0);
        let mut file = open_append(&dir);
        while let Ok(msg) = rx.recv() {
            match msg {
                Msg::Line(line) => {
                    if should_rotate(size, line.len() as u64 + 1, MAX_FILE_BYTES) {
                        // Close before renaming: Windows cannot
                        // rename an open file.
                        drop(file.take());
                        rotate_files(&dir);
                        size = 0;
                        file = open_append(&dir);
                    }
                    if file.is_none() {
                        let _ = std::fs::create_dir_all(&dir);
                        file = open_append(&dir);
                        size = std::fs::metadata(dir.join(log_file_name(0)))
                            .map(|m| m.len())
                            .unwrap_or(0);
                    }
                    if let Some(f) = file.as_mut() {
                        if writeln!(f, "{line}").is_ok() {
                            size += line.len() as u64 + 1;
                            // Volume is low and the log exists to
                            // survive a crash or freeze, so every
                            // line is flushed immediately.
                            let _ = f.flush();
                        } else {
                            file = None;
                        }
                    }
                }
                Msg::Flush(ack) => {
                    if let Some(f) = file.as_mut() {
                        let _ = f.flush();
                    }
                    let _ = ack.send(());
                }
            }
        }
    });
}

fn open_append(dir: &Path) -> Option<std::fs::File> {
    std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(dir.join(log_file_name(0)))
        .ok()
}

pub fn should_rotate(current_bytes: u64, incoming_bytes: u64, max_bytes: u64) -> bool {
    current_bytes > 0 && current_bytes + incoming_bytes > max_bytes
}

/// Shift `lobby.log.1` to `.2`, `lobby.log` to `.1`, dropping the
/// oldest. Missing files are fine; every step is best-effort.
pub fn rotate_files(dir: &Path) {
    for index in (1..KEEP_FILES).rev() {
        let from = dir.join(log_file_name(index - 1));
        let to = dir.join(log_file_name(index));
        let _ = std::fs::remove_file(&to);
        let _ = std::fs::rename(&from, &to);
    }
}

/// Wait until every queued line is on disk (bounded, best-effort).
/// Used before exit paths so the last lines are never lost.
pub fn flush() {
    let Some(tx) = SENDER.get() else { return };
    let (ack_tx, ack_rx) = channel::<()>();
    if tx.send(Msg::Flush(ack_tx)).is_ok() {
        let _ = ack_rx.recv_timeout(std::time::Duration::from_secs(2));
    }
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// ISO-8601 UTC timestamp with milliseconds, from epoch ms.
/// Civil-date conversion after Howard Hinnant's algorithm; no
/// date dependency for one formatter.
pub fn iso_utc(epoch_ms: u64) -> String {
    let secs = epoch_ms / 1000;
    let ms = epoch_ms % 1000;
    let days = (secs / 86_400) as i64;
    let day_secs = secs % 86_400;
    let (hour, minute, second) = (
        day_secs / 3600,
        (day_secs % 3600) / 60,
        day_secs % 60,
    );
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if month <= 2 { y + 1 } else { y };
    format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}.{ms:03}Z")
}

/// One field value, made safe for a single `key=value` token:
/// whitespace and control characters become `_`, length capped.
fn field_value(raw: &str) -> String {
    let cleaned: String = raw
        .chars()
        .map(|c| {
            if c.is_whitespace() || c.is_control() {
                '_'
            } else {
                c
            }
        })
        .take(240)
        .collect();
    if cleaned.is_empty() {
        "-".to_string()
    } else {
        cleaned
    }
}

/// Format one log line (before redaction).
pub fn format_line(
    epoch_ms: u64,
    seq: u64,
    level: &str,
    event: &str,
    fields: &[(&str, String)],
) -> String {
    let mut line = format!(
        "{} seq={} level={} event={}",
        iso_utc(epoch_ms),
        seq,
        field_value(level),
        field_value(event)
    );
    for (key, value) in fields {
        line.push_str(&format!(" {}={}", field_value(key), field_value(value)));
    }
    line
}

fn secret_key(key: &str) -> bool {
    let key = key.to_ascii_lowercase();
    key.split(['_', '-']).any(|part| {
        matches!(
            part,
            "token"
                | "password"
                | "passwd"
                | "cookie"
                | "secret"
                | "auth"
                | "credential"
                | "credentials"
                | "privatekey"
                | "presharedkey"
                | "key"
        )
    })
}

/// Strict email shape: a redaction false positive here once
/// ate a window-geometry field (`outer=1280x740@-8.0,-8.0`),
/// so the domain must be plain labels with an alphabetic TLD.
fn looks_like_email(token: &str) -> bool {
    let Some((local, domain)) = token.split_once('@') else {
        return false;
    };
    if local.is_empty()
        || !local
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '%' | '+' | '-'))
    {
        return false;
    }
    let mut labels = domain.split('.');
    let Some(tld) = labels.next_back() else {
        return false;
    };
    labels.next().is_some()
        && tld.len() >= 2
        && tld.chars().all(|c| c.is_ascii_alphabetic())
        && domain
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-'))
}

fn looks_like_secret_run(token: &str) -> bool {
    let token = token.trim_matches(|c: char| !c.is_ascii_alphanumeric() && c != '+' && c != '/' && c != '=' && c != '-' && c != '_');
    if token.len() < 32 {
        return false;
    }
    let hex = token.chars().all(|c| c.is_ascii_hexdigit());
    if hex {
        return true;
    }
    // Long base64/base64url runs (WireGuard keys are 44 chars).
    token.len() >= 40
        && token
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '/' | '=' | '-' | '_'))
        && token.chars().any(|c| c.is_ascii_digit())
        && token.chars().any(|c| c.is_ascii_alphabetic())
}

/// Strip anything secret-shaped from a formatted line. Applied
/// to every line before writing, whatever the caller passed.
pub fn redact(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    for (i, token) in line.split(' ').enumerate() {
        if i > 0 {
            out.push(' ');
        }
        // URL query strings and fragments never reach the log.
        let token = match token.find("://") {
            Some(scheme_end) => {
                let rest = &token[scheme_end + 3..];
                let cut = rest.find(['?', '#']).map(|p| scheme_end + 3 + p);
                match cut {
                    Some(cut) => &token[..cut],
                    None => token,
                }
            }
            None => token,
        };
        if let Some((key, value)) = token.split_once('=') {
            if secret_key(key) && !value.is_empty() {
                out.push_str(key);
                out.push_str("=[redacted]");
                continue;
            }
            if looks_like_secret_run(value) {
                out.push_str(key);
                out.push_str("=[redacted]");
                continue;
            }
            if looks_like_email(value)
            {
                out.push_str(key);
                out.push_str("=[email]");
                continue;
            }
            out.push_str(token);
            continue;
        }
        if looks_like_email(token) {
            out.push_str("[email]");
            continue;
        }
        if looks_like_secret_run(token) {
            out.push_str("[redacted]");
            continue;
        }
        out.push_str(token);
    }
    out
}

/// Record one event through the single logging path:
/// format, redact, mirror to stderr, hand to the writer
/// thread. The stderr sink is what CI and a dev console read;
/// the file sink is what the Logs view reads. There are no
/// other diagnostic prints in the host (the selftest harness
/// alone keeps its own stderr step lines, because CI asserts
/// them before any log file is read back). Before [`init`]
/// the line still reaches stderr; if the writer died the file
/// sink degrades silently. Logging never breaks the app.
pub fn log(level: &str, event: &str, fields: &[(&str, String)]) {
    let seq = SEQ.fetch_add(1, Ordering::Relaxed) + 1;
    let line = redact(&format_line(now_ms(), seq, level, event, fields));
    eprintln!("lobby: {line}");
    if let Some(tx) = SENDER.get() {
        let _ = tx.send(Msg::Line(line));
    }
}

/// `audit!(info, "app.start", version = v, characters = n)`.
/// Levels are bare identifiers: `info`, `warn`, `error`, `debug`.
#[macro_export]
macro_rules! audit {
    ($level:ident, $event:expr $(, $key:ident = $value:expr)* $(,)?) => {
        $crate::audit::log(
            stringify!($level),
            $event,
            &[$( (stringify!($key), format!("{}", $value)) ),*],
        )
    };
}

/// Host + path of a URL, with scheme, userinfo, query, and
/// fragment removed. Panel navigation is logged in this form
/// only, so a signed or tokened URL can never leak.
pub fn host_path(url: &str) -> String {
    let rest = url.split_once("://").map(|(_, r)| r).unwrap_or(url);
    let rest = rest.rsplit_once('@').map(|(_, r)| r).unwrap_or(rest);
    let end = rest.find(['?', '#']).unwrap_or(rest.len());
    let host_path = &rest[..end];
    if host_path.is_empty() {
        "-".to_string()
    } else {
        host_path.to_string()
    }
}

/// Coarse error category for logs and honest UI copy. The raw
/// message is never shown in the UI; categories are stable words
/// a debug session can grep for.
pub fn error_category(message: &str) -> &'static str {
    let m = message.to_ascii_lowercase();
    if m.contains("checkpoint") || m.contains("captcha") {
        "checkpoint"
    } else if m.contains("401")
        || m.contains("403")
        || m.contains("unauthorized")
        || m.contains("forbidden")
        || m.contains("not signed in")
        || m.contains("login")
    {
        "auth-required"
    } else if m.contains("timed out") || m.contains("timeout") {
        "timeout"
    } else if m.contains("not found") || m.contains("no such") {
        "not-found"
    } else if m.contains("parse") || m.contains("invalid") || m.contains("expected") {
        "parse"
    } else if m.contains("connect")
        || m.contains("refused")
        || m.contains("dns")
        || m.contains("network")
        || m.contains("offline")
        || m.contains("unreachable")
        || m.contains("fetch")
    {
        "network"
    } else if m.contains("permission") || m.contains("access is denied") {
        "permission"
    } else {
        "unknown"
    }
}

/// Last lines of the log files, oldest file first, bounded by
/// line count and bytes for the Logs view.
pub fn snapshot(dir: &Path, max_lines: usize, max_bytes: usize) -> String {
    let mut text = String::new();
    for index in (0..KEEP_FILES).rev() {
        if let Ok(content) = std::fs::read_to_string(dir.join(log_file_name(index))) {
            text.push_str(&content);
            if !content.ends_with('\n') && !content.is_empty() {
                text.push('\n');
            }
        }
    }
    tail_lines(&text, max_lines, max_bytes)
}

pub fn tail_lines(text: &str, max_lines: usize, max_bytes: usize) -> String {
    let lines: Vec<&str> = text.lines().collect();
    let start = lines.len().saturating_sub(max_lines);
    let mut joined = lines[start..].join("\n");
    if joined.len() > max_bytes {
        let cut = joined.len() - max_bytes;
        // Trim to the next whole line so no partial line is shown.
        let boundary = joined[cut..]
            .find('\n')
            .map(|p| cut + p + 1)
            .unwrap_or(joined.len());
        joined = joined[boundary..].to_string();
    }
    joined
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn timestamp_formats_iso_utc() {
        assert_eq!(iso_utc(0), "1970-01-01T00:00:00.000Z");
        // 2026-12-17T04:41:18.123Z
        assert_eq!(iso_utc(1_797_482_478_123), "2026-12-17T04:41:18.123Z");
        // Leap day.
        assert_eq!(iso_utc(1_709_164_800_000), "2024-02-29T00:00:00.000Z");
    }

    #[test]
    fn line_format_is_key_value() {
        let line = format_line(
            0,
            7,
            "info",
            "app.start",
            &[("version", "0.2.3".to_string()), ("name", "Two Words".to_string())],
        );
        assert_eq!(
            line,
            "1970-01-01T00:00:00.000Z seq=7 level=info event=app.start version=0.2.3 name=Two_Words"
        );
    }

    #[test]
    fn redaction_strips_secrets_emails_and_queries() {
        let hex = "a".repeat(64);
        let wg = "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=";
        let line = format!(
            "event=x token={hex} private_key={wg} password=hunter2 cookie=abc \
             user=someone@example.com url=https://muse.ai/chat?token=zzz#frag \
             bare={hex} name=Zen percent=59 id=c-1 route_kind=wireguard"
        );
        let out = redact(&line);
        assert!(!out.contains(&hex), "{out}");
        assert!(!out.contains(wg), "{out}");
        assert!(!out.contains("hunter2"), "{out}");
        assert!(!out.contains("someone@example.com"), "{out}");
        assert!(!out.contains("token=zzz"), "{out}");
        assert!(out.contains("token=[redacted]"), "{out}");
        assert!(out.contains("url=https://muse.ai/chat"), "{out}");
        assert!(out.contains("name=Zen"), "{out}");
        assert!(out.contains("percent=59"), "{out}");
        assert!(out.contains("route_kind=wireguard"), "{out}");
        // Geometry fields with @ coordinates are not emails.
        let geo = redact("event=window.clamp_ok outer=1280x740@-8.0,-8.0 scale=1");
        assert!(geo.contains("outer=1280x740@-8.0,-8.0"), "{geo}");
    }

    #[test]
    fn rotation_keeps_three_files() {
        assert!(!should_rotate(0, 10, 100));
        assert!(!should_rotate(90, 10, 100));
        assert!(should_rotate(91, 10, 100));
        let dir = std::env::temp_dir().join(format!("lobby-audit-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("dir");
        std::fs::write(dir.join("lobby.log"), "current").expect("write");
        std::fs::write(dir.join("lobby.log.1"), "older").expect("write");
        std::fs::write(dir.join("lobby.log.2"), "oldest").expect("write");
        rotate_files(&dir);
        assert!(!dir.join("lobby.log").exists());
        assert_eq!(
            std::fs::read_to_string(dir.join("lobby.log.1")).expect("read"),
            "current"
        );
        assert_eq!(
            std::fs::read_to_string(dir.join("lobby.log.2")).expect("read"),
            "older"
        );
        assert!(!dir.join("lobby.log.3").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn snapshot_tails_by_lines_and_bytes() {
        let text = (0..10)
            .map(|i| format!("line-{i}"))
            .collect::<Vec<_>>()
            .join("\n");
        assert_eq!(tail_lines(&text, 3, 1024), "line-7\nline-8\nline-9");
        let bounded = tail_lines(&text, 500, 20);
        assert!(bounded.len() <= 20, "{bounded}");
        assert!(bounded.starts_with("line-"), "{bounded}");
        assert_eq!(tail_lines("", 500, 1024), "");
    }

    #[test]
    fn host_path_strips_query_and_userinfo() {
        assert_eq!(
            host_path("https://muse.ai/chat/abc?token=x#y"),
            "muse.ai/chat/abc"
        );
        assert_eq!(host_path("https://user:pass@example.com/"), "example.com/");
        assert_eq!(host_path("about:blank"), "about:blank");
    }

    #[test]
    fn error_categories_are_stable() {
        assert_eq!(error_category("HTTP 401 Unauthorized"), "auth-required");
        assert_eq!(error_category("checkpoint required"), "checkpoint");
        assert_eq!(error_category("lobby-netd status timed out"), "timeout");
        assert_eq!(error_category("connection refused"), "network");
        assert_eq!(error_category("something else"), "unknown");
    }
}
