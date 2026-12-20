//! Datos de ejemplo de fake_bridge.dart: capturas (sampleScreenshots). Fase 3.

use std::path::PathBuf;

use lcore::world::ScreenshotInfo;

use super::{H, NOW};

/// `kTestNow` is `DateTime(2026, 10, 11, 18, 30)` in local time: with this offset, `NOW` is
/// read as that time and the dates come out as in the goldens («11 oct 2026 13:30»).
pub const UTC_OFFSET: i64 = 1_791_743_400 - NOW;

/// `sampleScreenshots()`: nine screenshots, the first 5 h ago and then every 19 h. The
/// paths do not exist: the landscapes are shown.
pub fn sample_screenshots() -> Vec<ScreenshotInfo> {
    (0..9)
        .map(|i| ScreenshotInfo {
            file: format!("2026-10-{:02}_18.0{i}.21.png", 11 - i),
            path: PathBuf::from(format!("/tmp/shard-test/screenshots/shot-{i}.png")),
            size: 2_400_000 + i as u64 * 10_000,
            modified: Some(NOW - (5 + 19 * i) * H),
        })
        .collect()
}
