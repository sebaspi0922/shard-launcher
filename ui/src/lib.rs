//! Shard UI in Slint. `main.rs` is a thin layer; the logic lives here so the tests
//! (parity, interaction) use the same code.

slint::include_modules!();

/// Connects a Slint callback to a UI object (weak reference):
/// `on!(me, st, on_x, |c, arg| c.hacer(arg))`. It goes before the `mod` items so that every
/// module sees it.
macro_rules! on {
    ($me:expr, $st:expr, $set:ident, | $c:ident $(, $arg:ident)* | $body:expr) => {{
        let weak = Rc::downgrade(&$me);
        $st.$set(move |$($arg),*| {
            if let Some($c) = weak.upgrade() {
                $body;
            }
        });
    }};
}

pub use lcore::languages;

pub mod accent;
pub mod accounts;
pub mod accounts_backend;
pub mod appearance;
pub mod arb;
pub mod arenas;
pub mod art;
#[cfg(target_os = "linux")]
pub mod autostart_linux;
pub mod backdrop;
pub mod backend;
pub mod cache;
pub mod clipboard;
pub mod content;
pub mod content_backend;
pub mod controller;
pub mod core_notice;
pub mod crash_log;
pub mod curseforge;
pub mod doctor;
pub mod errors;
pub mod face;
pub mod first_run;
pub mod fit;
pub mod fixtures;
pub mod home;
pub mod i18n;
pub mod instances;
pub mod join;
pub mod launch;
#[cfg(target_os = "linux")]
pub mod libs_linux;
pub mod media;
pub mod notices;
pub mod other_launchers;
pub mod prefs;
#[cfg(test)]
mod proptest_util;
pub mod servers;
pub mod settings;
pub mod settings_backend;
pub mod skin;
pub mod skin_mesh;
pub mod skins;
mod slot;
mod tanda;
#[cfg(target_os = "macos")]
mod terminate;
pub mod theme;
pub mod timing;
pub mod window;

// Phase 3: instance detail, its tabs and the instance dialogs.
pub mod backups;
pub mod bedrock_content;
pub mod change_version;
pub mod console;
pub mod create_instance;
pub mod friends;
pub mod inst_content;
pub mod inst_settings;
pub mod instance;
pub mod screenshots;
pub mod trash;
pub mod upgrade;
pub mod worlds;
