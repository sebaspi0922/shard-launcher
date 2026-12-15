//! Propiedades de los backups: recoger `game/` con enlaces simbólicos (unix),
//! deshacer los ajustes de Java al restaurar y negarse con el juego abierto.

use proptest::prelude::*;
use proptest::test_runner::TestRunner;

use super::*;
use crate::instance::JavaSettings;
use crate::instance::{GameVersion, LoaderKind, NewInstance};
use crate::launch::GameInfo;
use crate::proptest_util::{config, weird_string};
use crate::secrets::MemoryStore;
use crate::world::WorldPatch;
use crate::{Options, doctor::FixAction};
use std::sync::Arc;

fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
}

async fn core(dir: &Path) -> Core {
    Core::open(Options {
        data_dir: Some(dir.to_path_buf()),
        secrets: Some(Arc::new(MemoryStore::default())),
        offline: true,
        ..Options::default()
    })
    .await
    .unwrap()
}

async fn instance(core: &Core, name: &str) -> String {
    core.create_instance(NewInstance {
        name: name.into(),
        game: GameVersion {
            mc: "1.21".into(),
            loader: LoaderKind::Vanilla,
            loader_version: None,
        },
    })
    .await
    .unwrap()
    .id
}

// ---------------------------------------------------------------------------
// Enlaces simbólicos al recoger `game/` (unix: en Windows crearlos pide permisos)
// ---------------------------------------------------------------------------

#[cfg(unix)]
mod enlaces {
    use std::collections::{BTreeSet, HashSet};
    use std::os::unix::fs::symlink;

    use super::*;

    /// Nombres con lo que el backup trata aparte: `logs` y `crash-reports` en
    /// la raíz, `*.tmp` en cualquier sitio.
    const DIRS: [&str; 6] = ["a", "b", "c", "logs", "crash-reports", "x.tmp"];
    const FILES: [&str; 4] = ["f", "g", "h.tmp", "logs"];

    fn ruta(nombres: &'static [&'static str]) -> impl Strategy<Value = String> {
        prop::collection::vec(prop::sample::select(nombres), 1..=3).prop_map(|v| v.join("/"))
    }

    /// Un árbol: carpetas y archivos con rutas relativas (si chocan se queda lo que se pudo crear).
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
        /// Una carpeta real de cualquier árbol (la raíz de `game/`, un antecesor, un hermano, otro árbol).
        Dir(usize),
        /// Un archivo real de cualquier árbol.
        Archivo(usize),
        Roto,
        /// Otro enlace creado antes.
        Enlace(usize),
    }

    fn destino() -> impl Strategy<Value = Destino> {
        prop_oneof![
            5 => (0usize..64).prop_map(Destino::Dir),
            2 => (0usize..64).prop_map(Destino::Archivo),
            1 => Just(Destino::Roto),
            2 => (0usize..64).prop_map(Destino::Enlace),
        ]
    }

    /// Crea el árbol y devuelve sus carpetas (la raíz incluida) y archivos reales.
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

    /// Carpetas y archivos reales (sin seguir enlaces) bajo `raiz`, ella incluida.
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

    /// Lo que el backup tiene que contener, sin recorrer como él: la clausura de
    /// carpetas alcanzables desde la raíz (carpetas reales y enlaces a carpetas
    /// fuera de `game/`, que no sean un antecesor de la raíz) y sus archivos.
    fn esperados(root: &Path) -> BTreeSet<PathBuf> {
        let mut vistas: HashSet<PathBuf> = HashSet::from([root.to_path_buf()]);
        let mut pendientes = vec![root.to_path_buf()];
        let mut archivos = BTreeSet::new();
        while let Some(dir) = pendientes.pop() {
            for h in fs::read_dir(&dir).unwrap().flatten() {
                let nombre = h.file_name().to_string_lossy().into_owned();
                if (dir == root && EXCLUDED_TOP_LEVEL.contains(&nombre.as_str()))
                    || nombre.ends_with(".tmp")
                {
                    continue;
                }
                let p = h.path();
                let (Ok(destino), Ok(meta)) = (fs::canonicalize(&p), fs::metadata(&p)) else {
                    continue;
                };
                let es_enlace = fs::symlink_metadata(&p).unwrap().file_type().is_symlink();
                if meta.is_dir() {
                    let fuera = !destino.starts_with(root);
                    let siguiente = if es_enlace {
                        fuera && !root.starts_with(&destino)
                    } else {
                        true
                    };
                    if siguiente && vistas.insert(destino.clone()) {
                        pendientes.push(destino);
                    }
                } else if meta.is_file() && (!es_enlace || destino.starts_with(root)) {
                    archivos.insert(destino);
                }
            }
        }
        archivos
    }

    proptest! {
        #![proptest_config(config(48))]

        /// Con cualquier mezcla de enlaces (a carpetas de otros discos, a antecesores y
        /// a la raíz, a hermanos, a otros enlaces, rotos, a archivos dentro y fuera, repetidos)
        /// recoger `game/` termina bien, solo da nombres únicos bajo `game/`, no se
        /// deja ningún archivo alcanzable (los mundos de un `saves` enlazado a otro disco),
        /// no entra dos veces en la misma carpeta enlazada y no lleva enlaces a archivos de fuera.
        #[test]
        fn recoger_game_sigue_los_enlaces_a_carpetas_externas(
            juego in arbol(),
            externos in prop::collection::vec(arbol(), 0..4),
            enlaces in prop::collection::vec((0usize..64, destino()), 0..8),
        ) {
            let tmp = tempfile::tempdir().unwrap();
            let tmp_real = fs::canonicalize(tmp.path()).unwrap();
            let game = tmp_real.join("game");
            let (mut dirs, mut files) = crear(&game, &juego.0, &juego.1);
            for (i, (d, f)) in externos.iter().enumerate() {
                let (d, f) = crear(&tmp_real.join(format!("ext{i}")), d, f);
                dirs.extend(d);
                files.extend(f);
            }
            let mut creados: Vec<PathBuf> = Vec::new();
            for (n, (donde, dest)) in enlaces.iter().enumerate() {
                let sitio = dirs[donde % dirs.len()].join(format!("lk{n}"));
                let objetivo = match dest {
                    Destino::Dir(i) => dirs[i % dirs.len()].clone(),
                    Destino::Archivo(i) if !files.is_empty() => files[i % files.len()].clone(),
                    Destino::Enlace(i) if !creados.is_empty() => creados[i % creados.len()].clone(),
                    _ => tmp_real.join("no-existe"),
                };
                symlink(objetivo, &sitio).unwrap();
                creados.push(sitio);
            }

            let mut items = Vec::new();
            let r = collect_game_items(&game, &mut items);
            prop_assert!(r.is_ok(), "{:?}", r.err());

            // Nombres únicos, bajo `game/`, limpios.
            let mut nombres = HashSet::new();
            for it in &items {
                prop_assert!(nombres.insert(it.name.clone()), "nombre repetido: {}", it.name);
                let sin = it.name.trim_end_matches('/');
                let segs: Vec<&str> = sin.split('/').collect();
                prop_assert_eq!(segs[0], "game");
                prop_assert!(segs.len() > 1, "{}", it.name);
                for s in &segs {
                    prop_assert!(!s.is_empty() && *s != "..", "segmento raro en {}", it.name);
                    prop_assert!(!s.ends_with(".tmp"), "{}", it.name);
                }
                prop_assert!(!EXCLUDED_TOP_LEVEL.contains(&segs[1]), "{}", it.name);
            }

            // Todo lo real de `game/` (salvo lo excluido) entra con su nombre.
            for d in &dirs {
                let Ok(rel) = d.strip_prefix(&game) else { continue };
                let rel = path_to_slash(rel);
                if rel.is_empty() || rel.split('/').any(|s| s.ends_with(".tmp")) || EXCLUDED_TOP_LEVEL.contains(&rel.split('/').next().unwrap()) {
                    continue;
                }
                prop_assert!(nombres.contains(&format!("game/{rel}/")), "falta la carpeta {rel}");
            }

            // Cada archivo alcanzable está, y no hay archivos fuera de game/ que no se alcancen por carpeta.
            let tiene: BTreeSet<PathBuf> = items
                .iter()
                .filter(|i| matches!(i.kind, ItemKind::File { .. }))
                .map(|i| fs::canonicalize(&i.abs).unwrap())
                .collect();
            for f in esperados(&game) {
                prop_assert!(tiene.contains(&f), "falta {}", f.display());
            }
            let esperado = esperados(&game);
            for f in &tiene {
                prop_assert!(
                    esperado.contains(f) || f.starts_with(&game),
                    "sobra {}", f.display()
                );
            }

            // Un enlace a archivo solo entra si apunta dentro de `game/`; una carpeta enlazada, una vez.
            let mut destinos = HashSet::new();
            for it in &items {
                let es_enlace = fs::symlink_metadata(&it.abs).unwrap().file_type().is_symlink();
                if !es_enlace {
                    continue;
                }
                let destino = fs::canonicalize(&it.abs).unwrap();
                match it.kind {
                    ItemKind::File { .. } => {
                        prop_assert!(destino.starts_with(&game), "enlace a un archivo de fuera: {}", it.name)
                    }
                    ItemKind::Dir => {
                        prop_assert!(!destino.starts_with(&game), "enlace a una carpeta de game/: {}", it.name);
                        prop_assert!(!game.starts_with(&destino), "enlace a un antecesor: {}", it.name);
                        prop_assert!(destinos.insert(destino), "carpeta enlazada dos veces: {}", it.name);
                    }
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Restaurar devuelve los ajustes de Java
// ---------------------------------------------------------------------------

fn java() -> impl Strategy<Value = JavaSettings> {
    (
        prop::option::of(weird_string().prop_map(PathBuf::from)),
        prop::option::of(any::<u32>()),
        prop::option::of(prop::collection::vec(weird_string(), 0..4)),
    )
        .prop_map(|(path, memory_mb, jvm_args)| JavaSettings {
            path,
            memory_mb,
            jvm_args,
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

/// Con cualquier ajuste de Java al hacer el backup y cualquier cosa que se le haga después
/// (arreglos del doctor, cambios directos, renombrar), restaurar todo devuelve los ajustes de
/// Java de entonces y deja el resto de ajustes como están; restaurar solo los mundos no toca Java.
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
                    // Un arreglo que no aplica (quitar un argumento que no está) falla sin más.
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
// Con el juego abierto: instance_running (código de salida 7) y nada cambia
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

/// Todo lo que hay bajo `dir` (ruta → contenido; `None` = carpeta).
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

/// Con una partida en marcha, cualquiera de las operaciones que tocan la
/// instancia (backups, restaurar, borrar la instancia, mundos y datapacks,
/// arreglos del doctor) falla con `instance_running` (el código de salida 7
/// de la CLI) y no cambia nada en disco; una instancia vecina sigue igual de operativa.
#[test]
fn con_el_juego_abierto_todo_da_instance_running_y_no_cambia_nada() {
    let rt = runtime();
    let tmp = tempfile::tempdir().unwrap();
    let core = rt.block_on(core(tmp.path()));
    let partida = std::cell::Cell::new(0);
    TestRunner::new(config(24))
        .run(
            &prop::collection::vec(prop::sample::select(&OPS_ABIERTAS[..]), 1..6),
            |ops| {
                let id = rt.block_on(instance(&core, "Abierta"));
                let vecina = rt.block_on(instance(&core, "Vecina"));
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
                partida.set(partida.get() + 1);
                let juego = partida.get().to_string();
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
