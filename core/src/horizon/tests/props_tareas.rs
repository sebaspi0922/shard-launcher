//! Contrato del bus con Horizon: todo `task_id` con `Progress` (la descarga de
//! una build y `horizon-prepare`) termina con exactamente un `TaskFinished`,
//! también si falla o si la interfaz cancela.

use proptest::prelude::*;

use super::*;
use crate::events::Event;
use crate::proptest_util::config;
use crate::testutil::{hasta_k_consultas, tareas_bien_cerradas, vaciar};

/// Qué le pasa a lo que se instala o se ejecuta.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Caso {
    Exito,
    /// El archivo que sirve el servidor no es el de la lista firmada.
    HashDistinto,
    /// El hash coincide, pero lo descargado no es un `tar.gz`.
    ArchivoRoto,
    /// `horizon-prepare` sale con error tras dar progreso.
    PrepareFalla,
    /// `horizon-prepare` se queda trabajando: se cancela al verse el primer progreso.
    CancelaEnLaRed,
    /// Se suelta el future tras tantas consultas, caiga donde caiga.
    CancelaTras(usize),
}

/// `horizon-prepare` falso: un aviso de progreso y luego lo que pida `HZ_MODO`.
const PREPARE: &str = r#"#!/bin/sh
echo '{"fraction": 0.5}'
case "$HZ_MODO" in
  falla) echo '{"error": "se rompió"}'; exit 1 ;;
  lento) exec sleep 30 ;;
esac
echo '{"fraction": 1}'
"#;

/// Descarga la última build firmada. Devuelve los eventos y si terminó
/// (`Some(ok)`) o se soltó (`None`).
async fn descarga(caso: Caso) -> (Vec<Event>, Option<bool>) {
    use sha2::Digest;
    let dir = tempfile::tempdir().unwrap();
    let core = core(dir.path(), false).await;
    let buena = fake_archive();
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
    let server = release_server(&servido, firmado.as_deref()).await;
    point_to(&core, &server).await;
    let (_, public) = test_key();
    let mut rx = core.subscribe();
    let claves = [public.as_str()];
    let instalacion = core.install_horizon_build_with("latest", false, &claves);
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

/// Ejecuta `horizon-prepare` con la salida de progreso en JSON.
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
    // Sin esto el test no probaría lo que dice: cada caso acaba como se espera.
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

    /// Descargar e instalar una build, con o sin fallo o cancelación.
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

    /// `horizon-prepare`, con o sin fallo o cancelación.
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
