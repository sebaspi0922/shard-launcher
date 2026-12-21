//! Changing an instance's version from the UI (`change_in_core`) changes `game.mc`, `game.loader`
//! and `game.loader_version`, and leaves intact the fields of `game` that a newer Shard wrote
//! (#232).

use lcore::instance::{GameVersion, LoaderKind, NewInstance};
use lcore::{Core, Options};
use serde_json::{Value, json};
use shard_ui::change_version::{Change, change_in_core};

#[test]
fn cambiar_la_version_conserva_los_campos_de_game() {
    let dir = tempfile::tempdir().unwrap();
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    rt.block_on(async {
        let core = Core::open(Options {
            data_dir: Some(dir.path().to_path_buf()),
            offline: true,
            ..Default::default()
        })
        .await
        .unwrap();
        let game = GameVersion {
            mc: "1.21.1".into(),
            loader: LoaderKind::Vanilla,
            loader_version: None,
            extra: Default::default(),
        };
        let i = core
            .create_instance(NewInstance {
                name: "Mundo".into(),
                game,
            })
            .await
            .unwrap();
        let ruta = core.instance_dir(&i.id).unwrap().join("instance.json");
        let mut m: Value = serde_json::from_slice(&std::fs::read(&ruta).unwrap()).unwrap();
        m["game"]["futuro"] = json!({"a": [1, "dos"]});
        std::fs::write(&ruta, serde_json::to_vec_pretty(&m).unwrap()).unwrap();

        let c = Change {
            id: i.id.clone(),
            mc: "1.21.4".into(),
            loader: "fabric".into(),
            loader_version: Some("0.16.9".into()),
            backup_label: None,
        };
        let r = change_in_core(&core, c).await.unwrap();
        assert_eq!(r.game.mc, "1.21.4");

        let m: Value = serde_json::from_slice(&std::fs::read(&ruta).unwrap()).unwrap();
        assert_eq!(m["game"]["mc"], json!("1.21.4"));
        assert_eq!(m["game"]["loader"], json!("fabric"));
        assert_eq!(m["game"]["loader_version"], json!("0.16.9"));
        assert_eq!(
            m["game"]["futuro"],
            json!({"a": [1, "dos"]}),
            "se perdió game.futuro: {m}"
        );
    });
}
