use super::super::analyze;
use super::*;

fn server(log: &str, files: &[&str]) -> DoctorInput {
    DoctorInput {
        log_tail: Some(log.into()),
        mods: files
            .iter()
            .map(|f| ModFile {
                file_name: (*f).into(),
                enabled: true,
            })
            .collect(),
        ..Default::default()
    }
}

const FORGE: &str = "java.lang.RuntimeException: Attempted to load class net/minecraft/client/multiplayer/ClientLevel for invalid dist DEDICATED_SERVER\n\tat MC-BOOTSTRAP/fml_loader@4.0.38/net.neoforged.fml.common.asm.RuntimeDistCleaner.processClassWithFlags(RuntimeDistCleaner.java:60) ~[loader-4.0.38.jar%2360!/:4.0] {}\n\tat java.base/java.lang.ClassLoader.loadClass(ClassLoader.java:526) ~[?:?] {}\n";

#[track_caller]
fn blames(input: &DoctorInput, file: &str) {
    let all = analyze(input);
    let d = all.first().expect("there is a diagnosis");
    assert_eq!(d.kind, "mod_code_crash");
    assert_eq!(d.params["mod_file"], file);
    assert!(d.explanation.contains("dedicated server"));
    assert!(matches!(
        &d.fix,
        Some(FixAction::UpdateMod { file_name: Some(f), .. }) if f == file
    ));
}

/// The only mod in the trace is the one that asked for the class.
#[test]
fn clase_de_cliente_en_un_servidor() {
    let log = format!(
        "{FORGE}\tat TRANSFORMER/alpha@10.7/alpha.common.Recipes.get(Recipes.java:231) ~[alpha.jar%23372!/:10.7] {{}}\n"
    );
    blames(
        &server(&log, &["beta-1.0.jar", "alpha-10.7.jar"]),
        "alpha-10.7.jar",
    );
}

/// Fabric: a library asks for the class on behalf of the mod that is starting.
#[test]
fn la_biblioteca_no_es_culpable_de_lo_que_arranca_otro_mod() {
    let log = "Caused by: java.lang.RuntimeException: Cannot load class net.fabricmc.fabric.api.client.item.v1.ItemTooltipCallback in environment type SERVER\n\
\tat net.fabricmc.loader.impl.launch.knot.KnotClassLoader.loadClass(KnotClassLoader.java:119)\n\
\tat knot//com.example.library.Events.bind(Events.java:81)\n\
\tat knot//com.example.alpha.Alpha.initialize(Alpha.java:45)\n\
\tat knot//com.example.library.Runtime.initializeMod(Runtime.java:118)\n\
\tat knot//com.example.alpha.fabric.FabricAlpha.onInitialize(FabricAlpha.java:12)\n\
\tat net.fabricmc.loader.impl.FabricLoaderImpl.invokeEntrypoints(FabricLoaderImpl.java:414)\n\
\tat net.fabricmc.loader.impl.launch.knot.KnotServer.main(KnotServer.java:23)\n";
    blames(
        &server(log, &["library-1.0.jar", "alpha-2.0.jar"]),
        "alpha-2.0.jar",
    );
}

/// The package does not look like the file name, but Forge says which mod it was creating.
#[test]
fn mod_que_forge_estaba_creando() {
    let log = format!(
        "[main/ERROR]: Failed to create mod instance. ModID: alphaenergistics, class ae.core.Main\n{FORGE}\tat ae.core.Main.<init>(Main.java:49) ~[?:8.0]\n"
    );
    blames(
        &server(&log, &["beta-1.0.jar", "alphaenergistics-8.0.jar"]),
        "alphaenergistics-8.0.jar",
    );
}

/// Forge names the mod it was loading, but no code of the mod is in the trace (another one
/// can be changing it), or there are several mods: nobody is blamed.
#[test]
fn sin_pruebas_no_se_culpa_a_nadie() {
    let named = format!("Alpha (alpha) has failed to load correctly\n{FORGE}");
    let several = format!(
        "{FORGE}\tat com.example.alpha.Main.a(Main.java:1)\n\tat com.example.beta.Main.b(Main.java:1)\n"
    );
    for log in [named, several] {
        let d = analyze(&server(&log, &["alpha-1.0.jar", "beta-1.0.jar"]));
        assert!(d.iter().all(|d| d.kind != "mod_code_crash"), "{d:?}");
    }
}

/// A mod can catch the error itself: if the server started, nothing happened.
#[test]
fn servidor_que_arranca_no_tiene_fallo() {
    let log = format!(
        "{FORGE}\tat com.example.alpha.Main.a(Main.java:1)\n[Server thread/INFO]: Done (12.3s)! For help, type \"help\"\n"
    );
    assert!(analyze(&server(&log, &["alpha-1.0.jar"])).is_empty());
}

/// The server stops without a crash report: at least the error is shown.
#[test]
fn servidor_que_se_cae_sin_informe() {
    let error = "net.minecraftforge.fml.config.ConfigFileTypeHandler$ConfigLoadingException: Failed loading config file alpha-server.toml of type SERVER for modid alpha";
    let d = analyze(&server(
        &format!(
            "[Server thread/ERROR]: Encountered an unexpected exception\n{error}\n\tat net.minecraftforge.fml.config.ConfigTracker.openConfig(ConfigTracker.java:60)\nCaused by: ParsingException: Not enough data available\n"
        ),
        &["alpha-1.0.jar"],
    ));
    assert_eq!(d[0].kind, "unknown_crash");
    assert_eq!(d[0].params["excerpt"], error);
}

/// `-Xmx4GB` instead of `-Xmx4G`: that argument is removed, not all of them.
#[test]
fn argumento_con_un_valor_que_java_no_entiende() {
    for (error, arg) in [
        ("Invalid maximum heap size: -Xmx4GB", "-Xmx4GB"),
        ("Invalid initial heap size: -Xms4GB", "-Xms4GB"),
        (
            "Improperly specified VM option 'MaxGCPauseMillis=fast'",
            "-XX:MaxGCPauseMillis=fast",
        ),
    ] {
        let mut input = server(
            &format!("{error}\nError: Could not create the Java Virtual Machine.\n"),
            &[],
        );
        input.jvm_args = ["-Dx=y", "-Xms4GB", "-Xmx4GB", "-XX:MaxGCPauseMillis=fast"]
            .map(String::from)
            .to_vec();
        let d = &analyze(&input)[0];
        assert_eq!(d.kind, "bad_jvm_flag", "{error}");
        assert_eq!(d.fix, Some(FixAction::RemoveJvmArg { arg: arg.into() }));
        // Without arguments in the instance, the Java is not to blame.
        input.jvm_args.clear();
        assert_eq!(analyze(&input)[0].kind, "bad_jvm_flag_no_custom_args");
    }
}

/// With OptiFine, the game calls Forge through its `Reflector`: being in the trace does not
/// make it the culprit.
#[test]
fn optifine_de_paso_no_es_culpable() {
    let d = analyze(&server(
        "[Server thread/ERROR]: Encountered an unexpected exception\nConfigLoadingException: Failed loading config file alpha-server.toml of type SERVER for modid alpha\n\tat net.minecraftforge.fml.config.ConfigTracker.openConfig(ConfigTracker.java:74)\n\tat net.optifine.reflect.Reflector.callBoolean(Reflector.java:705)\n",
        &["OptiFine_1.18.2_HD_U_H6.jar"],
    ));
    assert_eq!(d[0].kind, "unknown_crash");
}
