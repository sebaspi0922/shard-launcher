//! Interfaz de Shard en Slint. `main.rs` es una capa fina; la lógica está
//! aquí para que los tests (paridad, interacción) usen el mismo código.

slint::include_modules!();

/// Conecta un callback de Slint con un objeto de la UI (referencia débil):
/// `on!(me, st, on_x, |c, arg| c.hacer(arg))`. Va antes de los `mod` para que
/// todos los módulos la vean.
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

pub mod accent;
pub mod accounts;
pub mod accounts_backend;
pub mod appearance;
pub mod arenas;
#[cfg(target_os = "linux")]
pub mod autostart_linux;
pub mod arb;
pub mod art;
pub mod backdrop;
pub mod backend;
pub mod cache;
pub mod clipboard;
pub mod content;
pub mod content_backend;
pub mod controller;
pub mod doctor;
pub mod curseforge;
pub mod errors;
pub mod face;
pub mod first_run;
pub mod fixtures;
pub mod home;
pub mod i18n;
pub mod instances;
pub mod launch;
#[cfg(target_os = "linux")]
pub mod libs_linux;
pub mod media;
pub mod notices;
pub mod prefs;
pub mod settings;
pub mod settings_backend;
pub mod skin;
pub mod skin_mesh;
mod slot;
mod tanda;
pub mod servers;
pub mod skins;
pub mod theme;
pub mod timing;
pub mod window;

// Fase 3: detalle de instancia, sus pestañas y los diálogos de instancias.
pub mod instance;
pub mod inst_content;
pub mod worlds;
pub mod screenshots;
pub mod backups;
pub mod console;
pub mod inst_settings;
pub mod create_instance;
pub mod change_version;
pub mod trash;
