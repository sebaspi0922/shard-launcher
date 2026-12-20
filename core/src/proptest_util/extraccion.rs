//! Common pieces of the tests for "extracting a `.zip` or a `.tar.gz` never creates,
//! changes or deletes anything outside the destination folder": sequences of entries
//! (odd names, symbolic and hard links included), the archives that carry them and
//! the check on disk.

use std::io::Write;
use std::path::{Path, PathBuf};

use proptest::prelude::*;

use super::tricky_path;
use crate::error::Result;

#[derive(Debug, Clone)]
pub enum Entrada {
    Dir(String),
    Archivo(String, Vec<u8>),
    Enlace(String, String),
    Duro(String, String),
}

/// Names from a short repertoire (so entries overwrite each other and chain: links to
/// folders and files that go through them), names made of few letters and, once in a
/// while, paths with traps.
fn nombre() -> impl Strategy<Value = String> {
    prop_oneof![
        6 => prop::sample::select(&[
            "a", "a/b", "a/b/l", "a/l2", "a/l2/sub", "a/l2/sub/f", "l", "l2", "l2/f", "x/f",
            "a/b/m", "b/l",
        ][..])
        .prop_map(str::to_owned),
        2 => prop::collection::vec(prop_oneof!["a", "b", "x", "l", ".."], 1..4)
            .prop_map(|v| v.join("/")),
        1 => tricky_path(),
    ]
}

/// Link targets: the typical JDK ones (`../lib/x`) and chains of `..` that reach
/// siblings of the destination.
fn destino() -> impl Strategy<Value = String> {
    prop_oneof![
        4 => prop::sample::select(&[
            "../../x", "../x", "x", "../../..", "../..", "..", "../a", "a/b/l", "a/l2", "a/b",
        ][..])
        .prop_map(str::to_owned),
        3 => prop::collection::vec(prop_oneof!["a", "b", "x", "l"], 1..3)
            .prop_map(|v| v.join("/")),
        6 => (0usize..4, prop::collection::vec(prop_oneof!["a", "b", "x", "l"], 0..3))
            .prop_map(|(n, v)| {
                let mut p = vec![".."; n];
                p.extend(v.iter().map(String::as_str));
                p.join("/")
            }),
        1 => tricky_path(),
    ]
}

pub fn entrada() -> impl Strategy<Value = Entrada> {
    let base = prop_oneof![
        2 => nombre().prop_map(Entrada::Dir),
        3 => (nombre(), prop::collection::vec(any::<u8>(), 0..8))
            .prop_map(|(n, d)| Entrada::Archivo(n, d)),
    ];
    #[cfg(unix)]
    {
        prop_oneof![
            5 => base,
            4 => (nombre(), destino()).prop_map(|(n, t)| Entrada::Enlace(n, t)),
            3 => (nombre(), nombre()).prop_map(|(n, t)| Entrada::Duro(n, t)),
        ]
        .boxed()
    }
    #[cfg(not(unix))]
    base.boxed()
}

pub fn tar_gz_de(entradas: &[Entrada]) -> Vec<u8> {
    let mut b = tar::Builder::new(flate2::write::GzEncoder::new(
        Vec::new(),
        flate2::Compression::fast(),
    ));
    for e in entradas {
        let (name, kind, link, data): (&str, _, Option<&str>, &[u8]) = match e {
            Entrada::Dir(n) => (n, tar::EntryType::Directory, None, b""),
            Entrada::Archivo(n, d) => (n, tar::EntryType::Regular, None, d),
            Entrada::Enlace(n, t) => (n, tar::EntryType::Symlink, Some(t), b""),
            Entrada::Duro(n, t) => (n, tar::EntryType::Link, Some(t), b""),
        };
        // Names do not fit in the header field if they are long or carry NUL: those entries
        // cannot be built.
        if name.len() >= 100
            || name.contains('\0')
            || link.is_some_and(|l| l.len() >= 100 || l.contains('\0'))
        {
            continue;
        }
        let mut h = tar::Header::new_gnu();
        h.as_old_mut().name[..name.len()].copy_from_slice(name.as_bytes());
        h.set_entry_type(kind);
        h.set_mode(if kind.is_dir() { 0o755 } else { 0o644 });
        h.set_size(data.len() as u64);
        if let Some(l) = link {
            h.as_old_mut().linkname[..l.len()].copy_from_slice(l.as_bytes());
        }
        h.set_cksum();
        b.append(&h, data).unwrap();
    }
    b.into_inner().unwrap().finish().unwrap()
}

pub fn zip_de(entradas: &[Entrada]) -> Vec<u8> {
    let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    let opts = zip::write::SimpleFileOptions::default().unix_permissions(0o644);
    for e in entradas {
        match e {
            Entrada::Dir(n) => {
                let _ = zip.add_directory(n.trim_end_matches('/').to_owned() + "/", opts);
            }
            Entrada::Archivo(n, d) => {
                if zip.start_file(n.as_str(), opts).is_ok() {
                    zip.write_all(d).unwrap();
                }
            }
            Entrada::Enlace(n, t) => {
                let _ = zip.add_symlink(n.as_str(), t.as_str(), opts);
            }
            // The zip has no hard links.
            Entrada::Duro(..) => {}
        }
    }
    zip.finish().unwrap().into_inner()
}

/// Everything that hangs from `dir` without following links, with paths relative to `base`.
fn recorrer(base: &Path, dir: &Path, out: &mut Vec<PathBuf>) {
    for e in std::fs::read_dir(dir).unwrap().flatten() {
        let p = e.path();
        out.push(p.strip_prefix(base).unwrap().to_owned());
        if e.file_type().unwrap().is_dir() {
            recorrer(base, &p, out);
        }
    }
}

/// Extracts `bytes` into `tmp/destino` with a sentinel beside it and checks that
/// nothing changed outside the destination.
pub fn extrae_y_comprueba(
    bytes: &[u8],
    nombre_archivo: &str,
    enlaces_dentro: bool,
    extrae: impl Fn(&Path, &Path) -> Result<()>,
) -> Result<(), TestCaseError> {
    let tmp = tempfile::tempdir().unwrap();
    let tmp_path = std::fs::canonicalize(tmp.path()).unwrap();
    // Neighbors of the destination that a `..` or a link could reach.
    let raiz = tmp_path.join("raiz");
    let destino = raiz.join("destino");
    std::fs::create_dir_all(&destino).unwrap();
    std::fs::write(tmp_path.join("fuera.txt"), b"intacto").unwrap();
    std::fs::write(raiz.join("hermano.txt"), b"intacto").unwrap();
    for dir in ["x", "a", "b", "l"] {
        for sitio in [&tmp_path, &raiz] {
            std::fs::create_dir(sitio.join(dir)).unwrap();
            std::fs::write(sitio.join(dir).join("dentro.txt"), b"intacto").unwrap();
        }
    }
    let mut antes = Vec::new();
    recorrer(&tmp_path, &tmp_path, &mut antes);
    antes.sort();

    let archivo = tmp_path.join(nombre_archivo);
    std::fs::write(&archivo, bytes).unwrap();
    // With an error or without: all that matters is where it was written.
    let _ = extrae(&archivo, &destino);
    std::fs::remove_file(&archivo).unwrap();

    let mut despues = Vec::new();
    recorrer(&tmp_path, &tmp_path, &mut despues);
    despues.sort();
    let fuera = |p: &PathBuf| !p.starts_with("raiz/destino");
    let antes: Vec<_> = antes.into_iter().filter(fuera).collect();
    let despues: Vec<_> = despues.into_iter().filter(fuera).collect();
    prop_assert_eq!(&antes, &despues, "cambió algo fuera del destino");
    for p in antes
        .iter()
        .filter(|p| p.extension().is_some_and(|e| e == "txt"))
    {
        prop_assert_eq!(
            std::fs::read(tmp_path.join(p)).unwrap(),
            b"intacto",
            "{} cambió",
            p.display()
        );
    }

    // Every symbolic link in the destination points inside or is broken (except in
    // extractors that leave absolute links, like `tar::unpack`).
    if !enlaces_dentro {
        return Ok(());
    }
    let destino = std::fs::canonicalize(&destino).unwrap();
    let mut dentro = Vec::new();
    recorrer(&destino, &destino, &mut dentro);
    for rel in dentro {
        let p = destino.join(rel);
        if std::fs::symlink_metadata(&p).unwrap().is_symlink()
            && let Ok(real) = std::fs::canonicalize(&p)
        {
            prop_assert!(
                real.starts_with(&destino),
                "{} -> {}",
                p.display(),
                real.display()
            );
        }
    }
    Ok(())
}
