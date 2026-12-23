//! Some packs declare the wrong size of a file and its right hash. The hash decides: the pack
//! is installed, and nothing that comes later takes those files for broken.

use super::*;

/// Real sizes are wrong by a byte or two, and once by 1156 (17468 declared, 16312 real).
const REAL: usize = 16312;

fn datos(relleno: u8) -> Vec<u8> {
    vec![relleno; REAL]
}

/// A file of the index with its right hash and that size.
async fn declara(env: &Env, nombre: &str, datos: &[u8], tamano: Value) -> Value {
    mount_file(&env.server, nombre, datos).await;
    let url = format!("{}/files/{nombre}", env.server.uri());
    let mut f = mr_file(&format!("mods/{nombre}"), &url, datos, None);
    f["fileSize"] = tamano;
    f
}

async fn instala(env: &Env, files: Vec<Value>) -> crate::Result<ModpackInstall> {
    let zip = build_zip(&[("modrinth.index.json", &mr_index(files))]);
    let pack = env.dir.path().join("pack.mrpack");
    std::fs::write(&pack, zip).unwrap();
    env.content
        .install_modpack(pack.to_str().unwrap(), None)
        .await
}

/// How many times each file was requested.
async fn bajadas(env: &Env, nombre: &str) -> usize {
    let ruta = format!("/files/{nombre}");
    let todas = env.server.received_requests().await.unwrap();
    todas.iter().filter(|r| r.url.path() == ruta).count()
}

#[tokio::test]
async fn si_el_hash_coincide_el_tamano_declarado_no_importa() {
    let env = env().await;
    let casos = [
        ("dos-menos.jar", REAL - 2),
        ("uno-mas.jar", REAL + 1),
        ("muy-largo.jar", REAL + 1156),
        ("bien.jar", REAL),
    ];
    let mut files = vec![];
    for (i, (nombre, tamano)) in casos.iter().enumerate() {
        files.push(declara(&env, nombre, &datos(i as u8), json!(tamano)).await);
    }
    let out = instala(&env, files).await.unwrap();
    assert_eq!(out.files_downloaded, casos.len());
    let mods = game_dir(&env, &out.instance).join("mods");
    for (i, (nombre, _)) in casos.iter().enumerate() {
        assert_eq!(std::fs::read(mods.join(nombre)).unwrap(), datos(i as u8));
        assert_eq!(bajadas(&env, nombre).await, 1, "{nombre}");
    }
}

/// 0 means that the size is not known: it does not limit the file (this one goes over the margin
/// that a wrong size has).
#[tokio::test]
async fn un_tamano_cero_no_limita_el_archivo() {
    let env = env().await;
    let grande = vec![7; 3 << 20];
    let f = declara(&env, "grande.jar", &grande, json!(0)).await;
    let out = instala(&env, vec![f]).await.unwrap();
    let dest = game_dir(&env, &out.instance).join("mods/grande.jar");
    assert_eq!(std::fs::read(dest).unwrap(), grande);
}

#[tokio::test]
async fn si_el_hash_no_coincide_falla_diga_lo_que_diga_el_tamano() {
    for tamano in [REAL - 2, REAL, REAL + 1156] {
        let env = env().await;
        let mut f = declara(&env, "malo.jar", &datos(1), json!(tamano)).await;
        f["hashes"]["sha1"] = json!(sha1_hex(&datos(2)));
        let err = instala(&env, vec![f]).await.unwrap_err();
        let crate::Error::HashMismatch { expected, .. } = &err else {
            panic!("{err:?}");
        };
        assert_eq!(*expected, sha1_hex(&datos(2)), "the hash is the reason");
        assert!(env.core.list_instances().await.unwrap().is_empty());
    }
}

/// Installs a CurseForge pack with these files: name, size that the API gives and whether it
/// gives the hash.
async fn instala_curseforge(
    env: &Env,
    casos: &[(&str, usize, bool)],
) -> crate::Result<ModpackInstall> {
    env.core.set_curseforge_key("clave").await.unwrap();
    let (mut archivos, mut proyectos, mut files) = (vec![], vec![], vec![]);
    for (id, (nombre, tamano, con_hash)) in (1u64..).zip(casos) {
        mount_file(&env.server, nombre, &datos(id as u8)).await;
        let url = format!("{}/files/{nombre}", env.server.uri());
        let mut f = cf_file(id * 10, id, nombre, Some(url), &datos(id as u8));
        f["fileLength"] = json!(tamano);
        if !con_hash {
            f["hashes"] = json!([]);
        }
        archivos.push(f);
        proyectos.push(json!({"id": id, "slug": "x", "name": nombre, "summary": "", "classId": 6}));
        files.push(json!({"projectID": id, "fileID": id * 10, "required": true}));
    }
    for (ruta, data) in [("/cf/v1/mods/files", archivos), ("/cf/v1/mods", proyectos)] {
        Mock::given(method("POST"))
            .and(path(ruta))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({"data": data})))
            .mount(&env.server)
            .await;
    }
    let manifest = serde_json::to_vec(&json!({
        "minecraft": {"version": "1.21.1", "modLoaders": [{"id": "fabric-0.16.5", "primary": true}]},
        "manifestType": "minecraftModpack", "manifestVersion": 1,
        "name": "Pack CF", "overrides": "overrides", "files": files,
    }))
    .unwrap();
    let pack = env.dir.path().join("cf.zip");
    std::fs::write(&pack, build_zip(&[("manifest.json", &manifest)])).unwrap();
    env.content.install_curseforge_pack(&pack, None).await
}

/// CurseForge gives the size and the hash apart from the pack: the same goes for them.
#[tokio::test]
async fn curseforge_tampoco_falla_por_el_tamano() {
    let env = env().await;
    let casos = [
        ("corto.jar", REAL - 2, true),
        ("largo.jar", REAL + 1156, true),
    ];
    let out = instala_curseforge(&env, &casos).await.unwrap();
    assert_eq!(out.files_downloaded, casos.len());
}

/// Only CurseForge can leave a file without a hash: a `.mrpack` like that is refused.
#[tokio::test]
async fn sin_hash_decide_el_tamano() {
    for (tamano, vale) in [(REAL - 2, false), (REAL, true), (REAL + 1156, false)] {
        let env = env().await;
        let out = instala_curseforge(&env, &[("a.jar", tamano, false)]).await;
        assert_eq!(out.is_ok(), vale, "{tamano}: {out:?}");
    }
}

/// An install that fails halfway leaves nothing, and the next one works. Afterwards the list
/// and the search for updates see a normal mod: nobody asks for the file again.
#[tokio::test]
async fn despues_nadie_lo_da_por_roto_ni_lo_vuelve_a_bajar() {
    let env = env().await;
    let mal = declara(&env, "corto.jar", &datos(1), json!(REAL - 2)).await;
    let mut otro = declara(&env, "otro.jar", &datos(2), json!(REAL)).await;
    otro["hashes"]["sha1"] = json!(sha1_hex(b"otra cosa"));
    instala(&env, vec![mal.clone(), otro.clone()])
        .await
        .unwrap_err();
    assert!(env.core.list_instances().await.unwrap().is_empty());

    otro["hashes"]["sha1"] = json!(sha1_hex(&datos(2)));
    let inst = instala(&env, vec![mal, otro]).await.unwrap().instance;
    let antes = bajadas(&env, "corto.jar").await;

    let lista = env.content.list(&inst.id).await.unwrap();
    let c = lista.iter().find(|c| c.file == "corto.jar").unwrap();
    assert_eq!((c.enabled, c.size), (true, REAL as u64));
    let sha1 = sha1_hex(&datos(1));
    let e = index_of(&env, &inst).await;
    assert_eq!(
        e.find("mod", "corto.jar").unwrap().sha1.as_deref(),
        Some(sha1.as_str())
    );
    // In the test the file does not come from the CDN of Modrinth: without this nobody would
    // look for its updates.
    let mut index = index_of(&env, &inst).await;
    for f in &mut index.files {
        f.source = "modrinth".into();
    }
    let content = env.dir.path().join("instances").join(&inst.id);
    save_index(&content.join("content.json"), &index)
        .await
        .unwrap();
    Mock::given(method("POST"))
        .and(path("/v2/version_files/update"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            &sha1: Ver::new("v1", "p1", "corto.jar", &datos(1)).json(&env.server),
        })))
        .expect(1)
        .mount(&env.server)
        .await;
    assert!(
        env.content
            .check_updates(&inst.id)
            .await
            .unwrap()
            .is_empty()
    );
    assert_eq!(bajadas(&env, "corto.jar").await, antes);
}
