//! Contrato del bus al instalar un modpack: todo `task_id` con `Progress`
//! termina con exactamente un `TaskFinished`, también si falla una descarga,
//! si fallan los overrides o si la interfaz cancela.

use std::time::Duration;

use proptest::prelude::*;

use super::*;
use crate::proptest_util::config;
use crate::testutil::{hasta_k_consultas, tareas_bien_cerradas, vaciar};

/// Qué le pasa a la instalación del modpack.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Caso {
    Exito,
    /// El servidor da ese error en el segundo archivo del pack.
    ArchivoFalla(u16),
    /// Los overrides traen un archivo donde ya hay una carpeta (`mods`).
    OverridesFallan,
    /// El segundo archivo tarda: se cancela al verse el primer progreso.
    CancelaEnLaRed,
    /// Se suelta el future tras tantas consultas, caiga donde caiga.
    CancelaTras(usize),
    /// Dropped right after its task closes: the pack is already installed and only the
    /// cleanup of the cached pack is left, so the task rightly closes with ok=true.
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

/// Instala un pack de dos archivos. Devuelve los eventos, si la instalación
/// llegó a terminar (`Some(ok)`) o se soltó (`None`), and whether an instance with both
/// files and its content index was left on disk.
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
        let mut completa = false;
        for i in env.core.list_instances().await.unwrap() {
            let mods = env.core.instance_game_dir(&i.id).unwrap().join("mods");
            let index = load_index(&env.content.index_path(&i.id).unwrap()).await;
            completa |= mods.join("uno.jar").is_file()
                && mods.join("dos.jar").is_file()
                && index.is_ok_and(|x| x.files.len() == 2);
        }
        (vaciar(&mut rx), resultado, completa)
    })
}

/// Runs one case and checks that every task with progress closes exactly once: with
/// ok=true if the pack ended up installed, with ok=false otherwise.
fn comprobar(caso: Caso) -> Result<(), TestCaseError> {
    let (eventos, resultado, completa) = instala(caso);
    // Sin esto el test no probaría lo que dice: cada caso acaba como se espera.
    match caso {
        Caso::Exito => prop_assert_eq!(resultado, Some(true)),
        Caso::ArchivoFalla(_) | Caso::OverridesFallan => prop_assert_eq!(resultado, Some(false)),
        Caso::CancelaEnLaRed => prop_assert_eq!(resultado, None),
        Caso::CancelaAlCerrar => prop_assert_eq!((resultado, completa), (None, true)),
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

    /// Sea cual sea el fallo (o la cancelación), cada tarea con progreso queda
    /// cerrada una sola vez: con éxito si el pack se instaló y con fallo en
    /// cualquier otro caso.
    #[test]
    fn toda_tarea_del_modpack_termina_con_un_task_finished(caso in caso()) {
        comprobar(caso)?;
    }
}

/// The CI counterexample (`CancelaTras(14)` in run 50494375313), made deterministic: a cancel
/// that arrives after the pack is installed leaves its task closed with ok=true.
#[test]
fn a_cancel_after_the_pack_is_installed_keeps_its_task_ok() {
    comprobar(Caso::CancelaAlCerrar).unwrap();
}
