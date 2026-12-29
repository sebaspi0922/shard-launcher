//! CurseForge marks with `required: false` the files that the pack author had turned off: they
//! are installed turned off, and what the person changes later stays.

use super::*;

/// A project of the pack: id (its file is `id * 10`), class, file name and `required` as the
/// manifest writes it.
type Entrada<'a> = (u64, u64, &'a str, Option<bool>);

const MOD: u64 = 6;
const RECURSOS: u64 = 12;
const SHADER: u64 = 6552;

/// Mounts the API and the downloads, and writes a pack with those entries and overrides.
async fn pack(env: &Env, entradas: &[Entrada<'_>], overrides: &[&str]) -> std::path::PathBuf {
    env.core.set_curseforge_key("clave").await.unwrap();
    let (mut archivos, mut proyectos, mut manifiesto) = (vec![], vec![], vec![]);
    for (id, clase, nombre, required) in entradas {
        let datos = nombre.as_bytes();
        mount_file(&env.server, nombre, datos).await;
        let url = format!("{}/files/{nombre}", env.server.uri());
        archivos.push(cf_file(id * 10, *id, nombre, Some(url), datos));
        proyectos
            .push(json!({"id": id, "slug": "x", "name": nombre, "summary": "", "classId": clase}));
        let mut f = json!({"projectID": id, "fileID": id * 10});
        if let Some(r) = required {
            f["required"] = json!(r);
        }
        manifiesto.push(f);
    }
    api(env, archivos, proyectos).await;
    escribir_pack(env, manifiesto, overrides)
}

async fn api(env: &Env, archivos: Vec<Value>, proyectos: Vec<Value>) {
    for (ruta, datos) in [("/cf/v1/mods/files", archivos), ("/cf/v1/mods", proyectos)] {
        Mock::given(method("POST"))
            .and(path(ruta))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({"data": datos})))
            .mount(&env.server)
            .await;
    }
}

fn escribir_pack(env: &Env, files: Vec<Value>, overrides: &[&str]) -> std::path::PathBuf {
    let manifest = serde_json::to_vec(&json!({
        "minecraft": {"version": "1.21.1", "modLoaders": [{"id": "fabric-0.16.5", "primary": true}]},
        "manifestType": "minecraftModpack", "manifestVersion": 1,
        "name": "Pack CF", "overrides": "overrides", "files": files,
    }))
    .unwrap();
    let mut entries: Vec<(&str, &[u8])> = vec![("manifest.json", &manifest)];
    entries.extend(overrides.iter().map(|o| (*o, b"del pack".as_slice())));
    let zip = env.dir.path().join("cf.zip");
    std::fs::write(&zip, build_zip(&entries)).unwrap();
    zip
}

/// `(archivo, encendido)` of what the person sees in the list.
async fn lista(env: &Env, inst: &Instance) -> Vec<(String, bool)> {
    let list = env.content.list(&inst.id).await.unwrap();
    list.into_iter().map(|c| (c.file, c.enabled)).collect()
}

fn en_disco(env: &Env, inst: &Instance, carpeta: &str) -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(game_dir(env, inst).join(carpeta))
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    v.sort();
    v
}

fn pares(esperado: &[(&str, bool)]) -> Vec<(String, bool)> {
    esperado.iter().map(|(f, e)| ((*f).into(), *e)).collect()
}

#[tokio::test]
async fn un_mod_opcional_queda_apagado() {
    let env = env().await;
    let zip = pack(
        &env,
        &[
            (1, MOD, "apagado.jar", Some(false)),
            (2, MOD, "encendido.jar", Some(true)),
            (3, MOD, "sin-campo.jar", None),
        ],
        &[],
    )
    .await;
    let vista = env
        .content
        .preview_modpack(zip.to_str().unwrap(), None)
        .await
        .unwrap();
    let out = env
        .content
        .install_curseforge_pack(&zip, None)
        .await
        .unwrap();
    let inst = &out.instance;
    assert_eq!(
        lista(&env, inst).await,
        pares(&[
            ("apagado.jar", false),
            ("encendido.jar", true),
            ("sin-campo.jar", true),
        ])
    );
    assert_eq!(
        en_disco(&env, inst, "mods"),
        ["apagado.jar.disabled", "encendido.jar", "sin-campo.jar"]
    );
    // The preview says the same as the install.
    assert_eq!(
        vista.files,
        [
            "mods/apagado.jar.disabled",
            "mods/encendido.jar",
            "mods/sin-campo.jar"
        ]
    );
    // It is downloaded and tracked like the others.
    assert_eq!(out.files_downloaded, 3);
    let index = index_of(&env, inst).await;
    let e = index.find("mod", "apagado.jar").unwrap();
    assert!(!e.enabled);
    assert_eq!(
        (e.source.as_str(), e.project_id.as_deref()),
        ("curseforge", Some("1"))
    );
    assert_eq!(e.sha1.as_deref(), Some(sha1_hex(b"apagado.jar").as_str()));

    // One click turns it on.
    env.content
        .set_enabled(&inst.id, "apagado.jar", true)
        .await
        .unwrap();
    assert_eq!(
        std::fs::read(game_dir(&env, inst).join("mods/apagado.jar")).unwrap(),
        b"apagado.jar"
    );
}

/// Turned off does not mean unchecked: a file that does not have its hash stops the install.
#[tokio::test]
async fn un_mod_opcional_se_verifica_igual() {
    let env = env().await;
    env.core.set_curseforge_key("clave").await.unwrap();
    mount_file(&env.server, "malo.jar", b"otra cosa").await;
    let url = format!("{}/files/malo.jar", env.server.uri());
    api(
        &env,
        vec![cf_file(10, 1, "malo.jar", Some(url), b"lo bueno")],
        vec![json!({"id": 1, "slug": "x", "name": "Malo", "summary": "", "classId": MOD})],
    )
    .await;
    let files = vec![json!({"projectID": 1, "fileID": 10, "required": false})];
    let zip = escribir_pack(&env, files, &[]);
    env.content
        .install_curseforge_pack(&zip, None)
        .await
        .unwrap_err();
    assert!(env.core.list_instances().await.unwrap().is_empty());
}

/// Shard turns off resource packs and shaders the same way as mods.
#[tokio::test]
async fn recursos_y_shaders_opcionales_quedan_apagados() {
    let env = env().await;
    let zip = pack(
        &env,
        &[
            (1, RECURSOS, "texturas.zip", Some(false)),
            (2, SHADER, "luces.zip", Some(false)),
            (3, RECURSOS, "base.zip", Some(true)),
        ],
        &[],
    )
    .await;
    let out = env
        .content
        .install_curseforge_pack(&zip, None)
        .await
        .unwrap();
    let inst = &out.instance;
    assert_eq!(
        lista(&env, inst).await,
        pares(&[
            ("base.zip", true),
            ("texturas.zip", false),
            ("luces.zip", false)
        ])
    );
    for f in ["resourcepack/texturas.zip", "shader/luces.zip"] {
        env.content.set_enabled(&inst.id, f, true).await.unwrap();
    }
    assert_eq!(
        en_disco(&env, inst, "resourcepacks"),
        ["base.zip", "texturas.zip"]
    );
    assert_eq!(en_disco(&env, inst, "shaderpacks"), ["luces.zip"]);
}

/// The list of Shard does not show such a file, so nobody could turn it on again.
#[tokio::test]
async fn lo_que_shard_no_sabe_apagar_se_queda_como_estaba() {
    let env = env().await;
    let zip = pack(&env, &[(1, MOD, "raro.txt", Some(false))], &[]).await;
    let out = env
        .content
        .install_curseforge_pack(&zip, None)
        .await
        .unwrap();
    assert_eq!(en_disco(&env, &out.instance, "mods"), ["raro.txt"]);
}

/// The pack brings its own copy of the mod: it wins, as before, and there are not two.
#[tokio::test]
async fn un_opcional_que_tambien_va_en_overrides_no_se_duplica() {
    let env = env().await;
    let zip = pack(
        &env,
        &[(1, MOD, "a.jar", Some(false))],
        &["overrides/mods/a.jar"],
    )
    .await;
    let out = env
        .content
        .install_curseforge_pack(&zip, None)
        .await
        .unwrap();
    assert_eq!(en_disco(&env, &out.instance, "mods"), ["a.jar"]);
    assert_eq!(lista(&env, &out.instance).await, pares(&[("a.jar", true)]));
}

#[tokio::test]
async fn repetido_en_el_manifiesto_cuenta_como_obligatorio() {
    let env = env().await;
    let zip = pack(
        &env,
        &[
            (1, MOD, "a.jar", Some(false)),
            (1, MOD, "a.jar", Some(true)),
        ],
        &[],
    )
    .await;
    let out = env
        .content
        .install_curseforge_pack(&zip, None)
        .await
        .unwrap();
    assert_eq!(en_disco(&env, &out.instance, "mods"), ["a.jar"]);
}

/// The author does not let other programs download it (`downloadUrl: null`): Shard uses the CDN
/// address and warns, also when it is turned off.
#[tokio::test]
async fn un_opcional_sin_descarga_oficial_tambien_queda_apagado() {
    let env = env().await;
    env.core.set_curseforge_key("clave").await.unwrap();
    api(
        &env,
        vec![cf_file(10, 1, "cerrado.jar", None, b"cerrado")],
        vec![json!({"id": 1, "slug": "x", "name": "Cerrado", "summary": "", "classId": MOD})],
    )
    .await;
    let files = vec![json!({"projectID": 1, "fileID": 10, "required": false})];
    let zip = escribir_pack(&env, files, &[]);
    // The CDN is a real server: only the plan is looked at.
    let vista = env
        .content
        .preview_modpack(zip.to_str().unwrap(), None)
        .await
        .unwrap();
    assert_eq!(vista.files, ["mods/cerrado.jar.disabled"]);
    let avisos: Vec<_> = vista.warnings.iter().map(|w| w.kind).collect();
    assert_eq!(avisos, ["pack_file_fallback_url"]);
}

#[tokio::test]
async fn actualizar_y_reinstalar_respetan_lo_que_cambio_la_persona() {
    let env = env().await;
    let zip = pack(
        &env,
        &[
            (1, MOD, "opcional.jar", Some(false)),
            (2, MOD, "normal.jar", Some(true)),
        ],
        &["overrides/saves/Mundo/level.dat"],
    )
    .await;
    let out = env
        .content
        .install_curseforge_pack(&zip, None)
        .await
        .unwrap();
    let inst = &out.instance;
    let c = &env.content;
    c.set_enabled(&inst.id, "opcional.jar", true).await.unwrap();
    c.set_enabled(&inst.id, "normal.jar", false).await.unwrap();

    for (id, viejo, nuevo) in [
        (1, "opcional.jar", "opcional-2.jar"),
        (2, "normal.jar", "normal-2.jar"),
    ] {
        mount_file(&env.server, nuevo, nuevo.as_bytes()).await;
        let url = format!("{}/files/{nuevo}", env.server.uri());
        let mut file = cf_file(id * 10 + 1, id, nuevo, Some(url), nuevo.as_bytes());
        file["dependencies"] = json!([]);
        Mock::given(method("GET"))
            .and(path(format!("/cf/v1/mods/{id}/files/{}", id * 10 + 1)))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({"data": file})))
            .mount(&env.server)
            .await;
        c.change_version(&inst.id, viejo, &format!("{}", id * 10 + 1))
            .await
            .unwrap();
    }
    let cambiado = pares(&[("normal-2.jar", false), ("opcional-2.jar", true)]);
    assert_eq!(lista(&env, inst).await, cambiado);

    // The same pack again is another instance: the first one, with its world, stays.
    let mundo = game_dir(&env, inst).join("saves/Mundo/level.dat");
    std::fs::write(&mundo, b"jugado").unwrap();
    let otra = c
        .install_curseforge_pack(&zip, None)
        .await
        .unwrap()
        .instance;
    assert_ne!(otra.id, inst.id);
    assert_eq!(
        lista(&env, &otra).await,
        pares(&[("normal.jar", true), ("opcional.jar", false)])
    );
    assert_eq!(lista(&env, inst).await, cambiado);
    assert_eq!(std::fs::read(&mundo).unwrap(), b"jugado");
}

/// What the pack brought is written down, as with those of Modrinth: each file with its project.
#[tokio::test]
async fn the_pack_is_recorded() {
    use crate::content::upgrade::record::UpgradeRecord;
    let env = env().await;
    let entries = [(1, MOD, "uno.jar", None), (2, MOD, "dos.jar", Some(false))];
    let zip = pack(&env, &entries, &["overrides/config/a.txt"]).await;
    let out = env
        .content
        .install_curseforge_pack(&zip, None)
        .await
        .unwrap();
    let dir = env.core.instance_dir(&out.instance.id).unwrap();
    let record = UpgradeRecord::load(&dir).await.pack.unwrap();
    assert_eq!(record.name, "Pack CF");
    assert_eq!(record.sha1, sha1_hex(&std::fs::read(&zip).unwrap()));
    let mut files: Vec<_> = (record.files.iter())
        .map(|f| (f.path.as_str(), f.sha1.clone(), f.project.clone()))
        .collect();
    files.sort();
    let project = |id: &str| Some(("curseforge".to_owned(), id.to_owned()));
    assert_eq!(
        files,
        [
            ("config/a.txt", sha1_hex(b"del pack"), None),
            // As the pack leaves it: an optional mod, turned off.
            ("mods/dos.jar.disabled", sha1_hex(b"dos.jar"), project("2"),),
            ("mods/uno.jar", sha1_hex(b"uno.jar"), project("1")),
        ]
    );
}
