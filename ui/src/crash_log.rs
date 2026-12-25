//! Why Shard closed on its own, in `<data>/logs/launcher-crash.log`. Opened from a menu, stderr
//! goes nowhere, and a panic ends with code 101 and no core dump: without this there is no trace.
//!
//! It stays on the computer. The file does not pass [`MAX_FILE`], and the data that a message
//! carries (names, paths, tokens) is left out: see [`clean`].

use std::backtrace::Backtrace;
use std::io::Write;
use std::path::PathBuf;
use std::sync::OnceLock;

pub const FILE: &str = "launcher-crash.log";
/// When a new entry does not fit, the file starts again with it.
pub const MAX_FILE: usize = 128 * 1024;
/// Enough for the first frames of a trace, which are the ones that say where it was.
const MAX_ENTRY: usize = 16 * 1024;

static DIR: OnceLock<PathBuf> = OnceLock::new();

/// From here on every panic is written down in `logs`, and is still printed on stderr. Also one
/// on another thread, which does not close the window.
pub fn install(logs: PathBuf) {
    if DIR.set(logs).is_err() {
        return;
    }
    let print = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let payload = info.payload();
        let message = match (
            payload.downcast_ref::<&'static str>(),
            payload.downcast_ref::<String>(),
        ) {
            // Written in the code: it carries no data.
            (Some(fixed), _) => (*fixed).to_owned(),
            (_, Some(built)) => clean(built),
            _ => String::new(),
        };
        let at = info.location().map(|l| l.to_string()).unwrap_or_default();
        let thread = std::thread::current();
        write(&format!(
            "panic in thread {} at {at}\n{message}\n{}",
            thread.name().unwrap_or("?"),
            Backtrace::force_capture()
        ));
        print(info);
    }));
}

/// An error that closes Shard without a panic.
pub fn record(what: &str, error: &str) {
    write(&format!("{what}\n{}", clean(error)));
}

fn write(text: &str) {
    let Some(dir) = DIR.get() else { return };
    let mut entry = format!(
        "--- {} Shard {} {} {}\n{text}",
        chrono::Local::now().format("%Y-%m-%dT%H:%M:%S%:z"),
        env!("CARGO_PKG_VERSION"),
        std::env::consts::OS,
        std::env::consts::ARCH,
    );
    entry.truncate(entry.floor_char_boundary(MAX_ENTRY));
    entry.push('\n');
    // Not `create_dir_all`: without a data folder there is nothing to make here.
    let _ = std::fs::create_dir(dir);
    let path = dir.join(FILE);
    let full = std::fs::metadata(&path).is_ok_and(|m| m.len() as usize + entry.len() > MAX_FILE);
    let mut options = std::fs::OpenOptions::new();
    if full {
        options.write(true).truncate(true);
    } else {
        options.append(true).create(true);
    }
    // With the disk full or no permission there is nowhere left to say it.
    let _ = options
        .open(path)
        .and_then(|mut f| f.write_all(entry.as_bytes()));
}

/// The message without the data it carries: what an error prints in quotes (`Debug` escapes the
/// ones inside), what the standard library prints between backticks, and any session token.
fn clean(message: &str) -> String {
    let mut out = String::with_capacity(message.len());
    let mut chars = message.chars();
    while let Some(c) = chars.next() {
        out.push(c);
        if c == '"' {
            out.push_str("…\"");
            while let Some(c) = chars.next() {
                match c {
                    '\\' => drop(chars.next()),
                    '"' => break,
                    _ => {}
                }
            }
        }
    }
    if let (Some(a), Some(b)) = (out.find('`'), out.rfind('`'))
        && a < b
    {
        out.replace_range(a + 1..b, "…");
    }
    lcore::logs::redact_secrets(&out).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_data_of_a_message_is_left_out() {
        for (message, kept) in [
            (
                r#"open: Io { path: "/home/ana/a \"b\".json", source: Os { code: 13, kind: PermissionDenied, message: "Permission denied" } }"#,
                r#"open: Io { path: "…", source: Os { code: 13, kind: PermissionDenied, message: "…" } }"#,
            ),
            (
                "not a char boundary of `Ana` and `x`",
                "not a char boundary of `…`",
            ),
            ("cut in the middle: \"Ana", "cut in the middle: \"…\""),
            ("a \\ alone and one ` alone", "a \\ alone and one ` alone"),
            ("accessToken=abc123 failed", "accessToken=*** failed"),
            (
                "event loop: Error running winit event loop: Exit Failure: 1",
                "event loop: Error running winit event loop: Exit Failure: 1",
            ),
        ] {
            assert_eq!(clean(message), kept);
        }
    }
}
