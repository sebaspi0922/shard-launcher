//! Desactivar un mod con el Doctor (`DisableMod`) o con la bisección lo
//! renombra como Contenido: mismo nombre que `disabled_path`, y Contenido lo
//! lee como el mismo mod desactivado.

use std::collections::BTreeSet;
use std::sync::Arc;

use proptest::prelude::*;
use proptest::test_runner::TestRunner;

use super::*;
use crate::Options;
use crate::doctor::FixAction;
use crate::instance::{GameVersion, LoaderKind, NewInstance};
use crate::proptest_util::config;
use crate::secrets::MemoryStore;

/// Nombres de mod: con mayúsculas, puntos y `.disabled` dentro del nombre.
fn nombres() -> impl Strategy<Value = String> {
    (
        prop_oneof![
            Just("a"),
            Just("B"),
            Just("x.y"),
            Just("mod-1"),
            Just("p.disabled")
        ],
        prop_oneof![Just(".jar"), Just(".JAR"), Just(".zip"), Just(".litemod")],
    )
        .prop_map(|(s, e)| format!("{s}{e}"))
}

fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
}

#[test]
fn doctor_y_biseccion_dan_el_nombre_de_disabled_path() {
    let rt = runtime();
    let mut r = TestRunner::new(config(24));
    r.run(&nombres(), |nombre| {
        rt.block_on(async {
            let dir = tempfile::tempdir().unwrap();
            let core = Core::open(Options {
                data_dir: Some(dir.path().to_path_buf()),
                secrets: Some(Arc::new(MemoryStore::default())),
                offline: true,
                ..Options::default()
            })
            .await
            .unwrap();
            let inst = core
                .create_instance(NewInstance {
                    name: "Ida y vuelta".into(),
                    game: GameVersion {
                        mc: "1.21.1".into(),
                        loader: LoaderKind::Fabric,
                        loader_version: None,
                        extra: Default::default(),
                    },
                })
                .await
                .unwrap();
            let mods = core.instance_game_dir(&inst.id).unwrap().join("mods");
            std::fs::create_dir_all(&mods).unwrap();
            let activo = mods.join(&nombre);
            let esperado = crate::content::disabled_path(&activo);

            // Doctor.
            std::fs::write(&activo, "x").unwrap();
            core.apply_fix(
                &inst.id,
                &FixAction::DisableMod {
                    file_name: nombre.clone(),
                },
            )
            .await
            .unwrap();
            assert!(esperado.exists(), "Doctor no dejó {esperado:?}");
            assert!(!activo.exists());
            std::fs::rename(&esperado, &activo).unwrap();

            // Bisección.
            let universo = vec![nombre.clone()];
            set_enabled(&mods, &universo, &BTreeSet::new())
                .await
                .unwrap();
            assert!(esperado.exists(), "la bisección no dejó {esperado:?}");
            assert!(!activo.exists());
            set_enabled(&mods, &universo, &universo.iter().cloned().collect())
                .await
                .unwrap();
            assert!(activo.exists() && !esperado.exists());
        });
        Ok(())
    })
    .unwrap();
}
