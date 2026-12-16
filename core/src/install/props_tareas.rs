//! Contrato del bus al instalar una versión (la que hace falta para lanzar):
//! todo `task_id` con `Progress` termina con exactamente un `TaskFinished`,
//! también si la instalación falla o la interfaz la cancela.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use proptest::prelude::*;
use serde_json::json;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

use super::*;
use crate::Options;
use crate::events::Event;
use crate::net::RetryPolicy;
use crate::proptest_util::config;
use crate::secrets::MemoryStore;
use crate::testutil::{hasta_k_consultas, sha1_hex, tareas_bien_cerradas, vaciar};

const CLIENTE: &[u8] = b"jar del cliente";
const LIB_A: &[u8] = b"PK libreria a";
const LIB_B: &[u8] = b"PK libreria b";
const ASSET_A: &[u8] = b"sonido a";
const ASSET_B: &[u8] = b"sonido b";

fn write(path: &Path, data: &[u8]) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, data).unwrap();
}

/// Qué le pasa a la instalación.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Caso {
    /// Todo sale bien.
    Exito,
    /// El servidor da ese error en la segunda librería.
    LibreriaFalla(u16),
    /// Falta un asset y no hay red: falla en la etapa de assets.
    AssetSinRed,
    /// La segunda librería tarda: se cancela al verse el primer progreso.
    CancelaEnLaRed,
    /// Se suelta el future tras tantas consultas, caiga donde caiga.
    CancelaTras(usize),
}

fn caso() -> impl Strategy<Value = Caso> {
    prop_oneof![
        Just(Caso::Exito),
        prop::sample::select(&[404u16, 500, 503][..]).prop_map(Caso::LibreriaFalla),
        Just(Caso::AssetSinRed),
        Just(Caso::CancelaEnLaRed),
        (1usize..40).prop_map(Caso::CancelaTras),
    ]
}

fn verify() -> impl Strategy<Value = Verify> {
    prop_oneof![Just(Verify::Size), Just(Verify::Full)]
}

/// Instala una versión con dos librerías y dos assets, con casi todo ya en
/// disco (así hay progreso antes de que algo falle). Devuelve los eventos y si
/// la instalación llegó a terminar (`Some(ok)`) o se soltó (`None`).
fn instala(caso: Caso, verify: Verify) -> (Vec<Event>, Option<bool>) {
    let dir = tempfile::tempdir().unwrap();
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    rt.block_on(async {
        let server = MockServer::start().await;
        let core = Core::open(Options {
            data_dir: Some(dir.path().to_path_buf()),
            secrets: Some(Arc::new(MemoryStore::default())),
            offline: caso == Caso::AssetSinRed,
            retry: Some(RetryPolicy {
                max_attempts: 1,
                base_delay: Duration::from_millis(1),
                max_delay: Duration::from_millis(2),
            }),
            ..Options::default()
        })
        .await
        .unwrap();
        let paths = core.paths();
        core.http()
            .seed_cache(
                crate::meta::MANIFEST_URL,
                r#"{"latest":{"release":"x","snapshot":"x"},"versions":[]}"#,
            )
            .await;

        let objeto = |datos: &[u8]| {
            let hash = sha1_hex(datos);
            (paths.assets_dir().join("objects").join(&hash[..2]).join(&hash), hash)
        };
        let (ruta_a, hash_a) = objeto(ASSET_A);
        let (ruta_b, hash_b) = objeto(ASSET_B);
        let index = serde_json::to_vec(&json!({ "objects": {
            "a.ogg": { "hash": hash_a, "size": ASSET_A.len() },
            "b.ogg": { "hash": hash_b, "size": ASSET_B.len() },
        } }))
        .unwrap();
        write(&paths.assets_dir().join("indexes/idx.json"), &index);
        write(&ruta_a, ASSET_A);
        if caso != Caso::AssetSinRed {
            write(&ruta_b, ASSET_B);
        }
        write(&paths.versions_dir().join("base/base.jar"), CLIENTE);
        write(&paths.libraries_dir().join("org/t/a/1/a-1.jar"), LIB_A);

        // La segunda librería está en disco salvo en los casos que la piden a la red.
        let (estado, lenta) = match caso {
            Caso::LibreriaFalla(s) => (s, false),
            Caso::CancelaEnLaRed => (200, true),
            _ => (200, false),
        };
        let pide_la_red = matches!(caso, Caso::LibreriaFalla(_) | Caso::CancelaEnLaRed);
        if !pide_la_red {
            write(&paths.libraries_dir().join("org/t/b/1/b-1.jar"), LIB_B);
        }
        let mut resp = ResponseTemplate::new(estado).set_body_bytes(LIB_B);
        if lenta {
            resp = resp.set_delay(Duration::from_secs(30));
        }
        Mock::given(method("GET"))
            .and(path("/b-1.jar"))
            .respond_with(resp)
            .mount(&server)
            .await;

        let sin_red = "http://sin-red.invalid/x";
        let version = json!({
            "id": "base",
            "downloads": { "client": { "url": sin_red, "sha1": sha1_hex(CLIENTE), "size": CLIENTE.len() } },
            "assetIndex": { "id": "idx", "url": sin_red, "sha1": sha1_hex(&index), "size": index.len() },
            "libraries": [
                { "name": "org.t:a:1", "downloads": { "artifact": {
                    "path": "org/t/a/1/a-1.jar", "url": sin_red,
                    "sha1": sha1_hex(LIB_A), "size": LIB_A.len() } } },
                { "name": "org.t:b:1", "downloads": { "artifact": {
                    "path": "org/t/b/1/b-1.jar", "url": format!("{}/b-1.jar", server.uri()),
                    "sha1": sha1_hex(LIB_B), "size": LIB_B.len() } } },
            ],
        });
        write(
            &paths.versions_dir().join("base/base.json"),
            &serde_json::to_vec(&version).unwrap(),
        );

        let mut rx = core.subscribe();
        let mut vigia = core.subscribe();
        let resultado = match caso {
            Caso::CancelaEnLaRed => {
                let primer_progreso = async {
                    while !matches!(vigia.recv().await, Ok(Event::Progress { .. })) {}
                };
                tokio::select! {
                    r = core.install_version("base", verify) => Some(r.is_ok()),
                    () = primer_progreso => None,
                }
            }
            Caso::CancelaTras(k) => hasta_k_consultas(core.install_version("base", verify), k)
                .await
                .map(|r| r.is_ok()),
            _ => Some(core.install_version("base", verify).await.is_ok()),
        };
        (vaciar(&mut rx), resultado)
    })
}

proptest! {
    #![proptest_config(config(24))]

    /// Sea cual sea el fallo (o la cancelación) y el modo de verificar, cada
    /// tarea con progreso queda cerrada una sola vez: con éxito si la
    /// instalación terminó bien y con fallo en cualquier otro caso.
    #[test]
    fn toda_tarea_con_progreso_termina_con_un_task_finished(caso in caso(), verify in verify()) {
        let (eventos, resultado) = instala(caso, verify);
        // Sin esto el test no probaría lo que dice: cada caso acaba como se espera.
        match caso {
            Caso::Exito => prop_assert_eq!(resultado, Some(true)),
            Caso::LibreriaFalla(_) | Caso::AssetSinRed => prop_assert_eq!(resultado, Some(false)),
            Caso::CancelaEnLaRed => prop_assert_eq!(resultado, None),
            Caso::CancelaTras(_) => {}
        }
        let esperado = resultado == Some(true);
        let tareas = tareas_bien_cerradas(&eventos, esperado).map_err(TestCaseError::fail)?;
        // Con casi todo en disco hay progreso desde el primer momento, salvo si se suelta antes.
        if !matches!(caso, Caso::CancelaTras(_)) {
            prop_assert!(!tareas.is_empty(), "sin progreso: {eventos:?}");
        }
    }
}
