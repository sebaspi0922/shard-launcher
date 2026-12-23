//! Two Shard processes (the app and the CLI or the MCP) that record content of an instance at the
//! same time. The locks in memory are of the whole process, so here the other one is its turn.

use super::*;
use crate::content::horizon::{MOD_LIST, read_mod_list, set_mod, with_mod};
use crate::content::save_index;

fn entry(file: &str) -> ContentFile {
    ContentFile {
        kind: "mod".into(),
        file: file.into(),
        enabled: true,
        source: "modrinth".into(),
        project_id: Some("P".into()),
        project_name: None,
        version_id: None,
        version_number: None,
        sha1: None,
        url: None,
        category: None,
    }
}

#[tokio::test]
async fn content_json_keeps_what_both_record() {
    let env = env().await;
    let inst = instance(&env, "1.21.1", LoaderKind::Fabric).await;
    let path = env.content.index_path(&inst.id).unwrap();

    let turn = env.core.save_turn("content").await;
    let mut other = load_index(&path).await.unwrap();
    let here = update_index(&env.content, &inst.id, |idx| {
        idx.upsert(entry("here.jar"));
        Ok(())
    });
    let there = async {
        tokio::time::sleep(Duration::from_millis(50)).await;
        other.upsert(entry("there.jar"));
        save_index(&path, &other).await.unwrap();
        drop(turn);
    };
    let (saved, ()) = tokio::join!(here, there);
    saved.unwrap();

    let index = load_index(&path).await.unwrap();
    let files: Vec<_> = index.files.iter().map(|f| f.file.as_str()).collect();
    assert_eq!(files, ["there.jar", "here.jar"]);
}

#[tokio::test]
async fn horizon_mods_txt_keeps_what_both_turn_on() {
    let env = env().await;
    let dir = tempfile::tempdir().unwrap();

    let turn = env.core.save_turn("content").await;
    let other = read_mod_list(dir.path()).await.unwrap();
    let there = async {
        tokio::time::sleep(Duration::from_millis(50)).await;
        std::fs::write(dir.path().join(MOD_LIST), with_mod(&other, "there", true)).unwrap();
        drop(turn);
    };
    let (saved, ()) = tokio::join!(set_mod(&env.core, dir.path(), "here", true), there);
    saved.unwrap();

    let list = read_mod_list(dir.path()).await.unwrap();
    assert_eq!(list, "mod.there:true\nmod.here:true\n");
}
