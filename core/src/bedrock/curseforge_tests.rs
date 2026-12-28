//! Bedrock content from CurseForge against a mocked server (wiremock) and the fake structure
//! of the BedrockOnLinux prefix. Nothing goes out to the network.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use serde_json::{Value, json};
use wiremock::matchers::{header, method, path, query_param};
use wiremock::{Mock, MockServer, ResponseTemplate};

use super::*;
use crate::bedrock::EngineId;
use crate::bedrock::Os;
use crate::bedrock::tests::host;
use crate::content::ContentEndpoints;
use crate::net::RetryPolicy;
use crate::secrets::MemoryStore;
use crate::testutil::{sha1_hex, zip_bytes};
use crate::{Core, Options};

const BP: &str = "11111111-1111-4111-8111-111111111111";
const WEB: &str = "https://www.curseforge.com/minecraft-bedrock/addons/armas";

struct Env {
    tmp: tempfile::TempDir,
    server: MockServer,
    core: Core,
    content: Content,
    host: Host,
}

impl Env {
    /// `Minecraft Bedrock` inside the BedrockOnLinux Wine prefix.
    fn root(&self) -> PathBuf {
        self.tmp.path().join(
            "home/.local/share/bedrock-on-linux/compatdata/pfx/drive_c/users/steamuser/AppData/Roaming/Minecraft Bedrock",
        )
    }

    fn behavior_packs(&self) -> PathBuf {
        self.root()
            .join("Users/Shared/games/com.mojang/behavior_packs")
    }

    /// An account with the world «Survival»; returns the world's folder.
    fn account_with_world(&self) -> PathBuf {
        let account = self.root().join("Users/4242/games/com.mojang");
        std::fs::create_dir_all(account.join("minecraftpe")).unwrap();
        std::fs::write(account.join("minecraftpe/options.txt"), "x").unwrap();
        let world = account.join("minecraftWorlds/Ab12Cd34Ef56");
        std::fs::create_dir_all(world.join("db")).unwrap();
        std::fs::write(world.join("level.dat"), "nbt").unwrap();
        std::fs::write(world.join("levelname.txt"), "Survival").unwrap();
        world
    }

    async fn instance(&self) -> Instance {
        self.core
            .create_bedrock_instance("Bedrock", EngineId::BedrockOnLinux, Some("latest"))
            .await
            .unwrap()
    }

    async fn install(&self, projects: &[&str], world: Option<&str>) -> Result<BedrockInstall> {
        let inst = self.instance().await;
        self.content
            .bedrock_install_with(&self.host, &inst, projects, None, world, false)
            .await
    }

    /// The requests that arrived outside the API (`/cf/v1`): the downloads.
    async fn downloads(&self) -> usize {
        self.server
            .received_requests()
            .await
            .unwrap_or_default()
            .iter()
            .filter(|r| !r.url.path().starts_with("/cf/v1/"))
            .count()
    }

    /// Temporary download folders left in `cache/`.
    fn leftovers(&self) -> Vec<PathBuf> {
        let cache = self.tmp.path().join("datos/cache");
        std::fs::read_dir(&cache)
            .map(|d| {
                d.flatten()
                    .map(|e| e.path())
                    .filter(|p| p.to_string_lossy().contains(".shard-import"))
                    .collect()
            })
            .unwrap_or_default()
    }
}

async fn env() -> Env {
    let tmp = tempfile::tempdir().unwrap();
    let server = MockServer::start().await;
    let core = Core::open(Options {
        data_dir: Some(tmp.path().join("datos")),
        secrets: Some(Arc::new(MemoryStore::default())),
        retry: Some(RetryPolicy {
            max_attempts: 2,
            base_delay: Duration::from_millis(1),
            max_delay: Duration::from_millis(2),
        }),
        ..Options::default()
    })
    .await
    .unwrap();
    let content = core
        .content()
        .with_endpoints(ContentEndpoints {
            modrinth: format!("{}/v2", server.uri()),
            curseforge: format!("{}/cf/v1", server.uri()),
        })
        .with_extra_download_hosts(vec!["127.0.0.1".into()]);
    let host = host(Os::Linux, tmp.path());
    Env {
        tmp,
        server,
        core,
        content,
        host,
    }
}

fn mcpack() -> Vec<u8> {
    let manifest = json!({
        "format_version": 2,
        "header": {"name": "Armas", "uuid": BP, "version": [1, 2, 0]},
        "modules": [{"type": "data", "uuid": "99999999-9999-4999-8999-999999999999", "version": [1, 0, 0]}],
    })
    .to_string();
    zip_bytes(&[("manifest.json", manifest.as_bytes())])
}

fn project(id: u64, game_id: u32, class_id: u32) -> Value {
    json!({
        "id": id, "gameId": game_id, "slug": "armas", "name": "Armas", "summary": "Más armas",
        "authors": [{"name": "Ana"}], "downloadCount": 1200.0, "classId": class_id,
        "links": {"websiteUrl": WEB},
    })
}

fn file(id: u64, name: &str, date: &str, url: Option<String>, data: &[u8]) -> Value {
    json!({
        "id": id, "modId": 42, "isAvailable": true, "displayName": name, "fileName": name,
        "releaseType": 1, "fileDate": date, "fileLength": data.len(), "downloadUrl": url,
        "gameVersions": [], "hashes": [{"value": sha1_hex(data), "algo": 1}],
    })
}

async fn mount_project(env: &Env, game_id: u32) {
    Mock::given(method("GET"))
        .and(path("/cf/v1/mods/42"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(json!({"data": project(42, game_id, 4984)})),
        )
        .mount(&env.server)
        .await;
}

async fn mount_files(env: &Env, files: Vec<Value>) {
    Mock::given(method("GET"))
        .and(path("/cf/v1/mods/42/files"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"data": files})))
        .mount(&env.server)
        .await;
}

/// The `.mcpack` served by the mock; returns its URL.
async fn mount_download(env: &Env, data: &[u8]) -> String {
    Mock::given(method("GET"))
        .and(path("/files/armas.mcpack"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(data.to_vec()))
        .mount(&env.server)
        .await;
    format!("{}/files/armas.mcpack", env.server.uri())
}

#[tokio::test]
async fn busca_con_el_game_id_de_bedrock_y_la_clase_de_cada_tipo() {
    let env = env().await;
    env.core.set_curseforge_key("clave").await.unwrap();
    for class in BedrockClass::ALL {
        let id = u64::from(class.curseforge_class());
        Mock::given(method("GET"))
            .and(path("/cf/v1/mods/search"))
            .and(header("x-api-key", "clave"))
            .and(query_param("gameId", "78022"))
            .and(query_param("classId", class.curseforge_class().to_string()))
            .and(query_param("searchFilter", "armas"))
            .and(query_param("sortField", "6"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": [project(id, 78022, class.curseforge_class())],
                "pagination": {"index": 0, "pageSize": 20, "resultCount": 1, "totalCount": 1}
            })))
            .expect(1)
            .mount(&env.server)
            .await;
        let page = env
            .content
            .bedrock_search(&BedrockQuery {
                class,
                text: "armas".into(),
                sort: SortOrder::Downloads,
                ..BedrockQuery::default()
            })
            .await
            .unwrap();
        let hit = &page.items[0];
        assert_eq!(hit.project.id, id.to_string());
        assert_eq!(hit.class, Some(class));
        assert_eq!(hit.project.kind, None, "la clase de Bedrock no es de Java");
        assert_eq!(hit.website_url.as_deref(), Some(WEB));
        let json = serde_json::to_value(hit).unwrap();
        assert_eq!(json["type"], class.as_str());
        assert_eq!(json["title"], "Armas");
    }
}

#[tokio::test]
async fn sin_clave_da_curseforge_key_missing_sin_llamar_a_la_api() {
    let env = env().await;
    env.account_with_world();
    let err = env
        .content
        .bedrock_search(&BedrockQuery {
            text: "armas".into(),
            ..BedrockQuery::default()
        })
        .await
        .unwrap_err();
    assert_eq!(err.kind(), "curseforge_key_missing");
    let err = env.content.bedrock_versions("42").await.unwrap_err();
    assert_eq!(err.kind(), "curseforge_key_missing");
    let err = env.install(&["42"], None).await.unwrap_err();
    assert_eq!(err.kind(), "curseforge_key_missing");
    assert!(
        env.server
            .received_requests()
            .await
            .unwrap_or_default()
            .is_empty()
    );
}

/// `dir/.shard-import-<hex>`, as `Staging` leaves it if Shard is killed, untouched for years.
#[cfg(unix)]
fn killed_import(dir: PathBuf) -> PathBuf {
    let left = dir.join(".shard-import-0badf00d");
    std::fs::create_dir_all(&left).unwrap();
    std::fs::write(left.join("armas.mcpack"), mcpack()).unwrap();
    age(&left);
    left
}

/// Dates everything in `dir` years ago.
#[cfg(unix)]
fn age(dir: &Path) {
    let old = std::process::Command::new("find")
        .arg(dir)
        .args(["-exec", "touch", "-t", "202001010000", "{}", "+"])
        .status();
    assert!(old.unwrap().success());
}

/// The computer slept for days halfway through an import: another one does not delete what the
/// first is still using.
#[cfg(unix)]
#[test]
fn an_import_in_use_is_not_swept_by_another() {
    let dir = tempfile::tempdir().unwrap();
    let first = Staging::new(dir.path()).unwrap();
    std::fs::write(first.0.join("armas.mcpack"), mcpack()).unwrap();
    age(dir.path());
    let second = Staging::new(dir.path()).unwrap();
    assert!(first.0.join("armas.mcpack").exists());
    drop((first, second));
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
}

/// Shard is killed while it downloads from CurseForge or unpacks: a later start, or the next
/// import, deletes what was left.
#[cfg(unix)]
#[tokio::test]
async fn what_a_killed_import_left_is_deleted_later() {
    let env = env().await;
    env.core.set_curseforge_key("clave").await.unwrap();
    env.account_with_world();
    mount_project(&env, 78022).await;
    let url = mount_download(&env, &mcpack()).await;
    let f = file(9, "armas.mcpack", "2024-06-01", Some(url), &mcpack());
    mount_files(&env, vec![f]).await;
    let left = [
        killed_import(env.tmp.path().join("datos/cache")),
        killed_import(env.root().join("Users/Shared/games/com.mojang")),
    ];
    // As it is left by a version that locks it.
    std::fs::write(left[1].join(".in-use"), "").unwrap();
    age(&left[1]);
    crate::testutil::core(&env.tmp.path().join("datos")).await;
    assert!(
        !left[0].exists(),
        "opening Shard is enough for its own cache"
    );
    env.install(&["42"], None).await.unwrap();
    assert!(env.behavior_packs().join("Armas_11111111").is_dir());
    let still: Vec<_> = left.iter().filter(|p| p.exists()).collect();
    assert!(still.is_empty(), "{still:#?}");
}

#[tokio::test]
async fn las_versiones_dejan_fuera_lo_no_disponible_y_las_extensiones_raras() {
    let env = env().await;
    env.core.set_curseforge_key("clave").await.unwrap();
    mount_project(&env, 78022).await;
    let url = Some("https://edge.forgecdn.net/files/1/2/x".to_owned());
    let mut no_disponible = file(2, "viejo.mcaddon", "2024-02-01", url.clone(), b"b");
    no_disponible["isAvailable"] = json!(false);
    mount_files(
        &env,
        vec![
            file(1, "armas.mcpack", "2024-01-01", url.clone(), b"a"),
            no_disponible,
            file(3, "armas.jar", "2024-03-01", url.clone(), b"c"),
            file(4, "notas.txt", "2024-04-01", url.clone(), b"d"),
            file(5, "Mapa.MCWORLD", "2024-05-01", None, b"e"),
        ],
    )
    .await;
    let versions = env.content.bedrock_versions("42").await.unwrap();
    let ids: Vec<&str> = versions.iter().map(|v| v.id.as_str()).collect();
    assert_eq!(ids, ["5", "1"], "la más nueva primero");
    // Without `downloadUrl` the CDN URL is not invented.
    let sin_url = versions[0].primary_file().unwrap();
    assert_eq!(sin_url.url, "");
    assert!(sin_url.fallback_url);
}

/// The API gives the files in pages: what can be installed may not be in the first one.
#[tokio::test]
async fn the_versions_come_from_all_the_pages() {
    let env = env().await;
    env.core.set_curseforge_key("clave").await.unwrap();
    mount_project(&env, 78022).await;
    let pages = [
        file(2, "notes.txt", "2024-02-01", None, b"b"),
        file(1, "a.mcpack", "2024-01-01", None, b"a"),
    ];
    for (index, file) in pages.into_iter().enumerate() {
        Mock::given(method("GET"))
            .and(path("/cf/v1/mods/42/files"))
            .and(query_param("index", index.to_string()))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": [file],
                "pagination": {"index": index, "pageSize": 1, "resultCount": 1, "totalCount": 2}
            })))
            .expect(1)
            .mount(&env.server)
            .await;
    }
    let versions = env.content.bedrock_versions("42").await.unwrap();
    let ids: Vec<&str> = versions.iter().map(|v| v.id.as_str()).collect();
    assert_eq!(ids, ["1"]);
}

#[tokio::test]
async fn un_proyecto_de_otro_juego_da_error() {
    let env = env().await;
    env.core.set_curseforge_key("clave").await.unwrap();
    env.account_with_world();
    mount_project(&env, 432).await;
    let err = env.content.bedrock_versions("42").await.unwrap_err();
    assert_eq!(err.kind(), "invalid_input");
    assert!(err.to_string().contains("not Minecraft Bedrock"), "{err}");
    let err = env.install(&["42"], None).await.unwrap_err();
    assert_eq!(err.kind(), "invalid_input");
    assert!(!env.behavior_packs().exists());
}

#[tokio::test]
async fn sin_download_url_da_el_enlace_y_no_pide_nada_al_cdn() {
    let env = env().await;
    env.core.set_curseforge_key("clave").await.unwrap();
    env.account_with_world();
    mount_project(&env, 78022).await;
    mount_files(
        &env,
        vec![file(9, "armas.mcpack", "2024-01-01", None, &mcpack())],
    )
    .await;
    let err = env.install(&["42"], None).await.unwrap_err();
    assert_eq!(err.kind(), "invalid_input");
    let msg = err.to_string();
    assert!(msg.contains(WEB), "{msg}");
    assert!(msg.contains("shard content import"), "{msg}");
    assert_eq!(env.downloads().await, 0);
    assert!(!env.behavior_packs().exists());
}

#[tokio::test]
async fn un_hash_que_no_coincide_no_instala_nada() {
    let env = env().await;
    env.core.set_curseforge_key("clave").await.unwrap();
    env.account_with_world();
    mount_project(&env, 78022).await;
    let url = mount_download(&env, &mcpack()).await;
    let mut f = file(9, "armas.mcpack", "2024-01-01", Some(url), &mcpack());
    f["hashes"] = json!([{"value": sha1_hex(b"otra cosa"), "algo": 1}]);
    mount_files(&env, vec![f]).await;
    let err = env.install(&["42"], Some("Survival")).await.unwrap_err();
    assert_eq!(err.kind(), "hash_mismatch", "{err}");
    assert!(!env.behavior_packs().exists());
    assert!(env.leftovers().is_empty(), "{:?}", env.leftovers());
}

#[tokio::test]
async fn instala_en_bedrock_on_linux_y_activa_en_el_mundo() {
    let env = env().await;
    env.core.set_curseforge_key("clave").await.unwrap();
    let world = env.account_with_world();
    mount_project(&env, 78022).await;
    let url = mount_download(&env, &mcpack()).await;
    mount_files(
        &env,
        vec![
            file(
                9,
                "armas.mcpack",
                "2024-06-01",
                Some(url.clone()),
                &mcpack(),
            ),
            file(8, "armas-viejo.mcpack", "2024-01-01", Some(url), b"viejo"),
        ],
    )
    .await;

    // `dry_run`: says what it would download, without downloading or installing.
    let inst = env.instance().await;
    let plan = env
        .content
        .bedrock_install_with(&env.host, &inst, &["42"], None, None, true)
        .await
        .unwrap();
    assert!(plan.dry_run);
    assert_eq!(plan.projects[0].version_id, "9");
    assert!(plan.projects[0].report.installed.is_empty());
    assert_eq!(env.downloads().await, 0);

    let r = env.install(&["42"], Some("Survival")).await.unwrap();
    let p = &r.projects[0];
    assert_eq!((p.project_id.as_str(), p.version_id.as_str()), ("42", "9"));
    assert_eq!(p.sha1.as_deref(), Some(sha1_hex(&mcpack()).as_str()));
    assert_eq!(p.report.installed[0].file, "behavior_packs/Armas_11111111");
    assert!(
        env.behavior_packs()
            .join("Armas_11111111/manifest.json")
            .is_file()
    );
    assert_eq!(p.report.activated, ["behavior_packs/Armas_11111111"]);
    let active: Value = serde_json::from_str(
        &std::fs::read_to_string(world.join("world_behavior_packs.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(active, json!([{"pack_id": BP, "version": [1, 2, 0]}]));
    assert!(env.leftovers().is_empty(), "{:?}", env.leftovers());
    // The CLI output: what was installed goes next to the project.
    let json = serde_json::to_value(&r).unwrap();
    assert_eq!(json["projects"][0]["installed"][0]["kind"], "behavior_pack");
    assert_eq!(json["projects"][0]["world"], "minecraftWorlds/Ab12Cd34Ef56");
    let listed = env
        .core
        .bedrock_list_content_with(&env.host, &inst)
        .await
        .unwrap();
    assert!(listed.iter().any(|c| c.name == "Armas"));
}

#[test]
fn las_clases_de_bedrock_ida_y_vuelta() {
    for c in BedrockClass::ALL {
        assert_eq!(BedrockClass::parse(c.as_str()), Some(c));
        assert_eq!(
            BedrockClass::from_curseforge_class(c.curseforge_class()),
            Some(c)
        );
    }
    assert_eq!(BedrockClass::parse("maps"), Some(BedrockClass::World));
    // Skins and Scripts are not offered.
    assert_eq!(BedrockClass::from_curseforge_class(6925), None);
    assert_eq!(BedrockClass::from_curseforge_class(6940), None);
    assert_eq!(BedrockClass::parse("mod"), None);
}
