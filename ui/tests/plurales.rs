//! The two ways to a plural give the same: Slint's `@tr`, with the `Plural-Forms` of each catalog,
//! and the one of the texts that Rust writes.

mod comun;

use shard_ui::content::message;
use shard_ui::{Fmt, MainWindow, i18n};
use slint::ComponentHandle;

const NUMBERS: [i32; 13] = [0, 1, 2, 5, 11, 12, 14, 21, 22, 25, 101, 111, 112];

#[test]
fn slint_and_rust_agree() {
    comun::plataforma();
    let ui = MainWindow::new().unwrap();
    let fmt = ui.global::<Fmt>();
    let mut errs = Vec::new();
    for lang in i18n::LANGS {
        i18n::select(lang);
        let mut same = |key: &str, n: i32, slint: slint::SharedString| {
            let rust = message(lang, key, &[("n", &n.to_string())]);
            if slint != rust.as_str() {
                errs.push(format!("{lang} {key} {n}: Slint «{slint}», Rust «{rust}»"));
            }
        };
        for n in NUMBERS {
            same("instancesCount", n, fmt.invoke_instances_count(n));
            if n > 0 {
                same("playedHours", n, fmt.invoke_played(n * 3600));
            }
            // Up to 60 years: more seconds do not fit in an `int` of Slint.
            if (1..=60).contains(&n) {
                same("relYears", n, fmt.invoke_relative(n * 365 * 86_400));
            }
            if (1..60).contains(&n) {
                same("playedMinutes", n, fmt.invoke_played(n * 60));
                same("relMinutes", n, fmt.invoke_relative(n * 60));
            }
            if (1..24).contains(&n) {
                same("relHours", n, fmt.invoke_relative(n * 3600));
            }
            if (1..30).contains(&n) {
                same("relDays", n, fmt.invoke_relative(n * 86_400));
            }
            if (1..12).contains(&n) {
                same("relMonths", n, fmt.invoke_relative(n * 30 * 86_400));
            }
        }
    }
    assert!(errs.is_empty(), "{}", errs.join("\n"));
}
