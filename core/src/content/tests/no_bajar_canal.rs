//! "Actualizar" (Update) does not offer a channel less stable than the installed one:
//! a new beta or alpha does not replace a release (release > beta > alpha).

use super::*;

const VIEJO: &[u8] = b"viejo";

/// A version of `A` with its channel and date; `datos` decides the file and its SHA-1.
fn version(env: &Env, id: &str, canal: &str, fecha: &str, datos: &[u8]) -> Value {
    let archivo = format!("{id}.jar");
    let mut v = Ver::new(id, "A", &archivo, datos);
    v.date = fecha;
    v.number = id;
    let mut j = v.json(&env.server);
    j["version_type"] = json!(canal);
    j
}

/// Installs `A` v1 (given channel, date 2024-06-01) and simulates that Modrinth
/// gives `ultima` as the "latest" and that the project has `todas`.
async fn escenario(env: &Env, canal: &str, ultima: Value, todas: Vec<Value>) -> Instance {
    let inst = instance(env, "1.21.1", LoaderKind::Fabric).await;
    let instalada = version(env, "v1", canal, "2024-06-01T00:00:00Z", VIEJO);
    mount_project(&env.server, "A", "mod").await;
    let mut lista = todas;
    lista.push(instalada.clone());
    mount_versions(&env.server, "A", lista).await;
    Mock::given(method("GET"))
        .and(path("/v2/version/v1"))
        .respond_with(ResponseTemplate::new(200).set_body_json(&instalada))
        .mount(&env.server)
        .await;
    mount_file(&env.server, "v1.jar", VIEJO).await;
    env.content
        .install(&inst.id, Source::Modrinth, "A", Some("v1"), None)
        .await
        .unwrap();
    let hash = sha1_hex(VIEJO);
    for (ruta, cuerpo) in [
        ("/v2/version_files", instalada),
        ("/v2/version_files/update", ultima),
    ] {
        Mock::given(method("POST"))
            .and(path(ruta))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({ hash.clone(): cuerpo })))
            .mount(&env.server)
            .await;
    }
    inst
}

async fn ofrecidas(env: &Env, inst: &Instance) -> Vec<String> {
    env.content
        .check_updates(&inst.id)
        .await
        .unwrap()
        .into_iter()
        .map(|u| u.latest.version_number)
        .collect()
}

#[tokio::test]
async fn una_beta_nueva_no_sustituye_a_una_release() {
    let env = env().await;
    let beta = version(&env, "v3", "beta", "2024-08-01T00:00:00Z", b"beta");
    let release = version(&env, "v2", "release", "2024-07-01T00:00:00Z", b"release");
    let inst = escenario(&env, "release", beta.clone(), vec![beta, release]).await;
    // The newest release is offered, not the beta.
    assert_eq!(ofrecidas(&env, &inst).await, ["v2"]);
}

#[tokio::test]
async fn sin_release_nueva_no_se_ofrece_nada() {
    let env = env().await;
    let alpha = version(&env, "v4", "alpha", "2024-09-01T00:00:00Z", b"alpha");
    let beta = version(&env, "v3", "beta", "2024-08-01T00:00:00Z", b"beta");
    // The only release is older than the installed one.
    let vieja = version(&env, "v0", "release", "2024-01-01T00:00:00Z", b"vieja");
    let inst = escenario(&env, "release", alpha.clone(), vec![alpha, beta, vieja]).await;
    assert!(ofrecidas(&env, &inst).await.is_empty());
}

#[tokio::test]
async fn desde_una_beta_se_ofrece_beta_pero_no_alpha() {
    let env = env().await;
    let alpha = version(&env, "v4", "alpha", "2024-09-01T00:00:00Z", b"alpha");
    let beta = version(&env, "v3", "beta", "2024-08-01T00:00:00Z", b"beta");
    let inst = escenario(&env, "beta", alpha.clone(), vec![alpha, beta]).await;
    assert_eq!(ofrecidas(&env, &inst).await, ["v3"]);
}

#[tokio::test]
async fn una_release_nueva_se_ofrece_tal_cual() {
    let env = env().await;
    let release = version(&env, "v2", "release", "2024-07-01T00:00:00Z", b"release");
    let inst = escenario(&env, "beta", release.clone(), vec![release]).await;
    assert_eq!(ofrecidas(&env, &inst).await, ["v2"]);
}

// ---- Properties of the choice ----

mod props {
    use proptest::prelude::*;
    use proptest::test_runner::TestRunner;

    use crate::content::elegir_actualizacion;
    use crate::content::types::{ContentVersion, ReleaseType, Source};
    use crate::proptest_util::config;

    fn canal() -> impl Strategy<Value = ReleaseType> {
        prop_oneof![
            Just(ReleaseType::Release),
            Just(ReleaseType::Beta),
            Just(ReleaseType::Alpha)
        ]
    }

    /// Version with a unique id by position and a date between 2024-01 and 2024-12.
    fn version(id: String, release: ReleaseType, mes: u8) -> ContentVersion {
        ContentVersion {
            source: Source::Modrinth,
            id,
            project_id: "A".into(),
            name: String::new(),
            version_number: String::new(),
            mc_versions: vec![],
            loaders: vec![],
            release,
            date_published: format!("2024-{mes:02}-01T00:00:00Z"),
            files: vec![],
            dependencies: vec![],
        }
    }

    fn lista() -> impl Strategy<Value = Vec<(ReleaseType, u8)>> {
        prop::collection::vec((canal(), 1u8..=12), 0..8)
    }

    #[test]
    fn nunca_se_baja_de_canal_y_si_hay_release_mas_nueva_se_ofrece() {
        let mut runner = TestRunner::new(config(200));
        runner
            .run(
                &(canal(), 1u8..=12, lista()),
                |(canal_inst, mes_inst, resto)| {
                    let instalada = version("inst".into(), canal_inst, mes_inst);
                    let todas: Vec<ContentVersion> = resto
                        .iter()
                        .enumerate()
                        .map(|(i, (c, m))| version(format!("v{i}"), *c, *m))
                        .collect();
                    // Modrinth gives the newest as the latest, whatever the channel.
                    let Some(ultima) = todas
                        .iter()
                        .max_by(|a, b| a.date_published.cmp(&b.date_published))
                        .cloned()
                    else {
                        return Ok(());
                    };
                    let ofrecida = elegir_actualizacion(&instalada, true, ultima, todas.clone());
                    if let Some(v) = &ofrecida {
                        prop_assert!(v.release.rank() >= instalada.release.rank());
                    }
                    // If there is an equally stable and newer version, one is offered (Modrinth's
                    // latest or the one chosen from the list).
                    let hay_mejor = todas.iter().any(|v| {
                        v.release.rank() >= instalada.release.rank()
                            && v.date_published > instalada.date_published
                    });
                    if hay_mejor {
                        prop_assert!(ofrecida.is_some());
                    }
                    Ok(())
                },
            )
            .unwrap();
    }
}
