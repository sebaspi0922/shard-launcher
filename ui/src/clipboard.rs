//! Portapapeles del sistema (arboard), compartido por las pantallas que
//! copian texto desde Rust.

use std::cell::RefCell;

thread_local! {
    /// En X11 y Wayland el texto copiado vive mientras viva quien lo copió.
    static CLIPBOARD: RefCell<Option<arboard::Clipboard>> = const { RefCell::new(None) };
}

/// Copia `text`; `false` si no hay portapapeles o falló (queda en el log).
pub fn copy_text(text: &str) -> bool {
    CLIPBOARD.with(|c| {
        let mut c = c.borrow_mut();
        if c.is_none() {
            *c = arboard::Clipboard::new()
                .map_err(|e| tracing::warn!(error = %e, "no hay portapapeles"))
                .ok();
        }
        let Some(cb) = c.as_mut() else { return false };
        cb.set_text(text.to_owned())
            .map_err(|e| tracing::warn!(error = %e, "no se pudo copiar al portapapeles"))
            .is_ok()
    })
}
