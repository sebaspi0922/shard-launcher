use std::collections::BTreeMap;
use std::time::{Duration, SystemTime};

use super::*;
use crate::instance::{GameVersion, NewInstance};
use crate::testutil::core;

mod blame;
mod closing;
mod forge_api;
mod healthy;
mod java_and_memory;
mod libraries;
mod loading;
mod old_fabric;
mod played;
mod settings;

fn m(name: &str) -> ModFile {
    ModFile {
        file_name: name.into(),
        enabled: true,
    }
}

fn crash(text: &str) -> DoctorInput {
    DoctorInput {
        crash_text: Some(text.into()),
        ..DoctorInput::default()
    }
}

fn log(text: &str) -> DoctorInput {
    DoctorInput {
        log_tail: Some(text.into()),
        ..DoctorInput::default()
    }
}

fn kinds(d: &[Diagnosis]) -> Vec<&str> {
    d.iter().map(|d| d.kind.as_str()).collect()
}

fn get<'a>(d: &'a [Diagnosis], kind: &str) -> &'a Diagnosis {
    d.iter()
        .find(|x| x.kind == kind)
        .unwrap_or_else(|| panic!("falta {kind}; hay {:?}", kinds(d)))
}

fn param<'a>(d: &'a Diagnosis, key: &str) -> &'a str {
    d.params
        .get(key)
        .unwrap_or_else(|| panic!("falta el parámetro {key}"))
        .as_str()
}

// --- Java y memoria --------------------------------------------------------------

/// «Before 16» is a limit, not the Java to install.
#[test]
fn a_mod_that_does_not_go_with_a_newer_java() {
    let mut input = log(
        "[main/ERROR]: Incompatible mod set!\nA potential solution has been determined:\n\t - Replace 'OpenJDK 64-Bit Server VM' (java) 21 with any version between 8 (inclusive) and 16 (exclusive).\nUnmet dependency listing:\n\t - Mod 'Hydrogen' (hydrogen) 0.2 requires any version before 16 of 'OpenJDK 64-Bit Server VM' (java), but only the wrong version is present: 21!\n",
    );
    input.required_java = Some(8);
    let d = analyze(&input);
    let j = get(&d, "java_version_mismatch");
    assert_eq!(j.fix, Some(FixAction::InstallJava { major: 8 }));
    assert_eq!(param(j, "only_for"), "hydrogen");
    // The limit itself is out.
    input.log_tail = (input.log_tail).map(|l| l.replace("21!", "16!"));
    let d = analyze(&input);
    let j = get(&d, "java_version_mismatch");
    assert_eq!(j.fix, Some(FixAction::InstallJava { major: 8 }));
    // If the one of the game does not go with it either, no Java solves it: the mod is another.
    input.mods = vec![m("hydrogen-0.2.jar")];
    for java in [16, 17, 21] {
        input.required_java = Some(java);
        let d = analyze(&input);
        assert_eq!(kinds(&d), ["dependency_version_mismatch"]);
        assert_eq!(d[0].culprit.as_deref(), Some("hydrogen-0.2.jar"));
    }
    // The other way round, the number is what it needs.
    input.log_tail = Some("- Mod 'Foo' (foo) 1.0 requires any version after 16 of 'OpenJDK 64-Bit Server VM' (java), but only the wrong version is present: 16!\n".into());
    input.required_java = Some(17);
    let d = analyze(&input);
    assert!(
        !get(&d, "java_version_mismatch")
            .params
            .contains_key("only_for")
    );
}

#[test]
fn java_demasiado_antigua() {
    let input = crash(
        "---- Minecraft Crash Report ----\n\
         Exception in thread \"main\" java.lang.UnsupportedClassVersionError: net/fabricmc/loader/impl/launch/knot/KnotClient has been compiled by a more recent version of the Java Runtime (class file version 65.0), this version of the Java Runtime only recognizes class file versions up to 61.0\n",
    );
    let d = analyze(&input);
    let j = get(&d, "java_version_mismatch");
    assert_eq!(j.severity, Severity::Critical);
    assert_eq!(j.category, Category::Java);
    assert_eq!(param(j, "required"), "21");
    assert_eq!(param(j, "current"), "17");
    assert_eq!(j.fix, Some(FixAction::InstallJava { major: 21 }));
    // The typical "JNI error" that accompanies it is not confused with a broken loader.
    assert!(!kinds(&d).contains(&"loader_install_broken"));
}

#[test]
fn java_antigua_formato_major_minor() {
    let d = analyze(&log(
        "Exception in thread \"main\" java.lang.UnsupportedClassVersionError: Unsupported major.minor version 61.0",
    ));
    assert_eq!(param(get(&d, "java_version_mismatch"), "required"), "17");
}

#[test]
fn asm_no_entiende_la_java_no_propone_instalar() {
    let d = analyze(&crash(
        "java.lang.IllegalArgumentException: Unsupported class file major version 65",
    ));
    let j = get(&d, "java_version_mismatch");
    assert_eq!(j.severity, Severity::Warning);
    assert_eq!(j.fix, None);
    assert_eq!(param(j, "class_file_major"), "65");
    let mut input =
        crash("java.lang.IllegalArgumentException: Unsupported class file major version 65");
    input.required_java = Some(17);
    let d = analyze(&input);
    assert_eq!(
        get(&d, "java_version_mismatch").fix,
        Some(FixAction::InstallJava { major: 17 })
    );
}

/// Legacy Minecraft (1.12.2) and Rapid Optimization (1.7.10) with Java 21: all that the game says.
#[test]
fn old_forge_with_a_newer_java() {
    for text in [
        "Exception in thread \"main\" java.lang.ClassCastException: class jdk.internal.loader.ClassLoaders$AppClassLoader cannot be cast to class java.net.URLClassLoader (jdk.internal.loader.ClassLoaders$AppClassLoader and java.net.URLClassLoader are in module java.base of loader 'bootstrap')\n\tat net.minecraft.launchwrapper.Launch.<init>(Launch.java:34)\n\tat net.minecraft.launchwrapper.Launch.main(Launch.java:28)\n",
        // Java 9 and 10 say it like this.
        "Exception in thread \"main\" java.lang.ClassCastException: java.base/jdk.internal.loader.ClassLoaders$AppClassLoader cannot be cast to java.base/java.net.URLClassLoader\n\tat net.minecraft.launchwrapper.Launch.<init>(Launch.java:34)\n",
    ] {
        let mut input = log(text);
        input.required_java = Some(8);
        input.mc = Some("1.12.2".into());
        let d = analyze(&input);
        assert_eq!(kinds(&d), ["java_version_mismatch"]);
        assert_eq!(d[0].severity, Severity::Critical);
        assert_eq!(param(&d[0], "only_for"), "Minecraft 1.12.2");
        assert!(d[0].evidence.is_some());
        assert_eq!(d[0].fix, Some(FixAction::InstallJava { major: 8 }));
    }
}

/// A relauncher opens old Forge with a newer Java, and there a mod can fail the same way without
/// closing anything.
#[test]
fn the_cast_of_the_class_loader_only_counts_at_the_start() {
    let mut input = log(
        "[main/WARN] [somemod]: no classpath\njava.lang.ClassCastException: class jdk.internal.loader.ClassLoaders$AppClassLoader cannot be cast to class java.net.URLClassLoader (x)\n\tat com.example.somemod.Core.init(Core.java:40)\n\tat net.minecraft.launchwrapper.Launch.launch(Launch.java:135)\n\tat net.minecraft.launchwrapper.Launch.<init>(Launch.java:34)\n",
    );
    input.required_java = Some(8);
    assert_eq!(analyze(&input), []);
}

/// The Pixelmon Modpack (1.16.5) with Java 21: Mixin cannot read the classes of that Java, and the
/// mod whose turn it was is not to blame.
#[test]
fn a_java_that_mixin_cannot_read_blames_no_mod() {
    let text = "\
[03:23:03] [main/WARN] [mixin/]: Error loading class: java/lang/String (java.lang.IllegalArgumentException: Class file major version 65 is not supported by active ASM (version 9.0 supports class version 61), reading java.lang.String)
[03:23:03] [main/FATAL] [mixin/]: Mixin apply failed notenoughcrashes.forge.mixins.json:client.MixinMain -> net.minecraft.client.main.Main: org.spongepowered.asm.mixin.transformer.throwables.InvalidMixinException Unexpecteded ClassMetadataNotFoundException whilst transforming the mixin class
[03:23:03] [main/INFO] [STDERR/]: [java.lang.ThreadGroup:uncaughtException:-1]: org.spongepowered.asm.mixin.transformer.throwables.MixinTransformerError: An unexpected critical error was encountered
[03:23:03] [main/INFO] [STDERR/]: [java.lang.Throwable:lockedPrintStackTrace:-1]: Caused by: org.spongepowered.asm.mixin.throwables.ClassMetadataNotFoundException: java.lang.String
";
    let mut input = log(text);
    input.required_java = Some(8);
    input.mods = vec![m("notenoughcrashes-4.1.4+1.16.5-forge.jar")];
    let d = analyze(&input);
    assert_eq!(kinds(&d), ["java_version_mismatch"]);
    assert_eq!(d[0].severity, Severity::Critical);
    assert_eq!(d[0].fix, Some(FixAction::InstallJava { major: 8 }));

    // Another mod fails after that one was put up with: what counts is the last error.
    let after = "MixinTransformerError: An unexpected critical error was encountered\nCaused by: InvalidInjectionException: Critical injection failure: othermod.mixins.json:B\n";
    let known = input.log_tail.replace(format!("{text}{after}"));
    get(&analyze(&input), "mixin_crash_known");
    input.log_tail = known;

    // With the Java of the game, or if what cannot be read is not of Java, it is the mod's.
    let other = text.replace("java/lang/String", "com/foo/Bar");
    input.log_tail = Some(other.replace("java.lang.String", "com.foo.Bar"));
    get(&analyze(&input), "mixin_crash_known");
    input.log_tail = Some(text.into());
    input.required_java = Some(21);
    get(&analyze(&input), "mixin_crash_known");
    input.required_java = Some(8);
    input.log_tail = Some(text.replace(
        "Exception: java.lang.String",
        "Exception: net.minecraft.class_310",
    ));
    get(&analyze(&input), "mixin_crash_known");

    // NeoForge 1.21.1 with Java 25, after the complaints of the mods that lost their classes.
    let text = "\
[04:14:27.111] [main/ERROR] [mixin/]: entity_texture_features-common.mixins.json:entity.misc.MixinPlayerEntity from mod entity_texture_features: Super class 'net.minecraft.world.entity.Entity' of entity.misc.MixinPlayerEntity was not found in the hierarchy of target class 'net/minecraft/world/entity/player/Player' org.spongepowered.asm.mixin.transformer.throwables.InvalidMixinException: Super class was not found
[04:14:27.683] [main/WARN] [mixin/]: Error loading class: java/util/function/Consumer (java.lang.IllegalArgumentException: Unsupported class file major version 69)
Exception in thread \"main\" java.lang.RuntimeException: org.spongepowered.asm.mixin.transformer.throwables.MixinTransformerError: An unexpected critical error was encountered
Caused by: org.spongepowered.asm.mixin.transformer.throwables.MixinTransformerError: An unexpected critical error was encountered
Caused by: org.spongepowered.asm.mixin.throwables.ClassMetadataNotFoundException: java.util.function.Consumer
";
    let mut input = log(text);
    input.required_java = Some(21);
    input.mods = vec![m("entity_texture_features_neoforge_1.21.1-6.2.9.jar")];
    let d = analyze(&input);
    assert_eq!(kinds(&d), ["java_version_mismatch"]);
    assert_eq!(d[0].severity, Severity::Critical);
    assert_eq!(d[0].fix, Some(FixAction::InstallJava { major: 21 }));
}

/// NeoForge 1.21.4 with Java 25, which no longer brings that part.
#[test]
fn a_part_of_java_that_the_game_needs_and_is_gone() {
    let mut input = log(
        "Exception in thread \"main\" java.lang.module.FindException: Module jdk.crypto.ec not found, required by com.nimbusds.jose.jwt\n\tat java.base/java.lang.module.Resolver.findFail(Unknown Source)\n",
    );
    input.required_java = Some(21);
    let d = analyze(&input);
    assert_eq!(kinds(&d), ["java_version_mismatch"]);
    assert_eq!(d[0].fix, Some(FixAction::InstallJava { major: 21 }));

    // With the Java that the game asks for, the problem is of who needs that part.
    input.required_java = Some(25);
    assert!(!kinds(&analyze(&input)).contains(&"java_version_mismatch"));
    input.required_java = Some(21);

    // One that Java left out long ago, or that is not of Java, is a problem of the mod.
    input.log_tail = (input.log_tail).map(|l| l.replace("jdk.crypto.ec", "jdk.scripting.nashorn"));
    assert!(!kinds(&analyze(&input)).contains(&"java_version_mismatch"));
}

#[test]
fn sin_memoria_de_heap_sugiere_mas() {
    let mut input = crash(
        "Description: Unexpected error\n\njava.lang.OutOfMemoryError: Java heap space\n\tat a.b.C.d(C.java:1)\n",
    );
    input.memory_mb = 2048;
    input.total_memory_mb = Some(16384);
    let d = analyze(&input);
    let o = get(&d, "out_of_memory");
    assert_eq!(o.category, Category::Memory);
    assert_eq!(param(o, "scope"), "heap");
    assert_eq!(param(o, "suggested"), "3072");
    assert_eq!(o.fix, Some(FixAction::SetMemory { mb: 3072 }));
    assert_eq!(o.confidence, 85);
}

/// C2ME brings parts for newer Javas, and Fabric lists them next to what is really missing.
#[test]
fn the_java_of_an_optional_part_is_not_the_problem() {
    let text = "[main/ERROR]: Incompatible mods found!\nA potential solution has been determined, this may resolve your problem:\n\t - Install sodium, version 0.8.13+mc1.21.1.\nMore details:\n\t - Mod 'Iris' (iris) 1.8.14 requires any 0.8.x version of sodium, which is missing!\n\t - Mod 'Natives Math' (c2me-opts-natives-math) 0.4.0 requires version 25 or later of 'OpenJDK 64-Bit Server VM' (java), but only the wrong version is present: 21!\n";
    let d = analyze(&log(text));
    assert_eq!(kinds(&d), ["missing_dependency"]);
    assert_eq!(d[0].culprit.as_deref(), Some("sodium"));

    // If the solution has a Java, or there is nothing else, it is.
    for java in [
        "\t - Replace 'OpenJDK 64-Bit Server VM' (java) 21 with version 25 or later.\n",
        "\t - Replace mod 'X' (x) 1.0 with any version that is compatible with:\n\t\t - java 21\n",
    ] {
        let d = analyze(&log(
            &text.replace("More details", &format!("{java}More details"))
        ));
        assert!(kinds(&d).contains(&"java_version_mismatch"), "{d:?}");
    }
    let alone: Vec<&str> = text.lines().filter(|l| !l.contains("(iris)")).collect();
    let d = analyze(&log(&alone.join("\n")));
    assert_eq!(kinds(&d), ["java_version_mismatch"]);
}

#[test]
fn sin_memoria_no_pasa_del_70_por_ciento_de_la_ram() {
    let mut input = crash("java.lang.OutOfMemoryError: GC overhead limit exceeded");
    input.memory_mb = 6000;
    input.total_memory_mb = Some(8192);
    let d = analyze(&input);
    // 70 % of 8192 = 5734 and there is already 6000: there is nothing reasonable to propose.
    assert_eq!(get(&d, "out_of_memory").fix, None);
}

#[test]
fn sin_memoria_nativa_sugiere_menos() {
    let mut input = DoctorInput {
        hs_err_text: Some(
            "#\n# There is insufficient memory for the Java Runtime Environment to continue.\n# Native memory allocation (mmap) failed to map 1073741824 bytes for committing reserved memory.\n"
                .into(),
        ),
        ..DoctorInput::default()
    };
    input.memory_mb = 12288;
    input.total_memory_mb = Some(16384);
    let d = analyze(&input);
    let o = get(&d, "out_of_memory");
    assert_eq!(param(o, "scope"), "native");
    assert_eq!(o.fix, Some(FixAction::SetMemory { mb: 9216 }));
    assert!(kinds(&d).iter().filter(|k| **k == "out_of_memory").count() == 1);
}

#[test]
fn no_se_puede_reservar_el_heap() {
    let mut input = log(
        "Error occurred during initialization of VM\nCould not reserve enough space for 8388608KB object heap\n",
    );
    input.memory_mb = 8192;
    let d = analyze(&input);
    let r = get(&d, "reserve_space_failed");
    assert_eq!(param(r, "requested_kb"), "8388608");
    assert_eq!(r.fix, Some(FixAction::SetMemory { mb: 6144 }));
    // It is the cause; it is not duplicated as a JVM argument or as lack of memory.
    assert_eq!(kinds(&d), vec!["reserve_space_failed"]);
}

#[test]
fn argumento_jvm_desconocido_se_quita() {
    let mut input = log(
        "Unrecognized VM option 'UseConcMarkSweepGC'\nError: Could not create the Java Virtual Machine.\nError: A fatal exception has occurred. Program will exit.\n",
    );
    input.jvm_args = vec!["-Xss1M".into(), "-XX:+UseConcMarkSweepGC".into()];
    let d = analyze(&input);
    assert_eq!(kinds(&d), vec!["bad_jvm_flag"]);
    let f = get(&d, "bad_jvm_flag");
    assert_eq!(f.culprit.as_deref(), Some("-XX:+UseConcMarkSweepGC"));
    assert_eq!(
        f.fix,
        Some(FixAction::RemoveJvmArg {
            arg: "-XX:+UseConcMarkSweepGC".into()
        })
    );
    assert_eq!(param(f, "flag"), "useconcmarksweepgc"); // the text is compared in lowercase
}

#[test]
fn argumento_jvm_fuera_de_la_lista_vacia_o_no() {
    let text =
        "Unrecognized VM option 'UseFancyThing'\nError: Could not create the Java Virtual Machine.";
    let mut input = log(text);
    input.jvm_args = vec!["-Xss1M".into()];
    let d = analyze(&input);
    assert_eq!(
        get(&d, "bad_jvm_flag_unknown").fix,
        Some(FixAction::ClearJvmArgs)
    );

    // Without arguments of its own, the option was set by the launcher or the loader: the
    // Java is older than what the game asks for (Java 8 with Fabric 0.20 or Forge 1.20).
    let mut input = log(text);
    input.required_java = Some(17);
    let d = analyze(&input);
    let j = get(&d, "java_version_mismatch");
    assert_eq!(j.fix, Some(FixAction::InstallJava { major: 17 }));
}

#[test]
fn xmx_menor_que_xms() {
    let mut input = log(
        "Error occurred during initialization of VM\nInitial heap size set to a larger value than the maximum heap size\n",
    );
    input.jvm_args = vec!["-Xmx256M".into()];
    let d = analyze(&input);
    assert_eq!(
        get(&d, "bad_jvm_flag").fix,
        Some(FixAction::RemoveJvmArg {
            arg: "-Xmx256M".into()
        })
    );
}

/// Optimized FPS (1.7.10) without GTNHLib: the game stays on an error screen.
#[test]
fn old_forge_says_which_mod_is_missing() {
    let d = analyze(&log(
        "[02:58:58] [Client thread/ERROR] [FML]: The mod angelica (Angelica) requires mods [gtnhlib] to be available\n",
    ));
    let x = get(&d, "missing_dependency");
    assert_eq!(x.culprit.as_deref(), Some("gtnhlib"));
    assert_eq!(param(x, "required_by"), "angelica");
    assert_eq!(
        x.fix,
        Some(FixAction::InstallDependency {
            mod_id: "gtnhlib".into()
        })
    );

    let d = analyze(&log(
        "[Client thread/FATAL] [FML]: net.minecraftforge.fml.common.MissingModsException: Mod hordes (The Hordes) requires [atlaslib@[1.1.5,), baubles]\n",
    ));
    let x = get(&d, "missing_dependency");
    assert_eq!(param(x, "dependencies"), "atlaslib, baubles");
    assert_eq!(param(x, "expected"), "[1.1.5,)");
}

#[test]
fn old_forge_names_in_the_message_are_read_whole() {
    let missing = |list: &str| {
        format!(
            "net.minecraftforge.fml.common.MissingModsException: Mod a (A [x] (y)) requires [{list}]\n"
        )
    };
    // An add-on named like the mod it is for is not that mod.
    let mut input = log(&missing("jei@[4.7.4,)"));
    input.mods = vec![m("jeiintegration_1.12.2-1.6.0.jar"), m("a-1.0.jar")];
    let d = analyze(&input);
    assert_eq!(kinds(&d), ["missing_dependency"]);
    assert_eq!(d[0].culprit.as_deref(), Some("jei"));

    // It was put in after that game: neither missing nor in another version.
    input.log_tail = Some(missing("baubles@[1.5.2,)"));
    input.mods = vec![m("Baubles-forge-mc1.12-1.5.2.jar")];
    input.mods_changed = true;
    input.last_added = vec!["Baubles-forge-mc1.12-1.5.2.jar".into()];
    let d = analyze(&input);
    assert!(d.iter().all(|x| x.culprit.is_none()), "{d:?}");
    // It was there, and what came was another one.
    input.last_added = vec!["other.jar".into()];
    get(&analyze(&input), "forge_dependency_version_mismatch");

    let d = analyze(&log(&missing("jei@[4.0,4.2),[4.5,), baubles")));
    assert_eq!(param(&d[0], "dependencies"), "jei, baubles");
    let d = analyze(&log(
        "The mod Some Mod (Some) requires mods [Not Enough Items] to be available\n",
    ));
    assert_eq!(param(&d[0], "dependencies"), "not enough items");
    assert_eq!(param(&d[0], "required_by"), "some mod");
}

/// Parasites Reloaded (1.12.2) with the Atlas Lib of 1.20.1: Forge says the same as if it were
/// missing, and it is there.
#[test]
fn old_forge_with_the_wrong_version_of_a_dependency() {
    let mut input = log(
        "[Client thread/FATAL] [FML]: net.minecraftforge.fml.common.MissingModsException: Mod hordes (The Hordes) requires [atlaslib@1.1.5]\n",
    );
    input.mods = vec![
        m("Atlas Lib-1.20.1-1.1.12.jar"),
        m("hordes-1.12.2-1.5.4.jar"),
    ];
    let d = analyze(&input);
    let x = get(&d, "forge_dependency_version_mismatch");
    assert_eq!(x.culprit.as_deref(), Some("atlaslib"));
    assert!(matches!(&x.fix, Some(FixAction::UpdateMod { mod_id, .. }) if mod_id == "atlaslib"));
    assert!(!kinds(&d).contains(&"missing_dependency"));

    let d = analyze(&log(
        "[Client thread/ERROR] [FML]: The mod a (A) requires mod versions [b@[2.0,)] to be available\n",
    ));
    assert_eq!(
        get(&d, "forge_dependency_version_mismatch")
            .culprit
            .as_deref(),
        Some("b")
    );
}

#[test]
fn fabric_pide_otra_java() {
    let d = analyze(&log(
        "[main/ERROR]: Incompatible mods found!\n\t - Mod 'Fabric API' (fabric-api) 0.167.0+26.3 requires version 25 or later of 'OpenJDK 64-Bit Server VM' (java), but only the wrong version is present: 21!\n",
    ));
    assert_eq!(d[0].kind, "java_version_mismatch");
    assert_eq!(d[0].fix, Some(FixAction::InstallJava { major: 25 }));
    assert!(!kinds(&d).contains(&"dependency_version_mismatch"));
}

#[test]
fn mod_para_otra_version_de_minecraft() {
    let mut input = log(
        "\t - Mod 'Sodium' (sodium) 0.5.13+mc1.20.1 requires version 1.20.1 of 'Minecraft' (minecraft), but only the wrong version is present: 1.21.1!\n",
    );
    input.mods = vec![m("sodium-fabric-0.5.13+mc1.20.1.jar")];
    let d = get(&analyze(&input), "dependency_version_mismatch").clone();
    assert_eq!(
        d.culprit.as_deref(),
        Some("sodium-fabric-0.5.13+mc1.20.1.jar")
    );
    assert_eq!(
        d.fix,
        Some(FixAction::DisableMod {
            file_name: "sodium-fabric-0.5.13+mc1.20.1.jar".into()
        })
    );
}

#[test]
fn quilt_mod_para_otra_version_del_loader() {
    let mut input = log(
        "6 mods requires version [0.15.11, ∞) of fabricloader, which is missing!\nSodium requires version [0.16.0, ∞) of fabricloader, which is missing!\n",
    );
    input.mods = vec![m("sodium-fabric-0.8.14-beta.3+mc1.21.1.jar")];
    let d = analyze(&input);
    assert_eq!(d[0].kind, "dependency_version_mismatch");
    assert_eq!(
        d[0].culprit.as_deref(),
        Some("sodium-fabric-0.8.14-beta.3+mc1.21.1.jar")
    );
}

/// The loader is too old for a mod: the mod is not blamed and disabling it is not proposed.
#[test]
fn loader_antiguo_no_culpa_al_mod() {
    let cases = [
        (
            LoaderKind::Fabric,
            "0.14.9",
            "\t - Mod 'Alpha' (alpha) 2.0.0 requires version 0.15.11 or later of mod 'Fabric Loader' (fabricloader), but only the wrong version is present: 0.14.9!\n",
        ),
        (
            LoaderKind::Quilt,
            "0.18.1",
            "Alpha requires at least version 0.14.21 or any newer version of fabricloader, but only a different version is present: 0.14.19\n",
        ),
        (
            LoaderKind::Forge,
            "43.0.8",
            "\tMod ID: 'forge', Requested by: 'alpha', Expected range: '[43.1.1,)', Actual version: '43.0.8'\n",
        ),
        (
            LoaderKind::Forge,
            "41.0.1",
            "\tMod §ealpha§r requires §6forge§r §o41.1.0 or above§r\n§7Currently, §6forge§r§7 is §o41.0.1§r\n",
        ),
        (
            LoaderKind::NeoForge,
            "21.1.50",
            "\tMod ID: 'neoforge', Requested by: 'alpha', Expected range: '[21.1.172,)', Actual version: '21.1.50'\n",
        ),
    ];
    for (loader, version, text) in cases {
        let mut input = crash(text);
        input.loader = loader;
        input.loader_version = Some(version.into());
        input.mods = vec![m("alpha-2.0.0.jar")];
        let all = analyze(&input);
        let d = &all[0];
        assert!(d.kind == "loader_too_old", "{loader:?}: {:?}", kinds(&all));
        assert_eq!(d.culprit, None, "{loader:?}");
        assert!(
            matches!(d.fix, Some(FixAction::UpdateLoader { .. })),
            "{loader:?}"
        );
        assert_eq!(param(d, "required_by"), "alpha", "{loader:?}");
    }
}

/// Another line of Forge or NeoForge is for another Minecraft version: there the mod is wrong.
#[test]
fn otra_linea_del_loader_culpa_al_mod() {
    for (loader, version, text) in [
        (
            LoaderKind::Forge,
            "43.0.8",
            "\tMod ID: 'forge', Requested by: 'alpha', Expected range: '[47.1.0,)', Actual version: '43.0.8'\n",
        ),
        (
            LoaderKind::NeoForge,
            "21.1.50",
            "\tMod ID: 'neoforge', Requested by: 'alpha', Expected range: '[21.4.10,)', Actual version: '21.1.50'\n",
        ),
        // It asks for a newer loader too, but it is for another game version.
        (
            LoaderKind::Forge,
            "40.1.0",
            "\tMod ID: 'forge', Requested by: 'alpha', Expected range: '[40.2.0,)', Actual version: '40.1.0'\n\tMod ID: 'minecraft', Requested by: 'alpha', Expected range: '[1.18.3]', Actual version: '1.18.2'\n",
        ),
    ] {
        let mut input = crash(text);
        input.loader = loader;
        input.loader_version = Some(version.into());
        input.mods = vec![m("alpha-2.0.0.jar")];
        let all = analyze(&input);
        assert_eq!(all[0].culprit.as_deref(), Some("alpha-2.0.0.jar"), "{text}");
    }
}

/// «only supports» is how Forge words an optional dependency at the wrong version.
#[test]
fn forge_dependencia_opcional_en_otra_version() {
    let mut input = crash(
        "---- Minecraft Crash Report ----\n\tFailure message: Mod alpha only supports beta 10.1.4 or above, and below 11.0.0\n\t\tCurrently, beta is 9.7.2\n",
    );
    input.mods = vec![m("alpha-2.0.0.jar"), m("beta-1.18.2-9.7.2.jar")];
    let all = analyze(&input);
    let d = get(&all, "forge_dependency_version_mismatch");
    assert_eq!(d.culprit.as_deref(), Some("beta"));
    assert_eq!(param(d, "actual"), "9.7.2");
    assert_eq!(
        d.fix,
        Some(FixAction::UpdateMod {
            mod_id: "beta".into(),
            file_name: Some("beta-1.18.2-9.7.2.jar".into())
        })
    );
}

/// The jars of `input.mods`, read as the doctor does: name of the file, id and what it needs.
fn with_jars(input: &mut DoctorInput, mods: &[(&str, &str, &[&str])]) {
    let jars = mods.iter().map(|(file, id, depends)| {
        let depends: BTreeMap<&str, &str> = depends.iter().map(|d| (*d, "*")).collect();
        let meta = serde_json::json!({"id": id, "version": "1.0.0", "depends": depends});
        let data = metadata::tests::jar(&[("fabric.mod.json", meta.to_string().as_bytes())]);
        metadata::tests::read(file, data)
    });
    input.jars = Some(jars.collect());
    input.mods = mods.iter().map(|(file, ..)| m(file)).collect();
}

/// What the jar `file` says of itself, as little as possible.
fn meta(file: &str, id: &str) -> metadata::ModMeta {
    metadata::ModMeta {
        file: file.into(),
        enabled: true,
        format: metadata::MetaFormat::Forge,
        id: id.into(),
        version: "1.0".into(),
        name: None,
        provides: vec![],
        depends: vec![],
        breaks: vec![],
        conflicts: vec![],
        nested: vec![],
    }
}

/// Create Oneblock (1.20.1): the mod `sodium` is not the first file that starts like it.
#[test]
fn the_id_of_the_jar_counts_more_than_its_name() {
    let mut input = crash(
        "---- Minecraft Crash Report ----\nCaused by: org.spongepowered.asm.mixin.throwables.MixinApplyError: Mixin [sodium.mixins.json:features.shader.uniform.ShaderProgramMixin from mod sodium] from phase [DEFAULT] in config [sodium.mixins.json] FAILED during APPLY\n",
    );
    with_jars(
        &mut input,
        &[
            (
                "sodium-extra-0.5.9+mc1.20.1.jar",
                "sodium-extra",
                &["sodium"],
            ),
            ("sodium-fabric-0.5.13+mc1.20.1.jar", "sodium", &[]),
        ],
    );
    let d = analyze(&input);
    let x = get(&d, "mixin_crash_known");
    assert_eq!(
        x.culprit.as_deref(),
        Some("sodium-fabric-0.5.13+mc1.20.1.jar")
    );
    assert!(!x.params.contains_key("alternatives"));

    // Once it is disabled, the one that only starts like it does not take its place.
    input.mods[1].enabled = false;
    input.applied = vec![x.fix.clone().unwrap()];
    assert_eq!(kinds(&analyze(&input)), ["fixed_since_last_game"]);
    assert!(
        d.iter()
            .all(|x| x.culprit.as_deref() != Some("sodium-extra-0.5.9+mc1.20.1.jar"))
    );
}

/// Forge and NeoForge: a mod declares that it does not work with a version of another one.
#[test]
fn forge_mods_que_se_declaran_incompatibles() {
    for (range, culprit) in [
        ("below 1.3.3", "beta"),
        ("1.4.0 or above", "alpha"),
        ("between 1.2.0 and 1.4.0 (exclusive)", "alpha"),
    ] {
        let mut input = crash(&format!(
            "---- Minecraft Crash Report ----\nModLoadingCrashException: Mod loading has failed\n\tFailure message: Mod alpha is incompatible with beta {range}\n\t\tCurrently, beta is 1.3.2\n"
        ));
        input.mods = vec![m("alpha-2.0.0.jar"), m("beta-1.3.2.jar")];
        let all = analyze(&input);
        assert_eq!(all[0].kind, "incompatible_mods");
        assert_eq!(all[0].culprit.as_deref(), Some(culprit), "{range}");
        assert_eq!(param(&all[0], "mod_file"), "alpha-2.0.0.jar");
        assert_eq!(param(&all[0], "other_file"), "beta-1.3.2.jar");
        assert!(!kinds(&all).contains(&"forge_mod_resolution_failed"));
    }
}

#[test]
fn forge_1_20_falta_dependencia() {
    let d = analyze(&crash(
        "---- Minecraft Crash Report ----\n\tFailure message: Mod waystones requires balm 7.3.28 or above\n\t\tCurrently, balm is not installed\n",
    ));
    let m = get(&d, "missing_dependency");
    assert_eq!(m.culprit.as_deref(), Some("balm"));
    assert!(!kinds(&d).contains(&"forge_mod_resolution_failed"));
}

#[test]
fn forge_1_20_mod_para_otra_version() {
    let mut input = crash(
        "---- Minecraft Crash Report ----\n\tFailure message: Mod jei requires mezz_config 0.6.10 or above\n\t\tCurrently, mezz_config is not installed\n\tFailure message: Mod jei requires minecraft between 1.19 and 1.19.2 (inclusive)\n\t\tCurrently, minecraft is 1.20.1\n",
    );
    input.mods = vec![m("jei-1.19.2-forge-11.81.0.1103.jar")];
    let all = analyze(&input);
    let d = get(&all, "forge_dependency_version_mismatch").clone();
    assert_eq!(
        d.culprit.as_deref(),
        Some("jei-1.19.2-forge-11.81.0.1103.jar")
    );
    assert!(!kinds(&all).contains(&"missing_dependency"));
}

#[test]
fn fabric_breaks_entre_mods() {
    let d = analyze(&log(
        "[main/ERROR]: Incompatible mods found!\n\t - Mod 'Sodium' (sodium) 0.9.4-beta.2+mc26.3 is incompatible with version 1.12.0 or earlier of mod 'Iris' (iris), yet a conflicting version is present: 1.11.7+mc26.3!\n",
    ));
    let w = get(&d, "dependency_version_mismatch");
    assert_eq!(w.culprit.as_deref(), Some("sodium"));
    assert_eq!(param(w, "required_by"), "iris");
}

/// What Fabric Loader writes when two mods lack another one, a third is for another Minecraft and
/// a fourth breaks with one that is installed: the sentences of its `Messages*.properties`, with
/// what the loader puts in them.
const FABRIC_IN_EACH_LANGUAGE: [(&str, &str); 8] = [
    (
        "English",
        "\t - Mod 'Continuity' (continuity) 3.0.0 requires any version of fabric-api, which is missing!\n\t - Mod 'Iris' (iris) 1.8.8 requires version 0.6.9 or later of sodium, which is missing!\n\t - Mod 'Lithium' (lithium) 0.11.2 requires version 1.20.1 of 'Minecraft' (minecraft), but only the wrong version is present: 1.21.1!\n\t - Mod 'Noisium' (noisium) 2.0 is incompatible with any version of mod 'C2ME' (c2me), yet a conflicting version is present: 0.3!\n",
    ),
    (
        "English until April 2026",
        "\t - Mod 'Continuity' (continuity) 3.0.0 requires any version of fabric-api, which is missing!\n\t - Mod 'Iris' (iris) 1.8.8 requires version 0.6.9 or later of sodium, which is missing!\n\t - Mod 'Lithium' (lithium) 0.11.2 requires version 1.20.1 of 'Minecraft' (minecraft), but only the wrong version is present: 1.21.1!\n\t - Mod 'Noisium' (noisium) 2.0 is incompatible with any version of mod 'C2ME' (c2me), but a matching version is present: 0.3!\n",
    ),
    (
        "Spanish",
        "\t - ¡El mod 'Continuity' (continuity) 3.0.0 necesita cualquier versión de fabric-api, que no tienes!\n\t - ¡El mod 'Iris' (iris) 1.8.8 necesita la versión 0.6.9 o posterior de sodium, que no tienes!\n\t - ¡El mod 'Lithium' (lithium) 0.11.2 necesita la versión 1.20.1 de 'Minecraft' (minecraft), pero sólo tienes una versión incorrecta: 1.21.1!\n\t - ¡El mod 'Noisium' (noisium) 2.0 no es compatible con cualquier versión de el mod 'C2ME' (c2me), pero tienes una versión coincidente presente : 0.3!\n",
    ),
    (
        "Japanese",
        "\t - Mod 'Continuity' (continuity) 3.0.0 は いずれかのバージョン の fabric-api を必要としますが、そのModがありません!\n\t - Mod 'Iris' (iris) 1.8.8 は バージョン 0.6.9 またはそれ以上 の sodium を必要としますが、そのModがありません!\n\t - Mod 'Lithium' (lithium) 0.11.2 は バージョン 1.20.1 の 'Minecraft' (minecraft) を必要としますが、異なるバージョンのModが読み込まれています: 1.21.1!\n\t - Mod 'Noisium' (noisium) 2.0 は いずれかのバージョン の Mod 'C2ME' (c2me) と互換性がないのに、そのModが存在します: 0.3!\n",
    ),
    (
        "Korean",
        "\t - 모드 'Continuity' (continuity)(3.0.0 버전)은 fabric-api(아무 버전)이 필요하지만, 해당 모드가 빠져 있습니다!\n\t - 모드 'Iris' (iris)(1.8.8 버전)은 sodium(0.6.9 이상의 버전)이 필요하지만, 해당 모드가 빠져 있습니다!\n\t - 모드 'Lithium' (lithium)(0.11.2 버전)은 'Minecraft' (minecraft)(1.20.1 버전)이 필요하지만, 잘못된 버전(1.21.1)이 있습니다!\n\t - 모드 'Noisium' (noisium)(2.0 버전)은 모드 'C2ME' (c2me)(아무 버전)과 호환되지 않는데, 해당 버전(0.3)이 있습니다!\n",
    ),
    (
        "Vietnamese",
        "\t - Mod 'Continuity' (continuity) 3.0.0 yêu cầu bất kỳ phiên bản trên fabric-api, hiện đang thiếu!\n\t - Mod 'Iris' (iris) 1.8.8 yêu cầu phiên bản 0.6.9 trở lên trên sodium, hiện đang thiếu!\n\t - Mod 'Lithium' (lithium) 0.11.2 yêu cầu phiên bản 1.20.1 của 'Minecraft' (minecraft), nhưng chỉ có phiên bản sai là có mặt: 1.21.1!\n\t - Mod 'Noisium' (noisium) 2.0 không tương thích với bất kỳ phiên bản của mod 'C2ME' (c2me), nhưng  a phiên bản phù hợp là có mặt: 0.3!\n",
    ),
    (
        "Simplified Chinese",
        "\t - 模组 'Continuity' (continuity) 3.0.0 需要 fabric-api 的 任意版本，但没有安装它！\n\t - 模组 'Iris' (iris) 1.8.8 需要 sodium 的 0.6.9 及以上版本，但没有安装它！\n\t - 模组 'Lithium' (lithium) 0.11.2 需要 'Minecraft' (minecraft) 的 版本 1.20.1，但已经安装了的版本 1.21.1 不对！\n\t - 模组 'Noisium' (noisium) 2.0 与 模组 'C2ME' (c2me) 的 任意版本 不兼容，但已经安装了的版本是 0.3！\n",
    ),
    (
        "Traditional Chinese",
        "\t - 模組 'Continuity' (continuity) 3.0.0 需要 所有版本 fabric-api，但該版本缺失！\n\t - 模組 'Iris' (iris) 1.8.8 需要 版本 0.6.9 以上（含） sodium，但該版本缺失！\n\t - 模組 'Lithium' (lithium) 0.11.2 需要 版本 1.20.1 'Minecraft' (minecraft)，但只有錯誤的版本可用：1.21.1！\n\t - 模組 'Noisium' (noisium) 2.0 與 所有版本 模組 'C2ME' (c2me) 不相容，但有匹配的版本可用：0.3！\n",
    ),
];

#[test]
fn fabric_says_the_same_in_every_language() {
    let installed = || {
        [
            "continuity-3.0.0+1.21.jar",
            "iris-fabric-1.8.8+mc1.21.1.jar",
            "lithium-fabric-0.11.2+mc1.20.1.jar",
            "noisium-fabric-2.0.jar",
            "c2me-fabric-0.3.jar",
        ]
        .map(m)
        .to_vec()
    };
    for (language, lines) in FABRIC_IN_EACH_LANGUAGE {
        // The heading is always in English: the loader does not translate the exception.
        let head = "[00:00:00] [main/ERROR]: Incompatible mods found!\nnet.fabricmc.loader.impl.FormattedException: Some of your mods are incompatible with the game or each other!\n";
        let mut input = log(&format!(
            "{head}{lines}\tat net.fabricmc.loader.impl.FormattedException.ofLocalized(FormattedException.java:51)\n"
        ));
        input.mods = installed();
        let d = analyze(&input);
        let missing = get(&d, "missing_dependency");
        assert_eq!(
            param(missing, "dependencies"),
            "fabric-api, sodium",
            "{language}"
        );
        assert_eq!(
            param(missing, "required_by"),
            "continuity, iris",
            "{language}"
        );
        assert_eq!(
            missing.fix,
            Some(FixAction::InstallDependency {
                mod_id: "fabric-api".into()
            }),
            "{language}"
        );
        // The proof is the line that the player sees, in their language.
        let proof = &missing.evidence.as_ref().unwrap().text;
        assert!(
            lines.contains(proof.as_str()) && proof.contains("fabric-api"),
            "{language}: {proof}"
        );
        let wrong = get(&d, "dependency_version_mismatch");
        assert_eq!(param(wrong, "required_by"), "lithium", "{language}");
        assert!(param(wrong, "expected").contains("1.20.1"), "{language}");
        assert_eq!(
            wrong.fix,
            Some(FixAction::DisableMod {
                file_name: "lithium-fabric-0.11.2+mc1.20.1.jar".into()
            }),
            "{language}"
        );

        // The mod that breaks with another, alone.
        let only = lines.lines().last().unwrap();
        let mut input = log(&format!("{head}{only}\n"));
        input.mods = installed();
        let d = analyze(&input);
        assert_eq!(d[0].culprit.as_deref(), Some("noisium"), "{language}");
        let mut named = d[0].params.values();
        assert!(named.any(|v| v == "c2me"), "{language}: {:?}", d[0]);
    }
}

/// Windows gives the output of the game in its old code page: the accents arrive broken.
#[test]
fn fabric_in_spanish_with_the_accents_broken() {
    for broken in ["\u{fffd}", "?", "Ã³"] {
        let line = "\t - ¡El mod 'Lithium' (lithium) 0.11.2 necesita la versión 1.20.1 de 'Minecraft' (minecraft), pero sólo tienes una versión incorrecta: 1.21.1!\n"
            .replace(['¡', 'ó'], broken);
        let mut input = log(&format!("[main/ERROR]: Incompatible mods found!\n{line}"));
        input.mods = vec![m("lithium-fabric-0.11.2+mc1.20.1.jar")];
        let d = analyze(&input);
        assert_eq!(kinds(&d), ["dependency_version_mismatch"], "{line}");
    }
}

#[test]
fn quilt_mods_duplicados() {
    let mut input = log(
        "-- Error 1 --\n\nDuplicate mandatory mod ids [lithium]\n- <mods>/lithium-fabric-mc1.20.1-0.11.2.jar\n- <mods>/lithium-fabric-mc1.20.1-0.11.4.jar\n",
    );
    input.mods = vec![
        m("lithium-fabric-mc1.20.1-0.11.2.jar"),
        m("lithium-fabric-mc1.20.1-0.11.4.jar"),
    ];
    let d = get(&analyze(&input), "duplicate_mods").clone();
    assert_eq!(d.culprit.as_deref(), Some("lithium"));
    assert!(d.fix.is_some());
}

#[test]
fn loader_salta_jar_de_otro_loader_sin_crash() {
    let mut input = log(
        "[main/WARN] [loading.moddiscovery.ModDiscoverer/SCAN]: Skipping jar. File mods/lithium-fabric-0.15.4+mc1.21.1.jar is a Fabric mod and cannot be loaded\n",
    );
    input.loader = LoaderKind::NeoForge;
    input.mods = vec![m("lithium-fabric-0.15.4+mc1.21.1.jar")];
    let d = get(&analyze(&input), "wrong_loader_mod").clone();
    assert_eq!(d.severity, Severity::Warning);
    assert_eq!(
        d.culprit.as_deref(),
        Some("lithium-fabric-0.15.4+mc1.21.1.jar")
    );

    let mut input = log(
        "[main/WARN]: Found 1 non-fabric mod:\n\t- ferritecore-7.0.3-neoforge.jar\n[main/INFO]: x\n",
    );
    input.loader = LoaderKind::Fabric;
    input.mods = vec![m("ferritecore-7.0.3-neoforge.jar")];
    assert!(kinds(&analyze(&input)).contains(&"wrong_loader_mod"));
}

#[test]
fn opengl_no_soportado_en_26() {
    let d = analyze(&log(
        "[Render thread/ERROR]: Failed to create backend OpenGL\ncom.mojang.renderpearl.api.device.BackendCreationException: OpenGL is not supported: Could not retrieve OpenGL functions\n",
    ));
    assert_eq!(d[0].kind, "vanilla_opengl_not_supported");
}

#[test]
fn optifine_en_la_traza() {
    let mut input = crash(
        "---- Minecraft Crash Report ----\njava.lang.UnsupportedOperationException\n\tat net.optifine.util.ResUtils.collectFiles(ResUtils.java:58)\n",
    );
    input.mods = vec![m("OptiFine_1.20.1_HD_U_I6.jar")];
    assert_eq!(analyze(&input)[0].kind, "optifine_incompatibility");
}

#[test]
fn fallo_generico_de_la_jvm() {
    let mut input = log("Error occurred during initialization of VM\nToo small initial heap\n");
    input.jvm_args = vec!["-Xms1k".into()];
    let d = analyze(&input);
    let f = get(&d, "bad_jvm_flag_unknown");
    assert!(f.confidence < 50);
}

// --- mods ---------------------------------------------------------------------------

const MIXIN_CRASH: &str = "---- Minecraft Crash Report ----\n\
Time: 2026-10-11 12:34:56\n\
Description: Initializing game\n\n\
org.spongepowered.asm.mixin.transformer.throwables.MixinTransformerError: An unexpected critical error was encountered\n\
\tat knot//org.spongepowered.asm.mixin.transformer.MixinProcessor.applyMixins(MixinProcessor.java:392)\n\
Caused by: org.spongepowered.asm.mixin.injection.throwables.InvalidInjectionException: @Inject annotation on onRender could not find any targets matching 'render' in net/minecraft/class_757. [sodium.mixins.json:render.GameRendererMixin from mod sodium]\n";

#[test]
fn mixin_con_mod_conocido() {
    let mut input = crash(MIXIN_CRASH);
    input.loader = LoaderKind::Fabric;
    input.mods = vec![
        m("lithium-fabric-0.12.1+mc1.20.4.jar"),
        m("sodium-fabric-0.5.8+mc1.20.4.jar"),
    ];
    let d = analyze(&input);
    let x = get(&d, "mixin_crash_known");
    assert_eq!(
        x.culprit.as_deref(),
        Some("sodium-fabric-0.5.8+mc1.20.4.jar")
    );
    assert_eq!(
        x.fix,
        Some(FixAction::DisableMod {
            file_name: "sodium-fabric-0.5.8+mc1.20.4.jar".into()
        })
    );
    assert_eq!(param(x, "mod_id"), "sodium");
    assert_eq!(x.category, Category::ModConflict);
    assert!(!kinds(&d).contains(&"unknown_crash"));
}

#[test]
fn mixin_ignora_mods_desactivados() {
    let mut input = crash(MIXIN_CRASH);
    input.mods = vec![ModFile {
        file_name: "sodium-fabric-0.5.8.jar.disabled".into(),
        enabled: false,
    }];
    let d = analyze(&input);
    let x = get(&d, "mixin_crash_unknown");
    assert_eq!(x.fix, None);
    assert_eq!(x.culprit.as_deref(), Some("sodium"));
}

#[test]
fn mixin_por_nombre_del_json() {
    let mut input = crash(
        "Description: Rendering screen\n\nCaused by: org.spongepowered.asm.mixin.throwables.MixinApplyError: Mixin [mixins.betterfoliage.json:client.MixinBlock] from phase [DEFAULT] in config [mixins.betterfoliage.json] FAILED during APPLY\n",
    );
    input.mods = vec![m("BetterFoliage-5.0.2-Fabric.jar")];
    let d = analyze(&input);
    assert_eq!(
        get(&d, "mixin_crash_known").culprit.as_deref(),
        Some("BetterFoliage-5.0.2-Fabric.jar")
    );
}

/// The mod of the line that failed, not the ones in warnings or in the trace frames.
#[test]
fn mixin_culpa_al_que_falla() {
    let frame = "\tat net.minecraft.client.Minecraft.<init>(Minecraft.java:503) ~[client.jar%23255!/:?] {re:mixin,pl:mixin:APP:beta.mixin.json:MixinMinecraft from mod beta}\n";
    for text in [
        "[02:42:20] [main/WARN]: Method overwrite conflict for method_1 in beta.mixins.json:ItemMixin from mod beta, previously written by x. Skipping method.\nCaused by: org.spongepowered.asm.mixin.transformer.throwables.MixinTransformerError: An unexpected critical error was encountered\nCaused by: InjectionError: Critical injection failure: Redirector replace in alpha.mixins.json:CactusMixin from mod alpha failed injection check, (0/1) succeeded.\n".to_owned(),
        format!(
            "org.spongepowered.asm.mixin.transformer.throwables.MixinTransformerError: An unexpected critical error was encountered\n{frame}Caused by: org.spongepowered.asm.mixin.throwables.MixinApplyError: Mixin [alpha.mixins.json:RendererMixin] from phase [DEFAULT] in config [alpha.mixins.json] FAILED during APPLY\n"
        ),
    ] {
        let mut input = crash(&text);
        input.mods = vec![m("beta-1.0.jar"), m("alpha-1.0.jar")];
        let d = analyze(&input);
        let x = get(&d, "mixin_crash_known");
        assert_eq!(x.culprit.as_deref(), Some("alpha-1.0.jar"), "{text}");
        // If the one that failed is not in the list, nobody else is blamed.
        input.mods = vec![m("beta-1.0.jar")];
        let d = analyze(&input);
        assert_eq!(get(&d, "mixin_crash_unknown").fix, None, "{text}");
    }
}

/// Forge lists the mods it loaded: one of those is not "for another loader", whatever its
/// file name says.
#[test]
fn mod_que_forge_si_cargo_no_es_de_otro_loader() {
    let mut input = crash(
        "---- Minecraft Crash Report ----\nDescription: Mod loading error has occurred\n\nnet.minecraftforge.fml.ModLoadingException: boom in mods.toml\n\n-- System Details --\n\tMod List:\n\t\talpha-fabric-api-1.0+a-long-na|Alpha |alpha |1.0 |DONE |Manifest: NOSIGNATURE\n",
    );
    input.loader = LoaderKind::Forge;
    input.mods = vec![m("alpha-fabric-api-1.0+a-long-name.jar")];
    assert!(!kinds(&analyze(&input)).contains(&"wrong_loader_mod"));
    input.mods = vec![m("beta-fabric-1.0.jar")];
    assert!(kinds(&analyze(&input)).contains(&"wrong_loader_mod"));
}

#[test]
fn dependencia_que_falta_en_fabric() {
    let mut input = crash(
        "net.fabricmc.loader.impl.FormattedException: Incompatible mod set!\n\
         Some of your mods are incompatible with the game or each other!\n\
         A potential solution has been determined:\n\
         \t - Install fabric-api, version 0.91.0 or later.\n\
         Unmet dependency listing:\n\
         \t - Mod 'Mod Menu' (modmenu) 9.0.0 requires version 0.91.0 or later of fabric-api, which is missing!\n",
    );
    input.loader = LoaderKind::Fabric;
    let d = analyze(&input);
    let x = get(&d, "missing_dependency");
    assert_eq!(x.category, Category::MissingDependency);
    assert_eq!(x.culprit.as_deref(), Some("fabric-api"));
    assert_eq!(param(x, "required_by"), "modmenu");
    assert!(x.confidence >= 85);
    // The generic header does not duplicate the diagnosis.
    assert!(!kinds(&d).contains(&"incompatible_mod_set_fabric"));
}

#[test]
fn dependencia_con_version_incorrecta_en_fabric() {
    let d = analyze(&crash(
        "Incompatible mod set!\n - Mod 'Sodium Extra' (sodium-extra) 0.5.4 requires version 0.5.8 or later of mod 'Sodium' (sodium), but only the wrong version is present: 0.5.3!\n",
    ));
    let x = get(&d, "dependency_version_mismatch");
    assert_eq!(x.culprit.as_deref(), Some("sodium"));
    assert_eq!(param(x, "required_by"), "sodium-extra");
}

#[test]
fn dependencia_que_falta_en_forge() {
    let d = analyze(&crash(
        "net.minecraftforge.fml.ModLoadingException: Mod loading has failed\n\
         Missing or unsupported mandatory dependencies:\n\
         \tMod ID: 'geckolib', Requested by: 'alexsmobs', Expected range: '[4.4,)', Actual version: '[MISSING]'\n\
         \tMod ID: 'citadel', Requested by: 'alexsmobs', Expected range: '[2.5,)', Actual version: '[MISSING]'\n",
    ));
    let x = get(&d, "missing_dependency");
    assert_eq!(x.culprit.as_deref(), Some("geckolib"));
    assert_eq!(param(x, "dependencies"), "geckolib, citadel");
    assert_eq!(param(x, "required_by"), "alexsmobs");
    assert!(!kinds(&d).contains(&"forge_mod_resolution_failed"));
}

#[test]
fn version_incorrecta_en_forge() {
    let d = analyze(&crash(
        "Unsupported installed mandatory dependencies:\n\tMod ID: 'geckolib', Requested by: 'alexsmobs', Expected range: '[4.4,)', Actual version: '3.1.0'\n",
    ));
    let x = get(&d, "forge_dependency_version_mismatch");
    assert_eq!(param(x, "actual"), "3.1.0");
    assert_eq!(param(x, "expected"), "[4.4,)");
    assert!(!kinds(&d).contains(&"missing_dependency"));
}

#[test]
fn forge_rechaza_mods_sin_mas_detalle() {
    let d = analyze(&crash(
        "net.minecraftforge.fml.ModLoadingException: Mod loading has failed\n",
    ));
    assert_eq!(kinds(&d), vec!["forge_mod_resolution_failed"]);
}

#[test]
fn conjunto_incompatible_sin_mas_detalle() {
    let d = analyze(&crash("Incompatible mod set!\nsomething else\n"));
    assert_eq!(kinds(&d), vec!["incompatible_mod_set_fabric"]);
}

/// Real case: Fabric rejects Sodium 0.9.4-beta.2 with Iris 1.11.7 and the metadata say
/// the same (`breaks iris <=1.12.0`): a single diagnosis.
#[test]
fn los_breaks_que_ya_explica_el_log_no_se_repiten() {
    use crate::doctor::metadata::{read_archive, tests::fabric_jar};
    let jar = |file: &str, meta: serde_json::Value| {
        read_archive(std::io::Cursor::new(fabric_jar(meta)), file, true)
    };
    let mut input = crash(
        "[main/ERROR]: Incompatible mods found!\n\
         net.fabricmc.loader.impl.FormattedException: Some of your mods are incompatible with the game or each other!\n\
         \t - Mod 'Sodium' (sodium) 0.9.4-beta.2 is incompatible with version 1.12.0 or earlier of mod 'Iris' (iris), yet a conflicting version is present: 1.11.7!\n",
    );
    input.loader = LoaderKind::Fabric;
    input.mc = Some("26.3".into());
    input.jars = Some(vec![
        jar(
            "sodium.jar",
            serde_json::json!({"id": "sodium", "version": "0.9.4-beta.2", "breaks": {"iris": "<=1.12.0"}}),
        ),
        jar(
            "iris.jar",
            serde_json::json!({"id": "iris", "version": "1.11.7"}),
        ),
    ]);
    let d = analyze(&input);
    assert_eq!(kinds(&d), vec!["dependency_version_mismatch"]);
    assert_eq!(d[0].culprit.as_deref(), Some("sodium"));
}

#[test]
fn mods_duplicados() {
    let mut input = crash(
        "net.minecraftforge.fml.loading.EarlyLoadingException: Found a duplicate mod jei at [/home/u/instances/x/game/mods/jei-1.20.1-forge-15.3.0.4.jar, /home/u/instances/x/game/mods/jei-1.20.1-forge-15.2.0.27.jar]\n",
    );
    input.mods = vec![
        m("jei-1.20.1-forge-15.2.0.27.jar"),
        m("jei-1.20.1-forge-15.3.0.4.jar"),
        m("other.jar"),
    ];
    let d = analyze(&input);
    let x = get(&d, "duplicate_mods");
    assert_eq!(
        x.fix,
        Some(FixAction::DisableMod {
            file_name: "jei-1.20.1-forge-15.2.0.27.jar".into()
        })
    );
}

/// Forge up to 1.12 says the id and the two files, and one can be in the folder where it leaves what
/// it takes out of other jars: with no fix that is sure, at least they are named.
#[test]
fn the_duplicate_of_old_forge_has_its_mod_and_its_files() {
    let line = |a: &str, b: &str| {
        format!(
            "[10:05:53] [Client thread/FATAL] [FML]: Found a duplicate mod craftAPI at [{a}, {b}]\n"
        )
    };
    let of = |text: &str, mods: &[&str]| {
        let mut input = crash(text);
        input.loader = LoaderKind::Forge;
        input.mods = mods.iter().map(|f| m(f)).collect();
        let ds = analyze(&input);
        ds.into_iter().find(|d| d.kind == "duplicate_mods").unwrap()
    };
    for (extracted, top) in [
        (
            "/g/mods/1.12.2/Craft-1.0.0.jar",
            "/g/mods/CraftAPI-1.0.1.jar",
        ),
        (
            "C:\\My mods\\g\\mods\\1.12.2\\Craft-1.0.0.jar",
            "C:\\My mods\\g\\mods\\CraftAPI-1.0.1.jar",
        ),
    ] {
        let d = of(&line(extracted, top), &["CraftAPI-1.0.1.jar"]);
        assert_eq!(d.culprit.as_deref(), Some("craftapi"));
        assert_eq!(d.params["mod_id"], "craftapi");
        assert_eq!(
            d.params["files"],
            "1.12.2/Craft-1.0.0.jar, CraftAPI-1.0.1.jar"
        );
        assert!(d.fix.is_none());
    }
    // Both in `mods/`: one of them can go, as with the other loaders.
    let mods = ["Craft-1.0.0.jar", "CraftAPI-1.0.1.jar"];
    let d = of(
        &line("/g/mods/Craft-1.0.0.jar", "/g/mods/CraftAPI-1.0.1.jar"),
        &mods,
    );
    assert_eq!(d.params["mod_id"], "craftapi");
    assert_eq!(d.params["files"], "Craft-1.0.0.jar, CraftAPI-1.0.1.jar");
    assert_eq!(
        d.fix,
        Some(FixAction::DisableMod {
            file_name: "Craft-1.0.0.jar".into()
        })
    );
    // The copy that a browser downloads twice.
    let mods = ["Craft-1.0 (1).jar", "Craft-1.0.jar"];
    let d = of(
        &line("/g/mods/Craft-1.0.jar", "/g/mods/Craft-1.0 (1).jar"),
        &mods,
    );
    assert!(d.fix.is_some());
    // The next lines are about other mods, with their own files.
    let others = |folder: &str| {
        let beta = line(&format!("/g/mods/{folder}beta-1.jar"), "/g/mods/beta-2.jar");
        let first = line(&format!("/g/mods/{folder}craft-1.jar"), "/g/mods/craft-2.jar");
        first + &beta.replace("craftAPI", "beta")
    };
    let mods = ["beta-1.jar", "beta-2.jar", "craft-1.jar", "craft-2.jar"];
    let d = of(&others(""), &mods);
    assert_eq!(d.params["files"], "craft-1.jar, craft-2.jar");
    let d = of(&others("1.12.2/"), &["beta-2.jar", "craft-2.jar"]);
    assert_eq!(d.params["files"], "1.12.2/craft-1.jar, craft-2.jar");
    assert!(d.fix.is_none());
    // Files that are not in `mods/` are not named.
    let d = of(
        &line("/g/coremods/a.jar", "/g/mods/CraftAPI-1.0.1.jar"),
        &["CraftAPI-1.0.1.jar"],
    );
    assert!(!d.params.contains_key("files") && d.fix.is_none());
}

#[test]
fn mods_duplicados_por_id_de_fabric() {
    let mut input = crash("Found duplicate mods:\n\tMod ID: 'lithium' ...\n");
    input.mods = vec![m("lithium-fabric-0.11.jar"), m("lithium-fabric-0.12.jar")];
    let d = analyze(&input);
    let x = get(&d, "duplicate_mods");
    assert_eq!(x.culprit.as_deref(), Some("lithium"));
    assert_eq!(
        x.fix,
        Some(FixAction::DisableMod {
            file_name: "lithium-fabric-0.11.jar".into()
        })
    );
}

#[test]
fn archivo_zip_corrupto_con_mod() {
    let mut input = crash(
        "Caused by: java.util.zip.ZipException: error in opening zip file /home/u/instances/x/game/mods/BrokenMod-1.2.jar\n\tat java.base/java.util.zip.ZipFile$Source.<init>\n",
    );
    input.mods = vec![m("BrokenMod-1.2.jar"), m("ok.jar")];
    let d = analyze(&input);
    let x = get(&d, "corrupted_archive");
    assert_eq!(x.culprit.as_deref(), Some("BrokenMod-1.2.jar"));
    assert_eq!(
        x.fix,
        Some(FixAction::DisableMod {
            file_name: "BrokenMod-1.2.jar".into()
        })
    );
}

#[test]
fn archivo_zip_corrupto_sin_mod_en_la_lista() {
    let d = analyze(&crash(
        "java.util.zip.ZipException: zip END header not found\n",
    ));
    let x = get(&d, "corrupted_archive");
    assert_eq!(x.fix, None);
    assert_eq!(x.category, Category::CorruptedFile);
}

/// NeoForge does not say which file it is: the one that cannot be opened.
#[test]
fn a_damaged_file_that_the_log_does_not_name() {
    let mut input = log(
        "Failure details:\nAn unexpected IO error occurred trying to setup the game directory\nzip END header not found\n",
    );
    input.mods = vec![m("ok.jar"), m("[地图] xaeroworldmap-1.40.11.jar")];
    let jar = |file: &str, enabled| JarMeta::Corrupt {
        file: file.into(),
        enabled,
        error: "invalid Zip archive".into(),
    };
    input.jars = Some(vec![jar("[地图] xaeroworldmap-1.40.11.jar", true)]);
    let d = analyze(&input);
    assert_eq!(kinds(&d), ["corrupted_archive"]);
    assert_eq!(
        d[0].fix,
        Some(FixAction::DisableMod {
            file_name: "[地图] xaeroworldmap-1.40.11.jar".into()
        })
    );
    // One that is disabled does not stop the game.
    input.jars = Some(vec![jar("old.jar.disabled", false)]);
    assert_eq!(get(&analyze(&input), "corrupted_archive").fix, None);

    // Once it is out of the way there is nothing left to fix.
    let file = "[地图] xaeroworldmap-1.40.11.jar";
    input.jars = Some(vec![jar(&format!("{file}.disabled"), false)]);
    input.mods.remove(1);
    input.mods_changed = true;
    input.applied = vec![FixAction::DisableMod {
        file_name: file.into(),
    }];
    assert_eq!(kinds(&analyze(&input)), ["fixed_since_last_game"]);

    // Other changes in mods/ do not solve it, neither if the file is there nor if it is not a mod.
    for path in ["/x/mods/ok.jar", "/x/libraries/org/lib-1.0.jar"] {
        let mut input = log(&format!(
            "java.util.zip.ZipException: error in opening zip file {path}\n"
        ));
        input.mods = vec![m("ok.jar"), m("new.jar")];
        input.jars = Some(Vec::new());
        input.mods_changed = true;
        input.applied = vec![FixAction::DisableMod {
            file_name: "other.jar".into(),
        }];
        assert_eq!(kinds(&analyze(&input)), ["corrupted_archive"], "{path}");
    }

    // A healthy mod named next to the error is not the damaged one.
    let mut input = log(
        "[main/INFO] [loading.moddiscovery.ModDiscoverer/SCAN]: Found mod file \"ok.jar\"\nzip END header not found\n",
    );
    input.mods = vec![m("ok.jar"), m("bad.jar")];
    input.jars = Some(vec![jar("bad.jar", true)]);
    let d = analyze(&input);
    assert_eq!(kinds(&d), ["corrupted_archive"]);
    assert_eq!(d[0].culprit.as_deref(), Some("bad.jar"));
    input.jars = Some(Vec::new());
    assert_eq!(get(&analyze(&input), "corrupted_archive").fix, None);
}

#[test]
fn options_txt_ilegible() {
    let d = analyze(&log(
        "[12:00:01] [Render thread/ERROR]: Failed to load options.txt: bad nbt\n",
    ));
    let x = get(&d, "corrupted_options");
    assert_eq!(
        x.fix,
        Some(FixAction::DeleteInstanceFile {
            relative_path: "options.txt".into()
        })
    );
    // A normal line that names the file triggers nothing.
    assert!(analyze(&log("[12:00:01] [main/INFO]: Reading options.txt\n")).is_empty());
}

#[test]
fn servers_dat_ilegible() {
    let d = analyze(&log(
        "[12:00:01] [Render thread/ERROR]: Couldn't load server list\njava.io.EOFException: servers.dat\n",
    ));
    assert_eq!(
        get(&d, "corrupted_servers_dat").fix,
        Some(FixAction::DeleteInstanceFile {
            relative_path: "servers.dat".into()
        })
    );
}

#[test]
fn bloqueo_de_sesion() {
    let d = analyze(&crash(
        "java.io.IOException: Failed to check session lock, aborting\n",
    ));
    let x = get(&d, "session_lock_corrupted");
    assert_eq!(x.fix, Some(FixAction::ClearWorldLocks));
    assert_eq!(x.category, Category::WorldCorruption);
}

#[test]
fn entidad_que_rompe_el_tick() {
    let mut input = crash(
        "---- Minecraft Crash Report ----\nDescription: Ticking entity\n\njava.lang.NullPointerException: Ticking entity\n\n-- Entity being ticked --\nDetails:\n\tEntity Type: alexsmobs:crow (com.github.alexthe666.alexsmobs.entity.EntityCrow)\n\tEntity ID: 1234\n",
    );
    input.mods = vec![m("alexsmobs-1.22.9.jar")];
    let d = analyze(&input);
    let x = get(&d, "world_tick_crash_known");
    assert_eq!(x.culprit.as_deref(), Some("alexsmobs:crow"));
    assert_eq!(param(x, "namespace"), "alexsmobs");
    assert_eq!(param(x, "mod_file"), "alexsmobs-1.22.9.jar");
    assert_eq!(x.fix, None);
}

#[test]
fn error_al_actualizar_el_mundo_sin_entidad() {
    let d = analyze(&crash(
        "Description: Exception ticking world\n\njava.lang.IllegalStateException: x\n",
    ));
    assert_eq!(get(&d, "world_tick_crash_unknown").fix, None);
}

#[test]
fn verify_error_con_mod_cerca() {
    let mut input = crash(
        "Caused by: java.lang.VerifyError: Bad type on operand stack\n\tat knot//com.example.Thing (badmod-2.0.jar)\n",
    );
    input.mods = vec![m("badmod-2.0.jar")];
    let d = analyze(&input);
    assert_eq!(
        get(&d, "verify_error").culprit.as_deref(),
        Some("badmod-2.0.jar")
    );
}

#[test]
fn optifine_con_nosuchmethoderror() {
    let mut input = crash(
        "Description: Rendering overlay\n\njava.lang.NoSuchMethodError: 'void net.optifine.Config.checkGlError(java.lang.String)'\n",
    );
    input.mods = vec![m("OptiFine_1.20.1_HD_U_I6.jar"), m("OptiFabric-1.14.jar")];
    let d = analyze(&input);
    let x = get(&d, "optifine_incompatibility");
    assert_eq!(
        x.fix,
        Some(FixAction::DisableMod {
            file_name: "OptiFine_1.20.1_HD_U_I6.jar".into()
        })
    );
    // Without a mention of OptiFine, the same error is not attributed to it.
    let d = analyze(&crash("java.lang.NoSuchMethodError: 'void a.B.c()'\n"));
    assert!(!kinds(&d).contains(&"optifine_incompatibility"));
}

// --- loader ---------------------------------------------------------------------------

#[test]
fn loader_roto_se_reinstala() {
    let mut input = log(
        "Exception in thread \"main\" java.lang.NoClassDefFoundError: net/fabricmc/loader/impl/launch/knot/KnotClient\n",
    );
    input.loader = LoaderKind::Fabric;
    let d = analyze(&input);
    assert_eq!(
        get(&d, "loader_install_broken").fix,
        Some(FixAction::ReinstallLoader)
    );

    input.loader = LoaderKind::Vanilla;
    let d = analyze(&input);
    assert_eq!(get(&d, "loader_install_broken").fix, None);
}

#[test]
fn mod_de_otro_loader() {
    let mut input = crash("java.lang.NoClassDefFoundError: net/minecraftforge/fml/common/Mod\n");
    input.loader = LoaderKind::Fabric;
    input.mods = vec![
        m("create-forge-0.5.1.jar"),
        m("fabric-api-0.91.0.jar"),
        m("ForgeConfigAPIPort-v8.0.0-1.20.1-Fabric.jar"),
        m("neoforge-only-mod.jar"),
    ];
    let d = analyze(&input);
    let culprits: Vec<_> = d
        .iter()
        .filter(|x| x.kind == "wrong_loader_mod")
        .filter_map(|x| x.culprit.as_deref())
        .collect();
    assert_eq!(culprits.len(), 2);
    assert!(culprits.contains(&"create-forge-0.5.1.jar"));
    assert!(culprits.contains(&"neoforge-only-mod.jar"));
    // With the cause known, the loader installation is not accused.
    assert!(!kinds(&d).contains(&"loader_install_broken"));
    // Unique ids so that they can be fixed separately.
    let ids: Vec<_> = d
        .iter()
        .filter(|x| x.kind == "wrong_loader_mod")
        .map(|x| x.id.as_str())
        .collect();
    assert_eq!(ids, vec!["wrong_loader_mod", "wrong_loader_mod-2"]);
}

/// NeoForge skips the Fabric mods and says so in every game; Connector loads them afterwards.
#[test]
fn a_skipped_fabric_mod_loads_with_connector() {
    let text = "\
[04:14:21.475] [main/WARN] [loading.moddiscovery.ModDiscoverer/SCAN]: Skipping jar. File mods/capes-1.5.4+1.21-fabric.jar is a Fabric mod and cannot be loaded
[04:14:21.480] [main/WARN] [loading.moddiscovery.ModDiscoverer/SCAN]: Skipping jar. File mods/old-1.0.jar is for Minecraft Forge or an older version of NeoForge, and cannot be loaded
";
    let mut input = log(text);
    input.loader = LoaderKind::NeoForge;
    input.mods = vec![m("capes-1.5.4+1.21-fabric.jar"), m("old-1.0.jar")];
    let blamed = |input: &DoctorInput| {
        let mut files: Vec<_> = (analyze(input).into_iter())
            .filter(|d| d.kind == "wrong_loader_mod")
            .filter_map(|d| d.culprit)
            .collect();
        files.sort();
        files
    };
    assert_eq!(
        blamed(&input),
        ["capes-1.5.4+1.21-fabric.jar", "old-1.0.jar"]
    );
    input.mods.push(m("connector-2.0.0-beta.8+1.21.1-full.jar"));
    assert_eq!(blamed(&input), ["old-1.0.jar"]);
}

#[test]
fn mod_de_fabric_en_forge_salvo_con_connector() {
    let mut input = crash("java.lang.NoClassDefFoundError: net/fabricmc/api/ModInitializer\n");
    input.loader = LoaderKind::Forge;
    input.mods = vec![m("fabric-api-0.91.0.jar")];
    assert!(kinds(&analyze(&input)).contains(&"wrong_loader_mod"));
    input.mods.push(m("connector-1.0.0-beta.jar"));
    assert!(!kinds(&analyze(&input)).contains(&"wrong_loader_mod"));
}

#[test]
fn mod_de_otro_loader_exige_pruebas_y_crash() {
    let mut input = DoctorInput {
        loader: LoaderKind::Fabric,
        mods: vec![m("create-forge-0.5.1.jar")],
        ..DoctorInput::default()
    };
    assert!(analyze(&input).is_empty());
    input.crash_text = Some("Description: Rendering\n\njava.lang.RuntimeException: boom\n".into());
    assert!(!kinds(&analyze(&input)).contains(&"wrong_loader_mod"));
}

#[test]
fn pares_incompatibles() {
    let input = DoctorInput {
        mods: vec![
            m("OptiFine_1.20.1_HD_U_I6.jar"),
            m("sodium-fabric-0.5.8.jar"),
            m("iris-mc1.20.1-1.6.11.jar"),
            m("phosphor-fabric-mc1.19.4-0.8.1.jar"),
            m("starlight-1.1.2+fabric.jar"),
            m("FabricProxy-Lite-2.8.0.jar"),
            m("FabricProxy-1.0.jar"),
        ],
        ..DoctorInput::default()
    };
    let d = analyze(&input);
    assert_eq!(
        kinds(&d)
            .into_iter()
            .filter(|k| k.starts_with("incompatible_pair_"))
            .count(),
        4
    );
    let x = get(&d, "incompatible_pair_optifine_sodium");
    assert_eq!(x.severity, Severity::Warning);
    assert_eq!(
        x.fix,
        Some(FixAction::DisableMod {
            file_name: "OptiFine_1.20.1_HD_U_I6.jar".into()
        })
    );
    assert_eq!(
        get(&d, "incompatible_pair_phosphor_starlight").fix,
        Some(FixAction::DisableMod {
            file_name: "phosphor-fabric-mc1.19.4-0.8.1.jar".into()
        })
    );
    assert_eq!(
        get(&d, "incompatible_pair_fabricproxy_fabricproxy-lite").fix,
        Some(FixAction::DisableMod {
            file_name: "FabricProxy-1.0.jar".into()
        })
    );
    // There is no crash: an `unknown_crash` is not invented.
    assert!(!kinds(&d).contains(&"unknown_crash"));
}

#[test]
fn pares_ignoran_desactivados_y_aislados() {
    let input = DoctorInput {
        mods: vec![
            m("OptiFine_1.20.1_HD_U_I6.jar"),
            ModFile {
                file_name: "sodium-fabric-0.5.8.jar.disabled".into(),
                enabled: false,
            },
            m("sodium-extra-fabric-0.5.4.jar"),
            m("iris-flywheel-compat-1.0.jar"),
        ],
        ..DoctorInput::default()
    };
    let d = analyze(&input);
    // Sodium Extra also needs Sodium and clashes with OptiFine, but the others do not count.
    assert_eq!(kinds(&d), vec!["incompatible_pair_optifine_sodium"]);
    assert!(get(&d, "incompatible_pair_optifine_sodium").params["mods"].contains("sodium-extra"));
}

// --- graphics and system --------------------------------------------------------------------

fn hs_err(frame: &str) -> DoctorInput {
    DoctorInput {
        hs_err_text: Some(format!(
            "#\n# A fatal error has been detected by the Java Runtime Environment:\n#\n#  SIGSEGV (0xb) at pc=0x00007f1a2b3c4d5e, pid=4321, tid=4399\n#\n# JRE version: OpenJDK Runtime Environment (21.0.4+7) (build 21.0.4+7)\n# Problematic frame:\n# {frame}\n#\n"
        )),
        ..DoctorInput::default()
    }
}

#[test]
fn driver_grafico_por_fabricante() {
    for (frame, gpu) in [
        ("C  [nvoglv64.dll+0x1a2b3c]", "NVIDIA"),
        ("C  [libnvidia-glcore.so.535.129.03+0x1d4a3b]", "NVIDIA"),
        ("C  [atio6axx.dll+0x7f3a21]", "AMD"),
        ("C  [radeonsi_dri.so+0x9a1b2c]", "AMD"),
        ("C  [ig9icd64.dll+0x44aa10]", "Intel"),
        ("C  [iris_dri.so+0x5b6c7d]", "Intel"),
    ] {
        let d = analyze(&hs_err(frame));
        let x = get(&d, "native_driver_crash");
        assert_eq!(param(x, "gpu"), gpu, "{frame}");
        assert_eq!(x.category, Category::GraphicsDriver);
        assert!(!kinds(&d).contains(&"unknown_crash"), "{frame}");
    }
    // Graphics library with no known manufacturer.
    let d = analyze(&hs_err("C  [liblwjgl_opengl.so+0x1234]"));
    assert!(!get(&d, "native_driver_crash").params.contains_key("gpu"));
}

#[test]
fn fallo_nativo_que_no_es_del_driver_queda_como_desconocido() {
    let input = hs_err("V  [libjvm.so+0x8c1f3a]  Symbol::equals(Symbol*) const+0x1a");
    let d = analyze(&input);
    assert_eq!(kinds(&d), vec!["unknown_crash"]);
    let excerpt = crash_excerpt(&input).unwrap();
    assert!(excerpt.starts_with("Problematic frame:"), "{excerpt}");
    assert!(excerpt.contains("libjvm.so"));
    // A Java frame is not from the driver either.
    assert!(
        !kinds(&analyze(&hs_err(
            "J 1234 c2 net.minecraft.Foo.bar()V (12 bytes) @ 0x00007f"
        )))
        .contains(&"native_driver_crash")
    );
}

#[test]
fn firmas_de_una_cadena() {
    for (text, kind, severity) in [
        (
            "GLFW error 65543: WGL: The driver does not appear to support OpenGL.",
            "vanilla_opengl_not_supported",
            Severity::Critical,
        ),
        (
            "java.lang.IllegalStateException: Your graphics card is not compatible with minimum OpenGL version 3.2",
            "vanilla_opengl_not_supported",
            Severity::Critical,
        ),
        (
            "org.lwjgl.LWJGLException: Pixel format not accelerated",
            "pixel_format_not_accelerated",
            Severity::Critical,
        ),
        (
            "java.net.BindException: Address already in use: bind",
            "address_already_in_use",
            Severity::Warning,
        ),
        (
            "java.io.IOException: Too many open files",
            "too_many_open_files",
            Severity::Warning,
        ),
        (
            "java.io.IOException: No space left on device",
            "disk_full",
            Severity::Critical,
        ),
        (
            "java.nio.file.AccessDeniedException: /home/u/instances/x/game/saves/w/level.dat",
            "access_denied_writing",
            Severity::Warning,
        ),
        (
            "java.io.IOException: Access is denied",
            "access_denied_writing",
            Severity::Warning,
        ),
    ] {
        let d = analyze(&crash(text));
        let x = get(&d, kind);
        assert_eq!(x.severity, severity, "{kind}");
        assert_eq!(x.fix, None);
        assert!(!kinds(&d).contains(&"unknown_crash"), "{kind}");
    }
}

#[test]
fn coincidencias_sin_distinguir_mayusculas() {
    let d = analyze(&log("JAVA.NET.BINDEXCEPTION: ADDRESS ALREADY IN USE"));
    assert!(kinds(&d).contains(&"address_already_in_use"));
}

// --- memory without a crash ---------------------------------------------------

#[test]
fn memoria_casi_igual_a_la_ram() {
    let input = DoctorInput {
        memory_mb: 7800,
        total_memory_mb: Some(8192),
        ..DoctorInput::default()
    };
    let d = analyze(&input);
    let x = get(&d, "memory_exceeds_ram");
    assert_eq!(x.severity, Severity::Warning);
    assert_eq!(x.fix, Some(FixAction::SetMemory { mb: 4096 }));
    let ok = DoctorInput {
        memory_mb: 4096,
        total_memory_mb: Some(8192),
        ..DoctorInput::default()
    };
    assert!(analyze(&ok).is_empty());
    let sin_dato = DoctorInput {
        memory_mb: 65536,
        total_memory_mb: None,
        ..DoctorInput::default()
    };
    assert!(analyze(&sin_dato).is_empty());
}

#[test]
fn poca_memoria_para_muchos_mods() {
    let mods: Vec<_> = (0..41).map(|i| m(&format!("mod-{i}.jar"))).collect();
    let input = DoctorInput {
        memory_mb: 1024,
        total_memory_mb: Some(16384),
        mods: mods.clone(),
        ..DoctorInput::default()
    };
    let d = analyze(&input);
    let x = get(&d, "low_memory_for_mods");
    assert_eq!(x.severity, Severity::Info);
    assert_eq!(x.fix, Some(FixAction::SetMemory { mb: 4096 }));
    let pocos = DoctorInput {
        memory_mb: 1024,
        mods: mods[..40].to_vec(),
        ..DoctorInput::default()
    };
    assert!(analyze(&pocos).is_empty());
    let suficiente = DoctorInput {
        memory_mb: 2048,
        mods,
        ..DoctorInput::default()
    };
    assert!(analyze(&suficiente).is_empty());
}

// --- crash desconocido, orden y confianza ---------------------------------------------------

#[test]
fn crash_desconocido_con_extracto() {
    let input = crash(
        "---- Minecraft Crash Report ----\nTime: x\nDescription: Rendering screen\n\njava.lang.NullPointerException: Rendering screen\n",
    );
    let d = analyze(&input);
    assert_eq!(kinds(&d), vec!["unknown_crash"]);
    assert_eq!(param(&d[0], "excerpt"), "Description: Rendering screen");
    assert_eq!(d[0].category, Category::Unknown);
    assert_eq!(
        crash_excerpt(&input).as_deref(),
        Some("Description: Rendering screen")
    );
}

#[test]
fn extracto_prefiere_description_y_cae_en_caused_by() {
    let input = crash(
        "java.lang.RuntimeException: x\n\tat a.b\nCaused by: java.lang.IllegalStateException: y\n",
    );
    assert_eq!(
        crash_excerpt(&input).as_deref(),
        Some("Caused by: java.lang.IllegalStateException: y")
    );
    assert_eq!(crash_excerpt(&DoctorInput::default()), None);
    // Without an abnormal exit there is no excerpt even if the log has a `Caused by:`.
    assert_eq!(
        crash_excerpt(&log("Caused by: java.io.IOException: x")),
        None
    );
}

#[test]
fn crash_desconocido_con_aviso_estatico_sigue_apareciendo() {
    let mut input = crash("Description: Rendering screen\n");
    input.mods = vec![
        m("OptiFine_1.20.1_HD_U_I6.jar"),
        m("sodium-fabric-0.5.8.jar"),
    ];
    let d = analyze(&input);
    assert!(kinds(&d).contains(&"unknown_crash"));
    assert!(kinds(&d).contains(&"incompatible_pair_optifine_sodium"));
}

#[test]
fn sin_datos_no_hay_diagnosticos() {
    assert!(analyze(&DoctorInput::default()).is_empty());
    assert!(analyze(&log("[12:00:00] [main/INFO]: Setting user: Steve\n[12:00:03] [Render thread/INFO]: Sound engine started\n")).is_empty());
}

#[test]
fn orden_por_gravedad_y_confianza() {
    let mut input = crash(
        "java.io.IOException: Too many open files\njava.io.IOException: No space left on device\n",
    );
    input.memory_mb = 7900;
    input.total_memory_mb = Some(8192);
    input.mods = (0..45).map(|i| m(&format!("m{i}.jar"))).collect();
    let d = analyze(&input);
    let sev: Vec<_> = d.iter().map(|x| x.severity).collect();
    let mut sorted = sev.clone();
    sorted.sort();
    assert_eq!(sev, sorted);
    assert_eq!(d[0].kind, "disk_full");
    assert_eq!(d.last().unwrap().severity, Severity::Warning);
}

#[test]
fn solo_en_el_log_baja_la_confianza() {
    let text = "java.io.IOException: No space left on device";
    let en_crash = analyze(&crash(text));
    let en_log = analyze(&log(text));
    assert_eq!(get(&en_crash, "disk_full").confidence, 90);
    assert_eq!(get(&en_log, "disk_full").confidence, 75);
}

#[test]
fn fix_action_serializa_con_etiqueta() {
    let f = FixAction::DisableMod {
        file_name: "a.jar".into(),
    };
    assert_eq!(
        serde_json::to_string(&f).unwrap(),
        r#"{"type":"disable_mod","file_name":"a.jar"}"#
    );
    assert_eq!(
        serde_json::to_string(&FixAction::ClearJvmArgs).unwrap(),
        r#"{"type":"clear_jvm_args"}"#
    );
    let back: FixAction = serde_json::from_str(r#"{"type":"set_memory","mb":3072}"#).unwrap();
    assert_eq!(back, FixAction::SetMemory { mb: 3072 });
    let json = serde_json::to_value(Severity::Critical).unwrap();
    assert_eq!(json, "critical");
    assert_eq!(serde_json::to_value(Category::JvmArgs).unwrap(), "jvm_args");
}

// --- diagnose + apply_fix sobre disco -----------------------------------------------------------

fn fabric() -> GameVersion {
    GameVersion {
        mc: "1.20.4".into(),
        loader: LoaderKind::Fabric,
        loader_version: Some("0.15.7".into()),
        extra: Default::default(),
    }
}

fn write(path: &std::path::Path, text: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

fn set_age(path: &std::path::Path, secs_ago: u64) {
    let f = std::fs::File::options().write(true).open(path).unwrap();
    f.set_modified(SystemTime::now() - Duration::from_secs(secs_ago))
        .unwrap();
}

/// The packs change what their mods ask for in `config/fabric_loader_dependencies.json`.
#[tokio::test]
async fn what_the_pack_overrides_is_not_missing() {
    let dir = tempfile::tempdir().unwrap();
    let core = core(dir.path()).await;
    let new = NewInstance {
        name: "Pack".into(),
        game: fabric(),
    };
    let inst = core.create_instance(new).await.unwrap();
    let game_dir = core.instance_game_dir(&inst.id).unwrap();
    std::fs::create_dir_all(game_dir.join("mods")).unwrap();
    let jar = |file: &str, meta| {
        std::fs::write(
            game_dir.join("mods").join(file),
            metadata::tests::fabric_jar(meta),
        )
        .unwrap();
    };
    jar(
        "quests.jar",
        serde_json::json!({"id": "quests", "version": "1.0", "depends": {"ftbquests": "*", "lib": "*"}}),
    );
    jar(
        "bosses.jar",
        serde_json::json!({"id": "bosses", "version": "1.0", "breaks": {"quests": "*"}}),
    );
    let found = async || {
        let d = core.diagnose(&inst.id).await.unwrap().diagnoses;
        let mut d: Vec<_> = (d.iter())
            .map(|d| (d.kind.clone(), d.culprit.clone().unwrap_or_default()))
            .collect();
        d.sort();
        d
    };
    let expect = |list: &[(&str, &str)]| -> Vec<_> {
        (list.iter())
            .map(|(k, c)| (k.to_string(), c.to_string()))
            .collect()
    };
    let (clash, quests, lib) = (
        ("incompatible_mods", "bosses"),
        ("missing_dependency", "ftbquests"),
        ("missing_dependency", "lib"),
    );
    assert_eq!(found().await, expect(&[clash, quests, lib]));

    let config = game_dir.join("config/fabric_loader_dependencies.json");
    for (overrides, left) in [
        (
            r#""quests": {"-depends": {"ftbquests": ""}}"#,
            vec![clash, lib],
        ),
        (
            r#""quests": {"depends": {}}, "bosses": {"breaks": {}}"#,
            vec![],
        ),
        // Without a sign, the other two do not count.
        (
            r#""quests": {"depends": {"lib": "*"}, "+depends": {"ftbquests": "*"}}"#,
            vec![clash, lib],
        ),
        (r#""other": {"depends": {}}"#, vec![clash, quests, lib]),
        // What `+` adds goes with what it already asked for: `bosses` is not at the version 2.
        (
            r#""bosses": {"+depends": {"quests": ">=2"}, "breaks": {}}, "quests": {"depends": {"bosses": "1.0"}, "breaks": {}}"#,
            vec![("dependency_version_mismatch", "quests")],
        ),
    ] {
        write(
            &config,
            // As the Notepad of Windows saves it.
            &format!("\u{feff}{{\"version\": 1, \"overrides\": {{{overrides}}}}}"),
        );
        assert_eq!(found().await, expect(&left), "{overrides}");
    }
    // Neither does the loader forget the first one.
    let old = metadata::tests::fabric(
        "lib.jar",
        serde_json::json!({"id": "lib", "version": "1.0"}),
    );
    let needs = serde_json::json!({"id": "a", "version": "1.0", "depends": {"lib": ">=2"}});
    let mut jars = vec![metadata::tests::fabric("a.jar", needs), old];
    write(
        &config,
        r#"{"overrides": {"a": {"+depends": {"lib": "*"}}}}"#,
    );
    metadata::override_dependencies(&mut jars, &game_dir);
    let target = metadata::Target {
        mc: "1.20.4",
        loader: LoaderKind::Fabric,
        loader_version: None,
    };
    assert!(!metadata::Now::new(&jars, target).solves(Some("a"), "lib"));
    write(&config, "{ cut");
    assert_eq!(found().await, expect(&[clash, quests, lib]));
}

/// A `.last_launch.json` with an extreme start time (a hand edit, a broken clock) does not
/// make the analysis panic: the record only narrows which crash reports count.
#[tokio::test]
async fn an_extreme_launch_time_does_not_break_the_analysis() {
    let dir = tempfile::tempdir().unwrap();
    let core = core(dir.path()).await;
    let inst = core
        .create_instance(NewInstance {
            name: "Marcas".into(),
            game: fabric(),
        })
        .await
        .unwrap();
    for started_at in [i64::MIN, -1, i64::MAX] {
        let record = crate::sessions::LaunchRecord {
            started_at,
            pid: None,
            running: false,
            ended_at: None,
            stop_requested: false,
            game: None,
            ending: None,
        };
        core.write_launch_record(&inst.id, &record).await.unwrap();
        core.diagnose(&inst.id).await.unwrap();
    }
}

/// Playing right after a fix: the report of the game before it does not count for the new one.
#[tokio::test]
async fn the_report_of_the_game_before_is_not_of_this_one() {
    let dir = tempfile::tempdir().unwrap();
    let core = core(dir.path()).await;
    let inst = core
        .create_instance(NewInstance {
            name: "Again".into(),
            game: fabric(),
        })
        .await
        .unwrap();
    let report = core
        .instance_game_dir(&inst.id)
        .unwrap()
        .join("crash-reports/crash-1-client.txt");
    write(
        &report,
        "---- Minecraft Crash Report ----\njava.lang.OutOfMemoryError: Java heap space\n",
    );
    let written = std::fs::metadata(&report)
        .unwrap()
        .modified()
        .unwrap()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64;
    for (started_at, healthy) in [(written, false), (written + 15, true)] {
        let record = crate::sessions::LaunchRecord {
            started_at,
            pid: None,
            running: false,
            ended_at: None,
            stop_requested: false,
            game: None,
            ending: None,
        };
        core.write_launch_record(&inst.id, &record).await.unwrap();
        let report = core.diagnose(&inst.id).await.unwrap();
        assert_eq!(report.healthy, healthy, "{:?}", report.diagnoses);
        assert_eq!(report.crash_report_path.is_none(), healthy);
    }
}

#[tokio::test]
async fn diagnostica_una_instancia_vacia() {
    let dir = tempfile::tempdir().unwrap();
    let core = core(dir.path()).await;
    let inst = core
        .create_instance(NewInstance {
            name: "Limpia".into(),
            game: fabric(),
        })
        .await
        .unwrap();
    let report = core.diagnose(&inst.id).await.unwrap();
    assert!(report.crash_report_path.is_none());
    assert!(report.crash_excerpt.is_none());
    assert!(
        report
            .diagnoses
            .iter()
            .all(|d| d.severity == Severity::Info || d.kind == "memory_exceeds_ram")
    );
    assert!(core.diagnose("no-existe").await.is_err());
}

/// On Forge 1.12.2, of two jars whose `mods.toml` asks for a newer game, only the one whose
/// class is for modern Forge is reported.
#[tokio::test]
async fn old_forge_looks_at_the_class_and_not_at_mods_toml() {
    use metadata::tests::{MOD, class_with, jar, toml_for};
    let dir = tempfile::tempdir().unwrap();
    let core = core(dir.path()).await;
    let inst = core
        .create_instance(NewInstance {
            name: "Old Forge".into(),
            game: GameVersion {
                mc: "1.12.2".into(),
                loader: LoaderKind::Forge,
                loader_version: Some("14.23.5.2860".into()),
                extra: Default::default(),
            },
        })
        .await
        .unwrap();
    let mods = core.instance_game_dir(&inst.id).unwrap().join("mods");
    std::fs::create_dir_all(&mods).unwrap();
    for (id, value) in [("universal", "modid"), ("modern", "value")] {
        let bytes = jar(&[
            ("META-INF/mods.toml", toml_for(id, "[1.17.1,)").as_bytes()),
            ("a/Main.class", &class_with(MOD, &[value])),
        ]);
        std::fs::write(mods.join(format!("{id}.jar")), bytes).unwrap();
    }
    let report = core.diagnose(&inst.id).await.unwrap();
    let blamed: Vec<_> = report
        .diagnoses
        .iter()
        .filter(|d| d.kind == "dependency_version_mismatch")
        .map(|d| d.culprit.as_deref())
        .collect();
    assert_eq!(blamed, [Some("modern.jar")]);
}

/// What Forge 1.7.10 writes in every game, also when nothing is wrong (rapid_optimization 1.7.10).
const FORGE_SPECS: &str = "\
[02:53:44] [Client thread/INFO] [STDOUT]: [cpw.mods.fml.client.SplashProgress:start:188]: ---- Minecraft Crash Report ----
// Don't be sad. I'll do better next time, I promise!

Time: 12/24/26 2:53 AM
Description: Loading screen debug info

This is just a prompt for computer specs to be printed. THIS IS NOT A ERROR


A detailed walkthrough of the error, its code path and all known details is as follows:
---------------------------------------------------------------------------------------

-- System Details --
Details:
\tMinecraft Version: 1.7.10
\tMixins in Stacktrace: 
\t\tcpw.mods.fml.client.SplashProgress:
\t\t\tmixins.angelica.early.json:angelica.archaic.AccessorSplashProgress from mod angelica
";

#[tokio::test]
async fn the_specs_that_old_forge_writes_are_not_a_crash() {
    let dir = tempfile::tempdir().unwrap();
    let core = core(dir.path()).await;
    let inst = core
        .create_instance(NewInstance {
            name: "Old Forge".into(),
            game: GameVersion {
                mc: "1.7.10".into(),
                loader: LoaderKind::Forge,
                loader_version: Some("10.13.4.1614".into()),
                extra: Default::default(),
            },
        })
        .await
        .unwrap();
    let log = core.instance_dir(&inst.id).unwrap().join("logs/latest.log");
    let end = "[02:54:09] [Sound Library Loader/INFO]: Sound engine started\n";

    write(&log, &format!("{FORGE_SPECS}{end}"));
    let report = core.diagnose(&inst.id).await.unwrap();
    assert!(report.healthy, "{:?}", report.diagnoses);
    assert_eq!(report.crash_excerpt, None);

    // What Java itself writes when it dies has no time, and comes right after them.
    write(
        &log,
        &format!(
            "{FORGE_SPECS}#\n# There is insufficient memory for the Java Runtime Environment to continue.\n"
        ),
    );
    let report = core.diagnose(&inst.id).await.unwrap();
    assert_eq!(report.diagnoses[0].kind, "out_of_memory");

    // A crash after them is still seen, and explained by its own lines.
    let crash = "[02:54:10] [Client thread/INFO] [STDOUT]: ---- Minecraft Crash Report ----\n\
        Description: Initializing game\n\njava.lang.OutOfMemoryError: Java heap space\n";
    write(&log, &format!("{FORGE_SPECS}{end}{crash}"));
    let report = core.diagnose(&inst.id).await.unwrap();
    assert_eq!(report.diagnoses[0].kind, "out_of_memory");
    assert_eq!(
        report.crash_excerpt.as_deref(),
        Some("Description: Initializing game")
    );
}

/// Shard closed with the game open: its copy of the log stopped, and the game wrote why it closed in
/// its own.
#[tokio::test]
async fn the_error_after_shard_closed_is_read_from_the_log_of_the_game() {
    let dir = tempfile::tempdir().unwrap();
    let core = core(dir.path()).await;
    let new = NewInstance {
        name: "Closed first".into(),
        game: fabric(),
    };
    let inst = core.create_instance(new).await.unwrap();
    let copy = core.instance_dir(&inst.id).unwrap().join("logs/latest.log");
    let start = "[12:34:50] [main/INFO]: Loading Minecraft 1.20.4\n";
    write(&copy, start);
    set_age(&copy, 600);
    write(
        &core
            .instance_game_dir(&inst.id)
            .unwrap()
            .join("logs/latest.log"),
        &format!("{start}java.lang.OutOfMemoryError: Java heap space\n"),
    );
    let report = core.diagnose(&inst.id).await.unwrap();
    let k = kinds(&report.diagnoses);
    assert!(k.contains(&"out_of_memory"), "{k:?}");
}

#[tokio::test]
async fn diagnostica_y_arregla() {
    let dir = tempfile::tempdir().unwrap();
    let core = core(dir.path()).await;
    let inst = core
        .create_instance(NewInstance {
            name: "Mundo roto".into(),
            game: fabric(),
        })
        .await
        .unwrap();
    let game = core.instance_game_dir(&inst.id).unwrap();
    let instance_dir = core.instance_dir(&inst.id).unwrap();

    // Two crash reports: the most recent one is analyzed.
    let old = game.join("crash-reports/crash-2026-10-01_10.00.00-client.txt");
    let new = game.join("crash-reports/crash-2026-10-11_12.34.56-client.txt");
    write(
        &old,
        "Description: Ticking entity\n\tEntity Type: minecraft:zombie (x)\n",
    );
    write(&new, MIXIN_CRASH);
    set_age(&old, 86_400);
    set_age(&new, 60);
    // hs_err antiguo e irrelevante.
    write(&game.join("hs_err_pid111.log"), "# nothing relevant\n");
    // The instance's latest.log takes precedence over the game's.
    write(
        &instance_dir.join("logs/latest.log"),
        "[12:34:50] [main/INFO]: Loading Minecraft 1.20.4\n[12:34:56] [Render thread/ERROR]: Failed to load options.txt\n",
    );
    write(
        &game.join("logs/latest.log"),
        "java.io.IOException: No space left on device\n",
    );
    write(&game.join("options.txt"), "garbage");
    write(&game.join("mods/sodium-fabric-0.5.8.jar"), "x");
    write(&game.join("mods/lithium-fabric-0.12.1.jar.disabled"), "x");
    write(&game.join("mods/readme.txt"), "x");

    let report = core.diagnose(&inst.id).await.unwrap();
    assert_eq!(report.crash_report_path.as_deref(), Some(new.as_path()));
    assert_eq!(
        report.crash_excerpt.as_deref(),
        Some("Description: Initializing game")
    );
    let k = kinds(&report.diagnoses);
    assert!(k.contains(&"mixin_crash_known"), "{k:?}");
    assert!(k.contains(&"corrupted_options"), "{k:?}");
    assert!(!k.contains(&"disk_full"), "{k:?}");
    assert!(!report.healthy);
    assert_eq!(report.diagnoses[0].severity, Severity::Critical);

    // Move the culprit mod.
    let mixin = get(&report.diagnoses, "mixin_crash_known").clone();
    let msg = core
        .apply_fix(&inst.id, mixin.fix.as_ref().unwrap())
        .await
        .unwrap();
    assert!(msg.contains("sodium-fabric-0.5.8.jar"));
    assert!(!game.join("mods/sodium-fabric-0.5.8.jar").exists());
    assert!(game.join("mods/sodium-fabric-0.5.8.jar.disabled").exists());
    // Again with that copy next to it: it is not replaced.
    write(&game.join("mods/sodium-fabric-0.5.8.jar"), "new");
    let err = core
        .apply_fix(&inst.id, mixin.fix.as_ref().unwrap())
        .await
        .unwrap_err();
    assert_eq!(err.cause(), Some("already_exists"), "{err}");

    // Borrar options.txt.
    let opts = get(&report.diagnoses, "corrupted_options").clone();
    core.apply_fix(&inst.id, opts.fix.as_ref().unwrap())
        .await
        .unwrap();
    assert!(!game.join("options.txt").exists());
    assert!(
        core.apply_fix(&inst.id, opts.fix.as_ref().unwrap())
            .await
            .is_err()
    );
}

#[tokio::test]
async fn lee_solo_la_cola_del_log_y_cae_al_log_del_juego() {
    let dir = tempfile::tempdir().unwrap();
    let core = core(dir.path()).await;
    let inst = core
        .create_instance(NewInstance {
            name: "Log grande".into(),
            game: fabric(),
        })
        .await
        .unwrap();
    let game = core.instance_game_dir(&inst.id).unwrap();

    let mut text = String::from("java.lang.OutOfMemoryError: Java heap space\n");
    text.push_str(&"[12:00:00] [main/INFO]: linea de relleno\n".repeat(14_000)); // > 400 KB
    text.push_str("java.io.IOException: No space left on device\n");
    assert!(text.len() as u64 > LOG_TAIL_BYTES);
    write(&game.join("logs/latest.log"), &text);

    let report = core.diagnose(&inst.id).await.unwrap();
    let k = kinds(&report.diagnoses);
    assert!(k.contains(&"disk_full"), "{k:?}");
    assert!(!k.contains(&"out_of_memory"), "{k:?}");
}

#[tokio::test]
async fn hs_err_mas_reciente_y_modo_de_arranque_fallido() {
    let dir = tempfile::tempdir().unwrap();
    let core = core(dir.path()).await;
    let inst = core
        .create_instance(NewInstance {
            name: "Driver".into(),
            game: fabric(),
        })
        .await
        .unwrap();
    let game = core.instance_game_dir(&inst.id).unwrap();
    let frame = |lib: &str| {
        format!(
            "# A fatal error has been detected by the Java Runtime Environment:\n# Problematic frame:\n# C  [{lib}+0x10]\n"
        )
    };
    write(&game.join("hs_err_pid100.log"), &frame("libjvm.so"));
    write(
        &game.join("hs_err_pid200.log"),
        &frame("libnvidia-glcore.so.535"),
    );
    set_age(&game.join("hs_err_pid100.log"), 3600);
    let report = core.diagnose(&inst.id).await.unwrap();
    assert_eq!(
        param(get(&report.diagnoses, "native_driver_crash"), "gpu"),
        "NVIDIA"
    );
}

#[tokio::test]
async fn arreglos_de_configuracion_de_la_instancia() {
    let dir = tempfile::tempdir().unwrap();
    let core = core(dir.path()).await;
    let inst = core
        .create_instance(NewInstance {
            name: "Ajustes".into(),
            game: fabric(),
        })
        .await
        .unwrap();

    let msg = core
        .apply_fix(&inst.id, &FixAction::SetMemory { mb: 6144 })
        .await
        .unwrap();
    assert!(msg.contains("6144"));
    assert_eq!(
        core.get_instance(&inst.id).await.unwrap().java.memory_mb,
        Some(6144)
    );
    assert!(
        core.apply_fix(&inst.id, &FixAction::SetMemory { mb: 100 })
            .await
            .is_err()
    );

    // The arguments that came from the global settings become the instance's own.
    core.update_settings(|s| s.default_jvm_args = vec!["-Xss1M".into(), "-XX:+Bad".into()])
        .await
        .unwrap();
    core.apply_fix(
        &inst.id,
        &FixAction::RemoveJvmArg {
            arg: "-XX:+Bad".into(),
        },
    )
    .await
    .unwrap();
    assert_eq!(
        core.get_instance(&inst.id).await.unwrap().java.jvm_args,
        Some(vec!["-Xss1M".into()])
    );
    let err = core
        .apply_fix(
            &inst.id,
            &FixAction::RemoveJvmArg {
                arg: "-XX:+Bad".into(),
            },
        )
        .await
        .unwrap_err();
    assert_eq!(err.kind(), "invalid_input");

    core.apply_fix(&inst.id, &FixAction::ClearJvmArgs)
        .await
        .unwrap();
    assert_eq!(
        core.get_instance(&inst.id).await.unwrap().java.jvm_args,
        Some(vec![])
    );

    // The memory comes from the instance itself in the diagnosis.
    let input_mem = core.diagnose(&inst.id).await.unwrap();
    assert!(input_mem.diagnoses.iter().all(|d| d.kind != "bad_jvm_flag"));
}

#[tokio::test]
async fn desactivar_mod_valida_el_nombre() {
    let dir = tempfile::tempdir().unwrap();
    let core = core(dir.path()).await;
    let inst = core
        .create_instance(NewInstance {
            name: "Mods".into(),
            game: fabric(),
        })
        .await
        .unwrap();
    let game = core.instance_game_dir(&inst.id).unwrap();
    write(&game.join("mods/a.jar"), "x");
    write(&dir.path().join("fuera.jar"), "x");

    for bad in [
        "../../../../fuera.jar",
        "sub/a.jar",
        "..",
        "",
        "/etc/passwd",
    ] {
        let r = core
            .apply_fix(
                &inst.id,
                &FixAction::DisableMod {
                    file_name: bad.into(),
                },
            )
            .await;
        assert_eq!(r.unwrap_err().kind(), "invalid_path", "{bad:?}");
    }
    assert!(dir.path().join("fuera.jar").exists());
    let r = core
        .apply_fix(
            &inst.id,
            &FixAction::DisableMod {
                file_name: "a.jar.disabled".into(),
            },
        )
        .await;
    assert!(r.is_err());
    let r = core
        .apply_fix(
            &inst.id,
            &FixAction::DisableMod {
                file_name: "no-esta.jar".into(),
            },
        )
        .await;
    assert!(r.is_err());
    core.apply_fix(
        &inst.id,
        &FixAction::DisableMod {
            file_name: "a.jar".into(),
        },
    )
    .await
    .unwrap();
    assert!(game.join("mods/a.jar.disabled").exists());
    // Already disabled: it cannot be repeated.
    assert!(
        core.apply_fix(
            &inst.id,
            &FixAction::DisableMod {
                file_name: "a.jar".into()
            }
        )
        .await
        .is_err()
    );
}

#[tokio::test]
async fn borrar_archivos_solo_los_permitidos() {
    let dir = tempfile::tempdir().unwrap();
    let core = core(dir.path()).await;
    let inst = core
        .create_instance(NewInstance {
            name: "Borrar".into(),
            game: fabric(),
        })
        .await
        .unwrap();
    let game = core.instance_game_dir(&inst.id).unwrap();
    for f in [
        "options.txt",
        "servers.dat",
        "optionsof.txt",
        "optionsshaders.txt",
        "config/sodium-options.json",
        "config/foo/bar.toml",
        "saves/w/level.dat",
        "mods/a.jar",
        "launcher_profiles.json",
    ] {
        write(&game.join(f), "x");
    }
    for ok in [
        "options.txt",
        "servers.dat",
        "optionsof.txt",
        "optionsshaders.txt",
        "config/sodium-options.json",
        "./config/foo/bar.toml",
    ] {
        core.apply_fix(
            &inst.id,
            &FixAction::DeleteInstanceFile {
                relative_path: ok.into(),
            },
        )
        .await
        .unwrap_or_else(|e| panic!("{ok}: {e}"));
    }
    assert!(!game.join("options.txt").exists());
    assert!(!game.join("config/foo/bar.toml").exists());
    for bad in [
        "saves/w/level.dat",
        "mods/a.jar",
        "launcher_profiles.json",
        "../instance.json",
        "config/../options.txt",
        "/etc/passwd",
        "config",
        "",
        "config\\x",
    ] {
        let r = core
            .apply_fix(
                &inst.id,
                &FixAction::DeleteInstanceFile {
                    relative_path: bad.into(),
                },
            )
            .await;
        assert!(r.is_err(), "{bad:?} debería rechazarse");
    }
    assert!(game.join("saves/w/level.dat").exists());
    assert!(game.join("mods/a.jar").exists());
    assert!(
        core.instance_dir(&inst.id)
            .unwrap()
            .join("instance.json")
            .exists()
    );
    // Allowed but nonexistent file.
    assert!(
        core.apply_fix(
            &inst.id,
            &FixAction::DeleteInstanceFile {
                relative_path: "options.txt".into()
            }
        )
        .await
        .is_err()
    );
}

#[tokio::test]
async fn borrar_archivos_no_reinterpreta_rutas_raras() {
    let dir = tempfile::tempdir().unwrap();
    let core = core(dir.path()).await;
    let inst = core
        .create_instance(NewInstance {
            name: "Rutas".into(),
            game: fabric(),
        })
        .await
        .unwrap();
    let game = core.instance_game_dir(&inst.id).unwrap();
    // Each path, if `..` or the root were discarded, would point to one of these.
    for f in ["options.txt", "config/options.txt", "config/x"] {
        write(&game.join(f), "x");
    }
    for bad in [
        "config/../options.txt",
        "../options.txt",
        "/config/x",
        "/options.txt",
    ] {
        let r = core
            .apply_fix(
                &inst.id,
                &FixAction::DeleteInstanceFile {
                    relative_path: bad.into(),
                },
            )
            .await;
        assert!(r.is_err(), "{bad:?} debería rechazarse");
    }
    for f in ["options.txt", "config/options.txt", "config/x"] {
        assert!(game.join(f).exists(), "{f} no debería haberse borrado");
    }
}

#[cfg(unix)]
#[tokio::test]
async fn borrar_archivos_no_sigue_enlaces_fuera_de_la_instancia() {
    let dir = tempfile::tempdir().unwrap();
    let fuera = tempfile::tempdir().unwrap();
    let core = core(dir.path()).await;
    let inst = core
        .create_instance(NewInstance {
            name: "Enlaces".into(),
            game: fabric(),
        })
        .await
        .unwrap();
    let game = core.instance_game_dir(&inst.id).unwrap();
    std::fs::create_dir_all(&game).unwrap();
    write(&fuera.path().join("importante.txt"), "x");
    write(&fuera.path().join("sub/otro.txt"), "x");
    std::os::unix::fs::symlink(fuera.path(), game.join("config")).unwrap();
    for bad in ["config/importante.txt", "config/sub", "config/sub/otro.txt"] {
        let r = core
            .apply_fix(
                &inst.id,
                &FixAction::DeleteInstanceFile {
                    relative_path: bad.into(),
                },
            )
            .await;
        assert!(r.is_err(), "{bad:?} debería rechazarse");
    }
    assert!(fuera.path().join("importante.txt").exists());
    assert!(fuera.path().join("sub/otro.txt").exists());
}

#[tokio::test]
async fn limpia_los_bloqueos_de_mundo() {
    let dir = tempfile::tempdir().unwrap();
    let core = core(dir.path()).await;
    let inst = core
        .create_instance(NewInstance {
            name: "Mundos".into(),
            game: fabric(),
        })
        .await
        .unwrap();
    let game = core.instance_game_dir(&inst.id).unwrap();
    assert!(
        core.apply_fix(&inst.id, &FixAction::ClearWorldLocks)
            .await
            .unwrap()
            .contains("There are no worlds")
    );
    write(&game.join("saves/uno/session.lock"), "x");
    write(&game.join("saves/uno/level.dat"), "x");
    write(&game.join("saves/dos/session.lock"), "x");
    write(&game.join("saves/tres/level.dat"), "x");
    write(&game.join("saves/suelto.txt"), "x");
    let msg = core
        .apply_fix(&inst.id, &FixAction::ClearWorldLocks)
        .await
        .unwrap();
    assert!(msg.contains('2'), "{msg}");
    assert!(!game.join("saves/uno/session.lock").exists());
    assert!(!game.join("saves/dos/session.lock").exists());
    assert!(game.join("saves/uno/level.dat").exists());
    assert!(game.join("saves/tres/level.dat").exists());
}

/// A `java` that says it is that version (the probe only reads its output).
#[cfg(unix)]
fn fake_java(dir: &std::path::Path, major: u32) -> std::path::PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let bin = dir.join(format!("java-{major}/bin/java"));
    write(
        &bin,
        &format!("#!/bin/sh\necho '    java.version = {major}.0.1' >&2\n"),
    );
    std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
    bin
}

/// The game opens with the Java chosen by hand or with the one its Minecraft asks for: having the
/// right one on the disk does not fix anything if the instance goes on using the other.
#[cfg(unix)]
#[tokio::test]
async fn installing_java_makes_the_instance_use_it() {
    let dir = tempfile::tempdir().unwrap();
    let core = core(dir.path()).await;
    let game = fabric();
    write(
        &core.paths().versions_dir().join("1.20.4/1.20.4.json"),
        r#"{"id":"1.20.4","type":"release","mainClass":"x","libraries":[],"javaVersion":{"component":"java-runtime-gamma","majorVersion":17}}"#,
    );
    let inst = core
        .create_instance(NewInstance {
            name: "Java".into(),
            game,
        })
        .await
        .unwrap();
    let (j8, j17, j21) = (
        fake_java(dir.path(), 8),
        fake_java(dir.path(), 17),
        fake_java(dir.path(), 21),
    );
    core.update_settings(|s| {
        s.java_overrides.insert(17, j17.clone());
        s.java_overrides.insert(21, j21.clone());
    })
    .await
    .unwrap();
    let path_after = async |major| {
        core.apply_fix(&inst.id, &FixAction::InstallJava { major })
            .await
            .unwrap();
        core.get_instance(&inst.id).await.unwrap().java.path
    };

    // An old Java chosen by hand gives way to the one of the game.
    core.update_instance(&inst.id, |i| i.java.path = Some(j8))
        .await
        .unwrap();
    assert_eq!(path_after(17).await, None);
    // A mod asks for a newer one than the game: without choosing it, the game opens with 17.
    assert_eq!(path_after(21).await, Some(j21));
    // Back to the one of the game.
    assert_eq!(path_after(17).await, None);
}

/// With a newer Java there and no way to download the one asked for, a loader is left as it was:
/// the fix does not say that it is ready. Vanilla does start with the newer one.
#[cfg(unix)]
#[tokio::test]
async fn a_newer_java_is_not_the_one_that_a_loader_asked_for() {
    let dir = tempfile::tempdir().unwrap();
    let core = core(dir.path()).await;
    let managed = core.paths().java_dir().join("21");
    std::fs::create_dir_all(managed.parent().unwrap()).unwrap();
    fake_java(dir.path(), 21);
    std::fs::rename(dir.path().join("java-21"), &managed).unwrap();
    for loader in [LoaderKind::Fabric, LoaderKind::Vanilla] {
        let mut game = fabric();
        if loader == LoaderKind::Vanilla {
            (game.loader, game.loader_version) = (loader, None);
        }
        let name = "Java".into();
        let inst = core.create_instance(NewInstance { name, game }).await;
        let id = inst.unwrap().id;
        let done = core
            .apply_fix(&id, &FixAction::InstallJava { major: 18 })
            .await;
        if loader == LoaderKind::Vanilla {
            assert!(done.unwrap().starts_with("Java 21 "));
        } else {
            assert_eq!(done.unwrap_err().kind(), "offline");
            let java = core.get_instance(&id).await.unwrap().java;
            assert_eq!(java.path, None);
        }
    }
}

#[tokio::test]
async fn instalar_java_y_reinstalar_loader() {
    let dir = tempfile::tempdir().unwrap();
    let core = core(dir.path()).await;
    let inst = core
        .create_instance(NewInstance {
            name: "Pendientes".into(),
            game: fabric(),
        })
        .await
        .unwrap();
    // Without network and without a Java 9 on the machine: it cannot be installed.
    let err = core
        .apply_fix(&inst.id, &FixAction::InstallJava { major: 9 })
        .await
        .unwrap_err();
    assert_eq!(err.kind(), "offline");

    // Without a previous loader installation nothing is deleted.
    let msg = core
        .apply_fix(&inst.id, &FixAction::ReinstallLoader)
        .await
        .unwrap();
    assert!(msg.contains("Pendientes"));
    // With an installation, its folder in `versions/` is deleted.
    let id = core.installed_loader_id(&inst.game).await.unwrap();
    let vdir = core.paths().versions_dir().join(&id);
    std::fs::create_dir_all(&vdir).unwrap();
    std::fs::write(vdir.join(format!("{id}.json")), "{}").unwrap();
    let msg = core
        .apply_fix(&inst.id, &FixAction::ReinstallLoader)
        .await
        .unwrap();
    assert!(msg.contains("Deleted"));
    assert!(!vdir.exists());

    assert_eq!(
        core.apply_fix("nada", &FixAction::ClearJvmArgs)
            .await
            .unwrap_err()
            .kind(),
        "instance_not_found"
    );
}

#[tokio::test]
async fn activa_el_pack_renombrado_y_elige_el_shader_nuevo() {
    let dir = tempfile::tempdir().unwrap();
    let core = core(dir.path()).await;
    let inst = core
        .create_instance(NewInstance {
            name: "Packs".into(),
            game: fabric(),
        })
        .await
        .unwrap();
    let game = core.instance_game_dir(&inst.id).unwrap();
    write(&game.join("resourcepacks/Fresh_v1.11.2.zip"), "zip");
    write(&game.join("shaderpacks/Comp_r5.10.zip"), "zip");
    write(
        &game.join("options.txt"),
        "version:3955\nresourcePacks:[\"vanilla\",\"fabric\"]\nlang:es_es\n",
    );
    write(
        &game.join("config/iris.properties"),
        "enableShaders=true\nshaderPack=Comp_r5.7.1.zip\n",
    );
    write(
        &game.join("logs/latest.log"),
        "[Render thread/INFO]: Removed resource pack file/Fresh_v1.10.5.zip from options because it doesn't seem to exist anymore\n",
    );
    let report = core.diagnose(&inst.id).await.unwrap();
    let pack = report
        .diagnoses
        .iter()
        .find(|d| d.kind == "resource_pack_missing")
        .unwrap();
    let shader = report
        .diagnoses
        .iter()
        .find(|d| d.kind == "shader_pack_missing")
        .unwrap();
    core.apply_fix(&inst.id, pack.fix.as_ref().unwrap())
        .await
        .unwrap();
    core.apply_fix(&inst.id, shader.fix.as_ref().unwrap())
        .await
        .unwrap();
    let options = std::fs::read_to_string(game.join("options.txt")).unwrap();
    assert!(
        options.contains(r#"resourcePacks:["vanilla","fabric","file/Fresh_v1.11.2.zip"]"#),
        "{options}"
    );
    assert!(options.contains("lang:es_es"));
    let iris = std::fs::read_to_string(game.join("config/iris.properties")).unwrap();
    assert!(iris.contains("shaderPack=Comp_r5.10.zip"), "{iris}");
    assert!(iris.contains("enableShaders=true"));
}

// --- Invariant: there is a backup before touching mods, config or options.txt ---

/// Content of the files of a backup zip, by path inside the zip.
fn archivos_del_zip(
    dir: &std::path::Path,
    instance_id: &str,
    backup_id: &str,
) -> std::collections::BTreeMap<String, Vec<u8>> {
    use std::io::Read;
    let zip = dir
        .join("backups")
        .join(instance_id)
        .join(format!("{backup_id}.zip"));
    let mut zip = zip::ZipArchive::new(std::fs::File::open(zip).unwrap()).unwrap();
    let mut out = std::collections::BTreeMap::new();
    for i in 0..zip.len() {
        let mut f = zip.by_index(i).unwrap();
        if f.is_file() {
            let mut bytes = Vec::new();
            f.read_to_end(&mut bytes).unwrap();
            out.insert(f.name().unwrap().into_owned(), bytes);
        }
    }
    out
}

/// Instance with mods, config, options.txt and packs seeded.
async fn instancia_sembrada(core: &Core) -> String {
    let inst = core
        .create_instance(NewInstance {
            name: "Respaldo".into(),
            game: fabric(),
        })
        .await
        .unwrap();
    let game = core.instance_game_dir(&inst.id).unwrap();
    write(&game.join("mods/a.jar"), "jar a");
    write(&game.join("config/x.toml"), "x = 1\n");
    write(
        &game.join("options.txt"),
        "version:3955\nresourcePacks:[\"vanilla\"]\nlang:es_es\n",
    );
    write(&game.join("resourcepacks/Pack.zip"), "zip");
    write(&game.join("shaderpacks/Sombras.zip"), "zip");
    write(
        &game.join("config/iris.properties"),
        "shaderPack=Vieja.zip\n",
    );
    inst.id
}

/// Fixes that rename, replace or delete game files.
fn arreglos_que_tocan_archivos() -> Vec<FixAction> {
    vec![
        FixAction::DisableMod {
            file_name: "a.jar".into(),
        },
        FixAction::DeleteInstanceFile {
            relative_path: "config/x.toml".into(),
        },
        FixAction::DeleteInstanceFile {
            relative_path: "options.txt".into(),
        },
        FixAction::SelectResourcePack {
            file: "Pack.zip".into(),
        },
        FixAction::SetShaderPack {
            file: "Sombras.zip".into(),
        },
    ]
}

#[tokio::test]
async fn cada_arreglo_que_toca_archivos_deja_un_backup_con_lo_anterior() {
    for fix in arreglos_que_tocan_archivos() {
        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path()).await;
        let id = instancia_sembrada(&core).await;
        let game = core.instance_game_dir(&id).unwrap();
        let antes = |rel: &str| std::fs::read(game.join(rel)).unwrap();
        let (jar, toml, options, iris) = (
            antes("mods/a.jar"),
            antes("config/x.toml"),
            antes("options.txt"),
            antes("config/iris.properties"),
        );
        assert!(core.list_backups(&id).await.unwrap().is_empty());

        core.apply_fix(&id, &fix).await.unwrap();

        let backups = core.list_backups(&id).await.unwrap();
        assert_eq!(backups.len(), 1, "{fix:?}: falta el backup previo");
        let zip = archivos_del_zip(dir.path(), &id, &backups[0].id);
        for (rel, bytes) in [
            ("mods/a.jar", &jar),
            ("config/x.toml", &toml),
            ("options.txt", &options),
            ("config/iris.properties", &iris),
        ] {
            let name = zip
                .keys()
                .find(|n| n.ends_with(rel))
                .unwrap_or_else(|| panic!("{fix:?}: {rel} no está en {:?}", zip.keys()));
            assert_eq!(&zip[name], bytes, "{fix:?}: {rel} cambió en el backup");
        }
    }
}

#[tokio::test]
async fn con_el_juego_abierto_el_arreglo_falla_sin_tocar_nada() {
    let mut todos = arreglos_que_tocan_archivos();
    // It fails before reaching the network.
    todos.push(FixAction::InstallDependency {
        mod_id: "fabric-api".into(),
    });
    for fix in todos {
        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path()).await;
        let id = instancia_sembrada(&core).await;
        let game = core.instance_game_dir(&id).unwrap();
        core.inner.games.lock().await.insert(
            1,
            crate::launch::GameInfo {
                game_id: 1,
                instance_id: id.clone(),
                pid: None,
                started_at: 0,
            },
        );
        let antes = tree(&game);

        let e = core.apply_fix(&id, &fix).await.unwrap_err();

        assert_eq!(e.kind(), "instance_running", "{fix:?}: {e}");
        assert_eq!(tree(&game), antes, "{fix:?}: tocó la instancia abierta");
        assert!(core.list_backups(&id).await.unwrap().is_empty());
    }
}

/// With the backup already made (autofix brings it) nothing is touched either if the game
/// was opened afterwards.
#[tokio::test]
async fn con_un_backup_ya_hecho_y_el_juego_abierto_el_arreglo_falla_sin_tocar_nada() {
    for fix in arreglos_que_tocan_archivos() {
        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path()).await;
        let id = instancia_sembrada(&core).await;
        let game = core.instance_game_dir(&id).unwrap();
        let previo = core
            .create_backup(&id, crate::backup::BackupRequest::default())
            .await
            .unwrap();
        core.inner.games.lock().await.insert(
            1,
            crate::launch::GameInfo {
                game_id: 1,
                instance_id: id.clone(),
                pid: None,
                started_at: 0,
            },
        );
        let antes = tree(&game);

        let mut backup = Some(previo);
        let e = core
            .apply_fix_with_backup(&id, &fix, &mut backup)
            .await
            .unwrap_err();

        assert_eq!(e.kind(), "instance_running", "{fix:?}: {e}");
        assert_eq!(tree(&game), antes, "{fix:?}: tocó la instancia abierta");
        assert_eq!(core.list_backups(&id).await.unwrap().len(), 1);
    }
}

#[tokio::test]
async fn los_arreglos_de_ajustes_no_hacen_backup() {
    let dir = tempfile::tempdir().unwrap();
    let core = core(dir.path()).await;
    let id = instancia_sembrada(&core).await;
    for fix in [
        FixAction::SetMemory { mb: 4096 },
        FixAction::ClearJvmArgs,
        FixAction::ClearWorldLocks,
    ] {
        core.apply_fix(&id, &fix).await.unwrap();
    }
    assert!(core.list_backups(&id).await.unwrap().is_empty());
}

/// A fix that fails without touching anything (invalid data or already applied) does not
/// leave a full backup, with worlds, that is not pruned on its own.
#[tokio::test]
async fn un_arreglo_que_falla_sin_tocar_nada_no_deja_backup() {
    let invalidos = [
        FixAction::DisableMod {
            file_name: "noexiste.jar".into(),
        },
        FixAction::DisableMod {
            file_name: "a.jar.disabled".into(),
        },
        FixAction::DisableMod {
            file_name: "../a.jar".into(),
        },
        FixAction::DeleteInstanceFile {
            relative_path: "../x".into(),
        },
        FixAction::DeleteInstanceFile {
            relative_path: "mods/a.jar".into(),
        },
        FixAction::DeleteInstanceFile {
            relative_path: "config/noexiste.toml".into(),
        },
        FixAction::SelectResourcePack {
            file: "Nada.zip".into(),
        },
        FixAction::SelectResourcePack {
            file: "../options.txt".into(),
        },
        FixAction::SetShaderPack {
            file: "Nada.zip".into(),
        },
    ];
    for fix in invalidos {
        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path()).await;
        let id = instancia_sembrada(&core).await;
        let game = core.instance_game_dir(&id).unwrap();
        let antes = tree(&game);

        let e = core.apply_fix(&id, &fix).await.unwrap_err();

        assert!(
            matches!(e.kind(), "invalid_input" | "invalid_path"),
            "{fix:?}: {e}"
        );
        assert_eq!(tree(&game), antes, "{fix:?}: tocó la instancia");
        assert!(
            core.list_backups(&id).await.unwrap().is_empty(),
            "{fix:?}: dejó un backup"
        );
    }
}

#[tokio::test]
async fn elegir_un_shader_sin_configuracion_de_shaders_no_deja_backup() {
    let dir = tempfile::tempdir().unwrap();
    let core = core(dir.path()).await;
    let id = instancia_sembrada(&core).await;
    let game = core.instance_game_dir(&id).unwrap();
    std::fs::remove_file(game.join("config/iris.properties")).unwrap();
    let antes = tree(&game);

    let fix = FixAction::SetShaderPack {
        file: "Sombras.zip".into(),
    };
    let e = core.apply_fix(&id, &fix).await.unwrap_err();

    assert_eq!(e.kind(), "invalid_input", "{e}");
    assert_eq!(tree(&game), antes);
    assert!(core.list_backups(&id).await.unwrap().is_empty());
}

/// An already applied fix (double click on an old diagnosis) fails without adding another
/// backup to the first one's.
#[tokio::test]
async fn aplicar_dos_veces_un_arreglo_deja_solo_el_backup_del_primero() {
    let dir = tempfile::tempdir().unwrap();
    let core = core(dir.path()).await;
    let id = instancia_sembrada(&core).await;
    let game = core.instance_game_dir(&id).unwrap();
    let fix = FixAction::DisableMod {
        file_name: "a.jar".into(),
    };

    core.apply_fix(&id, &fix).await.unwrap();
    let despues = tree(&game);
    let e = core.apply_fix(&id, &fix).await.unwrap_err();

    assert_eq!(e.kind(), "invalid_input", "{e}");
    assert_eq!(tree(&game), despues);
    assert_eq!(core.list_backups(&id).await.unwrap().len(), 1);
}

/// Choosing a pack or a shader that is already chosen (an old diagnosis) changes nothing:
/// it does not add another full backup to the first one's.
#[tokio::test]
async fn elegir_dos_veces_un_pack_o_un_shader_no_suma_otro_backup() {
    for fix in [
        FixAction::SelectResourcePack {
            file: "Pack.zip".into(),
        },
        FixAction::SetShaderPack {
            file: "Sombras.zip".into(),
        },
    ] {
        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path()).await;
        let id = instancia_sembrada(&core).await;
        let game = core.instance_game_dir(&id).unwrap();

        core.apply_fix(&id, &fix).await.unwrap();
        let despues = tree(&game);
        core.apply_fix(&id, &fix).await.unwrap();

        assert_eq!(tree(&game), despues, "{fix:?}");
        assert_eq!(core.list_backups(&id).await.unwrap().len(), 1, "{fix:?}");
    }
}

/// File tree (relative path -> content).
fn tree(dir: &std::path::Path) -> std::collections::BTreeMap<String, Vec<u8>> {
    fn walk(
        base: &std::path::Path,
        dir: &std::path::Path,
        out: &mut std::collections::BTreeMap<String, Vec<u8>>,
    ) {
        for e in std::fs::read_dir(dir).unwrap() {
            let p = e.unwrap().path();
            if p.is_dir() {
                walk(base, &p, out);
            } else {
                let rel = p
                    .strip_prefix(base)
                    .unwrap()
                    .to_string_lossy()
                    .replace('\\', "/");
                out.insert(rel, std::fs::read(&p).unwrap());
            }
        }
    }
    let mut out = std::collections::BTreeMap::new();
    walk(dir, dir, &mut out);
    out
}

/// The game loads a linked jar, so the Doctor sees it too, and so does the content install
/// that skips a dependency already put by hand. A broken link or one to a folder is no mod.
#[cfg(unix)]
#[tokio::test]
async fn list_mods_sigue_los_enlaces_a_jars() {
    let tmp = tempfile::tempdir().unwrap();
    let mods = tmp.path().join("mods");
    std::fs::create_dir(&mods).unwrap();
    std::fs::write(tmp.path().join("api.jar"), b"jar").unwrap();
    std::fs::create_dir(tmp.path().join("carpeta")).unwrap();
    let enlaza = |destino: &str, nombre: &str| {
        std::os::unix::fs::symlink(tmp.path().join(destino), mods.join(nombre)).unwrap()
    };
    enlaza("api.jar", "fabric-api-0.100.jar");
    enlaza("api.jar", "viejo.jar.disabled");
    enlaza("no-existe.jar", "roto.jar");
    enlaza("carpeta", "carpeta.jar");

    let mut viejo = m("viejo.jar.disabled");
    viejo.enabled = false;
    assert_eq!(
        list_mods(&mods).await.unwrap(),
        [m("fabric-api-0.100.jar"), viejo]
    );
}

/// An instance of Fabric 1.21.1 whose last game ended with `log`, and its folder.
async fn after_a_game(core: &crate::Core, log: &str) -> (String, std::path::PathBuf) {
    let inst = core
        .create_instance(NewInstance {
            name: "Test".into(),
            game: GameVersion {
                mc: "1.21.1".into(),
                ..fabric()
            },
        })
        .await
        .unwrap();
    let game = core.instance_game_dir(&inst.id).unwrap();
    std::fs::create_dir_all(game.join("mods")).unwrap();
    let logs = core.instance_dir(&inst.id).unwrap().join("logs");
    std::fs::create_dir_all(&logs).unwrap();
    std::fs::write(logs.join("latest.log"), log).unwrap();
    let record = serde_json::json!({
        "started_at": crate::fsutil::now_secs() - 30, "running": false,
    });
    crate::fsutil::write_json(
        &core
            .instance_dir(&inst.id)
            .unwrap()
            .join(crate::sessions::RECORD_FILE),
        &record,
    )
    .await
    .unwrap();
    (inst.id, game)
}

fn put_mod(game: &std::path::Path, id: &str, depends: serde_json::Value) {
    let jar = metadata::tests::fabric_jar(serde_json::json!({
        "schemaVersion": 1, "id": id, "version": "1.0.0", "depends": depends,
    }));
    std::fs::write(game.join("mods").join(format!("{id}-1.0.0.jar")), jar).unwrap();
}

/// With two mods missing, each one that is put in goes away from the report without playing.
#[tokio::test]
async fn a_missing_mod_that_was_installed_is_not_reported_again() {
    let dir = tempfile::tempdir().unwrap();
    let core = core(dir.path()).await;
    let (id, game) = after_a_game(
        &core,
        "[main/ERROR]: Incompatible mods found!\n\t - Mod 'Continuity' (continuity) 1.0.0 requires any version of fabric-api, which is missing!\n\t - Mod 'Iris' (iris) 1.0.0 requires any version of sodium, which is missing!\n",
    )
    .await;
    put_mod(&game, "continuity", serde_json::json!({"fabric-api": "*"}));
    put_mod(&game, "iris", serde_json::json!({"sodium": "*"}));
    let missing = async || {
        let report = core.diagnose(&id).await.unwrap();
        let mut ids: Vec<String> = report
            .diagnoses
            .iter()
            .filter(|d| d.kind == "missing_dependency")
            .map(|d| param(d, "dependency").to_owned())
            .collect();
        ids.sort();
        (report, ids)
    };
    assert_eq!(missing().await.1, ["fabric-api", "sodium"]);

    put_mod(&game, "fabric-api", serde_json::json!({}));
    let (report, ids) = missing().await;
    assert_eq!(ids, ["sodium"]);
    let d = get(&report.diagnoses, "missing_dependency");
    assert_eq!(param(d, "required_by"), "iris");
    assert!(!d.explanation.contains("fabric-api"), "{}", d.explanation);

    put_mod(&game, "sodium", serde_json::json!({}));
    let (report, _) = missing().await;
    assert_eq!(kinds(&report.diagnoses), ["fixed_since_last_game"]);
    assert!(report.healthy);
}

/// A fix is not proposed again until the game says that it was not enough, and going back to
/// the backup brings the finding back.
#[tokio::test]
async fn an_applied_fix_is_not_proposed_again_until_the_next_game() {
    let dir = tempfile::tempdir().unwrap();
    let core = core(dir.path()).await;
    let (id, game) = after_a_game(
        &core,
        "[main/ERROR]: Mixin apply for mod foo_mod failed foo.mixins.json:FooMixin from mod foo_mod -> net.minecraft.class_310\norg.spongepowered.asm.mixin.transformer.throwables.MixinTransformerError: An unexpected critical error was encountered\n",
    )
    .await;
    put_mod(&game, "foo_mod", serde_json::json!({}));
    let before = core.diagnose(&id).await.unwrap().diagnoses;
    let d = get(&before, "mixin_crash_known");

    let fix = d.fix.clone().unwrap_or(FixAction::DisableMod {
        file_name: "foo_mod-1.0.0.jar".into(),
    });
    let fix = match fix {
        FixAction::DisableMod { .. } => fix,
        _ => FixAction::DisableMod {
            file_name: "foo_mod-1.0.0.jar".into(),
        },
    };
    core.apply_fix(&id, &fix).await.unwrap();
    let after = core.diagnose(&id).await.unwrap().diagnoses;
    assert_eq!(kinds(&after), ["fixed_since_last_game"]);

    let backup = core.list_backups(&id).await.unwrap()[0].id.clone();
    core.restore_backup(&id, &backup, crate::backup::RestoreMode::ModsAndSettings)
        .await
        .unwrap();
    let back = core.diagnose(&id).await.unwrap().diagnoses;
    assert!(
        kinds(&back).contains(&"mixin_crash_known"),
        "{:?}",
        kinds(&back)
    );
}

/// If nobody touched anything, what the loader says is not put in doubt.
#[test]
fn the_loader_is_believed_if_nothing_changed() {
    let lacks = "[main/ERROR]: Incompatible mods found!\n\t - Mod 'Iris' (iris) 1.0.0 requires any version of sodium, which is missing!\n";
    let mut input = log(lacks);
    input.loader = LoaderKind::Fabric;
    input.mc = Some("1.21.1".into());
    let dir = tempfile::tempdir().unwrap();
    let sodium = dir.path().join("sodium.jar");
    let meta = serde_json::json!({"schemaVersion": 1, "id": "sodium", "version": "1.0.0"});
    std::fs::write(&sodium, metadata::tests::fabric_jar(meta)).unwrap();
    input.jars = Some(vec![metadata::read_jar(&sodium, "sodium.jar", true)]);
    assert_eq!(kinds(&analyze(&input)), ["missing_dependency"]);
    input.mods_changed = true;
    assert_eq!(kinds(&analyze(&input)), ["fixed_since_last_game"]);
}

fn files(names: &[&str]) -> Vec<ModFile> {
    names.iter().map(|n| m(n)).collect()
}

/// The configuration was full of zeros and Mod Menu took the blame (its version went back and
/// forth without opening the game).
#[test]
fn a_damaged_config_is_not_the_fault_of_its_mod() {
    let mut input = crash(
        "---- Minecraft Crash Report ----\nDescription: Initializing game\n\njava.lang.RuntimeException: Could not execute entrypoint stage 'client' due to errors, provided by 'modmenu' at 'com.terraformersmc.modmenu.ModMenu'!\nCaused by: java.lang.IllegalStateException: Not a JSON Object: \"\\u0000\\u0000\"\n\tat knot//com.google.gson.JsonElement.getAsJsonObject(JsonElement.java:101)\n\tat knot//com.terraformersmc.modmenu.config.ModMenuConfigManager.load(ModMenuConfigManager.java:44)\n",
    );
    input.mods = files(&["modmenu-7.2.2.jar", "sodium-fabric-0.5.13+mc1.20.1.jar"]);
    assert_eq!(analyze(&input)[0].kind, "mod_code_crash");
    let damaged = |path: &str, certain| DamagedConfig {
        path: path.into(),
        certain,
    };
    // One that has nothing to do with it and could be on purpose says nothing.
    input.damaged_configs = vec![damaged("config/other.json", false)];
    assert_eq!(analyze(&input)[0].kind, "mod_code_crash");
    input
        .damaged_configs
        .push(damaged("config/modmenu.json", true));
    let d = analyze(&input);
    assert_eq!(kinds(&d), ["corrupted_config"]);
    assert_eq!(
        d[0].fix,
        Some(FixAction::DeleteInstanceFile {
            relative_path: "config/modmenu.json".into()
        })
    );
    // Without a crash nobody complained about it.
    input.crash_text = None;
    assert!(analyze(&input).is_empty());
}

#[test]
fn forge_names_the_config_it_cannot_read() {
    let mut input = log(
        "Exception in thread \"main\" java.lang.RuntimeException: Failed to load FML config from /home/user/shard/instances/x/game/config/fml.toml\n\tat MC-BOOTSTRAP/fmlloader@1.18.2-40.3.0/net.minecraftforge.fml.loading.FMLConfig.loadFrom(FMLConfig.java:49)\nCaused by: com.electronwill.nightconfig.core.io.ParsingException: Not enough data available\n",
    );
    input.damaged_configs = vec![DamagedConfig {
        path: "config/fml.toml".into(),
        certain: false,
    }];
    let d = analyze(&input);
    assert_eq!(
        param(get(&d, "corrupted_config"), "file"),
        "config/fml.toml"
    );
}

/// The settings of a world: the doctor says which file it is, but does not touch the world.
#[test]
fn forge_names_the_config_of_a_world() {
    let mut input = crash(
        "net.minecraftforge.fml.config.ConfigFileTypeHandler$ConfigLoadingException: Failed loading config file jei-server.toml of type SERVER for modid jei\nCaused by: com.electronwill.nightconfig.core.io.ParsingException: Not enough data available\n",
    );
    let d = analyze(&input);
    assert_eq!(
        param(get(&d, "corrupted_config"), "file"),
        "jei-server.toml"
    );
    let path = "saves/New World/serverconfig/jei-server.toml";
    input.damaged_configs = vec![DamagedConfig {
        path: path.into(),
        certain: false,
    }];
    let d = analyze(&input);
    let c = get(&d, "corrupted_config");
    assert_eq!((param(c, "file"), &c.fix), (path, &None));
}

/// NeoForge only says it with the metadata of the mod: Cobblemon does not go with Java 25.
#[test]
fn a_mod_with_a_top_java_version() {
    let d = analyze(&log(
        "[20:27:58] [Render thread/FATAL] [ne.ne.fm.ModLoader/CORE]: Failed to validate feature bounds for mods: [Bound[featureName=javaVersion, featureBound=[21,21.999999), modInfo=cobblemon (Cobblemon) @ 1.8.4+1.21.1]]\n",
    ));
    let j = get(&d, "java_version_mismatch");
    assert_eq!(param(j, "only_for"), "cobblemon");
    assert_eq!(j.fix, Some(FixAction::InstallJava { major: 21 }));
}

/// The name of the mod has parentheses too: «runtime» was taken for its id.
#[test]
fn a_name_with_parentheses_is_not_an_id() {
    let d = analyze(&log(
        "[main/ERROR]: Incompatible mods found!\n\t - Mod 'LambDynamicLights (Runtime)' (lambdynlights_runtime) 4.8.9+1.21.1 is incompatible with version 2 or later of mod 'Sodium Dynamic Lights' (sodiumdynamiclights), yet a conflicting version is present: 2.0.9!\n",
    ));
    let d = get(&d, "dependency_version_mismatch");
    assert_eq!(d.culprit.as_deref(), Some("lambdynlights_runtime"));
    assert_eq!(param(d, "required_by"), "sodiumdynamiclights");
}

fn jar_with(id: &str, file: &str) -> JarMeta {
    JarMeta::Mods {
        mods: vec![metadata::ModMeta {
            file: file.into(),
            enabled: true,
            format: metadata::MetaFormat::Fabric,
            id: id.into(),
            version: "1.0.0".into(),
            name: None,
            provides: vec![],
            depends: vec![],
            breaks: vec![],
            conflicts: vec![],
            nested: vec![],
        }],
        packages: vec![],
    }
}

/// No version of them goes together: looking for another one of LambDynamicLights did not help.
#[test]
fn two_mods_that_never_go_together() {
    let mut input = log(
        "[main/ERROR]: Incompatible mods found!\n\t - Mod 'LambDynamicLights (Runtime)' (lambdynlights_runtime) 4.8.9+1.21.1 is incompatible with any version of mod 'Sodium Dynamic Lights' (sodiumdynamiclights), yet a conflicting version is present: 1.0.9!\n\t - Mod 'Sodium Options API' (sodiumoptionsapi) 1.0.10 requires any version of reeses-sodium-options, which is missing!\n",
    );
    let (light, other) = (
        "lambdynamiclights-4.8.9.jar",
        "sodiumdynamiclights-1.0.9.jar",
    );
    input.mods = files(&[light, other]);
    let mut outer = jar_with("lambdynlights", light);
    if let JarMeta::Mods { mods, .. } = &mut outer {
        mods[0].provides = vec![("lambdynlights_runtime".into(), "4.8.9".into())];
    }
    input.jars = Some(vec![outer, jar_with("sodiumdynamiclights", other)]);
    let d = analyze(&input);
    assert_eq!(d[0].kind, "incompatible_mods", "{:?}", kinds(&d));
    assert_eq!(param(&d[0], "mod_file"), light);
    assert_eq!(param(&d[0], "other_file"), other);
    assert_eq!(param(&d[0], "actual"), "1.0.9");
    assert_eq!(
        d[0].fix,
        Some(FixAction::DisableMod {
            file_name: other.into()
        })
    );
    // The one that is missing is said too.
    get(&d, "missing_dependency");

    // With the other one out, the log still says it.
    input.mods = files(&[light]);
    input.jars.as_mut().unwrap().truncate(1);
    assert!(!kinds(&analyze(&input)).contains(&"incompatible_mods"));
}

#[test]
fn an_old_card_for_the_shaders_of_a_mod() {
    let mut input = crash(
        "---- Minecraft Crash Report ----\nDescription: Unexpected error\n\njava.lang.RuntimeException: Shader compilation failed, see log for details\n\tat me.jellysquid.mods.sodium.client.gl.shader.GlShader.<init>(GlShader.java:41)\n",
    );
    input.log_tail = Some("[20:29:07] [Render thread/WARN]: Shader compilation log for sodium:blocks/block_layer_opaque.vsh: 0:1(10): error: GLSL 3.30 is not supported. Supported versions are: 1.10, 1.20\n".into());
    input.mods = files(&["sodium-fabric-0.5.13+mc1.20.1.jar", "lithium.jar"]);
    let d = analyze(&input);
    assert_eq!(kinds(&d), ["mod_needs_newer_opengl"]);
    assert_eq!(param(&d[0], "needs"), "3.30");
}

/// Better Dungeons without YUNG's API, which it does not declare: both start with
/// `com.yungnickyoung.minecraft`, and the doctor said that Better Dungeons lacked a class of its own.
#[test]
fn a_library_that_the_mod_did_not_declare() {
    let mut input = crash(
        "---- Minecraft Crash Report ----\nDescription: Initializing game\n\njava.lang.NoClassDefFoundError: com/yungnickyoung/minecraft/yungsapi/api/YungAutoRegister\n\tat com.yungnickyoung.minecraft.betterdungeons.BetterDungeonsCommon.init(BetterDungeonsCommon.java:20)\n",
    );
    input.mods = files(&[
        "YungsBetterDungeons-1.19.2-Fabric-3.2.1.jar",
        "cloth-config.jar",
    ]);
    input.jars = Some(vec![JarMeta::Mods {
        mods: vec![],
        packages: vec!["com.yungnickyoung.minecraft".into()],
    }]);
    let d = analyze(&input);
    let missing = get(&d, "missing_dependency");
    assert_eq!(
        missing.fix,
        Some(FixAction::InstallDependency {
            mod_id: "yungsapi".into()
        })
    );
    // With it installed the class is missing for another reason.
    input.mods.push(m("YungsApi-1.19.2-Fabric-3.8.10.jar"));
    assert!(!kinds(&analyze(&input)).contains(&"missing_dependency"));
}

/// Create asks for a newer NeoForge of the same line: the metadata said to take Create out and
/// the log, to update the loader.
#[test]
fn an_old_loader_is_updated_and_the_mod_stays() {
    let mut input = log(
        "Missing or unsupported mandatory dependencies:\n\tMod ID: 'neoforge', Requested by: 'create', Expected range: '[21.1.219,)', Actual version: '21.1.72'\n",
    );
    input.loader = LoaderKind::NeoForge;
    input.mc = Some("1.21.1".into());
    input.loader_version = Some("21.1.72".into());
    input.mods = files(&["create-1.21.1-6.0.10.jar"]);
    let rule = metadata::Rule {
        id: "neoforge".into(),
        versions: vec!["[21.1.219,)".into()],
        maven: true,
    };
    input.jars = Some(vec![JarMeta::Mods {
        mods: vec![metadata::ModMeta {
            file: "create-1.21.1-6.0.10.jar".into(),
            enabled: true,
            format: metadata::MetaFormat::NeoForge,
            id: "create".into(),
            version: "6.0.10".into(),
            name: Some("Create".into()),
            provides: vec![],
            depends: vec![rule],
            breaks: vec![],
            conflicts: vec![],
            nested: vec![],
        }],
        packages: vec![],
    }]);
    let d = analyze(&input);
    assert_eq!(kinds(&d), ["loader_too_old"]);
    assert_eq!(
        d[0].fix,
        Some(FixAction::UpdateLoader {
            at_least: "21.1.219".into()
        })
    );
    // Before launching, too.
    input.log_tail = None;
    assert_eq!(kinds(&analyze(&input)), ["loader_too_old"]);
}

/// Quilt goes on with its next error, about Fabric API: it was taken for a third copy of Sodium,
/// and it was the one to take out.
#[test]
fn a_duplicate_in_quilt_does_not_reach_the_next_error() {
    let mut input = crash(
        "---- Quilt Loader: Failed to load ----\nQuilt Loader Version: 0.24.0\n\n-- Error 1 --\n\nDuplicate mandatory mod ids [sodium]\n- <mods>/sodium-fabric-0.5.8+mc1.20.1.jar\n- <mods>/sodium-fabric-0.5.13+mc1.20.1.jar\n\n\n-- Error 2 --\n\nFabric API requires version [0.16.10, ∞) of fabricloader, which is missing!\n\n- <mods>/fabric-api-0.92.13+1.20.1.jar\n",
    );
    input.loader = LoaderKind::Quilt;
    input.loader_version = Some("0.24.0".into());
    input.mods = files(&[
        "fabric-api-0.92.13+1.20.1.jar",
        "sodium-fabric-0.5.13+mc1.20.1.jar",
        "sodium-fabric-0.5.8+mc1.20.1.jar",
    ]);
    let d = analyze(&input);
    assert_eq!(
        get(&d, "duplicate_mods").fix,
        Some(FixAction::DisableMod {
            file_name: "sodium-fabric-0.5.8+mc1.20.1.jar".into()
        })
    );
    // Fabric API is fine: Quilt is what is old.
    assert_eq!(
        get(&d, "loader_too_old").fix,
        Some(FixAction::UpdateLoader {
            at_least: "0.24.1".into()
        })
    );
    assert!(!kinds(&d).contains(&"dependency_version_mismatch"));
}

/// Distant Horizons closes the game with a sentence and does not declare what it needs.
#[test]
fn a_mod_that_asks_for_another_by_name() {
    let mut input = crash(
        "---- Minecraft Crash Report ----\nDescription: loading Distant Horizons. Distant Horizons requires Indium in order to run with Sodium.\n\njava.lang.Exception: Distant Horizons conditional mod Exception\n\tat com.seibel.distanthorizons.common.AbstractModInitializer.logModIncompatibilityErrors(AbstractModInitializer.java:327)\n",
    );
    input.mods = files(&["DistantHorizons-3.4.1.jar", "sodium-fabric-0.5.13.jar"]);
    let d = analyze(&input);
    assert_eq!(kinds(&d), ["missing_dependency"]);
    assert_eq!(param(&d[0], "dependency"), "indium");
    assert_eq!(param(&d[0], "required_by"), "Distant Horizons");
    input.mods.push(m("indium-1.0.36.jar"));
    assert!(!kinds(&analyze(&input)).contains(&"missing_dependency"));
}

/// Applied and played again within the same second: the game had the fix and it was not enough, but
/// the doctor said «Fixed: play again».
#[tokio::test]
async fn a_fix_from_the_second_the_game_started_was_in_that_game() {
    let dir = tempfile::tempdir().unwrap();
    let core = core(dir.path()).await;
    let (id, _) = after_a_game(&core, "").await;
    let fix = FixAction::SetMemory { mb: 4096 };
    core.note_fix(&id, &fix, false).await;
    let now = crate::fsutil::now_secs();
    let same = core.doctor_fixes(&id, now).await;
    assert!(same.applied.is_empty(), "{same:?}");
    assert_eq!(same.tried, std::slice::from_ref(&fix));
    // A game from before does not have it.
    assert_eq!(core.doctor_fixes(&id, now - 30).await.applied, [fix]);
}
