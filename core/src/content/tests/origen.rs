//! N12: content is only downloaded over https from a server of its source
//! (cdn.modrinth.com; forgecdn.net or curseforge.com). Anything else is skipped with
//! a warning that states the server, so the list can be extended.

use std::sync::atomic::{AtomicU64, Ordering};

use proptest::prelude::*;
use proptest::test_runner::TestRunner;

use super::*;
use crate::proptest_util::config;

/// Download URL as it could arrive in the API response.
#[derive(Debug, Clone)]
struct UrlApi {
    texto: String,
    /// Esquema https (en cualquier caja).
    https: bool,
    /// Real server of the URL (what comes after the `@`), in lowercase.
    host: Option<String>,
}

fn url_api() -> impl Strategy<Value = UrlApi> {
    let esquema = prop::sample::select(vec![
        "https", "HTTPS", "Https", "http", "HTTP", "file", "ftp", "data", "ws",
    ]);
    let usuario = prop::sample::select(vec![
        "",
        "usuario@",
        "u:clave@",
        "cdn.modrinth.com@",
        "edge.forgecdn.net:443@",
    ]);
    let host = prop::sample::select(vec![
        "cdn.modrinth.com",
        "CDN.MODRINTH.COM",
        "Cdn.Modrinth.com",
        "modrinth.com",
        "xcdn.modrinth.com",
        "cdn.modrinth.com.ejemplo.net",
        "edge.forgecdn.net",
        "mediafilez.forgecdn.net",
        "FORGECDN.NET",
        "otroforgecdn.net",
        "forgecdn.net.ejemplo.org",
        "www.curseforge.com",
        "curseforge.com",
        "127.0.0.1",
        "[::1]",
        "ejemplo.org",
        "github.com",
    ]);
    let puerto = prop::sample::select(vec!["", ":443", ":8080"]);
    let armada = (esquema, usuario, host, puerto).prop_map(|(e, u, h, p)| UrlApi {
        texto: format!("{e}://{u}{h}{p}/data/abc/archivo.jar"),
        https: e.eq_ignore_ascii_case("https"),
        host: Some(h.to_ascii_lowercase()),
    });
    let rara = prop::sample::select(vec![
        "",
        "data:application/java-archive;base64,UEsDBA==",
        "file:///etc/passwd",
        "file:///C:/juego/mods/x.jar",
        "cdn.modrinth.com/data/x.jar",
        "//cdn.modrinth.com/data/x.jar",
        "https://",
        "no es una url",
    ])
    .prop_map(|t| UrlApi {
        texto: t.to_owned(),
        https: false,
        host: None,
    });
    prop_oneof![4 => armada, 1 => rara]
}

/// What the source declares as its own, written separately from the implementation.
fn de_la_fuente(source: Source, host: &str) -> bool {
    match source {
        Source::Modrinth => host == "cdn.modrinth.com",
        Source::CurseForge => ["forgecdn.net", "curseforge.com"]
            .iter()
            .any(|d| host == *d || host.ends_with(&format!(".{d}"))),
        Source::Horizon => unreachable!("estas pruebas son de Modrinth y CurseForge"),
    }
}

fn nombre(source: Source) -> &'static str {
    match source {
        Source::Modrinth => "Modrinth",
        Source::CurseForge => "CurseForge",
        Source::Horizon => unreachable!("estas pruebas son de Modrinth y CurseForge"),
    }
}

/// Sets up a project with one version (a file `archivo` at `url`) that depends on
/// `dep`; returns the id it is installed with.
async fn montar(
    server: &MockServer,
    source: Source,
    id: u64,
    archivo: &str,
    url: &str,
    dep: Option<u64>,
) -> String {
    match source {
        Source::Modrinth => {
            let p = format!("M{id}");
            mount_project(server, &p, "mod").await;
            let deps: Vec<Value> = dep
                .map(|d| json!({"project_id": format!("M{d}"), "version_id": null, "dependency_type": "required"}))
                .into_iter()
                .collect();
            mount_versions(
                server,
                &p,
                vec![json!({
                    "id": format!("v{id}"), "project_id": p, "name": "1.0.0",
                    "version_number": "1.0.0", "game_versions": ["1.21.1"],
                    "loaders": ["fabric"], "version_type": "release",
                    "date_published": "2024-06-01T00:00:00Z",
                    "files": [{
                        "hashes": {"sha1": sha1_hex(archivo.as_bytes())},
                        "url": url, "filename": archivo, "primary": true, "size": 3,
                    }],
                    "dependencies": deps,
                })],
            )
            .await;
            p
        }
        Source::CurseForge => {
            Mock::given(method("GET"))
                .and(path(format!("/cf/v1/mods/{id}")))
                .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                    "data": {"id": id, "slug": format!("p{id}"), "name": format!("Proyecto {id}"), "classId": 6}
                })))
                .mount(server)
                .await;
            let deps: Vec<Value> = dep
                .map(|d| json!({"modId": d, "relationType": 3}))
                .into_iter()
                .collect();
            Mock::given(method("GET"))
                .and(path(format!("/cf/v1/mods/{id}/files")))
                .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                    "data": [{
                        "id": id * 10, "modId": id, "displayName": "1.0.0", "fileName": archivo,
                        "releaseType": 1, "fileDate": "2024-05-01T00:00:00Z", "fileLength": 3,
                        "downloadUrl": url, "gameVersions": ["1.21.1", "Fabric"],
                        "hashes": [{"value": sha1_hex(archivo.as_bytes()), "algo": 1}],
                        "dependencies": deps,
                    }],
                    "pagination": {"index": 0, "pageSize": 50, "resultCount": 1, "totalCount": 1}
                })))
                .mount(server)
                .await;
            id.to_string()
        }
        Source::Horizon => unreachable!("estas pruebas son de Modrinth y CurseForge"),
    }
}

/// For any URL that the API gives, in the requested project or in a dependency: the
/// file is planned for download only if it is https and from a server of the source;
/// otherwise, the request fails and the dependency is skipped, both with a warning
/// that names the server.
#[test]
fn instalar_solo_baja_por_https_de_un_servidor_de_la_fuente() {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let (env, inst) = rt.block_on(async {
        let env = env().await;
        env.core.set_curseforge_key("k").await.unwrap();
        let inst = instance(&env, "1.21.1", LoaderKind::Fabric).await;
        (env, inst)
    });
    // No extra servers: the test one (127.0.0.1) is just another foreign host.
    let content = env.content.clone().with_extra_download_hosts(Vec::new());
    let siguiente = AtomicU64::new(1);
    let fuente = prop::sample::select(vec![Source::Modrinth, Source::CurseForge]);
    TestRunner::new(config(64))
        .run(
            &(fuente, url_api(), any::<bool>()),
            |(source, url, en_la_raiz)| {
                // New ids in each case: the API responses are cached.
                let n = siguiente.fetch_add(2, Ordering::Relaxed);
                let buena = match source {
                    Source::Modrinth => "https://cdn.modrinth.com/data/x/buena.jar",
                    Source::CurseForge => "https://edge.forgecdn.net/files/1/2/buena.jar",
                    Source::Horizon => unreachable!("solo Modrinth y CurseForge"),
                };
                let (url_raiz, url_dep) = if en_la_raiz {
                    (url.texto.as_str(), buena)
                } else {
                    (buena, url.texto.as_str())
                };
                let (raiz, dep) = rt.block_on(async {
                    let raiz =
                        montar(&env.server, source, n, "raiz.jar", url_raiz, Some(n + 1)).await;
                    let dep = montar(&env.server, source, n + 1, "dep.jar", url_dep, None).await;
                    (raiz, dep)
                });
                // Without `downloadUrl`, CurseForge gives the CDN's one (edge.forgecdn.net).
                let fallback = source == Source::CurseForge && url.texto.is_empty();
                let permitida = fallback
                    || (url.https && url.host.as_deref().is_some_and(|h| de_la_fuente(source, h)));
                // The warning names the source and, if the URL is understood, the server
                // (`file://` with a port, e.g., is not a valid URL).
                let host = url
                    .host
                    .as_deref()
                    .filter(|_| url::Url::parse(&url.texto).is_ok());
                let pista = |msg: &str| {
                    msg.contains(&format!("from a {} server", nombre(source)))
                        && host.is_none_or(|h| msg.contains(h))
                };

                let res = rt.block_on(content.install_many(
                    &inst.id,
                    source,
                    &[raiz.as_str()],
                    None,
                    None,
                    true,
                ));
                match res {
                    Ok(o) => {
                        let mut ids: Vec<&str> =
                            o.installed.iter().map(|i| i.project_id.as_str()).collect();
                        ids.sort();
                        if permitida {
                            prop_assert_eq!(ids, vec![raiz.as_str(), dep.as_str()]);
                            prop_assert!(!o.warnings.iter().any(|w| w.contains("server (")));
                        } else {
                            prop_assert!(!en_la_raiz, "la raíz se planificó: {:?}", o);
                            prop_assert_eq!(ids, vec![raiz.as_str()], "{:?}", o.warnings);
                            prop_assert!(
                                o.warnings.iter().any(|w| pista(w)),
                                "sin aviso con el servidor: {:?}",
                                o.warnings
                            );
                        }
                    }
                    Err(e) => {
                        prop_assert!(!permitida && en_la_raiz, "{}", e);
                        prop_assert_eq!(e.kind(), "invalid_input");
                        prop_assert!(pista(&e.to_string()), "{}", e);
                    }
                }
                Ok(())
            },
        )
        .unwrap();
}

/// An update whose new version is not on cdn.modrinth.com fails before the backup,
/// without requesting the file and without touching the existing one.
#[tokio::test]
async fn actualizar_no_baja_de_un_servidor_ajeno() {
    let env = env().await;
    let inst = instance(&env, "1.21.1", LoaderKind::Fabric).await;
    mount_simple(&env.server, "A", "mod", "a-1.jar", b"viejo-a").await;
    env.content
        .install(&inst.id, Source::Modrinth, "A", None, None)
        .await
        .unwrap();
    let nueva = Ver::new("va2", "A", "a-2.jar", b"nuevo-a");
    Mock::given(method("POST"))
        .and(path("/v2/version_files/update"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(json!({ sha1_hex(b"viejo-a"): nueva.json(&env.server) })),
        )
        .mount(&env.server)
        .await;
    mount_file(&env.server, "a-2.jar", b"nuevo-a").await;
    let content = env.content.clone().with_extra_download_hosts(Vec::new());

    let err = content
        .update_with_backup(&inst.id, "a-1.jar", &[], &mut None)
        .await
        .unwrap_err();
    assert_eq!(err.kind(), "invalid_input", "{err}");
    assert!(err.to_string().contains("127.0.0.1"), "{err}");
    let mut backup = None;
    let err = content
        .apply_updates(&inst.id, false, &mut backup)
        .await
        .unwrap_err();
    assert_eq!(err.kind(), "invalid_input", "{err}");

    let pedidas = env.server.received_requests().await.unwrap();
    assert!(
        !pedidas.iter().any(|r| r.url.path() == "/files/a-2.jar"),
        "se pidió el archivo"
    );
    assert!(backup.is_none());
    assert!(env.core.list_backups(&inst.id).await.unwrap().is_empty());
    let mods = game_dir(&env, &inst).join("mods");
    assert_eq!(std::fs::read(mods.join("a-1.jar")).unwrap(), b"viejo-a");
    assert!(!mods.join("a-2.jar").exists());
}

/// The doctor does not download from a foreign server the candidates it tries either.
#[tokio::test]
async fn el_doctor_no_baja_candidatas_de_un_servidor_ajeno() {
    let env = env().await;
    let (inst, fix) = falta_libx(&env, true, true).await;
    let content = env.content.clone().with_extra_download_hosts(Vec::new());

    let _ = content
        .apply_content_fix_with_backup(&inst.id, &fix, &mut None)
        .await;

    let pedidas = env.server.received_requests().await.unwrap();
    assert!(
        !pedidas.iter().any(|r| r.url.path().starts_with("/files/")),
        "se pidió un archivo"
    );
    assert!(!game_dir(&env, &inst).join("mods/libx.jar").exists());
}

/// A dependency that was already there from Modrinth, asked for by a CurseForge mod whose newest
/// file is the same jar: nothing is downloaded, and its record (and so its updates) stays.
#[tokio::test]
async fn a_curseforge_dependency_keeps_the_modrinth_record_of_the_same_file() {
    let env = env().await;
    let inst = instance(&env, "1.21.1", LoaderKind::Fabric).await;
    let (name, data) = (
        "fabric-api-0.105.0.jar",
        fabric_mod("fabric-api", "0.105.0", json!({})),
    );
    mount_simple(&env.server, "FA", "mod", name, &data).await;
    env.content
        .install(&inst.id, Source::Modrinth, "FA", None, None)
        .await
        .unwrap();
    let newer = fabric_mod("fabric-api", "0.106.0", json!({}));
    let mut v2 = Ver::new("fa-2", "FA", "fabric-api-0.106.0.jar", &newer);
    v2.number = "0.106.0";
    v2.date = "2024-07-01T00:00:00Z";
    Mock::given(method("POST"))
        .and(path("/v2/version_files/update"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            sha1_hex(&data): v2.json(&env.server)
        })))
        .mount(&env.server)
        .await;
    let updates = env.content.check_updates(&inst.id).await.unwrap();
    assert_eq!(updates.len(), 1, "before: the update is offered");

    // The same Fabric API in CurseForge (project 2), required by project 1.
    env.core.set_curseforge_key("k").await.unwrap();
    let a = fabric_mod("a", "1.0.0", json!({"depends": {"fabric-api": "*"}}));
    mount_file(&env.server, "a.jar", &a).await;
    for (id, file, bytes, deps) in [
        (1, "a.jar", &a, json!([{"modId": 2, "relationType": 3}])),
        (2, name, &data, json!([])),
    ] {
        let url = format!("{}/files/{file}", env.server.uri());
        let mut f = cf_file(id * 10, id, file, Some(url), bytes);
        f["dependencies"] = deps;
        Mock::given(method("GET"))
            .and(path(format!("/cf/v1/mods/{id}")))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({"data": {
                "id": id, "slug": "x", "name": file, "summary": "", "classId": 6
            }})))
            .mount(&env.server)
            .await;
        Mock::given(method("GET"))
            .and(path(format!("/cf/v1/mods/{id}/files")))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": [f],
                "pagination": {"index": 0, "pageSize": 50, "resultCount": 1, "totalCount": 1}
            })))
            .mount(&env.server)
            .await;
    }
    env.content
        .install(&inst.id, Source::CurseForge, "1", None, None)
        .await
        .unwrap();
    let index = index_of(&env, &inst).await;
    assert_eq!(index.find("mod", "a.jar").unwrap().source, "curseforge");

    let updates = env.content.check_updates(&inst.id).await.unwrap();
    let updates: Vec<_> = updates.iter().map(|u| u.file.as_str()).collect();
    let fa = index.find("mod", name).unwrap();
    assert_eq!(
        (fa.source.as_str(), fa.project_id.as_deref(), updates),
        ("modrinth", Some("FA"), vec![name])
    );
}
