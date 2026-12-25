//! The reports that Forge and NeoForge write when a mod does not load.
use super::*;

fn forge(section: &str) -> DoctorInput {
    let mut input = crash(&format!(
        "---- Minecraft Crash Report ----\nDescription: Mod loading error has occurred\n\njava.lang.Exception: Mod Loading has failed\n\tat net.minecraftforge.logging.CrashReportExtender.dumpModLoadingCrashReport(CrashReportExtender.java:55)\n\n-- MOD trees --\nDetails:\n\tMod File: /game/mods/trees-1.0.jar\n\tFailure message: Trees (trees) has failed to load correctly\n{section}\n-- System Details --\n"
    ));
    input.loader = LoaderKind::Forge;
    input.mc = Some("1.20.1".into());
    input.loader_version = Some("47.3.0".into());
    input.mods = files(&["trees-1.0.jar", "leaves-2.0.jar"]);
    input
}

#[test]
fn the_mod_of_the_first_section_is_to_blame() {
    let input = forge(
        "\tException message: java.lang.IllegalStateException: no seeds\nStacktrace:\n\tat org.trees.Trees.<init>(Trees.java:9)\n",
    );
    let d = analyze(&input);
    assert_eq!(kinds(&d), ["mod_code_crash"]);
    assert_eq!(param(&d[0], "mod_file"), "trees-1.0.jar");
}

#[test]
fn in_neoforge_too() {
    let mut input = crash(
        "---- Minecraft Crash Report ----\nDescription: Mod loading failures have occurred; consult the issue messages for more details\n\nnet.neoforged.neoforge.logging.CrashReportExtender$ModLoadingCrashException: Mod loading has failed\n\n-- Mod loading issue for: trees --\nDetails:\n\tMod file: /game/mods/trees-1.0.jar\n\tFailure message: Trees (trees) has failed to load correctly\n\tException message: java.lang.IllegalStateException: no seeds\nStacktrace:\n\tat org.trees.Trees.<init>(Trees.java:9)\n",
    );
    input.loader = LoaderKind::NeoForge;
    input.mods = files(&["trees-1.0.jar"]);
    let d = analyze(&input);
    assert_eq!(kinds(&d), ["mod_code_crash"]);
    assert_eq!(param(&d[0], "mod_file"), "trees-1.0.jar");
}

#[test]
fn a_constructor_that_an_older_forge_does_not_know() {
    let section = "\tException message: java.lang.NoSuchMethodException: org.trees.Trees.<init>()\nStacktrace:\n\tat java.lang.Class.getConstructor0(Class.java:3585)\n";
    let mut input = forge(section);
    let d = analyze(&input);
    assert_eq!(kinds(&d), ["loader_too_old"]);
    let at_least = "47.3.10".into();
    assert_eq!(d[0].fix, Some(FixAction::UpdateLoader { at_least }));
    // That Forge gives it: the mod is what fails.
    input.loader_version = Some("47.4.0".into());
    assert_eq!(kinds(&analyze(&input)), ["mod_code_crash"]);
}

#[test]
fn a_class_of_another_mod_that_is_not_there() {
    let mut input = forge(
        "\tException message: java.lang.NoSuchMethodError: 'void org.leaves.api.Leaf.grow(int)'\nStacktrace:\n\tat org.trees.Trees.<init>(Trees.java:9)\n",
    );
    let package = |file: &str, id: &str, package: &str| JarMeta::Mods {
        mods: vec![meta(file, id)],
        packages: vec![package.into()],
    };
    input.jars = Some(vec![
        package("trees-1.0.jar", "trees", "org.trees"),
        package("leaves-2.0.jar", "leaves", "org.leaves.api"),
    ]);
    let d = analyze(&input);
    assert_eq!(kinds(&d), ["dependency_version_mismatch"]);
    assert_eq!(param(&d[0], "mod_file"), "leaves-2.0.jar");
    assert_eq!(param(&d[0], "required_by"), "trees");
}

#[test]
fn client_code_on_a_server() {
    let input = forge(
        "\tException message: java.lang.RuntimeException: Attempted to load class net/minecraft/client/gui/screens/Screen for invalid dist DEDICATED_SERVER\nStacktrace:\n\tat net.minecraftforge.fml.loading.RuntimeDistCleaner.processClassWithFlags(RuntimeDistCleaner.java:57)\n",
    );
    let d = analyze(&input);
    assert_eq!(kinds(&d), ["mod_code_crash"]);
    assert_eq!(
        param(&d[0], "class"),
        "net/minecraft/client/gui/screens/Screen"
    );
}

/// The jar of the first one, `trees_plus`, starts like the name of another mod.
#[test]
fn it_is_named_as_the_report_does() {
    let mut input = forge(
        "\tException message: java.lang.IllegalStateException: no seeds\nStacktrace:\n\tat org.trees.Trees.<init>(Trees.java:9)\n",
    );
    let crash = input.crash_text.take().unwrap_or_default();
    let crash = crash.replace("MOD trees", "MOD trees_plus");
    input.crash_text = Some(crash.replace("trees-1.0.jar", "trees-plus-1.0.jar"));
    input.mods = files(&["trees-plus-1.0.jar", "trees-1.0.jar"]);
    assert_eq!(analyze(&input)[0].culprit.as_deref(), Some("trees_plus"));
}

/// Mods load at the same time, and one can use a class that already failed for another.
#[test]
fn the_first_section_can_be_a_victim() {
    let mut input = forge(
        "\tException message: java.lang.NoClassDefFoundError: Could not initialize class org.roots.Api\nStacktrace:\n\tat org.trees.Trees.<init>(Trees.java:9)\n\n-- MOD leaves --\nDetails:\n\tMod File: /game/mods/leaves-2.0.jar\n\tException message: java.lang.NullPointerException\nStacktrace:\n\tat org.leaves.Leaves.<init>(Leaves.java:9)\n",
    );
    assert_eq!(param(&analyze(&input)[0], "mod_file"), "leaves-2.0.jar");
    // The cause can be the loader: no mod answers for it.
    let crash = input.crash_text.clone().unwrap_or_default();
    input.crash_text = Some(crash.replace("MOD leaves", "MOD forge"));
    assert!(!kinds(&analyze(&input)).contains(&"mod_code_crash"));
}

/// The section is of who was loading; the error names another one.
#[test]
fn the_error_of_a_section_can_name_another_mod() {
    for error in [
        "java.lang.RuntimeException: Could not execute entrypoint stage 'main' due to errors, provided by 'leaves'!",
        "org.spongepowered.asm.mixin.transformer.throwables.MixinTransformerError: An unexpected critical error was encountered\n\tCaused by 0: InvalidInjectionException: could not find any targets [leaves.mixins.json:ItemMixin from mod leaves]",
    ] {
        let input = forge(&format!("\tException message: {error}\n"));
        let d = analyze(&input);
        let culprit = d[0].culprit.as_deref().unwrap_or_default();
        assert!(culprit.starts_with("leaves"), "{error}: {culprit}");
    }
}

/// The mod is fine: another version of it reads the same file.
#[test]
fn a_mod_that_cannot_read_its_file() {
    let input = forge(
        "\tException message: com.electronwill.nightconfig.core.io.ParsingException: Not enough data available\n",
    );
    let d = analyze(&input);
    assert_eq!(kinds(&d), ["mod_code_crash"]);
    assert!(d[0].params.contains_key("settings"));
    assert_eq!(d[0].fix, None);
}

/// The mod stopped the game itself, and its message says why.
#[test]
fn a_mod_that_does_not_say_its_error() {
    let input = forge("\tException message: MISSING EXCEPTION MESSAGE\n");
    assert!(!kinds(&analyze(&input)).contains(&"mod_code_crash"));
}

/// The computer did not let the mod use a file.
#[test]
fn a_file_that_the_computer_refuses() {
    for error in [
        "java.nio.file.AccessDeniedException: C:\\game\\config\\trees.toml",
        "java.io.IOException: There is not enough space on the disk",
    ] {
        let input = forge(&format!(
            "\tException message: {error}\nStacktrace:\n\tat org.trees.Trees.<init>(Trees.java:9)\n"
        ));
        assert!(
            !kinds(&analyze(&input)).contains(&"mod_code_crash"),
            "{error}"
        );
    }
}

/// Java lists the methods of a class of the mod, and one that another mod added is of the client.
#[test]
fn a_method_of_the_client_in_the_class_of_another() {
    let mut input = forge(
        "\tException message: java.lang.ClassNotFoundException: net.minecraft.client.gui.screens.Screen\nStacktrace:\n\tat java.lang.Class.getDeclaredMethods0(Native Method)\n\tat net.minecraftforge.eventbus.EventBus.register(EventBus.java:1)\n",
    );
    let crash = input.crash_text.take().unwrap_or_default();
    input.crash_text = Some(format!(
        "{crash}\tIs Modded: Definitely; Server brand changed to 'forge'\n\tType: Dedicated Server (map_server.txt)\n"
    ));
    assert!(!kinds(&analyze(&input)).contains(&"mod_code_crash"));
}
