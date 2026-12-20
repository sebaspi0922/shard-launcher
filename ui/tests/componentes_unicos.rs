//! Each exported Slint component has a single definition: two files with a different
//! `Panel` or `Tag` end up painting each screen their own way and you have to remember which
//! one to import. (Components without `export` belong to their file and may repeat a name.)

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

fn slints(dir: &Path, out: &mut Vec<PathBuf>) {
    for e in std::fs::read_dir(dir).unwrap().flatten() {
        let p = e.path();
        if p.is_dir() {
            slints(&p, out);
        } else if p.extension().is_some_and(|x| x == "slint") {
            out.push(p);
        }
    }
}

/// Names of the exported components (they start at column 0) and where they are declared,
/// from all the .slint files at once.
fn declarados(raiz: &Path) -> BTreeMap<String, Vec<String>> {
    let mut archivos = Vec::new();
    slints(raiz, &mut archivos);
    archivos.sort();
    let mut mapa: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for p in archivos {
        let rel = p
            .strip_prefix(raiz)
            .unwrap()
            .to_string_lossy()
            .replace('\\', "/");
        for (n, linea) in std::fs::read_to_string(&p).unwrap().lines().enumerate() {
            if let Some(resto) = linea.strip_prefix("export component ") {
                let nombre = resto
                    .split(|c: char| !c.is_alphanumeric() && c != '_')
                    .next()
                    .unwrap_or("");
                if !nombre.is_empty() {
                    mapa.entry(nombre.to_string())
                        .or_default()
                        .push(format!("{rel}:{}", n + 1));
                }
            }
        }
    }
    mapa
}

#[test]
fn ningun_componente_de_slint_se_declara_dos_veces() {
    let raiz = Path::new(env!("CARGO_MANIFEST_DIR")).join("slint");
    let mapa = declarados(&raiz);
    // If the walk does not see the usual components, the test proves nothing.
    for conocido in ["Panel", "Tag", "FormDialog"] {
        assert!(mapa.contains_key(conocido), "no se encontró {conocido}");
    }
    let repetidos: Vec<String> = mapa
        .iter()
        .filter(|(_, sitios)| sitios.len() > 1)
        .map(|(nombre, sitios)| format!("{nombre}: {}", sitios.join(", ")))
        .collect();
    assert!(
        repetidos.is_empty(),
        "componentes declarados más de una vez:\n{}",
        repetidos.join("\n")
    );
}
