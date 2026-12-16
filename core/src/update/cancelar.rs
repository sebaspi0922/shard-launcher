//! Cancelar la instalación de una actualización (soltar el future, que es lo
//! que hace la interfaz) en cualquier punto, y no solo en uno: sin `.update`
//! ni `.part` en disco, el AppImage instalado intacto (o ya nuevo si le dio
//! tiempo a acabar) y exactamente un `TaskFinished`, también en el camino
//! normal y cuando la instalación falla sola.
//!
//! Las firmas de los fixtures son de `linux-x86_64-appimage`, como en los
//! demás tests de instalación.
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

/// Qué sirve el servidor y cómo acaba la instalación si nadie la cancela.
#[derive(Debug, Clone, Copy)]
enum Caso {
    /// El AppImage firmado: se instala.
    Firmado,
    /// Un archivo grande (varios trozos y avisos de progreso) con su SHA-256
    /// bueno pero sin firma que lo valide: lo para la verificación.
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

/// Lo que se vio al terminar (o al cancelar) una instalación.
struct Resultado {
    /// `None` si se soltó el future antes de que acabara.
    salida: Option<Result<PathBuf>>,
    /// Sondeos que hizo falta darle hasta acabar o hasta soltarlo.
    sondeos: u32,
    cierres: Vec<(u64, bool)>,
    restos: Vec<String>,
    contenido: Vec<u8>,
}

/// Sondea el future y lo suelta al llegar al sondeo `n` si aún no ha acabado.
/// Cada sondeo es un punto distinto donde se queda esperando (un `.await` de
/// verdad: red, disco, hilo de bloqueo).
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

async fn instalar(caso: Caso, soltar_en_sondeo: u32) -> Resultado {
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
    let mut eventos = core.subscribe();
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
    let clave = clave();
    let propia = Version::parse("0.0.0").unwrap();

    let (salida, sondeos) = soltar_en(
        core.install_update_with_key(&info, &clave, propia),
        soltar_en_sondeo,
    )
    .await;

    let mut cierres = Vec::new();
    while let Ok(ev) = eventos.try_recv() {
        if let Event::TaskFinished { task_id, ok, .. } = ev {
            cierres.push((task_id, ok));
        }
    }
    let mut restos: Vec<String> = std::fs::read_dir(&carpeta)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|n| n != "Shard.AppImage")
        .collect();
    restos.sort();
    Resultado {
        salida,
        sondeos,
        cierres,
        restos,
        contenido: std::fs::read(&app).unwrap(),
    }
}

fn en_runtime<T>(fut: impl Future<Output = T>) -> T {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(fut)
}

proptest! {
    #![proptest_config(config(48))]

    /// Soltar el future tras `n` sondeos, sea cual sea `n`: ni `.update` ni
    /// `.part`, el AppImage de antes (o el nuevo si acabó) y un solo
    /// `TaskFinished`, que dice que falló salvo que haya instalado.
    #[test]
    fn cancelar_en_cualquier_punto_no_deja_restos(caso in caso(), n in 1u32..=20) {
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
            // Sin firma, nunca se instala: si acabó, fue con un rechazo.
            if let Some(salida) = &r.salida {
                prop_assert!(matches!(salida, Err(Error::UpdateRejected(_))), "{salida:?}");
            }
        }
    }
}

// Los puntos de cancelación que genera la propiedad (1 a 20) cubren lo que
// dura una instalación de verdad: hay varios antes de acabar y pasarse de `n`
// la deja acabar (con su único `TaskFinished`).
#[test]
fn la_instalacion_tiene_varios_puntos_de_cancelacion() {
    for caso in [Caso::Firmado, Caso::SinFirma] {
        let r = en_runtime(instalar(caso, u32::MAX));
        assert!(r.salida.is_some(), "{caso:?}: debía acabar");
        assert!(
            (4..=20).contains(&r.sondeos),
            "{caso:?}: {} sondeos, fuera del rango que prueba la propiedad",
            r.sondeos
        );
        assert_eq!(r.cierres.len(), 1, "{caso:?}: {:?}", r.cierres);
        assert_eq!(r.cierres[0].1, caso.instala(), "{caso:?}");
        assert_eq!(r.restos, Vec::<String>::new(), "{caso:?}");
    }
}
