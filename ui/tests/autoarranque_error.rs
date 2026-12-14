//! Autoarranque de Linux: si el disco falla, `set` da `Error::Io` con la
//! carpeta y no un `InvalidInput` (la UI dice si es permiso, disco lleno…).
//!
//! Es el único `#[test]` del archivo (toca variables de entorno del proceso y
//! no corre en paralelo con nada que las lea).
#![cfg(target_os = "linux")]

use shard_ui::autostart_linux;

#[test]
fn si_falla_el_disco_el_autoarranque_dice_io() {
    let t = tempfile::tempdir().unwrap();
    // Un archivo donde debería ir la carpeta: no se puede crear nada debajo.
    let archivo = t.path().join("config");
    std::fs::write(&archivo, b"x").unwrap();
    // SAFETY: ningún otro hilo del proceso lee el entorno mientras corre el test.
    unsafe {
        std::env::set_var("XDG_CONFIG_HOME", &archivo);
        std::env::set_var("HOST_XDG_CONFIG_HOME", &archivo);
    }
    let e = autostart_linux::set(true).expect_err("no se puede escribir bajo un archivo");
    assert_eq!(e.kind(), "io", "{e}");
    assert!(e.to_string().contains("config"), "lleva la carpeta: {e}");
    // Desactivar sin nada que borrar no falla.
    assert!(!autostart_linux::set(false).unwrap());
}
