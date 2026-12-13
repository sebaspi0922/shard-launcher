//! Propiedades de `analyze`: una misma causa no sale dos veces, la cuente el
//! log del loader, los metadatos de los jars o los dos (#67).

use std::io::Cursor;

use proptest::prelude::*;
use serde_json::json;

use super::metadata::{read_archive, tests::fabric_jar};
use super::*;
use crate::proptest_util::config;

/// Una pareja de mods: `a` declara `breaks` contra `b`, que está instalado
/// con una versión dentro del rango.
#[derive(Debug, Clone)]
struct Pareja {
    a: String,
    b: String,
    version_a: String,
    version_b: u8,
    /// Cómo se escribe el rango en `breaks` (siempre incluye `version_b`).
    rango: u8,
}

impl Pareja {
    fn predicado(&self) -> String {
        let v = self.version_b;
        match self.rango % 4 {
            0 => format!("<={v}"),
            1 => format!("<{}", v + 1),
            2 => format!(">={v}"),
            _ => "*".into(),
        }
    }

    /// Los dos jars, como los lee el doctor.
    fn jars(&self) -> [JarMeta; 2] {
        let leer = |file: &str, meta: serde_json::Value| {
            read_archive(Cursor::new(fabric_jar(meta)), file, true)
        };
        [
            leer(
                &format!("{}.jar", self.a),
                json!({"id": self.a, "version": self.version_a, "breaks": {self.b.as_str(): self.predicado()}}),
            ),
            leer(
                &format!("{}.jar", self.b),
                json!({"id": self.b, "version": self.version_b.to_string()}),
            ),
        ]
    }

    /// La línea con la que Fabric rechaza la pareja.
    fn linea_del_log(&self) -> String {
        format!(
            "\t - Mod 'Mod {a}' ({a}) {va} is incompatible with version {vb} or earlier of mod 'Mod {b}' ({b}), yet a conflicting version is present: {vb}!\n",
            a = self.a,
            b = self.b,
            va = self.version_a,
            vb = self.version_b,
        )
    }
}

/// Parejas con ids distintos entre sí: `a<i>_…` rompe con `b<i>_…`.
fn parejas() -> impl Strategy<Value = Vec<Pareja>> {
    prop::collection::vec(
        (
            "[a-z][a-z0-9_]{1,8}",
            "[a-z][a-z0-9_]{1,8}",
            "[0-9]{1,2}(\\.[0-9]{1,2}){0,2}",
            0u8..9,
            any::<u8>(),
        ),
        1..4,
    )
    .prop_map(|v| {
        v.into_iter()
            .enumerate()
            .map(|(i, (a, b, version_a, version_b, rango))| Pareja {
                a: format!("a{i}_{a}"),
                b: format!("b{i}_{b}"),
                version_a,
                version_b,
                rango,
            })
            .collect()
    })
}

proptest! {
    #![proptest_config(config(64))]

    /// Cada pareja que se rompe sale una sola vez: con el log de Fabric (que
    /// solo nombra la primera) la causa llega por el log y no se repite desde
    /// los metadatos; sin log, solo desde los metadatos. El culpable es siempre
    /// quien declara el `breaks`, y añadir o quitar el log no cambia cuántos
    /// diagnósticos hay, solo de dónde sale el de la primera pareja.
    #[test]
    fn el_mismo_breaks_no_sale_dos_veces(
        parejas in parejas(),
        con_log in any::<bool>(),
        con_cabecera in any::<bool>(),
        suelto in prop::option::of("[a-z][a-z0-9_]{1,8}"),
    ) {
        let mut input = DoctorInput {
            loader: LoaderKind::Fabric,
            mc: Some("1.20.1".into()),
            ..DoctorInput::default()
        };
        let mut jars: Vec<JarMeta> = parejas.iter().flat_map(Pareja::jars).collect();
        if let Some(id) = &suelto {
            // Un mod sin relación con nadie.
            jars.push(read_archive(
                Cursor::new(fabric_jar(json!({"id": format!("z_{id}"), "version": "1"}))),
                "suelto.jar",
                true,
            ));
        }
        input.jars = Some(jars);
        if con_log {
            let mut texto = String::new();
            if con_cabecera {
                texto.push_str("[main/ERROR]: Incompatible mods found!\nnet.fabricmc.loader.impl.FormattedException: Some of your mods are incompatible with the game or each other!\n");
            }
            texto.push_str(&parejas[0].linea_del_log());
            input.crash_text = Some(texto);
        }

        let ds = analyze(&input);
        let kinds: Vec<&str> = ds.iter().map(|d| d.kind.as_str()).collect();
        prop_assert_eq!(ds.len(), parejas.len(), "{:?}", kinds);

        let mut culpables: Vec<&str> = ds.iter().filter_map(|d| d.culprit.as_deref()).collect();
        culpables.sort();
        let mut declarantes: Vec<&str> = parejas.iter().map(|p| p.a.as_str()).collect();
        declarantes.sort();
        prop_assert_eq!(culpables, declarantes);

        let de_la_primera = ds.iter().find(|d| d.culprit.as_deref() == Some(parejas[0].a.as_str())).unwrap();
        let esperado = if con_log { "dependency_version_mismatch" } else { "incompatible_mods" };
        prop_assert_eq!(de_la_primera.kind.as_str(), esperado);
        for p in &parejas[1..] {
            let d = ds.iter().find(|d| d.culprit.as_deref() == Some(p.a.as_str())).unwrap();
            prop_assert_eq!(d.kind.as_str(), "incompatible_mods");
        }
    }
}
