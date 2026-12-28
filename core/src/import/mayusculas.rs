//! Each importer (Prism, Roxy and `.minecraft`) rejects with `instance_id_case_conflict` an
//! instance whose id differs only in case from one already in `instances/`, also in
//! `--dry-run`, and copies nothing. The property with id pairs is in
//! `instance/mayusculas.rs`; here we see that the error arrives through each one's API.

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

/// `instances/MUNDO` made by hand: the id of "Mundo" (`mundo`) collides with it.
fn mundo_a_mano(core: &Core) {
    escribir(
        &core.paths().instances_dir().join("MUNDO/instance.json"),
        r#"{"schema":1,"id":"MUNDO","name":"Mundo","game":{"mc":"1.21","loader":"vanilla"},"created_at":0}"#,
    );
}

/// Own error with both ids, and in `instances/` only the hand-made one remains.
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
        // Only that one is left out: the error comes with the report.
        let r = core.import_prism(&opts).await.unwrap();
        assert!(r.instances[0].skipped_reason.is_some());
        comprobar(&core, r.failed.map_or(Ok(()), Err)).await;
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
        // Only that one is left out: the error comes with the report.
        let r = core.import_roxy(&opts).await.unwrap();
        assert!(r.plan.instances[0].skipped_reason.is_some());
        comprobar(&core, r.failed.map_or(Ok(()), Err)).await;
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
