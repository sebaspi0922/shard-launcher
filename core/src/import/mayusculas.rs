//! Cada importador (Prism, Roxy y `.minecraft`) rechaza con `instance_id_case_conflict` una
//! instancia cuyo id solo se diferencia en mayúsculas de una que ya está en `instances/`,
//! también en `--dry-run`, y no copia nada. La propiedad con pares de ids está en
//! `instance/mayusculas.rs`; aquí se ve que el error llega por la API de cada uno.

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
    let src = tmp.path().join("prism/instances/Mundo");
    escribir(&src.join("instance.cfg"), "name=Mundo\n");
    escribir(
        &src.join("mmc-pack.json"),
        r#"{"components":[{"uid":"net.minecraft","version":"1.20.1"}],"formatVersion":1}"#,
    );
    escribir(&src.join(".minecraft/options.txt"), "fov:70");
    let core = abrir(&tmp.path().join("data")).await;
    mundo_a_mano(&core);
    for dry_run in [true, false] {
        let opts = PrismImport {
            source: tmp.path().join("prism"),
            instances: Vec::new(),
            dry_run,
            force: false,
        };
        comprobar(&core, core.import_prism(&opts).await).await;
    }
}

#[tokio::test]
async fn roxy() {
    let tmp = tempfile::tempdir().unwrap();
    let roxy = tmp.path().join(".roxy");
    let dir = roxy.join("game/accounts/acc/instances/mundo-1700000000");
    escribir(
        &dir.join("instance.json"),
        r#"{"id":"mundo-1700000000","name":"Mundo","mcVersion":"1.20.1","loaderType":"fabric","loaderVersion":"0.15.0"}"#,
    );
    escribir(&dir.join("options.txt"), "fov:70");
    let core = abrir(&tmp.path().join("data")).await;
    mundo_a_mano(&core);
    for dry_run in [true, false] {
        let opts = RoxyImportOptions {
            source_root: roxy.clone(),
            link_shared: false,
            dry_run,
            ..RoxyImportOptions::default()
        };
        comprobar(&core, core.import_roxy(&opts).await).await;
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
