//! «Actualizar a la nueva versión» (Upgrade): the pack, the mods of the person and the settings go
//! together to the new Minecraft, or nothing changes.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Mutex;

use wiremock::{Request, Respond};

use super::super::upgrade::record::{RECORD_FILE, UpgradeRecord};
use super::super::upgrade::swap::cut::{self, How};
use super::super::upgrade::{
    PackState, UpgradeAction, UpgradeItem, UpgradePlan, UpgradeReason, UpgradeReport,
};
use super::*;
use crate::backup::{BackupRequest, RestoreMode};
use crate::testutil::{hasta_k_consultas, zip_bytes};

const OLD: &str = "1.21.1";
const NEW: &str = "1.21.4";

// ---- A Modrinth that answers by what is published in it ----

#[derive(Clone)]
struct Site {
    uri: String,
    /// The oldest first.
    releases: Arc<Mutex<Vec<Release>>>,
}

#[derive(Clone)]
struct Release {
    id: String,
    project: String,
    kind: &'static str,
    file: String,
    data: Vec<u8>,
    mc: &'static str,
    channel: &'static str,
    /// (project or version, `project_id` or `version_id`)
    needs: Vec<(String, &'static str)>,
    /// What its page says that its SHA-1 is, if it is not the real one.
    says: Option<String>,
}

impl Release {
    fn sha1(&self) -> String {
        sha1_hex(&self.data)
    }

    fn loader(&self) -> &'static str {
        match self.kind {
            "resourcepack" => "minecraft",
            "shader" => "iris",
            _ => "fabric",
        }
    }
}

impl Site {
    async fn new(env: &Env) -> Self {
        let site = Self {
            uri: env.server.uri(),
            releases: Arc::default(),
        };
        Mock::given(wiremock::matchers::any())
            .respond_with(site.clone())
            .mount(&env.server)
            .await;
        site
    }

    fn publish(
        &self,
        kind: &'static str,
        project: &str,
        mc: &'static str,
        data: Vec<u8>,
    ) -> Release {
        let mut all = self.releases.lock().unwrap();
        let ext = match kind {
            "mod" => "jar",
            "modpack" => "mrpack",
            _ => "zip",
        };
        let n = all.iter().filter(|r| r.project == project).count() + 1;
        let release = Release {
            id: format!("{project}-v{n}"),
            project: project.into(),
            kind,
            file: format!("{project}-{n}-{mc}.{ext}"),
            data,
            mc,
            channel: "release",
            needs: Vec::new(),
            says: None,
        };
        all.push(release.clone());
        release
    }

    /// Changes something of what is already published.
    fn change(&self, id: &str, how: impl Fn(&mut Release)) {
        let mut all = self.releases.lock().unwrap();
        how(all.iter_mut().find(|r| r.id == id).unwrap());
    }

    fn needs(&self, release: &Release, project: &str) {
        self.change(&release.id, |r| {
            r.needs.push((project.to_owned(), "project_id"));
        });
    }

    fn json(&self, all: &[Release], r: &Release) -> Value {
        let day = all.iter().position(|o| o.id == r.id).unwrap() + 1;
        json!({
            "id": r.id, "project_id": r.project, "name": r.id, "version_number": r.id,
            "game_versions": [r.mc], "loaders": [r.loader()], "version_type": r.channel,
            "date_published": format!("2024-{:02}-{:02}T00:00:00Z", 1 + day / 28, 1 + day % 28),
            "files": [{
                "hashes": {"sha1": r.says.clone().unwrap_or_else(|| r.sha1())}, "filename": r.file, "primary": true,
                "url": format!("{}/files/{}", self.uri, r.file), "size": r.data.len(),
            }],
            "dependencies": r.needs.iter()
                .map(|(id, key)| json!({*key: id, "dependency_type": "required"}))
                .collect::<Vec<_>>(),
        })
    }

    fn project(r: &Release) -> Value {
        json!({"id": r.project, "project_id": r.project, "slug": r.project, "title": r.project,
               "project_type": r.kind, "description": "d"})
    }
}

impl Respond for Site {
    fn respond(&self, req: &Request) -> ResponseTemplate {
        let all = self.releases.lock().unwrap();
        let query: BTreeMap<String, String> = req.url.query_pairs().into_owned().collect();
        let list = |text: Option<&String>| -> Vec<String> {
            text.map(|t| serde_json::from_str(t).unwrap())
                .unwrap_or_default()
        };
        let fits = |r: &Release, loaders: &[String], games: &[String]| {
            (loaders.is_empty() || loaders.iter().any(|l| l == r.loader()))
                && (games.is_empty() || games.iter().any(|g| g == r.mc))
        };
        let ok = |v: Value| ResponseTemplate::new(200).set_body_json(v);
        let segments: Vec<&str> = req.url.path_segments().unwrap().collect();
        let body: Value = serde_json::from_slice(&req.body).unwrap_or_default();
        let field = |k: &str| -> Vec<String> {
            serde_json::from_value(body[k].clone()).unwrap_or_default()
        };
        match segments[..] {
            ["files", name] => match all.iter().find(|r| r.file == name) {
                Some(r) => ResponseTemplate::new(200).set_body_bytes(r.data.clone()),
                None => ResponseTemplate::new(404),
            },
            ["v2", "search"] => {
                let text = query["query"].to_lowercase();
                let kind = |r: &&Release| query["facets"].contains(&format!(":{}\"", r.kind));
                let mut hits: Vec<Value> = Vec::new();
                for r in all.iter().filter(kind) {
                    let hit = Self::project(r);
                    let words = r.project.to_lowercase().replace('-', " ");
                    if words.contains(&text) && !hits.contains(&hit) {
                        hits.push(hit);
                    }
                }
                ok(json!({"total_hits": hits.len(), "hits": hits, "offset": 0, "limit": 20}))
            }
            ["v2", "projects"] => {
                let ids = list(query.get("ids"));
                let found = ids
                    .iter()
                    .filter_map(|id| all.iter().find(|r| r.project == *id));
                ok(found.map(Self::project).collect())
            }
            ["v2", "project", id] => match all.iter().find(|r| r.project == id) {
                Some(r) => ok(Self::project(r)),
                None => ResponseTemplate::new(404),
            },
            ["v2", "project", id, "version"] => {
                let (loaders, games) =
                    (list(query.get("loaders")), list(query.get("game_versions")));
                let found = all
                    .iter()
                    .rev()
                    .filter(|r| r.project == id && fits(r, &loaders, &games));
                ok(found.map(|r| self.json(&all, r)).collect())
            }
            ["v2", "version", id] => match all.iter().find(|r| r.id == id) {
                Some(r) => ok(self.json(&all, r)),
                None => ResponseTemplate::new(404),
            },
            ["v2", "version_files", ref rest @ ..] => {
                let mut found = serde_json::Map::new();
                for hash in field("hashes") {
                    let Some(own) = all.iter().find(|r| r.sha1() == hash) else {
                        continue;
                    };
                    let answer = if rest.is_empty() {
                        Some(own)
                    } else {
                        let (loaders, games) = (field("loaders"), field("game_versions"));
                        all.iter()
                            .rev()
                            .find(|r| r.project == own.project && fits(r, &loaders, &games))
                    };
                    if let Some(r) = answer {
                        found.insert(hash, self.json(&all, r));
                    }
                }
                ok(found.into())
            }
            _ => ResponseTemplate::new(404),
        }
    }
}

// ---- What the tests start from ----

/// A Fabric jar. `needs`: what its `depends` say, `(mod, range)`.
fn jar(id: &str, version: &str, needs: &[(&str, &str)]) -> Vec<u8> {
    let depends: BTreeMap<_, _> = needs.iter().copied().collect();
    let meta = json!({"schemaVersion": 1, "id": id, "version": version, "name": id,
                      "depends": depends});
    zip_bytes(&[("fabric.mod.json", meta.to_string().as_bytes())])
}

/// `jar` for a single Minecraft.
fn jar_for(id: &str, version: &str, mc: &str) -> Vec<u8> {
    jar(id, version, &[("minecraft", mc)])
}

struct World {
    env: Env,
    site: Site,
}

fn pack_zip(mc: &str, mods: &[(&str, &Release)], inside: &[(&str, &[u8])], uri: &str) -> Vec<u8> {
    let files: Vec<Value> = (mods.iter())
        .map(|(folder, r)| {
            // Like the address of Modrinth, which says the project.
            let url = format!("{uri}/files/{}", r.file);
            mr_file(&format!("{folder}/{}", r.file), &url, &r.data, None)
        })
        .collect();
    let loader = if mc == OLD { "0.16.5" } else { "0.16.9" };
    let index = json!({
        "formatVersion": 1, "game": "minecraft", "versionId": mc, "name": "Muy Rapido",
        "files": files, "dependencies": {"minecraft": mc, "fabric-loader": loader},
    });
    let index = serde_json::to_vec(&index).unwrap();
    let inside: Vec<(String, &[u8])> = (inside.iter())
        .map(|(path, data)| (format!("overrides/{path}"), *data))
        .collect();
    let mut entries: Vec<(&str, &[u8])> = vec![("modrinth.index.json", &index)];
    entries.extend(inside.iter().map(|(path, data)| (path.as_str(), *data)));
    zip_bytes(&entries)
}

impl World {
    async fn new() -> Self {
        let env = env().await;
        let site = Site::new(&env).await;
        let world = Self { env, site };
        world.seed(&world.env.core).await;
        world
    }

    /// What Mojang and Fabric publish. The lists of `core` are asked for again.
    async fn seed(&self, core: &Core) {
        core.http().esperar_escrituras().await;
        let _ = std::fs::remove_dir_all(core.paths().http_cache_dir());
        let version = |id: &str, kind: &str| {
            json!({"id": id, "type": kind,
                               "url": "http://127.0.0.1:9/v.json"})
        };
        let manifest = json!({
            "latest": {"release": "1.21.5", "snapshot": "25w20a"},
            "versions": [version("25w20a", "snapshot"), version("1.21.5", "release"),
                         version(NEW, "release"), version("1.21.3", "release"),
                         version(OLD, "release"), version("1.20.1", "release")],
        });
        let http = core.http();
        http.seed_cache(crate::meta::MANIFEST_URL, &manifest.to_string())
            .await;
        // Fabric has nothing yet for the newest one.
        for (mc, loaders) in [
            ("1.21.5", &[][..]),
            (NEW, &["0.16.9", "0.16.5"]),
            ("1.21.3", &["0.16.9"]),
            (OLD, &["0.16.9", "0.16.5"]),
        ] {
            let list: Vec<Value> = (loaders.iter())
                .map(|v| json!({"loader": {"version": v, "stable": true}}))
                .collect();
            let url = format!("https://meta.fabricmc.net/v2/versions/loader/{mc}");
            http.seed_cache(&url, &json!(list).to_string()).await;
        }
    }

    /// A mod with a version for each of `mcs`.
    fn a_mod(&self, project: &str, mcs: &[&'static str]) -> Vec<Release> {
        let of = |(n, mc): (usize, &&'static str)| {
            let data = jar_for(project, &format!("{}.0.0", n + 1), mc);
            self.site.publish("mod", project, mc, data)
        };
        mcs.iter().enumerate().map(of).collect()
    }

    fn pack(&self, mc: &'static str, mods: &[&Release], inside: &[(&str, &[u8])]) -> Release {
        let mods: Vec<_> = mods.iter().map(|r| ("mods", *r)).collect();
        let zip = pack_zip(mc, &mods, inside, &self.site.uri);
        let pack = self.site.publish("modpack", "muy-rapido", mc, zip);
        self.site.change(&pack.id, |p| {
            p.needs = (mods.iter())
                .map(|(_, r)| (r.id.clone(), "version_id"))
                .collect();
        });
        pack
    }

    async fn install_pack(&self, pack: &Release) -> Instance {
        let url = format!("{}/files/{}", self.site.uri, pack.file);
        let done = self.env.content.install_modpack(&url, None).await.unwrap();
        done.instance
    }

    async fn add(&self, inst: &Instance, release: &Release) {
        let id = Some(release.id.as_str());
        self.env
            .content
            .install(&inst.id, Source::Modrinth, &release.project, id, None)
            .await
            .unwrap();
    }

    /// A file that the person copies to the folder.
    fn drop_in(&self, inst: &Instance, path: &str, data: &[u8]) {
        let to = game_dir(&self.env, inst).join(path);
        std::fs::create_dir_all(to.parent().unwrap()).unwrap();
        std::fs::write(to, data).unwrap();
    }

    async fn plan(&self, inst: &Instance) -> UpgradePlan {
        let plan = self.env.content.plan_upgrade(&inst.id, None).await;
        plan.unwrap()
    }

    async fn apply(&self, plan: &UpgradePlan) -> UpgradeReport {
        self.env
            .content
            .apply_upgrade(plan, true, None)
            .await
            .unwrap()
    }

    /// The names in `mods/`, in order.
    fn mods(&self, inst: &Instance) -> Vec<String> {
        names(&game_dir(&self.env, inst).join("mods"))
    }

    fn text(&self, inst: &Instance, path: &str) -> Option<String> {
        std::fs::read_to_string(game_dir(&self.env, inst).join(path)).ok()
    }

    fn dir(&self, inst: &Instance) -> std::path::PathBuf {
        self.env.core.instance_dir(&inst.id).unwrap()
    }

    /// Everything in the folder of the instance.
    fn tree(&self, inst: &Instance) -> BTreeMap<String, Vec<u8>> {
        tree(&self.dir(inst))
    }
}

fn names(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    names
}

/// Every file in `dir`, and the folders (with an empty content and a `/` at the end).
fn tree(dir: &Path) -> BTreeMap<String, Vec<u8>> {
    let (mut found, mut dirs) = (BTreeMap::new(), vec![String::new()]);
    while let Some(prefix) = dirs.pop() {
        for name in names(&dir.join(&prefix)) {
            let path = format!("{prefix}{name}");
            if dir.join(&path).is_dir() {
                found.insert(format!("{path}/"), Vec::new());
                dirs.push(format!("{path}/"));
            } else {
                found.insert(path.clone(), std::fs::read(dir.join(&path)).unwrap());
            }
        }
    }
    found
}

fn item<'a>(plan: &'a UpgradePlan, name: &str) -> &'a UpgradeItem {
    let mut found = plan.items.iter().filter(|i| i.name == name);
    let first = found
        .next()
        .unwrap_or_else(|| panic!("{name} is not in {:#?}", plan.items));
    assert!(found.next().is_none(), "{name} twice: {:#?}", plan.items);
    first
}

fn missing(plan: &UpgradePlan) -> Vec<&str> {
    plan.missing().map(|i| i.name.as_str()).collect()
}

/// `Muy Rapido` for the old Minecraft with `sodium`, `lithium` and `gone`, plus `zoom`, which the
/// person added. For the new one, the pack brings `fresh` and no longer `gone`.
struct Usual {
    world: World,
    inst: Instance,
    sodium: Vec<Release>,
    lithium: Vec<Release>,
    zoom: Vec<Release>,
    fresh: Release,
}

const OLD_SETTINGS: &[(&str, &[u8])] = &[
    ("config/a.txt", b"a de fabrica"),
    ("config/b.txt", b"b de fabrica"),
    ("config/old.txt", b"ya no hace falta"),
    ("options.txt", b"fov:70"),
];
const NEW_SETTINGS: &[(&str, &[u8])] = &[
    ("config/a.txt", b"a nueva"),
    ("config/b.txt", b"b nueva"),
    ("config/new/c.txt", b"c nueva"),
    ("options.txt", b"fov:90"),
];

impl Usual {
    async fn new() -> Self {
        let usual = Self::without_new_pack().await;
        usual.release_pack();
        usual
    }

    async fn without_new_pack() -> Self {
        let world = World::new().await;
        let sodium = world.a_mod("sodium", &[OLD, NEW]);
        let lithium = world.a_mod("lithium", &[OLD, NEW]);
        let gone = world.a_mod("gone", &[OLD]);
        let fresh = world.a_mod("fresh", &[NEW]).remove(0);
        let zoom = world.a_mod("zoom", &[OLD, NEW]);
        let pack = world.pack(OLD, &[&sodium[0], &lithium[0], &gone[0]], OLD_SETTINGS);
        let inst = world.install_pack(&pack).await;
        world.add(&inst, &zoom[0]).await;
        Self {
            world,
            inst,
            sodium,
            lithium,
            zoom,
            fresh,
        }
    }

    fn release_pack(&self) {
        let mods = [&self.sodium[1], &self.lithium[1], &self.fresh];
        self.world.pack(NEW, &mods, NEW_SETTINGS);
    }

    /// The person's files that no upgrade can lose.
    fn play(&self) {
        for (path, data) in [
            ("config/b.txt", "b a mi gusto"),
            ("config/mine.txt", "de un mod aparte"),
            ("options.txt", "fov:110"),
            ("servers.dat", "mis servidores"),
            ("saves/Mundo/level.dat", "mundo"),
            ("saves/Mundo/datapacks/x.zip", "paquete de datos"),
            ("screenshots/1.png", "captura"),
        ] {
            self.world.drop_in(&self.inst, path, data.as_bytes());
        }
    }

    fn new_files(&self) -> Vec<String> {
        let mut all = vec![
            self.sodium[1].file.clone(),
            self.lithium[1].file.clone(),
            self.fresh.file.clone(),
            self.zoom[1].file.clone(),
        ];
        all.sort();
        all
    }
}

// ---- The two ways that there were ----

/// (a) «Change version» moves Minecraft and Fabric only: every mod stays the one of the old
/// Minecraft. With the upgrade they all go.
#[tokio::test]
async fn minecraft_the_loader_and_every_mod_change_together() {
    let world = World::new().await;
    let inst = instance(&world.env, OLD, LoaderKind::Fabric).await;
    for project in ["sodium", "zoom"] {
        let releases = world.a_mod(project, &[OLD, NEW]);
        world.add(&inst, &releases[0]).await;
    }
    let twin = world.env.core.duplicate_instance(&inst.id, None).await;
    let twin = twin.unwrap();
    let game = GameVersion {
        mc: NEW.into(),
        ..twin.game.clone()
    };
    let changed = (world.env.core)
        .change_instance_version(&twin.id, game, None)
        .await;
    assert_eq!(changed.unwrap().0.game.mc, NEW);
    assert_eq!(
        world.mods(&twin),
        ["sodium-1-1.21.1.jar", "zoom-1-1.21.1.jar"]
    );

    for inst in [&inst, &twin] {
        let plan = world.plan(inst).await;
        assert!(plan.pack.is_none());
        assert!(missing(&plan).is_empty(), "{:#?}", plan.items);
        world.apply(&plan).await;
        assert_eq!(
            world.mods(inst),
            ["sodium-2-1.21.4.jar", "zoom-2-1.21.4.jar"]
        );
        let now = world.env.core.get_instance(&inst.id).await.unwrap();
        assert_eq!(now.game.mc, NEW);
        assert_eq!(now.game.loader_version.as_deref(), Some("0.16.9"));
    }
}

/// (b) The pack goes to its new version with its loader, its mods and its settings, and the person's
/// mods go with it.
#[tokio::test]
async fn the_pack_and_the_mods_of_the_person_go_together() {
    let usual = Usual::new().await;
    let (world, inst) = (&usual.world, &usual.inst);
    let before = world.tree(inst);
    let content = &world.env.content;
    assert_eq!(
        content
            .upgrade_available(&inst.id)
            .await
            .unwrap()
            .as_deref(),
        Some(NEW)
    );

    let plan = world.plan(inst).await;
    assert_eq!(world.tree(inst), before, "the plan changes nothing");
    let pack = plan.pack.as_ref().unwrap();
    assert_eq!((pack.state, pack.detected), (PackState::Ready, false));
    assert_eq!(pack.name, "muy-rapido");
    assert!(missing(&plan).is_empty());
    for (name, from_pack, action) in [
        ("sodium", true, UpgradeAction::Update),
        ("lithium", true, UpgradeAction::Update),
        ("fresh", true, UpgradeAction::Add),
        ("gone", true, UpgradeAction::Remove),
        ("zoom", false, UpgradeAction::Update),
    ] {
        let i = item(&plan, name);
        assert_eq!((i.from_pack, i.action), (from_pack, action), "{i:#?}");
    }

    let done = world.apply(&plan).await;
    assert_eq!(world.mods(inst), usual.new_files());
    let now = world.env.core.get_instance(&inst.id).await.unwrap();
    assert_eq!(now.game.mc, NEW);
    assert_eq!(now.game.loader_version.as_deref(), Some("0.16.9"));
    let index = index_of(&world.env, inst).await;
    let mut listed: Vec<_> = index.files.iter().map(|f| f.file.clone()).collect();
    listed.sort();
    assert_eq!(listed, usual.new_files());
    assert!(!world.dir(inst).join(".upgrading").exists());

    // Nothing left to do.
    world.seed(&world.env.core).await;
    assert_eq!(content.upgrade_available(&inst.id).await.unwrap(), None);
    let again = world.plan(inst).await;
    assert!(again.is_empty(), "{:#?}", again.items);
    assert_eq!(again.pack.unwrap().state, PackState::Current);

    // And the backup goes back to everything, with the record of the pack.
    let restore = (world.env.core)
        .restore_backup(&inst.id, &done.backup.id, RestoreMode::Full)
        .await;
    restore.unwrap();
    let back = world.tree(inst);
    let same = |path: &str| assert_eq!(back.get(path), before.get(path), "{path}");
    before
        .keys()
        .filter(|p| p.starts_with("game/"))
        .for_each(|p| same(p));
    same(RECORD_FILE);
    same("content.json");
    let now = world.env.core.get_instance(&inst.id).await.unwrap();
    assert_eq!(now.game, inst.game);
}

/// Restoring a backup from before the record takes away the one that there is: it is of other mods.
#[tokio::test]
async fn a_backup_without_a_record_leaves_no_record() {
    let usual = Usual::new().await;
    let (world, inst) = (&usual.world, &usual.inst);
    let record = world.dir(inst).join(RECORD_FILE);
    let kept = std::fs::read(&record).unwrap();
    std::fs::remove_file(&record).unwrap();
    let backup = (world.env.core)
        .create_backup(&inst.id, BackupRequest::default())
        .await
        .unwrap();
    for (mode, stays) in [(RestoreMode::WorldsOnly, true), (RestoreMode::Full, false)] {
        world.drop_in(inst, "saves/Mundo/level.dat", b"mundo");
        std::fs::write(&record, &kept).unwrap();
        let done = (world.env.core)
            .restore_backup(&inst.id, &backup.id, mode)
            .await;
        // Without worlds in the backup there is nothing to restore, and nothing changes.
        assert_eq!(done.is_err(), stays);
        assert_eq!(record.exists(), stays, "{mode:?}");
    }
}

/// The sha1 of a file is also its name in the cache: one that is a path would take the download, and
/// the check of what is there, to any other file. It is the same for a pack and for the page of a mod.
#[tokio::test]
async fn a_hash_that_is_a_path_reaches_no_other_file() {
    let usual = Usual::without_new_pack().await;
    let (world, inst) = (&usual.world, &usual.inst);
    usual.play();
    let target = game_dir(&world.env, inst).join("nuevo.txt");
    let id = &inst.id;
    let relative = format!("../../instances/{id}/game/nuevo.txt");
    let before = world.tree(inst);
    for path in [target.to_str().unwrap(), &relative] {
        // Of a mod of the person: as if it had no version.
        world.site.change(&usual.zoom[1].id, |r| {
            r.data = b"de fuera".to_vec();
            r.says = Some(path.to_owned());
        });
        world.seed(&world.env.core).await;
        let plan = world.plan(inst).await;
        assert!(missing(&plan).contains(&"zoom"), "{:?}", missing(&plan));
        assert!(!target.exists());

        // Of a pack: it is not a pack that can be used.
        let index = json!({
            "formatVersion": 1, "game": "minecraft", "versionId": NEW, "name": "Muy Rapido",
            "dependencies": {"minecraft": NEW, "fabric-loader": "0.16.9"},
            "files": [{
                "path": "config/x.txt", "hashes": {"sha1": path, "sha512": "x"}, "fileSize": 8,
                "downloads": [format!("{}/files/{}", world.site.uri, usual.zoom[1].file)],
            }],
        });
        let zip = zip_bytes(&[(
            "modrinth.index.json",
            &serde_json::to_vec(&index).unwrap()[..],
        )]);
        let pack = world.site.publish("modpack", "muy-rapido", NEW, zip);
        world.seed(&world.env.core).await;
        let e = world.env.content.plan_upgrade(id, None).await;
        assert_eq!(e.unwrap_err().kind(), "invalid_input", "{path}");
        assert!(world.tree(inst) == before);
        world
            .site
            .releases
            .lock()
            .unwrap()
            .retain(|r| r.id != pack.id);
    }
}

/// A record that comes in a backup of somebody else cannot name what is outside `game/`.
#[tokio::test]
async fn a_record_that_names_files_outside_the_game_does_not_reach_them() {
    let usual = Usual::new().await;
    let (world, inst) = (&usual.world, &usual.inst);
    let outside = world.env.dir.path().join("ajeno.txt");
    std::fs::write(&outside, b"ajeno").unwrap();
    let path = world.dir(inst).join(RECORD_FILE);
    let mut record: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    let files = record["pack"]["files"].as_array_mut().unwrap();
    // It says that the pack brought them just as they are: the new one no longer has them.
    let up = "../../../ajeno.txt";
    let absolute = outside.to_str().unwrap();
    assert!(game_dir(&world.env, inst).join(up).exists());
    for name in [up, absolute, "config/../../../../ajeno.txt"] {
        files.push(json!({"path": name, "sha1": sha1_hex(b"ajeno")}));
    }
    std::fs::write(&path, record.to_string()).unwrap();
    let plan = world.plan(inst).await;
    assert_eq!(plan.settings.removed, 1, "only config/old.txt");
    world.apply(&plan).await;
    assert_eq!(std::fs::read(&outside).unwrap(), b"ajeno");
    let record = std::fs::read_to_string(&path).unwrap();
    assert!(!record.contains("ajeno"), "{record}");
}

// ---- The pack ----

/// The pack has nothing for the new Minecraft: it is said, and its mods go one by one. When it comes
/// out, the same button puts it up to date and turns on again what was left off.
#[tokio::test]
async fn when_the_pack_comes_out_the_same_button_catches_up() {
    let usual = Usual::without_new_pack().await;
    let (world, inst) = (&usual.world, &usual.inst);
    let laggard = world.a_mod("laggard", &[OLD]);
    world.add(inst, &laggard[0]).await;

    let plan = world.plan(inst).await;
    let pack = plan.pack.as_ref().unwrap();
    assert_eq!(pack.state, PackState::NotYet);
    assert_eq!(missing(&plan), ["gone", "laggard"]);
    assert_eq!(item(&plan, "gone").reason, Some(UpgradeReason::NoVersion));
    assert!(item(&plan, "gone").from_pack && !item(&plan, "laggard").from_pack);
    world.apply(&plan).await;
    let one_by_one = [
        "gone-1-1.21.1.jar.disabled",
        "laggard-1-1.21.1.jar.disabled",
        "lithium-2-1.21.4.jar",
        "sodium-2-1.21.4.jar",
        "zoom-2-1.21.4.jar",
    ];
    assert_eq!(world.mods(inst), one_by_one);
    world.seed(&world.env.core).await;
    let content = &world.env.content;
    assert_eq!(content.upgrade_available(&inst.id).await.unwrap(), None);

    // The pack comes out, and the mod of the person too.
    usual.release_pack();
    world
        .site
        .publish("mod", "laggard", NEW, jar_for("laggard", "2.0.0", NEW));
    world.seed(&world.env.core).await;
    assert_eq!(
        content
            .upgrade_available(&inst.id)
            .await
            .unwrap()
            .as_deref(),
        Some(NEW)
    );
    let plan = world.plan(inst).await;
    assert_eq!(plan.pack.as_ref().unwrap().state, PackState::Ready);
    assert!(missing(&plan).is_empty(), "{:#?}", plan.items);
    assert_eq!(item(&plan, "laggard").action, UpgradeAction::Update);
    assert_eq!(item(&plan, "gone").action, UpgradeAction::Remove);
    world.apply(&plan).await;
    let mut expected = usual.new_files();
    expected.push("laggard-2-1.21.4.jar".into());
    expected.sort();
    assert_eq!(world.mods(inst), expected);
    assert_eq!(world.text(inst, "config/a.txt").as_deref(), Some("a nueva"));
}

/// It is said which newer Minecraft the pack does have, although it is not the newest one.
#[tokio::test]
async fn a_pack_for_a_minecraft_in_between_is_offered() {
    let usual = Usual::without_new_pack().await;
    let world = &usual.world;
    world.pack("1.21.3", &[&usual.sodium[1]], &[]);
    let plan = world.plan(&usual.inst).await;
    let pack = plan.pack.unwrap();
    assert_eq!(pack.state, PackState::NotYet);
    assert_eq!(pack.newest_mc.as_deref(), Some("1.21.3"));
    let content = &world.env.content;
    let plan = content.plan_upgrade(&usual.inst.id, Some("1.21.3")).await;
    assert_eq!(plan.unwrap().pack.unwrap().state, PackState::Ready);
}

/// What the person changed in the pack is respected: a mod they turned off stays off, one they
/// removed does not come back and one they changed is theirs.
#[tokio::test]
async fn what_the_person_did_with_the_pack_stays() {
    let usual = Usual::new().await;
    let (world, inst) = (&usual.world, &usual.inst);
    let content = &world.env.content;
    content
        .set_enabled(&inst.id, &usual.sodium[0].file, false)
        .await
        .unwrap();
    content
        .remove(&inst.id, &usual.lithium[0].file)
        .await
        .unwrap();
    // Not from any site, and it says that it is for the new Minecraft too.
    let own = jar_for("gone", "9.9.9", ">=1.21");
    world.drop_in(inst, "mods/gone-1-1.21.1.jar", &own);

    let plan = world.plan(inst).await;
    assert!(!plan.items.iter().any(|i| i.name == "lithium"));
    let sodium = item(&plan, "sodium");
    assert_eq!(
        (sodium.action, sodium.enabled),
        (UpgradeAction::Update, false)
    );
    assert_eq!(item(&plan, "gone").action, UpgradeAction::Keep);
    world.apply(&plan).await;
    assert_eq!(
        world.mods(inst),
        [
            "fresh-1-1.21.4.jar",
            "gone-1-1.21.1.jar",
            "sodium-2-1.21.4.jar.disabled",
            "zoom-2-1.21.4.jar",
        ]
    );
}

/// The new pack already brings a mod that the person had added: there is one, never two.
#[tokio::test]
async fn a_mod_that_the_pack_now_brings_is_not_there_twice() {
    for how in ["added", "by hand", "turned off"] {
        let usual = Usual::without_new_pack().await;
        let (world, inst) = (&usual.world, &usual.inst);
        let mods = [&usual.sodium[1], &usual.zoom[1]];
        world.pack(NEW, &mods, &[]);
        let content = &world.env.content;
        match how {
            // The same mod, from a place that nobody knows.
            "by hand" => {
                content.remove(&inst.id, &usual.zoom[0].file).await.unwrap();
                let own = jar("zoom", "1.0.0-propio", &[]);
                world.drop_in(inst, "mods/mi-zoom.jar", &own);
            }
            "turned off" => {
                content
                    .set_enabled(&inst.id, &usual.zoom[0].file, false)
                    .await
                    .unwrap();
            }
            _ => {}
        }
        let plan = world.plan(inst).await;
        world.apply(&plan).await;
        let zoom = match how {
            "turned off" => "zoom-2-1.21.4.jar.disabled",
            _ => "zoom-2-1.21.4.jar",
        };
        assert_eq!(world.mods(inst), ["sodium-2-1.21.4.jar", zoom], "{how}");
    }
}

/// An instance from before the record: the pack is recognized by its files, and it is said.
#[tokio::test]
async fn an_old_instance_is_recognized_by_its_files() {
    let usual = Usual::new().await;
    let (world, inst) = (&usual.world, &usual.inst);
    std::fs::remove_file(world.dir(inst).join(RECORD_FILE)).unwrap();
    usual.play();
    let plan = world.plan(inst).await;
    let pack = plan.pack.as_ref().unwrap();
    assert_eq!((pack.state, pack.detected), (PackState::Ready, true));
    assert!(!item(&plan, "zoom").from_pack);
    world.apply(&plan).await;
    assert_eq!(world.mods(inst), usual.new_files());
    assert_eq!(world.text(inst, "config/a.txt").as_deref(), Some("a nueva"));
    assert_eq!(
        world.text(inst, "config/b.txt").as_deref(),
        Some("b a mi gusto")
    );
    let record = UpgradeRecord::load(&world.dir(inst)).await;
    assert_eq!(record.pack.unwrap().name, "Muy Rapido");
}

/// An old instance that «Change version» already moved, and its mods are still those of
/// the old Minecraft. The button is there, and it puts right the pack and the others.
#[tokio::test]
async fn an_instance_already_moved_by_hand_is_put_right() {
    let usual = Usual::new().await;
    let (world, inst) = (&usual.world, &usual.inst);
    std::fs::remove_file(world.dir(inst).join(RECORD_FILE)).unwrap();
    let game = GameVersion {
        mc: NEW.into(),
        ..inst.game.clone()
    };
    (world.env.core)
        .change_instance_version(&inst.id, game, None)
        .await
        .unwrap();
    let content = &world.env.content;
    let offered = content.upgrade_available(&inst.id).await.unwrap();
    assert_eq!(offered.as_deref(), Some(NEW));
    let plan = world.plan(inst).await;
    let pack = plan.pack.as_ref().unwrap();
    assert_eq!((pack.state, pack.detected), (PackState::Ready, true));
    world.apply(&plan).await;
    assert_eq!(world.mods(inst), usual.new_files());
    let offered = content.upgrade_available(&inst.id).await.unwrap();
    assert_eq!(offered, None, "nothing left to do");
}

/// The name alone proves nothing: with other mods, or with half of them, they are all the person's.
#[tokio::test]
async fn a_pack_that_is_not_confirmed_by_its_files_is_not_assumed() {
    let usual = Usual::new().await;
    let (world, inst) = (&usual.world, &usual.inst);
    std::fs::remove_file(world.dir(inst).join(RECORD_FILE)).unwrap();
    for file in [&usual.lithium[0].file, "gone-1-1.21.1.jar"] {
        world.env.content.remove(&inst.id, file).await.unwrap();
    }
    let plan = world.plan(inst).await;
    assert!(plan.pack.is_none(), "{:?}", plan.pack);
    assert!(plan.items.iter().all(|i| !i.from_pack));
    assert!(!plan.items.iter().any(|i| i.name == "fresh"));
    world.apply(&plan).await;
    assert_eq!(
        world.mods(inst),
        ["sodium-2-1.21.4.jar", "zoom-2-1.21.4.jar"]
    );
}

/// The record is written with the pack, however it comes, and an older Shard does not see it.
#[tokio::test]
async fn the_pack_is_recorded_from_an_address_and_from_a_file() {
    let world = World::new().await;
    let sodium = world.a_mod("sodium", &[OLD]);
    let pack = world.pack(OLD, &[&sodium[0]], &[("config/a.txt", b"a")]);
    let file = world.env.dir.path().join("bajado.mrpack");
    std::fs::write(&file, &pack.data).unwrap();
    let from_file = (world.env.content)
        .install_modpack(file.to_str().unwrap(), Some("Otro nombre".into()))
        .await
        .unwrap();
    for inst in [world.install_pack(&pack).await, from_file.instance] {
        let record = UpgradeRecord::load(&world.dir(&inst)).await.pack.unwrap();
        assert_eq!((&*record.name, record.sha1), ("Muy Rapido", pack.sha1()));
        let files: Vec<_> = (record.files.iter())
            .map(|f| (f.path.as_str(), f.sha1.clone()))
            .collect();
        let jar = format!("mods/{}", sodium[0].file);
        assert_eq!(
            files,
            [
                ("config/a.txt", sha1_hex(b"a")),
                (jar.as_str(), sodium[0].sha1())
            ]
        );
        let content = std::fs::read(world.dir(&inst).join("content.json")).unwrap();
        let content: Value = serde_json::from_slice(&content).unwrap();
        let keys: Vec<_> = content.as_object().unwrap().keys().collect();
        assert_eq!(keys, ["files", "schema"]);
    }
}

/// What a newer Shard adds to the record stays.
#[tokio::test]
async fn the_record_keeps_what_it_does_not_know() {
    let usual = Usual::new().await;
    let (world, inst) = (&usual.world, &usual.inst);
    let path = world.dir(inst).join(RECORD_FILE);
    let mut record: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    record["future"] = json!({"x": 1});
    std::fs::write(&path, record.to_string()).unwrap();
    let plan = world.plan(inst).await;
    world.apply(&plan).await;
    let record: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    assert_eq!(record["future"], json!({"x": 1}));
}

// ---- The mods of the person ----

/// Those that no site lists as installed: first by their hash, and then by what the jar says.
#[tokio::test]
async fn a_mod_put_by_hand_is_looked_up_and_then_read() {
    let world = World::new().await;
    let inst = instance(&world.env, OLD, LoaderKind::Fabric).await;
    let known = world.a_mod("known", &[OLD, NEW]);
    world.drop_in(&inst, "mods/copiado.jar", &known[0].data);
    for (id, needs) in [
        ("fits", &[("minecraft", ">=1.21")][..]),
        ("only-old", &[("minecraft", "1.21.1")]),
        ("silent", &[]),
    ] {
        world.drop_in(&inst, &format!("mods/{id}.jar"), &jar(id, "1.0.0", needs));
    }
    let plan = world.plan(&inst).await;
    assert_eq!(item(&plan, "known").action, UpgradeAction::Update);
    assert_eq!(item(&plan, "fits").action, UpgradeAction::Keep);
    assert_eq!(missing(&plan), ["only-old", "silent"]);
    let UpgradeReason::OtherMinecraft { asks } = item(&plan, "only-old").reason.clone().unwrap()
    else {
        panic!("{:?}", item(&plan, "only-old"));
    };
    assert!(asks.contains(OLD), "{asks}");
    let silent = item(&plan, "silent").reason.clone();
    assert_eq!(silent, Some(UpgradeReason::UndeclaredMinecraft));

    // Without having said that they can be turned off, nothing changes.
    let before = world.tree(&inst);
    let e = world.env.content.apply_upgrade(&plan, false, None).await;
    let e = e.unwrap_err().to_string();
    assert!(e.contains("only-old, silent"), "{e}");
    assert_eq!(world.tree(&inst), before);
    world.apply(&plan).await;
    assert_eq!(
        world.mods(&inst),
        [
            "fits.jar",
            "known-2-1.21.4.jar",
            "only-old.jar.disabled",
            "silent.jar.disabled"
        ]
    );
}

/// A beta does not replace a release, and it is said that there is one.
#[tokio::test]
async fn a_beta_is_not_a_version_for_who_has_a_release() {
    let world = World::new().await;
    let inst = instance(&world.env, OLD, LoaderKind::Fabric).await;
    let releases = world.a_mod("zoom", &[OLD, NEW]);
    world.site.change(&releases[1].id, |r| r.channel = "beta");
    world.add(&inst, &releases[0]).await;
    let plan = world.plan(&inst).await;
    assert_eq!(item(&plan, "zoom").reason, Some(UpgradeReason::OnlyBeta));
}

/// What the person turned off stays off, with or without a version, and it does not count as missing.
#[tokio::test]
async fn what_is_turned_off_stays_off() {
    let world = World::new().await;
    let inst = instance(&world.env, OLD, LoaderKind::Fabric).await;
    let (zoom, laggard) = (
        world.a_mod("zoom", &[OLD, NEW]),
        world.a_mod("laggard", &[OLD]),
    );
    for r in [&zoom[0], &laggard[0]] {
        world.add(&inst, r).await;
        let content = &world.env.content;
        content.set_enabled(&inst.id, &r.file, false).await.unwrap();
    }
    let plan = world.plan(&inst).await;
    assert!(missing(&plan).is_empty());
    world.apply(&plan).await;
    let expected = [
        "laggard-1-1.21.1.jar.disabled",
        "zoom-2-1.21.4.jar.disabled",
    ];
    assert_eq!(world.mods(&inst), expected);
    let record = UpgradeRecord::load(&world.dir(&inst)).await;
    assert!(record.turned_off.is_empty(), "{:?}", record.turned_off);
}

/// The new version of a mod needs another one: it comes too.
#[tokio::test]
async fn a_new_dependency_is_brought() {
    let world = World::new().await;
    let inst = instance(&world.env, OLD, LoaderKind::Fabric).await;
    world.a_mod("library", &[NEW]);
    let old = world
        .site
        .publish("mod", "zoom", OLD, jar_for("zoom", "1.0.0", OLD));
    let needs = [("minecraft", NEW), ("library", "*")];
    let new = world
        .site
        .publish("mod", "zoom", NEW, jar("zoom", "2.0.0", &needs));
    world.site.needs(&new, "library");
    world.add(&inst, &old).await;
    let plan = world.plan(&inst).await;
    let name = "zoom".to_owned();
    let library = item(&plan, "library");
    assert_eq!(library.action, UpgradeAction::Add);
    assert_eq!(library.reason, Some(UpgradeReason::DependencyOf { name }));
    world.apply(&plan).await;
    assert_eq!(
        world.mods(&inst),
        ["library-1-1.21.4.jar", "zoom-2-1.21.4.jar"]
    );
}

/// A mod that needs one that is left off would not open: the plan says it before.
#[tokio::test]
async fn a_mod_that_needs_one_without_a_version_is_said_before() {
    let world = World::new().await;
    let inst = instance(&world.env, OLD, LoaderKind::Fabric).await;
    let library = world.a_mod("library", &[OLD]);
    let of = |mc: &'static str, version: &str| {
        let data = jar("zoom", version, &[("minecraft", mc), ("library", "*")]);
        let release = world.site.publish("mod", "zoom", mc, data);
        world.site.needs(&release, "library");
        release
    };
    let (old, _) = (of(OLD, "1.0.0"), of(NEW, "2.0.0"));
    world.add(&inst, &library[0]).await;
    world.add(&inst, &old).await;
    let plan = world.plan(&inst).await;
    assert_eq!(missing(&plan), ["library", "zoom"]);
    let name = "library".to_owned();
    assert_eq!(
        item(&plan, "zoom").reason,
        Some(UpgradeReason::Needs { name })
    );
    world.apply(&plan).await;
    assert_eq!(
        world.mods(&inst),
        [
            "library-1-1.21.1.jar.disabled",
            "zoom-1-1.21.1.jar.disabled"
        ]
    );
}

/// A mod of the person that asks for a newer loader than the pack's gets the latest one.
#[tokio::test]
async fn the_loader_goes_up_if_a_mod_of_the_person_needs_it() {
    let world = World::new().await;
    let sodium = world.a_mod("sodium", &[OLD, NEW]);
    let old = world
        .site
        .publish("mod", "zoom", OLD, jar_for("zoom", "1.0.0", OLD));
    let needs = [("minecraft", NEW), ("fabricloader", ">=0.16.9")];
    world
        .site
        .publish("mod", "zoom", NEW, jar("zoom", "2.0.0", &needs));
    let pack = world.pack(OLD, &[&sodium[0]], &[]);
    let inst = world.install_pack(&pack).await;
    world.add(&inst, &old).await;
    let new_pack = world.pack(NEW, &[&sodium[1]], &[]);
    // This one asks for the loader that the instance already has.
    let index = json!({
        "formatVersion": 1, "game": "minecraft", "versionId": "2", "name": "Muy Rapido",
        "files": [mr_file(&format!("mods/{}", sodium[1].file),
                          &format!("{}/files/{}", world.site.uri, sodium[1].file),
                          &sodium[1].data, None)],
        "dependencies": {"minecraft": NEW, "fabric-loader": "0.16.5"},
    });
    let data = zip_bytes(&[("modrinth.index.json", index.to_string().as_bytes())]);
    world.site.change(&new_pack.id, |r| r.data = data.clone());
    let plan = world.plan(&inst).await;
    assert!(missing(&plan).is_empty(), "{:#?}", plan.items);
    assert_eq!(plan.to.loader_version.as_deref(), Some("0.16.9"));
}

// ---- Settings, resource packs and shaders ----

/// Three ways: what the person changed stays, what nobody touched changes, and what is theirs is not
/// even looked at.
#[tokio::test]
async fn the_settings_of_the_person_stay_and_the_others_change() {
    let usual = Usual::new().await;
    let (world, inst) = (&usual.world, &usual.inst);
    usual.play();
    let plan = world.plan(inst).await;
    assert_eq!(plan.settings.kept, ["config/b.txt", "options.txt"]);
    let counts = (
        plan.settings.updated,
        plan.settings.added,
        plan.settings.removed,
    );
    assert_eq!(counts, (1, 1, 1));
    world.apply(&plan).await;
    for (path, text) in [
        ("config/a.txt", Some("a nueva")),
        ("config/b.txt", Some("b a mi gusto")),
        ("config/new/c.txt", Some("c nueva")),
        ("config/old.txt", None),
        ("config/mine.txt", Some("de un mod aparte")),
        ("options.txt", Some("fov:110")),
        ("servers.dat", Some("mis servidores")),
        ("saves/Mundo/level.dat", Some("mundo")),
        ("saves/Mundo/datapacks/x.zip", Some("paquete de datos")),
        ("screenshots/1.png", Some("captura")),
    ] {
        assert_eq!(world.text(inst, path).as_deref(), text, "{path}");
    }
}

/// A setting that the person deleted does not come back, and one they created is not overwritten.
#[tokio::test]
async fn a_deleted_setting_does_not_come_back() {
    let usual = Usual::new().await;
    let (world, inst) = (&usual.world, &usual.inst);
    std::fs::remove_file(game_dir(&world.env, inst).join("config/a.txt")).unwrap();
    world.drop_in(inst, "config/new/c.txt", b"c a mi gusto");
    let plan = world.plan(inst).await;
    world.apply(&plan).await;
    assert_eq!(world.text(inst, "config/a.txt"), None);
    let mine = world.text(inst, "config/new/c.txt");
    assert_eq!(mine.as_deref(), Some("c a mi gusto"));
}

/// Resource packs and shaders go to their new version, and the game keeps using them; without one
/// they stay as they are and nothing is missing.
#[tokio::test]
async fn resource_packs_and_shaders_never_stop_the_upgrade() {
    let world = World::new().await;
    let inst = instance(&world.env, OLD, LoaderKind::Fabric).await;
    for (kind, folder) in [("resourcepack", "resourcepacks"), ("shader", "shaderpacks")] {
        for (project, mcs) in [("ready", &[OLD, NEW][..]), ("alone", &[OLD])] {
            let project = format!("{project}-{kind}");
            let mut all = mcs.iter().map(|mc| {
                let data = format!("{project} {mc}").into_bytes();
                world.site.publish(kind, &project, mc, data)
            });
            let first = all.next().unwrap();
            all.for_each(drop);
            world.drop_in(&inst, &format!("{folder}/{}", first.file), &first.data);
        }
    }
    let shader = "ready-shader-1-1.21.1.zip";
    let options = r#"resourcePacks:["vanilla","file/ready-resourcepack-1-1.21.1.zip"]"#;
    world.drop_in(&inst, "options.txt", options.as_bytes());
    let iris = format!("shaderPack={shader}\n");
    world.drop_in(&inst, "config/iris.properties", iris.as_bytes());
    let own = format!("shaderpacks/{shader}.txt");
    world.drop_in(&inst, &own, b"SOMBRAS=2");

    let plan = world.plan(&inst).await;
    assert!(missing(&plan).is_empty());
    world.apply(&plan).await;
    let game = game_dir(&world.env, &inst);
    assert_eq!(
        names(&game.join("resourcepacks")),
        [
            "alone-resourcepack-1-1.21.1.zip",
            "ready-resourcepack-2-1.21.4.zip"
        ]
    );
    assert_eq!(
        names(&game.join("shaderpacks")),
        [
            "alone-shader-1-1.21.1.zip",
            "ready-shader-2-1.21.4.zip",
            "ready-shader-2-1.21.4.zip.txt"
        ]
    );
    let text = |path| world.text(&inst, path).unwrap();
    assert!(text("options.txt").contains("file/ready-resourcepack-2-1.21.4.zip"));
    assert!(text("config/iris.properties").contains("ready-shader-2-1.21.4.zip"));
    assert_eq!(
        text("shaderpacks/ready-shader-2-1.21.4.zip.txt"),
        "SOMBRAS=2"
    );
}

// ---- All or nothing ----

/// Shard is killed, or the disk fails, before each of the steps of the change: the instance is
/// whole, the old one or the new one, and nothing is left behind.
#[tokio::test]
async fn cut_at_any_step_the_instance_is_whole() {
    let usual = Usual::new().await;
    let (world, inst) = (&usual.world, &usual.inst);
    usual.play();
    let laggard = world.a_mod("laggard", &[OLD]);
    world.add(inst, &laggard[0]).await;
    let before = world.tree(inst);
    let plan = world.plan(inst).await;
    let content = &world.env.content;
    let dir = world.dir(inst);
    let mut undone = 0;
    for how in [How::Failed, How::Killed] {
        for step in 0.. {
            cut::after(&dir, step, how);
            let result = content.apply_upgrade(&plan, true, None).await;
            if cut::take(&dir) {
                assert!(result.is_ok(), "{result:?}");
                assert!(step > 20, "only {step} steps");
                break;
            }
            if how == How::Killed {
                assert!(result.is_err());
                assert!(dir.join(".upgrading").exists(), "step {step}");
                // Shard opens again.
                let options = Options {
                    data_dir: Some(world.env.dir.path().to_path_buf()),
                    secrets: Some(Arc::new(MemoryStore::default())),
                    offline: true,
                    ..Options::default()
                };
                let core = Core::open(options).await.unwrap();
                core.content().recover_upgrade(&inst.id).await.unwrap();
            }
            let now = world.tree(inst);
            if now["instance.json"] == before["instance.json"] {
                assert!(now == before, "step {step}");
                undone += 1;
            } else {
                // It was cut while cleaning up: everything had already changed.
                let mut new = usual.new_files();
                new.push("laggard-1-1.21.1.jar.disabled".into());
                new.sort();
                assert_eq!(world.mods(inst), new, "step {step}");
                assert!(!dir.join(".upgrading").exists());
                // Back to the start for the next step.
                put_tree(&dir, &before);
            }
            if how == How::Failed && now["instance.json"] == before["instance.json"] {
                // Of a change that did not happen, there is no backup either.
                let backups = world.env.core.list_backups(&inst.id).await.unwrap();
                assert!(backups.is_empty(), "step {step}: {backups:?}");
            }
        }
        put_tree(&dir, &before);
        for b in world.env.core.list_backups(&inst.id).await.unwrap() {
            world.env.core.delete_backup(&inst.id, &b.id).await.unwrap();
        }
    }
    assert!(undone > 40, "{undone}");
}

fn put_tree(dir: &Path, tree: &BTreeMap<String, Vec<u8>>) {
    std::fs::remove_dir_all(dir).unwrap();
    std::fs::create_dir_all(dir).unwrap();
    // In order, each folder goes before what it has.
    for (path, data) in tree {
        match path.strip_suffix('/') {
            Some(folder) => std::fs::create_dir_all(dir.join(folder)).unwrap(),
            None => std::fs::write(dir.join(path), data).unwrap(),
        }
    }
}

/// Dropped at any moment (the button to cancel), the instance is the old one or the new one.
#[tokio::test]
async fn cancelling_leaves_it_whole() {
    let usual = Usual::new().await;
    let (world, inst) = (&usual.world, &usual.inst);
    usual.play();
    let before = world.tree(inst);
    let plan = world.plan(inst).await;
    let mut cancelled = 0;
    for k in 0.. {
        let _ = std::fs::remove_dir_all(world.env.dir.path().join("cache/upgrades"));
        let apply = world.env.content.apply_upgrade(&plan, true, None);
        if let Some(done) = hasta_k_consultas(apply, k).await {
            // Without the cache, what was inside the pack is not there: another plan is needed.
            assert_eq!(done.unwrap_err().kind(), "upgrade_changed");
            break;
        }
        // What was already on its way ends by itself.
        assert!(!world.env.content.upgrade_was_done(&plan).await.unwrap());
        assert!(world.tree(inst) == before, "poll {k}");
        cancelled += 1;
    }
    // How many polls it takes depends on the machine: what ends between two of them is not waited
    // for. The first one always waits, because the downloads need this same thread.
    assert!(cancelled > 1, "{cancelled}");
    // Now with everything downloaded, until it goes through.
    let plan = world.plan(inst).await;
    for k in 0.. {
        let apply = world.env.content.apply_upgrade(&plan, true, None);
        let done = hasta_k_consultas(apply, k).await;
        let was_done = world.env.content.upgrade_was_done(&plan).await.unwrap();
        assert_eq!(was_done, world.tree(inst) != before, "poll {k}");
        if was_done {
            assert_eq!(world.mods(inst), usual.new_files());
            break;
        }
        assert!(done.is_none(), "{done:?}");
        let backups = world.env.core.list_backups(&inst.id).await.unwrap();
        assert!(backups.is_empty(), "poll {k}: {backups:?}");
    }
}

/// A download that is not what its page says, or that does not arrive: nothing changes, and there is
/// no backup left of a change that did not happen.
#[tokio::test]
async fn a_bad_download_or_no_network_changes_nothing() {
    let usual = Usual::new().await;
    let (world, inst) = (&usual.world, &usual.inst);
    usual.play();
    let before = world.tree(inst);
    let plan = world.plan(inst).await;
    let store = world.env.dir.path().join("cache/upgrades");
    let zoom = store.join(usual.zoom[1].sha1());
    for bad in [&b"otra cosa"[..], b""] {
        std::fs::remove_file(&zoom).unwrap();
        // Another file at the same address, which keeps the hash of its page; or none.
        let served = usual.zoom[1].file.clone();
        world.env.server.reset().await;
        if !bad.is_empty() {
            mount_file(&world.env.server, &served, bad).await;
        }
        let e = world.env.content.apply_upgrade(&plan, true, None).await;
        let kind = if bad.is_empty() {
            "http_status"
        } else {
            "hash_mismatch"
        };
        assert_eq!(e.unwrap_err().kind(), kind);
        assert!(world.tree(inst) == before);
        assert!(!zoom.exists());
        std::fs::write(&zoom, &usual.zoom[1].data).unwrap();
        let backups = world.env.core.list_backups(&inst.id).await.unwrap();
        assert!(backups.is_empty());
    }
    // And without a network there is no plan either.
    let e = world.env.content.plan_upgrade(&inst.id, None).await;
    assert!(e.is_err());
    assert!(world.tree(inst) == before);
}

/// Without a backup it does not go on.
#[tokio::test]
async fn without_a_backup_nothing_changes() {
    let usual = Usual::new().await;
    let (world, inst) = (&usual.world, &usual.inst);
    let before = world.tree(inst);
    let plan = world.plan(inst).await;
    // The backups cannot be written: there is a file where their folder goes.
    let backups = world.env.core.paths().backups_dir();
    let _ = std::fs::remove_dir_all(&backups);
    std::fs::write(&backups, b"").unwrap();
    let e = world.env.content.apply_upgrade(&plan, true, None).await;
    assert_eq!(e.unwrap_err().kind(), "io");
    assert!(world.tree(inst) == before);
}

#[tokio::test]
async fn with_the_game_open_it_does_not_begin() {
    let usual = Usual::new().await;
    let (world, inst) = (&usual.world, &usual.inst);
    let before = world.tree(inst);
    let plan = world.plan(inst).await;
    world.env.core.inner.games.lock().await.insert(
        1,
        crate::launch::GameInfo {
            game_id: 1,
            instance_id: inst.id.clone(),
            pid: None,
            started_at: 0,
        },
    );
    let e = world.env.content.apply_upgrade(&plan, true, None).await;
    assert_eq!(e.unwrap_err().kind(), "instance_running");
    assert!(world.tree(inst) == before);
}

/// What is applied is what was shown: if the instance changed since then, another plan is needed.
#[tokio::test]
async fn a_plan_of_before_a_change_is_not_applied() {
    let usual = Usual::new().await;
    let (world, inst) = (&usual.world, &usual.inst);
    for (path, data) in [
        ("mods/otro.jar", jar("otro", "1.0.0", &[])),
        ("config/a.txt", b"a a mi gusto".to_vec()),
        ("config/new/c.txt", b"c a mi gusto".to_vec()),
    ] {
        let plan = world.plan(inst).await;
        world.drop_in(inst, path, &data);
        let before = world.tree(inst);
        let e = world.env.content.apply_upgrade(&plan, true, None).await;
        assert_eq!(e.unwrap_err().kind(), "upgrade_changed", "{path}");
        assert!(world.tree(inst) == before);
        assert_ne!(world.plan(inst).await.id, plan.id);
    }
    // The same plan has the same id.
    let (one, two) = (world.plan(inst).await, world.plan(inst).await);
    assert_eq!(one.id, two.id);
    world.apply(&one).await;
}

// ---- Where it does not apply ----

#[tokio::test]
async fn an_older_minecraft_is_not_an_upgrade() {
    let usual = Usual::new().await;
    let (world, inst) = (&usual.world, &usual.inst);
    let plan = world
        .env
        .content
        .plan_upgrade(&inst.id, Some("1.20.1"))
        .await;
    assert_eq!(plan.unwrap_err().kind(), "invalid_input");
}

#[tokio::test]
async fn vanilla_has_nothing_to_upgrade() {
    let world = World::new().await;
    let inst = instance(&world.env, OLD, LoaderKind::Vanilla).await;
    let content = &world.env.content;
    assert_eq!(content.upgrade_available(&inst.id).await.unwrap(), None);
    let plan = content.plan_upgrade(&inst.id, None).await;
    assert_eq!(plan.unwrap_err().kind(), "invalid_input");
}

/// Its files are also those of another program: they are not changed from here.
#[cfg(unix)]
#[tokio::test]
async fn linked_folders_are_left_alone() {
    let usual = Usual::new().await;
    let (world, inst) = (&usual.world, &usual.inst);
    let game = game_dir(&world.env, inst);
    let elsewhere = tempfile::tempdir().unwrap();
    std::os::unix::fs::symlink(elsewhere.path(), game.join("shaderpacks")).unwrap();
    std::fs::write(elsewhere.path().join("x.zip"), b"x").unwrap();
    let plan = world.plan(inst).await;
    assert!(!plan.items.iter().any(|i| i.file == "x.zip"));

    std::fs::rename(game.join("mods"), elsewhere.path().join("mods")).unwrap();
    std::os::unix::fs::symlink(elsewhere.path().join("mods"), game.join("mods")).unwrap();
    let plan = world.env.content.plan_upgrade(&inst.id, None).await;
    assert_eq!(plan.unwrap_err().kind(), "invalid_input");
}

/// The new files do not fit, before there is a backup.
#[cfg(unix)]
#[tokio::test]
async fn a_disk_that_takes_no_more_files_changes_nothing() {
    use std::os::unix::fs::PermissionsExt;
    let usual = Usual::new().await;
    let (world, inst) = (&usual.world, &usual.inst);
    let plan = world.plan(inst).await;
    let before = world.tree(inst);
    let mode = |m| std::fs::set_permissions(world.dir(inst), PermissionsExt::from_mode(m)).unwrap();
    mode(0o555);
    let e = world.env.content.apply_upgrade(&plan, true, None).await;
    mode(0o755);
    assert_eq!(e.unwrap_err().kind(), "io");
    assert!(world.tree(inst) == before);
    let backups = world.env.core.list_backups(&inst.id).await.unwrap();
    assert!(backups.is_empty(), "{backups:?}");
}

/// A copy of the instance also knows its pack.
#[tokio::test]
async fn a_duplicate_is_upgraded_like_the_original() {
    let usual = Usual::new().await;
    let (world, inst) = (&usual.world, &usual.inst);
    let copy = (world.env.core)
        .duplicate_instance(&inst.id, None)
        .await
        .unwrap();
    let (one, two) = (world.plan(inst).await, world.plan(&copy).await);
    assert_eq!(one.items, two.items);
    assert!(!two.pack.as_ref().unwrap().detected);
    world.apply(&two).await;
    assert_eq!(world.mods(&copy), usual.new_files());
    assert_ne!(world.mods(inst), usual.new_files(), "only the copy");
}
