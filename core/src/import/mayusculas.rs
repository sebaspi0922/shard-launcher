//! Una instancia cuyo id solo se diferencia en mayúsculas de una carpeta que ya está en
//! `instances/` no se importa, también en `--dry-run`: Prism y Roxy la saltan con el motivo
//! e importan las demás; `.minecraft` (una sola, con `--name`) da `instance_id_case_conflict`
//! y no copia nada. La propiedad con pares de ids está en `instance/mayusculas.rs`; aquí se
//! ve cómo llega por la API de cada uno.

use std::fs;
use std::path::Path;
use std::sync::Arc;

use crate::launcher::Core;
use crate::secrets::MemoryStore;
use crate::{Error, Options};

use super::{DotMinecraftImport, PrismImport, RoxyImportOptions};

fn escribir(path: &Path, contenido: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, contenido).unwrap();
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

/// `instances/MUNDO` hecha a mano: el id de «Mundo» (`mundo`) choca con ella.
fn mundo_a_mano(core: &Core) {
    escribir(
        &core.paths().instances_dir().join("MUNDO/instance.json"),
        r#"{"schema":1,"id":"MUNDO","name":"Mundo","game":{"mc":"1.21","loader":"vanilla"},"created_at":0}"#,
    );
}

/// Ids de `instances/`, ordenados.
async fn ids(core: &Core) -> Vec<String> {
    let mut ids: Vec<String> = core
        .list_instances()
        .await
        .unwrap()
        .into_iter()
        .map(|i| i.id)
        .collect();
    ids.sort();
    ids
}

/// Prism y Roxy: «Mundo» sale saltada con un motivo que nombra los dos ids y la carpeta
/// que hay que renombrar; «Otra» se importa (en `dry_run`, solo se planea).
async fn comprobar_saltada(
    core: &Core,
    dry_run: bool,
    planeadas: Vec<(String, String, Option<String>)>,
    importadas: Vec<String>,
) {
    let mundo = planeadas.iter().find(|p| p.0 == "Mundo").expect("Mundo en el plan");
    let motivo = mundo.2.as_deref().expect("Mundo saltada");
    assert!(motivo.contains("mundo") && motivo.contains("MUNDO"), "{motivo}");
    assert!(motivo.contains("cambia el nombre de esa carpeta"), "{motivo}");
    let otra = planeadas.iter().find(|p| p.0 == "Otra").expect("Otra en el plan");
    assert_eq!((otra.1.as_str(), otra.2.as_deref()), ("otra", None));
    if dry_run {
        assert!(importadas.is_empty());
        assert_eq!(ids(core).await, ["MUNDO"]);
    } else {
        assert_eq!(importadas, ["otra"]);
        assert_eq!(ids(core).await, ["MUNDO", "otra"]);
    }
    let lista = core.list_instances().await.unwrap();
    assert!(crate::instance::case_conflicts(&lista).is_empty());
}

/// Error propio con los dos ids, y en `instances/` sigue solo la hecha a mano.
async fn comprobar<T: std::fmt::Debug>(core: &Core, r: crate::Result<T>) {
    match r {
        Err(Error::InstanceIdCaseConflict { id, existing }) => {
            assert_eq!((id.as_str(), existing.as_str()), ("mundo", "MUNDO"));
        }
        otro => panic!("se esperaba instance_id_case_conflict: {otro:?}"),
    }
    let ids: Vec<String> = core
        .list_instances()
        .await
        .unwrap()
        .into_iter()
        .map(|i| i.id)
        .collect();
    assert_eq!(ids, ["MUNDO"]);
}

#[tokio::test]
async fn prism() {
    let tmp = tempfile::tempdir().unwrap();
    for nombre in ["Mundo", "Otra"] {
        let src = tmp.path().join("prism/instances").join(nombre);
        escribir(&src.join("instance.cfg"), &format!("name={nombre}\n"));
        escribir(
            &src.join("mmc-pack.json"),
            r#"{"components":[{"uid":"net.minecraft","version":"1.20.1"}],"formatVersion":1}"#,
        );
        escribir(&src.join(".minecraft/options.txt"), "fov:70");
    }
    let core = abrir(&tmp.path().join("data")).await;
    mundo_a_mano(&core);
    for dry_run in [true, false] {
        let opts = PrismImport {
            source: tmp.path().join("prism"),
            instances: Vec::new(),
            dry_run,
            force: false,
        };
        let r = core.import_prism(&opts).await.unwrap();
        let planeadas = r.instances.into_iter().map(|p| (p.name, p.new_id, p.skipped_reason));
        comprobar_saltada(&core, dry_run, planeadas.collect(), r.imported).await;
    }
}

#[tokio::test]
async fn roxy() {
    let tmp = tempfile::tempdir().unwrap();
    let roxy = tmp.path().join(".roxy");
    for (carpeta, nombre) in [("mundo-1700000000", "Mundo"), ("otra-1700000001", "Otra")] {
        let dir = roxy.join("game/accounts/acc/instances").join(carpeta);
        escribir(
            &dir.join("instance.json"),
            &format!(
                r#"{{"id":"{carpeta}","name":"{nombre}","mcVersion":"1.20.1","loaderType":"fabric","loaderVersion":"0.15.0"}}"#
            ),
        );
        escribir(&dir.join("options.txt"), "fov:70");
    }
    let core = abrir(&tmp.path().join("data")).await;
    mundo_a_mano(&core);
    for dry_run in [true, false] {
        let opts = RoxyImportOptions {
            source_root: roxy.clone(),
            link_shared: false,
            dry_run,
            ..RoxyImportOptions::default()
        };
        // El plan es el mismo con y sin `dry_run`: se mira en `plan_roxy_import`.
        let plan = core.plan_roxy_import(&opts).await.unwrap();
        let r = core.import_roxy(&opts).await.unwrap();
        let planeadas = plan.instances.into_iter().map(|p| (p.name, p.new_id, p.skipped_reason));
        comprobar_saltada(&core, dry_run, planeadas.collect(), r.imported).await;
    }
}

#[tokio::test]
async fn dot_minecraft() {
    let tmp = tempfile::tempdir().unwrap();
    let src = tmp.path().join(".minecraft");
    escribir(
        &src.join("versions/1.20.1/1.20.1.json"),
        r#"{"id":"1.20.1","type":"release"}"#,
    );
    escribir(&src.join("options.txt"), "fov:70");
    let core = abrir(&tmp.path().join("data")).await;
    mundo_a_mano(&core);
    for dry_run in [true, false] {
        let mut opts = DotMinecraftImport::new(&src);
        opts.name = Some("Mundo".into());
        opts.dry_run = dry_run;
        comprobar(&core, core.import_dot_minecraft(&opts).await).await;
    }
}
