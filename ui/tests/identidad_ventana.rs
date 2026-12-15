//! La ventana se anuncia al compositor con el mismo nombre que el
//! `.desktop` que se empaqueta: si no, GNOME, KDE y las barras no unen la
//! ventana con su acceso (icono genérico, sin agrupar).
//!
//! `app_id` vive en el binario y solo se ve con un compositor delante: desde
//! un test no se puede llamarla, y winit no deja leer el nombre que guarda
//! (`platform_specific` es privado). Así que se lee el texto de `main.rs`,
//! pero por su estructura y no por sus nombres: el gancho que se enchufa a la
//! ventana (una función o una clausura que la llama), la función a la que
//! apunta, que las llamadas a `with_name` de Wayland y de X11 reciben una
//! misma constante (dentro de la función o en el módulo) y no otro texto, y
//! el valor de esa constante. Se puede renombrar la función o la constante, o
//! moverla, sin romper nada. Lo que no se prueba es qué hace winit con el
//! nombre (se midió con `swaymsg -t get_tree` al arreglarlo).
//!
//! Lo mismo pasa con el arranque con `--background`: la decisión de ocultar
//! la ventana está en línea en `main` y no se puede llamar desde un test.
//! Se lee su condición y se exige que contenga las tres cosas que importan
//! (`--background`, que no haya asistente de primer arranque y que haya
//! bandeja en el sistema), unidas con `&&`, y que si no se cumple la ventana
//! se muestre. Solo se comprueba que están, no que estén bien escritas.
//! Extraer `start_hidden(background, first_run, tray)` sería un cambio de
//! producción y ahí sí se podría probar la tabla entera.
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

/// El texto donde se pasa el id a winit: la función que se engancha como
/// gancho de atributos de la ventana (su nombre es lo último de la ruta que
/// recibe `with_winit_window_attributes_hook`: `app_id`, `crate::app_id`...),
/// de `fn` al final del fichero. Si el gancho es una clausura, la función a la
/// que llama (`|a| app_id(a)`), o la propia clausura si el `with_name` está
/// dentro de ella.
fn cuerpo_del_gancho(main: &str) -> &str {
    let gancho = ".with_winit_window_attributes_hook(";
    let i = main
        .find(gancho)
        .expect("el selector de backend no pone ningún gancho de atributos de ventana");
    let arg = argumentos(main, i + gancho.len()).trim();
    let cuerpo_clausura = arg
        .strip_prefix("move")
        .unwrap_or(arg)
        .trim_start()
        .strip_prefix('|')
        .and_then(|r| r.split_once('|'))
        .map(|(_, cuerpo)| cuerpo);
    let nombre = match cuerpo_clausura {
        // `with_name` dentro de la clausura: ella es el cuerpo.
        Some(_) if arg.contains("with_name(") => return arg,
        Some(cuerpo) => {
            let llamada = cuerpo
                .split_once('(')
                .unwrap_or_else(|| panic!("la clausura del gancho «{arg}» no llama a nada"))
                .0;
            llamada
                .rsplit("::")
                .next()
                .unwrap()
                .trim_start_matches(['{', ' ', '\n'])
                .trim()
        }
        None => arg.rsplit("::").next().unwrap().trim(),
    };
    assert!(
        !nombre.is_empty() && nombre.chars().all(|c| c.is_alphanumeric() || c == '_'),
        "el gancho «{arg}» no es una función con nombre ni una clausura que la llame"
    );
    let decl = format!("fn {nombre}");
    let f = main
        .find(&decl)
        .unwrap_or_else(|| panic!("no hay `{decl}` en main.rs"));
    &main[f..]
}

/// El nombre que `main.rs` da a la ventana: lo que reciben las llamadas a
/// `with_name` (Wayland y X11) de la función del gancho, sea cual sea el
/// nombre de la función y de la constante, y esté la constante dentro de la
/// función o en el módulo (la busca en todo `main.rs`). Devuelve el id.
fn id_de_main() -> String {
    let main = main_rs();
    let cuerpo = cuerpo_del_gancho(&main);
    let fin_fn = cuerpo.find("\n}\n").unwrap_or(cuerpo.len());
    let cuerpo = &cuerpo[..fin_fn];

    // Cada `with_name` recibe el mismo id (una constante o un texto), nunca
    // otro: un `"shard"` suelto dejaría la clase de X11 o el app_id de
    // Wayland sin el id. En `with_name(attrs, a, b)` el id es `a` y `b`; en
    // `attrs.with_name(a, b)`, igual.
    let mut id_expr: Option<String> = None;
    let mut llamadas = 0;
    for (i, _) in cuerpo.match_indices("with_name(") {
        llamadas += 1;
        let de_metodo = cuerpo[..i].ends_with('.');
        let todos: Vec<&str> = argumentos(cuerpo, i + "with_name(".len())
            .split(',')
            .map(str::trim)
            .collect();
        let args = &todos[usize::from(!de_metodo)..];
        let primero = *args
            .first()
            .unwrap_or_else(|| panic!("with_name({todos:?}) sin nombre"));
        let esperado = id_expr.get_or_insert_with(|| primero.to_owned());
        assert!(
            !esperado.is_empty() && esperado != "\"\"",
            "with_name({todos:?}) no recibe el id como nombre"
        );
        assert_eq!(
            primero,
            esperado.as_str(),
            "with_name({todos:?}) no recibe {esperado} (el id) como nombre"
        );
        for a in &args[1..] {
            assert!(
                *a == esperado || *a == "\"\"",
                "with_name({todos:?}) recibe «{a}» en vez del id"
            );
        }
    }
    assert!(
        llamadas >= 2,
        "hacen falta with_name de Wayland y de X11, hay {llamadas}"
    );
    let id_expr = id_expr.unwrap();
    let id = match id_expr.strip_prefix('"') {
        Some(literal) => literal.trim_end_matches('"').to_owned(),
        None => {
            let decl = format!("const {id_expr}:");
            let ini = main
                .find(&decl)
                .unwrap_or_else(|| panic!("no hay `{decl}` en main.rs"));
            let tras_igual = main[ini..]
                .split_once("= \"")
                .unwrap_or_else(|| panic!("`{decl}` no es un texto"))
                .1;
            tras_igual.split('"').next().unwrap().to_owned()
        }
    };

    // Y no hay más textos que el id (y el vacío de Wayland) en la función.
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

/// La condición con la que `main` oculta la ventana al arrancar con
/// `--background` y lo que sigue al bloque (el `else`). Si la condición es un
/// nombre, se toma lo que se le asigna con `let`.
fn arranque_oculto() -> (String, String) {
    let main = main_rs();
    let llamada = main
        .find(".to_background()")
        .expect("main ya no oculta la ventana al arrancar");
    let antes = &main[..llamada];
    let si = antes
        .rfind("if ")
        .expect("`to_background` ya no está dentro de un `if`");
    let llave = antes[si..].find('{').expect("`if` sin bloque") + si;
    let mut condicion = antes[si + "if ".len()..llave].trim().to_owned();
    if condicion.chars().all(|c| c.is_alphanumeric() || c == '_') {
        let decl = format!("let {condicion} =");
        let l = main
            .find(&decl)
            .unwrap_or_else(|| panic!("no se sabe qué es `{condicion}`"));
        condicion = main[l + decl.len()..]
            .split(';')
            .next()
            .unwrap()
            .trim()
            .to_owned();
    }
    let condicion = condicion.split_whitespace().collect::<Vec<_>>().join(" ");
    // Lo que va entre el cierre del bloque del `if` y el siguiente `}`.
    let resto = &main[llamada..];
    let cierre = resto.find('}').expect("bloque sin cerrar");
    let tras = resto[cierre + 1..].trim_start();
    let otro = tras
        .strip_prefix("else")
        .map(|e| e.split("stamp!").next().unwrap().to_owned())
        .unwrap_or_default();
    (condicion, otro)
}

#[test]
fn con_background_se_oculta_solo_con_bandeja_y_sin_asistente() {
    let (condicion, otro) = arranque_oculto();
    assert!(
        condicion.contains(".background"),
        "la condición «{condicion}» no mira `--background`: la ventana arrancaría oculta siempre"
    );
    assert!(
        condicion.contains("!first_run"),
        "la condición «{condicion}» no excluye el asistente de primer arranque: no se vería"
    );
    assert!(
        condicion.contains("tray_host_available()"),
        "la condición «{condicion}» no exige bandeja en el sistema: sin ella no habría cómo volver"
    );
    assert!(
        !condicion.contains("||"),
        "la condición «{condicion}» une con `||`: basta una para ocultar"
    );
    assert!(
        otro.contains(".show()"),
        "si no se oculta, la ventana tiene que mostrarse: «{otro}»"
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
