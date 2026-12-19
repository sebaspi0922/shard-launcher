//! «Instalar dependencia» del doctor con la dependencia ya en `content.json`
//! pero desactivada: la reactiva, y el diagnóstico desaparece.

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

/// Una versión vieja de Fabric API que no da la dependencia.
fn jar_de_la_version_vieja() -> Vec<u8> {
    fabric_mod("fabric-api", "0.100.0", json!({}))
}

/// Modrinth con Fabric API (que provee la dependencia) y su archivo; además,
/// su versión vieja (`fa-0`), que solo se instala si se pide por id.
/// Devuelve los bytes exactos que sirve para la dependencia: un jar nuevo
/// llevaría otra hora en el zip y otro sha1.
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

/// Instancia con un mod que pide la dependencia.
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

/// Instala la versión vieja (`fa-0`) y, si se pide, la desactiva.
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
    // Un solo backup, el del arreglo (activar no hace otro).
    assert_eq!(env.core.list_backups(&inst.id).await.unwrap().len(), 1);
    // La entrada de `content.json` sigue siendo una y ya activa.
    let lista = env.content.list(&inst.id).await.unwrap();
    let api: Vec<_> = lista
        .iter()
        .filter(|c| c.file == "fabric-api.jar")
        .collect();
    assert_eq!(api.len(), 1, "{lista:?}");
    assert!(api[0].enabled && api[0].tracked);
}

/// Dos dependencias del mismo proyecto (dos módulos de Fabric API): la
/// primera instala y la segunda ya está cubierta, no es un fallo.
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

/// Una activa de otra versión que no da la dependencia: el arreglo no la
/// resuelve y no dice «Hecho».
#[tokio::test]
async fn si_la_activa_es_de_otra_version_y_no_da_la_dependencia_falla() {
    let env = env().await;
    montar_modrinth(&env).await;
    let inst = instancia_con_modmenu(&env).await;
    instalar_version_vieja(&env, &inst, false).await;
    let err = aplicar(&env, &inst).await.unwrap_err();
    assert!(matches!(err, Error::InvalidInput(_)), "{err:?}");
}

/// Sobrescribe `fabric-api.jar` con una copia hecha para otra versión de
/// Minecraft: da la dependencia, pero el diagnóstico no la cuenta.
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

/// #328: una copia activa del proyecto para otra versión de Minecraft no
/// carga, así que el diagnóstico sigue pidiendo la dependencia; el arreglo no
/// puede decir «Hecho» sin haber cambiado nada.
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

/// Un jar suelto (que `content.json` no conoce), activo, de la misma mod pero
/// con versión mayor y para otro Minecraft: gana como duplicado y no carga.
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

/// #328, la otra rama: el arreglo instala un archivo nuevo, pero un jar suelto
/// de versión mayor para otro Minecraft le quita el sitio. Tampoco es «Hecho».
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

/// Una desactivada de otra versión no se activa a ciegas: nadie ha
/// comprobado que sirva, y el arreglo falla sin tocar nada.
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
    /// Un `.disabled` en disco que `content.json` no conoce.
    SinProcedencia,
    /// Otra versión (que no da la dependencia), instalada y desactivada.
    DesactivadaDeOtraVersion,
    /// Otra versión (que no da la dependencia), instalada y activa.
    ActivaDeOtraVersion,
    /// La dependencia, activa pero para otra versión de Minecraft (#328).
    ActivaParaOtroMinecraft,
    /// Un jar suelto activo de versión mayor y para otro Minecraft (#328).
    SueltaParaOtroMinecraftMayor,
}

/// Sea cual sea el estado de la dependencia: si el arreglo da Ok, el
/// diagnóstico siguiente ya no lo pide.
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
                        // Los mismos bytes que sirve Modrinth, no un jar nuevo.
                        std::fs::write(mods.join("fabric-api.jar.disabled"), &jar).unwrap();
                    }
                }
                let resultado = aplicar(&env, &inst).await;
                if matches!(escenario, Escenario::SinProcedencia) {
                    // El archivo idéntico se reactiva: no puede ser un fallo.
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
