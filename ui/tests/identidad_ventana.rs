//! La ventana se anuncia al compositor con el mismo nombre que el
//! `.desktop` que se empaqueta: si no, GNOME, KDE y las barras no unen la
//! ventana con su acceso (icono genérico, sin agrupar).
//!
//! `app_id` vive en el binario y solo se ve con un compositor delante: desde
//! un test no se puede llamarla, y winit no deja leer el nombre que guarda
//! (`platform_specific` es privado). Así que se lee el texto de `main.rs`,
//! pero por su estructura y no por sus nombres: el gancho que se enchufa a la
//! ventana, la función a la que apunta, la constante de texto que tiene y que
//! `with_name` de Wayland y de X11 reciben esa constante y no otro texto. Se
//! puede renombrar la función o la constante sin romper nada. Lo que no se
//! prueba es qué hace winit con el nombre (se midió con `swaymsg -t get_tree`
//! al arreglarlo).
//!
//! El `.desktop` del AppImage sale de `tools/release/linux.sh` (no de `app/`,
//! que desaparece en el plan F7).

use std::path::Path;

/// `main.rs`, con finales de línea normalizados.
fn main_rs() -> String {
    include_str!("../src/main.rs").replace("\r\n", "\n")
}

/// Lo que va entre los paréntesis que abren en `desde` (que apunta justo
/// tras el `(`), sin entrar en cadenas ni en paréntesis anidados.
fn argumentos(texto: &str, desde: usize) -> &str {
    let mut prof = 1;
    let mut en_cadena = false;
    for (i, c) in texto[desde..].char_indices() {
        match c {
            '"' => en_cadena = !en_cadena,
            '(' if !en_cadena => prof += 1,
            ')' if !en_cadena => {
                prof -= 1;
                if prof == 0 {
                    return &texto[desde..desde + i];
                }
            }
            _ => {}
        }
    }
    panic!("paréntesis sin cerrar");
}

/// La función que se engancha como gancho de atributos de la ventana: su
/// nombre es lo último de la ruta que recibe `with_winit_window_attributes_hook`
/// (`app_id`, `crate::app_id`...) y devuelve su texto, de `fn` al final del
/// fichero.
fn funcion_del_gancho(main: &str) -> &str {
    let gancho = ".with_winit_window_attributes_hook(";
    let i = main
        .find(gancho)
        .expect("el selector de backend no pone ningún gancho de atributos de ventana");
    let arg = argumentos(main, i + gancho.len()).trim();
    let nombre = arg.rsplit("::").next().unwrap().trim();
    assert!(
        !nombre.is_empty() && nombre.chars().all(|c| c.is_alphanumeric() || c == '_'),
        "el gancho «{arg}» no es una función con nombre"
    );
    let decl = format!("fn {nombre}");
    let f = main
        .find(&decl)
        .unwrap_or_else(|| panic!("no hay `{decl}` en main.rs"));
    &main[f..]
}

/// El nombre que `main.rs` da a la ventana: la constante de texto de la
/// función del gancho y las llamadas a `with_name` (Wayland y X11) con las
/// que se la pasa a winit, sea cual sea el nombre de la función y de la
/// constante. Devuelve el id.
fn id_de_main() -> String {
    let main = main_rs();
    let cuerpo = funcion_del_gancho(&main);
    let ini = cuerpo
        .find("const ")
        .expect("la función del gancho ya no declara el id de la ventana");
    let decl = &cuerpo[ini + "const ".len()..];
    let nombre = decl.split(':').next().unwrap().trim().to_owned();
    let tras_igual = decl.split_once("= \"").expect("el id no es un texto").1;
    let id = tras_igual.split('"').next().unwrap().to_owned();

    // Cada `with_name` recibe la constante, nunca otro texto: un `"shard"`
    // suelto dejaría la clase de X11 o el app_id de Wayland sin el id.
    let fin_fn = cuerpo.find("\n}\n").unwrap_or(cuerpo.len());
    let cuerpo = &cuerpo[..fin_fn];
    let mut llamadas = 0;
    for (i, _) in cuerpo.match_indices("with_name(") {
        llamadas += 1;
        let args: Vec<&str> = argumentos(cuerpo, i + "with_name(".len())
            .split(',')
            .map(str::trim)
            .collect();
        assert_eq!(
            args.get(1).copied(),
            Some(nombre.as_str()),
            "with_name({args:?}) no recibe {nombre} (el id) como nombre"
        );
        for a in &args[2..] {
            assert!(
                *a == nombre || *a == "\"\"",
                "with_name({args:?}) recibe «{a}» en vez del id"
            );
        }
    }
    assert!(
        llamadas >= 2,
        "hacen falta with_name de Wayland y de X11, hay {llamadas}"
    );
    // Y no hay más textos que el id (y el vacío de Wayland).
    let sin_atributos: String = cuerpo
        .lines()
        .filter(|l| !l.trim_start().starts_with("#["))
        .collect::<Vec<_>>()
        .join("\n");
    for (i, t) in sin_atributos.split('"').enumerate() {
        if i % 2 == 1 {
            assert!(
                t.is_empty() || t == id,
                "texto suelto «{t}» en la función del gancho"
            );
        }
    }
    id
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
    // `id_de_main` ya exige el gancho, su función y que `with_name` reciba el
    // id en las dos plataformas.
    let _ = id_de_main();
}

/// El autoarranque (`~/.config/autostart/Shard.desktop`) usa el mismo icono.
#[cfg(target_os = "linux")]
#[test]
fn el_autoarranque_usa_el_mismo_icono() {
    let id = id_de_main();
    let d = shard_ui::autostart_linux::desktop_entry("shard-ui --background");
    assert!(d.lines().any(|l| l == format!("Icon={id}")), "{d}");
}
