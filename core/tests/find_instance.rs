//! Looking up an instance by id or by name (docs/cli-json.md): one whose `instance.json` cannot be
//! read gives that error, never another instance that looks like it.

mod comun;

use std::process::Command;

use comun::{abrir_con_instancia, abrir_sin_red, write};
use lcore::instance::{GameVersion, LoaderKind, NewInstance};
use lcore::{Core, Error};

async fn create(core: &Core, name: &str) -> String {
    core.create_instance(NewInstance {
        name: name.into(),
        game: GameVersion {
            mc: "1.21".into(),
            loader: LoaderKind::Vanilla,
            loader_version: None,
            extra: Default::default(),
        },
    })
    .await
    .unwrap()
    .id
}

fn damage(core: &Core, id: &str) {
    let json = core.paths().instances_dir().join(id).join("instance.json");
    std::fs::write(json, b"{ no es json").unwrap();
}

/// `survival-2` keeps the name of `survival` in one case, and only its id looks like it in the other.
#[tokio::test]
async fn its_exact_id_does_not_give_another_instance() {
    for second in ["Survival", "Creativo"] {
        let tmp = tempfile::tempdir().unwrap();
        let core = abrir_sin_red(tmp.path()).await;
        let first = create(&core, "Survival").await;
        let other = create(&core, "Survival").await;
        assert_eq!([&*first, &*other], ["survival", "survival-2"]);
        core.update_instance(&other, |i| i.name = second.into())
            .await
            .unwrap();
        damage(&core, &first);

        let found = core.find_instance(&first).await.map(|i| i.id);
        assert!(matches!(found, Err(Error::Json { .. })), "{found:?}");
    }
}

#[tokio::test]
async fn deleting_a_world_of_it_leaves_the_world_of_another() {
    let tmp = tempfile::tempdir().unwrap();
    let core = abrir_sin_red(tmp.path()).await;
    let (first, other) = (
        create(&core, "Survival").await,
        create(&core, "Survival").await,
    );
    let world = |id: &str| core.instance_game_dir(id).unwrap().join("saves/World");
    write(world(&first).join("level.dat"), b"first");
    write(world(&other).join("level.dat"), b"other");
    damage(&core, &first);

    let out = Command::new(env!("CARGO_BIN_EXE_shard"))
        .arg("--data-dir")
        .arg(tmp.path())
        .args(["--offline", "world", "delete", &first, "World", "--yes"])
        .output()
        .unwrap();
    assert!(
        world(&other).join("level.dat").is_file(),
        "the world of {other} was deleted: {}",
        String::from_utf8_lossy(&out.stdout)
    );
    assert!(!out.status.success());
}

/// It exists: the error says what is wrong with the file, not that there is no such instance.
#[tokio::test]
async fn a_damaged_instance_json_is_not_a_missing_instance() {
    let tmp = tempfile::tempdir().unwrap();
    let (core, id) = abrir_con_instancia(tmp.path()).await;
    let json = core.paths().instances_dir().join(&id).join("instance.json");
    let whole = std::fs::read_to_string(&json).unwrap();
    for damaged in [
        "{ \"schema\": 1,".to_owned(),
        format!("\u{feff}{whole}"),
        whole.replace("\"vanilla\"", "\"a-newer-loader\""),
    ] {
        assert_ne!(damaged, whole);
        std::fs::write(&json, damaged).unwrap();
        let found = core.find_instance(&id).await;
        assert!(matches!(found, Err(Error::Json { .. })), "{found:?}");
        assert!(found.unwrap_err().to_string().contains("instance.json"));
    }
}

/// Upper or lower case does not matter, also in the letters that are not English ones.
#[tokio::test]
async fn a_name_with_accents_is_found_in_any_case() {
    let tmp = tempfile::tempdir().unwrap();
    let (core, id) = abrir_con_instancia(tmp.path()).await;
    for (name, query) in [
        ("Survival", "survival"),
        ("Ñandú", "ñandú"),
        ("Época Medieval", "época medieval"),
        ("Мир", "мир"),
    ] {
        core.update_instance(&id, |i| i.name = name.into())
            .await
            .unwrap();
        let found = core.find_instance(query).await.map(|i| i.id);
        assert_eq!(found.ok(), Some(id.clone()), "{name:?} as {query:?}");
    }
}

/// By name it is not another one either. Its name is read if the file is still JSON; if not, its id
/// says which name it was created with.
#[tokio::test]
async fn its_name_does_not_give_another_instance() {
    for json in [
        r#"{"schema": 1, "name": "Survival", "game": 7}"#,
        "{ no es json",
    ] {
        let tmp = tempfile::tempdir().unwrap();
        let core = abrir_sin_red(tmp.path()).await;
        let (first, other) = (
            create(&core, "Survival").await,
            create(&core, "Survival").await,
        );
        let path = core.paths().instances_dir().join(&first);
        std::fs::write(path.join("instance.json"), json).unwrap();
        let world = core.instance_game_dir(&other).unwrap().join("saves/World");
        write(world.join("level.dat"), b"other");
        for query in ["Survival", "SURVIVAL"] {
            let out = Command::new(env!("CARGO_BIN_EXE_shard"))
                .arg("--data-dir")
                .arg(tmp.path())
                .args(["--offline", "world", "delete", query, "World", "--yes"])
                .output()
                .unwrap();
            assert!(
                world.join("level.dat").is_file(),
                "{json}: {query} deleted the world of {other}"
            );
            assert_eq!(out.status.code(), Some(4), "ambiguous");
        }
        // The start of its id.
        let found = core.find_instance("surv").await.map(|i| i.id);
        assert!(
            matches!(found, Err(Error::AmbiguousInstance { .. })),
            "{found:?}"
        );
        // The other one is still there by its id, and by a name that is only its own.
        assert_eq!(core.find_instance(&other).await.unwrap().id, other);
        core.update_instance(&other, |i| i.name = "Creativo".into())
            .await
            .unwrap();
        assert_eq!(core.find_instance("creativo").await.unwrap().id, other);
        // And with no other called like that, the error says what is wrong with it.
        let found = core.find_instance("Survival").await.map(|i| i.id);
        assert!(matches!(found, Err(Error::Json { .. })), "{found:?}");
    }
}

/// Two names that only differ in case: the one that is written as it is wins.
#[tokio::test]
async fn the_exact_name_wins_over_one_in_another_case() {
    let tmp = tempfile::tempdir().unwrap();
    let core = abrir_sin_red(tmp.path()).await;
    for (one, two) in [("Época", "época"), ("Hardcore", "HARDCORE")] {
        let ids = [create(&core, one).await, create(&core, two).await];
        for (name, id) in [(one, &ids[0]), (two, &ids[1])] {
            let found = core.find_instance(name).await.map(|i| i.id);
            assert_eq!(found.ok().as_ref(), Some(id), "{name}");
        }
        let mixed = core
            .find_instance(&two.to_uppercase().replace('H', "h"))
            .await;
        assert!(
            matches!(mixed, Err(Error::AmbiguousInstance { .. })),
            "{mixed:?}"
        );
    }
}
