//! The window announces itself to the compositor with the same name as the packaged
//! `.desktop`: otherwise GNOME, KDE and the bars do not join the window with its launcher
//! (generic icon, not grouped).
//!
//! This is PARTIAL and provisional coverage. `app_id` lives in the binary and is only seen
//! with a compositor in front: it cannot be called from a test, and winit does not let you
//! read the name it stores (`platform_specific` is private). What is checked is the
//! consistency between files: the id that the code carries as text (it is looked up among
//! the texts shaped like a reverse domain name in `main.rs` and `window.rs`, without
//! depending on what the constant is called or where it is) is that of the `.desktop` in
//! `tools/release/linux.sh`, that of its icon and that of the autostart.
//!
//! It is NOT tested, on purpose:
//!
//! - that this text reaches winit: neither that the window carries an attributes hook, nor
//!   that the Wayland `with_name` value is chained with the X11 one, nor that they are under
//!   `cfg(target_os = "linux")`. Reading that from the text broke on refactors that keep the
//!   behavior (and did not catch discarding the result of one of the two calls). What winit
//!   does with the name was measured by hand with `swaymsg -t get_tree` when fixing it. The id
//!   already lives in `shard_ui::window::APP_ID`, which `propiedades_arranque.rs` compares
//!   with the macOS `Info.plist`.
//! - the decision to start hidden with `--background` (only with a tray and without the
//!   first-start wizard): it is decided by `shard_ui::window::start_hidden` and covered by
//!   `propiedades_arranque.rs`. What the tray really does (`Shell::to_background`) is in
//!   `propiedades_bandeja.rs`.
//!
//! The AppImage `.desktop` comes from `tools/release/linux.sh` (not from `app/`, which
//! disappears in plan F7).

use std::path::Path;

/// The release script, with normalized line endings.
fn linux_sh() -> String {
    let ruta = Path::new(env!("CARGO_MANIFEST_DIR")).join("../tools/release/linux.sh");
    std::fs::read_to_string(&ruta)
        .unwrap_or_else(|e| panic!("{}: {e}", ruta.display()))
        .replace("\r\n", "\n")
}

/// The quoted strings shaped like a reverse domain name (`a.b.c`, the first one lowercase)
/// in a source file, without looking at the comments.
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

/// The id of the `.desktop` that `linux.sh` packages.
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

/// The id with which the code announces the window: the text in `main.rs` or `window.rs`
/// that is the packaged `.desktop`'s. It fails if none is (the id was changed on one side
/// and not the other).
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
    // The AppImage `.desktop` is named like the id (Wayland joins it by the file name) and uses
    // an icon with that same name.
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

/// The autostart (`~/.config/autostart/Shard.desktop`) uses the same icon.
#[cfg(target_os = "linux")]
#[test]
fn el_autoarranque_usa_el_mismo_icono() {
    let id = id_de_main();
    let d = shard_ui::autostart_linux::desktop_entry("shard-ui --background");
    assert!(d.lines().any(|l| l == format!("Icon={id}")), "{d}");
}
