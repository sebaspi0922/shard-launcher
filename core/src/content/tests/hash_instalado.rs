//! Icons, new versions and identify use the SHA-1 of the current content of each
//! jar, even if the hash cache remembers what was there before.

use std::path::Path;
use std::time::{Duration, SystemTime};

use super::*;

/// Writes the jar with a date of `horas` hours ago (older than the hash cache's
/// margin, so it is remembered). The same number of hours always gives the same
/// date, also across separate calls.
fn jar(ruta: &Path, datos: &[u8], horas: u64) {
    static AHORA: std::sync::OnceLock<SystemTime> = std::sync::OnceLock::new();
    let ahora = *AHORA.get_or_init(SystemTime::now);
    std::fs::create_dir_all(ruta.parent().unwrap()).unwrap();
    std::fs::write(ruta, datos).unwrap();
    std::fs::File::options()
        .write(true)
        .open(ruta)
        .unwrap()
        .set_modified(ahora - Duration::from_secs(horas * 3600))
        .unwrap();
}

/// The hash cache's clock one hour ahead: what the test writes (with a change date
/// of now) already counts as old and is remembered.
fn reloj_adelantado(env: &Env) {
    env.core
        .inner
        .hashes
        .adelantar_reloj(Duration::from_secs(3600));
}

/// Closes the core and opens another over the same data, like restarting the app:
/// what it remembered about the jars can only come from what it left on disk.
async fn reiniciar(env: &Env) -> Content {
    env.core.inner.hashes.esperar_escritura().await;
    let core = Core::open(Options {
        data_dir: Some(env.dir.path().to_path_buf()),
        secrets: Some(Arc::new(MemoryStore::default())),
        retry: Some(fast_retry()),
        ..Options::default()
    })
    .await
    .unwrap();
    core.content()
        .with_endpoints(ContentEndpoints {
            modrinth: format!("{}/v2", env.server.uri()),
            curseforge: format!("{}/cf/v1", env.server.uri()),
        })
        .with_extra_download_hosts(vec!["127.0.0.1".into()])
}

/// The SHA-1 values that have been sent to Modrinth in each `POST` request to `ruta`.
async fn pedidos(env: &Env, ruta: &str) -> Vec<Vec<String>> {
    env.server
        .received_requests()
        .await
        .unwrap()
        .iter()
        .filter(|r| r.method.as_str() == "POST" && r.url.path() == ruta)
        .map(|r| {
            let cuerpo: Value = serde_json::from_slice(&r.body).unwrap();
            cuerpo["hashes"]
                .as_array()
                .unwrap()
                .iter()
                .map(|h| h.as_str().unwrap().to_owned())
                .collect()
        })
        .collect()
}

async fn responder_vacio(env: &Env, ruta: &str) {
    Mock::given(method("POST"))
        .and(path(ruta))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({})))
        .mount(&env.server)
        .await;
}

#[tokio::test]
async fn los_iconos_piden_el_hash_del_jar_de_ahora() {
    let env = env().await;
    reloj_adelantado(&env);
    let inst = instance(&env, "1.21.1", LoaderKind::Fabric).await;
    let mods = game_dir(&env, &inst).join("mods");
    responder_vacio(&env, "/v2/version_files").await;

    jar(&mods.join("raro.jar"), b"version uno", 3);
    env.content.icons(&inst.id).await.unwrap();
    // Another open without changes: the same hash (and, already queried, without asking again).
    env.content.icons(&inst.id).await.unwrap();
    // The jar changes (different content, same size, different date).
    jar(&mods.join("raro.jar"), b"version dos", 2);
    env.content.icons(&inst.id).await.unwrap();

    assert_eq!(
        pedidos(&env, "/v2/version_files").await,
        [
            vec![sha1_hex(b"version uno")],
            vec![sha1_hex(b"version dos")]
        ]
    );
}

#[tokio::test]
async fn las_versiones_nuevas_piden_el_hash_del_jar_de_ahora() {
    let env = env().await;
    reloj_adelantado(&env);
    let inst = instance(&env, "1.21.1", LoaderKind::Fabric).await;
    let mods = game_dir(&env, &inst).join("mods");
    responder_vacio(&env, "/v2/version_files/update").await;
    let entrada = |file: &str| ContentFile {
        kind: "mod".into(),
        file: file.into(),
        enabled: true,
        source: "modrinth".into(),
        project_id: Some("A".into()),
        project_name: None,
        version_id: None,
        version_number: None,
        sha1: None,
        url: None,
        category: None,
    };
    let mut index = ContentIndex::default();
    index.upsert(entrada("a.jar"));
    index.upsert(entrada("b.jar"));
    let ruta = env
        .core
        .instance_dir(&inst.id)
        .unwrap()
        .join("content.json");
    save_index(&ruta, &index).await.unwrap();

    jar(&mods.join("a.jar"), b"aaaa", 3);
    jar(&mods.join("b.jar"), b"bbbb", 3);
    env.content.check_updates(&inst.id).await.unwrap();
    env.content.check_updates(&inst.id).await.unwrap();
    // One changes (same size, different date) and the other is replaced by another file.
    jar(&mods.join("a.jar"), b"cccc", 2);
    jar(&mods.join("nuevo.tmp"), b"dddd", 3);
    std::fs::rename(mods.join("nuevo.tmp"), mods.join("b.jar")).unwrap();
    env.content.check_updates(&inst.id).await.unwrap();

    let antes = vec![sha1_hex(b"aaaa"), sha1_hex(b"bbbb")];
    let despues = vec![sha1_hex(b"cccc"), sha1_hex(b"dddd")];
    assert_eq!(
        pedidos(&env, "/v2/version_files/update").await,
        [antes.clone(), antes, despues]
    );
}

#[tokio::test]
async fn identificar_pide_el_hash_del_jar_de_ahora() {
    let env = env().await;
    reloj_adelantado(&env);
    let inst = instance(&env, "1.21.1", LoaderKind::Fabric).await;
    let mods = game_dir(&env, &inst).join("mods");
    responder_vacio(&env, "/v2/version_files").await;

    jar(&mods.join("raro.jar"), b"hecho a mano", 3);
    env.content.identify(&inst.id).await.unwrap();
    jar(&mods.join("raro.jar"), b"HECHO A MANO", 2);
    env.content.identify(&inst.id).await.unwrap();

    assert_eq!(
        pedidos(&env, "/v2/version_files").await,
        [
            vec![sha1_hex(b"hecho a mano")],
            vec![sha1_hex(b"HECHO A MANO")]
        ]
    );
}

#[cfg(unix)]
#[tokio::test]
async fn los_iconos_notan_un_jar_reescrito_en_el_sitio_con_la_fecha_restaurada() {
    // Same inode, same size and same modification date (`cp -p`): only the file
    // system's change date changes.
    let env = env().await;
    reloj_adelantado(&env);
    let inst = instance(&env, "1.21.1", LoaderKind::Fabric).await;
    let ruta = game_dir(&env, &inst).join("mods").join("raro.jar");
    responder_vacio(&env, "/v2/version_files").await;

    jar(&ruta, b"version uno", 3);
    env.content.icons(&inst.id).await.unwrap();
    let fecha = std::fs::metadata(&ruta).unwrap().modified().unwrap();
    // That the change date advances even if the system clock jumps.
    tokio::time::sleep(Duration::from_millis(50)).await;
    std::fs::write(&ruta, b"version dos").unwrap();
    std::fs::File::options()
        .write(true)
        .open(&ruta)
        .unwrap()
        .set_modified(fecha)
        .unwrap();
    env.content.icons(&inst.id).await.unwrap();

    assert_eq!(
        pedidos(&env, "/v2/version_files").await,
        [
            vec![sha1_hex(b"version uno")],
            vec![sha1_hex(b"version dos")]
        ]
    );
}

#[tokio::test]
async fn identificar_no_guarda_un_hash_viejo_de_la_caché() {
    // What `identify` stores in `content.json` always comes from disk, even if the
    // cache remembers something else for that file (a change that the stamp does not
    // see, such as on Windows when restoring the date).
    let env = env().await;
    reloj_adelantado(&env);
    let inst = instance(&env, "1.21.1", LoaderKind::Fabric).await;
    let ruta = game_dir(&env, &inst).join("mods").join("raro.jar");
    responder_vacio(&env, "/v2/version_files").await;

    jar(&ruta, b"hecho a mano", 3);
    env.core.sha1_cached(std::slice::from_ref(&ruta)).await;
    env.core.inner.hashes.envenenar(&ruta, &"0".repeat(40));
    env.content.identify(&inst.id).await.unwrap();

    assert_eq!(
        pedidos(&env, "/v2/version_files").await,
        [vec![sha1_hex(b"hecho a mano")]]
    );
}

#[tokio::test]
async fn tras_reiniciar_las_versiones_nuevas_piden_el_hash_del_jar_de_ahora() {
    let env = env().await;
    reloj_adelantado(&env);
    let inst = instance(&env, "1.21.1", LoaderKind::Fabric).await;
    let mods = game_dir(&env, &inst).join("mods");
    responder_vacio(&env, "/v2/version_files/update").await;
    let mut index = ContentIndex::default();
    for file in ["a.jar", "b.jar", "c.jar"] {
        index.upsert(ContentFile {
            kind: "mod".into(),
            file: file.into(),
            enabled: true,
            source: "modrinth".into(),
            project_id: Some("A".into()),
            project_name: None,
            version_id: None,
            version_number: None,
            sha1: None,
            url: None,
            category: None,
        });
    }
    let ruta = env
        .core
        .instance_dir(&inst.id)
        .unwrap()
        .join("content.json");
    save_index(&ruta, &index).await.unwrap();

    jar(&mods.join("a.jar"), b"aaaa", 3);
    jar(&mods.join("b.jar"), b"bbbb", 3);
    jar(&mods.join("c.jar"), b"cccc", 3);
    env.content.check_updates(&inst.id).await.unwrap();

    let content = reiniciar(&env).await;
    // Without touching anything: the same hashes.
    content.check_updates(&inst.id).await.unwrap();
    // One changes (same size, different date) and another is replaced by another file
    // with the same size and the same date.
    jar(&mods.join("a.jar"), b"AAAA", 2);
    jar(&mods.join("nuevo.tmp"), b"BBBB", 3);
    std::fs::rename(mods.join("nuevo.tmp"), mods.join("b.jar")).unwrap();
    content.check_updates(&inst.id).await.unwrap();

    let antes = vec![sha1_hex(b"aaaa"), sha1_hex(b"bbbb"), sha1_hex(b"cccc")];
    let despues = vec![sha1_hex(b"AAAA"), sha1_hex(b"BBBB"), sha1_hex(b"cccc")];
    assert_eq!(
        pedidos(&env, "/v2/version_files/update").await,
        [antes.clone(), antes, despues]
    );
}

#[cfg(unix)]
#[tokio::test]
async fn tras_reiniciar_los_iconos_notan_un_jar_reescrito_con_la_fecha_restaurada() {
    // Same inode, same size and same modification date (`cp -p`): only the file
    // system's change date changes.
    let env = env().await;
    reloj_adelantado(&env);
    let inst = instance(&env, "1.21.1", LoaderKind::Fabric).await;
    let ruta = game_dir(&env, &inst).join("mods").join("raro.jar");
    responder_vacio(&env, "/v2/version_files").await;

    jar(&ruta, b"version uno", 3);
    env.content.icons(&inst.id).await.unwrap();
    let fecha = std::fs::metadata(&ruta).unwrap().modified().unwrap();
    let content = reiniciar(&env).await;
    tokio::time::sleep(Duration::from_millis(50)).await;
    std::fs::write(&ruta, b"version dos").unwrap();
    std::fs::File::options()
        .write(true)
        .open(&ruta)
        .unwrap()
        .set_modified(fecha)
        .unwrap();
    content.icons(&inst.id).await.unwrap();

    assert_eq!(
        pedidos(&env, "/v2/version_files").await,
        [
            vec![sha1_hex(b"version uno")],
            vec![sha1_hex(b"version dos")]
        ]
    );
}
