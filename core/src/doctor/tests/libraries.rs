//! Libraries that a mod needs and did not declare.
use super::*;

fn missing(error: &str) -> DoctorInput {
    let mut input = crash(&format!(
        "---- Minecraft Crash Report ----\nDescription: Initializing game\n\n{error}\n\tat org.trees.Trees.init(Trees.java:9)\n"
    ));
    input.loader = LoaderKind::Forge;
    input.mods = files(&["trees-1.0.jar"]);
    input
}

#[test]
fn the_libraries_of_old_mods() {
    for (class, id) in [
        ("cofh/api/energy/IEnergyStorage", "cofhlib"),
        ("baubles/api/IBauble", "baubles"),
        ("buildcraft/api/statements/ITriggerProvider", "buildcraft"),
        (
            "me/shedaniel/architectury/registry/Registries",
            "architectury",
        ),
    ] {
        let d = analyze(&missing(&format!(
            "java.lang.NoClassDefFoundError: {class}"
        )));
        assert_eq!(kinds(&d), ["missing_dependency"], "{class}");
        assert_eq!(d[0].culprit.as_deref(), Some(id));
        assert_eq!(param(&d[0], "required_by"), "trees");
    }
}

/// The class is there without the method: the library is in another version, or another mod
/// brings a copy of it.
#[test]
fn a_method_that_is_missing_is_not_a_library_that_is_missing() {
    let error = "java.lang.NoSuchMethodError: cofh.api.energy.EnergyStorage.setMaxTransfer(I)V";
    assert!(!kinds(&analyze(&missing(error))).contains(&"missing_dependency"));
}

/// Kotlin has a library for each loader.
#[test]
fn kotlin_for_each_loader() {
    for (loader, id) in [
        (LoaderKind::Fabric, "fabric-language-kotlin"),
        (LoaderKind::Forge, "kotlinforforge"),
    ] {
        let mut input = missing("java.lang.NoClassDefFoundError: kotlin/jvm/internal/Intrinsics");
        input.loader = loader;
        input.mc = Some("1.20.1".into());
        assert_eq!(analyze(&input)[0].culprit.as_deref(), Some(id));
    }
    // It has none for the Forge of old versions.
    let mut input = missing("java.lang.NoClassDefFoundError: kotlin/jvm/internal/Intrinsics");
    input.mc = Some("1.12.2".into());
    assert!(!kinds(&analyze(&input)).contains(&"missing_dependency"));
}

/// Mixin did not find it first: «a mixin failed» says less.
#[test]
fn a_library_that_mixin_does_not_find() {
    let d = analyze(&missing(
        "org.spongepowered.asm.mixin.transformer.throwables.MixinTransformerError: An unexpected critical error was encountered\nCaused by: org.spongepowered.asm.mixin.throwables.ClassMetadataNotFoundException: com.yungnickyoung.minecraft.yungsapi.api.autoregister.AutoRegisterItem",
    ));
    assert_eq!(d[0].kind, "missing_dependency");
    assert_eq!(d[0].culprit.as_deref(), Some("yungsapi"));
}

/// The part of a mod for another one that is not there: Mixin says it and leaves it out.
#[test]
fn an_optional_part_does_not_close_the_game() {
    let warning = "[10:00:00] [main/WARN]: Error loading class: cofh/api/energy/IEnergyStorage (java.lang.ClassNotFoundException: cofh.api.energy.IEnergyStorage)\n";
    let mut input = crash(
        "---- Minecraft Crash Report ----\nDescription: Ticking entity\n\njava.lang.NullPointerException\n\tat org.trees.Trees.tick(Trees.java:9)\n",
    );
    input.log_tail = Some(warning.into());
    input.mods = files(&["trees-1.0.jar"]);
    let d = analyze(&input);
    assert_eq!(d[0].kind, "mod_code_crash");
    assert!(!kinds(&d).contains(&"missing_dependency"));
    assert!(!kinds(&analyze(&log(warning))).contains(&"missing_dependency"));
}

/// The code that only runs with a library: its mod should not have run it.
#[test]
fn the_part_for_another_mod() {
    let mut input = missing("java.lang.NoClassDefFoundError: buildcraft/api/recipes/IRecipes");
    let crash = input.crash_text.take().unwrap_or_default();
    input.crash_text = Some(crash.replace("Trees.init(", "Trees.initBuildCraft("));
    assert!(!kinds(&analyze(&input)).contains(&"missing_dependency"));
}

/// From Minecraft 1.12 on, CoFH Core has the library.
#[test]
fn where_the_cofh_library_is() {
    let mut input = missing("java.lang.NoClassDefFoundError: cofh/lib/util/Helper");
    input.mc = Some("1.12.2".into());
    assert_eq!(analyze(&input)[0].culprit.as_deref(), Some("cofhcore"));
}
