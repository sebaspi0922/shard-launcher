//! Horizon mod registry against an `index.json` served by wiremock (trimmed from the
//! real one of 18-Dec-2026): what is offered, what is installed and how
//! `horizon-mods/`, `horizon-mods.txt` and `content.json` end up.

use base64::Engine;
use ring::signature::{Ed25519KeyPair, KeyPair};
use sha2::Digest;

use super::*;
use crate::content::horizon::{Index, github_release_asset, verify_signature, with_mod};
use crate::testutil::zip_bytes;

const B64: base64::engine::GeneralPurpose = base64::engine::general_purpose::STANDARD;
const KEY_ID: [u8; 8] = [1, 2, 3, 4, 5, 6, 7, 8];

fn keypair() -> Ed25519KeyPair {
    Ed25519KeyPair::from_seed_unchecked(&[7u8; 32]).unwrap()
}

/// Minisign public key (`Ed` + id + key) of [`keypair`].
fn public_key() -> String {
    let mut bin = b"Ed".to_vec();
    bin.extend_from_slice(&KEY_ID);
    bin.extend_from_slice(keypair().public_key().as_ref());
    B64.encode(bin)
}

/// `.hmod` of `signed` 1.0.0 (API 0.2), fixed so that it can be signed with prehash.
const SIGNED_HMOD: &[u8] = include_bytes!("../../../tests/fixtures/horizon/signed.hmod");
/// BLAKE2b-512 of [`SIGNED_HMOD`] (`hashlib.blake2b(datos).hexdigest()`): what
/// minisign signs with prehash. Without `blake2` in the dependencies, it is fixed.
const SIGNED_BLAKE2B: &str = "9ce775ac1fd22f1efd93121aa232578105891e8e46870785e9b5635c8ccb9a3cced882ef3a3795115064437bfaf60634b6fc528103b02d0b19e1f4c545289f2c";

/// `.minisig` with prehash (`ED`) of the file whose BLAKE2b-512 is `prehash`:
/// the one that Horizon accepts.
fn minisig(prehash: &[u8]) -> String {
    signature_file(b"ED", prehash)
}

/// `.minisig` antigua (`Ed`, firma `data` entera): Horizon no la acepta.
fn minisig_legacy(data: &[u8]) -> String {
    signature_file(b"Ed", data)
}

fn signature_file(alg: &[u8], signed: &[u8]) -> String {
    let kp = keypair();
    let sig = kp.sign(signed);
    let mut bin = alg.to_vec();
    bin.extend_from_slice(&KEY_ID);
    bin.extend_from_slice(sig.as_ref());
    let trusted = "timestamp:0\tfile:x.hmod";
    let mut global = sig.as_ref().to_vec();
    global.extend_from_slice(trusted.as_bytes());
    let global = kp.sign(&global);
    format!(
        "untrusted comment: prueba\n{}\ntrusted comment: {trusted}\n{}\n",
        B64.encode(bin),
        B64.encode(global.as_ref())
    )
}

fn sha256(data: &[u8]) -> String {
    hex::encode(sha2::Sha256::digest(data))
}

fn hmod(id: &str, version: &str, api: &str) -> Vec<u8> {
    let toml = format!(
        "id = \"{id}\"\nname = \"{id}\"\nversion = \"{version}\"\napi = \"{api}\"\ncapabilities = [\"registries\"]\nside = \"both\"\n"
    );
    zip_bytes(&[
        ("horizon-mod.toml", toml.as_bytes()),
        (&format!("assets/{id}/lang/en_us.json"), b"{}"),
    ])
}

/// A file that wiremock serves and its `file` entry in the index.
struct Archivo {
    name: String,
    data: Vec<u8>,
    /// SHA-256 that the index states (a different one, to test a bad hash).
    sha256: Option<String>,
    signature: Option<String>,
}

impl Archivo {
    fn new(name: &str, data: Vec<u8>) -> Self {
        Self {
            name: name.into(),
            data,
            sha256: None,
            signature: None,
        }
    }

    fn json(&self, server: &MockServer) -> Value {
        let mut file = json!({
            "name": self.name,
            "url": format!("{}/files/{}", server.uri(), self.name),
            "size": self.data.len(),
            "sha256": self.sha256.clone().unwrap_or_else(|| sha256(&self.data)),
        });
        if let Some(s) = &self.signature {
            file["signature"] = json!(s);
        }
        file
    }
}

fn version(v: &str, api: &str, archivo: &Archivo, server: &MockServer) -> Value {
    json!({
        "version": v, "published": "2026-11-09", "changelog": "", "api": api,
        "side": "both", "capabilities": ["registries"], "game": "26.3",
        "file": archivo.json(server),
    })
}

fn project(id: &str, kind: &str, versions: Vec<Value>) -> Value {
    json!({
        "id": id, "kind": kind, "name": format!("Proyecto {id}"),
        "summary": format!("Resumen de {id}"), "description": "x".repeat(60),
        "authors": ["Autor"], "owners": ["autor"], "license": "MIT",
        "source": "https://github.com/autor/x", "icon": format!("https://horizon-rust.github.io/horizon-mods/icons/{id}.png"),
        "downloads": 100, "categories": ["utility"], "tags": ["hud"],
        "campo_nuevo": {"que": "se ignora"},
        "versions": versions,
    })
}

struct Registro {
    env: Env,
    inst: Instance,
    /// Archivos servidos, por nombre.
    archivos: Vec<Archivo>,
}

impl Registro {
    fn game(&self) -> std::path::PathBuf {
        game_dir(&self.env, &self.inst)
    }

    async fn install(&self, ids: &[&str]) -> Result<InstallOutcome> {
        self.install_con(ids, None, None).await
    }

    async fn install_con(
        &self,
        ids: &[&str],
        version: Option<&str>,
        world: Option<&str>,
    ) -> Result<InstallOutcome> {
        self.env
            .content
            .install_many(&self.inst.id, Source::Horizon, ids, version, world, false)
            .await
    }

    fn mod_list(&self) -> String {
        std::fs::read_to_string(self.game().join("horizon-mods.txt")).unwrap_or_default()
    }

    /// What is in `horizon-mods/` (also hidden files: no leftovers should remain).
    fn en_horizon_mods(&self) -> Vec<String> {
        let mut out: Vec<String> = std::fs::read_dir(self.game().join("horizon-mods"))
            .map(|rd| {
                rd.map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
                    .collect()
            })
            .unwrap_or_default();
        out.sort();
        out
    }
}

/// Horizon 26.3 instance with no saved build: fallback lines (API 0.2).
async fn instancia_horizon(env: &Env) -> Instance {
    let mut inst = instance(env, "26.3", LoaderKind::Fabric).await;
    inst.game.loader = LoaderKind::Horizon;
    inst.game.loader_version = None;
    env.core.save_instance(&inst).await.unwrap();
    inst
}

async fn registro() -> Registro {
    let env = env().await;
    let inst = instancia_horizon(&env).await;
    let server = &env.server;

    let lights = Archivo::new("lights.hmod", hmod("lights", "1.1.0", "0.2"));
    let lights_viejo = Archivo::new("lights-1.0.0.hmod", hmod("lights", "1.0.0", "0.2"));
    let future = Archivo::new("future.hmod", hmod("future", "1.0.0", "0.3"));
    let native = Archivo::new("native_thing.hmod", hmod("native_thing", "1.0.0", "0.2"));
    let gone = Archivo::new("gone.hmod", hmod("gone", "1.0.0", "0.2"));
    let half_nuevo = Archivo::new("half-2.hmod", hmod("half", "2.0.0", "0.2"));
    let half_viejo = Archivo::new("half-1.hmod", hmod("half", "1.0.0", "0.2"));
    let mut signed = Archivo::new("signed.hmod", SIGNED_HMOD.to_vec());
    signed.signature = Some(minisig(&hex::decode(SIGNED_BLAKE2B).unwrap()));
    let mut badsig = Archivo::new("badsig.hmod", hmod("badsig", "1.0.0", "0.2"));
    badsig.signature = Some(minisig(&[0u8; 64]));
    // Signed, but the project has no key to check it with.
    let mut nokey = Archivo::new("nokey.hmod", hmod("nokey", "1.0.0", "0.2"));
    nokey.signature = Some(minisig(&[0u8; 64]));
    let liar = Archivo::new("liar.hmod", hmod("liar", "9.9.9", "0.2"));
    let mut badhash = Archivo::new("badhash.hmod", hmod("badhash", "1.0.0", "0.2"));
    badhash.sha256 = Some("0".repeat(64));
    let caps = Archivo::new("caps.hmod", hmod("caps", "1.0.0", "0.2"));
    let shady = Archivo::new("shady-1.1.hshader", b"shader 1.1".to_vec());
    let shady_viejo = Archivo::new("shady-1.0.hshader", b"shader".to_vec());
    let packy = Archivo::new("packy.zip", b"pack".to_vec());
    let dp = Archivo::new("dp.zip", b"datapack".to_vec());

    let mut caps_v = version("1.0.0", "0.2", &caps, server);
    caps_v["capabilities"] = json!(["registries", "world_control"]);
    let mut signed_p = project(
        "signed",
        "mod",
        vec![version("1.0.0", "0.2", &signed, server)],
    );
    signed_p["key"] = json!(public_key());
    let mut badsig_p = project(
        "badsig",
        "mod",
        vec![version("1.0.0", "0.2", &badsig, server)],
    );
    badsig_p["key"] = json!(public_key());
    let mut native_v = version("1.0.0", "native-1/aaaa/bbbb", &native, server);
    native_v["native_binaries"] = json!([]);

    let index = json!({
        "schema": 1,
        "generated": "2026-12-18T19:42:00Z",
        "projects": [
            project("lights", "mod", vec![
                version("1.1.0", "0.2", &lights, server),
                version("1.0.0", "0.2", &lights_viejo, server),
            ]),
            project("future", "mod", vec![version("1.0.0", "0.3", &future, server)]),
            project("native_thing", "native-mod", vec![native_v]),
            project("gone", "mod", vec![version("1.0.0", "0.2", &gone, server)]),
            project("half", "mod", vec![
                version("2.0.0", "0.2", &half_nuevo, server),
                version("1.0.0", "0.2", &half_viejo, server),
            ]),
            signed_p,
            badsig_p,
            project("liar", "mod", vec![version("1.0.0", "0.2", &liar, server)]),
            project("badhash", "mod", vec![version("1.0.0", "0.2", &badhash, server)]),
            project("caps", "mod", vec![caps_v]),
            project("shady", "shader", vec![
                version("1.1", "0.2", &shady, server),
                version("1.0", "0.2", &shady_viejo, server),
            ]),
            project("nokey", "mod", vec![version("1.0.0", "0.2", &nokey, server)]),
            project("packy", "resourcepack", vec![version("1", "97", &packy, server)]),
            project("dp", "datapack", vec![version("1", "121", &dp, server)]),
            project("cozy", "modpack", vec![]),
            project("worldy", "world", vec![version("1", "0.2", &packy, server)]),
            // Malformed: no `kind`. It is skipped without bringing down the index.
            {"id": "roto", "versions": []},
        ],
        "revoked": [
            {"id": "gone", "reason": "malware", "date": "2026-12-01"},
            {"id": "half", "sha256": sha256(&half_nuevo.data), "reason": "rompe mundos", "date": "2026-12-01"},
        ],
    });
    Mock::given(method("GET"))
        .and(path("/index.json"))
        .respond_with(ResponseTemplate::new(200).set_body_json(index))
        .mount(server)
        .await;
    let archivos = vec![
        lights,
        lights_viejo,
        future,
        native,
        gone,
        half_nuevo,
        half_viejo,
        signed,
        badsig,
        liar,
        badhash,
        caps,
        shady,
        shady_viejo,
        nokey,
        packy,
        dp,
    ];
    for a in &archivos {
        Mock::given(method("GET"))
            .and(path(format!("/files/{}", a.name)))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(a.data.clone()))
            .mount(server)
            .await;
    }
    let url = format!("{}/index.json", server.uri());
    env.core
        .update_settings(|s| s.horizon_mods_index_url = Some(url))
        .await
        .unwrap();
    Registro {
        env,
        inst,
        archivos,
    }
}

fn ids(page: &Page<ProjectHit>) -> Vec<&str> {
    let mut out: Vec<&str> = page.items.iter().map(|p| p.id.as_str()).collect();
    out.sort();
    out
}

fn query(kind: ContentKind, text: &str) -> ContentQuery {
    ContentQuery {
        source: Source::Horizon,
        kind,
        text: text.into(),
        ..ContentQuery::default()
    }
}

#[tokio::test]
async fn busca_solo_lo_que_se_ofrece() {
    let r = registro().await;
    let c = &r.env.content;
    let mods = c
        .search_horizon(&query(ContentKind::Mod, ""), Some(&r.inst.id))
        .await
        .unwrap();
    // No other API, no natives, no revoked ones, no extra capabilities, no modpacks.
    assert_eq!(
        ids(&mods),
        ["badhash", "badsig", "half", "liar", "lights", "signed"]
    );
    assert_eq!(mods.total, 6);
    let lights = mods.items.iter().find(|p| p.id == "lights").unwrap();
    assert_eq!(lights.source, Source::Horizon);
    assert_eq!(lights.kind, Some(ContentKind::Mod));
    assert_eq!(lights.title, "Proyecto lights");
    // The words search in id, name, summary and tags.
    let solo = c
        .search(&query(ContentKind::Mod, "resumen LIGHTS"))
        .await
        .unwrap();
    assert_eq!(ids(&solo), ["lights"]);
    let shaders = c.search(&query(ContentKind::Shader, "")).await.unwrap();
    assert_eq!(ids(&shaders), ["shady"]);
    let packs = c
        .search(&query(ContentKind::ResourcePack, ""))
        .await
        .unwrap();
    assert_eq!(ids(&packs), ["packy"]);
    // A revoked version is not offered, but the previous one is.
    let half = c
        .versions_horizon("half", Some(&r.inst.id), None)
        .await
        .unwrap();
    let nums: Vec<&str> = half.iter().map(|v| v.version_number.as_str()).collect();
    assert_eq!(nums, ["1.0.0"]);
    assert_eq!(half[0].files[0].sha256.as_deref().map(str::len), Some(64));
    // Another Minecraft version: nothing.
    let mut q = query(ContentKind::Mod, "");
    q.mc = Some("1.21.1".into());
    assert!(c.search(&q).await.unwrap().items.is_empty());
}

#[test]
fn schema_mayor_que_1_es_un_error_claro() {
    let err = Index::parse(
        r#"{"schema": 2, "projects": "otro formato"}"#,
        "https://x/index.json",
    )
    .unwrap_err();
    assert_eq!(err.kind(), "invalid_input");
    assert!(err.to_string().contains("schema 2"), "{err}");
    let ok = Index::parse(
        r#"{"schema": 1, "projects": [{"id": "a", "kind": "mod", "versions": [{"version": "1"}]}]}"#,
        "u",
    )
    .unwrap();
    // The version without `game` or `file` is skipped; the project is left with no versions.
    assert!(ok.project("a").unwrap().versions.is_empty());
}

#[tokio::test]
async fn instala_un_mod_y_lo_deja_activo() {
    let r = registro().await;
    let out = r.install(&["lights"]).await.unwrap();
    assert_eq!(out.installed.len(), 1);
    assert_eq!(out.installed[0].file, "lights.hmod");
    assert_eq!(out.installed[0].version_number, "1.1.0");
    assert!(out.warnings.iter().any(|w| w.contains("does not sign")));
    assert_eq!(r.en_horizon_mods(), ["lights.hmod"]);
    assert_eq!(
        std::fs::read(r.game().join("horizon-mods/lights.hmod")).unwrap(),
        r.archivos[0].data
    );
    assert_eq!(r.mod_list(), "mod.lights:true\n");
    let index = index_of(&r.env, &r.inst).await;
    let e = index.find("mod", "lights.hmod").unwrap();
    assert_eq!(e.source, "horizon");
    assert_eq!(e.project_id.as_deref(), Some("lights"));
    assert_eq!(e.version_number.as_deref(), Some("1.1.0"));
    let list = r.env.content.list(&r.inst.id).await.unwrap();
    let item = list.iter().find(|c| c.file == "lights.hmod").unwrap();
    assert_eq!(item.kind, ContentKind::Mod);
    assert!(item.enabled && item.tracked);
    assert_eq!(item.source, "horizon");
    // Repeating changes nothing.
    let again = r.install(&["lights"]).await.unwrap();
    assert!(again.installed.is_empty());
    assert_eq!(again.skipped.len(), 1);
}

#[tokio::test]
async fn another_file_with_its_name_is_not_replaced() {
    let r = registro().await;
    let taken = r.game().join("horizon-mods/lights.hmod");
    std::fs::create_dir_all(taken.parent().unwrap()).unwrap();
    std::fs::write(&taken, b"mine").unwrap();
    let err = r.install(&["lights"]).await.unwrap_err();
    assert_eq!(err.cause(), Some("already_exists"), "{err}");
    assert_eq!(std::fs::read(&taken).unwrap(), b"mine");
}

#[tokio::test]
async fn firma_valida_se_instala() {
    let r = registro().await;
    let out = r.install(&["signed"]).await.unwrap();
    assert_eq!(out.installed[0].file, "signed.hmod");
    assert!(out.warnings.is_empty(), "{:?}", out.warnings);
    assert_eq!(r.en_horizon_mods(), ["signed.hmod"]);
}

/// Whatever fails when checking the file leaves nothing: neither the `.hmod`, nor
/// leftovers, nor the line, nor the entry.
async fn falla_sin_dejar_nada(r: &Registro, id: &str, kind: &str) {
    let err = r.install(&[id]).await.unwrap_err();
    assert_eq!(err.kind(), kind, "{id}: {err}");
    assert!(
        r.en_horizon_mods().is_empty(),
        "{id}: {:?}",
        r.en_horizon_mods()
    );
    assert_eq!(r.mod_list(), "");
    assert!(index_of(&r.env, &r.inst).await.files.is_empty());
}

#[tokio::test]
async fn hash_malo_firma_mala_o_manifiesto_distinto_no_instalan() {
    let r = registro().await;
    falla_sin_dejar_nada(&r, "badhash", "hash_mismatch").await;
    falla_sin_dejar_nada(&r, "badsig", "signature_invalid").await;
    falla_sin_dejar_nada(&r, "liar", "invalid_input").await;
    // All or nothing: with one bad one, the good one does not remain either.
    let err = r.install(&["lights", "liar"]).await.unwrap_err();
    assert_eq!(err.kind(), "invalid_input");
    assert!(r.en_horizon_mods().is_empty());
    assert!(index_of(&r.env, &r.inst).await.files.is_empty());
}

#[tokio::test]
async fn lo_que_no_se_ofrece_no_se_instala() {
    let r = registro().await;
    for (id, texto) in [
        ("native_thing", "native mod"),
        ("future", "content API 0.3"),
        ("gone", "revoked"),
        ("caps", "world_control"),
        ("nokey", "no key"),
        ("cozy", "modpack"),
        ("worldy", "\"world\""),
        ("no_existe", "not in the Horizon mod registry"),
    ] {
        let err = r.install(&[id]).await.unwrap_err();
        assert_eq!(err.kind(), "invalid_input", "{id}");
        assert!(err.to_string().contains(texto), "{id}: {err}");
    }
    // The revoked version is not allowed by hand either; the previous one is.
    let err = r
        .install_con(&["half"], Some("2.0.0"), None)
        .await
        .unwrap_err();
    assert!(err.to_string().contains("revoked"), "{err}");
    let ok = r.install(&["half"]).await.unwrap();
    assert_eq!(ok.installed[0].version_number, "1.0.0");
    assert!(r.en_horizon_mods().iter().all(|f| f == "half.hmod"));
    // In an instance that is not a Horizon one, nothing.
    let java = instance(&r.env, "26.3", LoaderKind::Fabric).await;
    let err = r
        .env
        .content
        .install(&java.id, Source::Horizon, "lights", None, None)
        .await
        .unwrap_err();
    assert!(err.to_string().contains("not a Horizon instance"), "{err}");
}

#[tokio::test]
async fn shaders_paquetes_y_datapacks_van_a_su_carpeta() {
    let r = registro().await;
    r.install(&["shady", "packy"]).await.unwrap();
    assert!(r.game().join("shaderpacks/shady-1.1.hshader").is_file());
    assert!(r.game().join("resourcepacks/packy.zip").is_file());
    // An installed shader is not chosen on its own (Horizon loads one).
    let list = r.env.content.list(&r.inst.id).await.unwrap();
    let shady = list.iter().find(|c| c.kind == ContentKind::Shader).unwrap();
    assert!(!shady.enabled);
    assert_eq!(r.mod_list(), "");

    let err = r.install(&["dp"]).await.unwrap_err();
    assert!(err.to_string().contains("--world"), "{err}");
    std::fs::create_dir_all(r.game().join("saves/Mundo")).unwrap();
    let out = r.install_con(&["dp"], None, Some("Mundo")).await.unwrap();
    assert_eq!(out.installed[0].file, "Mundo/dp.zip");
    assert!(r.game().join("saves/Mundo/datapacks/dp.zip").is_file());
}

/// A datapack belongs to a world: having it in one does not put it in another.
#[tokio::test]
async fn a_registry_datapack_can_be_installed_in_a_second_world() {
    let r = registro().await;
    for world in ["Uno", "Dos"] {
        std::fs::create_dir_all(r.game().join("saves").join(world)).unwrap();
        let out = r.install_con(&["dp"], None, Some(world)).await.unwrap();
        let file = r.game().join("saves").join(world).join("datapacks/dp.zip");
        assert!(file.is_file(), "not in {world}: {:?}", out.skipped);
    }
}

#[tokio::test]
async fn activar_desactivar_y_quitar_conservan_las_lineas_ajenas() {
    let r = registro().await;
    let ajenas =
        "mod.other:true\nkey.zoom.zoom.in:key.mouse.4\nwasm.memory_cap_mib:512\nmod.native_x:false";
    std::fs::create_dir_all(r.game()).unwrap();
    std::fs::write(r.game().join("horizon-mods.txt"), ajenas).unwrap();
    r.install(&["lights"]).await.unwrap();
    assert_eq!(r.mod_list(), format!("{ajenas}\nmod.lights:true\n"));

    let c = &r.env.content;
    let off = c
        .set_enabled(&r.inst.id, "lights.hmod", false)
        .await
        .unwrap();
    assert!(!off.enabled);
    assert_eq!(r.mod_list(), format!("{ajenas}\n"));
    // The file does not move.
    assert!(r.game().join("horizon-mods/lights.hmod").is_file());
    let list = c.list(&r.inst.id).await.unwrap();
    assert!(
        !list
            .iter()
            .find(|i| i.file == "lights.hmod")
            .unwrap()
            .enabled
    );
    assert!(
        !index_of(&r.env, &r.inst)
            .await
            .find("mod", "lights.hmod")
            .unwrap()
            .enabled
    );

    let on = c
        .set_enabled(&r.inst.id, "mod/lights.hmod", true)
        .await
        .unwrap();
    assert!(on.enabled);
    assert_eq!(r.mod_list(), format!("{ajenas}\nmod.lights:true\n"));

    let quitado = c.remove(&r.inst.id, "lights.hmod").await.unwrap();
    assert_eq!(quitado.file, "lights.hmod");
    assert!(r.en_horizon_mods().is_empty());
    assert_eq!(r.mod_list(), format!("{ajenas}\n"));
    assert!(index_of(&r.env, &r.inst).await.files.is_empty());
}

#[tokio::test]
async fn hmod_puesto_a_mano_se_lista_con_su_estado() {
    let r = registro().await;
    let dir = r.game().join("horizon-mods");
    std::fs::create_dir_all(dir.join(".horizon-mod-data/a")).unwrap();
    std::fs::create_dir_all(dir.join("portado")).unwrap();
    std::fs::write(dir.join("a.hmod"), "a").unwrap();
    std::fs::write(dir.join("b.hmod"), "b").unwrap();
    std::fs::write(dir.join(".c.hmod.1234.part"), "c").unwrap();
    std::fs::write(r.game().join("horizon-mods.txt"), "mod.b:true\n").unwrap();
    let list = r.env.content.list(&r.inst.id).await.unwrap();
    let mods: Vec<(&str, bool, &str)> = list
        .iter()
        .map(|c| (c.file.as_str(), c.enabled, c.source.as_str()))
        .collect();
    assert_eq!(
        mods,
        [("a.hmod", false, "unknown"), ("b.hmod", true, "unknown")]
    );
    // In a Java instance, `horizon-mods/` is nothing.
    let java = instance(&r.env, "26.3", LoaderKind::Fabric).await;
    let jdir = game_dir(&r.env, &java).join("horizon-mods");
    std::fs::create_dir_all(&jdir).unwrap();
    std::fs::write(jdir.join("a.hmod"), "a").unwrap();
    assert!(r.env.content.list(&java.id).await.unwrap().is_empty());
}

#[tokio::test]
async fn actualiza_a_la_version_mas_nueva_que_se_ofrece() {
    let r = registro().await;
    r.install_con(&["lights"], Some("1.0.0"), None)
        .await
        .unwrap();
    r.install(&["half"]).await.unwrap();
    let c = &r.env.content;
    let hay = c.check_updates(&r.inst.id).await.unwrap();
    // `half` is already on the newest one offered (2.0.0 is revoked).
    assert_eq!(hay.len(), 1, "{hay:?}");
    assert_eq!(hay[0].file, "lights.hmod");
    assert_eq!(hay[0].current_version.as_deref(), Some("1.0.0"));
    assert_eq!(hay[0].latest.version_number, "1.1.0");
    assert_eq!(hay[0].latest.source, Source::Horizon);

    let hecho = c.update(&r.inst.id, "lights.hmod").await.unwrap().unwrap();
    assert_eq!(hecho.file, "lights.hmod");
    assert_eq!(hecho.to_version, "1.1.0");
    assert_eq!(
        std::fs::read(r.game().join("horizon-mods/lights.hmod")).unwrap(),
        r.archivos[0].data
    );
    let e = index_of(&r.env, &r.inst).await;
    let e = e.find("mod", "lights.hmod").unwrap();
    assert_eq!(e.source, "horizon");
    assert_eq!(e.version_number.as_deref(), Some("1.1.0"));
    assert_eq!(r.mod_list(), "mod.lights:true\nmod.half:true\n");
    assert!(c.check_updates(&r.inst.id).await.unwrap().is_empty());
    assert_eq!(r.en_horizon_mods(), ["half.hmod", "lights.hmod"]);
}

/// The name of a registry shader carries the version: when updating the chosen one,
/// the choice in `horizon-graphics.txt` moves to the new file.
#[tokio::test]
async fn actualizar_el_shader_elegido_lo_deja_elegido() {
    let r = registro().await;
    r.install_con(&["shady"], Some("1.0"), None).await.unwrap();
    let c = &r.env.content;
    c.set_enabled(&r.inst.id, "shady-1.0.hshader", true)
        .await
        .unwrap();
    let hecho = c
        .update(&r.inst.id, "shady-1.0.hshader")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(hecho.file, "shady-1.1.hshader");
    assert!(!r.game().join("shaderpacks/shady-1.0.hshader").exists());
    assert_eq!(
        r.env.core.horizon_shader(&r.inst).await.unwrap().as_deref(),
        Some("shady-1.1.hshader")
    );
    let list = c.list(&r.inst.id).await.unwrap();
    let shady = list.iter().find(|i| i.kind == ContentKind::Shader).unwrap();
    assert_eq!(shady.file, "shady-1.1.hshader");
    assert!(shady.enabled);

    // If the chosen one is another, it stays as it was.
    let r = registro().await;
    r.install_con(&["shady"], Some("1.0"), None).await.unwrap();
    r.env
        .core
        .set_horizon_shader(&r.inst, Some("otro.hshader"))
        .await
        .unwrap();
    r.env
        .content
        .update(&r.inst.id, "shady-1.0.hshader")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        r.env.core.horizon_shader(&r.inst).await.unwrap().as_deref(),
        Some("otro.hshader")
    );
}

/// Horizon enables a `.hmod` by the id in its `horizon-mod.toml`, not by the file
/// name; and its extension is case-sensitive.
#[tokio::test]
async fn hmod_puesto_a_mano_se_enciende_con_el_id_de_su_manifiesto() {
    let r = registro().await;
    let dir = r.game().join("horizon-mods");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("foo-1.2.hmod"), hmod("foo", "1.2", "0.2")).unwrap();
    std::fs::write(dir.join("Bar.HMOD"), hmod("bar", "1", "0.2")).unwrap();
    std::fs::write(dir.join("raro-1.0.hmod"), "no es un zip").unwrap();
    std::fs::write(
        r.game().join("horizon-mods.txt"),
        "mod.foo:true
",
    )
    .unwrap();
    let c = &r.env.content;
    let list = c.list(&r.inst.id).await.unwrap();
    let mods: Vec<(&str, bool)> = list.iter().map(|i| (i.file.as_str(), i.enabled)).collect();
    assert_eq!(mods, [("foo-1.2.hmod", true), ("raro-1.0.hmod", false)]);

    c.set_enabled(&r.inst.id, "foo-1.2.hmod", false)
        .await
        .unwrap();
    assert_eq!(r.mod_list(), "");
    c.set_enabled(&r.inst.id, "foo-1.2.hmod", true)
        .await
        .unwrap();
    assert_eq!(
        r.mod_list(),
        "mod.foo:true
"
    );
    // With no manifest and no name that is an id, there is no line to write.
    let err = c
        .set_enabled(&r.inst.id, "raro-1.0.hmod", true)
        .await
        .unwrap_err();
    assert_eq!(err.kind(), "invalid_input");
    assert!(r.game().join("horizon-mods/raro-1.0.hmod").is_file());

    c.remove(&r.inst.id, "foo-1.2.hmod").await.unwrap();
    assert_eq!(r.mod_list(), "");
    assert_eq!(r.en_horizon_mods(), ["Bar.HMOD", "raro-1.0.hmod"]);
}

#[test]
fn solo_vale_la_firma_con_prehash() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("signed.hmod");
    std::fs::write(&path, SIGNED_HMOD).unwrap();
    let key = public_key();
    let prehash = hex::decode(SIGNED_BLAKE2B).unwrap();
    verify_signature(&path, &key, &minisig(&prehash)).unwrap();
    // The old one, without prehash, even if it is for this file and this key: no.
    assert!(verify_signature(&path, &key, &minisig_legacy(SIGNED_HMOD)).is_err());
    assert!(verify_signature(&path, &key, &minisig(&[0u8; 64])).is_err());
}

/// A saved build that declares `content` takes precedence over the fallback line.
#[tokio::test]
async fn la_api_de_contenido_sale_de_la_build_de_la_instancia() {
    let r = registro().await;
    let builds = r.env.dir.path().join("horizon/builds");
    std::fs::create_dir_all(builds.join("t1")).unwrap();
    for program in ["horizon-client", "horizon-prepare"] {
        std::fs::write(builds.join("t1").join(crate::horizon::exe(program)), "x").unwrap();
    }
    let meta = json!({
        "tag": "t1", "source": "import", "sha256": null, "installed_at": 1,
        "info": {
            "launch_api": "0.1.1", "horizon": null, "minecraft": "26.3", "java_major": 25,
            "client_options": [], "prepare_options": [],
            "content": {"mod": {"api": ["0.3"]}, "shader": {"api": ["0.2"]}},
        },
    });
    std::fs::write(builds.join("t1.json"), meta.to_string()).unwrap();
    let mut inst = r.inst.clone();
    inst.game.loader_version = Some("t1".into());
    r.env.core.save_instance(&inst).await.unwrap();

    let mods = r
        .env
        .content
        .search_horizon(&query(ContentKind::Mod, ""), Some(&inst.id))
        .await
        .unwrap();
    assert_eq!(ids(&mods), ["future"]);
    let err = r.install(&["lights"]).await.unwrap_err();
    assert!(err.to_string().contains("content API 0.2"), "{err}");
    r.install(&["future"]).await.unwrap();
    assert_eq!(r.en_horizon_mods(), ["future.hmod"]);
}

#[test]
fn solo_assets_de_releases_de_github() {
    for ok in [
        "https://github.com/horizon-rust/horizon-mods/releases/download/additional_lights-3.1.4/additional_lights.hmod",
        "https://github.com/AdLf0208/additional_lights/releases/download/v3.1.4/a+b%20c.hmod",
    ] {
        assert!(github_release_asset(ok), "{ok}");
    }
    for bad in [
        "http://github.com/a/b/releases/download/t/x.hmod",
        "https://github.com.evil.example/a/b/releases/download/t/x.hmod",
        "https://evil.example/a/b/releases/download/t/x.hmod",
        "https://github.com/a/b/releases/download/t/x.hmod?x=1",
        "https://github.com:8443/a/b/releases/download/t/x.hmod",
        "https://github.com/a/b/raw/main/x.hmod",
        "https://github.com/a/b/releases/download/t/../x.hmod",
        "https://github.com/a/b/releases/download/t/sub/x.hmod",
        "https://user@github.com/a/b/releases/download/t/x.hmod",
        "no es una url",
    ] {
        assert!(!github_release_asset(bad), "{bad}");
    }
}

#[tokio::test]
async fn con_el_indice_oficial_solo_se_baja_de_github() {
    let env = env().await;
    let c = env.core.content();
    let gh = "https://github.com/horizon-rust/horizon-mods/releases/download/a-1/a.hmod";
    c.check_horizon_origin("a.hmod", gh).await.unwrap();
    let err = c
        .check_horizon_origin("a.hmod", "https://evil.example/a.hmod")
        .await
        .unwrap_err();
    assert_eq!(err.kind(), "invalid_input");
    // With its own index, also from its same server (and only from that one).
    env.core
        .update_settings(|s| {
            s.horizon_mods_index_url = Some("http://127.0.0.1:9/index.json".into())
        })
        .await
        .unwrap();
    c.check_horizon_origin("a.hmod", "http://127.0.0.1:9/f/a.hmod")
        .await
        .unwrap();
    assert!(
        c.check_horizon_origin("a.hmod", "http://127.0.0.1:10/f/a.hmod")
            .await
            .is_err()
    );
    // Without TLS, only on loopback: a remote mirror over http is valid neither for
    // reading the index nor for downloading from it.
    env.core
        .update_settings(|s| {
            s.horizon_mods_index_url = Some("http://mirror.example/index.json".into())
        })
        .await
        .unwrap();
    assert!(
        c.check_horizon_origin("a.hmod", "http://mirror.example/f/a.hmod")
            .await
            .is_err()
    );
    let err = c
        .search_horizon(&query(ContentKind::Mod, ""), None)
        .await
        .unwrap_err();
    assert_eq!(err.kind(), "invalid_input");
    assert!(err.to_string().contains("must use https"), "{err}");
    env.core
        .update_settings(|s| {
            s.horizon_mods_index_url = Some("https://mirror.example/index.json".into())
        })
        .await
        .unwrap();
    c.check_horizon_origin("a.hmod", "https://mirror.example/f/a.hmod")
        .await
        .unwrap();
}

#[test]
fn horizon_mods_txt_se_edita_sin_tocar_lo_ajeno() {
    // Enabling adds a line; if it was already there (or as `false`), it replaces it in place.
    assert_eq!(with_mod("", "a", true), "mod.a:true\n");
    assert_eq!(with_mod("x:1", "a", true), "x:1\nmod.a:true\n");
    assert_eq!(
        with_mod("x:1\nmod.a:false\r\ny:2\n", "a", true),
        "x:1\nmod.a:true\ny:2\n"
    );
    // Repeated: one remains.
    assert_eq!(
        with_mod("mod.a:true\nmod.a:true\n", "a", true),
        "mod.a:true\n"
    );
    // Turning off removes all its lines and nothing else.
    assert_eq!(
        with_mod(" mod.a : true\nmod.ab:true\nkey.a.x:k\n", "a", false),
        "mod.ab:true\nkey.a.x:k\n"
    );
    assert_eq!(with_mod("y:2", "a", false), "y:2");
    assert!(crate::content::horizon::mod_on(" mod.a : true \n", "a"));
    assert!(!crate::content::horizon::mod_on(
        "mod.a:false\nmod.ab:true\n",
        "a"
    ));
}

/// Cut at its first `Progress`, the task of an install from the registry closes too.
#[tokio::test]
async fn a_dropped_install_from_the_registry_closes_its_task() {
    use crate::testutil::{closes, drop_at_first_progress, vaciar};
    let r = registro().await;
    let events = drop_at_first_progress(&r.env.core, r.install(&["lights"])).await;
    assert_eq!(closes(&events), [(false, None)]);

    let mut rx = r.env.core.subscribe();
    r.install(&["lights"]).await.unwrap();
    assert_eq!(closes(&vaciar(&mut rx)), [(true, None)]);
}

/// Shard was killed after the new shader was in place and before the old one was deleted (or the
/// person had already added that same file by hand): the update can still be finished.
#[tokio::test]
async fn an_update_of_a_registry_shader_that_was_cut_can_be_finished() {
    let r = registro().await;
    r.install_con(&["shady"], Some("1.0"), None).await.unwrap();
    r.install_con(&["lights"], Some("1.0.0"), None)
        .await
        .unwrap();
    let shaders = r.game().join("shaderpacks");
    let new = shaders.join("shady-1.1.hshader");

    // Any other file with that name is still left alone.
    std::fs::write(&new, b"another one").unwrap();
    let update = r.env.content.update(&r.inst.id, "shady-1.0.hshader").await;
    assert!(update.is_err());
    assert_eq!(std::fs::read(&new).unwrap(), b"another one");

    std::fs::write(&new, b"shader 1.1").unwrap();
    let report = r
        .env
        .content
        .apply_updates(&r.inst.id, false, &mut None)
        .await
        .unwrap();
    assert_eq!(report.applied.len(), 2);
    assert!(!shaders.join("shady-1.0.hshader").exists());
    assert_eq!(std::fs::read(&new).unwrap(), b"shader 1.1");
    let index = index_of(&r.env, &r.inst).await;
    assert!(index.find("shader", "shady-1.0.hshader").is_none());
    let entry = index.find("shader", "shady-1.1.hshader").unwrap();
    assert_eq!(entry.version_number.as_deref(), Some("1.1"));
}

/// Two projects whose file has the same name do not replace each other: as with Modrinth and
/// CurseForge, nothing is installed.
#[tokio::test]
async fn two_registry_projects_with_the_same_file_name_are_refused() {
    let r = registro().await;
    let server = &r.env.server;
    let mut projects = Vec::new();
    for id in ["one", "two"] {
        let data = format!("pack {id}").into_bytes();
        let mut v = version("1", "97", &Archivo::new("pack.zip", data.clone()), server);
        v["file"]["url"] = json!(format!("{}/files/{id}/pack.zip", server.uri()));
        projects.push(project(id, "resourcepack", vec![v]));
        Mock::given(method("GET"))
            .and(path(format!("/files/{id}/pack.zip")))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(data))
            .mount(server)
            .await;
    }
    Mock::given(method("GET"))
        .and(path("/two.json"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(json!({"schema": 1, "projects": projects})),
        )
        .mount(server)
        .await;
    let url = format!("{}/two.json", server.uri());
    r.env
        .core
        .update_settings(|s| s.horizon_mods_index_url = Some(url))
        .await
        .unwrap();

    let out = r.install(&["one", "two"]).await;
    let pack = r.game().join("resourcepacks/pack.zip");
    assert!(
        out.is_err() && !pack.exists(),
        "said it installed {:?}, and pack.zip is {:?}",
        out.map(|o| o
            .installed
            .into_iter()
            .map(|i| i.project_id)
            .collect::<Vec<_>>()),
        std::fs::read_to_string(&pack)
    );
}

/// With two copies of a mod, deleting one does not turn off the one that stays.
#[tokio::test]
async fn deleting_a_second_copy_of_a_hmod_leaves_the_other_on() {
    let r = registro().await;
    let dir = r.game().join("horizon-mods");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("lights-1.0.0.hmod"),
        hmod("lights", "1.0.0", "0.2"),
    )
    .unwrap();
    r.install(&["lights"]).await.unwrap();
    let c = &r.env.content;
    let on = |list: Vec<InstalledContent>| -> Vec<(String, bool)> {
        list.into_iter().map(|i| (i.file, i.enabled)).collect()
    };
    assert_eq!(
        on(c.list(&r.inst.id).await.unwrap()),
        [
            ("lights-1.0.0.hmod".into(), true),
            ("lights.hmod".into(), true)
        ]
    );

    c.remove(&r.inst.id, "lights-1.0.0.hmod").await.unwrap();
    assert_eq!(
        on(c.list(&r.inst.id).await.unwrap()),
        [("lights.hmod".into(), true)]
    );
    assert_eq!(r.mod_list(), "mod.lights:true\n");

    // The last one takes its line with it.
    c.remove(&r.inst.id, "lights.hmod").await.unwrap();
    assert_eq!(r.mod_list(), "");
}

/// Two installs at once: the one that fails does not delete the mod that the other one already
/// recorded as installed.
#[tokio::test]
async fn a_failed_registry_install_keeps_the_mod_that_another_install_recorded() {
    failed_install_during(&["lights"]).await;
}

/// Nor is the mod missing if the other one still had something to download, and had not recorded it.
#[tokio::test]
async fn a_failed_registry_install_does_not_take_the_mod_of_one_still_downloading() {
    failed_install_during(&["lights", "other"]).await;
}

/// An install of `lights` and `slow` fails while another one of `projects` is under way.
async fn failed_install_during(projects: &[&str]) {
    let r = registro().await;
    let server = &r.env.server;
    let slow = Archivo::new("slow.hmod", hmod("slow", "1.0.0", "0.2"));
    let other = Archivo::new("other.hmod", hmod("other", "1.0.0", "0.2"));
    let index = json!({"schema": 1, "projects": [
        project("lights", "mod", vec![version("1.1.0", "0.2", &r.archivos[0], server)]),
        project("slow", "mod", vec![version("1.0.0", "0.2", &slow, server)]),
        project("other", "mod", vec![version("1.0.0", "0.2", &other, server)]),
    ]});
    Mock::given(method("GET"))
        .and(path("/two.json"))
        .respond_with(ResponseTemplate::new(200).set_body_json(index))
        .mount(server)
        .await;
    Mock::given(method("GET"))
        .and(path("/files/slow.hmod"))
        .respond_with(ResponseTemplate::new(404).set_delay(Duration::from_secs(1)))
        .mount(server)
        .await;
    Mock::given(method("GET"))
        .and(path("/files/other.hmod"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_bytes(other.data.clone())
                .set_delay(Duration::from_secs(2)),
        )
        .mount(server)
        .await;
    let url = format!("{}/two.json", server.uri());
    r.env
        .core
        .update_settings(|s| s.horizon_mods_index_url = Some(url))
        .await
        .unwrap();

    let lights = r.game().join("horizon-mods/lights.hmod");
    let (failed, installed) = tokio::join!(r.install(&["lights", "slow"]), async {
        while !lights.is_file() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        r.install(projects).await
    });
    assert!(failed.is_err(), "the file of slow gives a 404");
    assert_eq!(installed.unwrap().installed.len(), projects.len());
    let index = index_of(&r.env, &r.inst).await;
    assert!(index.find("mod", "lights.hmod").is_some());
    let on: String = projects.iter().map(|p| format!("mod.{p}:true\n")).collect();
    assert_eq!(r.mod_list(), on);
    assert!(
        lights.is_file(),
        "the failed install deleted the mod that the other one installed"
    );
}

/// The installed version is no longer in the index: what the registry still has is an update
/// only if its number is higher.
#[tokio::test]
async fn an_older_version_is_not_an_update_when_the_installed_one_left_the_registry() {
    for (installed, left, file, expected) in [
        ("1.1.0", "1.0.0", 1, None),
        ("1.0.0", "1.1.0", 0, Some("1.1.0")),
    ] {
        let r = registro().await;
        r.install_con(&["lights"], Some(installed), None)
            .await
            .unwrap();
        let server = &r.env.server;
        let index = json!({"schema": 1, "projects": [
            project("lights", "mod", vec![version(left, "0.2", &r.archivos[file], server)]),
        ]});
        Mock::given(method("GET"))
            .and(path("/later.json"))
            .respond_with(ResponseTemplate::new(200).set_body_json(index))
            .mount(server)
            .await;
        let url = format!("{}/later.json", server.uri());
        r.env
            .core
            .update_settings(|s| s.horizon_mods_index_url = Some(url))
            .await
            .unwrap();

        let updates = r.env.content.check_updates(&r.inst.id).await.unwrap();
        let offered = updates.first().map(|u| u.latest.version_number.as_str());
        assert_eq!(offered, expected, "with {installed} installed");
    }
}

/// The instance is deleted while something for it is being downloaded, and the download starts again
/// after an error: its folder does not appear again.
#[tokio::test]
async fn an_instance_deleted_during_the_download_does_not_come_back() {
    let r = registro().await;
    let file = "/files/lights.hmod";
    Mock::given(path(file))
        .respond_with(ResponseTemplate::new(500).set_delay(std::time::Duration::from_millis(500)))
        .up_to_n_times(2)
        .with_priority(1)
        .mount(&r.env.server)
        .await;
    let delete = async {
        loop {
            let asked = r.env.server.received_requests().await.unwrap();
            if asked.iter().any(|q| q.url.path() == file) {
                break r.env.core.delete_instance(&r.inst.id).await.unwrap();
            }
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
    };
    let (_, installed) = tokio::join!(delete, r.install(&["lights"]));
    assert!(installed.is_err());
    let left = r.env.core.paths().instances_dir().join(&r.inst.id);
    assert!(!left.exists(), "its folder is there again");
}

/// The registry is from now on its index with `change` made to its projects.
async fn change_index(r: &Registro, change: impl FnOnce(&mut Vec<Value>)) {
    let server = &r.env.server;
    let url = format!("{}/index.json", server.uri());
    let mut index: Value = reqwest::get(&url).await.unwrap().json().await.unwrap();
    change(index["projects"].as_array_mut().unwrap());
    Mock::given(method("GET"))
        .and(path("/changed.json"))
        .respond_with(ResponseTemplate::new(200).set_body_json(index))
        .mount(server)
        .await;
    let url = format!("{}/changed.json", server.uri());
    r.env
        .core
        .update_settings(|s| s.horizon_mods_index_url = Some(url))
        .await
        .unwrap();
}

/// Adds to the registry the mod `addon`, which needs `dep ^1` as the real addons do: in the
/// index (`dependencies`, without a hash) and in the `[dependencies]` of its manifest. The
/// optional one is only in the manifest.
async fn registry_with_an_addon_of(dep: &str) -> Registro {
    let r = registro().await;
    let server = &r.env.server;
    let toml = format!(
        "id = \"addon\"\nname = \"addon\"\nversion = \"1.0.0\"\napi = \"0.2\"\ncapabilities = [\"registries\"]\nside = \"both\"\n\n[dependencies]\n{dep} = {{ version = \"^1\", reason = \"its recipes\" }}\nextra_glow = {{ version = \"^1\", optional = true }}\n"
    );
    let addon = Archivo::new(
        "addon.hmod",
        zip_bytes(&[("horizon-mod.toml", toml.as_bytes())]),
    );
    let mut v = version("1.0.0", "0.2", &addon, server);
    v["dependencies"] = json!([{"id": dep, "version": "^1", "sha256": ""}]);
    Mock::given(method("GET"))
        .and(path("/files/addon.hmod"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(addon.data))
        .mount(server)
        .await;
    change_index(&r, |projects| {
        projects.push(project("addon", "mod", vec![v]));
    })
    .await;
    r
}

/// Horizon leaves out of the game a mod whose required mod is missing. Whether Shard could install
/// that one (`lights`) or not (a native mod), the install says that it is needed.
#[tokio::test]
async fn an_addon_without_the_mod_it_needs_says_so() {
    for dep in ["native_thing", "lights"] {
        let r = registry_with_an_addon_of(dep).await;
        let out = r.install(&["addon"]).await.unwrap();
        assert_eq!(out.missing_dependencies, 1, "{out:?}");
        let said = |id: &str| out.warnings.iter().any(|w| w.contains(id));
        assert!(said(&format!("needs {dep} ^1")), "{:?}", out.warnings);
        assert!(!said("extra_glow"), "it is optional: {:?}", out.warnings);
        assert_eq!(r.en_horizon_mods(), ["addon.hmod"]);
    }
}

#[tokio::test]
async fn an_addon_with_the_mod_it_needs_warns_of_nothing() {
    let quiet = |out: InstallOutcome| {
        assert_eq!(out.missing_dependencies, 0, "{out:?}");
        assert!(!out.warnings.iter().any(|w| w.contains("needs")), "{out:?}");
    };
    // In the same operation, after it.
    let r = registry_with_an_addon_of("lights").await;
    quiet(r.install(&["addon", "lights"]).await.unwrap());
    // Put there by hand, with another file name, and turned on.
    let r = registry_with_an_addon_of("native_thing").await;
    let mods = r.game().join("horizon-mods");
    std::fs::create_dir_all(&mods).unwrap();
    std::fs::write(
        mods.join("by-hand.hmod"),
        hmod("native_thing", "1.0.0", "0.2"),
    )
    .unwrap();
    std::fs::write(r.game().join("horizon-mods.txt"), "mod.native_thing:true\n").unwrap();
    quiet(r.install(&["addon"]).await.unwrap());
}

/// Horizon does not load a mod that is turned off: for the one that needs it, it is not there.
#[tokio::test]
async fn an_addon_whose_required_mod_is_turned_off_says_so() {
    let r = registry_with_an_addon_of("lights").await;
    r.install(&["lights"]).await.unwrap();
    r.env
        .content
        .set_enabled(&r.inst.id, "lights.hmod", false)
        .await
        .unwrap();
    let out = r.install(&["addon"]).await.unwrap();
    assert_eq!(out.missing_dependencies, 1, "{out:?}");
    let said = |w: &String| w.contains("needs lights ^1, which is disabled");
    assert!(out.warnings.iter().any(said), "{:?}", out.warnings);
    assert_eq!(r.mod_list(), "mod.addon:true\n", "it stays off");
}

/// `lights` 1.0.0 installed, whose 1.1.0 needs `native_thing`, which is not there.
async fn with_an_update_that_needs_another_mod() -> Registro {
    let r = registro().await;
    change_index(&r, |projects| {
        projects[0]["versions"][0]["dependencies"] =
            json!([{"id": "native_thing", "version": "^1", "sha256": ""}]);
    })
    .await;
    r.install_con(&["lights"], Some("1.0.0"), None)
        .await
        .unwrap();
    r
}

#[tokio::test]
async fn an_update_that_needs_a_missing_mod_says_so() {
    let r = with_an_update_that_needs_another_mod().await;
    let done = r.env.content.update(&r.inst.id, "lights.hmod").await;
    assert_eq!(done.unwrap().unwrap().missing_dependencies, 1);

    let r = with_an_update_that_needs_another_mod().await;
    let report = r
        .env
        .content
        .apply_updates(&r.inst.id, false, &mut None)
        .await
        .unwrap();
    assert_eq!(report.applied[0].missing_dependencies, 1);
    let warnings = &report.warnings;
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(
        warnings[0].contains("lights needs native_thing ^1"),
        "{warnings:?}"
    );
}

/// The game does not load a mod that is turned off: its update needs nothing yet.
#[tokio::test]
async fn updating_a_turned_off_mod_warns_of_nothing() {
    let r = with_an_update_that_needs_another_mod().await;
    let c = &r.env.content;
    c.set_enabled(&r.inst.id, "lights.hmod", false)
        .await
        .unwrap();
    let report = c.apply_updates(&r.inst.id, false, &mut None).await.unwrap();
    assert_eq!(report.applied[0].missing_dependencies, 0);
    assert!(report.warnings.is_empty(), "{:?}", report.warnings);
}
