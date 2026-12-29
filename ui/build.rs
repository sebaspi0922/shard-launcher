//! Compiles the Slint UI and packages the translations, which come from the ARBs in
//! `ui/i18n` (the same ones the Flutter app used).

#[path = "src/arb.rs"]
#[allow(dead_code)]
mod arb;
#[path = "../core/src/languages.rs"]
#[allow(dead_code)]
mod languages;

use std::path::{Path, PathBuf};

/// Between the texts of `texts.rs`, as in `i18n::table`. Not NUL: `\0` before a digit reads as octal.
const SEPARATOR: &str = "\u{1f}";

fn main() {
    let manifest = PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR").unwrap());
    let l10n = manifest.join("i18n");
    let out = PathBuf::from(std::env::var_os("OUT_DIR").unwrap());
    let catalogs = out.join("i18n");
    let read = |code: &str| {
        let src = l10n.join(format!("app_{code}.arb"));
        println!("cargo:rerun-if-changed={}", src.display());
        std::fs::read_to_string(&src).unwrap_or_else(|e| panic!("{}: {e}", src.display()))
    };
    let english = read("en");
    let template = arb::parse_arb(&read("es")).expect("app_es.arb");
    let mut keys = Vec::new();
    let mut texts = Vec::new();
    for lang in &languages::LANGUAGES {
        let fail = |e: String| -> ! { panic!("app_{}.arb: {e}", lang.code) };
        let msgs = arb::complete(&read(lang.code), &english).unwrap_or_else(|e| fail(e));
        let po = arb::to_po(&msgs, &template, lang.plural).unwrap_or_else(|e| fail(e));
        let dir = catalogs.join(lang.code).join("LC_MESSAGES");
        std::fs::create_dir_all(&dir).unwrap();
        write(&dir.join("shard-ui.po"), &po);
        let (k, t): (Vec<_>, Vec<_>) = msgs.into_iter().unzip();
        keys = k;
        texts.push(t.join(SEPARATOR));
    }
    // For the texts that Rust writes (`i18n::text`): each language in one string, in the order of
    // the keys. The ARBs themselves would repeat the keys in every one.
    let table = format!(
        "static KEYS: &str = {:?};\nstatic TEXTS: [&str; {}] = {texts:?};\n",
        keys.join(SEPARATOR),
        texts.len()
    );
    write(&out.join("texts.rs"), &table);
    // Debug information for `ElementHandle` (parity harness and
    // interaction tests). Debug only: it adds no weight in release.
    let debug = std::env::var("PROFILE").as_deref() == Ok("debug");
    let config = slint_build::CompilerConfiguration::new()
        .with_style("fluent-dark".into())
        .with_bundled_translations(catalogs)
        .with_default_translation_context(slint_build::DefaultTranslationContext::None)
        .with_debug_info(debug);
    slint_build::compile_with_config("slint/app.slint", config).expect("UI Slint");
}

/// slint-build tells cargo to watch the catalogs: writing them every time makes cargo see them as
/// changed and compile shard-ui again on every command.
fn write(file: &Path, text: &str) {
    if std::fs::read_to_string(file).ok().as_deref() != Some(text) {
        std::fs::write(file, text).unwrap();
    }
}
