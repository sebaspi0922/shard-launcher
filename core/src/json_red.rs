//! Readers of JSON and text that come from outside (the network or another launcher), with
//! their invariants checked: no panic, round trip, paths inside their base and texts with a
//! limit. They are run by the `fuzz_json_red` target (`core/fuzz`, with coverage) and the
//! property tests next to it.

use std::path::Path;

#[cfg(test)]
mod props;

/// How many times the input size a text produced by the code (an error, a path, a URL) can
/// grow: below this is the escaping of `{:?}` (up to 6 bytes per byte) plus some fixed text;
/// above it, an amplification the code should not have.
const FACTOR_TEXTO: usize = 16;
const HOLGURA_TEXTO: usize = 4096;

/// A text produced from `entrada` does not exceed a multiple of it.
pub(crate) fn acotado(texto: &str, entrada: &[u8], que: &str) {
    let tope = entrada.len() * FACTOR_TEXTO + HOLGURA_TEXTO;
    assert!(
        texto.len() <= tope,
        "{que}: {} bytes de texto para {} de entrada",
        texto.len(),
        entrada.len()
    );
}

/// `from_slice` with the bounded error text (the one the user sees).
pub(crate) fn leer<T: serde::de::DeserializeOwned>(bytes: &[u8], contexto: &str) -> Option<T> {
    match serde_json::from_slice::<T>(bytes) {
        Ok(v) => Some(v),
        Err(e) => {
            acotado(
                &crate::Error::json(contexto, e).to_string(),
                bytes,
                "error de JSON",
            );
            None
        }
    }
}

/// What is written is read back the same.
pub(crate) fn ida_y_vuelta<T>(x: &T)
where
    T: serde::Serialize + serde::de::DeserializeOwned + PartialEq + std::fmt::Debug,
{
    let escrito = serde_json::to_vec(x).expect("lo leído se puede escribir");
    let leido: T = serde_json::from_slice(&escrito).expect("lo escrito se puede leer");
    assert_eq!(x, &leido, "ida y vuelta distinta");
}

/// Like [`ida_y_vuelta`] for what has no `PartialEq`: the second write comes out the same as
/// the first.
pub(crate) fn ida_y_vuelta_bytes<T>(x: &T)
where
    T: serde::Serialize + serde::de::DeserializeOwned,
{
    let escrito = serde_json::to_vec(x).expect("lo leído se puede escribir");
    let leido: T = serde_json::from_slice(&escrito).expect("lo escrito se puede leer");
    assert_eq!(
        escrito,
        serde_json::to_vec(&leido).expect("se puede escribir otra vez"),
        "ida y vuelta distinta"
    );
}

/// A path that `safe_join` accepts stays inside `base` and without `..`.
pub(crate) fn unida_en_base(base: &Path, rel: &str) {
    if let Ok(out) = crate::paths::safe_join(base, rel) {
        assert!(out.starts_with(base), "{rel:?} sale de la base: {out:?}");
        assert!(
            !out.components()
                .any(|c| matches!(c, std::path::Component::ParentDir)),
            "{rel:?} deja un `..`: {out:?}"
        );
    }
}

/// Dispatches `bytes` according to `tag` among the JSON and network text readers. None
/// panics on any input; those that give a value write it and read it back the same; the
/// paths that come out of there do not escape their base and the texts they return do not
/// grow without limit.
pub(crate) fn repartir(tag: u8, bytes: &[u8]) {
    match tag % 16 {
        0 => crate::meta::version::para_fuzz(bytes),
        1 => crate::install::indice_de_assets_para_fuzz(bytes),
        2 => crate::meta::manifiesto_para_fuzz(bytes),
        3 => crate::loader::fabric::para_fuzz(bytes),
        4 => crate::loader::forge::promociones_para_fuzz(bytes),
        5 => crate::loader::forge::maven_para_fuzz(bytes),
        6 => crate::content::modrinth::para_fuzz(bytes),
        7 => crate::content::curseforge::para_fuzz(bytes),
        8 => crate::content::modpack::mrpack_para_fuzz(bytes),
        9 => crate::content::modpack::curseforge_para_fuzz(bytes),
        10 => crate::update::para_fuzz(bytes),
        11 => crate::import::prism::para_fuzz(bytes),
        12 => crate::import::minecraft::para_fuzz(bytes),
        13 => crate::import::roxy::para_fuzz(bytes),
        14 => horizon(bytes),
        _ => crate::auth::yggdrasil::para_fuzz(bytes),
    }
}

/// `SHA256SUMS`, the two Launch API responses (separated by the first NUL, or the same one
/// twice) and the `horizon-prepare` progress lines.
fn horizon(bytes: &[u8]) {
    use crate::horizon::api::{BuildInfo, PrepareLine, parse_progress_line};

    let texto = String::from_utf8_lossy(bytes);
    match crate::horizon::release::parse_sums(&texto) {
        Ok(lista) => {
            let con_texto = texto.lines().filter(|l| !l.trim().is_empty()).count();
            assert_eq!(lista.len(), con_texto, "una línea de SHA256SUMS se perdió");
            for (nombre, hex) in &lista {
                assert!(!nombre.is_empty(), "nombre vacío en SHA256SUMS");
                assert!(
                    hex.len() == 64 && hex.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')),
                    "hash que no es sha256 en minúsculas: {hex:?}"
                );
            }
        }
        Err(e) => acotado(&e.to_string(), bytes, "SHA256SUMS"),
    }
    let (cliente, prepare) = match bytes.iter().position(|b| *b == 0) {
        Some(i) => (&bytes[..i], &bytes[i + 1..]),
        None => (bytes, bytes),
    };
    match BuildInfo::from_replies(
        &String::from_utf8_lossy(cliente),
        &String::from_utf8_lossy(prepare),
    ) {
        Ok(info) => {
            ida_y_vuelta(&info);
            for o in ["--resources", "--game-dir", "--home", "--session-stdin"] {
                assert!(info.client_takes(o), "una build válida sin {o}");
            }
        }
        Err(e) => acotado(&e.to_string(), bytes, "Launch API"),
    }
    for linea in texto.lines() {
        if let PrepareLine::Fraction(f) = parse_progress_line(linea) {
            assert!((0.0..=1.0).contains(&f), "fracción fuera de 0..=1: {f}");
        }
    }
}
