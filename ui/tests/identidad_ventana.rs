//! La ventana se anuncia al compositor con el mismo nombre que el
//! `.desktop` que se empaqueta: si no, GNOME, KDE y las barras no unen la
//! ventana con su acceso (icono genérico, sin agrupar).
//!
//! Esto es una cobertura PARCIAL y provisional. `app_id` vive en el binario y
//! solo se ve con un compositor delante: desde un test no se puede llamar, y
//! winit no deja leer el nombre que guarda (`platform_specific` es privado).
//! Lo que se comprueba es la coherencia entre archivos: el id que el código
//! lleva como texto (se busca entre los textos con forma de nombre de
//! dominio al revés de `main.rs` y `window.rs`, sin depender de cómo se llame
//! la constante ni de dónde esté) es el del `.desktop` de
//! `tools/release/linux.sh`, el de su icono y el del autoarranque.
//!
//! NO se prueba, a propósito:
//!
//! - que ese texto llegue a winit: ni que la ventana lleve un gancho de
//!   atributos, ni que el valor de `with_name` de Wayland se encadene con el
//!   de X11, ni que estén bajo `cfg(target_os = "linux")`. Leer eso del texto
//!   rompía con refactores que conservan el comportamiento (y no atrapaba
//!   tirar el resultado de una de las dos llamadas). Qué hace winit con el
//!   nombre se midió a mano con `swaymsg -t get_tree` al arreglarlo. El id
//!   ya vive en `shard_ui::window::APP_ID`, que `propiedades_arranque.rs`
//!   compara con el `Info.plist` de macOS.
//! - la decisión de arrancar oculto con `--background` (solo con bandeja y
//!   sin asistente de primer arranque): la decide
//!   `shard_ui::window::start_hidden` y la cubre `propiedades_arranque.rs`.
//!   Qué hace la bandeja de verdad (`Shell::to_background`) está en
//!   `propiedades_bandeja.rs`.
//!
//! El `.desktop` del AppImage sale de `tools/release/linux.sh` (no de `app/`,
//! que desaparece en el plan F7).

use std::path::Path;

/// El script de release, con finales de línea normalizados.
fn linux_sh() -> String {
    let ruta = Path::new(env!("CARGO_MANIFEST_DIR")).join("../tools/release/linux.sh");
    std::fs::read_to_string(&ruta)
        .unwrap_or_else(|e| panic!("{}: {e}", ruta.display()))
        .replace("\r\n", "\n")
}

/// Los textos entre comillas con forma de nombre de dominio al revés
/// (`a.b.c`, el primero en minúsculas) de un código fuente, sin mirar los
/// comentarios.
fn nombres_de_dominio(fuente: &str) -> Vec<String> {
    let mut v = Vec::new();
    for linea in fuente.lines().filter(|l| !l.trim_start().starts_with("//")) {
        for (i, t) in linea.split('"').enumerate() {
            let tramos: Vec<&str> = t.split('.').collect();
            let valido = |s: &&str| {
                !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
            };
            if i % 2 == 1
                && tramos.len() >= 3
                && tramos.iter().all(valido)
                && tramos[0].starts_with(|c: char| c.is_ascii_lowercase())
            {
                v.push(t.to_owned());
            }
        }
    }
    v
}

/// El id del `.desktop` que empaqueta `linux.sh`.
fn id_del_empaquetado() -> String {
    let sh = linux_sh();
    let tras = sh
        .split_once("cat > \"$app/")
        .expect("linux.sh no escribe ningún .desktop en $app")
        .1;
    tras.split_once(".desktop\"")
        .expect("el .desktop de linux.sh no termina en .desktop")
        .0
        .to_owned()
}

/// El id con el que el código anuncia la ventana: el texto de `main.rs` o
/// `window.rs` que es el del `.desktop` empaquetado. Falla si ninguno lo es
/// (se cambió el id de un lado y no del otro).
fn id_de_main() -> String {
    let id = id_del_empaquetado();
    let main = include_str!("../src/main.rs").replace("\r\n", "\n");
    let window = include_str!("../src/window.rs").replace("\r\n", "\n");
    let mut textos = nombres_de_dominio(&main);
    textos.extend(nombres_de_dominio(&window));
    assert!(
        textos.contains(&id),
        "el código no lleva «{id}» (el del .desktop de linux.sh) como id de la ventana; textos con forma de id: {textos:?}"
    );
    id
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

/// El autoarranque (`~/.config/autostart/Shard.desktop`) usa el mismo icono.
#[cfg(target_os = "linux")]
#[test]
fn el_autoarranque_usa_el_mismo_icono() {
    let id = id_de_main();
    let d = shard_ui::autostart_linux::desktop_entry("shard-ui --background");
    assert!(d.lines().any(|l| l == format!("Icon={id}")), "{d}");
}
