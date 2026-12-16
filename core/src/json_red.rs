//! Lectores de JSON y de texto que llegan de fuera (la red u otro launcher),
//! con sus invariantes comprobadas: sin pánico, ida y vuelta, rutas dentro de
//! su base y textos con tope. Los recorren el objetivo `fuzz_json_red`
//! (`core/fuzz`, con cobertura) y los tests de propiedades de aquí al lado.

use std::path::Path;

#[cfg(test)]
mod props;

/// Cuántas veces el tamaño de la entrada puede crecer un texto que sale del
/// código (un error, una ruta, una URL): por debajo de esto es el escapado de
/// `{:?}` (hasta 6 bytes por byte) más algún texto fijo; por encima, una
/// amplificación que el código no debería tener.
const FACTOR_TEXTO: usize = 16;
const HOLGURA_TEXTO: usize = 4096;

/// Un texto producido a partir de `entrada` no pasa de un múltiplo de ella.
pub(crate) fn acotado(texto: &str, entrada: &[u8], que: &str) {
    let tope = entrada.len() * FACTOR_TEXTO + HOLGURA_TEXTO;
    assert!(
        texto.len() <= tope,
        "{que}: {} bytes de texto para {} de entrada",
        texto.len(),
        entrada.len()
    );
}

/// `from_slice` con el texto del error acotado (el que ve el usuario).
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

/// Lo que se escribe se vuelve a leer igual.
pub(crate) fn ida_y_vuelta<T>(x: &T)
where
    T: serde::Serialize + serde::de::DeserializeOwned + PartialEq + std::fmt::Debug,
{
    let escrito = serde_json::to_vec(x).expect("lo leído se puede escribir");
    let leido: T = serde_json::from_slice(&escrito).expect("lo escrito se puede leer");
    assert_eq!(x, &leido, "ida y vuelta distinta");
}

/// Como [`ida_y_vuelta`] para lo que no tiene `PartialEq`: la segunda
/// escritura sale igual que la primera.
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

/// Una ruta que `safe_join` acepta queda dentro de `base` y sin `..`.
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

/// Reparte `bytes` según `tag` entre los lectores de JSON y de texto de red.
/// Ninguno entra en pánico con una entrada cualquiera; los que dan un valor lo
/// escriben y lo leen igual; las rutas que salen de ahí no escapan de su base y
/// los textos que devuelven no crecen sin tope.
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

/// `SHA256SUMS`, las dos respuestas de la Launch API (separadas por el primer
/// NUL, o la misma dos veces) y las líneas de progreso de `horizon-prepare`.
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
