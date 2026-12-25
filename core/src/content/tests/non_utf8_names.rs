//! Files whose name is not UTF-8 (unpacked from an old zip, copied from another system): the list
//! shows them with a `�`.

use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt;

use super::*;

/// «café.jar» in Latin-1.
const ODD: &[u8] = b"caf\xe9.jar";

async fn with_odd_name(env: &Env) -> (Instance, PathBuf) {
    let inst = instance(env, "1.21.1", LoaderKind::Fabric).await;
    let mods = game_dir(env, &inst).join("mods");
    std::fs::create_dir_all(&mods).unwrap();
    std::fs::write(mods.join(OsStr::from_bytes(ODD)), b"odd").unwrap();
    (inst, mods)
}

/// Modrinth knows `good.jar` and nothing else.
async fn mock_good(env: &Env) {
    let v = Ver::new("v", "P", "good.jar", b"good");
    Mock::given(method("POST"))
        .and(path("/v2/version_files"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(json!({ sha1_hex(b"good"): v.json(&env.server) })),
        )
        .mount(&env.server)
        .await;
    Mock::given(method("GET"))
        .and(path("/v2/projects"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([])))
        .mount(&env.server)
        .await;
}

#[tokio::test]
async fn identify_goes_on_with_the_other_files() {
    let env = env().await;
    let (inst, mods) = with_odd_name(&env).await;
    std::fs::write(mods.join("good.jar"), b"good").unwrap();
    // A datapack in a world with such a name, and two mods that show up with the same one.
    let packs = game_dir(&env, &inst)
        .join("saves")
        .join(OsStr::from_bytes(b"ni\xf1o"))
        .join("datapacks");
    std::fs::create_dir_all(&packs).unwrap();
    std::fs::write(packs.join("p.zip"), b"pack").unwrap();
    std::fs::write(mods.join(OsStr::from_bytes(b"x\xe1.jar")), b"1").unwrap();
    std::fs::write(mods.join(OsStr::from_bytes(b"x\xe9.jar")), b"2").unwrap();
    mock_good(&env).await;
    let r = env.content.identify(&inst.id).await.unwrap();
    assert_eq!(r.identified.len(), 1);
    assert_eq!(r.identified[0].file, "good.jar");
    assert_eq!(r.unmatched.len(), 3, "{:?}", r.unmatched);
}

#[tokio::test]
async fn it_can_be_disabled_enabled_and_removed() {
    let env = env().await;
    let (inst, mods) = with_odd_name(&env).await;
    let name = env.content.list(&inst.id).await.unwrap()[0].file.clone();
    let on = mods.join(OsStr::from_bytes(ODD));
    let off = mods.join(OsStr::from_bytes(b"caf\xe9.jar.disabled"));

    env.content
        .set_enabled(&inst.id, &name, false)
        .await
        .unwrap();
    assert!(off.exists() && !on.exists());
    env.content
        .set_enabled(&inst.id, &name, true)
        .await
        .unwrap();
    assert_eq!(std::fs::read(&on).unwrap(), b"odd");
    assert!(!off.exists());
    env.content.remove(&inst.id, &name).await.unwrap();
    assert!(!on.exists());
}

/// Minecraft loads a folder called `x.disabled`: a datapack has to go to `.disabled/`.
#[tokio::test]
async fn a_datapack_goes_to_the_disabled_folder() {
    let env = env().await;
    let inst = instance(&env, "1.21.1", LoaderKind::Fabric).await;
    let packs = game_dir(&env, &inst).join("saves/m/datapacks");
    let odd = OsStr::from_bytes(b"ni\xf1o");
    std::fs::create_dir_all(packs.join(odd)).unwrap();
    let name = env.content.list(&inst.id).await.unwrap()[0].file.clone();
    env.content
        .set_enabled(&inst.id, &name, false)
        .await
        .unwrap();
    assert!(packs.join(".disabled").join(odd).is_dir());
    env.content
        .set_enabled(&inst.id, &name, true)
        .await
        .unwrap();
    assert!(packs.join(odd).is_dir());
}

/// Two files that show up with the same name: neither is touched, as nobody knows which one.
#[tokio::test]
async fn the_same_shown_name_twice_is_an_error() {
    let env = env().await;
    let (inst, mods) = with_odd_name(&env).await;
    let other = mods.join(OsStr::from_bytes(b"caf\xe8.jar"));
    std::fs::write(&other, b"other").unwrap();
    let name = env.content.list(&inst.id).await.unwrap()[0].file.clone();
    let off = env.content.set_enabled(&inst.id, &name, false).await;
    assert_eq!(off.unwrap_err().kind(), "invalid_input");
    let removed = env.content.remove(&inst.id, &name).await;
    assert_eq!(removed.unwrap_err().kind(), "invalid_input");
    assert!(other.exists() && mods.join(OsStr::from_bytes(ODD)).exists());
}
