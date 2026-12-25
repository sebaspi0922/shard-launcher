//! Backup properties: collecting `game/` with symbolic links (unix), undoing the Java
//! settings on restore and refusing while the game is open.

use proptest::prelude::*;
use proptest::test_runner::TestRunner;

use super::*;
use crate::doctor::FixAction;
use crate::instance::{GameVersion, JavaSettings, LoaderKind};
use crate::launch::GameInfo;
use crate::proptest_util::{config, weird_string};
use crate::testutil::{core, instance};
use crate::world::WorldPatch;

fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
}

// ---------------------------------------------------------------------------
// Symbolic links when collecting `game/` (unix: on Windows creating them needs permissions)
// ---------------------------------------------------------------------------

#[cfg(unix)]
mod enlaces {
    use std::collections::{BTreeMap, BTreeSet, HashSet};
    use std::io::Read;
    use std::os::unix::fs::symlink;

    use super::*;

    /// Names with what the backup treats separately: `logs` and `crash-reports` at the root,
    /// `*.tmp` anywhere.
    const DIRS: [&str; 6] = ["a", "b", "c", "logs", "crash-reports", "x.tmp"];
    const FILES: [&str; 4] = ["f", "g", "h.tmp", "logs"];
    const EXCLUIDOS: [&str; 2] = ["logs", "crash-reports"];

    fn ruta(nombres: &'static [&'static str]) -> impl Strategy<Value = String> {
        prop::collection::vec(prop::sample::select(nombres), 1..=3).prop_map(|v| v.join("/"))
    }

    /// A tree: folders and files with relative paths (if they clash, what could be created
    /// stays).
    fn arbol() -> impl Strategy<Value = (BTreeSet<String>, BTreeSet<String>)> {
        (
            prop::collection::btree_set(ruta(&DIRS), 0..5),
            prop::collection::btree_set(
                (ruta(&DIRS), prop::sample::select(&FILES[..]))
                    .prop_map(|(d, f)| format!("{d}/{f}")),
                0..6,
            ),
        )
    }

    #[derive(Debug, Clone)]
    enum Destino {
        /// A real folder of `game/` (the root included) or of an external tree.
        Dir(usize),
        /// A folder of a tree outside `game/` (the one that gives the most to work with).
        Externo(usize),
        /// Un antecesor de `game/`: la carpeta de la instancia, `instances/` o la de datos.
        Antecesor(usize),
        /// A real file of any tree.
        Archivo(usize),
        Roto,
        /// Another link created earlier.
        Enlace(usize),
    }

    fn destino() -> impl Strategy<Value = Destino> {
        prop_oneof![
            2 => (0usize..64).prop_map(Destino::Dir),
            5 => (0usize..64).prop_map(Destino::Externo),
            2 => (0usize..3).prop_map(Destino::Antecesor),
            2 => (0usize..64).prop_map(Destino::Archivo),
            1 => Just(Destino::Roto),
            2 => (0usize..64).prop_map(Destino::Enlace),
        ]
    }

    /// `a` as a path relative to the folder `desde`: `..` up to the common ancestor and down
    /// from there (this is how `saves` is linked in practice: `../../shared/saves`).
    /// Both are absolute and `desde` is a real folder, with no links in between.
    fn relativa(desde: &Path, a: &Path) -> PathBuf {
        let (d, a): (Vec<_>, Vec<_>) = (desde.components().collect(), a.components().collect());
        let comunes = d.iter().zip(&a).take_while(|(x, y)| x == y).count();
        let mut ruta = PathBuf::new();
        for _ in comunes..d.len() {
            ruta.push("..");
        }
        ruta.extend(&a[comunes..]);
        if ruta.as_os_str().is_empty() {
            ruta.push(".");
        }
        ruta
    }

    /// Creates the tree and returns its real folders (the root included) and files.
    fn crear(
        raiz: &Path,
        dirs: &BTreeSet<String>,
        files: &BTreeSet<String>,
    ) -> (Vec<PathBuf>, Vec<PathBuf>) {
        fs::create_dir_all(raiz).unwrap();
        for d in dirs {
            let _ = fs::create_dir_all(raiz.join(d));
        }
        for f in files {
            let p = raiz.join(f);
            let _ = fs::create_dir_all(p.parent().unwrap());
            let _ = fs::write(&p, format!("{}:{f}", raiz.display()));
        }
        escanear(raiz)
    }

    /// Real folders and files (without following links) under `raiz`, itself included.
    fn escanear(raiz: &Path) -> (Vec<PathBuf>, Vec<PathBuf>) {
        let (mut dirs, mut files) = (vec![raiz.to_path_buf()], Vec::new());
        let mut i = 0;
        while i < dirs.len() {
            let mut hijos: Vec<_> = fs::read_dir(&dirs[i]).unwrap().flatten().collect();
            hijos.sort_by_key(|h| h.file_name());
            for h in hijos {
                let t = h.file_type().unwrap();
                if t.is_dir() {
                    dirs.push(h.path());
                } else if t.is_file() {
                    files.push(h.path());
                }
            }
            i += 1;
        }
        (dirs, files)
    }

    /// What the backup has to carry, without walking it the way it does: the closure of the
    /// folders reachable from the root (real folders and links to folders outside `game/` that
    /// are not an ancestor of the root) and their files (links to files, only if they point
    /// inside `game/`). It returns the content of all of them (each file in the test has its
    /// own, its path, so that identifies it) and, for those reached without going through a
    /// link to a folder, their name in the zip (`game/…`) with their content. Those inside a
    /// linked folder have the name of the link that brought it in first, and that depends on
    /// the walk order.
    fn esperados(root: &Path) -> (BTreeSet<Vec<u8>>, BTreeMap<String, Vec<u8>>) {
        let mut vistas: HashSet<PathBuf> = HashSet::from([root.to_path_buf()]);
        // Folder and its relative path in `game/` (`None` if it was reached through a link).
        let mut pendientes = vec![(root.to_path_buf(), Some(String::new()))];
        let mut contenidos = BTreeSet::new();
        let mut directos = BTreeMap::new();
        while let Some((dir, prefijo)) = pendientes.pop() {
            for h in fs::read_dir(&dir).unwrap().flatten() {
                let nombre = h.file_name().to_string_lossy().into_owned();
                if (dir == root && EXCLUIDOS.contains(&nombre.as_str())) || nombre.ends_with(".tmp")
                {
                    continue;
                }
                let p = h.path();
                let (Ok(destino), Ok(meta)) = (fs::canonicalize(&p), fs::metadata(&p)) else {
                    continue;
                };
                let es_enlace = fs::symlink_metadata(&p).unwrap().file_type().is_symlink();
                let rel = prefijo.as_ref().map(|pre| {
                    if pre.is_empty() {
                        nombre.clone()
                    } else {
                        format!("{pre}/{nombre}")
                    }
                });
                if meta.is_dir() {
                    let fuera = !destino.starts_with(root);
                    let siguiente = if es_enlace {
                        fuera && !root.starts_with(&destino)
                    } else {
                        true
                    };
                    if siguiente && vistas.insert(destino.clone()) {
                        // A link to a folder no longer gives safe names.
                        pendientes.push((destino, if es_enlace { None } else { rel }));
                    }
                } else if meta.is_file() && (!es_enlace || destino.starts_with(root)) {
                    let contenido = fs::read(&destino).unwrap();
                    if let Some(rel) = rel {
                        directos.insert(format!("game/{rel}"), contenido.clone());
                    }
                    contenidos.insert(contenido);
                }
            }
        }
        (contenidos, directos)
    }

    /// The zip name (`game/…`) goes through no link except, maybe, in the last segment: it is
    /// already on disk with that same name under `game`.
    fn sin_enlaces_intermedios(game: &Path, nombre: &str) -> bool {
        let rel = nombre.strip_prefix("game/").unwrap();
        let segs: Vec<&str> = rel.split('/').collect();
        let mut ruta = game.to_path_buf();
        for s in &segs[..segs.len() - 1] {
            ruta.push(s);
            if fs::symlink_metadata(&ruta).map_or(true, |m| m.file_type().is_symlink()) {
                return false;
            }
        }
        true
    }

    /// What the backup zip carries: name → content (`None` = folder).
    fn leer_zip(zip: &Path) -> BTreeMap<String, Option<Vec<u8>>> {
        let mut zip = zip::ZipArchive::new(fs::File::open(zip).unwrap()).unwrap();
        let mut out = BTreeMap::new();
        for i in 0..zip.len() {
            let mut f = zip.by_index(i).unwrap();
            let nombre = f.name().unwrap().into_owned();
            let contenido = f.is_file().then(|| {
                let mut buf = Vec::new();
                f.read_to_end(&mut buf).unwrap();
                buf
            });
            assert!(
                out.insert(nombre.clone(), contenido).is_none(),
                "{nombre} dos veces"
            );
        }
        out
    }

    /// With any mix of links (absolute or relative, to folders on other disks, to ancestors of
    /// `game/`, to the root, to siblings, to other links, broken, to files inside and outside,
    /// repeated) making a backup ends well and the zip: has only clean names under `game/`,
    /// carries everything reachable (the worlds of a `saves` linked to another disk) and
    /// nothing else, does not enter the same linked folder twice and carries no links to files
    /// outside.
    #[test]
    fn el_backup_sigue_los_enlaces_a_carpetas_externas() {
        let rt = runtime();
        let datos = tempfile::tempdir().unwrap();
        let core = rt.block_on(core(datos.path()));
        let estrategia = (
            arbol(),
            prop::collection::vec(arbol(), 2..4),
            prop::collection::vec((0usize..64, destino(), any::<bool>(), 0usize..4), 1..10),
        );
        TestRunner::new(config(96))
            .run(&estrategia, |(juego, externos, enlaces)| {
                let id = rt.block_on(instance(&core, "Enlaces"));
                let game = fs::canonicalize(core.instance_game_dir(&id).unwrap()).unwrap();
                let fuera = tempfile::tempdir().unwrap();
                let fuera = fs::canonicalize(fuera.path()).unwrap();
                // Instancia, `instances/` y carpeta de datos.
                let antecesores: Vec<PathBuf> = game
                    .ancestors()
                    .skip(1)
                    .take(3)
                    .map(Path::to_path_buf)
                    .collect();

                let (dirs_game, mut files) = crear(&game, &juego.0, &juego.1);
                let mut dirs_ext = Vec::new();
                for (i, (d, f)) in externos.iter().enumerate() {
                    let (d, f) = crear(&fuera.join(format!("ext{i}")), d, f);
                    dirs_ext.extend(d);
                    files.extend(f);
                }
                // Always a chain: `game/cadena` → `ext0` and, inside it, `ext0/salto` → `ext1`.
                // Random links rarely compose two hops, and without it you would not notice a link
                // inside a linked folder ceasing to be followed.
                fs::write(fuera.join("ext1/marca"), "ext1:marca").unwrap();
                symlink(fuera.join("ext0"), game.join("cadena")).unwrap();
                symlink(fuera.join("ext1"), fuera.join("ext0/salto")).unwrap();
                let todas: Vec<PathBuf> = dirs_game.iter().chain(&dirs_ext).cloned().collect();
                let mut creados: Vec<PathBuf> = Vec::new();
                for (n, (donde, dest, relativo, nombre)) in enlaces.iter().enumerate() {
                    let carpeta = &todas[donde % todas.len()];
                    // One in four is named like what the backup omits by name (`logs`,
                    // `crash-reports`, `*.tmp`); if the name already exists, `lk{n}`.
                    let sitio = match nombre {
                        1 => carpeta.join("logs"),
                        2 => carpeta.join("crash-reports"),
                        3 => carpeta.join(format!("lk{n}.tmp")),
                        _ => carpeta.join(format!("lk{n}")),
                    };
                    let sitio = if fs::symlink_metadata(&sitio).is_ok() {
                        carpeta.join(format!("lk{n}"))
                    } else {
                        sitio
                    };
                    let objetivo = match dest {
                        Destino::Dir(i) => todas[i % todas.len()].clone(),
                        Destino::Externo(i) => dirs_ext[i % dirs_ext.len()].clone(),
                        Destino::Antecesor(i) => antecesores[i % antecesores.len()].clone(),
                        Destino::Archivo(i) if !files.is_empty() => files[i % files.len()].clone(),
                        Destino::Enlace(i) if !creados.is_empty() => {
                            creados[i % creados.len()].clone()
                        }
                        _ => fuera.join("no-existe"),
                    };
                    // Absolute or relative to the link's folder.
                    if *relativo {
                        symlink(relativa(carpeta, &objetivo), &sitio).unwrap();
                    } else {
                        symlink(objetivo, &sitio).unwrap();
                    }
                    creados.push(sitio);
                }

                let backup = rt.block_on(core.create_backup(&id, BackupRequest::default()));
                let backup = backup.map_err(|e| TestCaseError::fail(e.to_string()))?;
                let zip = leer_zip(
                    &datos
                        .path()
                        .join("backups")
                        .join(&id)
                        .join(format!("{}.zip", backup.id)),
                );

                // Nombres limpios, bajo `game/`.
                for nombre in zip
                    .keys()
                    .filter(|n| *n != "instance.json" && *n != "content.json")
                {
                    let segs: Vec<&str> = nombre.trim_end_matches('/').split('/').collect();
                    prop_assert_eq!(segs[0], "game", "{}", nombre);
                    for s in &segs {
                        prop_assert!(!s.is_empty() && *s != "..", "segmento raro en {}", nombre);
                        prop_assert!(!s.ends_with(".tmp"), "{}", nombre);
                    }
                    if let Some(primero) = segs.get(1) {
                        prop_assert!(!EXCLUIDOS.contains(primero), "{}", nombre);
                    }
                }

                // Everything real in `game/` (except what is excluded) goes in with its name.
                for d in &dirs_game {
                    let Ok(rel) = d.strip_prefix(&game) else {
                        continue;
                    };
                    let rel = path_to_slash(rel);
                    let mut segs = rel.split('/');
                    if rel.is_empty()
                        || rel.split('/').any(|s| s.ends_with(".tmp"))
                        || EXCLUIDOS.contains(&segs.next().unwrap())
                    {
                        continue;
                    }
                    prop_assert!(
                        zip.contains_key(&format!("game/{rel}/")),
                        "falta la carpeta {rel}"
                    );
                }

                // Each reachable file is there and there are no others (content by path, unique per
                // file).
                let tiene: BTreeSet<Vec<u8>> = zip
                    .iter()
                    .filter(|(n, _)| n.starts_with("game/"))
                    .filter_map(|(_, c)| c.clone())
                    .collect();
                let (esperado, directos) = esperados(&game);
                for f in esperado.difference(&tiene) {
                    prop_assert!(false, "falta {}", String::from_utf8_lossy(f));
                }
                for f in tiene.difference(&esperado) {
                    prop_assert!(false, "sobra {}", String::from_utf8_lossy(f));
                }

                // And with its name: what is in `game/` and does not go through a linked folder
                // (real files and links to files inside, which are stored with the link's name) is
                // there with its content and the zip carries no more names of those.
                for (nombre, contenido) in &directos {
                    prop_assert_eq!(
                        zip.get(nombre),
                        Some(&Some(contenido.clone())),
                        "falta o difiere {}",
                        nombre
                    );
                }
                for (nombre, contenido) in &zip {
                    if contenido.is_some()
                        && nombre.starts_with("game/")
                        && sin_enlaces_intermedios(&game, nombre)
                    {
                        prop_assert!(directos.contains_key(nombre), "sobra el nombre {}", nombre);
                    }
                }

                // The links in `game/` (their names are known): an outside folder goes in with its
                // name and only once; the other targets do not.
                let mut metidas = HashSet::new();
                for sitio in creados.iter().filter(|s| s.starts_with(&game)) {
                    let rel = path_to_slash(sitio.strip_prefix(&game).unwrap());
                    let (dir, archivo) = (format!("game/{rel}/"), format!("game/{rel}"));
                    let destino = fs::canonicalize(sitio).ok();
                    let meta = fs::metadata(sitio).ok();
                    match (destino, meta) {
                        (Some(d), Some(m)) if m.is_dir() => {
                            prop_assert!(!zip.contains_key(&archivo));
                            let propia = !d.starts_with(&game) && !game.starts_with(&d);
                            if !propia {
                                prop_assert!(
                                    !zip.contains_key(&dir),
                                    "enlace a {} (dentro de game/ o un antecesor): {}",
                                    d.display(),
                                    dir
                                );
                            } else if zip.contains_key(&dir) {
                                prop_assert!(
                                    metidas.insert(d),
                                    "carpeta enlazada dos veces: {}",
                                    dir
                                );
                            }
                        }
                        (Some(d), Some(_)) if !d.starts_with(&game) => {
                            prop_assert!(
                                !zip.contains_key(&archivo),
                                "enlace a un archivo de fuera: {}",
                                archivo
                            );
                            prop_assert!(!zip.contains_key(&dir));
                        }
                        (None, _) | (_, None) => {
                            prop_assert!(
                                !zip.contains_key(&archivo) && !zip.contains_key(&dir),
                                "enlace roto: {}",
                                archivo
                            );
                        }
                        _ => {}
                    }
                }
                Ok(())
            })
            .unwrap();
    }

    /// A link to a file in `game/` (outside the excluded folders) goes in with its name, even if
    /// its content is already in the zip through the real file.
    #[test]
    fn un_enlace_a_un_archivo_de_game_entra_con_su_nombre() {
        let rt = runtime();
        let datos = tempfile::tempdir().unwrap();
        let core = rt.block_on(core(datos.path()));
        let id = rt.block_on(instance(&core, "Enlace a archivo"));
        let game = fs::canonicalize(core.instance_game_dir(&id).unwrap()).unwrap();
        fs::create_dir_all(game.join("config")).unwrap();
        fs::create_dir_all(game.join("otra")).unwrap();
        fs::write(game.join("config/real.txt"), "contenido real").unwrap();
        symlink(game.join("config/real.txt"), game.join("enlace.txt")).unwrap();
        symlink("../config/real.txt", game.join("otra/relativo.txt")).unwrap();

        let backup = rt
            .block_on(core.create_backup(&id, BackupRequest::default()))
            .unwrap();
        let zip = leer_zip(
            &datos
                .path()
                .join("backups")
                .join(&id)
                .join(format!("{}.zip", backup.id)),
        );
        let contenido = Some(b"contenido real".to_vec());
        for nombre in [
            "game/config/real.txt",
            "game/enlace.txt",
            "game/otra/relativo.txt",
        ] {
            assert_eq!(zip.get(nombre), Some(&contenido), "{nombre}");
        }
    }
}

// ---------------------------------------------------------------------------
// Restoring brings back the Java settings
// ---------------------------------------------------------------------------

fn java() -> impl Strategy<Value = JavaSettings> {
    (
        prop::option::of(weird_string().prop_map(PathBuf::from)),
        prop::option::of(any::<u32>()),
        prop::option::of(prop::collection::vec(weird_string(), 0..4)),
    )
        .prop_map(|(path, memory_mb, jvm_args)| JavaSettings {
            path,
            major: None,
            memory_mb,
            jvm_args,
            extra: Default::default(),
        })
}

#[derive(Debug, Clone)]
enum OpJava {
    Memoria(u32),
    QuitarArg(String),
    BorrarArgs,
    Directa(JavaSettings),
    Renombrar(String),
}

fn op_java() -> impl Strategy<Value = OpJava> {
    prop_oneof![
        (512u32..65536).prop_map(OpJava::Memoria),
        prop_oneof![Just("-Xmx2G".to_owned()), weird_string()].prop_map(OpJava::QuitarArg),
        Just(OpJava::BorrarArgs),
        java().prop_map(OpJava::Directa),
        "[A-Za-z0-9 ]{1,12}".prop_map(OpJava::Renombrar),
    ]
}

/// With any Java setting when the backup was made and anything done to it afterwards
/// (doctor fixes, direct changes, renaming), restoring everything brings back the Java
/// settings of that time and leaves the rest of the settings as they are; restoring only
/// the worlds does not touch Java.
#[test]
fn restaurar_devuelve_los_ajustes_de_java() {
    let rt = runtime();
    let tmp = tempfile::tempdir().unwrap();
    let core = rt.block_on(core(tmp.path()));
    TestRunner::new(config(24))
        .run(
            &(
                java(),
                prop::collection::vec(op_java(), 0..7),
                any::<bool>(),
            ),
            |(java0, ops, solo_mundos)| {
                let id = rt.block_on(instance(&core, "Pruebas"));
                let mundo = core.instance_game_dir(&id).unwrap().join("saves/Mundo");
                fs::create_dir_all(&mundo).unwrap();
                fs::write(mundo.join("level.dat"), "nbt").unwrap();
                let j0 = java0.clone();
                rt.block_on(core.update_instance(&id, move |i| i.java = j0))
                    .unwrap();
                let backup = rt
                    .block_on(core.create_backup(&id, BackupRequest::default()))
                    .unwrap();
                for op in ops {
                    // A fix that does not apply (removing an argument that is not there) simply
                    // fails.
                    let _ = match op {
                        OpJava::Memoria(mb) => rt
                            .block_on(core.apply_fix(&id, &FixAction::SetMemory { mb }))
                            .map(drop),
                        OpJava::QuitarArg(arg) => rt
                            .block_on(core.apply_fix(&id, &FixAction::RemoveJvmArg { arg }))
                            .map(drop),
                        OpJava::BorrarArgs => rt
                            .block_on(core.apply_fix(&id, &FixAction::ClearJvmArgs))
                            .map(drop),
                        OpJava::Directa(j) => rt
                            .block_on(core.update_instance(&id, move |i| i.java = j))
                            .map(drop),
                        OpJava::Renombrar(n) => rt
                            .block_on(core.update_instance(&id, move |i| i.name = n))
                            .map(drop),
                    };
                }
                let antes = rt.block_on(core.get_instance(&id)).unwrap();
                let mode = if solo_mundos {
                    RestoreMode::WorldsOnly
                } else {
                    RestoreMode::Full
                };
                rt.block_on(core.restore_backup(&id, &backup.id, mode))
                    .unwrap();
                let despues = rt.block_on(core.get_instance(&id)).unwrap();
                let esperado = if solo_mundos { &antes.java } else { &java0 };
                prop_assert_eq!(&despues.java, esperado);
                prop_assert_eq!(&despues.name, &antes.name);
                Ok(())
            },
        )
        .unwrap();
}

// ---------------------------------------------------------------------------
// Restoring brings back the version and the loader (always a compatible pair)
// ---------------------------------------------------------------------------

fn loader() -> impl Strategy<Value = LoaderKind> {
    prop::sample::select(vec![
        LoaderKind::Vanilla,
        LoaderKind::Fabric,
        LoaderKind::Quilt,
        LoaderKind::Forge,
        LoaderKind::NeoForge,
        LoaderKind::LabyMod,
        LoaderKind::Custom,
    ])
}

/// Any combination, valid or not: NeoForge with a version of another Minecraft, vanilla with
/// a loader version…
fn juego() -> impl Strategy<Value = GameVersion> {
    (
        prop::sample::select(vec!["1.20.1", "1.21", "1.21.4", "26.1"]),
        loader(),
        prop::option::of(prop::sample::select(vec![
            "0.16.9", "47.1.0", "21.4.5", "52.0.1",
        ])),
    )
        .prop_map(|(mc, loader, v)| GameVersion {
            mc: mc.into(),
            loader,
            loader_version: v.map(str::to_owned),
            extra: Default::default(),
        })
}

/// With the copy's `instance.json` holding any combination and the instance on another: if
/// the combination is compatible, restoring everything brings it back; if not, it fails with
/// `InvalidInput` and changes nothing (neither the instance, nor `game/`, and no previous
/// copy is made). If the copy carries the same combination the instance already has, it
/// restores anyway even if it is no longer valid: there is nothing changed to validate.
/// Restoring only the worlds never touches the version. What changes an instance's version
/// is always compatible.
#[test]
fn restaurar_deja_siempre_una_pareja_compatible() {
    let rt = runtime();
    let tmp = tempfile::tempdir().unwrap();
    let core = rt.block_on(core(tmp.path()));
    TestRunner::new(config(24))
        .run(
            &(juego(), juego(), any::<bool>(), any::<bool>()),
            |(guardada, actual, solo_mundos, misma)| {
                // Without this, two equal combinations (and not valid) almost never coincide.
                let guardada = if misma { actual.clone() } else { guardada };
                let id = rt.block_on(instance(&core, "Pruebas"));
                let g = actual.clone();
                // The instance was already in that combination: it is saved without validating.
                let mut inst = rt.block_on(core.get_instance(&id)).unwrap();
                inst.game = g;
                rt.block_on(core.save_instance(&inst)).unwrap();
                let game_dir = core.instance_game_dir(&id).unwrap();
                fs::create_dir_all(&game_dir).unwrap();
                fs::write(game_dir.join("options.txt"), "actual").unwrap();

                let dir = core.paths().backups_dir().join(&id);
                fs::create_dir_all(&dir).unwrap();
                let instance_json = serde_json::json!({"game": guardada}).to_string();
                let zip = dir.join("backup-1700000000.zip");
                let mut w = zip::ZipWriter::new(fs::File::create(&zip).unwrap());
                for (nombre, cuerpo) in [
                    ("instance.json", instance_json.as_str()),
                    ("game/options.txt", "de la copia"),
                    ("game/saves/Mundo/level.dat", "nbt"),
                ] {
                    w.start_file(nombre, SimpleFileOptions::default()).unwrap();
                    w.write_all(cuerpo.as_bytes()).unwrap();
                }
                w.finish().unwrap();

                let mode = if solo_mundos {
                    RestoreMode::WorldsOnly
                } else {
                    RestoreMode::Full
                };
                let antes = rt.block_on(core.get_instance(&id)).unwrap();
                let r = rt.block_on(core.restore_backup(&id, "backup-1700000000", mode));
                let despues = rt.block_on(core.get_instance(&id)).unwrap();
                let compatible = crate::loader::check_game(&guardada).is_ok();
                if solo_mundos {
                    prop_assert!(r.is_ok(), "{r:?}");
                    prop_assert_eq!(&despues.game, &actual);
                } else if compatible || guardada == actual {
                    prop_assert!(r.is_ok(), "{r:?}");
                    prop_assert_eq!(&despues.game, &guardada);
                    if guardada != actual {
                        prop_assert!(crate::loader::check_game(&despues.game).is_ok());
                    }
                    prop_assert_eq!(
                        fs::read_to_string(game_dir.join("options.txt")).unwrap(),
                        "de la copia"
                    );
                } else {
                    prop_assert!(matches!(r, Err(Error::InvalidInput(_))), "{r:?}");
                    prop_assert_eq!(&despues, &antes);
                    prop_assert_eq!(
                        fs::read_to_string(game_dir.join("options.txt")).unwrap(),
                        "actual"
                    );
                    prop_assert_eq!(rt.block_on(core.list_backups(&id)).unwrap().len(), 1);
                }
                Ok(())
            },
        )
        .unwrap();
}

// ---------------------------------------------------------------------------
// With the game open: instance_running (exit code 7) and nothing changes
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy)]
enum OpAbierta {
    CrearBackup,
    RestaurarCompleto,
    RestaurarMundos,
    RestaurarSinCopia,
    BorrarInstancia,
    BorrarMundo,
    RenombrarMundo,
    ActualizarMundo,
    ActivarDatapack,
    QuitarDatapack,
    AnadirDatapack,
    ArreglarDependencia,
    ArreglarMod,
    IdentificarYArreglar,
}

const OPS_ABIERTAS: [OpAbierta; 14] = [
    OpAbierta::CrearBackup,
    OpAbierta::RestaurarCompleto,
    OpAbierta::RestaurarMundos,
    OpAbierta::RestaurarSinCopia,
    OpAbierta::BorrarInstancia,
    OpAbierta::BorrarMundo,
    OpAbierta::RenombrarMundo,
    OpAbierta::ActualizarMundo,
    OpAbierta::ActivarDatapack,
    OpAbierta::QuitarDatapack,
    OpAbierta::AnadirDatapack,
    OpAbierta::ArreglarDependencia,
    OpAbierta::ArreglarMod,
    OpAbierta::IdentificarYArreglar,
];

/// Everything under `dir` (path → content; `None` = folder).
fn arbol(dir: &Path) -> std::collections::BTreeMap<PathBuf, Option<Vec<u8>>> {
    fn go(dir: &Path, out: &mut std::collections::BTreeMap<PathBuf, Option<Vec<u8>>>) {
        for e in fs::read_dir(dir).unwrap().flatten() {
            let p = e.path();
            if p.is_dir() {
                out.insert(p.clone(), None);
                go(&p, out);
            } else {
                out.insert(p.clone(), Some(fs::read(&p).unwrap()));
            }
        }
    }
    let mut out = std::collections::BTreeMap::new();
    go(dir, &mut out);
    out
}

/// With a game running, the operations that change the instance (backups, restore, deleting
/// the instance, worlds and datapacks, doctor fixes; not screenshots, which
/// `delete_screenshot` lets you delete with the game open) fail with `instance_running` (the
/// CLI's exit code 7) and nothing changes on disk; a neighboring instance stays just as
/// operable.
#[test]
fn con_el_juego_abierto_todo_da_instance_running_y_no_cambia_nada() {
    let rt = runtime();
    let tmp = tempfile::tempdir().unwrap();
    let core = rt.block_on(core(tmp.path()));
    // The delete takes this turn: its empty file, which always stays, is there from the start.
    drop(rt.block_on(core.save_turn("instances")));
    let partida = std::cell::Cell::new(0);
    TestRunner::new(config(24))
        .run(
            &prop::collection::vec(prop::sample::select(&OPS_ABIERTAS[..]), 1..6),
            |ops| {
                // A different name per case: if an operation deleted the instance, the id is not
                // reused and this case's fake game does not affect the next one.
                partida.set(partida.get() + 1);
                let juego = partida.get().to_string();
                let id = rt.block_on(instance(&core, &format!("Abierta {juego}")));
                let vecina = rt.block_on(instance(&core, &format!("Vecina {juego}")));
                for i in [&id, &vecina] {
                    let mundo = core.instance_game_dir(i).unwrap().join("saves/Mundo");
                    fs::create_dir_all(&mundo).unwrap();
                    fs::write(mundo.join("level.dat"), "nbt").unwrap();
                }
                let zip = tmp.path().join("pack.zip");
                fs::write(&zip, "zip").unwrap();
                let backup = rt
                    .block_on(core.create_backup(&id, BackupRequest::default()))
                    .unwrap();
                core.inner.games.try_lock().unwrap().insert(
                    juego.parse().unwrap(),
                    GameInfo {
                        game_id: juego.parse().unwrap(),
                        instance_id: id.clone(),
                        pid: None,
                        started_at: 0,
                    },
                );
                for op in ops {
                    let antes = arbol(tmp.path());
                    let r: Result<()> = rt.block_on(async {
                        match op {
                            OpAbierta::CrearBackup => core
                                .create_backup(&id, BackupRequest::default())
                                .await
                                .map(drop),
                            OpAbierta::RestaurarCompleto => core
                                .restore_backup(&id, &backup.id, RestoreMode::Full)
                                .await
                                .map(drop),
                            OpAbierta::RestaurarMundos => core
                                .restore_backup(&id, &backup.id, RestoreMode::WorldsOnly)
                                .await
                                .map(drop),
                            OpAbierta::RestaurarSinCopia => core
                                .restore_backup_without_safety_copy(
                                    &id,
                                    &backup.id,
                                    RestoreMode::Full,
                                )
                                .await
                                .map(drop),
                            OpAbierta::BorrarInstancia => core.delete_instance(&id).await.map(drop),
                            OpAbierta::BorrarMundo => core.delete_world(&id, "Mundo").await,
                            OpAbierta::RenombrarMundo => core
                                .rename_world(&id, "Mundo", "Otro nombre")
                                .await
                                .map(drop),
                            OpAbierta::ActualizarMundo => core
                                .update_world(&id, "Mundo", WorldPatch::default())
                                .await
                                .map(drop),
                            OpAbierta::ActivarDatapack => {
                                core.set_datapack_enabled(&id, "Mundo", "dp.zip", false)
                                    .await
                            }
                            OpAbierta::QuitarDatapack => {
                                core.remove_datapack(&id, "Mundo", "dp.zip").await
                            }
                            OpAbierta::AnadirDatapack => {
                                core.add_datapack(&id, "Mundo", &zip).await.map(drop)
                            }
                            OpAbierta::ArreglarDependencia => core
                                .apply_fix(
                                    &id,
                                    &FixAction::InstallDependency { mod_id: "x".into() },
                                )
                                .await
                                .map(drop),
                            OpAbierta::ArreglarMod => core
                                .apply_fix(
                                    &id,
                                    &FixAction::UpdateMod {
                                        mod_id: "x".into(),
                                        file_name: None,
                                    },
                                )
                                .await
                                .map(drop),
                            OpAbierta::IdentificarYArreglar => {
                                core.content().identify_and_fix(&id, false).await.map(drop)
                            }
                        }
                    });
                    let e = r.expect_err("con el juego abierto no debe poder");
                    prop_assert_eq!(e.kind(), "instance_running", "{:?}: {}", op, e);
                    prop_assert!(arbol(tmp.path()) == antes, "{:?} cambió el disco", op);
                }
                rt.block_on(core.create_backup(&vecina, BackupRequest::default()))
                    .unwrap();
                Ok(())
            },
        )
        .unwrap();
}
