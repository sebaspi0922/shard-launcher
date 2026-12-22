//! Bus contract with Horizon: every `task_id` with `Progress` (the download of a build
//! and `horizon-prepare`) ends with exactly one `TaskFinished`, also if it fails or if the
//! interface cancels.

use proptest::prelude::*;

use super::*;
use crate::events::Event;
use crate::proptest_util::config;
use crate::testutil::{hasta_k_consultas, tareas_bien_cerradas, vaciar};

/// What happens to what is installed or run.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Caso {
    Exito,
    /// The file the server serves is not the one in the signed list.
    HashDistinto,
    /// The hash matches, but what was downloaded is not a `tar.gz`.
    ArchivoRoto,
    /// `horizon-prepare` exits with an error after reporting progress.
    PrepareFalla,
    /// `horizon-prepare` keeps working: it is cancelled when the first progress is seen.
    CancelaEnLaRed,
    /// The future is dropped after so many polls, wherever that falls.
    CancelaTras(usize),
}

/// Fake `horizon-prepare`: a progress notice and then whatever `HZ_MODO` asks for.
const PREPARE: &str = r#"#!/bin/sh
echo '{"fraction": 0.5}'
case "$HZ_MODO" in
  falla) echo '{"error": "se rompió"}'; exit 1 ;;
  lento) exec sleep 30 ;;
esac
echo '{"fraction": 1}'
"#;

/// Downloads the latest signed build. Returns the events and whether it finished
/// (`Some(ok)`) or was dropped (`None`).
async fn descarga(caso: Caso) -> (Vec<Event>, Option<bool>) {
    use sha2::Digest;
    let dir = tempfile::tempdir().unwrap();
    let core = core(dir.path(), false).await;
    let buena = fake_archive(ARCHIVE);
    let (servido, firmado) = match caso {
        Caso::HashDistinto => {
            let mut mala = buena.clone();
            mala.extend_from_slice(b"basura");
            let firmado = format!("{}  {ARCHIVE}\n", hex::encode(sha2::Sha256::digest(&buena)));
            (mala, Some(firmado))
        }
        Caso::ArchivoRoto => (b"esto no es un tar.gz".repeat(50), None),
        _ => (buena, None),
    };
    let server = release_server(ARCHIVE, &servido, firmado.as_deref()).await;
    point_to(&core, &server).await;
    let (_, public) = test_key();
    let mut rx = core.subscribe();
    let claves = [public.as_str()];
    let instalacion = core.install_horizon_build_with("latest", false, Some(ARCHIVE), &claves);
    let resultado = match caso {
        Caso::CancelaTras(k) => hasta_k_consultas(instalacion, k).await.map(|r| r.is_ok()),
        _ => {
            let r = instalacion.await;
            // CI saw `Exito` fail once without saying why: if it happens again, this says it.
            if caso == Caso::Exito
                && let Err(e) = &r
            {
                eprintln!("the install failed: {e:?}");
            }
            Some(r.is_ok())
        }
    };
    (vaciar(&mut rx), resultado)
}

/// Runs `horizon-prepare` with the progress output in JSON.
async fn prepara(caso: Caso) -> (Vec<Event>, Option<bool>) {
    let dir = tempfile::tempdir().unwrap();
    let core = core(dir.path(), true).await;
    let build = dir.path().join("b");
    std::fs::create_dir_all(&build).unwrap();
    write_exe(&build.join("horizon-prepare"), PREPARE);
    let modo = match caso {
        Caso::PrepareFalla => "falla",
        Caso::CancelaEnLaRed => "lento",
        _ => "",
    };
    let mut cmd = Command::new(build.join("horizon-prepare"));
    cmd.arg("--prepare").env("HZ_MODO", modo);
    let mut rx = core.subscribe();
    let mut vigia = core.subscribe();
    let resultado = match caso {
        Caso::CancelaEnLaRed => {
            let primer_progreso =
                async { while !matches!(vigia.recv().await, Ok(Event::Progress { .. })) {} };
            tokio::select! {
                r = core.run_prepare(cmd, &build, true) => Some(r.is_ok()),
                () = primer_progreso => None,
            }
        }
        Caso::CancelaTras(k) => hasta_k_consultas(core.run_prepare(cmd, &build, true), k)
            .await
            .map(|r| r.is_ok()),
        _ => Some(core.run_prepare(cmd, &build, true).await.is_ok()),
    };
    (vaciar(&mut rx), resultado)
}

fn comprobar(caso: Caso, eventos: &[Event], resultado: Option<bool>) -> Result<(), TestCaseError> {
    // Without this the test would not prove what it says: each case ends as expected.
    match caso {
        Caso::Exito => prop_assert_eq!(resultado, Some(true)),
        Caso::HashDistinto | Caso::ArchivoRoto | Caso::PrepareFalla => {
            prop_assert_eq!(resultado, Some(false))
        }
        Caso::CancelaEnLaRed => prop_assert_eq!(resultado, None),
        Caso::CancelaTras(_) => {}
    }
    let tareas =
        tareas_bien_cerradas(eventos, resultado == Some(true)).map_err(TestCaseError::fail)?;
    if !matches!(caso, Caso::CancelaTras(_)) {
        prop_assert!(!tareas.is_empty(), "sin progreso: {eventos:?}");
    }
    Ok(())
}

proptest! {
    #![proptest_config(config(24))]

    /// Downloading and installing a build, with or without failure or cancellation.
    #[test]
    fn toda_tarea_de_la_descarga_termina_con_un_task_finished(
        caso in prop_oneof![
            Just(Caso::Exito), Just(Caso::HashDistinto), Just(Caso::ArchivoRoto),
            (1usize..60).prop_map(Caso::CancelaTras),
        ]
    ) {
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        let (eventos, resultado) = rt.block_on(descarga(caso));
        comprobar(caso, &eventos, resultado)?;
    }

    /// `horizon-prepare`, with or without failure or cancellation.
    #[test]
    fn toda_tarea_de_horizon_prepare_termina_con_un_task_finished(
        caso in prop_oneof![
            Just(Caso::Exito), Just(Caso::PrepareFalla), Just(Caso::CancelaEnLaRed),
            (1usize..60).prop_map(Caso::CancelaTras),
        ]
    ) {
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        let (eventos, resultado) = rt.block_on(prepara(caso));
        comprobar(caso, &eventos, resultado)?;
    }
}
