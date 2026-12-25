//! The doctor's "Instalar dependencia" (Install dependency) with the dependency
//! already in `content.json` but disabled: it re-enables it, and the diagnosis
//! disappears.

use proptest::prelude::*;
use proptest::test_runner::TestRunner;

use super::*;
use crate::doctor::{DoctorReport, FixAction};
use crate::proptest_util::config;

const PROYECTO: &str = "P7dR8mSH";
const DEPENDENCIA: &str = "fabric-screen-api-v1";
const OTRA_DEPENDENCIA: &str = "fabric-key-binding-api-v1";

fn arreglo() -> FixAction {
    FixAction::InstallDependency {
        mod_id: DEPENDENCIA.into(),
    }
}

fn jar_de_la_dependencia() -> Vec<u8> {
    fabric_mod(
        "fabric-api",
        "0.140.0",
        json!({"provides": [DEPENDENCIA, OTRA_DEPENDENCIA]}),
    )
}

/// An old version of Fabric API that does not provide the dependency.
fn jar_de_la_version_vieja() -> Vec<u8> {
    fabric_mod("fabric-api", "0.100.0", json!({}))
}

/// Modrinth with Fabric API (which provides the dependency) and its file; also its
/// old version (`fa-0`), which is only installed if requested by id.
/// It returns the exact bytes it serves for the dependency: a new jar would carry
/// another time in the zip and another sha1.
async fn montar_modrinth(env: &Env) -> Vec<u8> {
    let vieja = Cand {
        id: "fa-0",
        project: PROYECTO,
        file: "fabric-api-old.jar",
        date: "2026-01-01T00:00:00Z",
        beta: false,
        jar: jar_de_la_version_vieja(),
    };
    Mock::given(method("GET"))
        .and(path("/v2/version/fa-0"))
        .respond_with(ResponseTemplate::new(200).set_body_json(vieja.json(&env.server)))
        .mount(&env.server)
        .await;
    mount_file(&env.server, vieja.file, &vieja.jar).await;
    let jar = jar_de_la_dependencia();
    let api = Cand {
        id: "fa-1",
        project: PROYECTO,
        file: "fabric-api.jar",
        date: "2026-11-01T00:00:00Z",
        beta: false,
        jar: jar.clone(),
    };
    let versiones = ResponseTemplate::new(200).set_body_json(json!([api.json(&env.server)]));
    for p in ["fabric-api", PROYECTO] {
        Mock::given(method("GET"))
            .and(path(format!("/v2/project/{p}/version")))
            .respond_with(versiones.clone())
            .mount(&env.server)
            .await;
    }
    Mock::given(method("GET"))
        .and(path("/v2/version/fa-1"))
        .respond_with(ResponseTemplate::new(200).set_body_json(api.json(&env.server)))
        .mount(&env.server)
        .await;
    mount_project(&env.server, PROYECTO, "mod").await;
    mount_file(&env.server, api.file, &jar).await;
    jar
}

/// Instance with a mod that requires the dependency.
async fn instancia_con_modmenu(env: &Env) -> Instance {
    let inst = instance(env, "26.3", LoaderKind::Fabric).await;
    let mods = game_dir(env, &inst).join("mods");
    std::fs::create_dir_all(&mods).unwrap();
    std::fs::write(
        mods.join("modmenu.jar"),
        fabric_mod("modmenu", "17.0.0", json!({"depends": {DEPENDENCIA: "*"}})),
    )
    .unwrap();
    inst
}

async fn instalar_dependencia(env: &Env, inst: &Instance) {
    env.content
        .install(&inst.id, Source::Modrinth, PROYECTO, None, None)
        .await
        .unwrap();
}

/// Installs the old version (`fa-0`) and, if requested, disables it.
async fn instalar_version_vieja(env: &Env, inst: &Instance, desactivada: bool) {
    env.content
        .install(&inst.id, Source::Modrinth, PROYECTO, Some("fa-0"), None)
        .await
        .unwrap();
    if desactivada {
        env.content
            .set_enabled(&inst.id, "fabric-api-old.jar", false)
            .await
            .unwrap();
    }
}

async fn aplicar(env: &Env, inst: &Instance) -> Result<String> {
    env.core
        .apply_fix_with(&env.content, &inst.id, &arreglo(), &mut None)
        .await
}

fn pide_la_dependencia(informe: &DoctorReport) -> bool {
    informe
        .diagnoses
        .iter()
        .any(|d| d.fix.as_ref() == Some(&arreglo()))
}

#[tokio::test]
async fn instalar_la_dependencia_desactivada_la_reactiva() {
    let env = env().await;
    montar_modrinth(&env).await;
    let inst = instancia_con_modmenu(&env).await;
    let mods = game_dir(&env, &inst).join("mods");
    instalar_dependencia(&env, &inst).await;
    env.content
        .set_enabled(&inst.id, "fabric-api.jar", false)
        .await
        .unwrap();
    assert!(mods.join("fabric-api.jar.disabled").is_file());
    assert!(pide_la_dependencia(
        &env.core.diagnose(&inst.id).await.unwrap()
    ));

    let msg = aplicar(&env, &inst).await.unwrap();

    assert!(msg.starts_with("Done: install fabric-api.jar"), "{msg}");
    assert!(mods.join("fabric-api.jar").is_file());
    assert!(!mods.join("fabric-api.jar.disabled").exists());
    assert!(!pide_la_dependencia(
        &env.core.diagnose(&inst.id).await.unwrap()
    ));
    // A single backup, the fix's (enabling does not make another).
    assert_eq!(env.core.list_backups(&inst.id).await.unwrap().len(), 1);
    // The entry in `content.json` is still one and now active.
    let lista = env.content.list(&inst.id).await.unwrap();
    let api: Vec<_> = lista
        .iter()
        .filter(|c| c.file == "fabric-api.jar")
        .collect();
    assert_eq!(api.len(), 1, "{lista:?}");
    assert!(api[0].enabled && api[0].tracked);
}

/// The jars for an old Forge do not say their id where it is read: the dependency is installed, and
/// the doctor said that it still did not load. With another version enabled nothing is installed,
/// and it does say so.
#[tokio::test]
async fn a_dependency_of_old_forge_is_installed() {
    let env = env().await;
    let versions = [
        ("gl-1", "gtnhlib-0.12.23.jar", "2026-01-02T00:00:00Z", " "),
        ("gl-0", "gtnhlib-0.6.38.jar", "2026-01-01T00:00:00Z", ""),
    ]
    .map(|(id, file, date, space)| Cand {
        id,
        project: PROYECTO,
        file,
        date,
        beta: false,
        jar: crate::testutil::zip_bytes(&[(
            "mcmod.info",
            format!("[{space}{{\"modid\": \"gtnhlib\"}}]").as_bytes(),
        )]),
    });
    let mut list = Vec::new();
    for v in &versions {
        let mut one = v.json(&env.server);
        one["game_versions"] = json!(["1.7.10"]);
        one["loaders"] = json!(["forge"]);
        Mock::given(method("GET"))
            .and(path(format!("/v2/version/{}", v.id)))
            .respond_with(ResponseTemplate::new(200).set_body_json(&one))
            .mount(&env.server)
            .await;
        mount_file(&env.server, v.file, &v.jar).await;
        list.push(one);
    }
    Mock::given(method("GET"))
        .and(path("/v2/project/gtnhlib/version"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!(list)))
        .mount(&env.server)
        .await;
    mount_project(&env.server, PROYECTO, "mod").await;
    let fix = FixAction::InstallDependency {
        mod_id: "gtnhlib".into(),
    };

    let inst = instance(&env, "1.7.10", LoaderKind::Forge).await;
    let done = env
        .core
        .apply_fix_with(&env.content, &inst.id, &fix, &mut None)
        .await
        .unwrap();
    assert!(done.contains("gtnhlib-0.12.23.jar"), "{done}");
    let mods = game_dir(&env, &inst).join("mods");
    assert!(mods.join("gtnhlib-0.12.23.jar").is_file());

    let inst = instance(&env, "1.7.10", LoaderKind::Forge).await;
    env.content
        .install(&inst.id, Source::Modrinth, PROYECTO, Some("gl-0"), None)
        .await
        .unwrap();
    let done = env
        .core
        .apply_fix_with(&env.content, &inst.id, &fix, &mut None)
        .await;
    assert!(done.is_err(), "{done:?}");
    let mods = game_dir(&env, &inst).join("mods");
    assert!(!mods.join("gtnhlib-0.12.23.jar").exists());
}

/// Two dependencies of the same project (two Fabric API modules): the first
/// installs and the second is already covered, it is not a failure.
#[tokio::test]
async fn dos_dependencias_del_mismo_proyecto_se_arreglan_las_dos() {
    let env = env().await;
    montar_modrinth(&env).await;
    let inst = instance(&env, "26.3", LoaderKind::Fabric).await;
    let mods = game_dir(&env, &inst).join("mods");
    std::fs::create_dir_all(&mods).unwrap();
    std::fs::write(
        mods.join("modmenu.jar"),
        fabric_mod(
            "modmenu",
            "17.0.0",
            json!({"depends": {DEPENDENCIA: "*", OTRA_DEPENDENCIA: "*"}}),
        ),
    )
    .unwrap();

    let plan = env.content.identify_and_fix(&inst.id, false).await.unwrap();

    assert_eq!(plan.results.len(), 2, "{:?}", plan.results);
    assert!(plan.results.iter().all(|r| r.ok), "{:?}", plan.results);
    assert!(mods.join("fabric-api.jar").is_file());
    let informe = env.core.diagnose(&inst.id).await.unwrap();
    assert!(!pide_la_dependencia(&informe), "{:?}", informe.diagnoses);
}

/// The download of the library was cut: a good copy takes its place, in the same version or in
/// another one, and the mod that needs it stays.
#[tokio::test]
async fn a_damaged_dependency_is_replaced() {
    for (version, file) in [("fa-1", "fabric-api.jar"), ("fa-0", "fabric-api-old.jar")] {
        let env = env().await;
        montar_modrinth(&env).await;
        let inst = instancia_con_modmenu(&env).await;
        let mods = game_dir(&env, &inst).join("mods");
        env.content
            .install(&inst.id, Source::Modrinth, PROYECTO, Some(version), None)
            .await
            .unwrap();
        let whole = std::fs::read(mods.join(file)).unwrap();
        std::fs::write(mods.join(file), &whole[..whole.len() / 3]).unwrap();
        // The log of that game, as Fabric writes it.
        let logs = game_dir(&env, &inst).join("logs");
        std::fs::create_dir_all(&logs).unwrap();
        std::fs::write(
            logs.join("latest.log"),
            format!("[main/ERROR]: Incompatible mods found!\nCaused by: java.lang.RuntimeException: Error analyzing [/x/mods/{file}]: java.util.zip.ZipException: error in opening zip file\n"),
        )
        .unwrap();
        let minute_ago = std::time::SystemTime::now() - std::time::Duration::from_secs(60);
        std::fs::File::options()
            .write(true)
            .open(logs.join("latest.log"))
            .unwrap()
            .set_modified(minute_ago)
            .unwrap();
        let started = crate::fsutil::now_secs() - 60;
        std::fs::write(
            env.core
                .instance_dir(&inst.id)
                .unwrap()
                .join(".last_launch.json"),
            format!(r#"{{"started_at":{started},"running":false}}"#),
        )
        .unwrap();

        let plan = env.content.identify_and_fix(&inst.id, false).await.unwrap();

        assert!(plan.results.iter().all(|r| r.ok), "{:?}", plan.results);
        let mut left: Vec<_> = std::fs::read_dir(&mods)
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        left.sort();
        assert_eq!(left, ["fabric-api.jar", "modmenu.jar"]);
        let report = env.core.diagnose(&inst.id).await.unwrap();
        assert!(report.healthy, "{:?}", report.diagnoses);
    }
}

/// The same with one put in by hand, that `content.json` does not know.
#[tokio::test]
async fn a_damaged_dependency_put_in_by_hand_is_replaced() {
    let env = env().await;
    montar_modrinth(&env).await;
    let inst = instancia_con_modmenu(&env).await;
    let mods = game_dir(&env, &inst).join("mods");
    std::fs::write(mods.join("fabric-api.jar"), "PK").unwrap();

    let plan = env.content.identify_and_fix(&inst.id, false).await.unwrap();

    assert!(plan.results.iter().all(|r| r.ok), "{:?}", plan.results);
    assert!(!mods.join("fabric-api.jar.disabled").exists());
    let report = env.core.diagnose(&inst.id).await.unwrap();
    assert!(report.diagnoses.is_empty(), "{:?}", report.diagnoses);
}

/// If the damaged one was already disabled by hand, the good copy comes enabled.
#[tokio::test]
async fn a_damaged_dependency_already_disabled_is_replaced() {
    let env = env().await;
    montar_modrinth(&env).await;
    let inst = instancia_con_modmenu(&env).await;
    let mods = game_dir(&env, &inst).join("mods");
    instalar_version_vieja(&env, &inst, true).await;
    std::fs::write(mods.join("fabric-api-old.jar.disabled"), "PK").unwrap();

    aplicar(&env, &inst).await.unwrap();

    assert!(mods.join("fabric-api.jar").is_file());
    assert!(!mods.join("fabric-api-old.jar.disabled").exists());
    let report = env.core.diagnose(&inst.id).await.unwrap();
    assert!(!pide_la_dependencia(&report), "{:?}", report.diagnoses);
}

/// An active one of another version that does not provide the dependency: the fix
/// does not resolve it and does not say "Hecho" (Done).
#[tokio::test]
async fn si_la_activa_es_de_otra_version_y_no_da_la_dependencia_falla() {
    let env = env().await;
    montar_modrinth(&env).await;
    let inst = instancia_con_modmenu(&env).await;
    instalar_version_vieja(&env, &inst, false).await;
    let err = aplicar(&env, &inst).await.unwrap_err();
    assert!(matches!(err, Error::InvalidInput(_)), "{err:?}");
}

/// Overwrites `fabric-api.jar` with a copy made for another Minecraft version: it
/// provides the dependency, but the diagnosis does not count it.
fn poner_fabric_api_de_otro_minecraft(env: &Env, inst: &Instance) {
    std::fs::write(
        game_dir(env, inst).join("mods/fabric-api.jar"),
        fabric_mod(
            "fabric-api",
            "0.90.0",
            json!({
                "provides": [DEPENDENCIA, OTRA_DEPENDENCIA],
                "depends": {"minecraft": "1.20.1"},
            }),
        ),
    )
    .unwrap();
}

/// #328: an active copy of the project for another Minecraft version does not load,
/// so the diagnosis keeps asking for the dependency; the fix cannot say "Hecho"
/// (Done) without having changed anything.
#[tokio::test]
async fn si_la_activa_es_para_otro_minecraft_el_arreglo_no_dice_hecho() {
    let env = env().await;
    montar_modrinth(&env).await;
    let inst = instancia_con_modmenu(&env).await;
    instalar_dependencia(&env, &inst).await;
    poner_fabric_api_de_otro_minecraft(&env, &inst);
    assert!(pide_la_dependencia(
        &env.core.diagnose(&inst.id).await.unwrap()
    ));

    let err = aplicar(&env, &inst).await.unwrap_err();

    assert!(matches!(err, Error::InvalidInput(_)), "{err:?}");
}

/// A loose jar (unknown to `content.json`), active, of the same mod but with a
/// higher version and for another Minecraft: it wins as a duplicate and does not load.
fn poner_fabric_api_suelta_para_otro_minecraft_mayor(env: &Env, inst: &Instance) {
    std::fs::write(
        game_dir(env, inst).join("mods/fabric-api-1.21.jar"),
        fabric_mod(
            "fabric-api",
            "0.200.0",
            json!({
                "provides": [DEPENDENCIA, OTRA_DEPENDENCIA],
                "depends": {"minecraft": "1.21"},
            }),
        ),
    )
    .unwrap();
}

/// #328, the other branch: the fix installs a new file, but a loose jar of a higher
/// version for another Minecraft takes its place. It is not "Hecho" (Done) either.
#[tokio::test]
async fn si_una_suelta_para_otro_minecraft_gana_al_instalar_el_arreglo_falla() {
    let env = env().await;
    montar_modrinth(&env).await;
    let inst = instancia_con_modmenu(&env).await;
    poner_fabric_api_suelta_para_otro_minecraft_mayor(&env, &inst);
    assert!(pide_la_dependencia(
        &env.core.diagnose(&inst.id).await.unwrap()
    ));

    let err = aplicar(&env, &inst).await.unwrap_err();

    assert!(matches!(err, Error::InvalidInput(_)), "{err:?}");
    assert!(err.to_string().contains("was installed"), "{err}");
}

/// A disabled one of another version is not enabled blindly: nobody has checked
/// that it works, and the fix fails without touching anything.
#[tokio::test]
async fn una_desactivada_de_otra_version_no_se_activa() {
    let env = env().await;
    montar_modrinth(&env).await;
    let inst = instancia_con_modmenu(&env).await;
    let mods = game_dir(&env, &inst).join("mods");
    instalar_version_vieja(&env, &inst, true).await;

    let err = aplicar(&env, &inst).await.unwrap_err();

    assert!(matches!(err, Error::InvalidInput(_)), "{err:?}");
    assert!(mods.join("fabric-api-old.jar.disabled").is_file());
    assert!(!mods.join("fabric-api-old.jar").exists());
}

#[derive(Debug, Clone, Copy)]
enum Escenario {
    Activa,
    Desactivada,
    Ausente,
    /// A `.disabled` on disk that `content.json` does not know.
    SinProcedencia,
    /// Another version (that does not provide the dependency), installed and disabled.
    DesactivadaDeOtraVersion,
    /// Another version (that does not provide the dependency), installed and active.
    ActivaDeOtraVersion,
    /// The dependency, active but for another Minecraft version (#328).
    ActivaParaOtroMinecraft,
    /// A loose active jar with a higher version and for another Minecraft (#328).
    SueltaParaOtroMinecraftMayor,
}

/// Whatever the state of the dependency: if the fix returns Ok, the next diagnosis
/// no longer asks for it.
#[test]
fn si_el_arreglo_de_dependencia_da_ok_el_diagnostico_ya_no_lo_pide() {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let (env, jar) = rt.block_on(async {
        let env = env().await;
        let jar = montar_modrinth(&env).await;
        (env, jar)
    });
    let estrategia = prop_oneof![
        Just(Escenario::Activa),
        Just(Escenario::Desactivada),
        Just(Escenario::Ausente),
        Just(Escenario::SinProcedencia),
        Just(Escenario::DesactivadaDeOtraVersion),
        Just(Escenario::ActivaDeOtraVersion),
        Just(Escenario::ActivaParaOtroMinecraft),
        Just(Escenario::SueltaParaOtroMinecraftMayor),
    ];
    TestRunner::new(config(24))
        .run(&estrategia, |escenario| {
            rt.block_on(async {
                let inst = instancia_con_modmenu(&env).await;
                let mods = game_dir(&env, &inst).join("mods");
                match escenario {
                    Escenario::Activa => instalar_dependencia(&env, &inst).await,
                    Escenario::Desactivada => {
                        instalar_dependencia(&env, &inst).await;
                        env.content
                            .set_enabled(&inst.id, "fabric-api.jar", false)
                            .await
                            .unwrap();
                    }
                    Escenario::Ausente => {}
                    Escenario::DesactivadaDeOtraVersion => {
                        instalar_version_vieja(&env, &inst, true).await;
                    }
                    Escenario::ActivaDeOtraVersion => {
                        instalar_version_vieja(&env, &inst, false).await;
                    }
                    Escenario::ActivaParaOtroMinecraft => {
                        instalar_dependencia(&env, &inst).await;
                        poner_fabric_api_de_otro_minecraft(&env, &inst);
                    }
                    Escenario::SueltaParaOtroMinecraftMayor => {
                        poner_fabric_api_suelta_para_otro_minecraft_mayor(&env, &inst);
                    }
                    Escenario::SinProcedencia => {
                        // The same bytes that Modrinth serves, not a new jar.
                        std::fs::write(mods.join("fabric-api.jar.disabled"), &jar).unwrap();
                    }
                }
                let resultado = aplicar(&env, &inst).await;
                if matches!(escenario, Escenario::SinProcedencia) {
                    // The identical file is re-enabled: it cannot be a failure.
                    prop_assert!(resultado.is_ok(), "{resultado:?}");
                    prop_assert!(mods.join("fabric-api.jar").is_file());
                    prop_assert!(!mods.join("fabric-api.jar.disabled").exists());
                }
                if let Ok(msg) = &resultado {
                    let informe = env.core.diagnose(&inst.id).await.unwrap();
                    prop_assert!(
                        !pide_la_dependencia(&informe),
                        "{escenario:?}: «{msg}» y sigue pidiéndola: {:?}",
                        informe.diagnoses
                    );
                }
                Ok(())
            })
        })
        .unwrap();
}
