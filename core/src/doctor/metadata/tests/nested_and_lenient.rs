//! Mods that the loader reads and the Doctor did not see, or whose version it misread: raw line
//! breaks in the JSON, library jars and versions in the order of Maven.

use super::*;

/// Better End (Fabric, Better MC BMC2 v40) has raw line breaks inside its `description`: Fabric
/// loads it, and here it did not exist and everything that needs it was told it was missing.
#[test]
fn a_raw_line_break_inside_a_json_text_does_not_hide_the_mod() {
    let needs = fabric(
        "addon.jar",
        json!({"id": "addon", "version": "1.0.0", "depends": {"betterend": ">=4.0.0"}}),
    );
    for line_break in ["\n", "\r\n", "\n\t"] {
        let text = format!(
            "{{\n  \"id\": \"betterend\",\n  \"version\": \"4.0.11\",\n  \
             \"description\": \"The End,{line_break}but better\"\n}}\n"
        );
        let end = read(
            "better-end-4.0.11.jar",
            jar(&[("fabric.mod.json", text.as_bytes())]),
        );
        assert_eq!(mods(&end).len(), 1, "{line_break:?}");
        assert_eq!(mods(&end)[0].id, "betterend");
        assert_eq!(mods(&end)[0].version, "4.0.11");
        assert!(check(&[needs.clone(), end], &MC_26_3, &[]).is_empty());
    }
    // What is not JSON is still not read.
    let broken = read("x.jar", jar(&[("fabric.mod.json", b"{\"id\": \"x\n")]));
    assert!(mods(&broken).is_empty());
}

const FORGE_1_20_1: Target = Target {
    mc: "1.20.1",
    loader: LoaderKind::Forge,
    loader_version: Some("47.4.0"),
};

/// The manifest of `kotlinforforge-4.12.0-all.jar`.
const LIBRARY: &str = "Manifest-Version: 1.0\r\n\
    Automatic-Module-Name: thedarkcolour.kotlinforforge\r\nFMLModType: LIBRARY\r\n\r\n";

/// A `mods.toml` with a mod and its mandatory dependencies.
fn mods_toml(id: &str, version: &str, deps: &[(&str, &str)]) -> String {
    let mut s = format!("[[mods]]\nmodId=\"{id}\"\nversion=\"{version}\"\n");
    for (dep, range) in deps {
        s += &format!(
            "[[dependencies.{id}]]\nmodId=\"{dep}\"\nmandatory=true\nversionRange=\"{range}\"\n"
        );
    }
    s
}

fn forge(file: &str, id: &str, version: &str, deps: &[(&str, &str)]) -> JarMeta {
    let toml = mods_toml(id, version, deps);
    read(file, jar(&[("META-INF/mods.toml", toml.as_bytes())]))
}

/// A jar without mods of its own that carries others with jarjar.
fn jarjar(manifest: &str, nested: &[(&str, &[u8])]) -> Vec<u8> {
    let jars: Vec<_> = nested.iter().map(|(p, _)| json!({"path": p})).collect();
    let list = json!({ "jars": jars }).to_string();
    let mut files: Vec<(&str, &[u8])> = vec![
        ("META-INF/MANIFEST.MF", manifest.as_bytes()),
        ("META-INF/jarjar/metadata.json", list.as_bytes()),
    ];
    files.extend(nested);
    jar(&files)
}

/// `kotlinforforge-<version>-all.jar`: the mod is only in the nested `kffmod`.
fn kotlin_for_forge(version: &str) -> Vec<u8> {
    let toml = mods_toml("kotlinforforge", version, &[("minecraft", "[1.19.3,1.21)")]);
    let kffmod = jar(&[("META-INF/mods.toml", toml.as_bytes())]);
    let kfflib = jar(&[("META-INF/MANIFEST.MF", b"FMLModType: GAMELIBRARY\r\n")]);
    jarjar(
        LIBRARY,
        &[
            ("META-INF/jarjar/kfflib.jar", &kfflib),
            ("META-INF/jarjar/kffmod.jar", &kffmod),
        ],
    )
}

/// Kotlin for Forge (Better MC BMC4 v59): the outer jar is a library without `mods.toml` and
/// the mod is in one of its nested jars.
#[test]
fn a_library_jar_provides_the_mods_that_it_carries() {
    let kff = read("kotlinforforge-4.12.0-all.jar", kotlin_for_forge("4.12.0"));
    let needs = |range| forge("needs.jar", "needs", "1.0", &[("kotlinforforge", range)]);
    assert!(check(&[needs("[4,)"), kff.clone()], &FORGE_1_20_1, &[]).is_empty());

    // The version it carries is the one that is looked at.
    let ds = check(&[needs("[5,)"), kff.clone()], &FORGE_1_20_1, &[]);
    assert_eq!(kinds(&ds), ["dependency_version_mismatch"]);
    assert_eq!(ds[0].params["actual"], "4.12.0");
    assert_eq!(ds[0].params["mod_file"], "kotlinforforge-4.12.0-all.jar");

    // Disabled, or for another Minecraft, it does not count.
    let off = read_archive(
        Cursor::new(kotlin_for_forge("4.12.0")),
        "kotlinforforge-4.12.0-all.jar.disabled",
        false,
    );
    assert_eq!(
        kinds(&check(&[needs("[4,)"), off], &FORGE_1_20_1, &[])),
        ["missing_dependency"]
    );
    let t = Target {
        mc: "1.21.1",
        ..FORGE_1_20_1
    };
    let ds = check(std::slice::from_ref(&kff), &t, &[]);
    assert_eq!(kinds(&ds), ["dependency_version_mismatch"]);
    assert_eq!(
        ds[0].culprit.as_deref(),
        Some("kotlinforforge-4.12.0-all.jar")
    );
}

/// Forge groups the copies of a library by its module name, and those of a nested mod apart:
/// it takes one and the game starts.
#[test]
fn a_library_jar_is_only_a_duplicate_of_another_copy_of_itself() {
    let new = read("kff-4.12.0-all.jar", kotlin_for_forge("4.12.0"));
    let old = read("kff-4.9.0-all.jar", kotlin_for_forge("4.9.0"));
    let ds = check(&[new.clone(), old], &FORGE_1_20_1, &[]);
    assert_eq!(kinds(&ds), ["duplicate_mods"]);
    assert_eq!(
        ds[0].fix,
        Some(FixAction::DisableMod {
            file_name: "kff-4.9.0-all.jar".into()
        })
    );

    let alone = forge("kffmod.jar", "kotlinforforge", "4.12.0", &[]);
    assert!(check(&[new, alone], &FORGE_1_20_1, &[]).is_empty());
}

/// Forge does not load a jar without `mods.toml` nor `FMLModType`, nor what it carries. Nested
/// in a mod it does: there it is a library by default.
#[test]
fn a_jar_without_mods_only_counts_if_forge_loads_it() {
    let inner = jar(&[(
        "META-INF/mods.toml",
        mods_toml("dep", "2.0", &[]).as_bytes(),
    )]);
    let plain = jarjar(
        "Manifest-Version: 1.0\r\n",
        &[("META-INF/jarjar/dep.jar", &inner)],
    );
    assert!(mods(&read("plain.jar", plain.clone())).is_empty());

    let list = json!({"jars": [{"path": "META-INF/jarjar/lib.jar"}]}).to_string();
    let toml = mods_toml("main", "1.0", &[("dep", "[2,)")]);
    let main = read(
        "main.jar",
        jar(&[
            ("META-INF/mods.toml", toml.as_bytes()),
            ("META-INF/jarjar/metadata.json", list.as_bytes()),
            ("META-INF/jarjar/lib.jar", &plain),
        ]),
    );
    assert_eq!(mods(&main).len(), 1);
    assert_eq!(mods(&main)[0].id, "main");
    assert!(check(&[main], &FORGE_1_20_1, &[]).is_empty());
}

/// With several mods inside, all are provided and none of their rules are taken as the jar's. A
/// jar without a module name is known by its file.
#[test]
fn a_library_jar_with_several_mods_provides_them_all() {
    let a = jar(&[(
        "META-INF/mods.toml",
        mods_toml("a", "1.0", &[("missing", "[1,)")]).as_bytes(),
    )]);
    let b = jar(&[("META-INF/mods.toml", mods_toml("b", "2.0", &[]).as_bytes())]);
    let neo = jar(&[(
        "META-INF/neoforge.mods.toml",
        mods_toml("c", "3.0", &[]).as_bytes(),
    )]);
    let lib = read(
        "lib.jar",
        jarjar(
            "FMLModType: GAMELIBRARY\r\nImplementation-Version: 9.1\r\n",
            &[("a.jar", &a), ("b.jar", &b), ("neo.jar", &neo)],
        ),
    );
    let ms = mods(&lib);
    assert_eq!(ms.len(), 2, "one for each loader: {ms:?}");
    assert_eq!(
        (ms[0].id.as_str(), ms[0].version.as_str()),
        ("lib.jar", "9.1")
    );
    assert_eq!(ms[0].format, MetaFormat::Forge);
    assert_eq!(
        ms[0].provides,
        [("a".into(), "1.0".into()), ("b".into(), "2.0".into())]
    );
    assert_eq!(ms[1].format, MetaFormat::NeoForge);
    let needs = forge("needs.jar", "needs", "1.0", &[("a", "[1,)"), ("b", "[2,)")]);
    assert!(check(&[needs, lib], &FORGE_1_20_1, &[]).is_empty());
}

/// Better MC BMC4 v59: `aether-1.20.1-1.5.2-neoforge.jar` takes its version from the manifest,
/// and Forge accepts it for every range that the pack asks for (checked with maven-artifact
/// 3.8.5, the one it uses). `[1.20.1,]` and `[1.20.1-,)` were criticals here.
#[test]
fn a_version_that_starts_with_the_one_of_minecraft_is_not_a_prerelease() {
    let aether = read(
        "aether-1.20.1-1.5.2-neoforge.jar",
        jar(&[
            (
                "META-INF/MANIFEST.MF",
                b"Implementation-Version: 1.20.1-1.5.2-neoforge\r\n",
            ),
            (
                "META-INF/mods.toml",
                mods_toml("aether", "${file.jarVersion}", &[]).as_bytes(),
            ),
        ]),
    );
    let ask = |range| {
        let addon = forge("addon.jar", "addon", "1.0", &[("aether", range)]);
        check(&[addon, aether.clone()], &FORGE_1_20_1, &[])
    };
    for range in [
        "[1.20.1-1.0.0-beta.1-forge,)",
        "[1.5.0,)",
        "[1.0.0-beta.6,)",
        "[1.0.0,)",
        "[1.20.1,]",
        "[1.20.1-1.0.0-beta.1.2-neoforge,)",
        "[1.20.1-,)",
    ] {
        assert!(ask(range).is_empty(), "{range}: {:?}", ask(range));
    }
    // Forge does reject these.
    for range in ["[1.20.1]", "[1.20.1-1.6,)", "[1.20.2,)"] {
        assert_eq!(
            kinds(&ask(range)),
            ["dependency_version_mismatch"],
            "{range}"
        );
    }
}

/// The classes of Kotlin for Forge are used by every Kotlin mod: a crash that goes through them
/// does not blame the library.
#[test]
fn a_library_jar_is_not_the_owner_of_its_classes() {
    let JarMeta::Mods { mods, packages } = read("kff-all.jar", {
        let kffmod = jar(&[(
            "META-INF/mods.toml",
            mods_toml("kotlinforforge", "4.12.0", &[]).as_bytes(),
        )]);
        jarjar(
            LIBRARY,
            &[
                ("META-INF/jarjar/kffmod.jar", &kffmod),
                ("kotlinx/serialization/json/Json.class", b"\xca\xfe"),
            ],
        )
    }) else {
        panic!("broken jar");
    };
    assert_eq!(mods.len(), 1);
    assert!(packages.is_empty(), "{packages:?}");
}

/// Forge does load a library or a service that carries something of Fabric: it is not a mod for
/// another loader.
#[test]
fn a_library_jar_with_only_a_fabric_mod_says_nothing() {
    let inner = fabric_jar(json!({"id": "shared", "version": "1.0"}));
    let service = read(
        "service.jar",
        jarjar(LIBRARY, &[("META-INF/jarjar/shared.jar", &inner)]),
    );
    assert!(check(&[service], &FORGE_1_20_1, &[]).is_empty());
}

/// Of two copies, Forge keeps the newest for Maven: with another order, the one that is left
/// here did not satisfy a range that the game accepts.
#[test]
fn of_two_copies_the_newest_for_maven_counts() {
    for (new, old) in [
        ("1.20.1-2.0.0", "1.20.1-2.0.0-beta"),
        ("2.0.0-hotfix", "2.0.0"),
    ] {
        let range = format!("[{new},)");
        let jars = [
            forge("a.jar", "lib", new, &[]),
            forge("b.jar", "lib", old, &[]),
            forge("addon.jar", "addon", "1.0", &[("lib", &range)]),
        ];
        let ds = check(&jars, &FORGE_1_20_1, &[]);
        assert_eq!(kinds(&ds), ["duplicate_mods"], "{new} and {old}");
        assert_eq!(
            ds[0].fix,
            Some(FixAction::DisableMod {
                file_name: "b.jar".into()
            })
        );
    }
}
