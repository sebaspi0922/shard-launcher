use super::*;
use crate::doctor::{DoctorInput, analyze};
use crate::instance::LoaderKind;

fn mods(names: &[&str]) -> Vec<ModFile> {
    names
        .iter()
        .map(|n| ModFile {
            file_name: (*n).to_owned(),
            enabled: true,
        })
        .collect()
}

fn fabric_log(log: &str, files: &[&str]) -> DoctorInput {
    DoctorInput {
        log_tail: Some(log.to_owned()),
        mods: mods(files),
        loader: LoaderKind::Fabric,
        ..Default::default()
    }
}

#[test]
fn evidencia_con_la_linea_del_log() {
    // Real case from Sebas (Sodium 0.9.4-beta.2 with Iris 1.11.7 on 26.3).
    let log = "[12:00:00] [main/INFO]: Loading Minecraft 26.3 with Fabric Loader 0.20.1\n\
[12:00:01] [main/ERROR]: Incompatible mods found!\n\
net.fabricmc.loader.impl.FormattedException: Some of your mods are incompatible with the game or each other!\n\
\t - Mod 'Sodium' (sodium) 0.9.4-beta.2+mc26.3 is incompatible with version 1.12.0 or earlier of mod 'Iris' (iris), yet a conflicting version is present: 1.11.7+mc26.3!\n";
    let ds = analyze(&fabric_log(
        log,
        &[
            "sodium-fabric-0.9.4-beta.2+mc26.3.jar",
            "iris-fabric-1.11.7+mc26.3.jar",
        ],
    ));
    let d = &ds[0];
    assert_eq!(d.culprit.as_deref(), Some("sodium"));
    let e = d.evidence.as_ref().expect("con evidencia");
    assert_eq!((e.source.as_str(), e.line), ("latest.log", 4));
    assert!(e.text.contains("is incompatible with version 1.12.0"));
    assert!(matches!(d.fix, Some(FixAction::UpdateMod { .. })));
}

#[test]
fn resource_packs_renombrados_por_la_actualizacion() {
    // Real case: the updater changed the zip's name and the game removed it.
    let log = "[Render thread/INFO]: Removed resource pack file/Default-Dark-Mode-26.2-2026.6.0.zip from options because it doesn't seem to exist anymore\n\
[Render thread/INFO]: Removed resource pack file/Mod Menu Helper.zip from options because it is no longer compatible\n";
    let mut input = fabric_log(log, &[]);
    input.resource_packs = vec![
        "Default-Dark-Mode-26.3-2026.7.0.zip".into(),
        "Mod Menu Helper.zip".into(),
    ];
    let ds = analyze(&input);
    let missing = ds
        .iter()
        .find(|d| d.kind == "resource_pack_missing")
        .unwrap();
    assert_eq!(
        missing.fix,
        Some(FixAction::SelectResourcePack {
            file: "Default-Dark-Mode-26.3-2026.7.0.zip".into()
        })
    );
    assert_eq!(missing.evidence.as_ref().unwrap().line, 1);
    let old = ds
        .iter()
        .find(|d| d.kind == "resource_pack_incompatible")
        .unwrap();
    assert_eq!(old.culprit.as_deref(), Some("Mod Menu Helper.zip"));
    assert!(old.fix.is_none());
}

/// Some mods bring a resource pack inside. The game writes the same line about it.
#[test]
fn the_resource_packs_of_the_mods_are_not_files() {
    let log = "[Render thread/WARN]: Removed resource pack modernfix from options because it is no longer compatible\n\
[Render thread/WARN] [minecraft/GameSettings]: Removed resource pack mod_resources from options because it doesn't seem to exist anymore\n\
[Render thread/WARN]: Removed resource pack Faithful.zip from options because it is no longer compatible\n";
    let mut input = fabric_log(log, &[]);
    let culprits =
        |ds: Vec<Diagnosis>| -> Vec<_> { ds.into_iter().filter_map(|d| d.culprit).collect() };
    assert_eq!(culprits(analyze(&input)), ["Faithful.zip"]);
    // A folder of the player, from the time without `file/`.
    input.resource_packs = vec!["modernfix".into()];
    assert_eq!(culprits(analyze(&input)), ["modernfix", "Faithful.zip"]);
}

#[test]
fn shader_renombrado_y_shader_de_una_version_mas_nueva() {
    let mut input = fabric_log(
        "[Render thread/ERROR]: Failed to resolve uniform inIceCaves, reason: Unknown variable: BIOME_ICE_CAVES\n",
        &[],
    );
    input.shader_pack = Some("ComplementaryUnbound_r5.7.1.zip".into());
    input.shader_packs = vec!["ComplementaryUnbound_r5.10.zip".into()];
    let ds = analyze(&input);
    let kinds: Vec<&str> = ds.iter().map(|d| d.kind.as_str()).collect();
    assert!(kinds.contains(&"shader_pack_missing"), "{kinds:?}");
    let missing = ds.iter().find(|d| d.kind == "shader_pack_missing").unwrap();
    assert_eq!(
        missing.fix,
        Some(FixAction::SetShaderPack {
            file: "ComplementaryUnbound_r5.10.zip".into()
        })
    );
    let biome = ds
        .iter()
        .find(|d| d.kind == "shader_newer_than_game")
        .unwrap();
    assert_eq!(biome.params["variable"], "BIOME_ICE_CAVES");
    assert!(biome.evidence.is_some());
}

#[test]
fn clave_de_pack_sin_version() {
    assert_eq!(pack_key("FreshAnimations_v1.10.5.zip"), "freshanimations");
    assert_eq!(
        pack_key("file/Default-Dark-Mode-26.2-2026.6.0.zip"),
        "defaultdarkmode"
    );
    // If there are two candidates it is not guessed.
    let files = vec!["Fresh_v2.zip".to_owned(), "Fresh_v3.zip".to_owned()];
    assert_eq!(renamed_to("Fresh_v1.zip", &files), None);
}

#[test]
fn dueno_de_una_clase() {
    let input = DoctorInput {
        mods: mods(&[
            "create-fabric-0.5.1.jar",
            "sodium-0.5.8+mc1.20.1.jar",
            "sodium-extra-0.5.4+mc1.20.1.jar",
            "toil_and_trouble-1.5.0.jar",
        ]),
        ..Default::default()
    };
    let owner = |c: &str| class_owner(&input, c).map(|m| m.file_name.clone());
    // `sodium` and `sodium-extra` both fit; the exact name wins.
    assert_eq!(
        owner("net/caffeinemc/mods/sodium/api/texture/SpriteUtil").as_deref(),
        Some("sodium-0.5.8+mc1.20.1.jar")
    );
    assert_eq!(
        owner("com.simibubi.create.Create").as_deref(),
        Some("create-fabric-0.5.1.jar")
    );
    assert_eq!(
        owner("com/example/toilandtrouble/Main").as_deref(),
        Some("toil_and_trouble-1.5.0.jar")
    );
    assert!(owner("net.minecraft.client.Minecraft").is_none());
    assert!(owner("org.example.otro.Clase").is_none());
}

#[test]
fn dueno_de_una_clase_por_los_paquetes_del_jar() {
    use crate::doctor::metadata::read_archive;
    use crate::doctor::metadata::tests::jar;
    // The package (`cc.cassian.cauldrons`) does not look like the file: only the jar knows.
    let bytes = jar(&[
        (
            "fabric.mod.json",
            br#"{"id": "toil_and_trouble", "version": "1.5.0"}"#,
        ),
        (
            "cc/cassian/cauldrons/fabric/CauldronModFabric.class",
            b"\xca\xfe",
        ),
    ]);
    let input = DoctorInput {
        mods: mods(&["toil_and_trouble-1.5.0.jar", "emi-1.1.22.jar"]),
        jars: Some(vec![read_archive(
            std::io::Cursor::new(bytes),
            "toil_and_trouble-1.5.0.jar",
            true,
        )]),
        ..Default::default()
    };
    assert_eq!(
        class_owner(&input, "cc/cassian/cauldrons/fabric/CauldronModFabric")
            .map(|m| m.file_name.as_str()),
        Some("toil_and_trouble-1.5.0.jar")
    );
}

#[test]
fn mod_compilado_para_una_java_mas_nueva() {
    let crash = "java.lang.UnsupportedClassVersionError: com/example/toilandtrouble/Main has been compiled by a more recent version of the Java Runtime (class file version 69.0), this version of the Java Runtime only recognizes class file versions up to 65.0\n";
    let input = DoctorInput {
        crash_text: Some(crash.into()),
        mods: mods(&["toil_and_trouble-1.5.0.jar", "sodium-0.6.jar"]),
        loader: LoaderKind::Fabric,
        required_java: Some(21),
        ..Default::default()
    };
    let d = &analyze(&input)[0];
    assert_eq!(d.kind, "java_version_mismatch");
    assert_eq!(d.culprit.as_deref(), Some("toil_and_trouble-1.5.0.jar"));
    assert!(matches!(d.fix, Some(FixAction::UpdateMod { .. })));
    // If it is Minecraft that asks for that Java, it is still installing Java.
    let input = DoctorInput {
        required_java: Some(25),
        ..input
    };
    assert!(matches!(
        analyze(&input)[0].fix,
        Some(FixAction::InstallJava { .. })
    ));
}

#[test]
fn falta_una_clase_de_un_mod_instalado() {
    let crash = "---- Minecraft Crash Report ----\nDescription: Initializing game\n\njava.lang.NoClassDefFoundError: me/jellysquid/mods/sodium/client/render/texture/SpriteUtil\n\tat com.simibubi.create.foundation.Foo.bar(Foo.java:10)\n";
    let input = DoctorInput {
        crash_text: Some(crash.into()),
        mods: mods(&["create-fabric-0.5.1.jar", "sodium-fabric-0.5.8.jar"]),
        loader: LoaderKind::Fabric,
        ..Default::default()
    };
    let d = &analyze(&input)[0];
    assert_eq!(d.kind, "dependency_version_mismatch");
    assert_eq!(d.culprit.as_deref(), Some("sodium"));
    assert_eq!(d.params["mod_file"], "sodium-fabric-0.5.8.jar");
}

#[test]
fn error_dentro_de_un_mod_por_suspected_mods() {
    let crash = "---- Minecraft Crash Report ----\nDescription: Rendering screen\n\njava.lang.NullPointerException: boom\n\tat com.example.thing.Widget.render(Widget.java:3)\n\nA detailed walkthrough of the error\n-- Head --\nSuspected Mods: Carbon Config (carbonconfig)\n";
    let input = DoctorInput {
        crash_text: Some(crash.into()),
        mods: mods(&["carbonconfig-1.2.jar", "jei-15.2.jar"]),
        loader: LoaderKind::Forge,
        ..Default::default()
    };
    let d = &analyze(&input)[0];
    assert_eq!(d.kind, "mod_code_crash");
    assert_eq!(d.params["mod_file"], "carbonconfig-1.2.jar");
    assert_eq!(d.evidence.as_ref().unwrap().source, "crash_report");
}

#[test]
fn opengl_sin_soporte_sugiere_probar_vanilla() {
    let log = "[Render thread/ERROR]: BackendCreationException: OpenGL is not supported: Could not retrieve OpenGL functions\n---- Minecraft Crash Report ----\n";
    let d = analyze(&fabric_log(log, &["iris-1.11.7.jar"]))
        .into_iter()
        .find(|d| d.kind == "vanilla_opengl_not_supported")
        .unwrap();
    assert!(d.explanation.contains("mod-free"));
    assert!(d.explanation.contains("Vulkan"));
}

#[test]
fn suspected_mods_no_culpa_a_otro_mod_con_el_mismo_prefijo() {
    use crate::doctor::metadata::read_archive;
    use crate::doctor::metadata::tests::fabric_jar;
    let crash = "---- Minecraft Crash Report ----\nDescription: Rendering screen\n\njava.lang.NullPointerException: boom\n\n-- Head --\nSuspected Mods: Sodium (sodium)\n";
    let files = [
        "sodium-extra-0.5.4+mc1.20.1.jar",
        "sodium-fabric-0.5.11+mc1.20.1.jar",
    ];
    let jar = |file: &str, id: &str| {
        let bytes = fabric_jar(serde_json::json!({"id": id, "version": "1.0"}));
        read_archive(std::io::Cursor::new(bytes), file, true)
    };
    let input = DoctorInput {
        crash_text: Some(crash.into()),
        mods: mods(&files),
        jars: Some(vec![jar(files[0], "sodium-extra"), jar(files[1], "sodium")]),
        loader: LoaderKind::Fabric,
        ..Default::default()
    };
    let d = &analyze(&input)[0];
    assert_eq!(d.kind, "mod_code_crash");
    assert_eq!(d.params["mod_file"], files[1]);

    // Without metadata and with two candidates it is not guessed.
    let input = DoctorInput {
        jars: None,
        ..input
    };
    assert!(analyze(&input).iter().all(|d| d.kind != "mod_code_crash"));
}

/// A first frame in a library (Kotlin, ASM, MixinExtras, SLF4J, JOML) does not belong to
/// the mod that ships it: the culprit is the next frame.
#[test]
fn un_marco_de_biblioteca_no_culpa_a_quien_la_trae() {
    for (lib, jar) in [
        (
            "kotlin.jvm.internal.Intrinsics",
            "fabric-language-kotlin-1.13.0.jar",
        ),
        ("org.objectweb.asm.tree.ClassNode", "asmhelper-1.0.jar"),
        (
            "com.llamalad7.mixinextras.injector.Wrap",
            "mixinextras-0.4.1.jar",
        ),
        ("org.slf4j.helpers.Logger", "slf4jbridge-1.0.jar"),
        ("org.joml.Matrix4f", "jomlextras-1.0.jar"),
    ] {
        let crash = format!(
            "---- Minecraft Crash Report ----\nDescription: Rendering screen\n\njava.lang.NullPointerException: boom\n\tat {lib}.check(X.java:1)\n\tat com.example.toilandtrouble.Main.tick(Main.java:9)\n"
        );
        let input = DoctorInput {
            crash_text: Some(crash),
            mods: mods(&[jar, "toil_and_trouble-1.5.0.jar"]),
            loader: LoaderKind::Fabric,
            ..Default::default()
        };
        let d = analyze(&input)
            .into_iter()
            .find(|d| d.kind == "mod_code_crash")
            .unwrap_or_else(|| panic!("{lib}: sin mod_code_crash"));
        assert_eq!(d.params["mod_file"], "toil_and_trouble-1.5.0.jar", "{lib}");
    }
}

fn crash_with(trace: &str, files: &[&str]) -> DoctorInput {
    DoctorInput {
        crash_text: Some(format!(
            "---- Minecraft Crash Report ----\nDescription: Unexpected error\n\n{trace}\n\n-- System Details --\n"
        )),
        mods: mods(files),
        loader: LoaderKind::Fabric,
        ..Default::default()
    }
}

/// Mixin names what it injects `handler$abc000$mod_id$name`: a Minecraft class fails, but
/// the code is the mod's.
#[test]
fn el_codigo_inyectado_en_minecraft_es_del_mod() {
    for frame in [
        "knot//net.minecraft.class_2457.modifyReturnValue$bdb000$toil_and_trouble$tt$connect(class_2457.java:604)",
        "net.minecraft.world.level.block.DispenserBlock.handler$zcn00a$toil_and_trouble$inject(DispenserBlock.java:546) ~[client.jar%23163!/:?] {re:mixin,pl:mixin:APP:other.mixins.json:X from mod other}",
        "TRANSFORMER/minecraft@1.21.1/net.minecraft.world.entity.Entity.wrapOperation$chl000$toil_and_trouble$tick(Entity.java:1960)",
    ] {
        let d = analyze(&crash_with(
            &format!(
                "java.lang.NullPointerException: boom\n\tat knot//net.minecraft.class_1.method_1(class_1.java:1)\n\tat {frame}\n\tat com.example.other.Main.run(Main.java:1)"
            ),
            &["other-1.0.jar", "toil_and_trouble-1.5.0.jar"],
        ));
        assert_eq!(d[0].kind, "mod_code_crash", "{frame}");
        assert_eq!(d[0].params["mod_file"], "toil_and_trouble-1.5.0.jar");
    }
}

/// A mod that only wraps the game loop is in every trace: it is not blamed.
#[test]
fn un_mod_que_envuelve_el_bucle_del_juego_no_es_culpable() {
    let platform = "\tat net.minecraft.class_1.method_1(class_1.java:1)\n".repeat(8);
    let d = analyze(&crash_with(
        &format!(
            "java.lang.NullPointerException: boom\n{platform}\tat net.minecraft.class_310.handler$cfk000$wrapper$loop(class_310.java:9)"
        ),
        &["wrapper-1.0.jar"],
    ));
    assert_eq!(d[0].kind, "unknown_crash");
}

/// The mod of the root cause goes before the ones that only received the error.
#[test]
fn la_causa_raiz_manda_sobre_quien_recibe_el_error() {
    let d = analyze(&crash_with(
        "java.lang.RuntimeException: Exception thrown while executing job\n\tat knot//com.example.outer.Job.unwrap(Job.java:1)\nCaused by: java.lang.NullPointerException: boom\n\tat knot//com.example.inner.Mesh.build(Mesh.java:2)\n\t... 3 more",
        &["outer-1.0.jar", "inner-1.0.jar"],
    ));
    assert_eq!(d[0].kind, "mod_code_crash");
    assert_eq!(d[0].params["mod_file"], "inner-1.0.jar");
}

/// A mod that injects code into another one and does not find a method there: the one that
/// injects is out of date, not the one that changed its internals.
#[test]
fn quien_inyecta_y_no_encuentra_el_metodo_es_el_desfasado() {
    let error = "java.lang.NoSuchMethodError: 'int com.example.renderer.Quad.getTint()'\n\tat knot//com.example.renderer.Block.";
    let files = ["renderer-2.0.jar", "addon-1.0.jar"];
    let d = analyze(&crash_with(
        &format!("{error}handler$bgi000$addon$tint(Block.java:5)"),
        &files,
    ));
    assert_eq!(d[0].kind, "mod_code_crash");
    assert_eq!(d[0].params["mod_file"], "addon-1.0.jar");
    assert_eq!(
        d[0].fix,
        Some(FixAction::UpdateMod {
            mod_id: "addon".into(),
            file_name: Some("addon-1.0.jar".into())
        })
    );
    // Without that clue, as before.
    let d = analyze(&crash_with(&format!("{error}tint(Block.java:5)"), &files));
    assert_eq!(d[0].culprit.as_deref(), Some("renderer"));
}

/// «Exception ticking world» does not say why: the mod in the trace goes first.
#[test]
fn error_del_mundo_dentro_de_un_mod() {
    let mut input = crash_with(
        "java.lang.NullPointerException: boom\n\tat net.minecraft.world.Block.handler$zcn000$toil_and_trouble$inject(Block.java:5)",
        &["toil_and_trouble-1.5.0.jar"],
    );
    input.crash_text = input
        .crash_text
        .map(|t| t.replace("Unexpected error", "Exception ticking world"));
    let d = analyze(&input);
    assert_eq!(d[0].kind, "mod_code_crash");
    assert_eq!(d[1].kind, "world_tick_crash_unknown");
}
