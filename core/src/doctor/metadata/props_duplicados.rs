//! Propiedades de los mods duplicados: el loader se queda con una copia y las
//! demás no deben generar ningún otro aviso (#27); la copia que se conserva
//! es la de versión más alta, la ilegible cuenta como la más vieja y el
//! resultado no depende del orden de los jars (#97).

use std::io::Cursor;

use proptest::prelude::*;
use serde_json::json;

use super::tests::jar;
use super::*;
use crate::proptest_util::config;

/// Formato de metadatos con el que se escribe cada jar (y loader de la instancia).
#[derive(Debug, Clone, Copy)]
enum Formato {
    Fabric,
    Quilt,
    Forge,
}

impl Formato {
    fn loader(self) -> LoaderKind {
        match self {
            Formato::Fabric => LoaderKind::Fabric,
            Formato::Quilt => LoaderKind::Quilt,
            Formato::Forge => LoaderKind::Forge,
        }
    }

    fn target(self) -> Target<'static> {
        Target {
            mc: "1.20.1",
            loader: self.loader(),
            loader_version: Some("47.1.0"),
        }
    }
}

/// Rango de versiones de una regla `depends` o `breaks`.
#[derive(Debug, Clone, Copy)]
enum Rango {
    Cualquiera,
    Menor(u8),
    Desde(u8),
}

impl Rango {
    fn fabric(self) -> String {
        match self {
            Rango::Cualquiera => "*".into(),
            Rango::Menor(n) => format!("<{n}"),
            Rango::Desde(n) => format!(">={n}"),
        }
    }

    fn maven(self) -> String {
        match self {
            Rango::Cualquiera => "[0,)".into(),
            Rango::Menor(n) => format!("(,{n})"),
            Rango::Desde(n) => format!("[{n},)"),
        }
    }
}

/// Lo que declara un jar: un mod con sus reglas.
#[derive(Debug, Clone)]
struct Mod {
    id: String,
    version: String,
    depends: Vec<(&'static str, Rango)>,
    breaks: Vec<(&'static str, Rango)>,
}

/// Escribe el jar de `m` con los metadatos de `formato` y lo lee como el doctor.
fn leer(formato: Formato, file: &str, m: &Mod) -> JarMeta {
    let entries: Vec<(&str, String)> = match formato {
        Formato::Fabric => {
            let reglas = |v: &[(&str, Rango)]| {
                v.iter()
                    .map(|(id, r)| ((*id).to_owned(), json!(r.fabric())))
                    .collect::<serde_json::Map<_, _>>()
            };
            vec![(
                "fabric.mod.json",
                json!({"id": m.id, "version": m.version,
                       "depends": reglas(&m.depends), "breaks": reglas(&m.breaks)})
                .to_string(),
            )]
        }
        Formato::Quilt => {
            let reglas = |v: &[(&str, Rango)]| {
                v.iter()
                    .map(|(id, r)| json!({"id": id, "versions": r.fabric()}))
                    .collect::<Vec<_>>()
            };
            vec![(
                "quilt.mod.json",
                json!({"quilt_loader": {"id": m.id, "version": m.version,
                       "depends": reglas(&m.depends), "breaks": reglas(&m.breaks)}})
                .to_string(),
            )]
        }
        Formato::Forge => {
            let mut toml = format!("[[mods]]\nmodId=\"{}\"\nversion=\"{}\"\n", m.id, m.version);
            for (tipo, reglas) in [("required", &m.depends), ("incompatible", &m.breaks)] {
                for (id, r) in reglas {
                    toml.push_str(&format!(
                        "[[dependencies.{}]]\nmodId=\"{id}\"\ntype=\"{tipo}\"\nversionRange=\"{}\"\n",
                        m.id,
                        r.maven()
                    ));
                }
            }
            vec![("META-INF/mods.toml", toml)]
        }
    };
    let entries: Vec<(&str, &[u8])> = entries.iter().map(|(n, t)| (*n, t.as_bytes())).collect();
    read_archive(Cursor::new(jar(&entries)), file, true)
}

fn rango() -> impl Strategy<Value = Rango> {
    prop_oneof![
        Just(Rango::Cualquiera),
        (0u8..9).prop_map(Rango::Menor),
        (0u8..9).prop_map(Rango::Desde),
    ]
}

/// Ids a los que apuntan las reglas: el mod duplicado, otros mods instalados
/// y uno que no está.
const OBJETIVOS: &[&str] = &["m", "o0", "o1", "o2", "fantasma"];

fn reglas() -> impl Strategy<Value = Vec<(&'static str, Rango)>> {
    prop::collection::vec((prop::sample::select(OBJETIVOS), rango()), 0..3).prop_map(|mut v| {
        // Un id no se repite dentro de depends o de breaks.
        v.sort_by_key(|(id, _)| *id);
        v.dedup_by_key(|(id, _)| *id);
        v
    })
}

/// Versiones de las copias: legibles (con o sin ceros finales) e ilegibles.
fn version_de_copia() -> impl Strategy<Value = String> {
    prop_oneof![
        3 => "[0-9]{1,2}(\\.[0-9]{1,2}){0,2}",
        1 => "[a-z]{1,4}",
        1 => Just(String::new()),
    ]
}

/// Una copia de `m` (sin su archivo) con reglas hacia otros mods.
fn copia() -> impl Strategy<Value = Mod> {
    (version_de_copia(), reglas(), reglas()).prop_map(|(version, depends, breaks)| Mod {
        id: "m".into(),
        version,
        depends,
        breaks,
    })
}

/// Otro mod instalado (`o0`, `o1`…), de versión pequeña y con reglas hacia cualquiera.
fn otro(i: usize) -> impl Strategy<Value = Mod> {
    (0u8..9, reglas(), reglas()).prop_map(move |(v, depends, breaks)| Mod {
        id: format!("o{i}"),
        version: v.to_string(),
        depends,
        breaks,
    })
}

fn formato() -> impl Strategy<Value = Formato> {
    prop_oneof![
        Just(Formato::Fabric),
        Just(Formato::Quilt),
        Just(Formato::Forge)
    ]
}

/// Todo lo que un diagnóstico dice de archivos y ids.
fn menciones(d: &Diagnosis) -> impl Iterator<Item = &str> {
    d.culprit
        .as_deref()
        .into_iter()
        .chain(d.params.values().map(String::as_str))
}

proptest! {
    #![proptest_config(config(48))]

    /// #27: con k >= 2 copias de un mod, `check` avisa una sola vez del
    /// duplicado y, aparte de eso, da lo mismo que si solo estuviera la copia
    /// que el loader conserva: las descartadas no arrastran avisos.
    #[test]
    fn la_copia_descartada_no_genera_mas_avisos(
        formato in formato(),
        copias in prop::collection::vec(copia(), 2..5),
        otros in (0usize..3).prop_flat_map(|n| (0..n).map(otro).collect::<Vec<_>>()),
    ) {
        let t = formato.target();
        let ficheros: Vec<String> = (0..copias.len()).map(|i| format!("m{i}.jar")).collect();
        let de_otros: Vec<JarMeta> = otros
            .iter()
            .map(|o| leer(formato, &format!("{}.jar", o.id), o))
            .collect();
        let mut jars: Vec<JarMeta> = copias
            .iter()
            .zip(&ficheros)
            .map(|(c, f)| leer(formato, f, c))
            .collect();
        jars.extend(de_otros.iter().cloned());

        // Se conserva la de versión más alta (la ilegible, la más baja; a
        // igualdad, la de nombre mayor).
        let clave = |i: usize| (Version::parse(&copias[i].version), ficheros[i].as_str());
        let ganadora = (0..copias.len()).max_by_key(|&i| clave(i)).unwrap();

        let todos = check(&jars, &t, &[]);
        let (duplicados, resto): (Vec<_>, Vec<_>) =
            todos.iter().cloned().partition(|d| d.kind == "duplicate_mods");
        prop_assert_eq!(duplicados.len(), 1, "{:?}", todos);
        prop_assert_eq!(duplicados[0].culprit.as_deref(), Some("m"));
        prop_assert_ne!(
            &duplicados[0].fix,
            &Some(FixAction::DisableMod { file_name: ficheros[ganadora].clone() })
        );

        let mut sola = vec![leer(formato, &ficheros[ganadora], &copias[ganadora])];
        sola.extend(de_otros);
        let esperado = check(&sola, &t, &[]);
        prop_assert_eq!(&resto, &esperado);
        for d in &resto {
            for perdida in ficheros.iter().filter(|f| **f != ficheros[ganadora]) {
                prop_assert!(
                    menciones(d).all(|m| m != perdida),
                    "{} nombra la copia descartada {perdida}", d.kind
                );
            }
        }
    }

    /// #97: la copia que se conserva es siempre una de versión máxima entre
    /// las legibles (la ilegible solo gana si no hay ninguna legible) y no
    /// depende del orden en que lleguen los jars.
    #[test]
    fn la_copia_que_se_conserva_no_depende_del_orden(
        versiones in prop::collection::vec(
            prop_oneof![
                "[0-9]{1,2}(\\.[0-9]{1,2}){0,2}",
                "[a-z]{1,4}",
                Just(String::new()),
                Just("1.2".to_owned()),
                Just("1.2.0".to_owned()),
                Just("1.2.0+build.7".to_owned()),
                Just("1.2.0-beta.1".to_owned()),
            ],
            2..6,
        ),
        orden in Just((0usize..6).collect::<Vec<_>>()).prop_shuffle(),
    ) {
        // `observador` rompe con cualquier `m`: el otro archivo que nombra su
        // aviso es la copia que el loader conserva.
        let observador = leer(Formato::Fabric, "observador.jar", &Mod {
            id: "observador".into(),
            version: "1".into(),
            depends: Vec::new(),
            breaks: vec![("m", Rango::Cualquiera)],
        });
        let t = Formato::Fabric.target();
        let conservada = |orden: &[usize]| {
            let mut jars: Vec<JarMeta> = orden
                .iter()
                .map(|&i| {
                    let m = Mod { id: "m".into(), version: versiones[i].clone(), depends: Vec::new(), breaks: Vec::new() };
                    leer(Formato::Fabric, &format!("copia{i}.jar"), &m)
                })
                .collect();
            jars.push(observador.clone());
            let ds = check(&jars, &t, &[]);
            let dup = ds.iter().find(|d| d.kind == "duplicate_mods").cloned();
            let otro = ds.iter().find(|d| d.kind == "incompatible_mods")
                .and_then(|d| d.params.get("other_file").cloned());
            (dup, otro)
        };
        let base: Vec<usize> = (0..versiones.len()).collect();
        let en_orden: Vec<usize> = orden.iter().copied().filter(|&i| i < versiones.len()).collect();
        let (dup, otro) = conservada(&base);
        let ganadora = otro.expect("el observador nombra la copia conservada");
        let i: usize = ganadora.trim_start_matches("copia").trim_end_matches(".jar").parse().unwrap();
        // Ninguna copia legible tiene versión mayor que la conservada.
        let v = |i: usize| Version::parse(&versiones[i]);
        for j in 0..versiones.len() {
            prop_assert!(v(j) <= v(i), "{:?} gana a la conservada {:?}", versiones[j], versiones[i]);
        }
        // Y el aviso nunca propone quitarla.
        let dup = dup.unwrap();
        prop_assert_ne!(&dup.fix, &Some(FixAction::DisableMod { file_name: ganadora.clone() }));
        // Mismo resultado con los jars en otro orden.
        prop_assert_eq!(conservada(&en_orden), (Some(dup), Some(ganadora)));
    }
}
