//! La papelera es reversible y acotada: borrar y restaurar devuelve la misma
//! instancia con su `game/` y sus backups; restaurar no pisa a otra instancia
//! ni sus backups (ni los restos de uno que nadie reclama); purgar solo toca
//! `trash/`; y una operación que falla no deja la instancia partida.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;

use lcore::instance::{GameVersion, LoaderKind, NewInstance};
use lcore::secrets::MemoryStore;
use lcore::{Core, Options};
use proptest::prelude::*;
use proptest::test_runner::{Config, RngSeed};

fn config(cases: u32) -> Config {
    Config {
        cases,
        rng_seed: RngSeed::Fixed(0x53_4841_5244),
        failure_persistence: None,
        ..Config::default()
    }
}

async fn abrir(dir: &Path) -> Core {
    Core::open(Options {
        data_dir: Some(dir.to_path_buf()),
        secrets: Some(Arc::new(MemoryStore::default())),
        offline: true,
        ..Options::default()
    })
    .await
    .unwrap()
}

const NOMBRES: [&str; 2] = ["Alfa", "Beta"];

async fn crear(core: &Core, nombre: &str) -> String {
    core.create_instance(NewInstance {
        name: nombre.into(),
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

/// Ficheros de `instances/`, `trash/` y `backups/` con su contenido.
/// El contenido se resume (largo y principio) para que un fallo se lea.
fn foto(core: &Core) -> BTreeMap<String, String> {
    fn ir(base: &Path, dir: &Path, out: &mut BTreeMap<String, String>) {
        let Ok(rd) = std::fs::read_dir(dir) else {
            return;
        };
        for e in rd {
            let e = e.unwrap();
            let p = e.path();
            let rel = p
                .strip_prefix(base)
                .unwrap()
                .to_string_lossy()
                .replace('\\', "/");
            if e.file_type().unwrap().is_symlink() {
                out.insert(rel, "enlace".to_owned());
            } else if p.is_dir() {
                out.insert(format!("{rel}/"), String::new());
                ir(base, &p, out);
            } else {
                let bytes = std::fs::read(&p).unwrap();
                let texto: String = String::from_utf8_lossy(&bytes).chars().take(24).collect();
                out.insert(rel, format!("{} bytes: {texto:?}", bytes.len()));
            }
        }
    }
    let mut out = BTreeMap::new();
    for d in [
        core.paths().instances_dir(),
        core.paths().trash_dir(),
        core.paths().backups_dir(),
    ] {
        let base = d.parent().unwrap().to_path_buf();
        ir(&base, &d, &mut out);
    }
    out
}

fn poner_backups(core: &Core, id: &str, backups: &BTreeMap<String, String>) {
    let dir = core.paths().backups_dir().join(id);
    std::fs::create_dir_all(&dir).unwrap();
    for (nombre, texto) in backups {
        std::fs::write(dir.join(nombre), texto).unwrap();
    }
}

fn leer_backups(core: &Core, id: &str) -> BTreeMap<String, String> {
    let dir = core.paths().backups_dir().join(id);
    let mut out = BTreeMap::new();
    if let Ok(rd) = std::fs::read_dir(dir) {
        for e in rd {
            let e = e.unwrap();
            out.insert(
                e.file_name().to_string_lossy().into_owned(),
                std::fs::read_to_string(e.path()).unwrap(),
            );
        }
    }
    out
}

fn poner_marca(core: &Core, id: &str, marca: &str) {
    let game = core.instance_game_dir(id).unwrap();
    std::fs::create_dir_all(&game).unwrap();
    std::fs::write(game.join("options.txt"), marca).unwrap();
}

fn leer_marca(core: &Core, id: &str) -> Option<String> {
    std::fs::read_to_string(core.instance_game_dir(id).unwrap().join("options.txt")).ok()
}

/// El caso de la ficha: el id original queda libre en `instances/`, pero en
/// `backups/<id>` hay restos que no son de la instancia de la papelera.
#[tokio::test]
async fn restaurar_con_restos_de_backups_no_los_pisa_ni_parte_la_instancia() {
    let tmp = tempfile::tempdir().unwrap();
    let core = abrir(tmp.path()).await;
    let id = crear(&core, "Alfa").await;
    poner_marca(&core, &id, "mundo");
    let suyos: BTreeMap<String, String> = [("backup-1.zip".to_owned(), "suyo".to_owned())].into();
    poner_backups(&core, &id, &suyos);
    let t = core.delete_instance(&id).await.unwrap();

    let ajenos: BTreeMap<String, String> = [("resto.zip".to_owned(), "ajeno".to_owned())].into();
    poner_backups(&core, &id, &ajenos);

    let r = core.restore_instance(&t.trash_id).await.unwrap();

    assert_ne!(r.id, id, "no debe usar un id con backups de otro");
    assert_eq!(leer_backups(&core, &id), ajenos, "se tocaron los restos");
    assert_eq!(leer_backups(&core, &r.id), suyos);
    assert_eq!(leer_marca(&core, &r.id).as_deref(), Some("mundo"));
    assert_eq!(core.get_instance(&r.id).await.unwrap().id, r.id);
    assert!(core.list_trash().await.unwrap().is_empty());
    assert!(
        !core.instance_dir(&r.id).unwrap().join(".backups").exists(),
        "los backups quedaron dentro de la instancia"
    );
}

/// Si al borrar no se pueden mover los backups, la instancia no se queda a
/// medias en la papelera: o va todo o no va nada.
#[tokio::test]
async fn borrar_que_falla_no_deja_la_instancia_partida() {
    let tmp = tempfile::tempdir().unwrap();
    let core = abrir(tmp.path()).await;
    let id = crear(&core, "Alfa").await;
    poner_marca(&core, &id, "mundo");
    poner_backups(
        &core,
        &id,
        &[("backup-1.zip".to_owned(), "suyo".to_owned())].into(),
    );
    // Un `.backups` con contenido dentro de la instancia impide mover los backups ahí.
    let estorbo = core.instance_dir(&id).unwrap().join(".backups");
    std::fs::create_dir_all(&estorbo).unwrap();
    std::fs::write(estorbo.join("x"), "x").unwrap();
    let antes = foto(&core);

    let r = core.delete_instance(&id).await;

    assert!(r.is_err(), "el borrado debía fallar");
    assert_eq!(foto(&core), antes, "el fallo dejó el disco cambiado");
    assert_eq!(core.get_instance(&id).await.unwrap().id, id);
    assert!(core.list_trash().await.unwrap().is_empty());
}

/// Si al restaurar no se puede mirar `backups/<id>` (aquí `backups` es un
/// fichero y `try_exists` da ENOTDIR en Unix), no se mueve nada: la instancia
/// sigue entera en la papelera y se puede reintentar.
#[tokio::test]
async fn restaurar_que_no_puede_mirar_backups_deja_todo_en_la_papelera() {
    let tmp = tempfile::tempdir().unwrap();
    let core = abrir(tmp.path()).await;
    let id = crear(&core, "Alfa").await;
    poner_marca(&core, &id, "mundo");
    let suyos: BTreeMap<String, String> = [("backup-1.zip".to_owned(), "suyo".to_owned())].into();
    poner_backups(&core, &id, &suyos);
    let t = core.delete_instance(&id).await.unwrap();
    // `backups` pasa a ser un fichero: no se puede crear nada dentro.
    let backups = core.paths().backups_dir();
    std::fs::remove_dir_all(&backups).unwrap();
    std::fs::write(&backups, "no soy una carpeta").unwrap();
    let antes = foto(&core);

    let r = core.restore_instance(&t.trash_id).await;

    assert!(r.is_err(), "la restauración debía fallar");
    assert_eq!(foto(&core), antes, "el fallo dejó el disco cambiado");
    assert_eq!(core.list_trash().await.unwrap().len(), 1);

    // Arreglado el obstáculo, el reintento recupera todo.
    std::fs::remove_file(&backups).unwrap();
    let r = core.restore_instance(&t.trash_id).await.unwrap();
    assert_eq!(r.id, id);
    assert_eq!(leer_backups(&core, &r.id), suyos);
    assert_eq!(leer_marca(&core, &r.id).as_deref(), Some("mundo"));
}

/// Si los backups no se pueden mover cuando la instancia ya volvió a `instances/`,
/// la instancia regresa a la papelera con todo: no se queda partida. Solo Unix:
/// una carpeta `backups/` sin permiso de escritura hace fallar ese último paso.
#[cfg(unix)]
#[tokio::test]
async fn restaurar_que_falla_al_mover_los_backups_lo_deshace() {
    use std::os::unix::fs::PermissionsExt;

    let tmp = tempfile::tempdir().unwrap();
    let core = abrir(tmp.path()).await;
    let id = crear(&core, "Alfa").await;
    poner_marca(&core, &id, "mundo");
    let suyos: BTreeMap<String, String> = [("backup-1.zip".to_owned(), "suyo".to_owned())].into();
    poner_backups(&core, &id, &suyos);
    let t = core.delete_instance(&id).await.unwrap();
    let backups = core.paths().backups_dir();
    let permisos = |modo| std::fs::set_permissions(&backups, std::fs::Permissions::from_mode(modo));
    permisos(0o555).unwrap();
    // Con root (o un sistema que ignore los permisos) el fallo no se puede forzar.
    if std::fs::write(backups.join("prueba"), "x").is_ok() {
        permisos(0o755).unwrap();
        return;
    }
    let antes = foto(&core);

    let r = core.restore_instance(&t.trash_id).await;
    permisos(0o755).unwrap();

    assert!(r.is_err(), "la restauración debía fallar");
    assert_eq!(foto(&core), antes, "el fallo dejó el disco cambiado");
    assert_eq!(core.list_trash().await.unwrap().len(), 1);
    assert!(core.get_instance(&id).await.is_err());

    // Con permisos otra vez, el reintento recupera todo.
    let r = core.restore_instance(&t.trash_id).await.unwrap();
    assert_eq!(r.id, id);
    assert_eq!(leer_backups(&core, &r.id), suyos);
    assert_eq!(leer_marca(&core, &r.id).as_deref(), Some("mundo"));
}

/// Datos de versiones anteriores: un borrado antiguo que falló al mover los
/// backups dejó la instancia en la papelera (sin `.backups`) y los backups
/// propios en `backups/<id>`. Restaurar usa el id original y los reconecta.
#[tokio::test]
async fn restaurar_sin_backups_en_la_papelera_reconecta_los_de_backups() {
    let tmp = tempfile::tempdir().unwrap();
    let core = abrir(tmp.path()).await;
    let id = crear(&core, "Alfa").await;
    poner_marca(&core, &id, "mundo");
    let t = core.delete_instance(&id).await.unwrap();
    assert!(
        !core
            .paths()
            .trash_dir()
            .join(&t.trash_id)
            .join(".backups")
            .exists()
    );
    let suyos: BTreeMap<String, String> = [("backup-1.zip".to_owned(), "suyo".to_owned())].into();
    poner_backups(&core, &id, &suyos);

    let r = core.restore_instance(&t.trash_id).await.unwrap();

    assert_eq!(r.id, id, "debía volver con su id");
    assert_eq!(
        leer_backups(&core, &r.id),
        suyos,
        "los backups quedaron huérfanos"
    );
    assert_eq!(leer_marca(&core, &r.id).as_deref(), Some("mundo"));
    assert!(core.list_trash().await.unwrap().is_empty());
}

/// Si no se puede comprobar si hay backups que mover, borrar no manda la
/// instancia a la papelera sin ellos (se quedarían sueltos en `backups/`).
/// Solo Unix: el enlace que apunta a sí mismo da ELOOP al mirarlo.
#[cfg(unix)]
#[tokio::test]
async fn borrar_sin_poder_mirar_los_backups_no_deja_la_instancia_partida() {
    let tmp = tempfile::tempdir().unwrap();
    let core = abrir(tmp.path()).await;
    let id = crear(&core, "Alfa").await;
    poner_marca(&core, &id, "mundo");
    std::fs::create_dir_all(core.paths().backups_dir()).unwrap();
    std::os::unix::fs::symlink(&id, core.paths().backups_dir().join(&id)).unwrap();
    let antes = foto(&core);

    let r = core.delete_instance(&id).await;

    assert!(r.is_err(), "el borrado debía fallar");
    assert_eq!(foto(&core), antes, "el fallo dejó el disco cambiado");
    assert_eq!(leer_marca(&core, &id).as_deref(), Some("mundo"));
    assert!(core.list_trash().await.unwrap().is_empty());
}

/// Lo mismo al restaurar: si no se puede comprobar `.backups` en la papelera,
/// la instancia no vuelve con `.backups` dentro de `instances/<id>`.
#[cfg(unix)]
#[tokio::test]
async fn restaurar_sin_poder_mirar_los_backups_deja_todo_en_la_papelera() {
    let tmp = tempfile::tempdir().unwrap();
    let core = abrir(tmp.path()).await;
    let id = crear(&core, "Alfa").await;
    poner_marca(&core, &id, "mundo");
    let t = core.delete_instance(&id).await.unwrap();
    let enlace = core.paths().trash_dir().join(&t.trash_id).join(".backups");
    std::os::unix::fs::symlink(".backups", &enlace).unwrap();
    let antes = foto(&core);

    let r = core.restore_instance(&t.trash_id).await;

    assert!(r.is_err(), "la restauración debía fallar");
    assert_eq!(foto(&core), antes, "el fallo dejó el disco cambiado");
    assert_eq!(core.list_trash().await.unwrap().len(), 1);
    assert!(core.get_instance(&id).await.is_err());
}

/// Si al restaurar no se puede crear `backups/` (paso previo a mover nada), la
/// instancia sigue entera en la papelera. Solo Unix: con la carpeta de datos
/// sin permiso de escritura `create_dir_all(backups)` falla; con root se salta.
#[cfg(unix)]
#[tokio::test]
async fn restaurar_que_no_puede_crear_backups_deja_todo_en_la_papelera() {
    use std::os::unix::fs::PermissionsExt;

    let tmp = tempfile::tempdir().unwrap();
    let core = abrir(tmp.path()).await;
    let id = crear(&core, "Alfa").await;
    poner_marca(&core, &id, "mundo");
    let suyos: BTreeMap<String, String> = [("backup-1.zip".to_owned(), "suyo".to_owned())].into();
    poner_backups(&core, &id, &suyos);
    let t = core.delete_instance(&id).await.unwrap();
    let backups = core.paths().backups_dir();
    std::fs::remove_dir_all(&backups).unwrap();
    let raiz = backups.parent().unwrap().to_path_buf();
    let permisos = |modo| std::fs::set_permissions(&raiz, std::fs::Permissions::from_mode(modo));
    permisos(0o555).unwrap();
    if std::fs::create_dir(raiz.join("prueba")).is_ok() {
        std::fs::remove_dir(raiz.join("prueba")).unwrap();
        permisos(0o755).unwrap();
        return;
    }
    let antes = foto(&core);

    let r = core.restore_instance(&t.trash_id).await;
    permisos(0o755).unwrap();

    assert!(r.is_err(), "la restauración debía fallar");
    assert_eq!(foto(&core), antes, "el fallo dejó el disco cambiado");
    assert_eq!(core.list_trash().await.unwrap().len(), 1);

    let r = core.restore_instance(&t.trash_id).await.unwrap();
    assert_eq!(r.id, id);
    assert_eq!(leer_backups(&core, &r.id), suyos);
}

#[derive(Debug, Clone)]
enum Op {
    /// Nombre y si la instancia tiene backups propios.
    Crear(usize, bool),
    Borrar(usize),
    Restaurar(usize),
    Purgar(usize),
    /// Restos en `backups/<id>` de una instancia que no existe (o está en la papelera).
    Restos(usize),
}

fn ops() -> impl Strategy<Value = Vec<Op>> {
    prop::collection::vec(
        prop_oneof![
            3 => (0..NOMBRES.len(), prop::bool::weighted(0.5)).prop_map(|(k, b)| Op::Crear(k, b)),
            3 => (0..8usize).prop_map(Op::Borrar),
            3 => (0..8usize).prop_map(Op::Restaurar),
            1 => (0..8usize).prop_map(Op::Purgar),
            3 => (0..8usize).prop_map(Op::Restos),
        ],
        1..14,
    )
}

#[derive(Debug, Clone, PartialEq)]
struct Inst {
    id: String,
    marca: String,
    backups: BTreeMap<String, String>,
}

/// Lo que debe haber en disco, aparte de lo que no se toca.
#[derive(Default)]
struct Modelo {
    instancias: Vec<Inst>,
    papelera: Vec<(String, Inst)>,
    restos: BTreeMap<String, BTreeMap<String, String>>,
    n: usize,
}

async fn comprobar(core: &Core, m: &Modelo) -> Result<(), TestCaseError> {
    // Cada carpeta de instances/ es una instancia con su id.
    let mut en_disco = Vec::new();
    if let Ok(rd) = std::fs::read_dir(core.paths().instances_dir()) {
        for e in rd {
            en_disco.push(e.unwrap().file_name().to_string_lossy().into_owned());
        }
    }
    en_disco.sort();
    let mut esperadas: Vec<String> = m.instancias.iter().map(|i| i.id.clone()).collect();
    esperadas.sort();
    prop_assert_eq!(&en_disco, &esperadas);
    for i in &m.instancias {
        prop_assert_eq!(core.get_instance(&i.id).await.unwrap().id, i.id.clone());
        prop_assert_eq!(leer_marca(core, &i.id), Some(i.marca.clone()));
        prop_assert_eq!(leer_backups(core, &i.id), i.backups.clone());
        prop_assert!(!core.instance_dir(&i.id).unwrap().join(".backups").exists());
    }
    for (id, contenido) in &m.restos {
        prop_assert_eq!(&leer_backups(core, id), contenido);
    }
    // Nada más en backups/.
    let mut dirs = Vec::new();
    if let Ok(rd) = std::fs::read_dir(core.paths().backups_dir()) {
        for e in rd {
            dirs.push(e.unwrap().file_name().to_string_lossy().into_owned());
        }
    }
    dirs.sort();
    let mut esperadas: Vec<String> = m
        .instancias
        .iter()
        .filter(|i| !i.backups.is_empty())
        .map(|i| i.id.clone())
        .chain(m.restos.keys().cloned())
        .collect();
    esperadas.sort();
    prop_assert_eq!(dirs, esperadas);
    // La papelera lista lo mismo y lleva sus backups dentro.
    let lista = core.list_trash().await.unwrap();
    prop_assert_eq!(lista.len(), m.papelera.len());
    for (trash_id, i) in &m.papelera {
        let t = lista.iter().find(|t| &t.trash_id == trash_id);
        prop_assert!(t.is_some(), "falta {trash_id} en la papelera");
        prop_assert_eq!(&t.unwrap().instance.id, &i.id);
        let dentro = core.paths().trash_dir().join(trash_id).join(".backups");
        let mut vistos = BTreeMap::new();
        if let Ok(rd) = std::fs::read_dir(dentro) {
            for e in rd {
                let e = e.unwrap();
                vistos.insert(
                    e.file_name().to_string_lossy().into_owned(),
                    std::fs::read_to_string(e.path()).unwrap(),
                );
            }
        }
        prop_assert_eq!(vistos, i.backups.clone());
    }
    Ok(())
}

proptest! {
    #![proptest_config(config(64))]

    /// Secuencias de crear, borrar, restaurar, purgar y restos ajenos en
    /// `backups/`: tras cada paso el disco coincide con el modelo.
    #[test]
    fn la_papelera_es_reversible_y_no_pisa_nada(ops in ops()) {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        rt.block_on(async {
            let tmp = tempfile::tempdir().unwrap();
            let core = abrir(tmp.path()).await;
            let mut m = Modelo::default();
            for op in &ops {
                let antes = foto(&core);
                match op {
                    Op::Crear(k, con_backups) => {
                        let id = crear(&core, NOMBRES[*k]).await;
                        prop_assert!(!m.instancias.iter().any(|i| i.id == id), "id repetido {id}");
                        prop_assert!(!m.restos.contains_key(&id), "heredó restos de {id}");
                        m.n += 1;
                        let marca = format!("marca-{}", m.n);
                        poner_marca(&core, &id, &marca);
                        let mut backups = BTreeMap::new();
                        if *con_backups {
                            backups.insert(format!("backup-{}.zip", m.n), format!("zip-{}", m.n));
                            poner_backups(&core, &id, &backups);
                        }
                        m.instancias.push(Inst { id, marca, backups });
                    }
                    Op::Borrar(k) => {
                        if m.instancias.is_empty() { continue; }
                        let i = m.instancias.remove(k % m.instancias.len());
                        let r = core.delete_instance(&i.id).await;
                        prop_assert!(r.is_ok(), "borrar {} falló: {:?}", i.id, r.err());
                        m.papelera.push((r.unwrap().trash_id, i));
                    }
                    Op::Restaurar(k) => {
                        if m.papelera.is_empty() { continue; }
                        let (trash_id, i) = m.papelera.remove(k % m.papelera.len());
                        let r = core.restore_instance(&trash_id).await;
                        prop_assert!(
                            r.is_ok(),
                            "restaurar {trash_id} falló: {:?}; antes: {:?}",
                            r.as_ref().err(),
                            antes.keys().collect::<Vec<_>>()
                        );
                        let r = r.unwrap();
                        // Con backups propios no se pisan restos ajenos (otro id); sin
                        // ellos, los de `backups/<id>` son suyos y se reconectan.
                        let resto = m.restos.contains_key(&i.id) && !i.backups.is_empty();
                        let libre = !m.instancias.iter().any(|x| x.id == i.id) && !resto;
                        prop_assert_eq!(r.id == i.id, libre, "id {} -> {}", i.id, r.id);
                        prop_assert!(!m.instancias.iter().any(|x| x.id == r.id));
                        let mut i = i;
                        if r.id == i.id && i.backups.is_empty() {
                            if let Some(suyos) = m.restos.remove(&i.id) {
                                i.backups = suyos;
                            }
                        } else {
                            prop_assert!(!m.restos.contains_key(&r.id), "pisó restos de {}", r.id);
                        }
                        m.instancias.push(Inst { id: r.id, ..i });
                    }
                    Op::Purgar(k) => {
                        if m.papelera.is_empty() { continue; }
                        let (trash_id, _) = m.papelera.remove(k % m.papelera.len());
                        core.purge_instance(&trash_id).await.unwrap();
                    }
                    Op::Restos(k) => {
                        // Los ids de lo que hay en la papelera (para que los restos
                        // choquen con una restauración) y alguno suelto.
                        let mut ids: Vec<String> =
                            m.papelera.iter().map(|(_, i)| i.id.clone()).collect();
                        ids.extend(["alfa", "beta", "alfa-2"].map(String::from));
                        let id = ids[*k % ids.len()].clone();
                        let ocupado = m.instancias.iter().any(|i| i.id == id)
                            || m.restos.contains_key(&id);
                        if ocupado { continue; }
                        m.n += 1;
                        let contenido: BTreeMap<String, String> =
                            [(format!("resto-{}.zip", m.n), format!("resto-{}", m.n))].into();
                        poner_backups(&core, &id, &contenido);
                        m.restos.insert(id, contenido);
                    }
                }
                comprobar(&core, &m).await?;
            }
            Ok(())
        })?;
    }
}
