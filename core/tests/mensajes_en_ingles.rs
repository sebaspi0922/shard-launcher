//! Lo que lee una máquina va en inglés: mensajes de error del núcleo, avisos
//! y ayuda de la CLI. La UI no depende de ello (traduce por `kind` y `cause`),
//! pero la CLI y el MCP se los pasan tal cual a agentes y a desarrolladores.
//! Aquí no se comprueba el inglés, sino que no queden restos del español: nada
//! de tildes, `ñ`, `ü`, signos de apertura ni comillas angulares.

use std::path::{Path, PathBuf};
use std::process::Command;

use lcore::Error;
use lcore::auth::AuthError;

fn es_espanol(c: char) -> bool {
    "áéíóúüñÁÉÍÓÚÜÑ¿¡«»".contains(c)
}

fn restos(texto: &str) -> Option<String> {
    texto.chars().any(es_espanol).then(|| {
        texto
            .lines()
            .find(|l| l.chars().any(es_espanol))
            .unwrap_or(texto)
            .to_string()
    })
}

/// Palabras sueltas del español sin tilde, para los literales del código
/// (los mensajes de `tracing`, de `Error::InvalidInput`…). Pocas y poco
/// ambiguas: no es un detector de idioma.
const PALABRAS_ES: [&str; 8] = [
    "no se ",
    "no hay ",
    "no pudo",
    "falta ",
    "se pudo",
    "no existe",
    "no es un ",
    "debe ser ",
];

fn restos_en_literal(texto: &str) -> Option<String> {
    restos(texto).or_else(|| {
        let bajo = texto.to_lowercase();
        PALABRAS_ES
            .iter()
            .any(|p| bajo.starts_with(p) || bajo.contains(&format!(" {p}")))
            .then(|| texto.to_string())
    })
}

/// Un error de cada variante de `lcore::Error` y de `AuthError`, más los que
/// cambian de texto según la causa (disco, HTTP, red).
fn muestras() -> Vec<Error> {
    let json = serde_json::from_str::<u8>("x").unwrap_err();
    let auth = [
        AuthError::MissingClientId,
        AuthError::DeviceCodeExpired,
        AuthError::DeviceCodeDeclined,
        AuthError::Msa {
            code: "c".into(),
            description: "d".into(),
        },
        AuthError::SessionExpired,
        AuthError::LegacyMsaSession,
        AuthError::InvalidCredentials,
        AuthError::Xbox {
            xerr: 1,
            message: "m".into(),
        },
        AuthError::AppNotApproved,
        AuthError::NotEntitled,
        AuthError::NoProfile,
        AuthError::RefreshTokenMissing,
        AuthError::InvalidOfflineName("x".into()),
        AuthError::OfflineAccount,
        AuthError::MicrosoftRequired,
        AuthError::Unexpected {
            service: "s",
            detail: "d".into(),
        },
    ];
    let mut v: Vec<Error> = auth.into_iter().map(Error::Auth).collect();
    v.extend([
        Error::Json {
            context: "x.json".into(),
            source: json,
        },
        Error::Offline { url: "u".into() },
        Error::InvalidPath("p".into()),
        Error::Secrets("s".into()),
        Error::HashMismatch {
            url: "u".into(),
            expected: "a".into(),
            actual: "b".into(),
        },
        Error::VersionNotFound("1".into()),
        Error::JavaRequired { major: 21 },
        Error::GameAlreadyRunning,
        Error::InstanceRunning("a".into()),
        Error::InstanceNotFound("a".into()),
        Error::NoInstanceOfEdition("java"),
        Error::AmbiguousInstance {
            query: "q".into(),
            candidates: vec!["a".into(), "b".into()],
        },
        Error::InstanceIdCaseConflict {
            id: "a".into(),
            existing: "A".into(),
        },
        Error::AccountNotFound("a".into()),
        Error::CurseForgeKeyMissing,
        Error::UpdateRejected("r".into()),
        Error::InvalidInput("i".into()),
        Error::SignatureInvalid { what: "w".into() },
        Error::HorizonIncompatible("h".into()),
        Error::HorizonPrepareFailed("h".into()),
        Error::LanUnsupported {
            loader: "forge".into(),
            mc: "1.21.1".into(),
            dependency: None,
        },
        Error::LanUnsupported {
            loader: "fabric".into(),
            mc: "1.21.4".into(),
            dependency: Some("P7dR8mSH".into()),
        },
        Error::ServerNotFound("s".into()),
        Error::ConsentRequired("s".into()),
        Error::ServerRunning("s".into()),
        Error::ServerNotRunning("s".into()),
    ]);
    // Disco: un texto por causa, y el neutro.
    use std::io::ErrorKind as K;
    for kind in [
        K::StorageFull,
        K::QuotaExceeded,
        K::FileTooLarge,
        K::PermissionDenied,
        K::ReadOnlyFilesystem,
        K::NotFound,
        K::Other,
    ] {
        v.push(Error::Io {
            path: "/x".into(),
            source: std::io::Error::from(kind),
        });
    }
    v.push(Error::Io {
        path: "".into(),
        source: std::io::Error::other("e"),
    });
    // HTTP: un texto por causa conocida y el de siempre.
    for status in [500, 429, 403, 404, 418] {
        v.push(Error::HttpStatus {
            status,
            url: "https://example.org/x".into(),
        });
    }
    // Red: una petición mal formada falla al construirla, sin tocar la red.
    let net = reqwest::Client::new()
        .get("http://[::1")
        .build()
        .unwrap_err();
    v.push(Error::Network(net));
    v
}

/// No compila si el núcleo añade una variante: obliga a ponerla en `muestras`.
#[allow(dead_code)]
fn sin_variantes_olvidadas(e: &Error, a: &AuthError) {
    match e {
        Error::Io { .. }
        | Error::Json { .. }
        | Error::Network(_)
        | Error::HttpStatus { .. }
        | Error::Offline { .. }
        | Error::InvalidPath(_)
        | Error::Secrets(_)
        | Error::Auth(_)
        | Error::HashMismatch { .. }
        | Error::VersionNotFound(_)
        | Error::JavaRequired { .. }
        | Error::GameAlreadyRunning
        | Error::InstanceRunning(_)
        | Error::InstanceNotFound(_)
        | Error::NoInstanceOfEdition(_)
        | Error::AmbiguousInstance { .. }
        | Error::InstanceIdCaseConflict { .. }
        | Error::AccountNotFound(_)
        | Error::CurseForgeKeyMissing
        | Error::UpdateRejected(_)
        | Error::InvalidInput(_)
        | Error::SignatureInvalid { .. }
        | Error::HorizonIncompatible(_)
        | Error::HorizonPrepareFailed(_)
        | Error::LanUnsupported { .. }
        | Error::ServerNotFound(_)
        | Error::ConsentRequired(_)
        | Error::ServerRunning(_)
        | Error::ServerNotRunning(_) => {}
    }
    match a {
        AuthError::MissingClientId
        | AuthError::DeviceCodeExpired
        | AuthError::DeviceCodeDeclined
        | AuthError::Msa { .. }
        | AuthError::SessionExpired
        | AuthError::LegacyMsaSession
        | AuthError::InvalidCredentials
        | AuthError::Xbox { .. }
        | AuthError::AppNotApproved
        | AuthError::NotEntitled
        | AuthError::NoProfile
        | AuthError::RefreshTokenMissing
        | AuthError::InvalidOfflineName(_)
        | AuthError::OfflineAccount
        | AuthError::MicrosoftRequired
        | AuthError::Unexpected { .. } => {}
    }
}

#[test]
fn los_errores_del_nucleo_no_llevan_espanol() {
    let mut malos = vec![];
    for e in muestras() {
        for (campo, texto) in [("message", e.to_string()), ("detail", e.detail())] {
            if let Some(linea) = restos(&texto) {
                malos.push(format!("{} {campo}: {linea}", e.kind()));
            }
        }
    }
    assert!(malos.is_empty(), "restos de español:\n{}", malos.join("\n"));
}

// ---------------------------------------------------------------------------
// Código fuente: ningún literal de texto del núcleo (fuera de pruebas) en español.
// ---------------------------------------------------------------------------

/// Archivos que no se revisan, con el motivo.
const EXCLUIDOS: &[&str] = &[
    // Las herramientas del MCP y sus mensajes se pasan a inglés en su propio
    // encargo; cuando eso entre, este archivo debe salir de la lista.
    "bin/shard/mcp.rs",
];

/// Literales con español que son datos y no mensajes: (archivo, texto exacto).
const PERMITIDOS: &[(&str, &str, &str)] = &[
    (
        "bedrock/bol.rs",
        "versión",
        "clave de `flatpak info` cuando el sistema está en español",
    ),
    (
        "bin/shard.rs",
        "sí",
        "valor booleano que `shard settings set` sigue aceptando",
    ),
    (
        "loader/mod.rs",
        "la más reciente",
        "parte de la etiqueta del backup previo, que se guarda y se ve en la UI",
    ),
];

#[derive(Debug, Clone, PartialEq)]
enum Tok {
    Ident(String),
    Punct(char),
    Str(String, usize),
}

/// Lexer mínimo de Rust: identificadores, signos y literales de cadena (con
/// su línea). Los comentarios y los literales de carácter se descartan.
fn lex(src: &str) -> Vec<Tok> {
    let c: Vec<char> = src.chars().collect();
    let (mut i, mut linea, mut out) = (0, 1, vec![]);
    let at = |i: usize| c.get(i).copied().unwrap_or('\0');
    while i < c.len() {
        let ch = c[i];
        if ch == '\n' {
            linea += 1;
            i += 1;
        } else if ch.is_whitespace() {
            i += 1;
        } else if ch == '/' && at(i + 1) == '/' {
            while i < c.len() && c[i] != '\n' {
                i += 1;
            }
        } else if ch == '/' && at(i + 1) == '*' {
            let mut prof = 1;
            i += 2;
            while i < c.len() && prof > 0 {
                if c[i] == '\n' {
                    linea += 1;
                }
                if c[i] == '/' && at(i + 1) == '*' {
                    prof += 1;
                    i += 2;
                } else if c[i] == '*' && at(i + 1) == '/' {
                    prof -= 1;
                    i += 2;
                } else {
                    i += 1;
                }
            }
        } else if ch == 'r' || ch == 'b' {
            // r"…", r#"…"#, b"…", br"…"; si no, es un identificador.
            let mut j = i;
            if c[j] == 'b' {
                j += 1;
            }
            let cruda = at(j) == 'r';
            if cruda {
                j += 1;
            }
            let mut almohadillas = 0;
            while cruda && at(j) == '#' {
                almohadillas += 1;
                j += 1;
            }
            if at(j) == '"' && (cruda || c[i] == 'b') {
                let inicio = linea;
                j += 1;
                let mut texto = String::new();
                loop {
                    if j >= c.len() {
                        break;
                    }
                    if c[j] == '"' && (0..almohadillas).all(|k| at(j + 1 + k) == '#') && cruda {
                        j += 1 + almohadillas;
                        break;
                    }
                    if !cruda && c[j] == '"' {
                        j += 1;
                        break;
                    }
                    if !cruda && c[j] == '\\' {
                        texto.push(c[j]);
                        j += 1;
                    }
                    if at(j) == '\n' {
                        linea += 1;
                    }
                    texto.push(at(j));
                    j += 1;
                }
                out.push(Tok::Str(texto, inicio));
                i = j;
            } else {
                let mut j = i;
                while at(j).is_alphanumeric() || at(j) == '_' {
                    j += 1;
                }
                out.push(Tok::Ident(c[i..j].iter().collect()));
                i = j;
            }
        } else if ch.is_alphabetic() || ch == '_' {
            let mut j = i;
            while at(j).is_alphanumeric() || at(j) == '_' {
                j += 1;
            }
            out.push(Tok::Ident(c[i..j].iter().collect()));
            i = j;
        } else if ch == '"' {
            let inicio = linea;
            let mut j = i + 1;
            let mut texto = String::new();
            while j < c.len() && c[j] != '"' {
                if c[j] == '\\' {
                    texto.push('\\');
                    j += 1;
                }
                if at(j) == '\n' {
                    linea += 1;
                }
                texto.push(at(j));
                j += 1;
            }
            out.push(Tok::Str(texto, inicio));
            i = j + 1;
        } else if ch == '\'' {
            // Carácter ('a', '\n', '«') o vida ('a): solo el primero cierra con `'`.
            if at(i + 1) == '\\' {
                let mut j = i + 2;
                while j < c.len() && c[j] != '\'' {
                    j += 1;
                }
                i = j + 1;
            } else if at(i + 2) == '\'' {
                i += 3;
            } else {
                i += 1;
            }
        } else {
            out.push(Tok::Punct(ch));
            i += 1;
        }
    }
    out
}

/// Si los tokens empiezan por un atributo `#[cfg(…)]` que solo vale en
/// pruebas o fuzzing, cuántos tokens ocupa.
fn cfg_de_pruebas(t: &[Tok]) -> Option<usize> {
    let cabeza = matches!(
        t.get(..4),
        Some([Tok::Punct('#'), Tok::Punct('['), Tok::Ident(c), Tok::Punct('(')]) if c == "cfg"
    );
    if !cabeza {
        return None;
    }
    let (mut prof, mut j) = (1, 4);
    let (mut prueba, mut no) = (false, false);
    while prof > 0 {
        match t.get(j)? {
            Tok::Punct('(') => prof += 1,
            Tok::Punct(')') => prof -= 1,
            Tok::Ident(n) if n == "test" || n == "fuzzing" => prueba = true,
            Tok::Ident(n) if n == "not" => no = true,
            _ => {}
        }
        j += 1;
    }
    (matches!(t.get(j), Some(Tok::Punct(']'))) && prueba && !no).then_some(j + 1)
}

/// Literales de código de producción de un archivo y los módulos que declara
/// bajo `#[cfg(test)]` (archivos de pruebas, que no se revisan).
/// Devuelve los literales, los módulos que declara bajo `#[cfg(test)]` y todos los
/// que declara (`mod x;`).
fn literales(src: &str) -> (Vec<(usize, String)>, Vec<String>, Vec<String>) {
    let toks = lex(src);
    let (mut lits, mut mods_de_prueba) = (vec![], vec![]);
    let mut todos_los_mods = vec![];
    for w in toks.windows(3) {
        if let [Tok::Ident(m), Tok::Ident(n), Tok::Punct(';')] = w
            && m == "mod"
        {
            todos_los_mods.push(n.clone());
        }
    }
    let mut i = 0;
    while i < toks.len() {
        // `#[cfg(test)]`, `#[cfg(any(test, fuzzing))]`…: se salta el elemento que
        // sigue. `cfg(not(test))` es producción y no cuenta.
        let largo_cfg = cfg_de_pruebas(&toks[i..]);
        if let Some(largo) = largo_cfg {
            let mut j = i + largo;
            // Otros atributos, `pub`, `pub(crate)`.
            while matches!(toks.get(j), Some(Tok::Punct('#'))) {
                while !matches!(toks.get(j), Some(Tok::Punct(']'))) {
                    j += 1;
                }
                j += 1;
            }
            let mut k = j;
            while matches!(toks.get(k), Some(Tok::Ident(p)) if p == "pub") {
                k += 1;
                if matches!(toks.get(k), Some(Tok::Punct('('))) {
                    while !matches!(toks.get(k), Some(Tok::Punct(')'))) {
                        k += 1;
                    }
                    k += 1;
                }
            }
            if let (Some(Tok::Ident(m)), Some(Tok::Ident(nombre)), Some(Tok::Punct(';'))) =
                (toks.get(k), toks.get(k + 1), toks.get(k + 2))
                && m == "mod"
            {
                mods_de_prueba.push(nombre.clone());
            }
            // Hasta el `;` o el bloque `{…}` que cierra el elemento.
            let usa = matches!(toks.get(k), Some(Tok::Ident(u)) if u == "use");
            let (mut llaves, mut otros) = (0i32, 0i32);
            while let Some(t) = toks.get(j) {
                match t {
                    Tok::Punct('(' | '[') => otros += 1,
                    Tok::Punct(')' | ']') => otros -= 1,
                    Tok::Punct('{') if !usa || llaves > 0 => llaves += 1,
                    Tok::Punct('{') => otros += 1,
                    Tok::Punct('}') if llaves > 0 => {
                        llaves -= 1;
                        if llaves == 0 {
                            j += 1;
                            break;
                        }
                    }
                    Tok::Punct('}') => otros -= 1,
                    Tok::Punct(';') if llaves == 0 && otros == 0 => {
                        j += 1;
                        break;
                    }
                    _ => {}
                }
                j += 1;
            }
            i = j;
            continue;
        }
        if let Tok::Str(t, linea) = &toks[i] {
            lits.push((*linea, t.clone()));
        }
        i += 1;
    }
    (lits, mods_de_prueba, todos_los_mods)
}

fn rs_de(dir: &Path, out: &mut Vec<PathBuf>) {
    let mut entradas: Vec<_> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect();
    entradas.sort();
    for p in entradas {
        if p.is_dir() {
            rs_de(&p, out);
        } else if p.extension().is_some_and(|e| e == "rs") {
            out.push(p);
        }
    }
}

/// Los archivos que un `#[cfg(test)] mod x;` deja fuera de producción.
fn archivos_de_prueba(archivo: &Path, nombres: &[String]) -> Vec<PathBuf> {
    let dir = archivo.parent().unwrap();
    let stem = archivo.file_stem().unwrap().to_string_lossy();
    let base = if matches!(&*stem, "mod" | "lib" | "main") || dir.ends_with("bin") {
        dir.to_path_buf()
    } else {
        dir.join(&*stem)
    };
    nombres
        .iter()
        .flat_map(|n| [base.join(format!("{n}.rs")), base.join(n).join("mod.rs")])
        .collect()
}

#[test]
fn el_codigo_del_nucleo_no_lleva_literales_en_espanol() {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut todos = vec![];
    rs_de(&src, &mut todos);
    let mut de_prueba: Vec<PathBuf> = vec![];
    let mut leidos = vec![];
    for p in &todos {
        let texto = std::fs::read_to_string(p).unwrap();
        let (lits, mods, _) = literales(&texto);
        de_prueba.extend(archivos_de_prueba(p, &mods));
        leidos.push((p.clone(), lits));
    }
    // Un módulo de pruebas arrastra los que declara: se cierra el conjunto.
    loop {
        let antes = de_prueba.len();
        for (p, _) in &leidos {
            if de_prueba.contains(p) {
                let texto = std::fs::read_to_string(p).unwrap();
                let (_, _, mods) = literales(&texto);
                for q in archivos_de_prueba(p, &mods) {
                    if !de_prueba.contains(&q) {
                        de_prueba.push(q);
                    }
                }
            }
        }
        if de_prueba.len() == antes {
            break;
        }
    }
    let (mut malos, mut revisados) = (vec![], 0);
    for (p, lits) in &leidos {
        let rel = p
            .strip_prefix(&src)
            .unwrap()
            .to_string_lossy()
            .replace('\\', "/");
        // `#[path = "x_tests.rs"] mod tests;` no se sigue: se reconoce por el nombre.
        let por_nombre = rel.ends_with("_tests.rs");
        if de_prueba.contains(p) || por_nombre || EXCLUIDOS.contains(&rel.as_str()) {
            continue;
        }
        revisados += 1;
        for (linea, texto) in lits {
            if PERMITIDOS.iter().any(|(f, t, _)| *f == rel && t == texto) {
                continue;
            }
            if let Some(l) = restos_en_literal(texto) {
                malos.push(format!("core/src/{rel}:{linea}: {l}"));
            }
        }
    }
    assert!(revisados > 60, "solo se revisaron {revisados} archivos");
    assert!(
        malos.is_empty(),
        "{} literales con español en producción:\n{}",
        malos.len(),
        malos.join("\n")
    );
}

// ---------------------------------------------------------------------------
// Ayuda de la CLI.
// ---------------------------------------------------------------------------

fn ayuda(args: &[&str]) -> String {
    let out = Command::new(env!("CARGO_BIN_EXE_shard"))
        .args(args)
        .arg("--help")
        .env("RUST_LOG", "off")
        .output()
        .expect("arranca shard");
    assert!(out.status.success(), "shard {args:?} --help: {out:?}");
    String::from_utf8(out.stdout).unwrap()
}

/// Los subcomandos que anuncia un texto de ayuda (sección `Commands:`).
fn subcomandos(ayuda: &str) -> Vec<String> {
    let mut en_seccion = false;
    let mut nombres = vec![];
    for l in ayuda.lines() {
        if l.trim_end() == "Commands:" {
            en_seccion = true;
        } else if en_seccion {
            match l.strip_prefix("  ") {
                Some(r) if !r.starts_with(' ') => {
                    let n = r.split_whitespace().next().unwrap_or("");
                    if n != "help" {
                        nombres.push(n.to_string());
                    }
                }
                Some(_) => {}
                None => en_seccion = false,
            }
        }
    }
    nombres
}

fn recorrer(ruta: &mut Vec<String>, vistos: &mut usize, malos: &mut Vec<String>) {
    let args: Vec<&str> = ruta.iter().map(String::as_str).collect();
    let texto = ayuda(&args);
    *vistos += 1;
    if let Some(l) = restos(&texto) {
        malos.push(format!("shard {} --help: {l}", ruta.join(" ")));
    }
    for sub in subcomandos(&texto) {
        ruta.push(sub);
        recorrer(ruta, vistos, malos);
        ruta.pop();
    }
}

#[test]
fn la_ayuda_de_la_cli_no_lleva_espanol() {
    let (mut vistos, mut malos) = (0, vec![]);
    recorrer(&mut vec![], &mut vistos, &mut malos);
    assert!(vistos > 40, "solo se recorrieron {vistos} ayudas");
    assert!(malos.is_empty(), "restos de español:\n{}", malos.join("\n"));
}
