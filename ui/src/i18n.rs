//! Idioma de la UI. Los textos de Slint van con `@tr` y catálogos generados
//! desde los ARB (build.rs); aquí solo se elige el idioma y se leen las pocas
//! cadenas que hace falta tener en Rust (búsqueda, errores).

use std::collections::HashMap;
use std::sync::OnceLock;

/// Idiomas con traducción. El primero es el de reserva (como `app.dart`).
pub const LANGS: [&str; 2] = ["es", "en"];

/// `es` o `en` a partir del ajuste del núcleo o del idioma del sistema.
pub fn resolve(setting: Option<&str>, system: Option<&str>) -> &'static str {
    let pick = |s: &str| {
        let code = s
            .split(['_', '.', '-', '@'])
            .next()
            .unwrap_or("")
            .to_ascii_lowercase();
        LANGS.iter().copied().find(|l| *l == code)
    };
    setting
        .and_then(pick)
        .or_else(|| system.and_then(pick))
        .unwrap_or(LANGS[0])
}

/// Idioma del sistema según las variables POSIX (en Windows/macOS, `LANG`
/// suele no estar: queda el de reserva hasta la fase de plataforma).
pub fn system_locale() -> Option<String> {
    ["LC_ALL", "LC_MESSAGES", "LANG"]
        .iter()
        .find_map(|v| std::env::var(v).ok().filter(|s| !s.is_empty()))
}

/// Cambia el idioma de todos los `@tr` de la UI.
pub fn select(lang: &str) {
    if let Err(e) = slint::select_bundled_translation(lang) {
        tracing::warn!(lang, error = %e, "no se pudo elegir el idioma");
    }
}

fn table(lang: &str) -> &'static HashMap<String, String> {
    static ES: OnceLock<HashMap<String, String>> = OnceLock::new();
    static EN: OnceLock<HashMap<String, String>> = OnceLock::new();
    let (cell, src) = match lang {
        "en" => (&EN, include_str!("../i18n/app_en.arb")),
        _ => (&ES, include_str!("../i18n/app_es.arb")),
    };
    cell.get_or_init(|| {
        crate::arb::parse_arb(src)
            .unwrap_or_default()
            .into_iter()
            .collect()
    })
}

/// Texto simple (sin argumentos ni plurales) de una clave del ARB.
pub fn text(lang: &str, key: &str) -> String {
    table(lang)
        .get(key)
        .cloned()
        .unwrap_or_else(|| key.to_owned())
}

/// Separador decimal del idioma (`NumberFormat` de intl).
pub fn decimal(lang: &str) -> &'static str {
    if lang == "es" { "," } else { "." }
}

/// Meses abreviados de `DateFormat.yMMMd` (es y en).
pub const MONTHS_ES: [&str; 12] = [
    "ene", "feb", "mar", "abr", "may", "jun", "jul", "ago", "sept", "oct", "nov", "dic",
];
pub const MONTHS_EN: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];

/// (año, mes 1–12, día) del día `days` contado desde 1970-01-01 (algoritmo
/// `civil_from_days` de H. Hinnant).
pub fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (yoe + era * 400 + i64::from(m <= 2), m, d)
}

/// `formatBytes`: «512 B», «12 KB», «2,8 MB», «1,5 GB» (un decimal como
/// mucho, con el separador del idioma).
pub fn format_bytes(lang: &str, bytes: u64) -> String {
    let b = bytes as f64;
    let one = |v: f64| {
        let t = (v * 10.0).round() / 10.0;
        let s = if t.fract() == 0.0 {
            format!("{}", t as u64)
        } else {
            format!("{t:.1}")
        };
        s.replace('.', decimal(lang))
    };
    if b < 1024.0 {
        format!("{bytes} B")
    } else if b < 1024.0 * 1024.0 {
        format!("{} KB", (b / 1024.0).round() as u64)
    } else if b < 1024.0 * 1024.0 * 1024.0 {
        format!("{} MB", one(b / (1024.0 * 1024.0)))
    } else {
        format!("{} GB", one(b / (1024.0 * 1024.0 * 1024.0)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tamanos_como_format_bytes() {
        const MB: u64 = 1024 * 1024;
        const GB: u64 = 1024 * MB;
        assert_eq!(format_bytes("es", 0), "0 B");
        assert_eq!(format_bytes("es", 512), "512 B");
        assert_eq!(format_bytes("es", 12_400), "12 KB");
        assert_eq!(format_bytes("es", 1536), "2 KB");
        assert_eq!(format_bytes("es", 410_000), "400 KB");
        assert_eq!(format_bytes("es", 870 * MB), "870 MB");
        assert_eq!(format_bytes("es", 1_200_000), "1,1 MB");
        assert_eq!(format_bytes("en", 1_200_000), "1.1 MB");
        assert_eq!(format_bytes("es", 2_900_000), "2,8 MB");
        assert_eq!(format_bytes("en", 2_900_000), "2.8 MB");
        // '0.#': sin decimal si es redondo.
        assert_eq!(format_bytes("es", 1_080_000), "1 MB");
        assert_eq!(format_bytes("es", 2 * MB), "2 MB");
        assert_eq!(format_bytes("es", 1240 * MB), "1,2 GB");
        assert_eq!(format_bytes("en", 1240 * MB), "1.2 GB");
        assert_eq!(format_bytes("es", 3 * GB / 2), "1,5 GB");
        assert_eq!(format_bytes("es", GB), "1 GB");
        // Límites: el redondeo no cambia de unidad.
        assert_eq!(format_bytes("es", 1023), "1023 B");
        assert_eq!(format_bytes("es", 1024), "1 KB");
        assert_eq!(format_bytes("es", MB - 1), "1024 KB");
        assert_eq!(format_bytes("es", MB), "1 MB");
        assert_eq!(format_bytes("es", GB - 1), "1024 MB");
        assert_eq!(format_bytes("es", 1023 * MB + MB / 10 * 9), "1023,9 MB");
        assert_eq!(format_bytes("en", 1023 * MB + MB / 10 * 9), "1023.9 MB");
    }

    #[test]
    fn dias_a_fecha_civil() {
        assert_eq!(civil_from_days(0), (1970, 1, 1));
        assert_eq!(civil_from_days(-1), (1969, 12, 31));
        assert_eq!(civil_from_days(11_016), (2000, 2, 29));
        assert_eq!(civil_from_days(20_372), (2025, 10, 11));
    }

    #[test]
    fn idioma_del_ajuste_luego_sistema_luego_espanol() {
        assert_eq!(resolve(Some("en"), Some("es_ES.UTF-8")), "en");
        assert_eq!(resolve(None, Some("en_US.UTF-8")), "en");
        assert_eq!(resolve(None, Some("fr_FR.UTF-8")), "es");
        assert_eq!(resolve(Some("de"), None), "es");
        assert_eq!(resolve(None, None), "es");
    }

    /// `(archivo:línea, clave)` de cada `@tr("…")` de los .slint (las de
    /// plural aparecen dos veces con la misma clave).
    fn tr_keys() -> Vec<(String, String)> {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let mut files = Vec::new();
        slint_files(&root.join("slint"), &mut files);
        let mut out = Vec::new();
        for p in files {
            let src = std::fs::read_to_string(&p).unwrap();
            let shown = p
                .strip_prefix(root.parent().unwrap())
                .unwrap()
                .display()
                .to_string();
            for (i, _) in src.match_indices("@tr(\"") {
                let rest = &src[i + 5..];
                let key = &rest[..rest.find('"').unwrap()];
                let line = src[..i].matches('\n').count() + 1;
                out.push((format!("{shown}:{line}"), key.to_owned()));
            }
        }
        out
    }

    /// Por qué `key`, usada en `at`, no vale en `lang` (si no vale).
    /// `<clave>.zero` es el caso `=0` de un plural.
    fn falta(lang: &str, at: &str, key: &str) -> Option<String> {
        let base = key.strip_suffix(".zero").unwrap_or(key);
        match table(lang).get(base) {
            None => Some(format!("{at}: «{key}» no está en app_{lang}.arb")),
            Some(m) if key.ends_with(".zero") && !m.contains("=0{") => {
                Some(format!("{at}: «{base}» no tiene caso =0 en app_{lang}.arb"))
            }
            Some(_) => None,
        }
    }

    #[test]
    fn toda_clave_de_la_ui_existe_en_los_dos_arb() {
        let keys = tr_keys();
        assert!(
            keys.len() > 30,
            "solo {} claves: ¿cambió la ruta?",
            keys.len()
        );
        let mut errs = Vec::new();
        for lang in LANGS {
            for (at, key) in &keys {
                errs.extend(falta(lang, at, key));
            }
        }
        sin_errores("claves de @tr que faltan", errs);
    }

    #[test]
    fn textos_de_rust() {
        assert_eq!(text("es", "loaderCustom"), "Personalizado");
        assert_eq!(text("en", "loaderCustom"), "Custom");
    }

    // --- Coherencia de los ARB y de quien los usa ---------------------------
    // Si falta una clave, la app no cae al español: enseña la clave. Por eso
    // los fallos de abajo dicen archivo:línea y clave.

    fn arb_src(lang: &str) -> &'static str {
        match lang {
            "en" => include_str!("../i18n/app_en.arb"),
            _ => include_str!("../i18n/app_es.arb"),
        }
    }

    fn arb(lang: &str) -> Vec<(String, String)> {
        crate::arb::parse_arb(arb_src(lang)).unwrap_or_else(|e| panic!("app_{lang}.arb: {e}"))
    }

    /// `ui/i18n/app_<lang>.arb:<línea>` de una clave.
    fn donde(lang: &str, key: &str) -> String {
        let pat = format!("\"{key}\":");
        let line = arb_src(lang)
            .lines()
            .position(|l| l.trim_start().starts_with(&pat))
            .map_or(0, |i| i + 1);
        format!("ui/i18n/app_{lang}.arb:{line}")
    }

    /// Falla con todos los problemas a la vez, uno por línea.
    fn sin_errores(what: &str, errs: Vec<String>) {
        assert!(
            errs.is_empty(),
            "{what} ({}):\n{}",
            errs.len(),
            errs.join("\n")
        );
    }

    #[test]
    fn los_dos_arb_tienen_las_mismas_claves_y_ninguna_vacia() {
        let mut errs = Vec::new();
        for (lang, other) in [("es", "en"), ("en", "es")] {
            let theirs = arb(other)
                .into_iter()
                .map(|(k, _)| k)
                .collect::<std::collections::HashSet<_>>();
            for (key, msg) in arb(lang) {
                if !theirs.contains(&key) {
                    errs.push(format!(
                        "{}: «{key}» no está en app_{other}.arb",
                        donde(lang, &key)
                    ));
                }
                if msg.trim().is_empty() {
                    errs.push(format!("{}: «{key}» está vacía", donde(lang, &key)));
                }
            }
        }
        sin_errores("claves de los ARB", errs);
    }

    #[test]
    fn argumentos_y_plurales_iguales_en_los_dos_arb() {
        let en: HashMap<_, _> = arb("en").into_iter().collect();
        let mut errs = Vec::new();
        for (key, es) in arb("es") {
            let Some(en) = en.get(&key) else { continue }; // lo cuenta el test de claves
            match (crate::arb::firma(&es), crate::arb::firma(en)) {
                (Ok(a), Ok(b)) if a == b => {}
                (Ok(a), Ok(b)) => errs.push(format!(
                    "{}: «{key}» no coincide con es ({})\n    es: {a:?}\n    en: {b:?}",
                    donde("en", &key),
                    donde("es", &key)
                )),
                (Err(e), _) => errs.push(format!("{}: «{key}»: {e}", donde("es", &key))),
                (_, Err(e)) => errs.push(format!("{}: «{key}»: {e}", donde("en", &key))),
            }
        }
        sin_errores("argumentos o plurales distintos", errs);
    }

    /// Claves con el mismo texto en es y en a propósito.
    const IGUALES_EN_ES: &[&str] = &[
        // Marcas y nombres propios.
        "accountMicrosoft",
        "settingsCurseforge",
        "firstRunRoxy",
        "styleSebaspi",
        "appearanceAurora",
        "loaderVanilla",
        "settingsJava",
        "editionJava",
        "editionBedrock",
        "editionHorizon",
        "kindAddon",
        "kindAddons",
        "bedrockFilterPacks",
        "doctorTitle",
        "firstRunFeatureDoctor",
        // Términos de Minecraft que en español se usan tal cual.
        "navSkins",
        "skinsTitle",
        "kindMod",
        "kindMods",
        "kindShader",
        "kindShaders",
        "kindDatapack",
        "kindDatapacks",
        "kindModpack",
        "kindModpacks",
        "modpackFiles",
        "sectionMods",
        "sectionShaderpacks",
        "createSnapshots",
        "createLoader",
        "filterLoader",
        "createHorizonBuild",
        "worldHardcore",
        "releaseBeta",
        "accountOffline",
        "logLevelInfo",
        "appearanceAccentAuto",
        // Palabras iguales en los dos idiomas.
        "isGeneral",
        "settingsGeneral",
        "isMemoryGlobal",
        "diffNormal",
        "modpackFromUrl",
        "skinsFromUrl",
        // Solo números y unidades.
        "playtimeHours",
        "playtimeMinutes",
        "playtimeHoursMinutes",
        "playtimeNone",
        "memoryGb",
        "backupKeepCount",
        "serverPing",
        "serverPlayersText",
    ];

    #[test]
    fn en_no_copia_el_texto_en_espanol() {
        let es: HashMap<_, _> = arb("es").into_iter().collect();
        let errs = arb("en")
            .into_iter()
            .filter(|(k, v)| es.get(k) == Some(v) && !IGUALES_EN_ES.contains(&k.as_str()))
            .map(|(k, v)| format!("{}: «{k}» = «{v}», igual que en es (tradúcelo o añádelo a IGUALES_EN_ES con su motivo)", donde("en", &k)))
            .collect();
        sin_errores("textos de en copiados de es", errs);
    }

    /// Archivos `.rs` de `ui/src` sin los datos de ejemplo.
    fn rust_sources(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
        for e in std::fs::read_dir(dir).unwrap() {
            let p = e.unwrap().path();
            if p.file_stem().is_some_and(|s| s == "fixtures") {
                continue;
            }
            if p.is_dir() {
                rust_sources(&p, out);
            } else if p.extension().is_some_and(|x| x == "rs") {
                out.push(p);
            }
        }
    }

    /// Llamada que recibe el literal: nombre de la función del `(` sin cerrar
    /// más cercano antes de él (`text` en `i18n::text(&s.lang(), "copied")`).
    fn callee(before: &str) -> &str {
        let mut depth = 0;
        for (i, c) in before.char_indices().rev() {
            match c {
                ')' => depth += 1,
                '(' if depth > 0 => depth -= 1,
                '(' => {
                    let name = &before[..i];
                    let start = name
                        .rfind(|c: char| !(c.is_alphanumeric() || c == '_'))
                        .map_or(0, |j| j + 1);
                    return &name[start..];
                }
                _ => {}
            }
        }
        ""
    }

    /// Literales con forma de clave del ARB en código Rust: `(línea, clave)`.
    /// Cuenta todo `"camelCase"` (con `.zero` opcional) y las claves de una
    /// palabra (`"copied"`) cuando van a `text`, `t`, `message` o `toast`.
    fn rust_keys(src: &str) -> Vec<(usize, String)> {
        let is_camel = |k: &str| {
            let k = k.strip_suffix(".zero").unwrap_or(k);
            k.starts_with(|c: char| c.is_ascii_lowercase())
                && k.chars().all(|c| c.is_ascii_alphanumeric())
                && k.chars().any(|c| c.is_ascii_uppercase())
        };
        let mut out = Vec::new();
        // El módulo de tests (siempre al final del archivo) usa claves de
        // mentira. Sin `\r`: en Windows git puede dejar los .rs con CRLF.
        let src = src.replace("\r\n", "\n");
        let code = src.split("#[cfg(test)]\nmod tests").next().unwrap();
        for (n, line) in code.lines().enumerate() {
            if line.trim_start().starts_with("//") {
                continue;
            }
            let mut rest = line;
            while let Some(i) = rest.find('"') {
                let after = &rest[i + 1..];
                let Some(j) = after.find('"') else { break };
                let lit = &after[..j];
                let word =
                    !lit.is_empty() && lit.chars().all(|c| c.is_ascii_alphanumeric() || c == '.');
                let before = &line[..line.len() - rest.len() + i];
                let single = lit.chars().all(|c| c.is_ascii_lowercase());
                if word
                    && (is_camel(lit)
                        || (single && matches!(callee(before), "text" | "t" | "message" | "toast")))
                {
                    out.push((n + 1, lit.to_owned()));
                }
                // Si no era un literal de una palabra, este `"` cerraba otro.
                rest = if word { &after[j + 1..] } else { after };
            }
        }
        out
    }

    #[test]
    fn toda_clave_de_rust_existe_en_los_dos_arb() {
        // Literales con forma de clave que no lo son.
        const NO_SON_CLAVES: [&str; 5] = [
            // Paquetes del sistema en el aviso de bibliotecas (libs_linux.rs).
            "libX11",
            "libXcursor",
            "libXcursor1",
            "libXi",
            "libXi6",
        ];
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let mut files = Vec::new();
        rust_sources(&root.join("src"), &mut files);
        let (mut errs, mut seen) = (Vec::new(), 0);
        for file in files {
            let src = std::fs::read_to_string(&file).unwrap();
            let shown = file
                .strip_prefix(root.parent().unwrap())
                .unwrap()
                .display()
                .to_string();
            for (line, key) in rust_keys(&src) {
                if NO_SON_CLAVES.contains(&key.as_str()) {
                    continue;
                }
                seen += 1;
                for lang in LANGS {
                    errs.extend(falta(lang, &format!("{shown}:{line}"), &key));
                }
            }
        }
        assert!(
            seen > 100,
            "solo {seen} claves desde Rust: ¿cambió la ruta o la forma de llamar?"
        );
        sin_errores("claves usadas desde Rust que faltan", errs);
    }

    #[test]
    fn rust_keys_reconoce_las_formas_de_uso() {
        let src = "let a = i18n::text(&s.shell.lang(), \"copied\");\n\
                   let b = t(\"settingsJava\"); let c = \"no es clave\";\n\
                   // \"comentarioIgnorado\"\n\
                   x.toast(\"saved\", false); let d = \"plain\"; let e = \"trashDaysLeft.zero\";\n\
                   #[cfg(test)]\nmod tests { \"claveDeMentira\" }";
        let keys: Vec<_> = rust_keys(src)
            .into_iter()
            .map(|(l, k)| format!("{l}:{k}"))
            .collect();
        assert_eq!(
            keys,
            [
                "1:copied",
                "2:settingsJava",
                "4:saved",
                "4:trashDaysLeft.zero"
            ]
        );
    }

    // --- Argumentos que pasa Rust a cada texto -----------------------------------

    /// Nombres que el código pasa a la clave que acaba en `after` (justo tras
    /// su literal): `("nombre", …)` de `fill(…, &[…])` y `.replace("{nombre}", …)`.
    /// Sigue la cadena (`text(…).replace(…)`) y el `fill(…)` que la envuelve; se
    /// para en `;` o en la clave siguiente.
    fn args_pasados(after: &str) -> Vec<String> {
        let mut end = after.len();
        let (mut depth, mut chars) = (0i32, after.char_indices().peekable());
        while let Some((i, c)) = chars.next() {
            match c {
                ';' => end = i,
                '"' => {
                    // Un literal: si es otra clave, aquí acaba el trozo.
                    let lit: String = chars
                        .by_ref()
                        .map(|(_, c)| c)
                        .take_while(|c| *c != '"')
                        .collect();
                    if lit.starts_with(|c: char| c.is_ascii_lowercase())
                        && lit.chars().any(|c| c.is_ascii_uppercase())
                        && lit.chars().all(char::is_alphanumeric)
                    {
                        end = i;
                    }
                }
                '(' | '[' | '{' => depth += 1,
                ')' | ']' | '}' => {
                    depth -= 1;
                    let next = chars.clone().map(|(_, c)| c).find(|c| !c.is_whitespace());
                    if depth < -1 || (depth == -1 && !matches!(next, Some('.' | ','))) {
                        end = i;
                    }
                }
                _ => {}
            }
            if end != after.len() {
                break;
            }
        }
        let span = &after[..end];
        let mut out = Vec::new();
        // Las tuplas `("nombre", …)` cuentan solo dentro de `&[…]`: antes de
        // eso son las del `match` de al lado.
        let lista = span.find("&[").unwrap_or(span.len());
        for (i, _) in span.match_indices("(\"").filter(|(i, _)| *i > lista) {
            let rest = &span[i + 2..];
            if let Some(j) = rest.find("\",")
                && rest[..j].chars().all(|c| c.is_ascii_alphanumeric())
                && j > 0
            {
                out.push(rest[..j].to_owned());
            }
        }
        for (i, _) in span.match_indices("replace(\"{") {
            let rest = &span[i + 10..];
            if let Some(j) = rest.find("}\"") {
                out.push(rest[..j].to_owned());
            }
        }
        out
    }

    #[test]
    fn args_pasados_reconoce_las_formas_de_uso() {
        assert_eq!(
            args_pasados("), &[(\"code\", &c.to_string())]);\nlet x = 1;"),
            ["code"]
        );
        assert_eq!(
            args_pasados(").replace(\"{a}\", x).replace(\"{b}\", y);\nz(\"{c}\")"),
            ["a", "b"]
        );
        assert_eq!(args_pasados("), &[(\"n\", &v)]), other: 1,"), ["n"]);
        // Las tuplas de un `match` de al lado no son argumentos.
        assert_eq!(
            args_pasados(",\n(\"network\", \"dns\") => \"errNetDns\","),
            Vec::<String>::new()
        );
        assert_eq!(
            args_pasados("), x: text(l, \"otraClave\").replace(\"{ajeno}\", y)"),
            Vec::<String>::new()
        );
    }

    /// Argumentos que `src` pasa a un texto y que ese texto no tiene, en
    /// `(líneas con argumentos, errores)`.
    fn argumentos_de_mas(
        src: &str,
        shown: &str,
        tablas: &[(&str, HashMap<String, String>)],
    ) -> (usize, Vec<String>) {
        let src = src.replace("\r\n", "\n");
        let code = src.split("#[cfg(test)]\nmod tests").next().unwrap();
        let (mut errs, mut con_args, mut offset) = (Vec::new(), 0, 0);
        for (n, line) in code.lines().enumerate() {
            let start = offset;
            offset += line.len() + 1;
            if line.trim_start().starts_with("//") {
                continue;
            }
            for (i, _) in line.match_indices('"') {
                // Solo si este `"` abre el literal (y no lo cierra).
                if line[..i].matches('"').count() % 2 == 1 {
                    continue;
                }
                let after = &code[start + i + 1..];
                let Some(j) = after.find('"') else { continue };
                let key = &after[..j];
                if !(key.starts_with(|c: char| c.is_ascii_lowercase())
                    && key.chars().any(|c| c.is_ascii_uppercase())
                    && key.chars().all(char::is_alphanumeric))
                {
                    continue;
                }
                let args = args_pasados(&after[j + 1..]);
                con_args += args.len().min(1);
                for (lang, t) in tablas {
                    let Some(msg) = t.get(key) else { continue }; // lo cuenta otro test
                    let f = crate::arb::firma(msg).unwrap();
                    let conoce = |a: &String| {
                        f.args.contains(a)
                            || f.plurales
                                .iter()
                                .any(|(v, casos)| v == a || casos.values().any(|s| s.contains(a)))
                    };
                    for a in args.iter().filter(|a| !conoce(a)) {
                        errs.push(format!("{shown}:{}: «{key}» recibe «{a}» y app_{lang}.arb ({}) no lo tiene: {msg}", n + 1, donde(lang, key)));
                    }
                }
            }
        }
        (con_args, errs)
    }

    fn tablas() -> Vec<(&'static str, HashMap<String, String>)> {
        LANGS
            .iter()
            .map(|l| (*l, arb(l).into_iter().collect()))
            .collect()
    }

    #[test]
    fn argumentos_de_mas_encuentra_un_marcador_que_no_existe() {
        // `createDone` lleva `{name}`; con `{nombre}` la pantalla enseñaría «{name}».
        let mal = "x.toast(&fill(i18n::text(l, \"createDone\"), &[(\"nombre\", &n)]));\n";
        let bien = "x.toast(&fill(i18n::text(l, \"createDone\"), &[(\"name\", &n)]));\n";
        let (usos, errs) = argumentos_de_mas(mal, "mal.rs", &tablas());
        assert_eq!(usos, 1);
        assert_eq!(errs.len(), 2, "uno por idioma: {errs:?}");
        assert!(
            errs[0].starts_with("mal.rs:1: «createDone» recibe «nombre»"),
            "{}",
            errs[0]
        );
        assert_eq!(argumentos_de_mas(bien, "bien.rs", &tablas()), (1, vec![]));
    }

    /// Todo argumento que Rust pasa a un texto existe como marcador en ese
    /// texto, en los dos idiomas: si no, la pantalla enseñaría «{name}» tal cual.
    #[test]
    fn rust_pasa_solo_los_argumentos_que_tiene_cada_texto() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let mut files = Vec::new();
        rust_sources(&root.join("src"), &mut files);
        let tablas = tablas();
        let (mut errs, mut con_args) = (Vec::new(), 0);
        for file in files {
            let src = std::fs::read_to_string(&file).unwrap();
            let shown = file
                .strip_prefix(root.parent().unwrap())
                .unwrap()
                .display()
                .to_string();
            let (usos, e) = argumentos_de_mas(&src, &shown, &tablas);
            con_args += usos;
            errs.extend(e);
        }
        assert!(
            con_args > 30,
            "solo {con_args} usos con argumentos: ¿cambió la forma de llamar?"
        );
        sin_errores("argumentos que el texto no tiene", errs);
    }

    // --- Texto en duro en los .slint ------------------------------------------

    /// Literales con letras que se dejan en los .slint a propósito.
    const SLINT_EN_DURO_OK: &[&str] = &[
        // Marcas y nombres propios.
        "Shard",
        "Modrinth",
        "CurseForge",
        "Marketplace",
        // Cada idioma se nombra en su propia lengua (selector de primera ejecución).
        "Español",
        "España · Latinoamérica",
        "English",
        "United Kingdom · United States",
        // Términos técnicos y ejemplos de campos.
        "URL",
        "Java ",
        "-XX:+UseG1GC",
        "play.example.net:25565",
        "https://cdn.modrinth.com/…/pack.mrpack",
        "https://…/skin.png",
        // Nombre de la build de Horizon (la versión fija es un pendiente aparte).
        "Horizon · Minecraft 26.3",
    ];

    /// ¿Es una propiedad que acaba en texto visible o leído por el lector de
    /// pantalla? Las que traducen en algún .slint se suman en `slint_tr_props`.
    fn visible_prop(name: &str) -> bool {
        const PROPS: [&str; 18] = [
            "text",
            "title",
            "label",
            "placeholder",
            "tip",
            "tooltip",
            "hint",
            "helper",
            "body",
            "subtitle",
            "message",
            "action",
            "caption",
            "description",
            "primary",
            "eyebrow",
            "prefix",
            "detail",
        ];
        PROPS.contains(&name)
            || [
                "-text",
                "-label",
                "-title",
                "-description",
                "-hint",
                "-tooltip",
                "-message",
            ]
            .iter()
            .any(|s| name.ends_with(s))
    }

    #[derive(Debug, PartialEq)]
    enum Tok {
        Ident(String),
        Str(String),
        Punct(char),
    }

    /// Tokens de un .slint con su línea (sin comentarios `//`).
    fn slint_tokens(src: &str) -> Vec<(usize, Tok)> {
        let mut out = Vec::new();
        let mut it = src.chars().peekable();
        let mut line = 1;
        while let Some(c) = it.next() {
            match c {
                '\n' => line += 1,
                '/' if it.peek() == Some(&'/') => {
                    while it.peek().is_some_and(|c| *c != '\n') {
                        it.next();
                    }
                }
                '"' => {
                    let (start, mut s) = (line, String::new());
                    while let Some(c) = it.next() {
                        match c {
                            '"' => break,
                            '\\' => {
                                s.push(c);
                                s.extend(it.next());
                            }
                            '\n' => {
                                line += 1;
                                s.push(c);
                            }
                            _ => s.push(c),
                        }
                    }
                    out.push((start, Tok::Str(s)));
                }
                c if c.is_alphanumeric() || c == '_' => {
                    let mut s = String::from(c);
                    while let Some(&c) = it
                        .peek()
                        .filter(|c| c.is_alphanumeric() || **c == '_' || **c == '-')
                    {
                        s.push(c);
                        it.next();
                    }
                    out.push((line, Tok::Ident(s)));
                }
                c if c.is_whitespace() => {}
                c => out.push((line, Tok::Punct(c))),
            }
        }
        out
    }

    /// ¿Tiene letras un literal de Slint, sin contar `\u{…}` (iconos)?
    fn has_letters(lit: &str) -> bool {
        let mut rest = lit;
        let mut plain = String::new();
        while let Some(i) = rest.find("\\u{") {
            plain.push_str(&rest[..i]);
            rest = rest[i..].find('}').map_or("", |j| &rest[i + j + 1..]);
        }
        plain.push_str(rest);
        plain.chars().any(char::is_alphabetic)
    }

    /// Enlaces `prop: expr` de un .slint: `(índice, propiedad, fin de la
    /// expresión, ¿campo de un struct literal?)`.
    fn slint_bindings(toks: &[(usize, Tok)]) -> Vec<(usize, &str, usize, bool)> {
        use Tok::*;
        // Pila de aperturas: `{` de struct literal si viene tras `[`, `(` o `,`.
        let (mut stack, mut in_struct) = (Vec::new(), vec![false; toks.len()]);
        for i in 0..toks.len() {
            in_struct[i] = stack.last() == Some(&true);
            match &toks[i].1 {
                Punct('{') => stack.push(i > 0 && matches!(toks[i - 1].1, Punct('[' | '(' | ','))),
                Punct('[' | '(') => stack.push(false),
                Punct('}' | ']' | ')') => drop(stack.pop()),
                _ => {}
            }
        }
        let mut out = Vec::new();
        for i in 0..toks.len() {
            let (Ident(name), Some((_, Punct(':'))), next) =
                (&toks[i].1, toks.get(i + 1), toks.get(i + 2))
            else {
                continue;
            };
            // `x := Elem` no es un enlace, ni `c ? a : b` (tras `?`, `(`, `!`…)
            // ni `if n > 0: Elem`; `>` solo vale si cierra `property <tipo>`.
            let start = i == 0
                || matches!(toks[i - 1].1, Punct(';' | '{' | '}' | ','))
                || (toks[i - 1].1 == Punct('>')
                    && toks[i.saturating_sub(8)..i]
                        .iter()
                        .any(|t| t.1 == Ident("property".into())));
            if !start
                || !name.starts_with(char::is_alphabetic)
                || matches!(next, Some((_, Punct('='))))
            {
                continue;
            }
            // La expresión acaba en `;` o `,` de su nivel, o al cerrar el bloque.
            let (mut depth, mut end) = (0, toks.len());
            for (j, (_, tok)) in toks.iter().enumerate().skip(i + 2) {
                match tok {
                    Punct('(' | '[' | '{') => depth += 1,
                    Punct(')' | ']' | '}' | ';' | ',') if depth == 0 => {
                        end = j;
                        break;
                    }
                    Punct(')' | ']' | '}') => depth -= 1,
                    _ => {}
                }
            }
            out.push((i, name.as_str(), end, in_struct[i]));
        }
        out
    }

    /// Propiedades que reciben `@tr(` en algún enlace: si una traduce, pinta
    /// texto, aunque no esté en `visible_prop` (`primary`, `eyebrow`…). No
    /// cuenta el `@tr` dentro de `[…]` o `{…}` (`items: [{ label: @tr(…) }]`).
    fn slint_tr_props(src: &str) -> std::collections::HashSet<String> {
        use Tok::*;
        let toks = slint_tokens(src);
        let tr_arriba = |expr: &[(usize, Tok)]| {
            let mut depth = 0;
            (0..expr.len()).any(|k| {
                match expr[k].1 {
                    Punct('[' | '{') => depth += 1,
                    Punct(']' | '}') => depth -= 1,
                    _ => {}
                }
                depth == 0
                    && expr[k].1 == Punct('@')
                    && expr.get(k + 1).is_some_and(|t| t.1 == Ident("tr".into()))
            })
        };
        slint_bindings(&toks)
            .into_iter()
            .filter(|&(i, _, end, _)| tr_arriba(&toks[i + 2..end]))
            .map(|(_, name, _, _)| name.to_string())
            .collect()
    }

    /// Literales con letras en propiedades de texto visible (las de
    /// `visible_prop` y las de `tr_props`) y fuera del msgid de `@tr`:
    /// `(línea, propiedad, literal)`. De `tr_props` no se miran los campos de
    /// struct literal (`{ value: "mod", label: … }`: `value` es un id).
    fn slint_hardcoded(
        src: &str,
        tr_props: &std::collections::HashSet<String>,
    ) -> Vec<(usize, String, String)> {
        use Tok::*;
        let toks = slint_tokens(src);
        let mut out = Vec::new();
        for (i, name, end, in_struct) in slint_bindings(&toks) {
            if !visible_prop(name) && (in_struct || !tr_props.contains(name)) {
                continue;
            }
            for j in i + 2..end {
                let Str(s) = &toks[j].1 else { continue };
                let prev = |k: usize| toks.get(j.wrapping_sub(k)).map(|t| &t.1);
                // msgid de `@tr("k")` o de su plural `@tr("k" | "k" % n)`.
                let msgid = matches!((prev(3), prev(2), prev(1)), (Some(Punct('@')), Some(Ident(t)), Some(Punct('('))) if t == "tr")
                    || matches!(prev(1), Some(Punct('|')));
                // Comparaciones: `kind == "mod" ? … : …`.
                let cmp = matches!(prev(1), Some(Punct('=')))
                    || matches!(toks.get(j + 1).map(|t| &t.1), Some(Punct('=' | '!')));
                if !msgid && !cmp && has_letters(s) {
                    out.push((toks[j].0, name.to_string(), s.clone()));
                }
            }
        }
        out
    }

    #[test]
    fn slint_hardcoded_reconoce_los_casos() {
        let src = r#"
            Txt { text: "Hola"; }  // text: "comentario"
            Txt { text: @tr("navHome"); title: @tr("k" | "k" % n); }
            Txt { text: kind == "mod" ? @tr("kindMod") : "Otro"; }
            Icon { glyph: "\u{e873}"; label: "\u{e893}"; }
            Pills { items: [{ value: "mod", label: "Mods" }]; }
            Row { accessible-label: @tr("x", "Shard"); in property <string> placeholder-text: "Buscar"; }
            Num { text: "1.21.4"; }
        "#;
        let got: Vec<_> = slint_hardcoded(src, &slint_tr_props(src))
            .into_iter()
            .map(|(l, p, s)| format!("{l}:{p}:{s}"))
            .collect();
        assert_eq!(
            got,
            [
                "2:text:Hola",
                "4:text:Otro",
                "6:label:Mods",
                "7:accessible-label:Shard",
                "7:placeholder-text:Buscar"
            ]
        );
    }

    #[test]
    fn slint_hardcoded_mira_las_propiedades_que_traducen_en_otro_sitio() {
        // `primary`, `eyebrow` y `value` no están en `visible_prop`, pero
        // reciben `@tr` en algún enlace: un literal en ellas es texto en duro.
        let src = r#"
            A { primary: @tr("firstRunStart"); eyebrow: cond ? @tr("k") : ""; }
            B { primary: "Empezar"; eyebrow: "Bienvenida"; }
            C { value: @tr("k"); }
            D { value: "Versión"; options: [{ value: "modrinth", label: "Modrinth" }]; }
            E { kind: "mod"; items: [{ id: "mod", label: @tr("k") }]; }
            F { items: [{ id: "shader", label: @tr("k") }]; }
            if n > 0: G { kind: c ? primary : "pill"; }
        "#;
        let props = slint_tr_props(src);
        let got: Vec<_> = slint_hardcoded(src, &props)
            .into_iter()
            .map(|(l, p, s)| format!("{l}:{p}:{s}"))
            .collect();
        assert_eq!(
            got,
            [
                "3:primary:Empezar",
                "3:eyebrow:Bienvenida",
                "5:value:Versión",
                "5:label:Modrinth"
            ]
        );
    }

    fn slint_files(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
        for e in std::fs::read_dir(dir).unwrap() {
            let p = e.unwrap().path();
            if p.is_dir() {
                slint_files(&p, out);
            } else if p.extension().is_some_and(|x| x == "slint") {
                out.push(p);
            }
        }
    }

    #[test]
    fn ningun_slint_lleva_texto_visible_en_duro() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let mut files = Vec::new();
        slint_files(&root.join("slint"), &mut files);
        assert!(
            files.len() > 10,
            "solo {} .slint: ¿cambió la ruta?",
            files.len()
        );
        let srcs: Vec<_> = files
            .iter()
            .map(|f| std::fs::read_to_string(f).unwrap())
            .collect();
        // Toda propiedad que traduce en algún .slint cuenta como visible en todos.
        let tr_props = srcs.iter().flat_map(|s| slint_tr_props(s)).collect();
        let mut errs = Vec::new();
        for (file, src) in files.iter().zip(&srcs) {
            let shown = file
                .strip_prefix(root.parent().unwrap())
                .unwrap()
                .display()
                .to_string();
            for (line, prop, lit) in slint_hardcoded(src, &tr_props) {
                if !SLINT_EN_DURO_OK.contains(&lit.as_str()) {
                    errs.push(format!("{shown}:{line}: {prop}: \"{lit}\" (usa @tr con una clave del ARB o añádelo a SLINT_EN_DURO_OK con su motivo)"));
                }
            }
        }
        sin_errores("texto en duro en los .slint", errs);
    }
}
