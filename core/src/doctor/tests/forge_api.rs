//! Something of Forge is missing: it is an old build, or files of it are gone.
use super::*;

fn old_forge(mc: &str, version: &str, error: &str) -> DoctorInput {
    let mut input = crash(&format!(
        "---- Minecraft Crash Report ----\nDescription: Initializing game\n\n{error}\n\tat org.trees.Trees.init(Trees.java:9)\n\tat cpw.mods.fml.common.FMLModContainer.handleModStateEvent(FMLModContainer.java:532)\n"
    ));
    input.loader = LoaderKind::Forge;
    input.mc = Some(mc.into());
    input.loader_version = Some(version.into());
    input.mods = files(&["trees-1.0.jar"]);
    input
}

const FLUID: &str =
    "java.lang.NoSuchMethodError: net.minecraftforge.fluids.FluidStack.getFluidID()I";

#[test]
fn an_early_build_of_an_old_forge() {
    let d = analyze(&old_forge("1.7.10", "10.13.2.1291", FLUID));
    assert_eq!(kinds(&d), ["loader_too_old"]);
    assert_eq!(param(&d[0], "required_by"), "trees-1.0.jar");
    let at_least = "10.13.4.1614".into();
    assert_eq!(d[0].fix, Some(FixAction::UpdateLoader { at_least }));
}

/// There is no newer Forge: the mod is for another Minecraft.
#[test]
fn the_last_build_is_not_old() {
    let d = analyze(&old_forge("1.7.10", "10.13.4.1614", FLUID));
    assert_eq!(kinds(&d), ["mod_code_crash"]);
}

#[test]
fn what_a_modern_forge_added_later() {
    let error = "java.lang.NoClassDefFoundError: net/minecraftforge/common/ForgeSpawnEggItem";
    let d = analyze(&old_forge("1.16.5", "36.2.0", error));
    assert_eq!(kinds(&d), ["loader_too_old"]);
    assert_eq!(param(&d[0], "expected"), "36.2.17");
    // Another class is not in that Minecraft, whatever the build.
    let error = "java.lang.NoClassDefFoundError: net/minecraftforge/event/entity/living/LivingEvent$LivingTickEvent";
    let d = analyze(&old_forge("1.16.5", "36.2.0", error));
    assert!(!kinds(&d).contains(&"loader_too_old"));
}

#[test]
fn the_scala_that_forge_brings_is_gone() {
    let error = "java.lang.NoClassDefFoundError: scala/Predef$any2stringadd$";
    let d = analyze(&old_forge("1.7.10", "10.13.4.1614", error));
    assert_eq!(d[0].kind, "loader_install_broken");
    assert_eq!(d[0].fix, Some(FixAction::ReinstallLoader));
}

/// No build of this Forge has what the mod looks for: it is for another Minecraft.
#[test]
fn a_mod_of_another_minecraft() {
    let mut input = old_forge("1.12.2", "14.23.5.2768", FLUID);
    assert_eq!(kinds(&analyze(&input)), ["loader_too_old"]);
    input.mods = files(&["trees-1.10.2-1.0.jar"]);
    assert_eq!(kinds(&analyze(&input)), ["mod_code_crash"]);
    let moved = "java.lang.NoClassDefFoundError: net/minecraftforge/common/util/ForgeDirection";
    let d = analyze(&old_forge("1.12.2", "14.23.5.2768", moved));
    assert!(!kinds(&d).contains(&"loader_too_old"));
}

/// Another cause is already clear, or no mod was looking for it.
#[test]
fn forge_is_not_old_because_something_of_it_is_missing() {
    let mut input = old_forge("1.7.10", "10.13.2.1291", FLUID);
    input.log_tail = Some("java.lang.OutOfMemoryError: Java heap space\n".into());
    assert_eq!(kinds(&analyze(&input)), ["out_of_memory"]);
    let mut input = old_forge("1.7.10", "10.13.2.1291", FLUID);
    let crash = input.crash_text.take().unwrap_or_default();
    input.crash_text = Some(crash.replace("\tat org.trees.Trees.init(Trees.java:9)\n", ""));
    assert!(!kinds(&analyze(&input)).contains(&"loader_too_old"));
}

/// Forge for 1.12 never had these: a mod brings them for newer versions of Java or Scala.
#[test]
fn a_scala_that_forge_does_not_bring() {
    for class in [
        "scala/jdk/CollectionConverters$",
        "scala/compat/java8/FunctionConverters",
    ] {
        let error = format!("java.lang.NoClassDefFoundError: {class}");
        let d = analyze(&old_forge("1.12.2", "14.23.5.2859", &error));
        assert!(!kinds(&d).contains(&"loader_install_broken"), "{class}");
    }
}
