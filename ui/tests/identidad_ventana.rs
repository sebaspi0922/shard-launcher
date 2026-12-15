//! La ventana se anuncia al compositor con el mismo nombre que el
//! `.desktop` que se empaqueta: si no, GNOME, KDE y las barras no unen la
//! ventana con su acceso (icono genérico, sin agrupar).
//!
//! `app_id` vive en el binario y solo se ve con un compositor delante, así
//! que aquí se comprueba lo que sí se puede: que el nombre que pone
//! `main.rs` es el del `.desktop`, el del icono y el del autoarranque, y que
//! el gancho que lo pone sigue enchufado. Lo que no se prueba es qué hace
//! winit con él (se midió con `swaymsg -t get_tree` al arreglarlo).
//!
//! El `.desktop` del AppImage sale de `tools/release/linux.sh` (no de `app/`,
//! que desaparece en el plan F7).

use std::path::Path;

/// El nombre que `main.rs` da a la ventana (constante local de `app_id`).
fn id_de_main() -> String {
    let main = include_str!("../src/main.rs");
    let resto = main
        .split("const ID: &str = \"")
        .nth(1)
        .expect("main.rs ya no declara el id de la ventana");
    resto.split('"').next().unwrap().to_owned()
}

/// El script de release, con finales de línea normalizados.
fn linux_sh() -> String {
    let ruta = Path::new(env!("CARGO_MANIFEST_DIR")).join("../tools/release/linux.sh");
    std::fs::read_to_string(&ruta)
        .unwrap_or_else(|e| panic!("{}: {e}", ruta.display()))
        .replace("\r\n", "\n")
}

#[test]
fn el_id_es_un_nombre_de_aplicacion_valido() {
    let id = id_de_main();
    let tramos: Vec<&str> = id.split('.').collect();
    assert!(tramos.len() >= 3, "«{id}» no es un nombre tipo DNS inverso");
    for t in tramos {
        assert!(
            !t.is_empty() && !t.starts_with(|c: char| c.is_ascii_digit()),
            "tramo «{t}» de «{id}»"
        );
        assert!(
            t.chars().all(|c| c.is_ascii_alphanumeric() || c == '_'),
            "tramo «{t}» de «{id}»"
        );
    }
}

#[test]
fn el_id_de_la_ventana_es_el_del_desktop_y_el_icono() {
    let id = id_de_main();
    let sh = linux_sh();
    // El `.desktop` del AppImage se llama como el id (Wayland lo une por el
    // nombre del archivo) y usa un icono con ese mismo nombre.
    assert!(
        sh.contains(&format!("cat > \"$app/{id}.desktop\"")),
        "linux.sh no escribe {id}.desktop"
    );
    assert!(
        sh.lines().any(|l| l == format!("Icon={id}")),
        "linux.sh no pone Icon={id}"
    );
    assert!(
        sh.contains(&format!("apps/{id}.png")),
        "linux.sh no instala el icono {id}.png"
    );
}

#[test]
fn la_ventana_se_crea_con_ese_id() {
    // Sin este gancho winit no pone app_id y en X11 la clase es «shard-ui».
    let main = include_str!("../src/main.rs");
    assert!(
        main.contains(".with_winit_window_attributes_hook(app_id)"),
        "el selector de backend no usa app_id"
    );
}

/// El autoarranque (`~/.config/autostart/Shard.desktop`) usa el mismo icono.
#[cfg(target_os = "linux")]
#[test]
fn el_autoarranque_usa_el_mismo_icono() {
    let id = id_de_main();
    let d = shard_ui::autostart_linux::desktop_entry("shard-ui --background");
    assert!(d.lines().any(|l| l == format!("Icon={id}")), "{d}");
}
