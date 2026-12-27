//! Bus contract when installing a version (the one needed to launch): every `task_id` with
//! `Progress` ends with exactly one `TaskFinished`, also if the install fails or the
//! interface cancels it.

use std::path::Path;
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;

use proptest::prelude::*;
use serde_json::json;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, Request, ResponseTemplate};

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

/// What happens to the install.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Caso {
    /// Everything goes well.
    Exito,
    /// The server gives that error on the second library, once there has been progress.
    LibreriaFalla(u16),
    /// An asset is missing and there is no network: it fails in the assets stage.
    AssetSinRed,
    /// The second library is slow: it is cancelled when the first progress is seen.
    CancelaEnLaRed,
    /// The future is dropped after so many polls, wherever that falls.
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

/// Installs a version with two libraries and two assets, with almost everything already on
/// disk (so there is progress before anything fails). Returns the events and whether the
/// install finished (`Some(ok)`) or was dropped (`None`).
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

        // The second library is on disk except in the cases that request it from the network.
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
        // With `Verify::Full` what is on disk is hashed while the library is requested: an early
        // error would cut the install before its first progress. The limit is only for an install
        // that never reports any: the test then fails instead of hanging.
        let (progress_seen, wait_progress) = mpsc::channel();
        let wait_progress = Mutex::new(Some(wait_progress));
        Mock::given(method("GET"))
            .and(path("/b-1.jar"))
            .respond_with(move |_: &Request| {
                if matches!(caso, Caso::LibreriaFalla(_))
                    && let Some(seen) = wait_progress.lock().unwrap().take()
                {
                    let _ = seen.recv_timeout(Duration::from_secs(30));
                }
                resp.clone()
            })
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
        let primer_progreso = async move {
            while !matches!(vigia.recv().await, Ok(Event::Progress { .. })) {}
        };
        let resultado = match caso {
            Caso::CancelaEnLaRed => tokio::select! {
                r = core.install_version("base", verify) => Some(r.is_ok()),
                () = primer_progreso => None,
            },
            Caso::LibreriaFalla(_) => {
                tokio::spawn(async move {
                    primer_progreso.await;
                    let _ = progress_seen.send(());
                });
                Some(core.install_version("base", verify).await.is_ok())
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

    /// Whatever the failure (or cancellation) and the verification mode, each task with
    /// progress is closed exactly once: with success if the install finished well and with
    /// failure in any other case.
    #[test]
    fn toda_tarea_con_progreso_termina_con_un_task_finished(caso in caso(), verify in verify()) {
        let (eventos, resultado) = instala(caso, verify);
        // Without this the test would not prove what it says: each case ends as expected.
        match caso {
            Caso::Exito => prop_assert_eq!(resultado, Some(true)),
            Caso::LibreriaFalla(_) | Caso::AssetSinRed => prop_assert_eq!(resultado, Some(false)),
            Caso::CancelaEnLaRed => prop_assert_eq!(resultado, None),
            Caso::CancelaTras(_) => {}
        }
        let esperado = resultado == Some(true);
        let tareas = tareas_bien_cerradas(&eventos, esperado).map_err(TestCaseError::fail)?;
        // With almost everything on disk there is progress from the first moment, unless it is
        // dropped earlier.
        if !matches!(caso, Caso::CancelaTras(_)) {
            prop_assert!(!tareas.is_empty(), "sin progreso: {eventos:?}");
        }
    }
}
