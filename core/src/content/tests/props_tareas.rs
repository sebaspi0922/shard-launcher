//! Bus contract when installing a modpack: every `task_id` with `Progress` ends with exactly
//! one `TaskFinished`, also if a download fails, if the overrides fail or if the interface
//! cancels.

use std::time::Duration;

use proptest::prelude::*;

use super::*;
use crate::proptest_util::config;
use crate::testutil::{hasta_k_consultas, tareas_bien_cerradas, vaciar};

/// What happens to the modpack install.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Caso {
    Exito,
    /// The server gives that error on the pack's second file.
    ArchivoFalla(u16),
    /// The overrides bring a file where there is already a folder (`mods`).
    OverridesFallan,
    /// The second file is slow: it is cancelled when the first progress is seen.
    CancelaEnLaRed,
    /// The future is dropped after that many polls, wherever it lands.
    CancelaTras(usize),
    /// Dropped right after its task closes: the pack is already installed and only the
    /// cleanup of the cached pack is left, so the task rightly closes with ok=true. That
    /// cleanup goes through the blocking pool and sometimes ends without yielding: then
    /// the install returns in the same poll and there is nothing left to drop.
    CancelaAlCerrar,
}

fn caso() -> impl Strategy<Value = Caso> {
    prop_oneof![
        Just(Caso::Exito),
        prop::sample::select(&[404u16, 500, 503][..]).prop_map(Caso::ArchivoFalla),
        Just(Caso::OverridesFallan),
        Just(Caso::CancelaEnLaRed),
        (1usize..60).prop_map(Caso::CancelaTras),
        Just(Caso::CancelaAlCerrar),
    ]
}

/// Whether a task with `Progress` is still without its `TaskFinished`.
fn tareas_abiertas(eventos: &[Event]) -> bool {
    eventos.iter().any(|e| {
        matches!(e, Event::Progress { task_id, .. }
            if !eventos.iter().any(|f| matches!(f, Event::TaskFinished { task_id: id, .. } if id == task_id)))
    })
}

/// Installs a two-file pack. Returns the events, whether the install finished (`Some(ok)`) or
/// was dropped (`None`), and whether an instance with both files and its content index was left
/// on disk.
fn instala(caso: Caso) -> (Vec<Event>, Option<bool>, bool) {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    rt.block_on(async {
        let env = env().await;
        let (uno, dos) = (b"mod uno".as_slice(), b"mod dos".as_slice());
        mount_file(&env.server, "uno.jar", uno).await;
        let (estado, tarda) = match caso {
            Caso::ArchivoFalla(s) => (s, Some(Duration::from_millis(150))),
            Caso::CancelaEnLaRed => (200, Some(Duration::from_secs(30))),
            _ => (200, None),
        };
        let mut resp = ResponseTemplate::new(estado).set_body_bytes(dos.to_vec());
        if let Some(t) = tarda {
            resp = resp.set_delay(t);
        }
        Mock::given(method("GET"))
            .and(path("/files/dos.jar"))
            .respond_with(resp)
            .mount(&env.server)
            .await;
        let base = format!("{}/files", env.server.uri());
        let index = mr_index(vec![
            mr_file("mods/uno.jar", &format!("{base}/uno.jar"), uno, None),
            mr_file("mods/dos.jar", &format!("{base}/dos.jar"), dos, None),
        ]);
        let mut entradas: Vec<(&str, &[u8])> = vec![
            ("modrinth.index.json", &index),
            ("overrides/config/a.txt", b"base"),
        ];
        if caso == Caso::OverridesFallan {
            entradas.push(("overrides/mods", b"no soy una carpeta"));
        }
        let url = serve_pack(&env, "pack.mrpack", build_zip(&entradas)).await;

        let mut rx = env.core.subscribe();
        let mut vigia = env.core.subscribe();
        let resultado = match caso {
            Caso::CancelaEnLaRed => {
                let primer_progreso =
                    async { while !matches!(vigia.recv().await, Ok(Event::Progress { .. })) {} };
                tokio::select! {
                    r = env.content.install_modpack(&url, None) => Some(r.is_ok()),
                    () = primer_progreso => None,
                }
            }
            Caso::CancelaTras(k) => hasta_k_consultas(env.content.install_modpack(&url, None), k)
                .await
                .map(|r| r.is_ok()),
            Caso::CancelaAlCerrar => {
                // `biased`: the watcher is polled first, so the install is dropped at its
                // first await after TaskFinished instead of being allowed to return.
                let cerrada = async {
                    while !matches!(vigia.recv().await, Ok(Event::TaskFinished { .. })) {}
                };
                tokio::select! {
                    biased;
                    () = cerrada => None,
                    r = env.content.install_modpack(&url, None) => Some(r.is_ok()),
                }
            }
            _ => Some(env.content.install_modpack(&url, None).await.is_ok()),
        };
        // Dropped while its folder was being placed, the install goes on in its own task: wait
        // for it to close before looking at the disk.
        let mut eventos = vaciar(&mut rx);
        if resultado.is_none() {
            let cierre = async {
                while tareas_abiertas(&eventos) {
                    eventos.push(rx.recv().await.unwrap());
                }
            };
            let _ = tokio::time::timeout(Duration::from_secs(10), cierre).await;
        }
        let mut completa = false;
        for i in env.core.list_instances().await.unwrap() {
            let mods = env.core.instance_game_dir(&i.id).unwrap().join("mods");
            let index = load_index(&env.content.index_path(&i.id).unwrap()).await;
            completa |= mods.join("uno.jar").is_file()
                && mods.join("dos.jar").is_file()
                && index.is_ok_and(|x| x.files.len() == 2);
        }
        eventos.extend(vaciar(&mut rx));
        (eventos, resultado, completa)
    })
}

/// Runs one case and checks that every task with progress closes exactly once: with
/// ok=true if the pack ended up installed, with ok=false otherwise.
fn comprobar(caso: Caso) -> Result<(), TestCaseError> {
    let (eventos, resultado, completa) = instala(caso);
    // Without this the test would not prove what it says: each case ends as expected.
    match caso {
        Caso::Exito => prop_assert_eq!(resultado, Some(true)),
        Caso::ArchivoFalla(_) | Caso::OverridesFallan => prop_assert_eq!(resultado, Some(false)),
        Caso::CancelaEnLaRed => prop_assert_eq!(resultado, None),
        Caso::CancelaAlCerrar => {
            prop_assert!(completa, "{resultado:?}");
            prop_assert_ne!(resultado, Some(false));
        }
        Caso::CancelaTras(_) => {}
    }
    // A finished install closes its task with ok=true even when the caller drops it
    // afterwards (a late cancel); anything that did not finish closes with ok=false.
    let terminada = match resultado {
        Some(ok) => ok,
        None => completa,
    };
    let tareas = tareas_bien_cerradas(&eventos, terminada).map_err(TestCaseError::fail)?;
    if !matches!(caso, Caso::CancelaTras(_)) {
        prop_assert!(!tareas.is_empty(), "sin progreso: {eventos:?}");
    }
    Ok(())
}

proptest! {
    #![proptest_config(config(24))]

    /// Whatever the failure (or the cancellation), each task with progress is closed exactly once:
    /// with success if the pack was installed and with failure in any other case.
    #[test]
    fn toda_tarea_del_modpack_termina_con_un_task_finished(caso in caso()) {
        comprobar(caso)?;
    }
}

/// The CI counterexample (`CancelaTras(14)` in run 50494375313), without depending on the poll
/// count: a cancel that arrives after the pack is installed leaves its task closed with ok=true.
/// When the cleanup after the task ends without yielding, the install simply finishes (run
/// 50699132331): the task is closed with ok=true all the same.
#[test]
fn a_cancel_after_the_pack_is_installed_keeps_its_task_ok() {
    comprobar(Caso::CancelaAlCerrar).unwrap();
}
