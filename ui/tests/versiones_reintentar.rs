//! Un fallo al pedir las versiones (Minecraft o del loader) no deja el
//! selector de Nueva instancia ni el de Cambiar versión atascado: volver a
//! elegir lo mismo (versión, loader o «con snapshots») vuelve a pedirlo, y
//! sea cual sea el orden de las respuestas, al final no queda nada «cargando»
//! ni fallido sin forma de salir.
//!
//! No cubre el botón «Reintentar»: la pantalla no tiene ninguno (Pendiente de
//! Sebas), así que la vía es volver a elegir.

use proptest::prelude::*;
use proptest::test_runner::{Config, RngSeed};
use shard_ui::create_instance::{Load, Picker, Request, Version};
use shard_ui::errors::Failure;

/// Semilla fija y sin persistencia: CI determinista.
fn config(cases: u32) -> Config {
    Config {
        cases,
        rng_seed: RngSeed::Fixed(0x53_4841_5244),
        failure_persistence: None,
        ..Config::default()
    }
}

const LOADERS: [&str; 5] = ["vanilla", "fabric", "quilt", "neoforge", "horizon"];
const MCS: [&str; 3] = ["1.21.5", "1.21.4", "1.20.1"];

fn fallo() -> Failure {
    Failure {
        kind: "network".into(),
        cause: None,
        message: "sin red".into(),
        detail: "network: x".into(),
    }
}

fn lista() -> Vec<Version> {
    MCS.iter().map(|id| Version::new(id, "release")).collect()
}

/// Responde a una petición, con éxito o con fallo.
fn responder(p: &mut Picker, r: &Request, ok: bool) {
    match r {
        Request::Versions { snapshots } => {
            p.set_versions(*snapshots, if ok { Ok(lista()) } else { Err(fallo()) })
        }
        Request::LoaderVersions { loader, mc } => p.set_loader_versions(
            loader,
            mc,
            if ok {
                Ok(vec!["0.16.0".into()])
            } else {
                Err(fallo())
            },
        ),
        // Esta propiedad no elige Bedrock.
        Request::Engines => p.set_engines(if ok { Ok(vec![]) } else { Err(fallo()) }),
    }
}

/// Lo que el usuario puede hacer, más las respuestas en cualquier orden.
#[derive(Debug, Clone)]
enum Op {
    Mc(usize),
    Loader(usize),
    Snapshots(bool),
    /// Vuelve a elegir lo que ya estaba elegido.
    Reelegir,
    /// Responde a la petición `i % pendientes`.
    Responder(usize, bool),
}

fn op() -> impl Strategy<Value = Op> {
    prop_oneof![
        (0..MCS.len()).prop_map(Op::Mc),
        (0..LOADERS.len()).prop_map(Op::Loader),
        any::<bool>().prop_map(Op::Snapshots),
        Just(Op::Reelegir),
        (any::<usize>(), any::<bool>()).prop_map(|(i, ok)| Op::Responder(i, ok)),
    ]
}

fn reelegir(p: &mut Picker) {
    if let Some(mc) = p.mc.clone() {
        p.select_mc(&mc);
    }
    let loader = p.loader.clone();
    p.select_loader(&loader);
    let snapshots = p.snapshots;
    p.set_snapshots(snapshots);
}

#[test]
fn fallo_y_volver_a_elegir_pide_otra_vez() {
    let mut p = Picker::new(Some("1.21.5".into()), "fabric", None);
    assert_eq!(p.requests().len(), 2);
    p.set_versions(false, Err(fallo()));
    p.set_loader_versions("fabric", "1.21.5", Err(fallo()));
    assert!(
        p.requests().is_empty(),
        "sin acción del usuario no se insiste"
    );
    p.select_mc("1.21.5");
    assert_eq!(
        p.requests(),
        [
            Request::Versions { snapshots: false },
            Request::LoaderVersions {
                loader: "fabric".into(),
                mc: "1.21.5".into()
            }
        ]
    );
    assert!(p.requests().is_empty(), "ya está pidiéndose");
}

/// «Con snapshots» es la vía de `on_snapshots`: cambiar el interruptor y
/// volver, con la lista fallida, la pide otra vez sin tocar versión ni loader.
#[test]
fn fallo_y_volver_a_cambiar_snapshots_pide_otra_vez() {
    let mut p = Picker::new(None, "vanilla", None);
    p.set_snapshots(true);
    p.requests();
    p.set_versions(true, Err(fallo()));
    assert!(
        p.requests().is_empty(),
        "sin acción del usuario no se insiste"
    );
    p.set_snapshots(false);
    p.set_snapshots(true);
    assert_eq!(p.requests(), [Request::Versions { snapshots: true }]);
}

proptest! {
    #![proptest_config(config(200))]

    #[test]
    fn nada_queda_atascado(ops in proptest::collection::vec(op(), 0..40)) {
        let mut p = Picker::new(None, "vanilla", None);
        let mut pendientes: Vec<Request> = p.requests();
        for o in ops {
            match o {
                Op::Mc(i) => p.select_mc(MCS[i]),
                Op::Loader(i) => p.select_loader(LOADERS[i]),
                Op::Snapshots(v) => p.set_snapshots(v),
                Op::Reelegir => reelegir(&mut p),
                Op::Responder(i, ok) => {
                    if !pendientes.is_empty() {
                        let r = pendientes.remove(i % pendientes.len());
                        responder(&mut p, &r, ok);
                    }
                }
            }
            pendientes.extend(p.requests());
        }
        // Termina: unas rondas en que fallan todas y el usuario reintenta, y
        // otras en que todo llega bien.
        for ronda in 0..6 {
            for r in std::mem::take(&mut pendientes) {
                responder(&mut p, &r, ronda >= 3);
            }
            reelegir(&mut p);
            pendientes.extend(p.requests());
        }
        prop_assert!(pendientes.is_empty());
        prop_assert!(matches!(p.versions(), Some(Load::Ready(_))), "lista de versiones: {:?}", p.versions());
        if p.loader != "vanilla" && (p.loader == "horizon" || p.mc.is_some()) {
            prop_assert!(matches!(p.loader_versions(), Some(Load::Ready(_))), "loader: {:?}", p.loader_versions());
        }
    }
}
