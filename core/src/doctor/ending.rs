//! What the end of the process says when the game leaves no crash report: the exit code or the
//! Unix signal that the launcher saw (`LaunchRecord::ending`).
//!
//! It says how the game closed, never which mod did it.

use super::signatures::{less_memory_mb, unknown_crash};
use super::{Category, Diagnosis, DoctorInput, FixAction, Severity};
use crate::sessions::Ending;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Way {
    /// It was killed on the spot: the system, when memory runs out, or a task manager.
    Killed,
    /// Something asked it to close (a session that ends, `kill`, Ctrl+C).
    Asked,
    /// It had stopped responding, and Windows or Shard closed it.
    Frozen,
    /// Native code failed: the graphics driver, a library or Java itself.
    Native,
}

/// Windows gives the NTSTATUS as the exit code; Unix, 128 + the signal when it goes through a
/// shell or when the JVM ends by itself after one.
fn way(e: Ending) -> Option<Way> {
    const HANG: i32 = 0xCFFF_FFFFu32 as i32;
    const CONTROL_C: i32 = 0xC000_013Au32 as i32;
    const NATIVE: [i32; 6] = [
        0xC000_0005u32 as i32, // access violation
        0xC000_001Du32 as i32, // illegal instruction
        0xC000_0094u32 as i32, // integer division by zero
        0xC000_00FDu32 as i32, // stack overflow
        0xC000_0374u32 as i32, // heap corruption
        0xC000_0409u32 as i32, // fast fail
    ];
    if e.froze {
        return Some(Way::Frozen);
    }
    match e.code {
        Some(HANG) => return Some(Way::Frozen),
        Some(CONTROL_C) => return Some(Way::Asked),
        Some(c) if NATIVE.contains(&c) => return Some(Way::Native),
        _ => {}
    }
    let signal = e
        .signal
        .or_else(|| e.code.filter(|c| (129..=159).contains(c)).map(|c| c - 128))?;
    // The numbers that Linux and macOS share; SIGBUS is 7 on one and 10 on the other.
    match signal {
        9 => Some(Way::Killed),
        1 | 2 | 15 => Some(Way::Asked),
        4 | 6 | 7 | 8 | 10 | 11 => Some(Way::Native),
        _ => None,
    }
}

/// Did the game itself fail? Not if something outside closed it: then no mod has to answer for it.
/// Nor if it froze: no error of its log closed it.
pub(crate) fn game_failed(e: Ending) -> bool {
    e.is_failure() && !e.froze && !matches!(way(e), Some(Way::Killed | Way::Asked))
}

/// Did it end by itself, and not by native code, by the system or by who was playing?
pub(crate) fn by_itself(e: Ending) -> bool {
    e.is_failure() && way(e).is_none()
}

/// The diagnosis when nothing in the logs explains why the game closed.
pub(crate) fn unexplained(input: &DoctorInput) -> Diagnosis {
    let Some(way) = input.ending.and_then(way) else {
        return unknown_crash(input);
    };
    // With a report there is an error to read, whatever the code says.
    if input.crash_text.is_some() || input.hs_err_text.is_some() {
        return unknown_crash(input);
    }
    match way {
        Way::Killed => {
            let d = Diagnosis::new(
                "closed_by_system",
                Category::System,
                Severity::Warning,
                60,
                "Something outside the game closed it",
                "The game was closed at once, without an error of its own. The usual reason is that the computer ran out of memory and the system closed the game. Close other programs before playing. No mod is to blame for this.",
            );
            // Lowering it only helps if the game takes a large part of the RAM.
            let less = input
                .total_memory_mb
                .filter(|t| u64::from(input.memory_mb) * 2 > *t)
                .and_then(|t| less_memory_mb(input.memory_mb, Some(t)));
            match less {
                Some(mb) => d.param("suggested", mb).fix(FixAction::SetMemory { mb }),
                None => d,
            }
        }
        Way::Asked => Diagnosis::new(
            "closed_from_outside",
            Category::System,
            Severity::Info,
            70,
            "The game was told to close",
            "Another program, or the end of the session, asked the game to close. The game itself did not fail.",
        ),
        Way::Frozen => frozen(),
        Way::Native => Diagnosis::new(
            "native_crash_no_report",
            Category::GraphicsDriver,
            Severity::Warning,
            45,
            "The game closed without leaving a report",
            "It failed outside the game's own code, and the log does not say where. Try this in order: update the graphics driver, close overlays and recording programs, and play without shaders.",
        ),
    }
}

/// The game did not respond, whoever closed it.
pub(crate) fn frozen() -> Diagnosis {
    Diagnosis::new(
        "closed_while_frozen",
        Category::System,
        Severity::Warning,
        65,
        "The game was closed while it was not responding",
        "The game stopped responding and had to be closed. If it was still loading, wait longer next time: many mods can take several minutes. If it always stops at the same point, disable the last mod you added and try again.",
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn code(c: u32) -> Ending {
        Ending {
            code: Some(c as i32),
            ..Default::default()
        }
    }

    fn signal(s: i32) -> Ending {
        Ending {
            signal: Some(s),
            ..Default::default()
        }
    }

    #[test]
    fn each_way_of_ending_is_told_apart() {
        for (ending, expected) in [
            (signal(9), Some(Way::Killed)),
            (code(137), Some(Way::Killed)),
            (signal(15), Some(Way::Asked)),
            (code(143), Some(Way::Asked)),
            (code(0xC000_013A), Some(Way::Asked)),
            (code(0xCFFF_FFFF), Some(Way::Frozen)),
            (signal(11), Some(Way::Native)),
            (code(134), Some(Way::Native)),
            (code(0xC000_0005), Some(Way::Native)),
            (code(0xC000_0409), Some(Way::Native)),
            (code(1), None),
            (code(0xFFFF_FFFF), None),
        ] {
            assert_eq!(way(ending), expected, "{ending:?}");
            let outside = matches!(expected, Some(Way::Killed | Way::Asked));
            assert_eq!(game_failed(ending), !outside, "{ending:?}");
        }
    }
}
