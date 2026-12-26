//! What the loader reads or accepts and the Doctor did not: packs that open a world were told that
//! a mod was missing or that two of them clash.

use super::*;

fn target<'a>(loader: LoaderKind, mc: &'a str, version: &'a str) -> Target<'a> {
    Target {
        mc,
        loader,
        loader_version: Some(version),
    }
}

const FORGE_1_16_5: Target = Target {
    mc: "1.16.5",
    loader: LoaderKind::Forge,
    loader_version: Some("36.2.42"),
};

const FORGE_1_20_1: Target = Target {
    mc: "1.20.1",
    loader: LoaderKind::Forge,
    loader_version: Some("47.4.0"),
};

/// The table of a dependency, mandatory in Forge and in NeoForge.
fn dep(owner: &str, id: &str, range: &str) -> String {
    format!(
        "[[dependencies.{owner}]]\nmodId=\"{id}\"\nmandatory=true\ntype=\"required\"\n\
         versionRange=\"{range}\"\n"
    )
}

fn mod_toml(id: &str, version: &str, rest: &str) -> String {
    format!("[[mods]]\nmodId=\"{id}\"\nversion=\"{version}\"\n{rest}")
}

/// A mod with the file that the loader of `t` reads.
fn mod_for(t: &Target, file: &str, toml: &str, extra: &[(&str, &[u8])]) -> JarMeta {
    let old = t.loader == LoaderKind::Forge || is_before(t.mc, "1.20.5");
    let name = if old {
        "META-INF/mods.toml"
    } else {
        "META-INF/neoforge.mods.toml"
    };
    let mut entries = vec![(name, toml.as_bytes())];
    entries.extend(extra);
    read_for(file, &entries, t)
}

// --- Line breaks inside a string ----------------------------------------------------------

/// Is the mod `x` of this `mods.toml` there in an instance of `t`?
fn reads(t: &Target, toml: &str) -> bool {
    is_present(&[mod_for(t, "x.jar", toml, &[])], t, "x")
}

const RAW_LINE_BREAK: &str = "[[mods]]\nmodId=\"x\"\nversion=\"1.0\"\n\
    credits=\"\r\nThanks to all,\nand to you\"\n#optional\nauthors=\"b\"\n";

/// Forge up to 1.17.1 accepts a raw line break inside a text; the one of 1.18, and NeoForge, stop
/// the game with it.
#[test]
fn a_raw_line_break_in_a_toml_text_is_read_where_forge_reads_it() {
    for (mc, forge) in [
        ("1.13.2", "25.0.223"),
        ("1.16.5", "36.2.42"),
        ("1.17.1", "37.1.1"),
    ] {
        let t = target(LoaderKind::Forge, mc, forge);
        assert!(reads(&t, RAW_LINE_BREAK), "{mc}");
        let addon = mod_toml("addon", "1.0", &dep("addon", "x", "[1.0,)"));
        let jars = [
            mod_for(&t, "x.jar", RAW_LINE_BREAK, &[]),
            mod_for(&t, "addon.jar", &addon, &[]),
        ];
        assert_eq!(kinds(&check(&jars, &t, &[])), [""; 0], "{mc}");
    }
    for t in [
        target(LoaderKind::Forge, "1.18", "38.0.17"),
        FORGE_1_20_1,
        target(LoaderKind::NeoForge, "1.20.1", "47.1.106"),
        target(LoaderKind::NeoForge, "1.21.1", "21.1.200"),
    ] {
        assert!(!reads(&t, RAW_LINE_BREAK), "{} {}", t.loader.as_str(), t.mc);
    }
}

/// What that Forge rejects too.
#[test]
fn a_broken_toml_is_still_not_read_by_an_old_forge() {
    for rest in [
        // A text that is never closed takes the next one with it.
        "a=\"x\nb=\"y\"\n",
        "a=\"x\\\ny\"\n",
        "a=\"x\ny\"\na=\"z\"\n",
        "a=\"x\ny\n",
    ] {
        assert!(!reads(&FORGE_1_16_5, &mod_toml("x", "1.0", rest)), "{rest}");
    }
}

/// The quotes of a comment or of a block do not open a text, and the others still do.
#[test]
fn quotes_that_open_nothing_do_not_confuse_the_line_breaks() {
    for rest in [
        "# don't, it's 5\" wide\na=\"x\ny\"\n",
        "a='''\nit's \"here\n# '' '''\nb=\"x\ny\"\n",
        "a=\"\"\"\n\"one\" \\\"\"\"\n# it's\"\"\"\"\nb=\"x\ny\"\n",
        "a=\"\" # it's\nb='\"'\nc=\"\\\"\n# '\"\n",
        "a='x\ny'\n",
    ] {
        let toml = mod_toml("x", "1.0", rest);
        assert!(reads(&FORGE_1_16_5, &toml), "{rest}");
    }
}

// --- Other versions that the loader accepts -----------------------------------------------

/// The kinds of a mod that asks for `id` in `range`.
fn asking(t: &Target, id: &str, range: &str) -> Vec<String> {
    let toml = mod_toml("x", "1.0", &dep("x", id, range));
    let ds = check(&[mod_for(t, "x.jar", &toml, &[])], t, &[]);
    ds.into_iter().map(|d| d.kind).collect()
}

/// FML's `VersionSupportMatrix`, that of each version.
#[test]
fn the_other_versions_that_each_loader_accepts() {
    let forge = |mc, version| target(LoaderKind::Forge, mc, version);
    let neoforge = |mc, version| target(LoaderKind::NeoForge, mc, version);
    let old_1_16_4 = forge("1.16.4", "35.0.18");
    for (t, id, range) in [
        (&FORGE_1_16_5, "minecraft", "[1.16.4]"),
        (&FORGE_1_16_5, "minecraft", "[1.16.3]"),
        (&FORGE_1_16_5, "forge", "[35.1.37]"),
        (&FORGE_1_16_5, "forge", "[34.1.42]"),
        (&old_1_16_4, "minecraft", "[1.16.3]"),
        (&old_1_16_4, "forge", "[34.1.42]"),
        (&neoforge("1.21.8", "21.8.47"), "minecraft", "[1.21.7]"),
        (&neoforge("1.21.8", "21.8.47"), "neoforge", "[21.7.26-beta]"),
    ] {
        assert_eq!(asking(t, id, range), [""; 0], "{}: {id} {range}", t.mc);
    }
    for (t, id, range) in [
        (&FORGE_1_16_5, "minecraft", "[1.16.2]"),
        (&FORGE_1_16_5, "minecraft", "[1.15.2]"),
        (&old_1_16_4, "minecraft", "[1.16.2]"),
        (&forge("1.17.1", "37.1.1"), "minecraft", "[1.16.5]"),
        (&forge("1.21.4", "54.1.0"), "minecraft", "[1.21]"),
        (&neoforge("1.21.8", "21.8.47"), "minecraft", "[1.21.6]"),
        (&neoforge("1.21.10", "21.10.50"), "minecraft", "[1.21.7]"),
    ] {
        let found = asking(t, id, range);
        assert_eq!(
            found,
            ["dependency_version_mismatch"],
            "{}: {id} {range}",
            t.mc
        );
    }
    // The table of 1.16.4 does not have the one that its own last versions are.
    assert_eq!(
        asking(&old_1_16_4, "forge", "[35.1.37]"),
        ["loader_too_old"]
    );
}

// --- Incompatible with one of the copies --------------------------------------------------

/// A mod that carries `curios` nested.
fn carries(t: &Target, file: &str, id: &str, own: &str, curios: &str) -> JarMeta {
    if t.loader == LoaderKind::Forge {
        let inner = jar(&[(
            "META-INF/mods.toml",
            mod_toml("curios", curios, "").as_bytes(),
        )]);
        let list = json!({"jars": [{"path": "curios.jar"}]}).to_string();
        let extra = [
            ("META-INF/jarjar/metadata.json", list.as_bytes()),
            ("curios.jar", &inner[..]),
        ];
        return mod_for(t, file, &mod_toml(id, own, ""), &extra);
    }
    let inner = fabric_jar(json!({"id": "curios", "version": curios}));
    let outer = json!({"id": id, "version": own, "jars": [{"file": "curios.jar"}]});
    let outer = outer.to_string();
    read(
        file,
        jar(&[
            ("fabric.mod.json", outer.as_bytes()),
            ("curios.jar", &inner),
        ]),
    )
}

fn curios(t: &Target, version: &str) -> JarMeta {
    if t.loader == LoaderKind::Forge {
        return mod_for(t, "curios.jar", &mod_toml("curios", version, ""), &[]);
    }
    fabric("curios.jar", json!({"id": "curios", "version": version}))
}

/// Quark does not go with a Curios before 5.4.
fn quark(t: &Target) -> JarMeta {
    if t.loader == LoaderKind::Forge {
        let rule = "[[dependencies.quark]]\nmodId=\"curios\"\nmandatory=false\n\
            versionRange=\"[5.4.0,)\"\n";
        return mod_for(t, "quark.jar", &mod_toml("quark", "4.0", rule), &[]);
    }
    fabric(
        "quark.jar",
        json!({"id": "quark", "version": "4.0", "breaks": {"curios": "<5.4.0"}}),
    )
}

/// Medieval MC: Quark was said to clash with the old Curios that another mod carries, with the
/// new one in `mods/`, which is the only one that Forge loads.
#[test]
fn a_nested_copy_that_is_not_loaded_does_not_clash() {
    let fabric_t = target(LoaderKind::Fabric, "1.20.1", "0.16.10");
    let quilt = target(LoaderKind::Quilt, "1.20.1", "0.27.0");
    let clash = &["incompatible_mods"][..];
    let nothing = &[][..];
    for (t, top, nested, expected) in [
        (&FORGE_1_20_1, Some("5.11.0"), &["5.3.5"][..], nothing),
        (&FORGE_1_20_1, Some("5.3.5"), &["5.11.0"], clash),
        (&FORGE_1_20_1, Some("5.3.5"), &[], clash),
        (&FORGE_1_20_1, None, &["5.3.5", "5.3.1"], clash),
        (&FORGE_1_20_1, None, &["5.3.5", "5.11.0"], nothing),
        // Fabric can take any of them.
        (&fabric_t, Some("5.11.0"), &["5.3.5"], nothing),
        (&fabric_t, Some("5.3.5"), &["5.11.0"], nothing),
        (&fabric_t, Some("5.3.5"), &["5.3.1"], clash),
        // And leaves out one that is only nested, as Quilt does.
        (&fabric_t, None, &["5.3.5", "5.3.1"], nothing),
        (&fabric_t, None, &["5.3.5", "5.11.0"], nothing),
        (&quilt, None, &["5.3.5"], nothing),
        (&quilt, Some("5.11.0"), &["5.3.5"], clash),
    ] {
        let mut jars = vec![quark(t)];
        jars.extend(top.map(|v| curios(t, v)));
        for (i, v) in nested.iter().enumerate() {
            let id = format!("carrier{i}");
            jars.push(carries(t, &format!("{id}.jar"), &id, "1.0", v));
        }
        let ds = check(&jars, t, &[]);
        assert_eq!(
            kinds(&ds),
            expected,
            "{}: {top:?} {nested:?}",
            t.loader.as_str()
        );
        assert!(ds.iter().all(|d| d.severity == Severity::Critical));
    }
    // With a mod that needs it, it cannot be left out.
    for t in [&fabric_t, &quilt] {
        let user = json!({"id": "user", "version": "1.0", "depends": {"curios": "*"}});
        let jars = [
            quark(t),
            carries(t, "carrier.jar", "carrier", "1.0", "5.3.5"),
            fabric("user.jar", user),
        ];
        assert_eq!(kinds(&check(&jars, t, &[])), clash);
    }
}

/// The copy that a mod carries for itself counts too: it is the one that is loaded.
#[test]
fn the_copy_that_the_mod_itself_carries_can_be_the_one_loaded() {
    let t = target(LoaderKind::Fabric, "1.20.1", "0.16.10");
    let inner = fabric_jar(json!({"id": "curios", "version": "5.11.0"}));
    let quark = json!({"id": "quark", "version": "4.0", "breaks": {"curios": "<5.4.0"},
        "jars": [{"file": "curios.jar"}]});
    let quark = read(
        "quark.jar",
        jar(&[
            ("fabric.mod.json", quark.to_string().as_bytes()),
            ("curios.jar", &inner),
        ]),
    );
    assert_eq!(
        kinds(&check(&[quark, curios(&t, "5.3.5")], &t, &[])),
        [""; 0]
    );
}

// --- A jar that is only a service ---------------------------------------------------------

const SERVICE: &str = "META-INF/services/cpw.mods.modlauncher.api.ITransformationService";

/// Society: Sunlit Valley: the loader starts a jar with this service before it looks for mods and
/// never reads its `mods.toml`, so nobody checks what it asks for.
#[test]
fn what_a_jar_that_is_only_a_service_asks_for_does_not_count() {
    let rules = dep("checker", "absent", "[1,)") + &dep("checker", "minecraft", "[1.1]");
    let toml = mod_toml("checker", "1.0", &rules);
    let service = [(SERVICE, &b"some.mod.Service\n"[..])];
    let forge = |mc, version| target(LoaderKind::Forge, mc, version);
    let neoforge = |mc, version| target(LoaderKind::NeoForge, mc, version);
    for t in [
        forge("1.15.2", "31.2.57"),
        FORGE_1_16_5,
        FORGE_1_20_1,
        forge("1.21.11", "61.0.0"),
        neoforge("1.20.1", "47.1.106"),
        neoforge("1.21.8", "21.8.47"),
    ] {
        let name = format!("{} {}", t.loader.as_str(), t.mc);
        // Another mod can need it.
        let user = mod_toml("user", "1.0", &dep("user", "checker", "[1,)"));
        let jars = [
            mod_for(&t, "checker.jar", &toml, &service),
            mod_for(&t, "user.jar", &user, &[]),
        ];
        assert_eq!(kinds(&check(&jars, &t, &[])), [""; 0], "{name}");
    }

    let toml = mod_toml("checker", "1.0", &dep("checker", "absent", "[1,)"));
    let other = [(
        "META-INF/services/java.sql.Driver",
        &b"some.mod.Service\n"[..],
    )];
    for (t, extra) in [
        (FORGE_1_20_1, &[][..]),
        (FORGE_1_20_1, &other),
        (forge("1.14.4", "28.2.26"), &service),
        // Since 1.21.9 NeoForge does not look at it.
        (neoforge("1.21.9", "21.9.16"), &service),
        (neoforge("1.21.11", "21.11.38"), &service),
    ] {
        let jars = [mod_for(&t, "checker.jar", &toml, extra)];
        let name = format!("{} {}", t.loader.as_str(), t.mc);
        assert_eq!(
            kinds(&check(&jars, &t, &[])),
            ["missing_dependency"],
            "{name}"
        );
    }
}

/// Hope and Despair, Dominated by Fear: I18nUpdateMod and CustomSkinLoader only declare a mod of
/// Fabric, and their service starts them in Forge. They were said to be for another loader, with
/// a game that starts without them.
#[test]
fn a_service_with_only_the_metadata_of_fabric_is_not_for_another_loader() {
    let fabric = json!({"id": "a", "version": "1", "depends": {"fabricloader": "*"}}).to_string();
    let quilt =
        json!({"schema_version": 1, "quilt_loader": {"id": "a", "version": "1"}}).to_string();
    let metadata = [
        ("fabric.mod.json", fabric.as_bytes()),
        ("quilt.mod.json", quilt.as_bytes()),
    ];
    let service = [
        metadata[0],
        metadata[1],
        (SERVICE, &b"some.mod.Service\n"[..]),
    ];
    for (loader, mc, version, starts) in [
        (LoaderKind::Forge, "1.16.5", "36.2.42", true),
        (LoaderKind::Forge, "1.19.2", "43.3.9", true),
        (LoaderKind::Forge, "1.20.1", "47.4.13", true),
        (LoaderKind::NeoForge, "1.20.1", "47.1.106", true),
        (LoaderKind::NeoForge, "1.21.1", "21.1.200", true),
        (LoaderKind::Forge, "1.14.4", "28.2.26", false),
        // Since 1.21.9 NeoForge does not look at it.
        (LoaderKind::NeoForge, "1.21.9", "21.9.16", false),
    ] {
        let t = target(loader, mc, version);
        let name = format!("{} {mc}", loader.as_str());
        // Another mod can need it.
        let user = mod_toml("user", "1.0", &dep("user", "a", "[1,)"));
        let found = |entries: &[(&str, &[u8])]| {
            let jars = [
                read_for("a.jar", entries, &t),
                mod_for(&t, "user.jar", &user, &[]),
            ];
            check(&jars, &t, &[])
        };
        let foreign = found(&metadata);
        assert!(kinds(&foreign).contains(&"wrong_loader_mod"), "{name}");
        let expected = if starts { vec![] } else { foreign };
        assert_eq!(kinds(&found(&service)), kinds(&expected), "{name}");
    }
}

/// Only the loader starts it, and only from `mods/`.
#[test]
fn a_service_of_another_loader_or_nested_does_not_count() {
    let meta = json!({"id": "a", "version": "1", "depends": {"absent": "*"}}).to_string();
    let service = (SERVICE, &b"some.mod.Service\n"[..]);
    for loader in [LoaderKind::Fabric, LoaderKind::Quilt] {
        let t = target(loader, "1.20.1", "0.27.0");
        let entries = [("fabric.mod.json", meta.as_bytes()), service];
        let jars = [read_for("a.jar", &entries, &t)];
        assert_eq!(kinds(&check(&jars, &t, &[])), ["missing_dependency"]);
    }

    let inner = jar(&[service]);
    let list = json!({"jars": [{"path": "inner.jar"}]}).to_string();
    let toml = mod_toml("a", "1.0", &dep("a", "absent", "[1,)"));
    let extra = [
        ("META-INF/jarjar/metadata.json", list.as_bytes()),
        ("inner.jar", &inner[..]),
    ];
    let jars = [mod_for(&FORGE_1_20_1, "a.jar", &toml, &extra)];
    assert_eq!(
        kinds(&check(&jars, &FORGE_1_20_1, &[])),
        ["missing_dependency"]
    );
}

// --- A mod that needs a newer loader ------------------------------------------------------

/// The Farm: Farmer's Delight needs a newer Fabric, and its addon was told that Farmer's Delight
/// was not installed.
#[test]
fn a_mod_that_only_needs_a_newer_loader_is_there_for_the_others() {
    let t = target(LoaderKind::Fabric, "1.19.2", "0.14.10");
    let delight = |depends| {
        fabric(
            "delight.jar",
            json!({"id": "farmersdelight", "version": "1.3.10", "depends": depends}),
        )
    };
    let addon = fabric(
        "addon.jar",
        json!({"id": "expandeddelight", "version": "0.2.5", "depends": {"farmersdelight": "*"}}),
    );
    let jars = [
        addon.clone(),
        delight(json!({"fabricloader": ">=0.14.19", "minecraft": "1.19.2"})),
    ];
    assert_eq!(kinds(&check(&jars, &t, &[])), ["loader_too_old"]);

    // Not there, or made for another Minecraft: it does not count.
    let ds = check(std::slice::from_ref(&addon), &t, &[]);
    assert_eq!(kinds(&ds), ["missing_dependency"]);
    let jars = [
        addon,
        delight(json!({"fabricloader": ">=0.14.19", "minecraft": "1.20.1"})),
    ];
    let ds = check(&jars, &t, &[]);
    assert!(kinds(&ds).contains(&"missing_dependency"), "{ds:?}");
}

/// Distantly Optimized: Sodium 0.6 carries an Indium that is only its name, and Fabric takes that
/// one instead of the one in `mods/`, which asks for an old Sodium.
#[test]
fn fabric_takes_the_nested_copy_when_the_other_does_not_fit() {
    let t = target(LoaderKind::Fabric, "1.21.1", "0.16.10");
    let indium = || {
        fabric(
            "indium.jar",
            json!({"id": "indium", "version": "1.0.35", "depends": {"sodium": "0.5.11"}}),
        )
    };
    let sodium = |id: &str| {
        let inner = fabric_jar(json!({"id": id, "version": "1.0.36"}));
        let outer = json!({"id": "sodium", "version": "0.6.9", "jars": [{"file": "inner.jar"}]});
        let outer = outer.to_string();
        read(
            "sodium.jar",
            jar(&[("fabric.mod.json", outer.as_bytes()), ("inner.jar", &inner)]),
        )
    };
    let ds = check(&[indium(), sodium("indium")], &t, &[]);
    assert_eq!(kinds(&ds), [""; 0]);
    // Without that copy, the one in `mods/` is the only one.
    let ds = check(&[indium(), sodium("other")], &t, &[]);
    assert_eq!(kinds(&ds), ["dependency_version_mismatch"]);
    let ds = check(&[indium()], &t, &[]);
    assert_eq!(kinds(&ds), ["missing_dependency"]);
}

/// Tinkers' Construct: the NeoForge of 1.20.1 reads the file of Forge, and that of NeoForge is for
/// 1.20.5 and later.
#[test]
fn neoforge_reads_its_own_file_since_it_has_one() {
    let old = mod_toml("x", "1.0", &dep("x", "minecraft", "[1.17,1.20.4]"));
    let new = mod_toml("x", "1.0", &dep("x", "minecraft", "[1.20.5,1.21.5]"));
    let both = [
        ("META-INF/mods.toml", old.as_bytes()),
        ("META-INF/neoforge.mods.toml", new.as_bytes()),
    ];
    for (mc, neoforge) in [
        ("1.20.1", "47.1.106"),
        ("1.20.4", "20.4.237"),
        ("1.20.5", "20.5.21-beta"),
        ("1.21.1", "21.1.200"),
    ] {
        let t = target(LoaderKind::NeoForge, mc, neoforge);
        assert_eq!(
            kinds(&check(&[read_for("x.jar", &both, &t)], &t, &[])),
            [""; 0],
            "{mc}"
        );
    }
}

/// Koremods has no mods of its own for Forge: it is a service, and says in its manifest which jar
/// it hands over.
#[test]
fn the_mod_that_koremods_hands_over_is_there() {
    let inner = jar(&[(
        "META-INF/mods.toml",
        mod_toml("koremods", "1.0.0", "").as_bytes(),
    )]);
    let user = mod_toml("user", "1.0", &dep("user", "koremods", "[0.6,)"));
    let manifest = b"Manifest-Version: 1.0\nAdditional-Dependencies-Mod: mod.jar\n";
    let locator = "META-INF/services/net.minecraftforge.forgespi.locating.IModLocator";
    let kinds_with = |extra: &[(&str, &[u8])]| {
        let mut entries = vec![
            ("META-INF/MANIFEST.MF", &manifest[..]),
            ("mod.jar", &inner[..]),
        ];
        entries.extend(extra);
        let jars = [
            read_for("koremods.jar", &entries, &FORGE_1_20_1),
            mod_for(&FORGE_1_20_1, "user.jar", &user, &[]),
        ];
        let ds = check(&jars, &FORGE_1_20_1, &[]);
        ds.into_iter().map(|d| d.kind).collect::<Vec<_>>()
    };
    assert_eq!(kinds_with(&[(locator, b"some.mod.Locator\n")]), [""; 0]);
    // Nobody hands it over.
    assert_eq!(kinds_with(&[]), ["missing_dependency"]);
}

// --- Copies that do not save the game -----------------------------------------------------

const FABRIC_1_20_1: Target = Target {
    mc: "1.20.1",
    loader: LoaderKind::Fabric,
    loader_version: Some("0.16.10"),
};

const QUILT_1_20_1: Target = Target {
    mc: "1.20.1",
    loader: LoaderKind::Quilt,
    loader_version: Some("0.27.0"),
};

/// A mod of Fabric that carries those others.
fn carrying(file: &str, mut meta: serde_json::Value, inner: &[serde_json::Value]) -> JarMeta {
    let names: Vec<_> = (0..inner.len()).map(|i| format!("n{i}.jar")).collect();
    meta["jars"] = names.iter().map(|n| json!({"file": n})).collect();
    let meta = meta.to_string();
    let jars: Vec<_> = inner.iter().map(|m| fabric_jar(m.clone())).collect();
    let mut entries = vec![("fabric.mod.json", meta.as_bytes())];
    entries.extend(names.iter().zip(&jars).map(|(n, j)| (n.as_str(), &j[..])));
    read(file, jar(&entries))
}

/// The copy in `mods/` asks for something that is not there, and the nested one is no way out.
#[test]
fn a_nested_copy_that_does_not_load_either_hides_nothing() {
    let t = FABRIC_1_20_1;
    let x = || {
        fabric(
            "x.jar",
            json!({"id": "x", "version": "2.0", "depends": {"y": "*"}}),
        )
    };
    let carrier = |inner| carrying("b.jar", json!({"id": "b", "version": "1"}), &[inner]);
    let good = carrier(json!({"id": "x", "version": "1.0"}));
    assert_eq!(kinds(&check(&[x(), good.clone()], &t, &[])), [""; 0]);
    // It asks for the same.
    let same = carrier(json!({"id": "x", "version": "1.0", "depends": {"y": "*"}}));
    assert_eq!(kinds(&check(&[x(), same], &t, &[])), ["missing_dependency"]);
    let other_game = json!({"id": "x", "version": "1.0", "depends": {"minecraft": "1.16.5"}});
    let other_game = check(&[x(), carrier(other_game)], &t, &[]);
    assert_eq!(kinds(&other_game), ["missing_dependency"]);
    // Another mod does not accept it.
    let user = json!({"id": "a", "version": "1", "depends": {"x": ">=2"}});
    let ds = check(&[x(), good, fabric("a.jar", user)], &t, &[]);
    assert_eq!(kinds(&ds), ["missing_dependency"]);
    assert_eq!(ds[0].culprit.as_deref(), Some("y"));
}

/// Sodium says that it is Indium too: it is there, and Fabric and Quilt cannot leave it out.
#[test]
fn what_a_mod_provides_is_not_nested() {
    for t in [FABRIC_1_20_1, QUILT_1_20_1] {
        let sodium = json!({"id": "sodium", "version": "0.8.0", "provides": ["indium"]});
        let breaks = json!({"id": "old", "version": "1", "breaks": {"indium": "*"}});
        let mut jars = vec![fabric("sodium.jar", sodium), fabric("old.jar", breaks)];
        let name = t.loader.as_str();
        assert_eq!(
            kinds(&check(&jars, &t, &[])),
            ["incompatible_mods"],
            "{name}"
        );
        // Neither with a copy that goes with it.
        let breaks = json!({"id": "old", "version": "1", "breaks": {"indium": "<1"}});
        jars[1] = fabric("old.jar", breaks);
        let indium = json!({"id": "indium", "version": "1.0"});
        jars.push(carrying(
            "b.jar",
            json!({"id": "b", "version": "1"}),
            &[indium],
        ));
        assert_eq!(
            kinds(&check(&jars, &t, &[])),
            ["incompatible_mods"],
            "{name}"
        );
    }
}

/// There is a copy that goes with Quark, but it is not the one that the game loads.
#[test]
fn a_copy_that_cannot_be_the_loaded_one_does_not_save_the_game() {
    // Another mod only accepts the one that clashes.
    let t = FABRIC_1_20_1;
    let user = json!({"id": "user", "version": "1", "depends": {"curios": "<5.4.0"}});
    let jars = [
        quark(&t),
        curios(&t, "5.3.5"),
        carries(&t, "carrier.jar", "carrier", "1.0", "5.11.0"),
        fabric("user.jar", user),
    ];
    assert_eq!(kinds(&check(&jars, &t, &[])), ["incompatible_mods"]);

    // Forge takes the newest of the nested ones.
    let t = FORGE_1_20_1;
    let rule = "[[dependencies.quark]]\nmodId=\"curios\"\nmandatory=false\n\
        versionRange=\"[5,5.10)\"\n";
    let jars = [
        mod_for(&t, "quark.jar", &mod_toml("quark", "4.0", rule), &[]),
        carries(&t, "a.jar", "a", "1.0", "5.3.5"),
        carries(&t, "b.jar", "b", "1.0", "5.11.0"),
    ];
    assert_eq!(kinds(&check(&jars, &t, &[])), ["incompatible_mods"]);
}

/// Fabric and Quilt can leave out what is nested, but not what the mods in `mods/` end up asking for.
#[test]
fn what_a_nested_mod_needs_cannot_be_left_out() {
    let curios = json!({"id": "curios", "version": "5.3.5"});
    let middle = json!({"id": "middle", "version": "1", "depends": {"curios": "*"}});
    for t in [FABRIC_1_20_1, QUILT_1_20_1] {
        let found = |depends| {
            let meta = json!({"id": "carrier", "version": "1", "depends": depends});
            let carrier = carrying("carrier.jar", meta, &[middle.clone(), curios.clone()]);
            let ds = check(&[quark(&t), carrier], &t, &[]);
            ds.into_iter().map(|d| d.kind).collect::<Vec<_>>()
        };
        assert_eq!(found(json!({"middle": "*"})), ["incompatible_mods"]);
        // Nobody needs the one that needs it.
        assert_eq!(found(json!({})), [""; 0]);
    }
}

/// `conflicts` only warns, about the copy that is loaded.
#[test]
fn a_nested_mod_with_problems_still_has_its_warning() {
    let t = FABRIC_1_20_1;
    let picky = json!({"id": "picky", "version": "1", "conflicts": {"curios": "<5.4.0"}});
    let jars = [
        fabric("picky.jar", picky),
        carries(&t, "carrier.jar", "carrier", "1.0", "5.3.5"),
    ];
    let ds = check(&jars, &t, &[]);
    assert_eq!(kinds(&ds), ["incompatible_mods"]);
    assert_eq!(ds[0].severity, Severity::Warning);
}

/// Connector is a service too, and it hands over the mod that it carries: the loader does check what
/// that one asks for.
#[test]
fn the_mod_that_a_service_hands_over_is_checked() {
    let locator = "META-INF/services/net.neoforged.neoforgespi.locating.IDependencyLocator";
    let toml = mod_toml(
        "connector",
        "2.0",
        &dep("connector", "neoforge", "[21.1.97,)"),
    );
    let inner = jar(&[("META-INF/neoforge.mods.toml", toml.as_bytes())]);
    let fabric = json!({"id": "a", "version": "1"}).to_string();
    let entries = [
        (
            "META-INF/MANIFEST.MF",
            &b"Automatic-Module-Name: org.sinytra.connector\n"[..],
        ),
        (SERVICE, b"some.mod.Service\n"),
        (locator, b"some.mod.Locator\n"),
        (
            "META-INF/jarjar/metadata.json",
            br#"{"jars": [{"path": "mod.jar"}]}"#,
        ),
        ("mod.jar", &inner),
        ("fabric.mod.json", fabric.as_bytes()),
    ];
    // Also if the jar has the metadata of Fabric.
    for entries in [&entries[..5], &entries] {
        for (version, expected) in [("21.1.90", &["loader_too_old"][..]), ("21.1.200", &[])] {
            let t = target(LoaderKind::NeoForge, "1.21.1", version);
            let ds = check(&[read_for("connector.jar", entries, &t)], &t, &[]);
            assert_eq!(kinds(&ds), expected, "{version}");
        }
    }
}
