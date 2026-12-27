//! Round trip of a backup: creating it and restoring it entirely over the same `game/`
//! leaves the tree as it was, including what the backup never stores (`logs/`,
//! `crash-reports/`, `*.tmp` at any depth, non-UTF-8 names and the links it omits).
//!
//! Internal links: a link to a file inside `game/` is stored as a copy and comes back as
//! a normal file with the same content; that stays out of the equality (it is checked
//! separately), like a link to a folder outside, which comes back as a copied folder. A
//! link to a folder inside is not stored and comes back as it was, like the rest of what
//! is omitted.

mod comun;

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use comun::abrir_con_instancia;
use lcore::Core;
use lcore::backup::{BackupRequest, RestoreMode};
use proptest::prelude::*;
use proptest::sample::Index;
use proptest::test_runner::{Config, RngSeed};

fn config(cases: u32) -> Config {
    Config {
        cases,
        rng_seed: RngSeed::Fixed(0x53_4841_5244),
        failure_persistence: None,
        ..Config::default()
    }
}

/// Name bases: Unicode, and distinct even when case is ignored.
const BASES: [&str; 6] = ["mundo", "Ñandú", "日本語", "café", "😀", "config"];

/// Capturas shows and sorts by the date of the file: restoring everything does not make all the
/// screenshots from today.
#[tokio::test]
async fn restoring_keeps_the_dates_of_the_screenshots() {
    let dir = tempfile::tempdir().unwrap();
    let (core, id) = abrir_con_instancia(dir.path()).await;
    let shots = core.instance_game_dir(&id).unwrap().join("screenshots");
    fs::create_dir_all(&shots).unwrap();
    // 1 March and 15 August 2026.
    for (name, secs) in [
        ("2026-03-01_10.00.00.png", 1_772_359_200),
        ("2026-08-15_21.30.00.png", 1_786_829_400),
    ] {
        fs::write(shots.join(name), "img").unwrap();
        let taken = std::time::UNIX_EPOCH + std::time::Duration::from_secs(secs);
        let file = fs::File::options().write(true).open(shots.join(name));
        file.unwrap().set_modified(taken).unwrap();
    }
    // The day, so that neither the zip's precision nor the time zone matters.
    let days = |list: Vec<lcore::world::ScreenshotInfo>| -> Vec<(String, i64)> {
        list.into_iter()
            .map(|s| (s.file, (s.modified.unwrap() + 43_200) / 86_400))
            .collect()
    };
    let before = days(core.list_screenshots(&id).await.unwrap());
    let backup = core
        .create_backup(&id, BackupRequest::default())
        .await
        .unwrap();
    core.restore_backup(&id, &backup.id, RestoreMode::Full)
        .await
        .unwrap();
    assert_eq!(days(core.list_screenshots(&id).await.unwrap()), before);
}

#[derive(Debug, Clone)]
enum Nodo {
    Archivo(Vec<u8>),
    /// Hijos: (base, acaba en `.tmp`, nodo).
    Carpeta(Vec<(usize, bool, Nodo)>),
}

fn hijos() -> impl Strategy<Value = Vec<(usize, bool, Nodo)>> {
    let hoja = prop::collection::vec(any::<u8>(), 0..12).prop_map(Nodo::Archivo);
    let nodo = hoja.prop_recursive(3, 24, 4, |dentro| {
        prop::collection::vec((0..BASES.len(), prop::bool::weighted(0.25), dentro), 0..4)
            .prop_map(Nodo::Carpeta)
    });
    prop::collection::vec((0..BASES.len(), prop::bool::weighted(0.25), nodo), 0..6)
}

/// Creates the tree and records its folders and files.
fn crear(
    dir: &Path,
    hijos: &[(usize, bool, Nodo)],
    carpetas: &mut Vec<PathBuf>,
    archivos: &mut Vec<PathBuf>,
) {
    for (i, (base, tmp, nodo)) in hijos.iter().enumerate() {
        let ext = if *tmp { ".tmp" } else { "" };
        let p = dir.join(format!("{}{i}{ext}", BASES[*base]));
        match nodo {
            Nodo::Archivo(bytes) => {
                fs::write(&p, bytes).unwrap();
                archivos.push(p);
            }
            Nodo::Carpeta(h) => {
                fs::create_dir(&p).unwrap();
                carpetas.push(p.clone());
                crear(&p, h, carpetas, archivos);
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Tipo {
    Carpeta,
    Archivo(Vec<u8>),
    Enlace(PathBuf),
}

/// All of `game/` without following links, with relative paths.
fn foto(game: &Path) -> BTreeMap<PathBuf, Tipo> {
    fn go(base: &Path, dir: &Path, out: &mut BTreeMap<PathBuf, Tipo>) {
        for e in fs::read_dir(dir).unwrap() {
            let p = e.unwrap().path();
            let rel = p.strip_prefix(base).unwrap().to_path_buf();
            let meta = fs::symlink_metadata(&p).unwrap();
            if meta.file_type().is_symlink() {
                out.insert(rel, Tipo::Enlace(fs::read_link(&p).unwrap()));
            } else if meta.is_dir() {
                out.insert(rel, Tipo::Carpeta);
                go(base, &p, out);
            } else {
                out.insert(rel, Tipo::Archivo(fs::read(&p).unwrap()));
            }
        }
    }
    let mut out = BTreeMap::new();
    go(game, game, &mut out);
    out
}

/// What can only be created on Unix, each thing in a random folder of the tree.
#[derive(Debug, Clone)]
struct Extras {
    /// Folder with a non-UTF-8 name (and a file inside).
    no_utf8: Option<Index>,
    /// Enlace a un archivo de fuera de `game/`.
    enlace_fuera: Option<Index>,
    /// Link to a folder inside (it is not stored).
    enlace_carpeta: Option<(Index, Index)>,
    /// Link to a file inside (it comes back as a copy).
    enlace_archivo: Option<(Index, Index)>,
    /// Enlace roto.
    enlace_roto: Option<Index>,
    /// Link to a folder outside with a `*.tmp` (it comes back as a copy without it).
    carpeta_fuera: Option<Index>,
}

/// Links that come back as a copy: (link, target).
#[derive(Default)]
struct Copias {
    archivo: Option<(PathBuf, PathBuf)>,
    carpeta: Option<(PathBuf, PathBuf)>,
}

fn extras() -> impl Strategy<Value = Extras> {
    (
        any::<Option<Index>>(),
        any::<Option<Index>>(),
        any::<Option<(Index, Index)>>(),
        any::<Option<(Index, Index)>>(),
        any::<Option<Index>>(),
        any::<Option<Index>>(),
    )
        .prop_map(
            |(
                no_utf8,
                enlace_fuera,
                enlace_carpeta,
                enlace_archivo,
                enlace_roto,
                carpeta_fuera,
            )| {
                Extras {
                    no_utf8,
                    enlace_fuera,
                    enlace_carpeta,
                    enlace_archivo,
                    enlace_roto,
                    carpeta_fuera,
                }
            },
        )
}

/// Creates the extras and returns the links that come back as a copy.
#[cfg(unix)]
fn crear_extras(
    tmp: &Path,
    game: &Path,
    carpetas: &[PathBuf],
    archivos: &[PathBuf],
    x: &Extras,
) -> Copias {
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::symlink;

    let mut sitios = vec![game.to_path_buf()];
    sitios.extend(carpetas.iter().cloned());
    if let Some(i) = &x.no_utf8 {
        let raro = i.get(&sitios).join(OsStr::from_bytes(b"raro-\xff"));
        // macOS does not support non-UTF-8 names: then it is not tested.
        if fs::create_dir(&raro).is_ok() {
            fs::write(raro.join("dentro.txt"), "dentro").unwrap();
        }
    }
    if let Some(i) = &x.enlace_fuera {
        let fuera = tmp.join("fuera.txt");
        fs::write(&fuera, "secreto").unwrap();
        symlink(&fuera, i.get(&sitios).join("enlace-fuera")).unwrap();
    }
    if let (Some((i, t)), false) = (&x.enlace_carpeta, carpetas.is_empty()) {
        symlink(t.get(carpetas), i.get(&sitios).join("enlace-carpeta")).unwrap();
    }
    if let Some(i) = &x.enlace_roto {
        symlink(tmp.join("no-existe"), i.get(&sitios).join("enlace-roto")).unwrap();
    }
    let mut copias = Copias::default();
    if let (Some((i, t)), false) = (&x.enlace_archivo, archivos.is_empty()) {
        let enlace = i.get(&sitios).join("enlace-archivo");
        let destino = t.get(archivos).clone();
        symlink(&destino, &enlace).unwrap();
        copias.archivo = Some((enlace, destino));
    }
    if let Some(i) = &x.carpeta_fuera {
        let destino = tmp.join("carpeta-fuera");
        fs::create_dir(&destino).unwrap();
        fs::write(destino.join("a.txt"), "a").unwrap();
        fs::write(destino.join("b.tmp"), "b").unwrap();
        let enlace = i.get(&sitios).join("enlace-carpeta-fuera");
        symlink(&destino, &enlace).unwrap();
        copias.carpeta = Some((enlace, destino));
    }
    copias
}

#[cfg(not(unix))]
fn crear_extras(_: &Path, _: &Path, _: &[PathBuf], _: &[PathBuf], _: &Extras) -> Copias {
    Copias::default()
}

proptest! {
    #![proptest_config(config(32))]

    #[test]
    fn restaurar_completo_el_mismo_backup_no_cambia_game(
        arbol in hijos(),
        logs in any::<bool>(),
        x in extras(),
    ) {
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        rt.block_on(async {
            let tmp = tempfile::tempdir().unwrap();
            let (core, id) = abrir_con_instancia(&tmp.path().join("datos")).await;
            let game = core.instance_game_dir(&id).unwrap();
            fs::create_dir_all(&game).unwrap();
            let (mut carpetas, mut archivos) = (Vec::new(), Vec::new());
            crear(&game, &arbol, &mut carpetas, &mut archivos);
            if logs {
                fs::create_dir_all(game.join("logs")).unwrap();
                fs::write(game.join("logs/latest.log"), "log").unwrap();
                fs::create_dir_all(game.join("crash-reports")).unwrap();
            }
            let copias = crear_extras(tmp.path(), &game, &carpetas, &archivos, &x);
            let antes = foto(&game);
            let fuera_antes = copias.carpeta.as_ref().map(|(_, d)| foto(d));

            let backup = core.create_backup(&id, BackupRequest::default()).await.unwrap();
            let report = core.restore_backup(&id, &backup.id, RestoreMode::Full).await.unwrap();

            let mut despues = foto(&game);
            // The links that are stored as a copy come back as a normal file or folder (or as a
            // link, if they were inside something omitted).
            if let Some((enlace, destino)) = &copias.archivo {
                let rel = enlace.strip_prefix(&game).unwrap().to_path_buf();
                let contenido = Tipo::Archivo(fs::read(destino).unwrap());
                if despues.get(&rel) == Some(&contenido) {
                    despues.insert(rel.clone(), antes[&rel].clone());
                }
            }
            if let Some((enlace, destino)) = &copias.carpeta {
                // The folder outside is not touched.
                prop_assert_eq!(Some(foto(destino)), fuera_antes);
                let rel = enlace.strip_prefix(&game).unwrap().to_path_buf();
                if despues.get(&rel) == Some(&Tipo::Carpeta) {
                    prop_assert_eq!(
                        despues.get(&rel.join("a.txt")),
                        Some(&Tipo::Archivo(b"a".to_vec()))
                    );
                    despues.retain(|k, _| !k.starts_with(&rel));
                    despues.insert(rel.clone(), antes[&rel].clone());
                }
            }
            prop_assert_eq!(&despues, &antes, "notas: {:?}", report.notes);
            let sobras: Vec<_> = fs::read_dir(core.instance_dir(&id).unwrap())
                .unwrap()
                .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
                .filter(|n| n.contains(".old-") || n.contains(".new-"))
                .collect();
            prop_assert!(sobras.is_empty(), "{:?}", sobras);
            Ok(())
        })?;
    }
}

/// If what was omitted cannot go back to its place (the backup brings a file where there
/// was a folder), the previous copy of `game/` is not deleted and a warning is given.
#[tokio::test]
async fn restaurar_completo_conserva_la_copia_previa_si_lo_omitido_no_cabe() {
    let tmp = tempfile::tempdir().unwrap();
    let (core, id) = abrir_con_instancia(tmp.path()).await;
    let game = core.instance_game_dir(&id).unwrap();
    fs::create_dir_all(&game).unwrap();
    fs::write(game.join("config"), "archivo").unwrap();
    let backup = core
        .create_backup(&id, BackupRequest::default())
        .await
        .unwrap();
    fs::remove_file(game.join("config")).unwrap();
    fs::create_dir(game.join("config")).unwrap();
    fs::write(game.join("config/x.tmp"), "a medias").unwrap();

    let report = core
        .restore_backup(&id, &backup.id, RestoreMode::Full)
        .await
        .unwrap();
    assert_eq!(fs::read_to_string(game.join("config")).unwrap(), "archivo");
    let previas = restos(&core, &id);
    assert_eq!(previas.len(), 1, "{:?}", report.notes);
    assert_eq!(
        fs::read_to_string(previas[0].join("config/x.tmp")).unwrap(),
        "a medias"
    );
    let aviso = previas[0].display().to_string();
    assert!(
        report.notes.iter().any(|n| n.contains(&aviso)),
        "{:?}",
        report.notes
    );
}

/// `game.old-*` and `game.new-*` that remain in the instance folder.
fn restos(core: &Core, id: &str) -> Vec<PathBuf> {
    fs::read_dir(core.instance_dir(id).unwrap())
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| {
            let n = p.to_string_lossy();
            n.contains("game.old-") || n.contains("game.new-")
        })
        .collect()
}

/// Adds to the backup zip entries of `game/` (like a legacy Roxy zip, which does store
/// `logs/` and `*.tmp`).
fn retocar_zip(core: &Core, id: &str, backup: &str, entradas: &[(&str, &str)]) {
    use std::io::Write;
    let ruta = core
        .paths()
        .backups_dir()
        .join(id)
        .join(format!("{backup}.zip"));
    let archivo = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(ruta)
        .unwrap();
    let mut zip = zip::ZipWriter::new_append(archivo).unwrap();
    for (nombre, contenido) in entradas {
        zip.start_file(*nombre, zip::write::SimpleFileOptions::default())
            .unwrap();
        zip.write_all(contenido.as_bytes()).unwrap();
    }
    zip.finish().unwrap();
}

/// If the backup brings an omitted folder that also exists now (`logs/`), what is inside
/// that the backup does not bring comes back and no previous copy remains.
#[tokio::test]
async fn restaurar_completo_junta_las_carpetas_omitidas_con_las_del_backup() {
    let tmp = tempfile::tempdir().unwrap();
    let (core, id) = abrir_con_instancia(tmp.path()).await;
    let game = core.instance_game_dir(&id).unwrap();
    fs::create_dir_all(game.join("logs/viejos")).unwrap();
    fs::write(game.join("logs/otro.log"), "otro").unwrap();
    fs::write(game.join("logs/viejos/1.log"), "1").unwrap();
    let backup = core
        .create_backup(&id, BackupRequest::default())
        .await
        .unwrap();
    retocar_zip(
        &core,
        &id,
        &backup.id,
        &[
            ("game/logs/latest.log", "zip"),
            ("game/logs/viejos/2.log", "zip"),
        ],
    );

    let report = core
        .restore_backup(&id, &backup.id, RestoreMode::Full)
        .await
        .unwrap();
    let leer = |rel: &str| fs::read_to_string(game.join(rel)).unwrap();
    assert_eq!(leer("logs/latest.log"), "zip");
    assert_eq!(leer("logs/viejos/2.log"), "zip");
    assert_eq!(leer("logs/otro.log"), "otro", "{:?}", report.notes);
    assert_eq!(leer("logs/viejos/1.log"), "1");
    assert!(restos(&core, &id).is_empty(), "{:?}", report.notes);
}

/// If the backup brings a file that was also among what was omitted, the backup's wins;
/// the earlier one stays in the previous copy and a warning is given.
#[tokio::test]
async fn restaurar_completo_si_chocan_gana_lo_restaurado_y_se_conserva_lo_previo() {
    let tmp = tempfile::tempdir().unwrap();
    let (core, id) = abrir_con_instancia(tmp.path()).await;
    let game = core.instance_game_dir(&id).unwrap();
    fs::create_dir_all(game.join("logs")).unwrap();
    fs::write(game.join("a.tmp"), "viejo").unwrap();
    fs::write(game.join("logs/latest.log"), "viejo").unwrap();
    let backup = core
        .create_backup(&id, BackupRequest::default())
        .await
        .unwrap();
    retocar_zip(
        &core,
        &id,
        &backup.id,
        &[("game/a.tmp", "zip"), ("game/logs/latest.log", "zip")],
    );

    let report = core
        .restore_backup(&id, &backup.id, RestoreMode::Full)
        .await
        .unwrap();
    assert_eq!(fs::read_to_string(game.join("a.tmp")).unwrap(), "zip");
    assert_eq!(
        fs::read_to_string(game.join("logs/latest.log")).unwrap(),
        "zip"
    );
    let previas = restos(&core, &id);
    assert_eq!(previas.len(), 1, "{:?}", report.notes);
    for rel in ["a.tmp", "logs/latest.log"] {
        assert_eq!(fs::read_to_string(previas[0].join(rel)).unwrap(), "viejo");
    }
    let aviso = previas[0].display().to_string();
    assert!(
        report.notes.iter().any(|n| n.contains(&aviso)),
        "{:?}",
        report.notes
    );
}

/// If it cannot be seen what the backup leaves out (a folder without read permission),
/// the restore fails without touching `game/` or leaving leftovers.
#[cfg(unix)]
#[tokio::test]
async fn restaurar_completo_falla_antes_de_tocar_game_si_no_puede_recorrerlo() {
    use std::os::unix::fs::PermissionsExt;

    let tmp = tempfile::tempdir().unwrap();
    let (core, id) = abrir_con_instancia(tmp.path()).await;
    let game = core.instance_game_dir(&id).unwrap();
    fs::create_dir_all(game.join("logs")).unwrap();
    fs::write(game.join("logs/latest.log"), "log").unwrap();
    fs::create_dir_all(game.join("cerrada")).unwrap();
    fs::write(game.join("cerrada/x.txt"), "x").unwrap();
    let backup = core
        .create_backup(&id, BackupRequest::default())
        .await
        .unwrap();
    let cerrada = game.join("cerrada");
    fs::set_permissions(&cerrada, fs::Permissions::from_mode(0o000)).unwrap();
    if fs::read_dir(&cerrada).is_ok() {
        // As root permissions do not stop it: it cannot be tested.
        fs::set_permissions(&cerrada, fs::Permissions::from_mode(0o755)).unwrap();
        return;
    }

    let res = core
        .restore_backup_without_safety_copy(&id, &backup.id, RestoreMode::Full)
        .await;
    fs::set_permissions(&cerrada, fs::Permissions::from_mode(0o755)).unwrap();
    assert!(res.is_err(), "{res:?}");
    assert_eq!(
        fs::read_to_string(game.join("logs/latest.log")).unwrap(),
        "log"
    );
    assert_eq!(fs::read_to_string(cerrada.join("x.txt")).unwrap(), "x");
    assert!(restos(&core, &id).is_empty());
}
