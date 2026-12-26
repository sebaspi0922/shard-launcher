use std::io::{Cursor, Write};

use serde_json::json;

use super::*;

mod connector;
mod nested_and_lenient;

/// An in-memory jar with those files.
pub(crate) fn jar(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut w = zip::ZipWriter::new(Cursor::new(Vec::new()));
    // With the present time, the same jar made twice could have two hashes.
    let opts =
        zip::write::SimpleFileOptions::default().last_modified_time(zip::DateTime::default());
    for (name, data) in entries {
        w.start_file(*name, opts).unwrap();
        w.write_all(data).unwrap();
    }
    w.finish().unwrap().into_inner()
}

pub(crate) fn fabric_jar(meta: serde_json::Value) -> Vec<u8> {
    jar(&[("fabric.mod.json", meta.to_string().as_bytes())])
}

pub(crate) fn read(file: &str, bytes: Vec<u8>) -> JarMeta {
    read_archive(Cursor::new(bytes), file, true)
}

pub(crate) fn fabric(file: &str, meta: serde_json::Value) -> JarMeta {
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

/// Crosshair Bobbing: outside it only has the metadata of Fabric, and in Forge it is a service that
/// finds the mod it has inside.
#[test]
fn a_fabric_jar_that_finds_its_own_forge_mod() {
    let inner = jar(&[
        ("fabric.mod.json", br#"{"id": "xbob", "version": "1.9"}"#),
        (
            "META-INF/mods.toml",
            b"[[mods]]\nmodId=\"xbob\"\nversion=\"1.9\"\n",
        ),
    ]);
    let outer = |service: &str| {
        jar(&[
            (
                "fabric.mod.json",
                br#"{"id": "xbob_modloader", "version": "1.0", "jars": [{"file": "mod.jar"}]}"#,
            ),
            (service, b"krash220.xbob.loader.Locator"),
            ("mod.jar", &inner),
        ])
    };
    let file = "CrosshairBobbing-1.9.jar";
    let found = |j: JarMeta, loader| {
        let t = Target {
            mc: "1.19.2",
            loader,
            loader_version: None,
        };
        kinds(&check(&[j], &t, &[]))
            .iter()
            .map(|k| k.to_string())
            .collect::<Vec<_>>()
    };
    let locator = "META-INF/services/net.minecraftforge.forgespi.locating.IModLocator";
    assert_eq!(
        found(read(file, outer(locator)), LoaderKind::Forge),
        [""; 0]
    );
    assert_eq!(
        found(read(file, outer(locator)), LoaderKind::Fabric),
        [""; 0]
    );
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(file);
    std::fs::write(&path, outer(locator)).unwrap();
    let old = read_jar_for_old_forge(&path, file, true);
    assert_eq!(found(old, LoaderKind::Forge), ["wrong_loader_mod"]);
    let other = "META-INF/services/some.other.Service";
    assert_eq!(
        found(read(file, outer(other)), LoaderKind::Forge),
        ["wrong_loader_mod"]
    );
}

/// A jar for several loaders: each format says what it carries, and only the one that the loader
/// reads counts.
#[test]
fn what_a_jar_for_several_loaders_carries() {
    let lib = |id: &str| {
        jar(&[(
            "fabric.mod.json",
            json!({"id": id, "version": "0.6.0"}).to_string().as_bytes(),
        )])
    };
    let forge_lib = jar(&[(
        "META-INF/mods.toml",
        b"[[mods]]\nmodId=\"forgelib\"\nversion=\"1.0\"\n",
    )]);
    let both = jar(&[
        (
            "fabric.mod.json",
            json!({"id": "zoom", "version": "5.0.0", "depends": {"fabriclib": "*"},
                "jars": [{"file": "META-INF/jars/fabriclib.jar"}]})
            .to_string()
            .as_bytes(),
        ),
        (
            "quilt.mod.json",
            json!({"quilt_loader": {"id": "zoom", "version": "5.0.0",
                "depends": [{"id": "quiltlib", "versions": ">=0.6.0"}],
                "jars": ["META-INF/jars/quiltlib.jar"]}})
            .to_string()
            .as_bytes(),
        ),
        (
            "META-INF/mods.toml",
            b"[[mods]]\nmodId=\"zoom\"\nversion=\"5.0.0\"\n[[dependencies.zoom]]\nmodId=\"forgelib\"\nmandatory=true\nversionRange=\"[1.0,)\"\n",
        ),
        (
            "META-INF/jarjar/metadata.json",
            br#"{"jars": [{"path": "META-INF/jarjar/forgelib.jar"}]}"#,
        ),
        ("META-INF/jars/fabriclib.jar", &lib("fabriclib")),
        ("META-INF/jars/quiltlib.jar", &lib("quiltlib")),
        ("META-INF/jarjar/forgelib.jar", &forge_lib),
    ]);
    let j = read("zoom.jar", both);
    let provides: Vec<Vec<&str>> = mods(&j)
        .iter()
        .map(|m| m.provides.iter().map(|(id, _)| id.as_str()).collect())
        .collect();
    assert_eq!(provides, [["fabriclib"], ["quiltlib"], ["forgelib"]]);
    for loader in [LoaderKind::Fabric, LoaderKind::Quilt, LoaderKind::Forge] {
        let t = Target {
            mc: "1.19.4",
            loader,
            loader_version: None,
        };
        let d = check(std::slice::from_ref(&j), &t, &[]);
        assert!(d.is_empty(), "{loader:?}: {d:?}");
    }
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

// --- Forge before 1.13 does not read `mods.toml` -----------------------------------------

const FORGE_1_12_2: Target = Target {
    mc: "1.12.2",
    loader: LoaderKind::Forge,
    loader_version: Some("14.23.5.2860"),
};

pub(crate) fn toml_for(id: &str, minecraft: &str) -> String {
    format!(
        r#"
modLoader="javafml"
loaderVersion="[36,)"
[[mods]]
modId="{id}"
version="1.0"
[[dependencies.{id}]]
modId="forge"
mandatory=true
versionRange="[36,)"
[[dependencies.{id}]]
modId="minecraft"
mandatory=true
versionRange="{minecraft}"
[[dependencies.{id}]]
modId="somelib"
mandatory=true
versionRange="[2,)"
"#
    )
}

fn mcmod(id: &str, mcversion: &str) -> String {
    json!([{"modid": id, "name": id, "version": "1.0", "mcversion": mcversion}]).to_string()
}

/// A class file cut after its annotation: `@<ty>(<name> = "x", …)`, with the constants that
/// take one position and two before those that matter.
pub(crate) fn class_with(ty: &str, names: &[&str]) -> Vec<u8> {
    let text = |s: &str| {
        let mut b = vec![1];
        b.extend((s.len() as u16).to_be_bytes());
        b.extend(s.as_bytes());
        b
    };
    let mut pool = vec![5, 0, 0, 0, 0, 0, 0, 0, 1]; // 1 and 2: a long
    pool.extend(text("x")); // 3
    pool.extend([7, 0, 3]); // 4: a class
    pool.extend(text("RuntimeVisibleAnnotations")); // 5
    pool.extend(text(ty)); // 6
    for n in names {
        pool.extend(text(n)); // 7…
    }
    let mut class = vec![0xCA, 0xFE, 0xBA, 0xBE, 0, 0, 0, 52];
    class.extend((7 + names.len() as u16).to_be_bytes());
    class.extend(pool);
    class.extend([0, 0x21, 0, 4, 0, 4, 0, 0, 0, 0, 0, 0, 0, 1, 0, 5]);
    class.extend((4 + 5 * names.len() as u32).to_be_bytes());
    class.extend([0, 1, 0, 6]);
    class.extend((names.len() as u16).to_be_bytes());
    for i in 0..names.len() as u16 {
        class.extend((7 + i).to_be_bytes());
        class.extend([b's', 0, 3]);
    }
    class
}

pub(crate) const MOD: &str = "Lnet/minecraftforge/fml/common/Mod;";

/// The jar read from disk as the Doctor does for an instance of `t`.
fn read_for(file: &str, entries: &[(&str, &[u8])], t: &Target) -> JarMeta {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(file);
    std::fs::write(&path, jar(entries)).unwrap();
    if forge_ignores_toml(t) {
        read_jar_for_old_forge(&path, file, true)
    } else {
        read_jar(&path, file, true)
    }
}

/// Real cases on 1.12.2, all of them said to be for another version: `entityculling` (its
/// `mcmod.info` says 1.12.2), `SpartanShields` (a `mods.toml` of 1.13.2 left over) and `zume`
/// (one jar for everything, with a `mcmod.info` that says 1.7.10).
#[test]
fn old_forge_does_not_judge_a_jar_with_mcmod_info_by_its_mods_toml() {
    let fabric = json!({"id": "zume", "version": "1.0", "depends": {"minecraft": ">=1.14"}});
    let neo = toml_for("zume", "[1.20.5,)");
    for (file, id, minecraft, mcversion, all_loaders) in [
        (
            "entityculling-1.12.2-1.6.3.jar",
            "entityculling",
            "[1.17.1,)",
            "1.12.2",
            false,
        ),
        (
            "SpartanShields-1.12.2-1.5.5.jar",
            "spartanshields",
            "[1.13.2]",
            "1.12.2",
            false,
        ),
        ("zume-1.2.2.jar", "zume", "[1.14,1.20.5)", "1.7.10", true),
    ] {
        let (toml, info) = (toml_for(id, minecraft), mcmod(id, mcversion));
        let fabric = fabric.to_string();
        let mut entries = vec![
            ("mcmod.info", info.as_bytes()),
            ("META-INF/mods.toml", toml.as_bytes()),
        ];
        if all_loaders {
            entries.push(("fabric.mod.json", fabric.as_bytes()));
            entries.push(("META-INF/neoforge.mods.toml", neo.as_bytes()));
        }
        let jars = [read_for(file, &entries, &FORGE_1_12_2)];
        assert_eq!(kinds(&check(&jars, &FORGE_1_12_2, &[])), [""; 0], "{file}");
        // The id still counts as installed.
        assert!(is_present(&jars, &FORGE_1_12_2, id), "{file}");
    }
}

/// `CustomSkinLoader_Universal-15.0.1.jar` (ahznb-modpack, 1.12.2): outside it only has
/// `fabric.mod.json`, and the manifest names the class that old Forge starts.
#[test]
fn old_forge_loads_a_fabric_jar_whose_manifest_names_its_coremod() {
    let meta = json!({"id": "customskinloader-bootstrap", "version": "15.0.1"}).to_string();
    let meta = ("fabric.mod.json", meta.as_bytes());
    let coremod = (
        "META-INF/MANIFEST.MF",
        &b"Manifest-Version: 1.0\r\nFMLCorePlugin: skin.forge.LoadingPlugin\r\n"[..],
    );
    let plain = (
        "META-INF/MANIFEST.MF",
        &b"Manifest-Version: 1.0\r\nFabric-Loom-Version: 1.6\r\n"[..],
    );
    let t = Target {
        mc: "1.16.5",
        loader_version: Some("36.2.39"),
        ..FORGE_1_12_2
    };
    for (entries, t, expected) in [
        (vec![meta, coremod], &FORGE_1_12_2, &[][..]),
        // A Fabric mod, with or without a manifest, is still for another loader.
        (vec![meta, plain], &FORGE_1_12_2, &["wrong_loader_mod"]),
        (vec![meta], &FORGE_1_12_2, &["wrong_loader_mod"]),
        // Forge 1.13 or later does not read that attribute.
        (vec![meta, coremod], &t, &["wrong_loader_mod"]),
    ] {
        let jars = [read_for("skin.jar", &entries, t)];
        assert_eq!(kinds(&check(&jars, t, &[])), expected, "{}", t.mc);
    }
}

/// Real case: `entityculling-forge-mc1.8.9-1.5.0.jar` has no `mcmod.info`, only a `mods.toml`
/// that asks for 1.17.1. Its class says that it is for old Forge.
#[test]
fn old_forge_does_not_judge_a_jar_with_only_a_mods_toml_without_proof() {
    let t = Target {
        mc: "1.8.9",
        loader_version: Some("11.15.1.2318"),
        ..FORGE_1_12_2
    };
    let toml = toml_for("entityculling", "[1.17.1,)");
    let toml = ("META-INF/mods.toml", toml.as_bytes());
    let old = class_with(MOD, &["modid", "version"]);
    let older = class_with("Lcpw/mods/fml/common/Mod;", &["modid"]);
    let modern = class_with(MOD, &["value"]);
    let tweaker =
        b"Manifest-Version: 1.0\r\nTweakClass: org.spongepowered.asm.launch.MixinTweaker\r\n";
    for (case, entries) in [
        ("no classes", vec![toml]),
        ("old", vec![toml, ("a/Main.class", &old[..])]),
        ("1.7.10", vec![toml, ("a/Main.class", &older[..])]),
        (
            "both",
            vec![
                toml,
                ("a/New.class", &modern[..]),
                ("b/Old.class", &old[..]),
            ],
        ),
        (
            "tweaker",
            vec![
                toml,
                ("a/New.class", &modern[..]),
                ("META-INF/MANIFEST.MF", &tweaker[..]),
            ],
        ),
        ("not a class", vec![toml, ("a/Main.class", MOD.as_bytes())]),
        ("cut class", vec![toml, ("a/Main.class", &modern[..60])]),
    ] {
        let jars = [read_for(
            "entityculling-forge-mc1.8.9-1.5.0.jar",
            &entries,
            &t,
        )];
        assert_eq!(kinds(&check(&jars, &t, &[])), [""; 0], "{case}");
    }
}

/// A mod that is only for modern Forge is still reported: Forge 1.12.2 recognizes it by the
/// same clue, an `@Mod` with `value` and without `modid`.
#[test]
fn old_forge_still_reports_a_mod_that_is_only_for_modern_forge() {
    let toml = toml_for("jei", "[1.20.1,1.20.2)");
    let toml = ("META-INF/mods.toml", toml.as_bytes());
    let modern = class_with(MOD, &["value"]);
    let neo = class_with("Lnet/neoforged/fml/common/Mod;", &["value", "dist"]);
    let other = class_with(
        "Lnet/minecraftforge/fml/common/Mod$EventBusSubscriber;",
        &["modid"],
    );
    // It uses the type (a variable, for example), but it is not a mod.
    let user = class_with("Lsome/Other;", &["value", MOD]);
    // A `mcmod.info` left over does not make it an old mod.
    let info = mcmod("jei", "1.12.2");
    let info = ("mcmod.info", info.as_bytes());
    let nothing = ("pack.mcmeta", &b"{}"[..]);
    for (class, extra) in [(&modern, nothing), (&neo, nothing), (&modern, info)] {
        let entries = [
            toml,
            extra,
            ("a/Events.class", &other[..]),
            ("a/Main.class", &class[..]),
            ("a/User.class", &user[..]),
        ];
        let jars = [read_for("jei-1.20.1.jar", &entries, &FORGE_1_12_2)];
        let ds = check(&jars, &FORGE_1_12_2, &[]);
        assert!(!ds.is_empty());
        for d in &ds {
            assert_eq!(d.kind, "dependency_version_mismatch");
            assert_eq!(d.severity, Severity::Critical);
            assert_eq!(d.culprit.as_deref(), Some("jei-1.20.1.jar"));
        }
        assert!(!is_present(&jars, &FORGE_1_12_2, "jei"));
    }
}

/// The same with a jar only for NeoForge: a `mcmod.info` left over does not hide it.
#[test]
fn old_forge_still_reports_a_neoforge_mod() {
    let (toml, info) = (toml_for("jei", "[1.21,)"), mcmod("jei", "1.12.2"));
    let class = class_with("Lnet/neoforged/fml/common/Mod;", &["value"]);
    let entries = [
        ("mcmod.info", info.as_bytes()),
        ("META-INF/neoforge.mods.toml", toml.as_bytes()),
        ("a/Main.class", &class[..]),
    ];
    let jars = [read_for("jei-1.21.jar", &entries, &FORGE_1_12_2)];
    assert_eq!(
        kinds(&check(&jars, &FORGE_1_12_2, &[])),
        ["wrong_loader_mod"]
    );
}

/// `mcversion` is free text: it does not warn of anything. A Fabric mod still does, unless the
/// jar is also for Forge.
#[test]
fn old_forge_other_jars_as_before() {
    let info = mcmod("oldmod", "1.7.10");
    let fabric = json!({"id": "sodium", "version": "1.0"}).to_string();
    let jars = [
        read_for(
            "oldmod.jar",
            &[("mcmod.info", info.as_bytes())],
            &FORGE_1_12_2,
        ),
        read_for(
            "sodium.jar",
            &[("fabric.mod.json", fabric.as_bytes())],
            &FORGE_1_12_2,
        ),
        read_for(
            "both.jar",
            &[
                ("mcmod.info", info.as_bytes()),
                ("fabric.mod.json", fabric.as_bytes()),
            ],
            &FORGE_1_12_2,
        ),
    ];
    let ds = check(&jars, &FORGE_1_12_2, &[]);
    assert_eq!(kinds(&ds), ["wrong_loader_mod"]);
    assert_eq!(ds[0].culprit.as_deref(), Some("sodium.jar"));
}

/// Forge reads `mods.toml` since 1.13: from there on, nothing changes with a `mcmod.info` or
/// with an old class next to it.
#[test]
fn forge_judges_by_mods_toml_since_1_13() {
    let (toml, info) = (
        toml_for("universal", "[1.99,)"),
        mcmod("universal", "1.12.2"),
    );
    let old = class_with(MOD, &["modid"]);
    let entries = [
        ("mcmod.info", info.as_bytes()),
        ("META-INF/mods.toml", toml.as_bytes()),
        ("a/Main.class", &old[..]),
    ];
    for (mc, forge) in [
        ("1.13", "24.0"),
        ("1.13.2", "25.0.223"),
        ("1.16.5", "36.2.42"),
    ] {
        let t = Target {
            mc,
            loader_version: Some(forge),
            ..FORGE_1_12_2
        };
        let jars = [read_for("universal.jar", &entries, &t)];
        let ds = check(&jars, &t, &[]);
        assert!(
            ds.iter().any(|d| d.kind == "dependency_version_mismatch"
                && d.params.get("dependency").map(String::as_str) == Some("minecraft")),
            "{mc}"
        );
    }
    for mc in ["1.7.10", "1.8.9", "1.12", "1.12.2"] {
        let t = Target { mc, ..FORGE_1_12_2 };
        assert_eq!(
            kinds(&check(&[read_for("u.jar", &entries, &t)], &t, &[])),
            [""; 0],
            "{mc}"
        );
    }
}

/// Two copies of the same universal jar are still duplicates.
#[test]
fn old_forge_still_sees_duplicates() {
    let (toml, info) = (toml_for("zume", "[1.14,1.20.5)"), mcmod("zume", "1.7.10"));
    let entries = [
        ("mcmod.info", info.as_bytes()),
        ("META-INF/mods.toml", toml.as_bytes()),
    ];
    let jars = ["zume-1.jar", "zume-2.jar"].map(|f| read_for(f, &entries, &FORGE_1_12_2));
    assert_eq!(kinds(&check(&jars, &FORGE_1_12_2, &[])), ["duplicate_mods"]);
}

/// The classes that are read have a cap, also for what they take up compressed: past it,
/// nothing is proven.
#[test]
fn old_forge_does_not_read_classes_without_end() {
    let modern = class_with(MOD, &["value"]);
    let huge = vec![0; 1 << 20];
    let mut compressed = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let opts = zip::write::SimpleFileOptions::default();
    for (name, data) in [("a/Main.class", &modern), ("b/Huge.class", &huge)] {
        compressed.start_file(name, opts).unwrap();
        compressed.write_all(data).unwrap();
    }
    let mut zip = zip::ZipArchive::new(compressed.finish().unwrap()).unwrap();
    assert!(only_modern_forge(&mut zip, 2 << 20));
    assert!(!only_modern_forge(&mut zip, 1 << 20));
    assert!(!only_modern_forge(&mut zip, modern.len() as u64));
}

/// Distant Horizons only accepts Oculus 1.8 or later, if it is there. The doctor «updated» Oculus
/// from 1.6.9a to 1.6.9 because it did not look at optional dependencies.
#[test]
fn an_optional_dependency_in_another_version() {
    let toml = |deps: &str| {
        format!(
            "modLoader=\"javafml\"\n[[mods]]\nmodId=\"distanthorizons\"\nversion=\"2.3.6\"\n{deps}"
        )
    };
    let dep = |range: &str| {
        let deps = format!(
            "[[dependencies.distanthorizons]]\nmodId=\"oculus\"\nmandatory=false\nversionRange=\"{range}\"\n"
        );
        parse_mods_toml(&toml(&deps), MetaFormat::Forge, None, &mut Budget::new())
            .remove(0)
            .breaks
    };
    let breaks_with = |range: &str, version: &str| {
        dep(range).first().and_then(|r| r.matches(version)) == Some(true)
    };
    assert!(breaks_with("[1.8.0,)", "1.6.9"));
    assert!(!breaks_with("[1.8.0,)", "1.8.0"));
    assert!(breaks_with("(1.8.0,)", "1.8.0"));
    assert!(breaks_with("[1.0,2.0)", "2.0") && breaks_with("[1.0,2.0)", "0.9"));
    assert!(!breaks_with("[1.0,2.0)", "1.5"));
    assert!(breaks_with("[1.0]", "1.1") && !breaks_with("[1.0]", "1.0"));
    // Any version, a recommendation, or more than one range: nothing is said.
    for range in ["", "*", "1.8.0", "(,)", "[1.0,1.5),[2.0,)"] {
        assert_eq!(dep(range), [], "{range}");
    }
}
