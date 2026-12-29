//! What a machine reads is in English: core error messages, warnings and CLI help. The
//! UI does not depend on it (it translates by `kind` and `cause`), but the CLI and the MCP
//! pass them as they are to agents and developers. This does not check the English, only
//! that no Spanish remains: no accents, `ñ`, `ü`, opening punctuation signs or angle quotes.

use std::path::{Path, PathBuf};
use std::process::Command;

use lcore::Error;
use lcore::auth::AuthError;
use lcore::lan::InviteError;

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

/// Loose Spanish words without accents, for code literals (`tracing` messages,
/// `Error::InvalidInput`...). Few and rarely ambiguous: it is not a language detector.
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

/// One error of each variant of `lcore::Error` and `AuthError`, plus those whose text
/// changes with the cause (disk, HTTP, network).
fn muestras() -> Vec<Error> {
    let json = serde_json::from_str::<u8>("x").unwrap_err();
    let auth = [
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
        Error::ProgramNetwork("n".into()),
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
        Error::JavaDownloadFailed {
            major: 21,
            failures: vec![("Adoptium", "HTTP 403".into())],
        },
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
        Error::ImportRunning,
        Error::UpgradeChanged("a".into()),
        Error::AccountNotFound("a".into()),
        Error::CurseForgeKeyMissing,
        Error::UpdateRejected("r".into()),
        Error::InvalidInput("i".into()),
        Error::AlreadyExists("i".into()),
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
        Error::Invite(InviteError::Damaged),
        Error::Invite(InviteError::NotE4mc("a.example".into())),
        Error::Invite(InviteError::WorldClosed),
        Error::Invite(InviteError::Unreachable("x".into())),
        Error::Invite(InviteError::UnknownVersion("x".into())),
    ]);
    // Disk: one text per cause, and the neutral one.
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
    // HTTP: one text per known cause and the usual one.
    for status in [500, 429, 403, 404, 418] {
        v.push(Error::HttpStatus {
            status,
            url: "https://example.org/x".into(),
        });
    }
    // Network: a malformed request fails when it is built, without touching the network.
    let net = reqwest::Client::new()
        .get("http://[::1")
        .build()
        .unwrap_err();
    v.push(Error::Network(net));
    v
}

/// Does not compile if the core adds a variant: it forces adding it to `muestras`.
#[allow(dead_code)]
fn sin_variantes_olvidadas(e: &Error, a: &AuthError) {
    match e {
        Error::Io { .. }
        | Error::Json { .. }
        | Error::Network(_)
        | Error::ProgramNetwork(_)
        | Error::HttpStatus { .. }
        | Error::Offline { .. }
        | Error::InvalidPath(_)
        | Error::Secrets(_)
        | Error::Auth(_)
        | Error::HashMismatch { .. }
        | Error::VersionNotFound(_)
        | Error::JavaRequired { .. }
        | Error::JavaDownloadFailed { .. }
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
        | Error::AlreadyExists(_)
        | Error::UpgradeChanged(_)
        | Error::SignatureInvalid { .. }
        | Error::HorizonIncompatible(_)
        | Error::HorizonPrepareFailed(_)
        | Error::LanUnsupported { .. }
        | Error::ServerNotFound(_)
        | Error::ConsentRequired(_)
        | Error::ServerRunning(_)
        | Error::ServerNotRunning(_)
        | Error::Invite(
            InviteError::Damaged
            | InviteError::NotE4mc(_)
            | InviteError::WorldClosed
            | InviteError::Unreachable(_)
            | InviteError::UnknownVersion(_),
        )
        | Error::ImportRunning => {}
    }
    match a {
        AuthError::DeviceCodeExpired
        | AuthError::DeviceCodeDeclined
        | AuthError::Msa { .. }
        | AuthError::SessionExpired
        | AuthError::LegacyMsaSession
        | AuthError::InvalidCredentials
        | AuthError::Xbox { .. }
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
// Source code: no text literal of the core (outside tests) in Spanish.
// ---------------------------------------------------------------------------

/// Files that are not checked, with the reason.
const EXCLUIDOS: &[&str] = &[
    // The MCP tools and their messages are moved to English in their own task; when that
    // lands, this file must leave the list.
    "bin/shard/mcp.rs",
];

/// Literals with Spanish that are data and not messages: (file, exact text).
const PERMITIDOS: &[(&str, &str, &str)] = &[
    (
        "languages.rs",
        "Español",
        "name of the language in its own tongue, for the selector",
    ),
    ("languages.rs", "févr.", "a month in French"),
    ("languages.rs", "déc.", "a month in French"),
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
    (
        "doctor/fabric_messages.rs",
        "¡{0} {1} necesita {3} de {2}, que no tienes!",
        "what Fabric Loader writes in Spanish, to recognize it",
    ),
    (
        "doctor/fabric_messages.rs",
        "¡{0} {1} necesita {3} de {2}, pero sólo tienes{5}: {4}!",
        "what Fabric Loader writes in Spanish, to recognize it",
    ),
    (
        "doctor/fabric_messages.rs",
        "¡{0} {1} no es compatible con {3} de {2}, pero tienes{5} : {4}!",
        "what Fabric Loader writes in Spanish, to recognize it",
    ),
    (
        "doctor/fabric_messages.rs",
        "{0} {1} yêu cầu {3} của {2}, nhưng chỉ có phiên bản sai{5} có mặt: {4}!",
        "what Fabric Loader writes in Vietnamese, to recognize it",
    ),
    (
        "doctor/fabric_messages.rs",
        "{0} {1} không tương thích với {3} của {2}, nhưng{5} phiên bản phù hợp{5} có mặt: {4}!",
        "what Fabric Loader writes in Vietnamese, to recognize it",
    ),
    (
        "lan.rs",
        "Se ha dejado de compartir públicamente tu partida",
        "what e4mc writes in Spanish, to recognize it",
    ),
    (
        "lan.rs",
        "Le jeu local n'est plus hébergé publiquement",
        "what e4mc writes in French, to recognize it",
    ),
];

#[derive(Debug, Clone, PartialEq)]
enum Tok {
    Ident(String),
    Punct(char),
    Str(String, usize),
}

/// Minimal Rust lexer: identifiers, punctuation and string literals (with their
/// line). Comments and character literals are discarded.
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
            // r"...", r#"..."#, b"...", br"..."; otherwise, it is an identifier.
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
            // Character ('a', '\n', '«') or lifetime ('a): only the first closes with `'`.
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

/// If the tokens start with a `#[cfg(...)]` attribute that only applies in
/// tests or fuzzing, how many tokens it takes.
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

/// Production code literals of a file and the modules it declares under
/// `#[cfg(test)]` (test files, which are not checked).
/// Returns the literals, the modules it declares under `#[cfg(test)]` and all of
/// those it declares (`mod x;`).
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
        // `#[cfg(test)]`, `#[cfg(any(test, fuzzing))]`...: the element that follows is
        // skipped. `cfg(not(test))` is production and does not count.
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
            // Up to the `;` or the `{...}` block that closes the element.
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

/// The files that a `#[cfg(test)] mod x;` leaves out of production.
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
    // A test module drags in the ones it declares: the set is closed.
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
        // `#[path = "x_tests.rs"] mod tests;` is not followed: it is recognized by name.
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

/// The subcommands that a help text announces (`Commands:` section).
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
