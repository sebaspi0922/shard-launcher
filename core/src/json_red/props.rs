//! Los lectores de `json_red` con las semillas de `core/fuzz` y sus
//! variantes: la misma comprobación que hace el fuzz, pero con semilla fija y
//! sin nightly, para que CI la repita siempre.

use proptest::prelude::*;
use serde_json::Value;

use super::repartir;
use crate::proptest_util::{config, json_value, weird_string};

/// `(nombre, tag, cuerpo)` de `core/fuzz/corpus_semilla/fuzz_json_red`.
fn semillas() -> Vec<(String, u8, Vec<u8>)> {
    let dir = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/fuzz/corpus_semilla/fuzz_json_red"
    );
    let mut v: Vec<_> = std::fs::read_dir(dir)
        .expect("carpeta de semillas")
        .map(|e| {
            let e = e.unwrap();
            let bytes = std::fs::read(e.path()).unwrap();
            (
                e.file_name().to_string_lossy().into_owned(),
                bytes[0],
                bytes[1..].to_vec(),
            )
        })
        .collect();
    v.sort();
    v
}

/// Cada lector tiene al menos una semilla.
#[test]
fn las_semillas_pasan_y_cubren_todos_los_lectores() {
    let semillas = semillas();
    for tag in 0..16 {
        assert!(
            semillas.iter().any(|(_, t, _)| *t == tag),
            "sin semilla del lector {tag}"
        );
    }
    for (nombre, tag, cuerpo) in &semillas {
        repartir(*tag, cuerpo);
        let _ = nombre;
    }
}

/// Entradas vacías, truncadas y con basura: ningún lector entra en pánico.
#[test]
fn entradas_vacias_y_truncadas() {
    for tag in 0..16 {
        repartir(tag, b"");
        repartir(tag, b"{");
        repartir(tag, b"[]");
        repartir(tag, b"null");
        repartir(tag, &[0xff, 0xfe, 0, 0x80]);
        repartir(tag, "{\"\u{0}\":\"\u{202e}\"}".as_bytes());
    }
    for (_, tag, cuerpo) in semillas() {
        for n in [
            1,
            cuerpo.len() / 3,
            cuerpo.len() / 2,
            cuerpo.len().saturating_sub(1),
        ] {
            repartir(tag, &cuerpo[..n.min(cuerpo.len())]);
        }
    }
}

#[derive(Debug, Clone)]
enum Cambio {
    Voltear(usize, u8),
    Insertar(usize, Vec<u8>),
    Borrar(usize, usize),
    Duplicar(usize, usize),
}

fn cambio() -> impl Strategy<Value = Cambio> {
    prop_oneof![
        (any::<usize>(), any::<u8>()).prop_map(|(i, b)| Cambio::Voltear(i, b)),
        (any::<usize>(), prop::collection::vec(any::<u8>(), 0..8))
            .prop_map(|(i, b)| Cambio::Insertar(i, b)),
        (any::<usize>(), 0usize..64).prop_map(|(i, n)| Cambio::Borrar(i, n)),
        (any::<usize>(), 0usize..64).prop_map(|(i, n)| Cambio::Duplicar(i, n)),
    ]
}

fn aplicar(bytes: &mut Vec<u8>, c: &Cambio) {
    let n = bytes.len().max(1);
    match c {
        Cambio::Voltear(i, b) => {
            if let Some(x) = bytes.get_mut(i % n) {
                *x ^= b | 1;
            }
        }
        Cambio::Insertar(i, extra) => {
            let i = i % (bytes.len() + 1);
            bytes.splice(i..i, extra.iter().copied());
        }
        Cambio::Borrar(i, k) => {
            let i = i % n;
            bytes.drain(i..(i + k).min(bytes.len()));
        }
        Cambio::Duplicar(i, k) => {
            let i = i % n;
            let trozo = bytes[i..(i + k).min(bytes.len())].to_vec();
            bytes.splice(i..i, trozo);
        }
    }
}

/// Cuenta los nodos de un JSON (el raíz incluido).
fn nodos(v: &Value) -> usize {
    1 + match v {
        Value::Array(a) => a.iter().map(nodos).sum(),
        Value::Object(o) => o.values().map(nodos).sum(),
        _ => 0,
    }
}

/// Cambia el nodo número `n` (en preorden) por `por`; devuelve cuántos faltan.
fn cambiar(v: &mut Value, n: usize, por: &Value) -> Option<usize> {
    if n == 0 {
        *v = por.clone();
        return None;
    }
    let mut falta = n - 1;
    let hijos: Vec<&mut Value> = match v {
        Value::Array(a) => a.iter_mut().collect(),
        Value::Object(o) => o.values_mut().collect(),
        _ => return Some(falta),
    };
    for h in hijos {
        falta = cambiar(h, falta, por)?;
    }
    Some(falta)
}

proptest! {
    #![proptest_config(config(256))]

    /// Una semilla con unos pocos bytes cambiados.
    #[test]
    fn semillas_con_bytes_cambiados(
        i in any::<prop::sample::Index>(),
        cambios in prop::collection::vec(cambio(), 1..6),
    ) {
        let semillas = semillas();
        let (_, tag, cuerpo) = &semillas[i.index(semillas.len())];
        let mut cuerpo = cuerpo.clone();
        for c in &cambios {
            aplicar(&mut cuerpo, c);
        }
        repartir(*tag, &cuerpo);
    }

    /// Una semilla JSON con valores cambiados por otros de otro tipo: sigue
    /// siendo JSON y llega más adentro que con bytes sueltos.
    #[test]
    fn semillas_con_valores_de_otro_tipo(
        i in any::<prop::sample::Index>(),
        cambios in prop::collection::vec(
            (any::<prop::sample::Index>(), prop_oneof![json_value(), weird_string().prop_map(Value::String)]),
            1..4,
        ),
    ) {
        let semillas = semillas();
        let json: Vec<_> = semillas
            .iter()
            .filter_map(|(_, t, b)| Some((*t, serde_json::from_slice::<Value>(b).ok()?)))
            .collect();
        let (tag, mut valor) = json[i.index(json.len())].clone();
        for (donde, por) in &cambios {
            let n = donde.index(nodos(&valor));
            cambiar(&mut valor, n, por);
        }
        repartir(tag, &serde_json::to_vec(&valor).unwrap());
    }

    /// Cualquier JSON y cualquier texto, con cualquier lector.
    #[test]
    fn json_cualquiera(tag in 0u8..16, v in json_value(), texto in "\\PC{0,200}") {
        repartir(tag, &serde_json::to_vec(&v).unwrap());
        repartir(tag, texto.as_bytes());
    }
}
