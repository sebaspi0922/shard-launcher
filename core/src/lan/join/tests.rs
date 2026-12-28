use proptest::prelude::*;
use serde_json::json;

use super::*;
use crate::meta::MANIFEST_URL;
use crate::proptest_util::config;
use crate::testutil::{core, zip_bytes};

const WORLD: &str = "quiet-otter.cl.e4mc.link";

fn parse(code: &str) -> std::result::Result<Invite, InviteError> {
    Invite::parse(code)
}

#[test]
fn the_link_alone_is_a_code() {
    let invite = parse(&format!("  {WORLD}\n")).unwrap();
    assert_eq!(invite.domain, WORLD);
    assert_eq!(invite.loader, None);
    assert_eq!(invite.to_string(), WORLD);
    for copied in [format!("https://{WORLD}/"), format!("{WORLD}/")] {
        assert_eq!(parse(&copied).unwrap(), invite);
    }
    // The keyboard of a phone capitalizes the first letter.
    assert_eq!(parse("Quiet-otter.cl.e4mc.link").unwrap().domain, WORLD);
}

#[test]
fn a_code_with_mods_reads_as_it_was_written() {
    let mods = ["farmersdelight", "create", "create", "No Es Un Id"];
    let invite = Invite::new(
        WORLD,
        LoaderKind::NeoForge,
        mods.map(str::to_owned).to_vec(),
    );
    assert_eq!(
        invite.to_string(),
        format!("{WORLD} neoforge create farmersdelight")
    );
    assert_eq!(parse(&invite.to_string()).unwrap(), invite);

    let many = (0..150).map(|i| format!("mod_{i}")).collect();
    let invite = Invite::new(WORLD, LoaderKind::Fabric, many);
    assert_eq!((invite.mods.len(), invite.more), (12, 138));
    assert_eq!(parse(&invite.to_string()).unwrap(), invite);
    // Without mods that the friend needs, the code is the plain link.
    assert_eq!(
        Invite::new(WORLD, LoaderKind::Forge, vec![]).to_string(),
        WORLD
    );
}

#[test]
fn damaged_codes_are_rejected_whole() {
    let long = format!("{WORLD} fabric {}", "a".repeat(MAX_CODE));
    let many = format!("{WORLD} fabric{}", " create".repeat(MAX_MODS + 1));
    for bad in [
        "",
        "   ",
        "hola",
        "quiet-otter",
        "quiet-otter.cl.e4mc.lin",
        "quiet-otter.cl.e4mc",
        "quietotter.cl.e4mc.link",
        ".cl.e4mc.link",
        "-.e4mc.link.",
        "quiet-otter.cl.e4mc.link:25565",
        "https://quiet-otter.cl.e4mc.link/x",
        "https://https://quiet-otter.cl.e4mc.link",
        "ftp://quiet-otter.cl.e4mc.link",
        "quiet-otter.cl.e4mc.link/../../etc",
        "quiet-otter.cl.e4mc.link --accessToken",
        "quiet-otter.cl.e4mc.link fabric",
        "quiet-otter.cl.e4mc.link fabric +3",
        "quiet-otter.cl.e4mc.link vanilla create",
        "quiet-otter.cl.e4mc.link bedrock create",
        "quiet-otter.cl.e4mc.link fabric ../create",
        "quiet-otter.cl.e4mc.link fabric create;rm",
        "quiet-otter.cl.e4mc.link fabric --add-opens",
        "quiet-otter.cl.e4mc.link fabric create +",
        "quiet-otter.cl.e4mc.link fabric create +99999",
        "quiet-otter.cl.e4mc.link fabric create +1 jei",
        "quiet-otter.cl.e4mc.link fabric create\0",
        "quiet\u{2011}otter.cl.e4mc.link",
        "quiet-otter.cl.e4mc.link \u{202e}fabric create",
        long.as_str(),
        many.as_str(),
    ] {
        assert_eq!(parse(bad), Err(InviteError::Damaged), "{bad:?}");
    }
}

#[test]
fn only_e4mc_addresses_are_accepted() {
    for (address, host) in [
        ("play.example.org", "play.example.org"),
        ("192.168.1.10:25565", "192.168.1.10"),
        (
            "quiet-otter.cl.e4mc.link.evil.example",
            "quiet-otter.cl.e4mc.link.evil.example",
        ),
        ("quiet-otter.e4mc.link.co", "quiet-otter.e4mc.link.co"),
    ] {
        assert_eq!(
            parse(address),
            Err(InviteError::NotE4mc(host.into())),
            "{address}"
        );
    }
}

proptest! {
    #![proptest_config(config(256))]

    /// Whatever is pasted, what is accepted is an e4mc address with plain ids, and reads the same
    /// again.
    #[test]
    fn what_is_accepted_is_safe(code in prop_oneof![
        "\\PC{0,80}",
        "[a-z]{1,8}-[a-z]{1,8}\\.cl\\.e4mc\\.link( (fabric|quilt|forge|neoforge|x))?( [a-z+.0-9_-]{1,8}){0,14}",
    ]) {
        if let Ok(invite) = parse(&code) {
            prop_assert!(DOMINIO_E4MC.is_match(&invite.domain));
            prop_assert!(invite.mods.iter().all(|m| is_mod_id(m)));
            prop_assert!(invite.mods.len() <= MAX_MODS);
            prop_assert_eq!(parse(&invite.to_string()), Ok(invite));
        }
    }
}

fn status(online: bool, version: &str, protocol: i32) -> ServerStatus {
    ServerStatus {
        address: WORLD.into(),
        online,
        latency_ms: 0,
        version_name: version.into(),
        protocol,
        players_online: 0,
        players_max: 0,
        sample: vec![],
        motd_plain: String::new(),
        favicon_png_base64: None,
        resolved: format!("{WORLD}:25565"),
        error: (!online).then(|| "no route".into()),
    }
}

/// The relay's own answer, seen on 2026-12-24 with an address that nobody uses:
/// `{"version": {"name": "e4mc", "protocol": -1}, … "Unknown server. Check address and try again."}`.
#[test]
fn a_closed_world_is_not_an_open_one() {
    assert_eq!(
        world_version(status(true, "e4mc", -1)),
        Err(InviteError::WorldClosed)
    );
    assert_eq!(
        world_version(status(false, "", 0)),
        Err(InviteError::Unreachable("no route".into()))
    );
    assert_eq!(
        world_version(status(true, "1.21.1", 767)).unwrap(),
        "1.21.1"
    );
}

/// A Fabric jar; with `blocks`, it adds one.
fn fabric_jar(id: &str, environment: &str, blocks: bool) -> Vec<u8> {
    let meta = json!({
        "schemaVersion": 1, "id": id, "version": "1.0.0", "environment": environment,
    })
    .to_string();
    let block = format!("assets/{id}/blockstates/thing.json");
    let mut entries: Vec<(&str, &[u8])> = vec![
        ("fabric.mod.json", meta.as_bytes()),
        ("assets/minecraft/models/item/stick.json", b"{}"),
        ("assets/lib/lang/en_us.json", b"{}"),
    ];
    if blocks {
        entries.push((&block, b"{}"));
    }
    zip_bytes(&entries)
}

fn neoforge_jar(id: &str) -> Vec<u8> {
    let toml = format!(
        "modLoader=\"javafml\"\nloaderVersion=\"[1,)\"\nlicense=\"x\"\n[[mods]]\nmodId=\"{id}\"\nversion=\"1.0\"\n"
    );
    let item = format!("assets/{id}/models/item/thing.json");
    zip_bytes(&[
        ("META-INF/neoforge.mods.toml", toml.as_bytes()),
        (&item, b"{}"),
    ])
}

struct Env {
    core: Core,
    dir: tempfile::TempDir,
}

impl Env {
    async fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path()).await;
        Self { core, dir }
    }

    async fn instance(&self, name: &str, mc: &str, loader: LoaderKind) -> String {
        self.core
            .create_instance(NewInstance {
                name: name.into(),
                game: GameVersion {
                    mc: mc.into(),
                    loader,
                    loader_version: None,
                    extra: Default::default(),
                },
            })
            .await
            .unwrap()
            .id
    }

    fn write(&self, path: &str, body: &[u8]) {
        let path = self.dir.path().join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, body).unwrap();
    }

    fn add_mod(&self, instance: &str, file: &str, jar: &[u8]) {
        self.write(&format!("instances/{instance}/game/mods/{file}"), jar);
    }

    /// Mojang's version list, in the HTTP cache.
    fn manifest(&self, versions: &[&str]) {
        let list: Vec<_> = versions
            .iter()
            .map(|id| {
                json!({
                    "id": id, "type": "release", "url": "https://x.invalid/v.json",
                    "time": "2024-08-08T12:24:45+00:00",
                    "releaseTime": "2024-08-08T12:24:45+00:00",
                    "sha1": "0".repeat(40), "complianceLevel": 1,
                })
            })
            .collect();
        let body =
            json!({"latest": {"release": versions[0], "snapshot": versions[0]}, "versions": list});
        let entry = json!({
            "url": MANIFEST_URL, "etag": null, "last_modified": null, "fetched_at": 0,
            "body": body.to_string(),
        });
        let hash = hex::encode(<sha2::Sha256 as sha2::Digest>::digest(
            MANIFEST_URL.as_bytes(),
        ));
        self.write(
            &format!("cache/http/{}.json", &hash[..32]),
            entry.to_string().as_bytes(),
        );
    }

    async fn plan(&self, code: &str, mc: &str) -> Result<JoinPlan> {
        self.core
            .join_plan_for(parse(code).unwrap(), mc.into())
            .await
    }
}

fn chosen(plan: &JoinPlan) -> Option<&str> {
    plan.instance.as_ref().map(|i| i.id.as_str())
}

/// The code of a world names the mods that add blocks or items, and nothing else.
#[tokio::test]
async fn the_code_names_only_the_mods_that_the_friend_needs() {
    let e = Env::new().await;
    let id = e.instance("Casa", "1.21.1", LoaderKind::Fabric).await;
    e.add_mod(&id, "e4mc.jar", &fabric_jar("e4mc_minecraft", "*", false));
    e.add_mod(&id, "lithium.jar", &fabric_jar("lithium", "*", false));
    e.add_mod(&id, "hud.jar", &fabric_jar("hud", "client", true));
    e.add_mod(&id, "roto.jar", b"no es un zip");
    assert_eq!(e.core.lan_invite(&id, WORLD).await.unwrap(), WORLD);
    e.add_mod(&id, "create.jar", &fabric_jar("create", "*", true));
    e.add_mod(&id, "off.jar.disabled", &fabric_jar("off", "*", true));
    assert_eq!(
        e.core.lan_invite(&id, WORLD).await.unwrap(),
        format!("{WORLD} fabric create")
    );
    // A Vanilla instance does not load what is in its folder.
    let id = e.instance("Pura", "1.21.1", LoaderKind::Vanilla).await;
    e.add_mod(&id, "create.jar", &fabric_jar("create", "*", true));
    assert_eq!(e.core.lan_invite(&id, WORLD).await.unwrap(), WORLD);
}

#[tokio::test]
async fn a_world_without_mods_opens_in_the_right_version() {
    let e = Env::new().await;
    e.manifest(&["1.21.1", "1.20.1"]);
    e.instance("Otra", "1.20.1", LoaderKind::Vanilla).await;
    let pack = e.instance("Pack", "1.21.1", LoaderKind::Fabric).await;
    e.add_mod(&pack, "create.jar", &fabric_jar("create", "*", true));
    e.core
        .create_bedrock_instance(
            "Bedrock",
            crate::bedrock::EngineId::BedrockOnLinux,
            Some("1.21.1"),
        )
        .await
        .unwrap();
    // Another version, one with its own blocks and another edition: one has to be prepared.
    let plan = e.plan(WORLD, "1.21.1").await.unwrap();
    assert_eq!(chosen(&plan), None);
    assert_eq!(plan.loader, LoaderKind::Vanilla);
    assert!(!plan.ready());

    let made = e.core.join_prepare(&plan, "Con amigos").await.unwrap();
    assert_eq!(
        (made.game.mc.as_str(), made.game.loader),
        ("1.21.1", LoaderKind::Vanilla)
    );
    let plan = e.plan(WORLD, "1.21.1").await.unwrap();
    assert_eq!(chosen(&plan), Some(made.id.as_str()));

    // Between two that fit, the one played last.
    let fabric = e.instance("Mia", "1.21.1", LoaderKind::Fabric).await;
    e.core
        .update_instance(&fabric, |i| i.last_played = Some(5))
        .await
        .unwrap();
    let plan = e.plan(WORLD, "1.21.1").await.unwrap();
    assert_eq!(chosen(&plan), Some(fabric.as_str()));
}

#[tokio::test]
async fn a_modded_world_says_which_mods_are_missing() {
    let e = Env::new().await;
    e.manifest(&["1.21.1"]);
    let code = format!("{WORLD} neoforge create farmersdelight +3");
    // Fabric has the mod, but it is another loader.
    let fabric = e.instance("Fabric", "1.21.1", LoaderKind::Fabric).await;
    e.add_mod(&fabric, "create.jar", &fabric_jar("create", "*", true));
    let plan = e.plan(&code, "1.21.1").await.unwrap();
    assert_eq!(chosen(&plan), None);
    assert_eq!(plan.loader, LoaderKind::NeoForge);
    assert_eq!(plan.missing_mods, ["create", "farmersdelight"]);
    assert_eq!(plan.unnamed_mods, 3);

    e.instance("Vacia", "1.21.1", LoaderKind::NeoForge).await;
    let neo = e.instance("Neo", "1.21.1", LoaderKind::NeoForge).await;
    e.add_mod(&neo, "create.jar", &neoforge_jar("create"));
    let plan = e.plan(&code, "1.21.1").await.unwrap();
    assert_eq!(chosen(&plan), Some(neo.as_str()));
    assert_eq!(plan.missing_mods, ["farmersdelight"]);
    assert_eq!(plan.unnamed_mods, 3);
    // With the named ones, the others are still missing: how many, at least.
    for (i, unnamed) in [(1, 2), (2, 1), (3, 0), (4, 0)] {
        e.add_mod(&neo, "fd.jar", &neoforge_jar("farmersdelight"));
        e.add_mod(
            &neo,
            &format!("{i}.jar"),
            &neoforge_jar(&format!("other{i}")),
        );
        let plan = e.plan(&code, "1.21.1").await.unwrap();
        assert!(plan.missing_mods.is_empty());
        assert_eq!(plan.unnamed_mods, unnamed);
        assert_eq!(plan.lacks_mods(), unnamed > 0);
    }
}

/// The version comes from the world, that is, from someone else: only one that Mojang lists can
/// become an instance.
#[tokio::test]
async fn an_unknown_version_prepares_nothing() {
    let e = Env::new().await;
    e.manifest(&["1.21.1"]);
    for bad in ["9.9.9", "../../x", ""] {
        let err = e.plan(WORLD, bad).await.unwrap_err();
        assert_eq!(err.kind(), "invite_unknown_version", "{bad:?}");
    }
    assert!(e.core.list_instances().await.unwrap().is_empty());
}

#[tokio::test]
async fn it_enters_with_a_microsoft_account() {
    let e = Env::new().await;
    e.instance("Mia", "1.21.1", LoaderKind::Vanilla).await;
    e.core.add_offline_account("Alex").await.unwrap();
    let plan = e.plan(WORLD, "1.21.1").await.unwrap();
    assert_eq!(plan.account, None);
    assert!(!plan.ready());

    let account = |id: &str, kind: &str| {
        json!({"id": id, "name": id, "kind": kind, "skin_url": null, "added_at": 0,
               "last_used": null})
    };
    let file = json!({"schema": 1, "active": "a",
                      "accounts": [account("a", "offline"), account("b", "msa")]});
    e.write("accounts.json", file.to_string().as_bytes());
    let plan = e.plan(WORLD, "1.21.1").await.unwrap();
    assert_eq!(plan.account.as_deref(), Some("b"));
    assert!(plan.ready());
}

#[tokio::test]
async fn offline_says_so_and_a_bad_code_comes_first() {
    let e = Env::new().await;
    assert_eq!(e.core.join_plan(WORLD).await.unwrap_err().kind(), "offline");
    assert_eq!(
        e.core.join_plan("hola").await.unwrap_err().kind(),
        "invite_damaged"
    );
}

/// The world says the name of its version; the instances and Mojang's list have the id.
#[tokio::test]
async fn a_world_in_a_snapshot_is_the_version_of_its_instance() {
    for (id, name) in [
        ("26.1-snapshot-3", "26.1 Snapshot 3"),
        ("1.20-rc1", "1.20 Release Candidate 1"),
        ("1.21.5-pre1", "1.21.5 Pre-Release 1"),
    ] {
        let e = Env::new().await;
        e.manifest(&["1.21.1", id]);
        // Without an instance, the one to prepare has Mojang's id.
        let plan = e.plan(WORLD, name).await;
        let plan = plan.unwrap_or_else(|e| panic!("{name}: {} ({e})", e.kind()));
        assert_eq!((plan.mc.as_str(), chosen(&plan)), (id, None));
        let mia = e.instance("Mia", id, LoaderKind::Fabric).await;
        let plan = e.plan(WORLD, name).await.unwrap();
        assert_eq!((plan.mc.as_str(), chosen(&plan)), (id, Some(mia.as_str())));
    }
}
