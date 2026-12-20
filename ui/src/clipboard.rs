//! System clipboard (arboard), shared by the screens that copy text from Rust.

use std::cell::RefCell;

thread_local! {
    /// On X11 and Wayland the copied text lives as long as whoever copied it lives.
    static CLIPBOARD: RefCell<Option<arboard::Clipboard>> = const { RefCell::new(None) };
}

/// Copies `text`; `false` if there is no clipboard or it failed (it stays in the log).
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
