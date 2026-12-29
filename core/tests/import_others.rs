//! Importers for `.minecraft` and other launchers against fake trees.
//! A real launcher is never touched.

mod comun;

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use comun::write;
use lcore::import::atlauncher::inspect_atlauncher;
use lcore::import::curseforge::inspect_curseforge;
use lcore::import::minecraft::infer_game;
use lcore::import::modrinth::inspect_modrinth_app;
use lcore::import::{
    DotMinecraftImport, PrismImport, Section, inspect_dot_minecraft, inspect_prism,
};
use lcore::instance::{GameVersion, LoaderKind};
use lcore::{Core, Options};
use serde_json::{Value, json};

const SENTINEL: &str = "SENTINEL_TOKEN_DO_NOT_COPY";

struct Env {
    _tmp: tempfile::TempDir,
    src: PathBuf,
    data: PathBuf,
    core: Core,
}

/// A file with secrets that nobody should open: on Unix, without read permissions
/// (if anything opened it, the import would fail).
fn secret(path: impl AsRef<Path>) {
    let path = path.as_ref();
    write(path, format!("{{\"accessToken\":\"{SENTINEL}\"}}"));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o000)).unwrap();
    }
}

async fn env(build: impl FnOnce(&Path)) -> Env {
    let tmp = tempfile::tempdir().unwrap();
    let src = tmp.path().join("origen");
    let data = tmp.path().join("data");
    build(&src);
    let core = Core::open(Options {
        data_dir: Some(data.clone()),
        offline: true,
        ..Options::default()
    })
    .await
    .unwrap();
    Env {
        _tmp: tmp,
        src,
        data,
        core,
    }
}

/// All files under `root`, relative.
fn tree(root: &Path) -> BTreeSet<String> {
    fn walk(dir: &Path, root: &Path, out: &mut BTreeSet<String>) {
        let Ok(rd) = fs::read_dir(dir) else { return };
        for e in rd.flatten() {
            let p = e.path();
            if e.file_type().unwrap().is_dir() {
                walk(&p, root, out);
            } else {
                // With `/` on Windows too, like the expected paths.
                let rel = p.strip_prefix(root).unwrap().components();
                let rel: Vec<_> = rel.map(|c| c.as_os_str().to_string_lossy()).collect();
                out.insert(rel.join("/"));
            }
        }
    }
    let mut out = BTreeSet::new();
    walk(root, root, &mut out);
    out
}

/// No file under `root` contains the sentinel.
fn assert_no_sentinel(root: &Path) {
    for rel in tree(root) {
        let bytes = fs::read(root.join(&rel)).unwrap();
        assert!(
            !String::from_utf8_lossy(&bytes).contains(SENTINEL),
            "{rel} contiene el centinela"
        );
    }
}

// ---------------------------------------------------------------------------
// .minecraft
// ---------------------------------------------------------------------------

fn version_json(root: &Path, id: &str, inherits: Option<&str>) {
    let mut v = json!({"id": id, "type": "release", "mainClass": "x"});
    if let Some(parent) = inherits {
        v["inheritsFrom"] = json!(parent);
    }
    write(root.join(format!("versions/{id}/{id}.json")), v.to_string());
}

fn build_dot_minecraft(root: &Path) {
    version_json(root, "1.20.1", None);
    version_json(root, "fabric-loader-0.15.11-1.20.1", Some("1.20.1"));
    version_json(root, "quilt-loader-0.26.0-1.20.1", Some("1.20.1"));
    version_json(root, "1.20.1-forge-47.2.0", Some("1.20.1"));
    version_json(root, "neoforge-21.1.77", Some("1.21.1"));
    version_json(root, "OptiFine_1.20.1_HD_U_I6", Some("1.20.1"));
    write(
        root.join("versions/OptiFine_1.20.1_HD_U_I6/OptiFine_1.20.1_HD_U_I6.jar"),
        b"jar",
    );
    fs::create_dir_all(root.join("versions/vacia")).unwrap(); // no JSON

    write(
        root.join("launcher_profiles.json"),
        json!({
            "profiles": {
                "p1": {"name": "Vanilla", "lastVersionId": "1.20.1", "type": "custom",
                       "lastUsed": "2024-01-01T00:00:00.000Z"},
                "p2": {"name": "Con Fabric", "lastVersionId": "fabric-loader-0.15.11-1.20.1",
                       "gameDir": "/otra/parte", "type": "custom",
                       "lastUsed": "2024-06-01T00:00:00.000Z"},
                "p3": {"lastVersionId": "latest-release", "type": "latest-release",
                       "lastUsed": "2025-01-01T00:00:00.000Z"}
            },
            "authenticationDatabase": {"abc": {"accessToken": SENTINEL, "profiles": {}}},
            "clientToken": SENTINEL,
            "settings": {}
        })
        .to_string(),
    );
    // Official launcher accounts: they must not be opened.
    secret(root.join("launcher_accounts.json"));
    secret(root.join("launcher_accounts_microsoft_store.json"));
    secret(root.join("launcher_msa_credentials.bin"));
    secret(root.join("launcher_msa_credentials_microsoft_store.bin"));

    write(root.join("saves/Mundo1/level.dat"), b"level-1");
    write(root.join("saves/Mundo1/region/r.0.0.mca"), vec![7u8; 100]);
    write(root.join("saves/Mundo2/level.dat"), b"level-2");
    fs::create_dir_all(root.join("saves/Vacio/data")).unwrap();
    write(root.join("mods/a.jar"), b"mod-a");
    write(root.join("mods/b.jar"), b"mod-b");
    write(root.join("config/sodium.json"), b"{}");
    write(root.join("resourcepacks/pack.zip"), b"zip");
    write(root.join("shaderpacks/shader.zip"), b"zip");
    write(root.join("screenshots/2024-01-01.png"), b"png");
    write(root.join("options.txt"), b"fov:90\n");
    write(root.join("servers.dat"), b"nbt");
    // Outside the sections: it is not copied.
    write(root.join("logs/latest.log"), b"log");
    write(root.join("usercache.json"), format!("[\"{SENTINEL}\"]"));
    write(root.join("versions/1.20.1/1.20.1.jar"), b"vanilla-jar");
}

#[test]
fn deduce_version_y_loader() {
    let g = |id, inherits| infer_game(id, inherits);
    let game = |mc: &str, loader, v: Option<&str>| GameVersion {
        mc: mc.into(),
        loader,
        loader_version: v.map(Into::into),
        extra: Default::default(),
    };
    use LoaderKind::*;
    assert_eq!(g("1.20.1", None), game("1.20.1", Vanilla, None));
    assert_eq!(g("24w14a", None), game("24w14a", Vanilla, None));
    assert_eq!(
        g("fabric-loader-0.15.11-1.20.1", None),
        game("1.20.1", Fabric, Some("0.15.11"))
    );
    assert_eq!(
        g("fabric-loader-0.16.0-1.21.1", Some("1.21.1")),
        game("1.21.1", Fabric, Some("0.16.0"))
    );
    assert_eq!(
        g("quilt-loader-0.26.0-1.20.1", None),
        game("1.20.1", Quilt, Some("0.26.0"))
    );
    assert_eq!(
        g("1.20.1-forge-47.2.0", None),
        game("1.20.1", Forge, Some("47.2.0"))
    );
    assert_eq!(
        g("1.12.2-forge1.12.2-14.23.5.2860", None),
        game("1.12.2", Forge, Some("14.23.5.2860"))
    );
    assert_eq!(
        g("neoforge-21.1.77", None),
        game("1.21.1", NeoForge, Some("21.1.77"))
    );
    assert_eq!(
        g("neoforge-21.0.5-beta", None),
        game("1.21", NeoForge, Some("21.0.5-beta"))
    );
    assert_eq!(
        g("neoforge-47.1.106", Some("1.20.1")),
        game("1.20.1", NeoForge, Some("47.1.106"))
    );
    // No way to know the Minecraft version: it stays as a custom version.
    assert_eq!(
        g("neoforge-99.9.9", None),
        game("neoforge-99.9.9", Custom, Some("neoforge-99.9.9"))
    );
    assert_eq!(
        g("OptiFine_1.20.1_HD_U_I6", Some("1.20.1")),
        game("1.20.1", Custom, Some("OptiFine_1.20.1_HD_U_I6"))
    );
}

#[tokio::test]
async fn inspecciona_dot_minecraft() {
    let e = env(build_dot_minecraft).await;
    let info = inspect_dot_minecraft(&e.src).await.unwrap();

    let ids: Vec<_> = info.versions.iter().map(|v| v.id.as_str()).collect();
    assert_eq!(
        ids,
        [
            "1.20.1",
            "1.20.1-forge-47.2.0",
            "OptiFine_1.20.1_HD_U_I6",
            "fabric-loader-0.15.11-1.20.1",
            "neoforge-21.1.77",
            "quilt-loader-0.26.0-1.20.1"
        ]
    );
    let fabric = info
        .versions
        .iter()
        .find(|v| v.id.starts_with("fabric"))
        .unwrap();
    assert_eq!(fabric.game.loader, LoaderKind::Fabric);
    assert_eq!(fabric.inherits_from.as_deref(), Some("1.20.1"));

    assert_eq!(info.profiles.len(), 3);
    let p2 = info.profiles.iter().find(|p| p.id == "p2").unwrap();
    assert_eq!(p2.name, "Con Fabric");
    assert_eq!(p2.game_dir.as_deref(), Some(Path::new("/otra/parte")));
    assert_eq!(
        info.profiles.iter().find(|p| p.id == "p3").unwrap().name,
        "p3"
    );

    let section = |s: Section| info.sections.iter().find(|i| i.section == s).unwrap();
    assert_eq!(
        (section(Section::Saves).files, section(Section::Saves).bytes),
        (3, 7 + 100 + 7)
    );
    assert_eq!(section(Section::Mods).files, 2);
    assert!(section(Section::Options).present);
    assert!(info.sections.iter().all(|s| s.present));

    // The output carries nothing from the accounts.
    let dump = serde_json::to_string(&info).unwrap();
    assert!(!dump.contains(SENTINEL));

    // Any folder is not a .minecraft.
    let vacio = e.src.parent().unwrap().join("vacio");
    fs::create_dir_all(&vacio).unwrap();
    assert!(inspect_dot_minecraft(&vacio).await.is_err());
    assert!(
        inspect_dot_minecraft(&e.src.join("no-existe"))
            .await
            .is_err()
    );
}

#[tokio::test]
async fn simulacion_no_escribe() {
    let e = env(build_dot_minecraft).await;
    let report = e
        .core
        .import_dot_minecraft(&DotMinecraftImport {
            dry_run: true,
            ..DotMinecraftImport::new(&e.src)
        })
        .await
        .unwrap();
    assert!(report.imported.is_none());
    assert_eq!(report.plan.new_id, "minecraft-1-20-1");
    assert!(report.plan.files > 10 && report.plan.bytes > 100);
    assert!(!e.data.join("instances").exists());
    assert!(e.core.list_instances().await.unwrap().is_empty());
}

#[tokio::test]
async fn importa_todo_y_no_toca_cuentas() {
    let e = env(build_dot_minecraft).await;
    let report = e
        .core
        .import_dot_minecraft(&DotMinecraftImport {
            name: Some("Mi mundo".into()),
            ..DotMinecraftImport::new(&e.src)
        })
        .await
        .unwrap();
    let id = report.imported.clone().unwrap();
    assert_eq!(id, "mi-mundo");
    // The most recently used profile with an installed version is p2 (Fabric).
    assert_eq!(report.plan.game.loader, LoaderKind::Fabric);
    assert_eq!(report.plan.game.mc, "1.20.1");
    assert_eq!(report.plan.game.loader_version.as_deref(), Some("0.15.11"));
    assert!(!report.plan.copies_version_dir);

    let inst = e.core.get_instance(&id).await.unwrap();
    assert_eq!(inst.name, "Mi mundo");
    assert_eq!(inst.game, report.plan.game);
    let from = inst.imported_from.unwrap();
    assert_eq!(from.kind, "dot-minecraft");
    assert_eq!(
        from.original_id,
        fs::canonicalize(&e.src).unwrap().display().to_string()
    );

    let game = e.core.instance_game_dir(&id).unwrap();
    let copied = tree(&game);
    let expected: BTreeSet<String> = [
        "saves/Mundo1/level.dat",
        "saves/Mundo1/region/r.0.0.mca",
        "saves/Mundo2/level.dat",
        "mods/a.jar",
        "mods/b.jar",
        "config/sodium.json",
        "resourcepacks/pack.zip",
        "shaderpacks/shader.zip",
        "screenshots/2024-01-01.png",
        "options.txt",
        "servers.dat",
    ]
    .into_iter()
    .map(String::from)
    .collect();
    assert_eq!(copied, expected);
    assert!(game.join("saves/Vacio/data").is_dir()); // empty folders included
    assert_eq!(fs::read(game.join("mods/a.jar")).unwrap(), b"mod-a");
    assert_eq!(report.copied_files, 11);

    // It is a copy: the source stays the same.
    assert!(e.src.join("mods/a.jar").exists());
    assert_ne!(
        fs::canonicalize(game.join("mods/a.jar")).unwrap(),
        fs::canonicalize(e.src.join("mods/a.jar")).unwrap()
    );

    // Nothing from the accounts or from launcher_profiles.json reaches the destination.
    assert_no_sentinel(&e.data);
    assert!(!serde_json::to_string(&report).unwrap().contains(SENTINEL));
    for name in [
        "launcher_accounts.json",
        "launcher_accounts_microsoft_store.json",
        "launcher_msa_credentials.bin",
        "launcher_profiles.json",
        "usercache.json",
    ] {
        assert!(
            !tree(&e.data).iter().any(|f| f.ends_with(name)),
            "{name} copiado"
        );
    }
}

/// A profile with its own game folder (`gameDir`) keeps its worlds, mods and options there:
/// they are copied from it, the versions still come from `.minecraft`. If the folder is gone,
/// a notice says so and `.minecraft` is used.
#[tokio::test]
async fn el_perfil_con_su_game_dir_copia_de_alli() {
    let e = env(build_dot_minecraft).await;
    let modded = e.src.parent().unwrap().join("mc modded");
    write(modded.join("saves/Isla/level.dat"), b"isla");
    write(modded.join("mods/create.jar"), b"create");
    write(modded.join("options.txt"), b"fov:110\n");
    let mut profiles: Value =
        serde_json::from_slice(&fs::read(e.src.join("launcher_profiles.json")).unwrap()).unwrap();
    profiles["profiles"]["p4"] = json!({
        "name": "Modded", "lastVersionId": "1.20.1-forge-47.2.0",
        "gameDir": modded.display().to_string(), "type": "custom",
        "lastUsed": "2025-06-01T00:00:00.000Z"
    });
    write(e.src.join("launcher_profiles.json"), profiles.to_string());

    let report = e
        .core
        .import_dot_minecraft(&DotMinecraftImport::new(&e.src))
        .await
        .unwrap();
    assert_eq!(report.plan.game.loader, LoaderKind::Forge);
    assert_eq!(
        report.plan.game_dir.as_deref(),
        Some(fs::canonicalize(&modded).unwrap().as_path())
    );
    let id = report.imported.unwrap();
    let copied = tree(&e.core.instance_game_dir(&id).unwrap());
    let expected: BTreeSet<String> = ["saves/Isla/level.dat", "mods/create.jar", "options.txt"]
        .into_iter()
        .map(String::from)
        .collect();
    assert_eq!(copied, expected);

    // «Con Fabric» points to a folder that does not exist: notice and `.minecraft`.
    let plan = e
        .core
        .import_dot_minecraft(&DotMinecraftImport {
            mc_version: Some("Con Fabric".into()),
            dry_run: true,
            ..DotMinecraftImport::new(&e.src)
        })
        .await
        .unwrap()
        .plan;
    assert_eq!(plan.game_dir, None);
    assert!(
        plan.warnings
            .iter()
            .any(|w| w.kind == "profile_game_dir_missing" && w.params["profile"] == "Con Fabric"),
        "{:?}",
        plan.warnings
    );
    let mods = plan
        .sections
        .iter()
        .find(|s| s.section == Section::Mods)
        .unwrap();
    assert_eq!(mods.files, 2, "los mods de .minecraft");
}

/// TLauncher and SKlauncher keep the game in the same `.minecraft`: it is imported the same
/// way, the plan says whose folder it is, and the launcher's accounts and own files are
/// neither opened nor copied.
#[tokio::test]
async fn tlauncher_y_sklauncher_sin_sus_cuentas() {
    let casos: [(&[&str], &str); 2] = [
        (
            &[
                "TlauncherProfiles.json",
                "tlauncher_libraries/tl-lib.jar",
                "tlLoader/tl-loader.json",
            ],
            "tlauncher",
        ),
        (
            &["sklauncher/sk-accounts.json", "sklauncher/sk-settings.json"],
            "sklauncher",
        ),
    ];
    for (marcas, launcher) in casos {
        let e = env(|root| {
            build_dot_minecraft(root);
            for m in marcas {
                secret(root.join(m));
            }
        })
        .await;
        let report = e
            .core
            .import_dot_minecraft(&DotMinecraftImport::new(&e.src))
            .await
            .unwrap();
        assert_eq!(
            serde_json::to_value(&report.plan).unwrap()["launcher"],
            launcher
        );
        let game = e.core.instance_game_dir(&report.imported.unwrap()).unwrap();
        assert!(game.join("saves/Mundo1/level.dat").is_file());
        assert_no_sentinel(&e.data);
        let copiado = tree(&e.data);
        for m in marcas {
            let nombre = m.rsplit('/').next().unwrap();
            assert!(!copiado.iter().any(|f| f.ends_with(nombre)), "{m} copiado");
        }
    }
}

#[tokio::test]
async fn secciones_version_y_loader_a_medida() {
    let e = env(build_dot_minecraft).await;
    let report = e
        .core
        .import_dot_minecraft(&DotMinecraftImport {
            mc_version: Some("1.20.1-forge-47.2.0".into()),
            sections: vec![Section::Saves, Section::Options, Section::Saves],
            ..DotMinecraftImport::new(&e.src)
        })
        .await
        .unwrap();
    let id = report.imported.unwrap();
    assert_eq!(report.plan.name, "Minecraft 1.20.1");
    assert_eq!(report.plan.game.loader, LoaderKind::Forge);
    assert_eq!(report.plan.game.loader_version.as_deref(), Some("47.2.0"));
    let copied = tree(&e.core.instance_game_dir(&id).unwrap());
    assert!(
        copied
            .iter()
            .all(|f| f.starts_with("saves/") || f == "options.txt")
    );
    assert!(copied.contains("options.txt") && copied.contains("saves/Mundo2/level.dat"));

    // Minecraft version written by hand + forced loader; also by profile name.
    let report = e
        .core
        .import_dot_minecraft(&DotMinecraftImport {
            name: Some("Otra".into()),
            mc_version: Some("1.19.4".into()),
            loader: Some(LoaderKind::Quilt),
            sections: vec![Section::Mods],
            ..DotMinecraftImport::new(&e.src)
        })
        .await
        .unwrap();
    assert_eq!(report.plan.game.mc, "1.19.4");
    assert_eq!(report.plan.game.loader, LoaderKind::Quilt);
    assert_eq!(report.plan.game.loader_version, None);

    let report = e
        .core
        .import_dot_minecraft(&DotMinecraftImport {
            name: Some("Por perfil".into()),
            mc_version: Some("Vanilla".into()),
            sections: vec![Section::Screenshots],
            dry_run: true,
            ..DotMinecraftImport::new(&e.src)
        })
        .await
        .unwrap();
    assert_eq!(report.plan.game.loader, LoaderKind::Vanilla);
    assert_eq!(report.plan.game.mc, "1.20.1");

    // Asking for a section that does not exist warns.
    fs::remove_dir_all(e.src.join("shaderpacks")).unwrap();
    let report = e
        .core
        .import_dot_minecraft(&DotMinecraftImport {
            sections: vec![Section::ShaderPacks],
            dry_run: true,
            ..DotMinecraftImport::new(&e.src)
        })
        .await
        .unwrap();
    assert!(
        report
            .plan
            .warnings
            .iter()
            .any(|w| w.kind == "section_missing" && w.params["section"] == "shaderpacks")
    );
    assert_eq!(report.plan.files, 0);
}

#[tokio::test]
async fn version_propia_se_copia_a_versions() {
    let e = env(build_dot_minecraft).await;
    let report = e
        .core
        .import_dot_minecraft(&DotMinecraftImport {
            mc_version: Some("OptiFine_1.20.1_HD_U_I6".into()),
            sections: vec![Section::Options],
            ..DotMinecraftImport::new(&e.src)
        })
        .await
        .unwrap();
    assert!(report.plan.copies_version_dir);
    assert_eq!(report.plan.game.loader, LoaderKind::Custom);
    let dir = e.data.join("versions/OptiFine_1.20.1_HD_U_I6");
    assert!(dir.join("OptiFine_1.20.1_HD_U_I6.json").is_file());
    assert_eq!(
        fs::read(dir.join("OptiFine_1.20.1_HD_U_I6.jar")).unwrap(),
        b"jar"
    );
}

#[tokio::test]
async fn sin_perfiles_usa_la_version_mas_nueva_y_rechaza_solapes() {
    let e = env(|root| {
        version_json(root, "1.19.2", None);
        write(root.join("mods/a.jar"), b"x");
    })
    .await;
    let report = e
        .core
        .import_dot_minecraft(&DotMinecraftImport::new(&e.src))
        .await
        .unwrap();
    assert_eq!(report.plan.game.mc, "1.19.2");

    // Without versions or profiles the version must be given.
    let e2 = env(|root| write(root.join("mods/a.jar"), b"x")).await;
    let err = e2
        .core
        .import_dot_minecraft(&DotMinecraftImport::new(&e2.src))
        .await
        .unwrap_err();
    assert!(err.to_string().contains("--version"), "{err}");

    // The source cannot contain the app's data.
    let tmp = tempfile::tempdir().unwrap();
    version_json(tmp.path(), "1.20.1", None);
    let core = Core::open(Options {
        data_dir: Some(tmp.path().join("datos")),
        offline: true,
        ..Options::default()
    })
    .await
    .unwrap();
    assert!(
        core.import_dot_minecraft(&DotMinecraftImport::new(tmp.path()))
            .await
            .is_err()
    );
}

// ---------------------------------------------------------------------------
// Prism / MultiMC
// ---------------------------------------------------------------------------

fn pack(components: &[(&str, &str)]) -> String {
    let list: Vec<_> = components
        .iter()
        .map(|(uid, v)| json!({"uid": uid, "version": v, "important": true}))
        .collect();
    json!({"components": list, "formatVersion": 1}).to_string()
}

fn build_prism(root: &Path) {
    // Prism accounts and settings: they are not opened.
    secret(root.join("accounts.json"));
    secret(root.join("prismlauncher.cfg"));
    write(root.join("instgroups.json"), b"{}");

    let a = root.join("instances/Mi Fabric");
    write(
        a.join("instance.cfg"),
        "[General]\nconfigVersion=1.2\nInstanceType=OneSix\nJavaPath=/usr/lib/jvm/java-17/bin/java\n\
         JvmArgs=-Xmx4G -XX:+UseG1GC -Dfoo=bar\nMaxMemAlloc=6144\nMinMemAlloc=512\n\
         OverrideJavaArgs=true\nOverrideMemory=true\nOverrideWindow=true\nMinecraftWinWidth=1280\n\
         MinecraftWinHeight=720\niconKey=creeper\nname=Mi Fabric\nlastLaunchTime=1700000000000\n\
         totalTimePlayed=7200\n",
    );
    write(
        a.join("mmc-pack.json"),
        pack(&[
            ("net.minecraft", "1.20.1"),
            ("net.fabricmc.intermediary", "1.20.1"),
            ("net.fabricmc.fabric-loader", "0.15.11"),
        ]),
    );
    write(a.join(".minecraft/mods/sodium.jar"), b"sodium");
    write(a.join(".minecraft/saves/Mundo/level.dat"), b"lvl");
    write(a.join(".minecraft/options.txt"), b"fov:70");
    write(a.join(".minecraft/logs/latest.log"), b"log");
    write(a.join(".minecraft/crash-reports/crash.txt"), b"crash");

    let b = root.join("instances/forge-vieja");
    write(
        b.join("instance.cfg"),
        "name=Forge vieja\nMaxMemAlloc=9999\nJvmArgs=-Xmx1G\nOverrideMemory=false\nJavaPath=\"C:\\\\Java\\\\java.exe\"\n",
    );
    write(
        b.join("mmc-pack.json"),
        pack(&[
            ("net.minecraft", "1.12.2"),
            ("net.minecraftforge", "14.23.5.2860"),
        ]),
    );
    write(b.join("minecraft/mods/x.jar"), b"x");

    let c = root.join("instances/Quilt");
    write(c.join("instance.cfg"), "name=Quilt\n");
    write(
        c.join("mmc-pack.json"),
        pack(&[
            ("net.minecraft", "1.20.1"),
            ("org.quiltmc.quilt-loader", "0.26.0"),
        ]),
    );
    write(c.join(".minecraft/mods/q.jar"), b"q");

    let d = root.join("instances/Neo");
    write(d.join("instance.cfg"), "name=Neo\n");
    write(
        d.join("mmc-pack.json"),
        pack(&[("net.minecraft", "1.21.1"), ("net.neoforged", "21.1.77")]),
    );

    // Without mmc-pack.json: not importable.
    write(root.join("instances/rota/instance.cfg"), "name=Rota\n");
    // Carpetas internas y sueltas.
    write(
        root.join("instances/_LAUNCHER_TEMP/instance.cfg"),
        "name=x\n",
    );
    write(root.join("instances/.tmp/instance.cfg"), "name=y\n");
    write(root.join("instances/sin-cfg/algo.txt"), "z");
    write(root.join("instances/instgroups.json"), b"{}");
}

#[tokio::test]
async fn inspecciona_prism_raiz_e_instancia() {
    let e = env(build_prism).await;
    let info = inspect_prism(&e.src).await.unwrap();
    assert!(info.is_root);
    let folders: Vec<_> = info.instances.iter().map(|i| i.folder.as_str()).collect();
    assert_eq!(
        folders,
        ["Mi Fabric", "Neo", "Quilt", "forge-vieja", "rota"]
    );
    assert!(
        info.warnings
            .iter()
            .any(|w| w.kind == "prism_no_instance_cfg" && w.params["folder"] == "sin-cfg")
    );

    let by = |f: &str| info.instances.iter().find(|i| i.folder == f).unwrap();
    let fabric = by("Mi Fabric");
    assert_eq!(fabric.name, "Mi Fabric");
    assert_eq!(fabric.icon_key.as_deref(), Some("creeper"));
    let game = fabric.game.clone().unwrap();
    assert_eq!(
        (
            game.mc.as_str(),
            game.loader,
            game.loader_version.as_deref()
        ),
        ("1.20.1", LoaderKind::Fabric, Some("0.15.11"))
    );
    assert_eq!(fabric.memory_mb, Some(6144));
    assert_eq!(
        fabric.jvm_args.as_deref(),
        Some(&["-XX:+UseG1GC".to_owned(), "-Dfoo=bar".to_owned()][..])
    );
    assert_eq!((fabric.width, fabric.height), (Some(1280), Some(720)));
    assert_eq!(fabric.last_played, Some(1_700_000_000));
    assert_eq!(fabric.playtime_seconds, 7200);
    assert!(fabric.game_dir.as_ref().unwrap().ends_with(".minecraft"));
    assert!(fabric.unusable_reason.is_none());

    let forge = by("forge-vieja");
    assert_eq!(forge.name, "Forge vieja");
    assert_eq!(forge.game.as_ref().unwrap().loader, LoaderKind::Forge);
    assert_eq!(forge.memory_mb, None); // OverrideMemory=false
    assert_eq!(forge.jvm_args, None);
    assert!(forge.game_dir.as_ref().unwrap().ends_with("minecraft"));
    assert_eq!(by("Quilt").game.as_ref().unwrap().loader, LoaderKind::Quilt);
    let neo = by("Neo").game.clone().unwrap();
    assert_eq!(
        (neo.mc.as_str(), neo.loader, neo.loader_version.as_deref()),
        ("1.21.1", LoaderKind::NeoForge, Some("21.1.77"))
    );
    assert!(
        by("rota")
            .unusable_reason
            .as_deref()
            .unwrap()
            .contains("mmc-pack")
    );

    // Instancia suelta y la carpeta `instances` directamente.
    let single = inspect_prism(&e.src.join("instances/Mi Fabric"))
        .await
        .unwrap();
    assert!(!single.is_root);
    assert_eq!(single.instances.len(), 1);
    assert_eq!(single.instances[0].name, "Mi Fabric");
    let inner = inspect_prism(&e.src.join("instances")).await.unwrap();
    assert!(inner.is_root);
    assert_eq!(inner.instances.len(), 5);

    assert!(!serde_json::to_string(&info).unwrap().contains(SENTINEL));
    let vacio = e.src.join("instances/sin-cfg");
    assert!(inspect_prism(&vacio).await.is_err());
}

/// The launcher moved its instances (`InstanceDir` in its settings, relative or absolute):
/// they are read from there, not from `instances/`. The rest of the settings (a proxy password
/// here) does not reach the report.
#[tokio::test]
async fn prism_lee_las_instancias_de_su_instance_dir() {
    let instancia = |dir: &Path, name: &str| {
        write(dir.join("instance.cfg"), format!("name={name}\n"));
        write(
            dir.join("mmc-pack.json"),
            pack(&[("net.minecraft", "1.20.1")]),
        );
        write(dir.join(".minecraft/options.txt"), b"fov:70");
    };
    let e = env(|root| {
        write(
            root.join("prismlauncher.cfg"),
            format!("[General]\nProxyPass={SENTINEL}\nInstanceDir=juegos/mios\n"),
        );
        instancia(&root.join("juegos/mios/Movida"), "Movida");
        instancia(&root.join("instances/Vieja"), "Vieja");
    })
    .await;
    let names = |info: &lcore::import::PrismInfo| -> Vec<String> {
        info.instances.iter().map(|i| i.name.clone()).collect()
    };
    let info = inspect_prism(&e.src).await.unwrap();
    assert!(info.is_root);
    assert_eq!(names(&info), ["Movida"]);
    assert!(!serde_json::to_string(&info).unwrap().contains(SENTINEL));

    let report = e
        .core
        .import_prism(&PrismImport {
            source: e.src.clone(),
            dry_run: true,
            ..PrismImport::default()
        })
        .await
        .unwrap();
    assert_eq!(report.instances.len(), 1);
    assert_eq!(report.instances[0].name, "Movida");
    assert!(!serde_json::to_string(&report).unwrap().contains(SENTINEL));

    // Absolute, with the backslashes escaped as Prism writes them.
    let fuera = e.src.parent().unwrap().join("en otro disco");
    instancia(&fuera.join("Lejos"), "Lejos");
    let escaped = fuera.display().to_string().replace('\\', "\\\\");
    std::fs::write(
        e.src.join("prismlauncher.cfg"),
        format!("InstanceDir={escaped}\n"),
    )
    .unwrap();
    assert_eq!(names(&inspect_prism(&e.src).await.unwrap()), ["Lejos"]);

    // MultiMC without `InstanceDir`: `instances/`.
    std::fs::remove_file(e.src.join("prismlauncher.cfg")).unwrap();
    write(e.src.join("multimc.cfg"), "Language=es\n");
    assert_eq!(names(&inspect_prism(&e.src).await.unwrap()), ["Vieja"]);
}

#[tokio::test]
async fn importa_prism_completo_e_idempotente() {
    let e = env(build_prism).await;

    let dry = e
        .core
        .import_prism(&PrismImport {
            source: e.src.clone(),
            dry_run: true,
            ..PrismImport::default()
        })
        .await
        .unwrap();
    assert!(dry.imported.is_empty());
    assert!(!e.data.join("instances").exists());
    assert_eq!(dry.instances.len(), 5);
    let fabric = dry
        .instances
        .iter()
        .find(|i| i.folder == "Mi Fabric")
        .unwrap();
    assert_eq!(fabric.new_id, "mi-fabric");
    assert_eq!(fabric.files, 5);
    assert!(dry.instances.iter().any(|i| i.skipped_reason.is_some()));

    let report = e
        .core
        .import_prism(&PrismImport {
            source: e.src.clone(),
            ..PrismImport::default()
        })
        .await
        .unwrap();
    assert_eq!(
        report.imported,
        ["mi-fabric", "neo", "quilt", "forge-vieja"]
    );
    assert_eq!(report.copied_files, 5 + 1 + 1);

    let inst = e.core.get_instance("mi-fabric").await.unwrap();
    assert_eq!(inst.name, "Mi Fabric");
    assert_eq!(inst.game.loader, LoaderKind::Fabric);
    assert_eq!(inst.java.memory_mb, Some(6144));
    assert_eq!(
        inst.java.jvm_args,
        Some(vec!["-XX:+UseG1GC".to_owned(), "-Dfoo=bar".to_owned()])
    );
    assert_eq!(
        (inst.window.width, inst.window.height),
        (Some(1280), Some(720))
    );
    assert_eq!(inst.playtime_seconds, 7200);
    assert_eq!(inst.last_played, Some(1_700_000_000));
    assert_eq!(inst.java.path, None);
    let from = inst.imported_from.unwrap();
    assert_eq!(from.kind, "prism");
    assert!(Path::new(&from.original_id).ends_with("instances/Mi Fabric"));

    // The whole game directory is copied, logs included.
    let game = e.core.instance_game_dir("mi-fabric").unwrap();
    let copied = tree(&game);
    assert!(copied.contains("mods/sodium.jar") && copied.contains("logs/latest.log"));
    assert!(copied.contains("crash-reports/crash.txt") && copied.contains("saves/Mundo/level.dat"));
    assert_eq!(copied.len(), 5);
    let forge = e.core.get_instance("forge-vieja").await.unwrap();
    assert_eq!(forge.java.memory_mb, None);
    assert!(
        e.core
            .instance_game_dir("forge-vieja")
            .unwrap()
            .join("mods/x.jar")
            .is_file()
    );
    // Without a game folder: instance with an empty `game/`.
    assert!(e.core.instance_game_dir("neo").unwrap().is_dir());

    // Cuentas y ajustes de Prism, ni abiertos ni copiados.
    assert_no_sentinel(&e.data);
    assert!(!tree(&e.data).iter().any(|f| f.ends_with("accounts.json")));
    assert!(!serde_json::to_string(&report).unwrap().contains(SENTINEL));

    // Idempotente.
    let again = e
        .core
        .import_prism(&PrismImport {
            source: e.src.clone(),
            ..PrismImport::default()
        })
        .await
        .unwrap();
    assert!(again.imported.is_empty());
    assert!(again.instances.iter().any(|i| {
        i.skipped_reason
            .as_deref()
            .is_some_and(|r| r.contains("already imported as mi-fabric"))
    }));
    assert_eq!(e.core.list_instances().await.unwrap().len(), 4);

    // With --force it is re-imported with a new id.
    let forced = e
        .core
        .import_prism(&PrismImport {
            source: e.src.clone(),
            instances: vec!["mi fabric".into()],
            force: true,
            ..PrismImport::default()
        })
        .await
        .unwrap();
    assert_eq!(forced.imported, ["mi-fabric-2"]);
    assert_eq!(e.core.list_instances().await.unwrap().len(), 5);
}

/// The most play time that fits comes in as it is, and playing more neither overflows nor starts
/// again from zero. One that does not fit is not believed.
#[tokio::test]
async fn an_extreme_play_time_from_prism_does_not_overflow() {
    let too_much = format!("{}0", u64::MAX);
    let e = env(|root| {
        for (name, time) in [("max", u64::MAX.to_string()), ("more", too_much)] {
            let dir = root.join("instances").join(name);
            write(
                dir.join("instance.cfg"),
                format!("name={name}\ntotalTimePlayed={time}\n"),
            );
            write(
                dir.join("mmc-pack.json"),
                pack(&[("net.minecraft", "1.20.1")]),
            );
        }
    })
    .await;
    let opts = PrismImport {
        source: e.src.clone(),
        ..PrismImport::default()
    };
    let report = e.core.import_prism(&opts).await.unwrap();
    assert_eq!(report.imported, ["max", "more"]);
    for (id, imported, played) in [("max", u64::MAX, u64::MAX), ("more", 0, 60)] {
        let inst = e.core.get_instance(id).await.unwrap();
        assert_eq!(inst.playtime_seconds, imported, "{id}");
        let inst = e.core.record_play_session(id, 60).await.unwrap();
        assert_eq!(inst.playtime_seconds, played, "{id}");
    }
}

#[tokio::test]
async fn importa_prism_una_instancia_y_valida_nombres() {
    let e = env(build_prism).await;
    let err = e
        .core
        .import_prism(&PrismImport {
            source: e.src.clone(),
            instances: vec!["Fantasma".into()],
            ..PrismImport::default()
        })
        .await
        .unwrap_err();
    assert!(err.to_string().contains("Fantasma"), "{err}");
    assert!(err.to_string().contains("Mi Fabric"), "{err}");
    assert!(e.core.list_instances().await.unwrap().is_empty());

    // By folder (case-insensitive) and by name.
    let report = e
        .core
        .import_prism(&PrismImport {
            source: e.src.clone(),
            instances: vec!["FORGE-VIEJA".into(), "quilt".into()],
            ..PrismImport::default()
        })
        .await
        .unwrap();
    assert_eq!(report.imported, ["quilt", "forge-vieja"]);

    // A single instance.
    let single = e
        .core
        .import_prism(&PrismImport {
            source: e.src.join("instances/Neo"),
            ..PrismImport::default()
        })
        .await
        .unwrap();
    assert_eq!(single.imported, ["neo"]);
    let neo = e.core.get_instance("neo").await.unwrap();
    assert_eq!(neo.game.loader, LoaderKind::NeoForge);

    // An instance without mmc-pack.json is skipped and does not fail.
    let broken = e
        .core
        .import_prism(&PrismImport {
            source: e.src.join("instances/rota"),
            ..PrismImport::default()
        })
        .await
        .unwrap();
    assert!(broken.imported.is_empty());
    assert!(broken.instances[0].skipped_reason.is_some());
}

#[tokio::test]
async fn prism_rechaza_origen_dentro_de_los_datos() {
    let tmp = tempfile::tempdir().unwrap();
    let data = tmp.path().to_path_buf();
    build_prism(&data.join("prism"));
    let core = Core::open(Options {
        data_dir: Some(data.clone()),
        offline: true,
        ..Options::default()
    })
    .await
    .unwrap();
    let err = core
        .import_prism(&PrismImport {
            source: data.join("prism"),
            ..PrismImport::default()
        })
        .await
        .unwrap_err();
    assert!(
        err.to_string().contains("cannot contain each other"),
        "{err}"
    );
}

#[tokio::test]
async fn json_del_informe_es_estable() {
    // La CLI y la app consumen estos nombres.
    let e = env(build_dot_minecraft).await;
    let report = e
        .core
        .import_dot_minecraft(&DotMinecraftImport {
            dry_run: true,
            ..DotMinecraftImport::new(&e.src)
        })
        .await
        .unwrap();
    let v: Value = serde_json::to_value(&report).unwrap();
    assert_eq!(v["plan"]["sections"][0]["section"], "saves");
    assert_eq!(v["plan"]["sections"][3]["section"], "resourcepacks");
    assert!(v["imported"].is_null());
}

/// ATLauncher (its Flatpak data folder): the game is the instance folder itself, without its
/// `instance.json`; name, loader, memory and JVM arguments come from that file and the account
/// it names does not reach anything. A loader Shard does not run is skipped with the reason.
#[tokio::test]
async fn importa_atlauncher() {
    let e = env(|root| {
        let a = root.join("instances/CreateAbove");
        write(
            a.join("instance.json"),
            json!({
                "id": "1.20.1",
                "launcher": {
                    "name": "Create Above", "account": SENTINEL,
                    "loaderVersion": {"type": "Forge", "version": "47.2.0",
                                      "rawVersion": "1.20.1-47.2.0", "recommended": true},
                    "maximumMemory": 6144, "javaArguments": "-Xmx2G -XX:+UseG1GC"
                },
                "libraries": []
            })
            .to_string(),
        );
        write(a.join("mods/create.jar"), b"create");
        write(a.join("saves/Mundo/level.dat"), b"lvl");
        write(a.join("options.txt"), b"fov:70");
        write(
            root.join("instances/Servidor/instance.json"),
            json!({"id": "1.20.1", "launcher": {"name": "Servidor",
                   "loaderVersion": {"type": "Paper", "version": "1"}}})
            .to_string(),
        );
        write(root.join("instances/suelta/algo.txt"), b"x");
        write(
            root.join("configs/ATLauncher.json"),
            format!("{{\"t\":\"{SENTINEL}\"}}"),
        );
    })
    .await;

    let info = inspect_atlauncher(&e.src).await.unwrap();
    assert!(info.is_root);
    assert!(
        info.warnings
            .iter()
            .any(|w| w.kind == "atlauncher_no_instance_json" && w.params["folder"] == "suelta")
    );
    let opts = PrismImport {
        source: e.src.clone(),
        ..PrismImport::default()
    };
    let report = e.core.import_atlauncher(&opts).await.unwrap();
    assert!(!serde_json::to_string(&report).unwrap().contains(SENTINEL));
    let by = |f: &str| report.instances.iter().find(|i| i.folder == f).unwrap();
    assert!(
        by("Servidor")
            .skipped_reason
            .as_deref()
            .unwrap()
            .contains("Paper")
    );
    assert_eq!(report.imported.len(), 1);
    let id = &report.imported[0];
    let inst = e.core.get_instance(id).await.unwrap();
    assert_eq!(inst.name, "Create Above");
    assert_eq!(
        (
            inst.game.mc.as_str(),
            inst.game.loader,
            inst.game.loader_version.as_deref()
        ),
        ("1.20.1", LoaderKind::Forge, Some("47.2.0"))
    );
    assert_eq!(inst.java.memory_mb, Some(6144));
    assert_eq!(
        inst.java.jvm_args.as_deref(),
        Some(&["-XX:+UseG1GC".to_owned()][..])
    );
    assert_eq!(inst.imported_from.unwrap().kind, "atlauncher");
    let copied = tree(&e.core.instance_game_dir(id).unwrap());
    let expected: BTreeSet<String> = ["mods/create.jar", "saves/Mundo/level.dat", "options.txt"]
        .into_iter()
        .map(String::from)
        .collect();
    assert_eq!(copied, expected);

    // Again: already imported.
    let again = e.core.import_atlauncher(&opts).await.unwrap();
    assert!(again.imported.is_empty());
    assert!(
        by("CreateAbove").skipped_reason.is_none()
            && again.instances.iter().any(|i| i
                .skipped_reason
                .as_deref()
                .is_some_and(|r| r.contains("already imported")))
    );
}

/// Every file and folder of `root` with its content and date, to see that nothing changed.
fn snapshot(root: &Path) -> Vec<(PathBuf, std::time::SystemTime, Vec<u8>)> {
    let mut out = Vec::new();
    let mut dirs = vec![root.to_path_buf()];
    while let Some(dir) = dirs.pop() {
        for e in fs::read_dir(&dir).unwrap() {
            let path = e.unwrap().path();
            let meta = fs::symlink_metadata(&path).unwrap();
            let bytes = if meta.is_dir() {
                dirs.push(path.clone());
                Vec::new()
            } else if meta.is_symlink() {
                let target = fs::read_link(&path).unwrap();
                target.to_string_lossy().into_owned().into_bytes()
            } else {
                fs::read(&path).unwrap()
            };
            out.push((path, meta.modified().unwrap(), bytes));
        }
    }
    out.sort();
    out
}

/// What cannot be read leaves out only its own instance, with the reason, and comes in once it is
/// fixed. Two instances with the same name both come in. The source stays as it was.
#[cfg(unix)]
#[tokio::test]
async fn lo_que_no_se_puede_leer_no_deja_fuera_al_resto() {
    use std::os::unix::fs::PermissionsExt;
    let mode = |path: &Path, mode| {
        fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
    };
    for atlauncher in [false, true] {
        let e = env(|root| {
            for (folder, name) in [
                ("cerrada", "Cerrada"),
                ("jar", "Jar"),
                ("mundo", "Mundo"),
                ("mundo-otra", "Mundo"),
                ("saves", "Saves"),
            ] {
                let dir = root.join("instances").join(folder);
                let game = if atlauncher {
                    write(
                        dir.join("instance.json"),
                        json!({"id": "1.20.1", "launcher": {"name": name}}).to_string(),
                    );
                    dir
                } else {
                    write(root.join("multimc.cfg"), "Language=es\n");
                    write(dir.join("instance.cfg"), format!("name={name}\n"));
                    write(
                        dir.join("mmc-pack.json"),
                        pack(&[("net.minecraft", "1.20.1")]),
                    );
                    dir.join("minecraft")
                };
                write(game.join("saves/Mundo/level.dat"), folder);
                write(game.join("mods/a.jar"), folder);
            }
        })
        .await;
        let before = snapshot(&e.src);
        let at = |folder: &str, inside: &str| {
            let dir = e.src.join("instances").join(folder);
            match (inside, atlauncher) {
                ("", _) => dir,
                (_, true) => dir.join(inside),
                (_, false) => dir.join("minecraft").join(inside),
            }
        };
        let shut = [
            (at("cerrada", ""), 0o755),
            (at("saves", "saves/Mundo"), 0o755),
            (at("jar", "mods/a.jar"), 0o644),
        ];
        shut.iter().for_each(|(path, _)| mode(path, 0));
        if fs::read(at("jar", "mods/a.jar")).is_ok() {
            // Root reads everything.
            shut.iter().for_each(|(path, m)| mode(path, *m));
            return;
        }

        let run = async |dry_run| {
            let opts = PrismImport {
                source: e.src.clone(),
                dry_run,
                ..PrismImport::default()
            };
            if atlauncher {
                e.core.import_atlauncher(&opts).await.unwrap()
            } else {
                e.core.import_prism(&opts).await.unwrap()
            }
        };
        let why = |r: &lcore::import::PrismReport, folder: &str| {
            let i = r.instances.iter().find(|i| i.folder == folder).unwrap();
            let why = i.skipped_notice.as_ref();
            why.map(|n| (n.kind, n.params.get("path").cloned().unwrap_or_default()))
        };
        let path = |p: &Path| {
            p.canonicalize()
                .unwrap_or(p.to_path_buf())
                .display()
                .to_string()
        };

        let dry = run(true).await;
        assert!(dry.failed.is_some());
        assert_eq!(
            why(&dry, "cerrada"),
            Some(("unreadable_skipped", path(&shut[0].0)))
        );
        assert_eq!(
            why(&dry, "saves"),
            Some(("unreadable_skipped", path(&shut[1].0))),
            "the folder itself, not the instance"
        );
        assert_eq!(why(&dry, "jar"), None, "known when it is copied");

        let first = run(false).await;
        assert_eq!(first.imported, ["mundo", "mundo-2"]);
        assert_eq!(first.failed.unwrap().kind(), "io");
        for (id, folder) in [("mundo", "mundo"), ("mundo-2", "mundo-otra")] {
            let game = e.core.instance_game_dir(id).unwrap();
            assert_eq!(fs::read_to_string(game.join("mods/a.jar")).unwrap(), folder);
        }
        let left: Vec<_> = fs::read_dir(e.data.join("instances"))
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(left.len(), 2, "nothing half copied: {left:?}");

        // Fixed, only what was left comes in.
        shut.iter().for_each(|(path, m)| mode(path, *m));
        let again = run(false).await;
        assert!(again.failed.is_none());
        assert_eq!(again.imported, ["cerrada", "jar", "saves"]);

        assert_eq!(snapshot(&e.src), before);

        // The root of a disk has a folder that only the system opens: it is no instance.
        let system = at("lost+found", "");
        fs::create_dir(&system).unwrap();
        mode(&system, 0);
        let disk = run(true).await;
        mode(&system, 0o755);
        fs::remove_dir(&system).unwrap();
        assert!(disk.failed.is_none(), "{:?}", disk.failed);
    }
}

/// Instances that the import leaves out are said, in the dry run too: a link to another disk or to
/// one that is not there, and a folder whose name is not taken. Otherwise whoever deletes the other
/// launcher afterwards loses their worlds. A link to another instance of the list leaves nothing out.
#[cfg(unix)]
#[tokio::test]
async fn what_is_left_out_of_prism_and_atlauncher_is_said() {
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::symlink;
    // macOS does not take names that are not UTF-8.
    let odd = cfg!(target_os = "linux").then(|| std::ffi::OsStr::from_bytes(b"caf\xe9"));
    let instance = |dir: &Path| {
        write(dir.join("instance.cfg"), "name=Some\n");
        write(
            dir.join("mmc-pack.json"),
            r#"{"components":[{"uid":"net.minecraft","version":"1.20.1"}]}"#,
        );
        write(dir.join("instance.json"), r#"{"id":"1.20.1"}"#);
    };
    let e = env(|root| {
        let disk = root.parent().unwrap().join("other-disk");
        instance(&disk.join("away"));
        // In Prism the instances folder is itself a link.
        for (launcher, list) in [
            ("prism", disk.join("prism-list")),
            ("atlauncher", root.join("atlauncher/instances")),
        ] {
            instance(&list.join("one"));
            instance(&list.join("_old"));
            instance(&list.join(".old"));
            if let Some(odd) = odd {
                instance(&list.join(odd));
            }
            // The launcher's own folders hold no instance.
            write(list.join(".tmp/x/instance.cfg"), "");
            symlink(disk.join("away"), list.join("linked")).unwrap();
            symlink(disk.join("unplugged"), list.join("gone")).unwrap();
            symlink(list.join("one"), list.join("alias")).unwrap();
            symlink("one", list.join("alias-relative")).unwrap();
            fs::create_dir_all(root.join(launcher)).unwrap();
        }
        symlink(disk.join("prism-list"), root.join("prism/instances")).unwrap();
        // Nothing but links: what is left out is still said.
        fs::create_dir_all(root.join("links/instances")).unwrap();
        symlink(disk.join("away"), root.join("links/instances/linked")).unwrap();
        for list in ["unplugged/instances", "not-a-launcher"] {
            fs::create_dir_all(root.join(list).join("photos")).unwrap();
            symlink(disk.join("unplugged"), root.join(list).join("gone")).unwrap();
        }
    })
    .await;
    let opts = |launcher: &str, dry_run| PrismImport {
        source: e.src.join(launcher),
        dry_run,
        ..PrismImport::default()
    };
    let check = |launcher: &str, report: lcore::import::PrismReport| {
        // Which notice there is about the entry `name`. The whole path is not looked at: the
        // temporary folder of the test is itself a `.tmp…`.
        let about = |name: &str| {
            let about_it = |p: &String| Path::new(p).ends_with(name);
            let mut all = report.warnings.iter();
            all.find(|w| w.params.get("path").is_some_and(about_it))
                .map(|w| w.kind)
        };
        let folders: Vec<_> = report.instances.iter().map(|i| i.folder.as_str()).collect();
        // ATLauncher only keeps to itself the names with a dot.
        if launcher == "prism" {
            assert_eq!(folders, ["one"]);
            assert_eq!(about("_old"), Some("invalid_name_skipped"));
        } else {
            assert_eq!(folders, ["_old", "one"]);
            assert_eq!(about("_old"), None);
        }
        assert_eq!(about("linked"), Some("symlink_skipped"), "{launcher}");
        assert_eq!(about("gone"), Some("broken_symlink_skipped"), "{launcher}");
        assert_eq!(about(".old"), Some("invalid_name_skipped"), "{launcher}");
        if odd.is_some() {
            let odd = about("caf\u{fffd}");
            assert_eq!(odd, Some("invalid_name_skipped"), "{launcher}");
        }
        for name in ["alias", "alias-relative", ".tmp"] {
            assert_eq!(about(name), None, "{launcher}: {name}");
        }
    };
    for dry_run in [true, false] {
        check(
            "prism",
            e.core.import_prism(&opts("prism", dry_run)).await.unwrap(),
        );
        check(
            "atlauncher",
            e.core
                .import_atlauncher(&opts("atlauncher", dry_run))
                .await
                .unwrap(),
        );
    }
    for (folder, name) in [
        ("links", "linked"),
        ("links/instances", "linked"),
        ("unplugged", "gone"),
    ] {
        for report in [
            e.core.import_prism(&opts(folder, false)).await.unwrap(),
            e.core
                .import_atlauncher(&opts(folder, false))
                .await
                .unwrap(),
        ] {
            assert!(report.instances.is_empty(), "{report:?}");
            let path = &report.warnings[0].params["path"];
            assert!(Path::new(path).ends_with(name), "{path}");
        }
    }
    // A broken link does not make a launcher of any folder.
    let wrong = opts("not-a-launcher", false);
    assert!(e.core.import_prism(&wrong).await.is_err());
    assert!(e.core.import_atlauncher(&wrong).await.is_err());
}

const PNG: &[u8] = b"\x89PNG\r\n\x1a\nrest";

/// A `minecraftinstance.json` as the CurseForge app writes it, with the fields that are read and
/// some that are not, and `more` on top.
fn curseforge_json(name: &str, mc: &str, loader: Option<&str>, more: Value) -> String {
    let mut json = json!({
        "baseModLoader": loader.map(|l| json!({
            "forgeVersion": "0", "name": l, "type": 1, "minecraftVersion": mc,
            "versionJson": "{\"id\":\"x\"}", "librariesInstallLocation": "{0}/libraries",
        })),
        "isUnlocked": true, "javaArgsOverride": null, "lastPlayed": "0001-01-01T00:00:00",
        "playedCount": 0, "timePlayed": 0, "manifest": null, "installedModpack": null,
        "projectID": 0, "fileID": 0, "customAuthor": SENTINEL, "isMemoryOverride": false,
        "allocatedMemory": 4096, "memoryAllocatedType": 0, "profileImagePath": null,
        "isVanilla": loader.is_none(), "guid": "638c8525-f3e8-4511-8588-fb3aecb26764",
        "gameTypeID": 432, "installPath": "C:\\Users\\Player\\curseforge\\x\\",
        "name": name, "isValid": true, "isEnabled": true, "gameVersion": mc,
        "installDate": "2026-08-29T23:33:01.8387354Z",
        "installedAddons": [{"addonID": 1, "fileNameOnDisk": "a.jar"}],
    });
    let more = more.as_object().unwrap().clone();
    json.as_object_mut().unwrap().extend(more);
    json.to_string()
}

fn skipped(report: &lcore::import::PrismReport, folder: &str) -> &'static str {
    let i = report.instances.iter().find(|i| i.folder == folder);
    let why = i.unwrap_or_else(|| panic!("{folder} is not in {report:?}"));
    why.skipped_notice.as_ref().map_or("", |n| n.kind)
}

#[tokio::test]
async fn imports_from_curseforge() {
    let e = env(|root| {
        let list = root.join("Instances");
        let icon = root.parent().unwrap().join("app/icon.png");
        write(&icon, PNG);
        let create = list.join("Create");
        let more = json!({
            "isMemoryOverride": true, "allocatedMemory": 8000, "memoryAllocatedType": 1,
            "javaArgsOverride": "-Xmx2G -XX:+UseG1GC", "timePlayed": 11_465_215,
            "lastPlayed": "2026-12-13T01:49:05.866Z", "profileImagePath": icon,
        });
        // With the mark some editors leave.
        let json = curseforge_json("Create ñ", "1.20.1", Some("forge-47.4.28"), more);
        write(
            create.join("minecraftinstance.json"),
            format!("\u{feff}{json}"),
        );
        write(create.join("mods/create.jar"), b"create");
        write(create.join("saves/World/level.dat"), b"lvl");
        write(create.join("config/create.toml"), b"a=1");
        write(create.join("options.txt"), b"fov:70");
        write(create.join(".curseclient"), b"x");

        let one = |folder: &str, json: String| {
            write(list.join(folder).join("minecraftinstance.json"), json);
        };
        one(
            "Vanilla",
            curseforge_json("Vanilla", "1.21.1", None, json!({})),
        );
        // Curse, 2016.
        one(
            "Curse",
            json!({"name": "Curse", "gameVersion": "1.7.10", "isMemoryOverride": false,
                   "allocatedMemory": 6144, "lastPlayed": "2016-04-30T10:12:28.8768055Z",
                   "baseModLoader": {"Name": "forge-10.13.4.1614", "MinecraftVersion": "1.7.10"},
                   "profileImagePath": "\\\\server\\share\\icon.png"})
            .to_string(),
        );
        // A modpack whose mods were never downloaded.
        let half = json!({"manifest": {"files": [{"projectID": 1}]}, "installedAddons": []});
        one(
            "Half",
            curseforge_json("Half", "1.18.2", Some("fabric-0.13.3-1.18.2"), half),
        );
        one(
            "Lite",
            curseforge_json("Lite", "1.12.2", Some("liteloader-1.12.2"), json!({})),
        );
        one("Cut", r#"{"name":"Cut","gameVer"#.into());
        one("Other", r#"{"gameVersion": {"id": 7}}"#.into());
        one("Huge", String::new());
        let huge = list.join("Huge/minecraftinstance.json");
        let huge = fs::File::options().write(true).open(huge).unwrap();
        huge.set_len(64 * 1024 * 1024 + 1).unwrap();
        write(list.join("loose/saves/World/level.dat"), b"x");
    })
    .await;
    let before = snapshot(&e.src);

    let info = inspect_curseforge(&e.src).await.unwrap();
    assert!(info.is_root);
    let kinds: Vec<_> = info.warnings.iter().map(|w| w.kind).collect();
    assert_eq!(kinds, ["curseforge_no_instance_json"]);
    let opts = |dry_run| PrismImport {
        source: e.src.clone(),
        dry_run,
        ..PrismImport::default()
    };
    let plan = e.core.import_curseforge(&opts(true)).await.unwrap();
    assert!(plan.imported.is_empty() && e.core.list_instances().await.unwrap().is_empty());
    let report = e.core.import_curseforge(&opts(false)).await.unwrap();
    for r in [&plan, &report] {
        assert!(!serde_json::to_string(r).unwrap().contains(SENTINEL));
        for (folder, why) in [
            ("Create", ""),
            ("Vanilla", ""),
            ("Curse", ""),
            ("Half", "instance_not_finished"),
            ("Lite", "unknown_loader"),
            ("Cut", "instance_file_invalid"),
            ("Other", "instance_file_invalid"),
            ("Huge", "instance_file_unreadable"),
        ] {
            assert_eq!(skipped(r, folder), why, "{folder}");
        }
        // The icon in another computer is not even looked for.
        assert!(r.warnings.iter().any(|w| w.kind == "icon_copy_failed"));
    }
    assert_eq!(report.imported.len(), 3);
    let id = &report
        .instances
        .iter()
        .find(|i| i.folder == "Create")
        .unwrap()
        .new_id;
    let inst = e.core.get_instance(id).await.unwrap();
    assert_eq!(inst.name, "Create ñ");
    assert_eq!(
        (inst.game.loader, inst.game.loader_version.as_deref()),
        (LoaderKind::Forge, Some("47.4.28"))
    );
    assert_eq!(inst.java.memory_mb, Some(8000));
    assert_eq!(inst.java.jvm_args, Some(vec!["-XX:+UseG1GC".to_owned()]));
    assert_eq!(
        (inst.playtime_seconds, inst.last_played),
        (11_465, Some(1_797_126_545))
    );
    assert_eq!(inst.imported_from.unwrap().kind, "curseforge");
    let dir = e.core.instance_game_dir(id).unwrap();
    let copied = [
        "config/create.toml",
        "mods/create.jar",
        "options.txt",
        "saves/World/level.dat",
    ];
    assert_eq!(tree(&dir), copied.map(String::from).into());
    assert_eq!(
        fs::read(dir.parent().unwrap().join("icon.png")).unwrap(),
        PNG
    );
    let curse = &report
        .instances
        .iter()
        .find(|i| i.folder == "Curse")
        .unwrap()
        .new_id;
    let curse = e.core.get_instance(curse).await.unwrap();
    assert_eq!(curse.game.loader_version.as_deref(), Some("10.13.4.1614"));
    assert_eq!(curse.java.memory_mb, None, "that is the app's");

    // Again, one by its folder, and the folder above.
    let again = e.core.import_curseforge(&opts(false)).await.unwrap();
    assert!(again.imported.is_empty());
    assert_eq!(skipped(&again, "Create"), "already_imported");
    let one = inspect_curseforge(&e.src.join("Instances/Vanilla"))
        .await
        .unwrap();
    assert_eq!((one.is_root, one.instances.len()), (false, 1));
    assert_eq!(snapshot(&e.src), before, "the origin is only read");
}

fn modrinth_fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/modrinth_app")
        .join(name)
}

/// Data folder of Modrinth App as it is while the app is open (`make.py` says what is in it).
fn build_modrinth_app(root: &Path) {
    fs::create_dir_all(root).unwrap();
    fs::copy(modrinth_fixture("instances.db"), root.join("app.db")).unwrap();
    fs::copy(
        modrinth_fixture("instances.db-wal"),
        root.join("app.db-wal"),
    )
    .unwrap();
    write(root.join("caches/icons/0a1b.png"), PNG);
    let game = |folder: &str| {
        let dir = root.join("profiles").join(folder);
        write(dir.join("mods/a.jar"), b"a");
        write(dir.join("saves/World/level.dat"), b"lvl");
    };
    for folder in ["Fabulous", "Vanilla", "Half", "Unsafe", "Neo", "Forgotten"] {
        game(folder);
    }
    game("../outside");
}

#[tokio::test]
async fn imports_from_modrinth_app() {
    let e = env(build_modrinth_app).await;
    #[cfg(unix)]
    {
        use std::os::unix::fs::symlink;
        // The options the app shares among its instances, and a link to something else.
        let synced = e.src.join("synced-options");
        write(synced.join("servers/generated/a.dat"), b"servers");
        write(e._tmp.path().join("private.txt"), SENTINEL);
        let game = e.src.join("profiles/Fabulous");
        symlink(
            synced.join("servers/generated/a.dat"),
            game.join("servers.dat"),
        )
        .unwrap();
        symlink(e._tmp.path().join("private.txt"), game.join("notes.txt")).unwrap();
        symlink(&synced, game.join("synced")).unwrap();
    }
    let before = snapshot(&e.src);

    let info = inspect_modrinth_app(&e.src).await.unwrap();
    assert_eq!((info.is_root, info.instances.len()), (true, 7));
    let opts = |dry_run| PrismImport {
        source: e.src.clone(),
        dry_run,
        ..PrismImport::default()
    };
    let plan = e.core.import_modrinth_app(&opts(true)).await.unwrap();
    assert!(plan.imported.is_empty() && e.core.list_instances().await.unwrap().is_empty());
    let report = e.core.import_modrinth_app(&opts(false)).await.unwrap();
    for r in [&plan, &report] {
        for (folder, why) in [
            ("Fabulous", ""),
            ("Vanilla", ""),
            ("Neo", ""),
            ("Half", "instance_not_finished"),
            ("Unsafe", "instance_quarantined"),
            ("../outside", "invalid_name_skipped"),
            ("Gone", "instance_folder_missing"),
        ] {
            assert_eq!(skipped(r, folder), why, "{folder}");
        }
        let mut kinds: Vec<_> = r.warnings.iter().map(|w| w.kind).collect();
        kinds.retain(|k| *k != "symlink_skipped");
        assert_eq!(kinds, ["modrinth_app_unlisted", "launch_commands_left_out"]);
    }
    assert_eq!(report.imported.len(), 3);
    let id = &report
        .instances
        .iter()
        .find(|i| i.folder == "Fabulous")
        .unwrap()
        .new_id;
    let inst = e.core.get_instance(id).await.unwrap();
    // The name and the time are only in the -wal.
    assert_eq!(inst.name, "Fabulous ñ");
    assert_eq!(
        (inst.playtime_seconds, inst.last_played),
        (3720, Some(1_796_000_000))
    );
    assert_eq!(inst.game.mc, "1.21.1");
    assert_eq!(
        (inst.game.loader, inst.game.loader_version.as_deref()),
        (LoaderKind::Fabric, Some("0.16.9"))
    );
    assert_eq!(inst.java.memory_mb, Some(6144));
    let args = inst.java.jvm_args.unwrap();
    assert_eq!(args[..2], ["-XX:+UseZGC", r#"-Dname="a \ ñ""#]);
    assert_eq!((args.len(), args[2].len()), (3, 9013));
    assert_eq!(
        (
            inst.window.width,
            inst.window.height,
            inst.window.fullscreen
        ),
        (Some(1280), Some(720), true)
    );
    assert_eq!(inst.imported_from.unwrap().kind, "modrinth-app");
    let dir = e.core.instance_game_dir(id).unwrap();
    let mut copied = BTreeSet::from(["mods/a.jar", "saves/World/level.dat"].map(String::from));
    if cfg!(unix) {
        copied.insert("servers.dat".into());
        // The file, not the link.
        let servers = dir.join("servers.dat");
        assert!(!fs::symlink_metadata(&servers).unwrap().is_symlink());
        assert_eq!(fs::read(servers).unwrap(), b"servers");
    }
    assert_eq!(tree(&dir), copied);
    assert_eq!(
        fs::read(dir.parent().unwrap().join("icon.png")).unwrap(),
        PNG
    );
    let neo = &report
        .instances
        .iter()
        .find(|i| i.folder == "Neo")
        .unwrap()
        .new_id;
    let neo = e.core.get_instance(neo).await.unwrap();
    assert_eq!(
        (
            neo.game.loader,
            neo.game.loader_version,
            neo.playtime_seconds
        ),
        (LoaderKind::NeoForge, None, 7)
    );

    assert_no_sentinel(&e.data);
    assert!(!serde_json::to_string(&report).unwrap().contains(SENTINEL));
    let again = e.core.import_modrinth_app(&opts(false)).await.unwrap();
    assert!(again.imported.is_empty());
    assert_eq!(skipped(&again, "Fabulous"), "already_imported");
    // `profiles`, and one of its folders.
    let list = inspect_modrinth_app(&e.src.join("profiles")).await.unwrap();
    assert_eq!(list.instances.len(), 7);
    let one = inspect_modrinth_app(&e.src.join("profiles/Neo"))
        .await
        .unwrap();
    assert_eq!((one.is_root, &*one.instances[0].name), (false, "Neo"));
    // Not even a -shm next to it.
    assert_eq!(snapshot(&e.src), before, "the origin is only read");
}

/// The tables until June 2026, and the instances in the folder the person moved them to.
#[tokio::test]
async fn modrinth_app_of_before_with_the_instances_moved() {
    let e = env(|root| {
        let moved = root.parent().unwrap().join("other disk");
        write(moved.join("profiles/Old Pack/options.txt"), b"fov:70");
        let mut db = fs::read(modrinth_fixture("profiles.db")).unwrap();
        // The path takes the place of the 400 `@`; what is left over are more slashes.
        let at = db.windows(400).position(|w| w == [b'@'; 400]).unwrap();
        let path = format!("{:/<400}", moved.to_str().unwrap());
        db[at..at + 400].copy_from_slice(path.as_bytes());
        fs::create_dir_all(root).unwrap();
        fs::write(root.join("app.db"), db).unwrap();
    })
    .await;
    let opts = PrismImport {
        source: e.src.clone(),
        ..PrismImport::default()
    };
    let report = e.core.import_modrinth_app(&opts).await.unwrap();
    assert_eq!((report.imported.len(), report.warnings.len()), (1, 0));
    let id = &report.imported[0];
    let inst = e.core.get_instance(id).await.unwrap();
    assert_eq!(inst.name, "Old Pack");
    assert_eq!(
        (inst.game.loader, inst.game.loader_version.as_deref()),
        (LoaderKind::Quilt, Some("0.26.0"))
    );
    assert_eq!(inst.java.memory_mb, Some(4096));
    assert_eq!(inst.java.jvm_args, Some(vec!["-Da=1".to_owned()]));
    assert_eq!(
        (inst.window.width, inst.window.height),
        (Some(1920), Some(1080))
    );
    assert_eq!(
        (inst.playtime_seconds, inst.last_played),
        (60, Some(1_700_000_000))
    );
    assert!(
        e.core
            .instance_game_dir(id)
            .unwrap()
            .join("options.txt")
            .is_file()
    );
    assert_no_sentinel(&e.data);
}

#[tokio::test]
async fn a_damaged_or_unknown_modrinth_app_database_says_so() {
    let e = env(|root| {
        write(root.join("text/app.db"), "hello");
        fs::create_dir_all(root.join("unknown")).unwrap();
        fs::copy(modrinth_fixture("tree.db"), root.join("unknown/app.db")).unwrap();
        fs::create_dir_all(root.join("none")).unwrap();
    })
    .await;
    for (folder, kind) in [("text", "io"), ("unknown", "io"), ("none", "invalid_input")] {
        let opts = PrismImport {
            source: e.src.join(folder),
            ..PrismImport::default()
        };
        let error = e.core.import_modrinth_app(&opts).await.unwrap_err();
        assert_eq!(error.kind(), kind, "{folder}: {error}");
    }
}
