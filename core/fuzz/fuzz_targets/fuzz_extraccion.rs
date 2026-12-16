//! Invariante: extraer un `.zip` o un `.tar.gz` (JDK, builds de Horizon,
//! natives, overrides de un modpack, restauración de un backup) no crea,
//! cambia ni borra nada fuera de la carpeta de destino.
//!
//! La entrada son secuencias de entradas de archivo (carpetas, archivos,
//! enlaces simbólicos y duros) con rutas armadas con trozos peligrosos.
//! Se empaquetan como zip y como tar.gz y se extraen con cada extractor;
//! si algo fuera del destino cambia, el objetivo entra en pánico.

#![no_main]

use std::io::Write;
use std::path::{Path, PathBuf};

use arbitrary::Arbitrary;
use libfuzzer_sys::fuzz_target;

const TROZOS: &[&str] = &[
    "a", "b", "x", "l", "l2", "sub", "..", "..", ".", "", "C:", "c:..", "~", "\\", "a\\..",
];

/// Ruta: trozos del repertorio de arriba o el nombre de una entrada anterior
/// (con más trozos detrás), para que haya enlaces a lo ya extraído y archivos
/// que pasen por esos enlaces.
#[derive(Debug, Arbitrary)]
enum Ruta {
    Suelta(Vec<(u8, bool)>),
    Previa(u8, Vec<(u8, bool)>),
}

fn trozos(v: &[(u8, bool)], s: &mut String) {
    for (i, (trozo, barra_doble)) in v.iter().take(4).enumerate() {
        if i > 0 || !s.is_empty() {
            s.push_str(if *barra_doble { "//" } else { "/" });
        }
        s.push_str(TROZOS[*trozo as usize % TROZOS.len()]);
    }
}

impl Ruta {
    fn texto(&self, previos: &[String]) -> String {
        let mut s = String::new();
        match self {
            Ruta::Previa(k, resto) if !previos.is_empty() => {
                s.push_str(&previos[*k as usize % previos.len()]);
                trozos(resto, &mut s);
            }
            Ruta::Previa(_, resto) | Ruta::Suelta(resto) => trozos(resto, &mut s),
        }
        s
    }
}

#[derive(Debug, Arbitrary)]
enum Entrada {
    Dir(Ruta),
    Archivo(Ruta, Vec<u8>),
    Enlace(Ruta, Ruta),
    Duro(Ruta, Ruta),
}

#[derive(Clone, Copy, PartialEq)]
enum Tipo {
    Dir,
    Archivo,
    Enlace,
    Duro,
}

struct Resuelta {
    tipo: Tipo,
    nombre: String,
    destino: String,
    datos: Vec<u8>,
}

fn resolver(entradas: &[Entrada]) -> Vec<Resuelta> {
    let mut previos: Vec<String> = Vec::new();
    let mut out = Vec::new();
    for e in entradas {
        let (tipo, n, t, datos) = match e {
            Entrada::Dir(n) => (Tipo::Dir, n, None, Vec::new()),
            Entrada::Archivo(n, d) => (Tipo::Archivo, n, None, d.clone()),
            Entrada::Enlace(n, t) => (Tipo::Enlace, n, Some(t), Vec::new()),
            Entrada::Duro(n, t) => (Tipo::Duro, n, Some(t), Vec::new()),
        };
        let nombre = n.texto(&previos);
        let destino = t.map(|t| t.texto(&previos)).unwrap_or_default();
        previos.push(nombre.clone());
        out.push(Resuelta {
            tipo,
            nombre,
            destino,
            datos,
        });
    }
    out
}

fn tar_gz(entradas: &[Resuelta]) -> Vec<u8> {
    let mut b = tar::Builder::new(flate2::write::GzEncoder::new(
        Vec::new(),
        flate2::Compression::fast(),
    ));
    for e in entradas {
        let kind = match e.tipo {
            Tipo::Dir => tar::EntryType::Directory,
            Tipo::Archivo => tar::EntryType::Regular,
            Tipo::Enlace => tar::EntryType::Symlink,
            Tipo::Duro => tar::EntryType::Link,
        };
        if e.nombre.len() >= 100 || e.destino.len() >= 100 || e.datos.len() > 4096 {
            continue;
        }
        let mut h = tar::Header::new_gnu();
        h.as_old_mut().name[..e.nombre.len()].copy_from_slice(e.nombre.as_bytes());
        h.as_old_mut().linkname[..e.destino.len()].copy_from_slice(e.destino.as_bytes());
        h.set_entry_type(kind);
        h.set_mode(if e.tipo == Tipo::Dir { 0o755 } else { 0o644 });
        h.set_size(e.datos.len() as u64);
        h.set_cksum();
        b.append(&h, e.datos.as_slice()).unwrap();
    }
    b.into_inner().unwrap().finish().unwrap()
}

fn zip(entradas: &[Resuelta]) -> Vec<u8> {
    let mut z = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    let archivo = zip::write::SimpleFileOptions::default().unix_permissions(0o644);
    let carpeta = zip::write::SimpleFileOptions::default().unix_permissions(0o755);
    for e in entradas {
        match e.tipo {
            Tipo::Dir => {
                let _ = z.add_directory(e.nombre.trim_end_matches('/').to_owned() + "/", carpeta);
            }
            Tipo::Archivo => {
                if z.start_file(e.nombre.as_str(), archivo).is_ok() {
                    z.write_all(&e.datos).unwrap();
                }
            }
            Tipo::Enlace => {
                let _ = z.add_symlink(e.nombre.as_str(), e.destino.as_str(), archivo);
            }
            // El zip no tiene enlaces duros.
            Tipo::Duro => {}
        }
    }
    z.finish().unwrap().into_inner()
}

/// Todo lo que cuelga de `dir` sin seguir enlaces, con su contenido si es archivo.
fn instantanea(base: &Path, dir: &Path, out: &mut Vec<(PathBuf, Vec<u8>)>) {
    for e in std::fs::read_dir(dir).unwrap().flatten() {
        let p = e.path();
        let rel = p.strip_prefix(base).unwrap().to_owned();
        if rel.starts_with("raiz/destino") {
            continue;
        }
        let tipo = e.file_type().unwrap();
        out.push((
            rel,
            if tipo.is_file() {
                std::fs::read(&p).unwrap()
            } else {
                Vec::new()
            },
        ));
        if tipo.is_dir() {
            instantanea(base, &p, out);
        }
    }
}

/// Si `enlaces_dentro`, además todo enlace simbólico del destino apunta dentro
/// o está roto (el extractor de JDK los valida; `tar::unpack` no).
fn extrae(bytes: &[u8], nombre: &str, enlaces_dentro: bool, extractor: impl Fn(&Path, &Path)) {
    let tmp = tempfile::tempdir().unwrap();
    let base = std::fs::canonicalize(tmp.path()).unwrap();
    let destino = base.join("raiz/destino");
    std::fs::create_dir_all(&destino).unwrap();
    // Vecinos del destino que un `..` o un enlace podrían alcanzar.
    for sitio in [base.clone(), base.join("raiz")] {
        std::fs::write(sitio.join("fuera.txt"), b"intacto").unwrap();
        for d in ["a", "b", "x", "l"] {
            std::fs::create_dir(sitio.join(d)).unwrap();
            std::fs::write(sitio.join(d).join("dentro.txt"), b"intacto").unwrap();
        }
    }
    let mut antes = Vec::new();
    instantanea(&base, &base, &mut antes);
    antes.sort();

    let archivo = base.join(nombre);
    std::fs::write(&archivo, bytes).unwrap();
    extractor(&archivo, &destino);
    std::fs::remove_file(&archivo).unwrap();

    let mut despues = Vec::new();
    instantanea(&base, &base, &mut despues);
    despues.sort();
    assert!(
        antes == despues,
        "cambió algo fuera del destino:\nantes: {antes:?}\ndespués: {despues:?}"
    );
    if enlaces_dentro {
        let destino = std::fs::canonicalize(&destino).unwrap();
        let mut dentro = Vec::new();
        enlaces(&destino, &mut dentro);
        for enlace in dentro {
            if let Ok(real) = std::fs::canonicalize(&enlace) {
                assert!(real.starts_with(&destino), "{enlace:?} -> {real:?}");
            }
        }
    }
}

/// Enlaces simbólicos que cuelgan de `dir`, sin seguirlos.
fn enlaces(dir: &Path, out: &mut Vec<PathBuf>) {
    // Una carpeta sin permiso de lectura (modo del archivo) no tiene enlaces que ver.
    let Ok(lista) = std::fs::read_dir(dir) else {
        return;
    };
    for e in lista.flatten() {
        let tipo = e.file_type().unwrap();
        if tipo.is_symlink() {
            out.push(e.path());
        } else if tipo.is_dir() {
            enlaces(&e.path(), out);
        }
    }
}

fuzz_target!(|entradas: Vec<Entrada>| {
    let entradas = resolver(&entradas);
    let tgz = tar_gz(&entradas);
    extrae(&tgz, "jdk.tar.gz", true, lcore::fuzz_hooks::extraer_jdk);
    extrae(
        &tgz,
        "build.tar.gz",
        false,
        lcore::fuzz_hooks::desempaquetar_horizon,
    );
    let z = zip(&entradas);
    extrae(&z, "jdk.zip", true, lcore::fuzz_hooks::extraer_jdk);
    extrae(&z, "natives.zip", true, |a, d| {
        let _ = lcore::install::extract_zip(a, d, &[]);
    });
    // Overrides de un modpack: dos prefijos (el segundo pisa al primero).
    extrae(&z, "modpack.zip", true, |a, d| {
        let prefijos = ["x".to_owned(), "sub".to_owned()];
        lcore::fuzz_hooks::extraer_overrides(a, &prefijos, d);
    });
    // Restauración de un backup: entera y desde una subcarpeta.
    for strip in ["", "x/"] {
        extrae(&z, "backup.zip", true, |a, d| {
            lcore::fuzz_hooks::restaurar_backup(a, d, strip);
        });
    }
});
