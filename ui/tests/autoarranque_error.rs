//! Linux autostart: if the disk fails, `set` gives `Error::Io` with the folder and not an
//! `InvalidInput` (the UI says whether it is permission, full disk...).
//!
//! It is the only `#[test]` in the file (it touches process environment variables and does
//! not run in parallel with anything that reads them).
#![cfg(target_os = "linux")]

use shard_ui::autostart_linux;

#[test]
fn si_falla_el_disco_el_autoarranque_dice_io() {
    let t = tempfile::tempdir().unwrap();
    // A file where the folder should be: nothing can be created under it.
    let archivo = t.path().join("config");
    std::fs::write(&archivo, b"x").unwrap();
    // SAFETY: no other thread of the process reads the environment while the test runs.
    unsafe {
        std::env::set_var("XDG_CONFIG_HOME", &archivo);
        std::env::set_var("HOST_XDG_CONFIG_HOME", &archivo);
    }
    let e = autostart_linux::set(true).expect_err("no se puede escribir bajo un archivo");
    assert_eq!(e.kind(), "io", "{e}");
    assert!(e.to_string().contains("config"), "lleva la carpeta: {e}");
    // Disabling with nothing to delete does not fail.
    assert!(!autostart_linux::set(false).unwrap());
}
