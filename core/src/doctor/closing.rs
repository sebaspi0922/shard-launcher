//! Which of the errors of a log closed the game. A log has many that the game could do without, and a
//! rule that reads any of them blames someone who did nothing.

use std::sync::LazyLock;

use regex::Regex;

use super::{DoctorInput, ending, played};
use crate::sessions::Ending;

/// An error with its trace, or the last words of a thread, which can come without it. If they are
/// empty, the error is in an entry of the log.
pub(crate) static LOGGED_ERROR: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?m)^[^\n]*\b[\w.]+(?:Exception|Error)\b[^\n]*\r?\n(?:[^\n]*\n)??\s*at |^Exception in thread "[^\n]*"[ \t]+\S"#)
        .expect("valid regular expression")
});

/// The line that opens an entry of the log, with its bracket or with the date of the old ones.
pub(crate) static ENTRY: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?m)^(?:\[|\d{4}-\d\d-\d\d |\d\d:\d\d)").expect("valid regular expression")
});
static CLOCK: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\b(\d\d):(\d\d):(\d\d)\b").expect("valid regular expression"));

/// A game that writes this much after an error, or for this long, did not close because of it.
const LINES_AFTER: usize = 30;
const SECONDS_AFTER: u32 = 60;

/// The error that closed the game, with its trace: the report or, without one, the last of the
/// log. The ones before it are of things the game could do without.
pub(crate) fn closing_error(input: &DoctorInput) -> Option<&str> {
    if let Some(crash) = &input.crash_text {
        return Some(crash);
    }
    let log = input.log_tail.as_deref()?;
    // A game can fail and never finish closing.
    let failed_first = |e: Ending| e.froze && played::signs(log).fatal;
    if input.hs_err_text.is_some()
        || (input.ending).is_some_and(|e| !ending::by_itself(e) && !failed_first(e))
    {
        return None;
    }
    // The player closed it, and what fails on the way out closes nothing.
    if log.contains("Stopping!") {
        return None;
    }
    let last = LOGGED_ERROR.find_iter(log).last()?;
    // Its entry of the log. What Java writes when the main thread dies has none.
    let line = |at: usize| log[at..].lines().next().unwrap_or_default();
    let alone = log[..last.end()].rfind("Exception in thread ");
    let entry = ENTRY.find_iter(&log[..last.end()]).last();
    let start = match (alone, entry.map(|m| m.start())) {
        (Some(a), Some(e)) if a > e => a,
        (_, Some(e)) => e,
        (Some(a), None) => a,
        (None, None) => last.start(),
    };
    let rest = &log[last.end()..];
    let end = last.end() + ENTRY.find(rest).map_or(rest.len(), |m| m.start());
    let after = &log[end..];
    let clock = |text: &str| {
        let c = CLOCK.captures(text)?;
        let n = |i: usize| c[i].parse::<u32>().ok();
        Some(n(1)? * 3600 + n(2)? * 60 + n(3)?)
    };
    let mut entries = 0;
    let mut then = None;
    for m in ENTRY.find_iter(after) {
        entries += 1;
        then = clock(line(end + m.start())).or(then);
    }
    let long = (clock(line(start)).zip(then)).is_some_and(|(at, then)| then > at + SECONDS_AFTER);
    let warning = ["WARN]", "WARNING]"]
        .iter()
        .any(|w| line(start).contains(w));
    (!warning && !long && entries <= LINES_AFTER).then(|| &log[start..end])
}
