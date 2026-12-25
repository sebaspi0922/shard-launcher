//! Fabric Loader before 0.12 and dependencies that changed their name.
use super::*;

const HEAD: &str = "Exception in thread \"main\" java.lang.RuntimeException: Failed to resolve mods!\nCaused by: net.fabricmc.loader.discovery.ModResolutionException: ";

fn old_fabric(message: &str) -> DoctorInput {
    let mut input = log(&format!("{HEAD}{message}\n"));
    input.loader = LoaderKind::Fabric;
    input
}

#[test]
fn a_mod_that_is_missing() {
    for message in [
        "Could not resolve valid mod collection (at: minimap requires {malilib @ [>=0.10.0]})",
        "Could not find required mod: minimap requires {malilib @ [*]}",
    ] {
        let mut input = old_fabric(message);
        with_jars(&mut input, &[("minimap-1.0.jar", "minimap", &[])]);
        let d = analyze(&input);
        assert_eq!(kinds(&d), ["missing_dependency"], "{message}");
        assert_eq!(param(&d[0], "required_by"), "minimap");
        let mod_id = "malilib".into();
        assert_eq!(d[0].fix, Some(FixAction::InstallDependency { mod_id }));
    }
}

#[test]
fn a_mod_that_is_there_in_another_version() {
    let mut input = old_fabric("Could not find required mod: minimap requires {malilib @ [>=2.0]}");
    with_jars(
        &mut input,
        &[
            ("minimap-1.0.jar", "minimap", &[]),
            ("malilib-1.0.jar", "malilib", &[]),
        ],
    );
    let d = analyze(&input);
    assert_eq!(kinds(&d), ["dependency_version_mismatch"]);
    assert_eq!(param(&d[0], "dependency"), "malilib");
}

#[test]
fn the_loader_is_the_old_one() {
    let mut input = old_fabric(
        "Could not resolve valid mod collection (at: modmenu requires {fabricloader @ [>=0.6.1]})",
    );
    input.loader_version = Some("0.4.8".into());
    let d = analyze(&input);
    assert_eq!(kinds(&d), ["loader_too_old"]);
    let at_least = "0.6.1".into();
    assert_eq!(d[0].fix, Some(FixAction::UpdateLoader { at_least }));
}

/// `cloth-config` was `cloth_config` once: it is not missing.
#[test]
fn a_dependency_with_its_old_name() {
    let mut input = log(
        "Incompatible mods found!\n - Mod 'Trees' (trees) 1.2.1 requires any version of cloth_config, which is missing!\n",
    );
    input.loader = LoaderKind::Fabric;
    let mods: &[(&str, &str, &[&str])] = &[
        ("trees-1.2.1.jar", "trees", &[]),
        ("cloth-config-11.jar", "cloth-config", &[]),
    ];
    with_jars(&mut input, mods);
    let d = analyze(&input);
    assert_eq!(kinds(&d), ["dependency_renamed"]);
    assert_eq!(param(&d[0], "installed"), "cloth-config");
    assert_eq!(
        d[0].fix,
        Some(FixAction::UpdateMod {
            mod_id: "trees".into(),
            file_name: Some("trees-1.2.1.jar".into())
        })
    );
    // Without it, it is missing.
    with_jars(&mut input, &mods[..1]);
    assert_eq!(kinds(&analyze(&input)), ["missing_dependency"]);
}

/// The Forge build of a library has almost the same name, and Fabric cannot use it.
#[test]
fn the_build_for_another_loader_is_not_the_same_mod() {
    let mut input = log(
        "Incompatible mods found!\n - Mod 'Trees' (trees) 1.2.1 requires any version of cloth-config, which is missing!\n",
    );
    input.loader = LoaderKind::Fabric;
    let mut library = meta("cloth-config-11-forge.jar", "cloth_config");
    input.mods = files(&["trees-1.2.1.jar", "cloth-config-11-forge.jar"]);
    let jars = |library: &metadata::ModMeta| {
        Some(vec![JarMeta::Mods {
            mods: vec![library.clone()],
            packages: vec![],
        }])
    };
    input.jars = jars(&library);
    assert!(!kinds(&analyze(&input)).contains(&"dependency_renamed"));
    library.format = metadata::MetaFormat::Fabric;
    input.jars = jars(&library);
    assert_eq!(kinds(&analyze(&input)), ["dependency_renamed"]);
}

/// `fabric` was the Fabric API; what is installed with that name is not a new one.
#[test]
fn names_change_in_one_direction() {
    let input = |asked: &str, there: &str| {
        let mut input = log(&format!(
            "Incompatible mods found!\n - Mod 'Trees' (trees) 1.2.1 requires any version of {asked}, which is missing!\n"
        ));
        input.loader = LoaderKind::Fabric;
        with_jars(
            &mut input,
            &[("trees-1.2.1.jar", "trees", &[]), ("there.jar", there, &[])],
        );
        kinds(&analyze(&input)).contains(&"dependency_renamed")
    };
    assert!(input("fabric", "fabric-api"));
    assert!(!input("fabric-api", "fabric"));
    assert!(input("leaves-fabric", "leaves"));
    assert!(!input("leaves", "leaves-fabric"));
}
