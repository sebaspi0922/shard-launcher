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

/// Two mods that Forge could not load because the same class of it is missing.
fn two_mods_lack(class: &str, mc: &str, version: &str) -> DoctorInput {
    let path = class.replace('.', "/");
    let section = |id: &str| {
        format!(
            "-- MOD {id} --\nDetails:\n\tCaused by 0: java.lang.NoClassDefFoundError: {path}\n\t\tat java.lang.Class.getDeclaredMethods0(Native Method)\n\t\tat net.minecraftforge.eventbus.EventBus.register(EventBus.java:126)\n\n\tMod File: /game/mods/{id}-1.0.jar\n\tFailure message: {id} has failed to load correctly\n\t\tjava.lang.NoClassDefFoundError: {path}\n\tException message: java.lang.ClassNotFoundException: {class}\nStacktrace:\n\tat cpw.mods.cl.ModuleClassLoader.loadClass(ModuleClassLoader.java:141)\n\n"
        )
    };
    let mut input = crash(&format!(
        "---- Minecraft Crash Report ----\nDescription: Mod loading error has occurred\n\njava.lang.Exception: Mod Loading has failed\n\tat net.minecraftforge.logging.CrashReportExtender.dumpModLoadingCrashReport(CrashReportExtender.java:55)\n\n{}{}-- System Details --\n",
        section("trees"),
        section("leaves"),
    ));
    input.loader = LoaderKind::Forge;
    input.mc = Some(mc.into());
    input.loader_version = Some(version.into());
    input.mods = files(&["trees-1.0.jar", "leaves-1.0.jar"]);
    input
}

const FINALIZE_SPAWN: &str = "net.minecraftforge.event.entity.living.MobSpawnEvent$FinalizeSpawn";

/// No mod is to blame, however many of them fail for it.
#[test]
fn an_event_that_a_later_build_added() {
    let d = analyze(&two_mods_lack(FINALIZE_SPAWN, "1.19.4", "45.0.1"));
    assert_eq!(kinds(&d), ["loader_too_old"]);
    assert_eq!(d[0].culprit, None);
    assert_eq!(param(&d[0], "expected"), "45.0.23");
    let at_least = "45.0.23".into();
    assert_eq!(d[0].fix, Some(FixAction::UpdateLoader { at_least }));
}

/// A newer Forge does not help: that build has it, it is of another Minecraft or another loader,
/// or what is missing is something that Forge took out.
#[test]
fn an_event_that_no_newer_build_gives() {
    let removed = "net.minecraftforge.event.entity.living.LivingSpawnEvent$CheckSpawn";
    let of_the_client = "net.minecraftforge.client.event.RenderGuiOverlayEvent";
    let of_1_20 = "net.minecraftforge.event.entity.living.MobSpawnEvent$PositionCheck";
    for (class, mc, version) in [
        (FINALIZE_SPAWN, "1.19.4", "45.0.23"),
        (FINALIZE_SPAWN, "1.18.2", "40.0.1"),
        (removed, "1.19.4", "45.4.0"),
        (removed, "1.19.4", "45.0.1"),
        (of_the_client, "1.19.4", "45.0.1"),
        (of_1_20, "1.19.4", "45.0.1"),
    ] {
        let d = analyze(&two_mods_lack(class, mc, version));
        assert!(
            !kinds(&d).contains(&"loader_too_old"),
            "{class} {version}: {:?}",
            kinds(&d)
        );
    }
    let mut input = two_mods_lack(FINALIZE_SPAWN, "1.19.4", "45.0.1");
    input.loader = LoaderKind::NeoForge;
    assert!(!kinds(&analyze(&input)).contains(&"loader_too_old"));
}

/// The mod that asks for it is for another Minecraft, or it is Forge that does not start.
#[test]
fn an_event_that_no_mod_of_this_minecraft_asks_for() {
    let mut input = two_mods_lack(FINALIZE_SPAWN, "1.19.4", "45.0.1");
    let crash = input.crash_text.clone().unwrap_or_default();
    input.crash_text = Some(crash.replace("trees-1.0.jar", "trees-1.12.2-1.0.jar"));
    input.mods = files(&["trees-1.12.2-1.0.jar", "leaves-1.0.jar"]);
    assert!(!kinds(&analyze(&input)).contains(&"loader_too_old"));
    input.crash_text = Some(crash.replace("MOD trees", "MOD forge"));
    assert!(!kinds(&analyze(&input)).contains(&"loader_too_old"));
}

/// Nothing says which of the two is old, so it stays as it was.
#[test]
fn an_unknown_class_of_forge_that_one_mod_lacks() {
    let error = "java.lang.NoClassDefFoundError: net/minecraftforge/event/entity/living/LivingSpawnEvent$CheckSpawn";
    let d = analyze(&old_forge("1.19.4", "45.4.0", error));
    assert_eq!(kinds(&d), ["mod_code_crash"]);
    assert_eq!(param(&d[0], "mod_file"), "trees-1.0.jar");
}
