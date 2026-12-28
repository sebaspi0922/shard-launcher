//! Cancelling the install of an update (dropping the future, which is what the
//! interface does) at any point, not just one: without `.update` or `.part` on disk,
//! the installed AppImage intact (or already new if it had time to finish) and exactly
//! one `TaskFinished`, also on the normal path and when the install fails on its own.
//!
//! The fixture signatures are for `linux-x86_64-appimage`, as in the other install
//! tests.
#![cfg(all(target_os = "linux", target_arch = "x86_64"))]

use std::future::Future;
use std::pin::pin;
use std::task::Poll;

use proptest::prelude::*;
use sha2::Digest;
use wiremock::matchers::{method, path as url_path};
use wiremock::{Mock, MockServer, ResponseTemplate};

use super::*;
use crate::Options;
use crate::proptest_util::config;

const VIEJA: &str = "versión vieja";

fn fixture(name: &str) -> Vec<u8> {
    std::fs::read(format!(
        "{}/tests/fixtures/update/{name}",
        env!("CARGO_MANIFEST_DIR")
    ))
    .unwrap()
}

fn clave() -> String {
    String::from_utf8(fixture("test.pub"))
        .unwrap()
        .trim()
        .to_owned()
}

/// What the server serves and how the install ends if nobody cancels it.
#[derive(Debug, Clone, Copy)]
enum Caso {
    /// The signed AppImage: it is installed.
    Firmado,
    /// A large file (several chunks and progress notices) with its good SHA-256 but without
    /// a signature to validate it: verification stops it.
    SinFirma,
}

impl Caso {
    fn cuerpo(self) -> Vec<u8> {
        match self {
            Caso::Firmado => fixture("payload.AppImage"),
            Caso::SinFirma => (0..400 * 1024).map(|i| (i % 251) as u8).collect(),
        }
    }

    fn instala(self) -> bool {
        matches!(self, Caso::Firmado)
    }
}

fn caso() -> impl Strategy<Value = Caso> {
    prop_oneof![Just(Caso::Firmado), Just(Caso::SinFirma)]
}

/// What was seen when an install finished (or was cancelled).
struct Resultado {
    /// `None` if the future was dropped before it finished.
    salida: Option<Result<PathBuf>>,
    /// Polls it took to finish or until it was dropped.
    sondeos: u32,
    cierres: Vec<(u64, bool)>,
    restos: Vec<String>,
    contenido: Vec<u8>,
}

/// Polls the future and drops it on reaching poll `n` if it has not finished. Each poll
/// is a different point where it stays waiting (a real `.await`: network, disk,
/// blocking thread).
async fn soltar_en<F: Future>(fut: F, n: u32) -> (Option<F::Output>, u32) {
    let mut fut = pin!(fut);
    let mut sondeos = 0;
    std::future::poll_fn(|cx| {
        sondeos += 1;
        match fut.as_mut().poll(cx) {
            Poll::Ready(v) => Poll::Ready((Some(v), sondeos)),
            Poll::Pending if sondeos >= n => Poll::Ready((None, sondeos)),
            Poll::Pending => Poll::Pending,
        }
    })
    .await
}

/// An installed AppImage and the server with its update.
struct Banco {
    _server: MockServer,
    _tmp: tempfile::TempDir,
    core: Core,
    carpeta: PathBuf,
    app: PathBuf,
    info: UpdateInfo,
}

impl Banco {
    /// What is in the folder of the AppImage besides it.
    fn restos(&self) -> Vec<String> {
        let mut restos: Vec<String> = std::fs::read_dir(&self.carpeta)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|n| n != "Shard.AppImage")
            .collect();
        restos.sort();
        restos
    }
}

async fn preparar(caso: Caso) -> Banco {
    let cuerpo = caso.cuerpo();
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(url_path("/Shard.AppImage"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(cuerpo.clone()))
        .mount(&server)
        .await;
    let tmp = tempfile::tempdir().unwrap();
    let core = Core::open(Options {
        data_dir: Some(tmp.path().join("datos")),
        secrets: Some(std::sync::Arc::new(crate::secrets::MemoryStore::default())),
        ..Options::default()
    })
    .await
    .unwrap();
    let carpeta = tmp.path().join("app");
    std::fs::create_dir(&carpeta).unwrap();
    let app = carpeta.join("Shard.AppImage");
    std::fs::write(&app, VIEJA).unwrap();
    let info = UpdateInfo {
        version: "0.2.0".into(),
        current: "0.1.0.r5".into(),
        pub_date: None,
        notes: None,
        notes_url: None,
        package: Package::AppImage { path: app.clone() },
        artifact: Some(Artifact {
            url: format!("{}/Shard.AppImage", server.uri()),
            size: cuerpo.len() as u64,
            sha256: hex::encode(sha2::Sha256::digest(&cuerpo)),
            signature: String::from_utf8(fixture("payload.minisig")).unwrap(),
        }),
    };
    Banco {
        _server: server,
        _tmp: tmp,
        core,
        carpeta,
        app,
        info,
    }
}

async fn instalar(caso: Caso, soltar_en_sondeo: u32) -> Resultado {
    let banco = preparar(caso).await;
    let mut eventos = banco.core.subscribe();
    let clave = clave();
    let propia = Version::parse("0.0.0").unwrap();

    let (salida, sondeos) = soltar_en(
        banco
            .core
            .install_update_with_key(&banco.info, &clave, propia),
        soltar_en_sondeo,
    )
    .await;

    let mut cierres = Vec::new();
    while let Ok(ev) = eventos.try_recv() {
        if let Event::TaskFinished { task_id, ok, .. } = ev {
            cierres.push((task_id, ok));
        }
    }
    Resultado {
        salida,
        sondeos,
        cierres,
        restos: banco.restos(),
        contenido: std::fs::read(&banco.app).unwrap(),
    }
}

fn en_runtime<T>(fut: impl Future<Output = T>) -> T {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(fut)
}

/// The highest cancellation point the property generates. A real install takes about a dozen
/// polls, more on a loaded machine (22 once on a CI runner), so there is room above that.
const MAX_SONDEOS: u32 = 32;

proptest! {
    #![proptest_config(config(48))]

    /// Dropping the future after `n` polls, whatever `n`: neither `.update` nor `.part`,
    /// the AppImage from before (or the new one if it finished) and a single
    /// `TaskFinished`, which says it failed unless it installed.
    #[test]
    fn cancelar_en_cualquier_punto_no_deja_restos(caso in caso(), n in 1u32..=MAX_SONDEOS) {
        let r = en_runtime(instalar(caso, n));
        prop_assert!(r.restos.is_empty(), "restos: {:?} (sondeo {})", r.restos, r.sondeos);
        prop_assert_eq!(r.cierres.len(), 1, "cierres: {:?} (sondeo {})", r.cierres, r.sondeos);
        let instalado = matches!(r.salida, Some(Ok(_)));
        prop_assert_eq!(r.cierres[0].1, instalado, "{:?}", r.cierres);
        if instalado {
            prop_assert!(caso.instala());
            prop_assert_eq!(r.contenido, caso.cuerpo());
        } else {
            prop_assert_eq!(r.contenido, VIEJA.as_bytes());
        }
        if !caso.instala() {
            // Without a signature, it is never installed: if it finished, it was with a rejection.
            if let Some(salida) = &r.salida {
                prop_assert!(matches!(salida, Err(Error::UpdateRejected(_))), "{salida:?}");
            }
        }
    }
}

// The cancellation points that the property generates (1 to `MAX_SONDEOS`) cover what a
// real install lasts: there are several before it finishes and going past `n` lets it
// finish (with its single `TaskFinished`).
#[test]
fn la_instalacion_tiene_varios_puntos_de_cancelacion() {
    for caso in [Caso::Firmado, Caso::SinFirma] {
        let r = en_runtime(instalar(caso, u32::MAX));
        assert!(r.salida.is_some(), "{caso:?}: debía acabar");
        assert!(
            (4..=MAX_SONDEOS).contains(&r.sondeos),
            "{caso:?}: {} sondeos, fuera del rango que prueba la propiedad",
            r.sondeos
        );
        assert_eq!(r.cierres.len(), 1, "{caso:?}: {:?}", r.cierres);
        assert_eq!(r.cierres[0].1, caso.instala(), "{caso:?}");
        assert_eq!(r.restos, Vec::<String>::new(), "{caso:?}");
    }
}

/// Cancelled with the download complete and its `rename` still waiting for a thread: the file
/// does not appear later, when the install has already cleaned up and nobody would delete it.
#[test]
fn cancelling_before_the_download_is_renamed_leaves_nothing() {
    let rt = tokio::runtime::Runtime::new().unwrap();
    let banco = rt.block_on(preparar(Caso::Firmado));
    let mut eventos = banco.core.subscribe();
    let clave = clave();
    let propia = Version::parse("0.0.0").unwrap();
    let salida = crate::testutil::drop_before_the_pool_starts(
        banco
            .core
            .install_update_with_key(&banco.info, &clave, propia),
        // After the last notice of the download, the first wait is the one of its `rename`.
        || {
            std::iter::from_fn(|| eventos.try_recv().ok())
                .any(|ev| matches!(ev, Event::Progress { done, total, .. } if done == total))
        },
    );
    assert!(salida.is_none(), "{salida:?}");
    assert_eq!(banco.restos(), Vec::<String>::new());
    assert_eq!(std::fs::read(&banco.app).unwrap(), VIEJA.as_bytes());
}
