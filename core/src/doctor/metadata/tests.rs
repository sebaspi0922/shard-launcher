use std::io::{Cursor, Write};

use serde_json::json;

use super::*;

/// An in-memory jar with those files.
pub(crate) fn jar(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut w = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let opts = zip::write::SimpleFileOptions::default();
    for (name, data) in entries {
        w.start_file(*name, opts).unwrap();
        w.write_all(data).unwrap();
    }
    w.finish().unwrap().into_inner()
}

pub(crate) fn fabric_jar(meta: serde_json::Value) -> Vec<u8> {
    jar(&[("fabric.mod.json", meta.to_string().as_bytes())])
}

fn read(file: &str, bytes: Vec<u8>) -> JarMeta {
    read_archive(Cursor::new(bytes), file, true)
}

fn fabric(file: &str, meta: serde_json::Value) -> JarMeta {
    read(file, fabric_jar(meta))
}

fn mods(j: &JarMeta) -> &[ModMeta] {
    match j {
        JarMeta::Mods { mods, .. } => mods,
        JarMeta::Corrupt { .. } => panic!("jar roto"),
    }
}

const MC_26_3: Target = Target {
    mc: "26.3",
    loader: LoaderKind::Fabric,
    loader_version: Some("0.20.1"),
};

fn kinds(ds: &[Diagnosis]) -> Vec<&str> {
    ds.iter().map(|d| d.kind.as_str()).collect()
}

#[test]
fn lee_fabric_con_jars_anidados() {
    let inner = fabric_jar(json!({"id": "fabric-api-base", "version": "0.4.62"}));
    let outer = jar(&[
        (
            "fabric.mod.json",
            json!({
                "schemaVersion": 1, "id": "fabric-api", "version": "0.140.0+26.3",
                "name": "Fabric API", "provides": ["fabric"],
                "depends": {"fabricloader": ">=0.17", "minecraft": ["26.3", "26.3.1"]},
                "breaks": {"optifabric": "*"},
                "jars": [{"file": "META-INF/jars/base.jar"}]
            })
            .to_string()
            .as_bytes(),
        ),
        ("META-INF/jars/base.jar", &inner),
    ]);
    let j = read("fabric-api.jar", outer);
    let m = &mods(&j)[0];
    assert_eq!(
        (m.id.as_str(), m.format),
        ("fabric-api", MetaFormat::Fabric)
    );
    assert_eq!(m.file, "fabric-api.jar");
    assert!(
        m.provides
            .contains(&("fabric".into(), "0.140.0+26.3".into()))
    );
    assert!(
        m.provides
            .contains(&("fabric-api-base".into(), "0.4.62".into()))
    );
    assert_eq!(m.depends.len(), 2);
    assert_eq!(m.breaks[0].id, "optifabric");
    let mc = m.depends.iter().find(|d| d.id == "minecraft").unwrap();
    assert_eq!(mc.matches("26.3.1"), Some(true));
    assert_eq!(mc.matches("26.2"), Some(false));
}

#[test]
fn lee_mods_toml_de_forge_y_neoforge() {
    let forge = jar(&[
        (
            "META-INF/mods.toml",
            br#"
modLoader="javafml"
loaderVersion="[47,)"
[[mods]]
modId="jei"
version="${file.jarVersion}"
displayName="Just Enough Items"
[[dependencies.jei]]
modId="forge"
mandatory=true
versionRange="[47.1.3,)"
[[dependencies.jei]]
modId="minecraft"
mandatory=true
versionRange="[1.20.1,1.20.2)"
[[dependencies.jei]]
modId="optifine"
mandatory=false
versionRange="*"
"#,
        ),
        (
            "META-INF/MANIFEST.MF",
            b"Manifest-Version: 1.0\nImplementation-Version: 15.2.0.27\n",
        ),
    ]);
    let j = read("jei.jar", forge);
    let m = &mods(&j)[0];
    assert_eq!(m.format, MetaFormat::Forge);
    assert_eq!(m.version, "15.2.0.27");
    assert_eq!(m.name.as_deref(), Some("Just Enough Items"));
    let ids: Vec<&str> = m.depends.iter().map(|d| d.id.as_str()).collect();
    assert_eq!(ids, ["forge", "minecraft"]);

    let neo = jar(&[(
        "META-INF/neoforge.mods.toml",
        br#"
[[mods]]
modId="sodium"
version="0.6.0"
[[dependencies.sodium]]
modId="neoforge"
type="required"
versionRange="[21.1.0,)"
[[dependencies.sodium]]
modId="embeddium"
type="incompatible"
versionRange="*"
"#,
    )]);
    let j = read("sodium.jar", neo);
    let m = &mods(&j)[0];
    assert_eq!(m.format, MetaFormat::NeoForge);
    assert_eq!(m.depends[0].id, "neoforge");
    assert_eq!(m.breaks[0].id, "embeddium");
}

#[test]
fn lee_quilt() {
    let q = jar(&[(
        "quilt.mod.json",
        json!({"quilt_loader": {
            "id": "qmod", "version": "1.0.0",
            "depends": [
                "quilt_loader",
                {"id": "minecraft", "versions": ">=1.20"},
                {"id": "modmenu", "optional": true},
                {"id": "qsl", "versions": {"any": ["6.x", "7.x"]}}
            ],
            "breaks": [{"id": "oldmod", "versions": "<2"}]
        }})
        .to_string()
        .as_bytes(),
    )]);
    let j = read("qmod.jar", q);
    let m = &mods(&j)[0];
    let ids: Vec<&str> = m.depends.iter().map(|d| d.id.as_str()).collect();
    assert_eq!(ids, ["quilt_loader", "minecraft", "qsl"]);
    assert_eq!(m.depends[2].matches("7.1.0"), Some(true));
    assert_eq!(m.breaks[0].id, "oldmod");
}

#[test]
fn caso_real_sodium_beta_rompe_iris() {
    // Sodium 0.9.4-beta.2 declares `breaks iris <=1.12.0` and there is Iris 1.11.7.
    let jars = vec![
        fabric(
            "sodium-fabric-0.9.4-beta.2+mc26.3.jar",
            json!({"id": "sodium", "name": "Sodium", "version": "0.9.4-beta.2+mc26.3",
                   "depends": {"minecraft": "26.3"}, "breaks": {"iris": "<=1.12.0"}}),
        ),
        fabric(
            "iris-fabric-1.11.7+mc26.3.jar",
            json!({"id": "iris", "name": "Iris", "version": "1.11.7+mc26.3",
                   "depends": {"sodium": ">=0.9.3-beta.3"}}),
        ),
    ];
    let ds = check(
        &jars,
        &MC_26_3,
        &["sodium-fabric-0.9.4-beta.2+mc26.3.jar".into()],
    );
    assert_eq!(kinds(&ds), ["incompatible_mods"]);
    let d = &ds[0];
    assert_eq!(d.culprit.as_deref(), Some("sodium"));
    assert_eq!(d.severity, Severity::Critical);
    assert_eq!(
        d.fix,
        Some(FixAction::UpdateMod {
            mod_id: "sodium".into(),
            file_name: Some("sodium-fabric-0.9.4-beta.2+mc26.3.jar".into()),
        })
    );
    // Sodium 0.9.3-beta.3 no longer breaks it.
    let ok = vec![
        fabric(
            "sodium-0.9.3-beta.3.jar",
            json!({"id": "sodium", "version": "0.9.3-beta.3", "breaks": {"iris": "<=1.11.6"}}),
        ),
        jars[1].clone(),
    ];
    assert!(check(&ok, &MC_26_3, &[]).is_empty());
}

#[test]
fn falta_dependencia_salvo_si_la_trae_un_jar_anidado() {
    let needs = fabric(
        "modmenu.jar",
        json!({"id": "modmenu", "version": "17.0.0", "depends": {"fabric-screen-api-v1": "*"}}),
    );
    let ds = check(std::slice::from_ref(&needs), &MC_26_3, &[]);
    assert_eq!(kinds(&ds), ["missing_dependency"]);
    assert_eq!(
        ds[0].fix,
        Some(FixAction::InstallDependency {
            mod_id: "fabric-screen-api-v1".into()
        })
    );
    let inner = fabric_jar(json!({"id": "fabric-screen-api-v1", "version": "2.0.0"}));
    let api = read(
        "fabric-api.jar",
        jar(&[
            (
                "fabric.mod.json",
                json!({"id": "fabric-api", "version": "0.140.0",
                       "jars": [{"file": "META-INF/jars/screen.jar"}]})
                .to_string()
                .as_bytes(),
            ),
            ("META-INF/jars/screen.jar", &inner),
        ]),
    );
    assert!(check(&[needs, api], &MC_26_3, &[]).is_empty());
}

#[test]
fn mod_para_otra_version_de_minecraft() {
    let jars = vec![
        fabric(
            "sodium-mc1.21.1.jar",
            json!({"id": "sodium", "version": "0.6.0", "depends": {"minecraft": "~1.21"}}),
        ),
        // Caso real: mixintrace declara `26.x` y carga bien en 26.3.
        fabric(
            "mixintrace.jar",
            json!({"id": "mixintrace", "version": "1.0", "depends": {"minecraft": "26.x"}}),
        ),
    ];
    let ds = check(&jars, &MC_26_3, &[]);
    assert_eq!(kinds(&ds), ["dependency_version_mismatch"]);
    assert_eq!(ds[0].culprit.as_deref(), Some("sodium-mc1.21.1.jar"));
    // Without being identified on Modrinth it can only be disabled.
    assert!(matches!(ds[0].fix, Some(FixAction::DisableMod { .. })));
}

#[test]
fn version_de_dependencia_incorrecta() {
    let jars = vec![
        fabric(
            "iris.jar",
            json!({"id": "iris", "version": "1.8.0", "depends": {"sodium": ">=0.6.0"}}),
        ),
        fabric(
            "sodium-0.5.11.jar",
            json!({"id": "sodium", "version": "0.5.11"}),
        ),
    ];
    let t = Target {
        mc: "1.21.1",
        ..MC_26_3
    };
    let ds = check(&jars, &t, &[]);
    assert_eq!(kinds(&ds), ["dependency_version_mismatch"]);
    assert_eq!(ds[0].culprit.as_deref(), Some("sodium"));
    assert_eq!(
        ds[0].fix,
        Some(FixAction::UpdateMod {
            mod_id: "sodium".into(),
            file_name: Some("sodium-0.5.11.jar".into())
        })
    );
}

#[test]
fn mod_de_fabric_en_neoforge_salvo_con_connector() {
    let t = Target {
        mc: "1.21.1",
        loader: LoaderKind::NeoForge,
        loader_version: None,
    };
    let lithium = fabric(
        "lithium-fabric.jar",
        json!({"id": "lithium", "version": "0.15.0"}),
    );
    let ds = check(std::slice::from_ref(&lithium), &t, &[]);
    assert_eq!(kinds(&ds), ["wrong_loader_mod"]);
    assert_eq!(ds[0].culprit.as_deref(), Some("lithium-fabric.jar"));
    let connector = read(
        "connector.jar",
        jar(&[(
            "META-INF/neoforge.mods.toml",
            b"[[mods]]\nmodId=\"connector\"\nversion=\"2.0.0\"\n",
        )]),
    );
    assert!(check(&[lithium, connector], &t, &[]).is_empty());
}

#[test]
fn duplicados_propone_quitar_el_mas_viejo() {
    let jars = vec![
        fabric(
            "lithium-0.16.jar",
            json!({"id": "lithium", "version": "0.16.0"}),
        ),
        fabric(
            "lithium-0.15.jar",
            json!({"id": "lithium", "version": "0.15.2"}),
        ),
    ];
    let ds = check(&jars, &MC_26_3, &[]);
    assert_eq!(kinds(&ds), ["duplicate_mods"]);
    assert_eq!(
        ds[0].fix,
        Some(FixAction::DisableMod {
            file_name: "lithium-0.15.jar".into()
        })
    );
}

#[test]
fn jar_cortado_y_desactivados() {
    let mut cut = fabric_jar(json!({"id": "ferritecore", "version": "7.0.0"}));
    cut.truncate(cut.len() / 2);
    let broken = read("ferritecore.jar", cut.clone());
    let ds = check(&[broken], &MC_26_3, &[]);
    assert_eq!(kinds(&ds), ["corrupted_archive"]);
    assert_eq!(ds[0].culprit.as_deref(), Some("ferritecore.jar"));
    // Un mod desactivado no cuenta.
    let off = read_archive(
        Cursor::new(fabric_jar(
            json!({"id": "a", "version": "1", "depends": {"b": "*"}}),
        )),
        "a.jar.disabled",
        false,
    );
    assert!(check(&[off], &MC_26_3, &[]).is_empty());
}

#[test]
fn lo_que_no_se_entiende_no_se_culpa() {
    let jars = vec![
        fabric(
            "a.jar",
            json!({"id": "a", "version": "1", "depends": {"b": ">=2.0"}}),
        ),
        fabric("b.jar", json!({"id": "b", "version": "${version}"})),
        fabric(
            "c.jar",
            json!({"id": "c", "version": "1", "depends": {"minecraft": ">=1.21"}}),
        ),
    ];
    let t = Target {
        mc: "24w10a",
        ..MC_26_3
    };
    assert!(check(&jars, &t, &[]).is_empty());
}

#[test]
fn la_copia_descartada_no_genera_mas_avisos() {
    // Case seen with real jars: Sodium for 1.20.1 alongside Sodium 0.8 (which does
    // `provides indium`): only the duplicate should appear, not a "breaks".
    let t = Target {
        mc: "1.21.1",
        ..MC_26_3
    };
    let jars = vec![
        fabric(
            "sodium-viejo.jar",
            json!({"id": "sodium", "version": "0.5.13+mc1.20.1",
                   "depends": {"minecraft": "1.20.1"}, "breaks": {"indium": "<1.0.36"}}),
        ),
        fabric(
            "sodium.jar",
            json!({"id": "sodium", "version": "0.8.14+mc1.21.1", "provides": ["indium"],
                   "depends": {"minecraft": "1.21.1"}}),
        ),
    ];
    let ds = check(&jars, &t, &[]);
    assert_eq!(kinds(&ds), ["duplicate_mods"]);
    assert_eq!(
        ds[0].fix,
        Some(FixAction::DisableMod {
            file_name: "sodium-viejo.jar".into()
        })
    );
}

#[test]
fn un_mod_de_otra_version_no_arrastra_mas_diagnosticos() {
    // Case seen with real jars: Iris for 1.20.1 on 1.21.1 alongside Sodium 0.8, which
    // declares `breaks iris <1.8`. The only thing to change is Iris.
    let t = Target {
        mc: "1.21.1",
        ..MC_26_3
    };
    let jars = vec![
        fabric(
            "iris-viejo.jar",
            json!({"id": "iris", "version": "1.7.2+mc1.20.1",
                   "depends": {"minecraft": "~1.20.1", "sodium": "0.5.x"}}),
        ),
        fabric(
            "sodium.jar",
            json!({"id": "sodium", "version": "0.8.13+mc1.21.1",
                   "depends": {"minecraft": "1.21.1"}, "breaks": {"iris": "<1.8"}}),
        ),
    ];
    let ds = check(&jars, &t, &["iris-viejo.jar".into()]);
    assert_eq!(kinds(&ds), ["dependency_version_mismatch"]);
    assert_eq!(ds[0].culprit.as_deref(), Some("iris-viejo.jar"));
}

#[test]
fn neoforge_1_20_1_es_forge_para_los_mods_de_forge() {
    // NeoForge 47.x (1.20.1) loads Forge mods and presents itself as `forge`.
    let jei = jar(&[(
        "META-INF/mods.toml",
        br#"
modLoader="javafml"
loaderVersion="[47,)"
[[mods]]
modId="jei"
version="15.2.0.27"
[[dependencies.jei]]
modId="forge"
mandatory=true
versionRange="[47.1.3,)"
"#,
    )]);
    let target = Target {
        mc: "1.20.1",
        loader: LoaderKind::NeoForge,
        loader_version: Some("47.1.106"),
    };
    let ds = check(&[read("jei.jar", jei)], &target, &[]);
    assert_eq!(kinds(&ds), [] as [&str; 0]);
}

/// Quilt RFC 0002: a `provides` as an object brings its own version (otherwise, the
/// mod's) and the id may carry `grupo:`.
#[test]
fn quilt_provides_con_version_propia() {
    let meta = json!({"quilt_loader": {
        "group": "org.ejemplo", "id": "paquete", "version": "1.0",
        "provides": [{"id": "org.ejemplo:lib", "version": "2.5"}, "otro", {"id": "sin_version"}]
    }});
    let j = read(
        "paquete.jar",
        jar(&[("quilt.mod.json", meta.to_string().as_bytes())]),
    );
    let p = &mods(&j)[0].provides;
    assert!(p.contains(&("lib".into(), "2.5".into())), "{p:?}");
    assert!(p.contains(&("otro".into(), "1.0".into())), "{p:?}");
    assert!(p.contains(&("sin_version".into(), "1.0".into())), "{p:?}");
}

/// In `neoforge.mods.toml` a dependency without `type` is `required`.
#[test]
fn neoforge_dependencia_sin_type_es_obligatoria() {
    let toml = r#"
modLoader="javafml"
loaderVersion="[4,)"
[[mods]]
modId="mimod"
version="1.0"
[[dependencies.mimod]]
modId="geckolib"
versionRange="[4.4,)"
"#;
    let j = read(
        "mimod.jar",
        jar(&[("META-INF/neoforge.mods.toml", toml.as_bytes())]),
    );
    let d = &mods(&j)[0].depends;
    assert_eq!(d.len(), 1, "{d:?}");
    assert_eq!(d[0].id, "geckolib");
}

/// A jar that lists the same nested one 200 times at each level: without deduplication
/// or a limit that is about 8 million opens and `read_archive` does not return.
#[test]
fn un_jar_hostil_con_anidados_repetidos_no_cuelga() {
    let mut level = fabric_jar(json!({"id": "hoja", "version": "1.0"}));
    for i in 0..3 {
        let meta = json!({
            "id": format!("nivel{i}"), "version": "1.0",
            "jars": vec![json!({"file": "META-INF/jars/x.jar"}); 200],
        });
        level = jar(&[
            ("fabric.mod.json", meta.to_string().as_bytes()),
            ("META-INF/jars/x.jar", &level),
        ]);
    }
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || tx.send(read("hostil.jar", level)).unwrap());
    let j = rx
        .recv_timeout(std::time::Duration::from_secs(10))
        .expect("read_archive no terminó en 10 s");
    let m = &mods(&j)[0];
    assert_eq!(m.id, "nivel2");
    assert!(m.provides.contains(&("hoja".into(), "1.0".into())));
}

/// An entry that decompresses to more than the limit is not read whole.
#[test]
fn un_metadato_enorme_se_ignora() {
    let mut meta = json!({"id": "gordo", "version": "1.0"}).to_string();
    meta.push_str(&" ".repeat(MAX_ENTRY_BYTES as usize));
    let j = read("gordo.jar", jar(&[("fabric.mod.json", meta.as_bytes())]));
    assert!(mods(&j).is_empty());
}

/// Real case (JEI 19.76): it asks for `minecraft [1.21, 1.21.1)` and NeoForge 1.21.1
/// loads it, because FML accepts 1.21 mods on 1.21.1.
#[test]
fn neoforge_1_21_1_acepta_mods_de_1_21() {
    let toml = r#"
modLoader="javafml"
loaderVersion="[4,)"
[[mods]]
modId="jei"
version="19.76.1.484"
[[dependencies.jei]]
modId="minecraft"
type="required"
versionRange="[1.21, 1.21.1)"
"#;
    let jars = vec![read(
        "jei.jar",
        jar(&[("META-INF/neoforge.mods.toml", toml.as_bytes())]),
    )];
    let t = Target {
        mc: "1.21.1",
        loader: LoaderKind::NeoForge,
        loader_version: Some("21.1.268"),
    };
    assert_eq!(kinds(&check(&jars, &t, &[])), Vec::<&str>::new());
    // On 1.21.2 it is no longer valid.
    let t = Target { mc: "1.21.2", ..t };
    assert_eq!(
        kinds(&check(&jars, &t, &[])),
        ["dependency_version_mismatch"]
    );
}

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
