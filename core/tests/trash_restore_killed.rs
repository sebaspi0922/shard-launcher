//! Shard is killed while it restores an instance from the trash.

mod comun;

use lcore::backup::BackupRequest;

/// Killed between moving the folder and taking its backups out (`place_trashed`): the next start
/// puts them where they are looked for.
#[tokio::test]
async fn a_restore_killed_halfway_gives_the_backups_back() {
    let tmp = tempfile::tempdir().unwrap();
    let (core, id) = comun::abrir_con_instancia(tmp.path()).await;
    core.create_backup(&id, BackupRequest::default())
        .await
        .unwrap();
    let trash_id = core.delete_instance(&id).await.unwrap().trash_id;
    let dir = core.instance_dir(&id).unwrap();
    std::fs::rename(core.paths().trash_dir().join(&trash_id), &dir).unwrap();
    drop(core);

    let core = comun::abrir_sin_red(tmp.path()).await;
    let seen = core.list_backups(&id).await.unwrap().len();
    core.create_backup(&id, BackupRequest::default())
        .await
        .unwrap();
    let deleted = core.delete_instance(&id).await;
    assert!(
        seen == 1 && deleted.is_ok(),
        "backups seen: {seen}, delete: {deleted:?}"
    );
}

/// The same, but a backup was made before that next start: those of the trash join it, with their
/// names and pins, and none is replaced.
#[tokio::test]
async fn the_backups_of_a_cut_restore_join_the_new_ones() {
    let tmp = tempfile::tempdir().unwrap();
    let (core, id) = comun::abrir_con_instancia(tmp.path()).await;
    let request = |label: &str| BackupRequest {
        label: Some(label.into()),
        pinned: true,
        automatic: false,
    };
    let old = core.create_backup(&id, request("old")).await.unwrap();
    let same = core.create_backup(&id, request("same")).await.unwrap();
    let backups = core.paths().backups_dir().join(&id);
    let inside = core.instance_dir(&id).unwrap().join(".backups");
    std::fs::rename(&backups, &inside).unwrap();
    let new = core.create_backup(&id, request("new")).await.unwrap();
    // One with the same name in both places.
    let clash = format!("{}.zip", same.id);
    std::fs::copy(
        backups.join(format!("{}.zip", new.id)),
        backups.join(&clash),
    )
    .unwrap();
    let kept = std::fs::read(backups.join(&clash)).unwrap();
    drop(core);

    let core = comun::abrir_sin_red(tmp.path()).await;
    let list = core.list_backups(&id).await.unwrap();
    for made in [&old, &new] {
        let found = list.iter().find(|e| e.id == made.id);
        let found = found.map(|e| (e.label.clone(), e.pinned));
        assert_eq!(found, Some((made.label.clone(), true)), "{list:?}");
    }
    assert_eq!(std::fs::read(backups.join(&clash)).unwrap(), kept);
    assert!(inside.join(&clash).exists(), "nothing is lost");

    // Without the clash, nothing stays inside.
    std::fs::remove_file(backups.join(&clash)).unwrap();
    drop(core);
    let core = comun::abrir_sin_red(tmp.path()).await;
    assert_eq!(core.list_backups(&id).await.unwrap().len(), 3);
    assert!(!inside.exists());
}
