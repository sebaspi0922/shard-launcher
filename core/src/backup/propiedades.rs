//! Propiedades de los backups: recoger `game/` con enlaces simbólicos (unix),
//! deshacer los ajustes de Java al restaurar y negarse con el juego abierto.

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
// Enlaces simbólicos al recoger `game/` (unix: en Windows crearlos pide permisos)
// ---------------------------------------------------------------------------

#[cfg(unix)]
mod enlaces {
    use std::collections::{BTreeMap, BTreeSet, HashSet};
    use std::io::Read;
    use std::os::unix::fs::symlink;

    use super::*;

    /// Nombres con lo que el backup trata aparte: `logs` y `crash-reports` en
    /// la raíz, `*.tmp` en cualquier sitio.
    const DIRS: [&str; 6] = ["a", "b", "c", "logs", "crash-reports", "x.tmp"];
    const FILES: [&str; 4] = ["f", "g", "h.tmp", "logs"];
    const EXCLUIDOS: [&str; 2] = ["logs", "crash-reports"];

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
        /// Una carpeta real de `game/` (la raíz incluida) o de un árbol externo.
        Dir(usize),
        /// Una carpeta de un árbol fuera de `game/` (la que da más juego).
        Externo(usize),
        /// Un antecesor de `game/`: la carpeta de la instancia, `instances/` o la de datos.
        Antecesor(usize),
        /// Un archivo real de cualquier árbol.
        Archivo(usize),
        Roto,
        /// Otro enlace creado antes.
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

    /// `a` como ruta relativa a la carpeta `desde`: `..` hasta el antecesor común y de
    /// ahí hacia abajo (así se enlaza `saves` en la práctica: `../../shared/saves`).
    /// Las dos son absolutas y `desde` es una carpeta real, sin enlaces en medio.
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

    /// Lo que tiene que llevar el backup, sin recorrer como él: la clausura de
    /// carpetas alcanzables desde la raíz (carpetas reales y enlaces a carpetas fuera
    /// de `game/` que no sean un antecesor de la raíz) y sus archivos (los enlaces a
    /// archivos, solo si apuntan dentro de `game/`). Devuelve el contenido de todos
    /// (cada archivo del test tiene uno propio, su ruta, así que lo identifica) y, de
    /// los que se alcanzan sin pasar por un enlace a una carpeta, su nombre en el zip
    /// (`game/…`) con su contenido. Los de dentro de una carpeta enlazada tienen el
    /// nombre del enlace que la metió primero, y eso depende del orden del recorrido.
    fn esperados(root: &Path) -> (BTreeSet<Vec<u8>>, BTreeMap<String, Vec<u8>>) {
        let mut vistas: HashSet<PathBuf> = HashSet::from([root.to_path_buf()]);
        // Carpeta y su ruta relativa en `game/` (`None` si se llegó por un enlace).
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
                        // Un enlace a una carpeta ya no da nombres seguros.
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

    /// El nombre del zip (`game/…`) no pasa por ningún enlace salvo, quizá, en el último
    /// tramo: ya está en el disco con ese mismo nombre bajo `game`.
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

    /// Lo que trae el zip del backup: nombre → contenido (`None` = carpeta).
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

    /// Con cualquier mezcla de enlaces (absolutos o relativos, a carpetas de otros discos, a antecesores de
    /// `game/`, a la raíz, a hermanos, a otros enlaces, rotos, a archivos dentro y fuera,
    /// repetidos) hacer un backup termina bien y el zip: solo tiene nombres limpios bajo
    /// `game/`, trae todo lo alcanzable (los mundos de un `saves` enlazado a otro disco)
    /// y nada más, no entra dos veces en la misma carpeta enlazada y no lleva enlaces a
    /// archivos de fuera.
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
                // Siempre una cadena: `game/cadena` → `ext0` y, dentro de ella, `ext0/salto` →
                // `ext1`. Los enlaces al azar rara vez componen dos saltos, y sin ella no se
                // nota que un enlace dentro de una carpeta enlazada deje de seguirse.
                fs::write(fuera.join("ext1/marca"), "ext1:marca").unwrap();
                symlink(fuera.join("ext0"), game.join("cadena")).unwrap();
                symlink(fuera.join("ext1"), fuera.join("ext0/salto")).unwrap();
                let todas: Vec<PathBuf> = dirs_game.iter().chain(&dirs_ext).cloned().collect();
                let mut creados: Vec<PathBuf> = Vec::new();
                for (n, (donde, dest, relativo, nombre)) in enlaces.iter().enumerate() {
                    let carpeta = &todas[donde % todas.len()];
                    // Una de cada cuatro se llama como lo que el backup omite por el nombre
                    // (`logs`, `crash-reports`, `*.tmp`); si el nombre ya existe, `lk{n}`.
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
                    // Absoluto o relativo a la carpeta del enlace.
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

                // Todo lo real de `game/` (salvo lo excluido) entra con su nombre.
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

                // Cada archivo alcanzable está y no hay otros (contenido por ruta, único por archivo).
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

                // Y con su nombre: lo de `game/` que no pasa por una carpeta enlazada (archivos
                // reales y enlaces a archivos de dentro, que se guardan con el nombre del enlace)
                // está con su contenido y el zip no trae más nombres de esos.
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

                // Los enlaces de `game/` (sus nombres se conocen): una carpeta de fuera
                // entra con su nombre y una sola vez; los demás destinos, no.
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

    /// Un enlace a un archivo de `game/` (fuera de las carpetas excluidas) entra con su
    /// nombre, aunque su contenido ya esté en el zip por el archivo real.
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
// Restaurar devuelve la versión y el loader (siempre una pareja compatible)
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

/// Cualquier combinación, válida o no: NeoForge con una versión de otro Minecraft, vanilla
/// con versión de loader…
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

/// Con el `instance.json` de la copia con cualquier combinación y la instancia en otra:
/// si la combinación es compatible, restaurar todo la devuelve; si no, falla con
/// `InvalidInput` y no cambia nada (ni la instancia, ni `game/`, ni se hace copia previa).
/// Si la copia trae la misma combinación que ya tiene la instancia, restaura igual aunque
/// ya no sea válida: no cambia nada que validar. Restaurar solo los mundos nunca toca la
/// versión. Lo que cambia la versión de una instancia es siempre compatible.
#[test]
fn restaurar_deja_siempre_una_pareja_compatible() {
    let rt = runtime();
    let tmp = tempfile::tempdir().unwrap();
    let core = rt.block_on(core(tmp.path()));
    TestRunner::new(config(24))
        .run(
            &(juego(), juego(), any::<bool>(), any::<bool>()),
            |(guardada, actual, solo_mundos, misma)| {
                // Sin esto, dos combinaciones iguales (y no válidas) casi nunca coinciden.
                let guardada = if misma { actual.clone() } else { guardada };
                let id = rt.block_on(instance(&core, "Pruebas"));
                let g = actual.clone();
                // La instancia ya estaba en esa combinación: se guarda sin validar.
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

/// Con una partida en marcha, las operaciones que cambian la instancia (backups,
/// restaurar, borrar la instancia, mundos y datapacks, arreglos del doctor; no las
/// capturas, que `delete_screenshot` deja borrar con el juego abierto) fallan con `instance_running` (el código de salida 7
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
                // Un nombre distinto por caso: si una operación borrara la instancia, el
                // id no se reutiliza y la partida falsa de este caso no afecta al siguiente.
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
