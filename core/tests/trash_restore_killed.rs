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
