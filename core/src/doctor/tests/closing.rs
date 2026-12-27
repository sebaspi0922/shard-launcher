//! What the log says before the error that closed the game accuses nobody.
use super::*;

const REPORT: &str = "---- Minecraft Crash Report ----\nDescription: Rendering game\n\njava.lang.NullPointerException: seeds\n\tat org.trees.Trees.tick(Trees.java:9)\n\n-- Head --\n";

/// A game that closed with that report after writing that log.
fn closed(report: &str, log: &str) -> DoctorInput {
    let mut input = crash(report);
    input.log_tail = Some(log.into());
    input.loader = LoaderKind::Forge;
    input.mods = files(&["trees-1.0.jar", "leaves-2.0.jar"]);
    input
}

/// One that closed badly and only left its log.
fn without_report(log: &str) -> DoctorInput {
    let mut input = closed("", log);
    input.crash_text = None;
    input.ending = Some(crate::sessions::Ending {
        code: Some(1),
        ..Default::default()
    });
    input
}

/// Mixin looks for the classes of a part that is optional, does not find them and goes on.
#[test]
fn a_class_that_mixin_did_not_need() {
    let log = "[10:00:00] [main/WARN] [mixin/]: Error loading class: org/leaves/client/LeafScreen (java.lang.ClassNotFoundException: org.leaves.client.LeafScreen)\n";
    let d = analyze(&closed(REPORT, log));
    assert_eq!(kinds(&d), ["mod_code_crash"]);
    assert_eq!(param(&d[0], "mod_file"), "trees-1.0.jar");
    // Nor if nothing else says why.
    let unknown = REPORT.replace("org.trees.Trees", "net.minecraft.Entity");
    assert_eq!(kinds(&analyze(&closed(&unknown, log))), ["unknown_crash"]);
    assert_eq!(kinds(&analyze(&without_report(log))), ["unknown_crash"]);
}

#[test]
fn a_class_that_closed_the_game() {
    for error in [
        "java.lang.NoClassDefFoundError: org/leaves/client/LeafScreen",
        "org.spongepowered.asm.mixin.throwables.ClassMetadataNotFoundException: org.leaves.client.LeafScreen",
    ] {
        let trace = format!("{error}\n\tat net.minecraft.Game.start(Game.java:9)\n");
        for input in [
            closed(&format!("Description: Initializing game\n\n{trace}"), ""),
            without_report(&format!("[10:00:00] [main/ERROR]: Failed\n{trace}")),
        ] {
            let d = analyze(&input);
            assert_eq!(kinds(&d), ["dependency_version_mismatch"], "{error}");
            assert_eq!(param(&d[0], "mod_file"), "leaves-2.0.jar");
        }
    }
}

/// Java only says once why a class does not start.
#[test]
fn the_reason_of_a_class_that_does_not_start_is_in_the_log() {
    let report = REPORT.replace(
        "java.lang.NullPointerException: seeds",
        "java.lang.NoClassDefFoundError: Could not initialize class org.trees.Config",
    );
    let log = "[10:00:00] [main/ERROR]: Failed\njava.lang.ExceptionInInitializerError\n\tat org.trees.Trees.init(Trees.java:3)\nCaused by: java.lang.NoClassDefFoundError: org/leaves/api/Thing\n\tat org.trees.Config.<clinit>(Config.java:5)\n[10:00:01] [main/INFO]: Going on\n";
    let d = analyze(&closed(&report, log));
    assert_eq!(d[0].kind, "dependency_version_mismatch");
    assert_eq!(param(&d[0], "mod_file"), "leaves-2.0.jar");
    // The error of another class says nothing of this one.
    let other = log.replace("org.trees.Config.<clinit>", "org.trees.Seeds.<clinit>");
    assert_eq!(
        kinds(&analyze(&closed(&report, &other))),
        ["mod_code_crash"]
    );
}

/// Forge up to 1.12 stops the exit of the game, and Java says the thread without its error.
#[test]
fn the_last_words_of_a_thread_can_be_empty() {
    let log = "[10:00:00] [main/ERROR] [LaunchWrapper]: Unable to launch\njava.lang.RuntimeException: Failed\n\tat net.minecraft.launchwrapper.Launch.launch(Launch.java:135)\nCaused by: java.lang.NoClassDefFoundError: org/leaves/asm/Plugin\n\tat java.lang.Class.forName(Class.java:348)\n[10:00:00] [main/INFO] [STDERR]: [java.lang.ThreadGroup:uncaughtException:1052]: net.minecraftforge.fml.relauncher.FMLSecurityManager$ExitTrappedException\n[10:00:00] [main/INFO] [STDERR]: [java.lang.ThreadGroup:uncaughtException:1052]: \tat java.lang.System.exit(System.java:987)\nException in thread \"main\" \n";
    let d = analyze(&without_report(log));
    assert_eq!(kinds(&d), ["dependency_version_mismatch"]);
    assert_eq!(param(&d[0], "mod_file"), "leaves-2.0.jar");
}

const NOT_APPLIED: &str = "[10:00:00] [Client thread/WARN] [mixin]: Mixin apply failed mixins.trees.json:TrunkMixin -> net.minecraft.Chunk: org.spongepowered.asm.mixin.transformer.throwables.InvalidMixinException @Shadow method grow was not located\norg.spongepowered.asm.mixin.transformer.throwables.InvalidMixinException: @Shadow method grow in mixins.trees.json:TrunkMixin was not located\n\tat org.spongepowered.asm.mixin.transformer.MixinInfo.validate(MixinInfo.java:915)\n";

/// Mixin warns of one that it can leave out, with its trace.
#[test]
fn a_mixin_that_the_game_did_without() {
    let after = "[10:00:01] [Client thread/INFO] [mixin]: Mixing LeafMixin from leaves.mixins.json into net.minecraft.Leaf\n";
    let log = format!("{NOT_APPLIED}{after}");
    let mixin = |input: &DoctorInput| {
        (analyze(input).into_iter()).find(|d| d.kind.starts_with("mixin_crash"))
    };
    assert_eq!(mixin(&super::log(&log)), None);
    assert_eq!(mixin(&closed(REPORT, &log)), None);
    assert_eq!(mixin(&without_report(&log)), None);
    // The same as an error does count.
    let d = mixin(&super::log(&log.replace("WARN]", "ERROR]")));
    assert!(d.is_some());
    // The warning is not about the one that failed later, which can come without its entry.
    let failed = "org.spongepowered.asm.mixin.transformer.throwables.MixinTransformerError: An unexpected critical error was encountered\nCaused by: org.spongepowered.asm.mixin.throwables.MixinApplyError: Mixin [leaves.mixins.json:LeafMixin] from phase [DEFAULT] FAILED during APPLY\n";
    for head in [
        "[10:00:02] [main/ERROR]: Failed\n",
        "Exception in thread \"main\" ",
        "---- Minecraft Crash Report ----\nDescription: Initializing game\n\n",
    ] {
        let d = mixin(&without_report(&format!("{NOT_APPLIED}{head}{failed}")));
        let culprit = d.and_then(|d| d.culprit);
        assert_eq!(culprit.as_deref(), Some("leaves-2.0.jar"), "{head}");
    }
}

const ZIP: &str = "[10:00:00] [main/WARN] [FML]: Zip file roots-1.0.jar failed to read properly, it will be ignored\njava.util.zip.ZipException: error in opening zip file\n\tat java.util.zip.ZipFile.open(Native Method)\n";

/// The line after the error is of its trace, not a file.
#[test]
fn a_damaged_file_without_a_name() {
    let d = analyze(&log(ZIP));
    assert_eq!(kinds(&d), ["corrupted_archive"]);
    assert_eq!(d[0].culprit, None);
}

/// Forge leaves out a file that it cannot open, and the report says what closed the game.
#[test]
fn a_damaged_file_that_the_game_did_without() {
    let d = analyze(&closed(REPORT, ZIP));
    assert_eq!(kinds(&d), ["mod_code_crash"]);

    // Without a report, it is what there is.
    assert_eq!(kinds(&analyze(&without_report(ZIP))), ["corrupted_archive"]);
    // The report says it too.
    for error in [
        "java.util.zip.ZipException: error in opening zip file",
        "java.util.zip.ZipException: invalid LOC header (bad signature)",
        "java.io.IOException: zip END header not found",
    ] {
        let report = REPORT.replace("java.lang.NullPointerException: seeds", error);
        assert_eq!(
            analyze(&closed(&report, ZIP))[0].kind,
            "corrupted_archive",
            "{error}"
        );
    }
    // What closed the game is a class that nobody has, and it could be in that file: Forge up to 1.12
    // also loads `mods/1.7.10/`, which is not in the list.
    let lacks = |class: &str| {
        let error = format!("java.lang.NoClassDefFoundError: {class}");
        let mut input = closed(
            &REPORT.replace("java.lang.NullPointerException: seeds", &error),
            ZIP,
        );
        input.jars = Some(vec![]);
        analyze(&input)[0].kind.clone()
    };
    assert_eq!(lacks("org/roots/api/Root"), "corrupted_archive");
    assert_ne!(lacks("org/leaves/api/Leaf"), "corrupted_archive");
    assert_ne!(lacks("net/minecraft/entity/Tree"), "corrupted_archive");
    // A mod that cannot be opened now, but not one that is disabled.
    let jar = |file: &str, enabled| JarMeta::Corrupt {
        file: file.into(),
        enabled,
        error: "invalid Zip archive".into(),
    };
    let mut input = closed(REPORT, ZIP);
    input.jars = Some(vec![jar("leaves-2.0.jar", true)]);
    let d = analyze(&input);
    assert_eq!(d[0].kind, "corrupted_archive");
    assert_eq!(d[0].culprit.as_deref(), Some("leaves-2.0.jar"));
    input.jars = Some(vec![jar("old.jar.disabled", false)]);
    assert!(!kinds(&analyze(&input)).contains(&"corrupted_archive"));
}

/// Forge 1.7.10 says which class of the mod did not load, and at the end which one that class
/// was looking for. Only the loader is in the trace.
#[test]
fn the_library_that_a_class_of_a_mod_needs() {
    let report = "---- Minecraft Crash Report ----\nDescription: There was a severe problem during mod loading that has caused the game to fail\n\ncpw.mods.fml.common.LoaderException: java.lang.NoClassDefFoundError: org/trees/EntityBird\n\tat cpw.mods.fml.common.Loader.loadMods(Loader.java:544)\nCaused by: java.lang.ClassNotFoundException: org.trees.EntityBird\n\tat net.minecraft.launchwrapper.LaunchClassLoader.findClass(LaunchClassLoader.java:191)\nCaused by: java.lang.NoClassDefFoundError: net/ilexiconn/llibrary/server/animation/IAnimatedEntity\n\tat java.lang.ClassLoader.defineClass1(Native Method)\n\tat net.minecraft.launchwrapper.LaunchClassLoader.findClass(LaunchClassLoader.java:182)\nCaused by: java.lang.ClassNotFoundException: net.ilexiconn.llibrary.server.animation.IAnimatedEntity\n\tat net.minecraft.launchwrapper.LaunchClassLoader.findClass(LaunchClassLoader.java:101)\n";
    let mut input = closed(report, ZIP);
    let d = analyze(&input);
    assert_eq!(kinds(&d), ["missing_dependency"]);
    assert_eq!(d[0].culprit.as_deref(), Some("llibrary"));
    assert_eq!(param(&d[0], "required_by"), "trees");
    input.mods.push(m("llibrary-1.7.0.jar"));
    assert!(!kinds(&analyze(&input)).contains(&"missing_dependency"));
}

/// The loaders leave out the jar of another one and start: its name alone does not explain an error
/// of something else.
#[test]
fn a_file_name_of_another_loader_is_a_guess() {
    let guess = |input: &mut DoctorInput| {
        input.loader = LoaderKind::Fabric;
        input.mods = files(&["trees-1.0.jar", "leaves-forge-2.0.jar"]);
        let d = analyze(input);
        (d[0].kind.clone(), get(&d, "wrong_loader_mod").severity)
    };
    let own = |severity| ("wrong_loader_mod".to_owned(), severity);
    let started = "[10:00:00] [main/INFO]: Loading with net.fabricmc.loader\n";
    let of_a_mod = ("mod_code_crash".to_owned(), Severity::Warning);
    assert_eq!(guess(&mut closed(REPORT, started)), of_a_mod);
    // Java can put the path of the loader in a message that is not about it.
    let report = REPORT.replace(
        "java.lang.NullPointerException: seeds",
        "java.lang.UnsatisfiedLinkError: Unable to load library 'seeds':\nNative library not found in resource path (/libraries/net/fabricmc/loader.jar)",
    );
    assert_eq!(guess(&mut closed(&report, "")), of_a_mod);
    // The game opened a world.
    for joined in [
        "Alex joined the game",
        "Alex[local:E:1] logged in with entity id 7 at (0, 64, 0)",
    ] {
        let log = format!(
            "{started}[10:01:00] [Server thread/INFO]: {joined}\n[10:02:00] [main/ERROR]: Failed\njava.lang.NullPointerException\n\tat org.trees.Trees.tick(Trees.java:9)\n"
        );
        assert_eq!(guess(&mut without_report(&log)), of_a_mod);
    }

    // The loader is what failed, or nothing says what did.
    for error in [
        "Description: Initializing game\n\njava.lang.NoClassDefFoundError: net/minecraftforge/fml/common/Mod\n",
        "Description: Initializing game\n\njava.lang.RuntimeException: Failed\nCaused by: net.fabricmc.loader.impl.discovery.ModResolutionException\n",
        "Description: Mod loading error has occurred\n\njava.lang.Exception: Mod Loading has failed\n\tat net.minecraftforge.logging.CrashReportExtender.dump(CrashReportExtender.java:9)\n",
    ] {
        assert_eq!(
            guess(&mut closed(error, "")),
            own(Severity::Critical),
            "{error}"
        );
    }
    let log = format!("{started}[10:00:01] [main/INFO]: Starting integrated minecraft server\n");
    assert_eq!(guess(&mut without_report(&log)), own(Severity::Critical));
}
