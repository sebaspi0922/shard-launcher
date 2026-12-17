//! Las librerías Maven que el JSON da sin SHA-1 (las de Quilt) no llegan a
//! `libraries/` sin que el `.sha1` del Maven las haya comprobado, salvo que el
//! Maven no lo publique (404).

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use proptest::prelude::*;
use serde_json::json;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

use super::*;
use crate::Options;
use crate::net::RetryPolicy;
use crate::proptest_util::config;
use crate::secrets::MemoryStore;
use crate::testutil::sha1_hex;

const LIB: &[u8] = b"PK libreria de prueba";
const CORRUPTA: &[u8] = b"PK libreria cambiada!";
const CLIENTE: &[u8] = b"jar del cliente";
const LIB_PATH: &str = "/maven/org/q/lib/1/lib-1.jar";

fn write(path: &Path, data: &[u8]) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, data).unwrap();
}

/// Qué contesta el Maven en `<librería>.sha1`.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Sha1Resp {
    Bueno,
    /// Un SHA-1 bien formado que no es el de la librería.
    Otro,
    /// Texto que no es un SHA-1 (página de error con 200, vacío).
    Basura(&'static str),
    Estado(u16),
}

fn sha1_resp() -> impl Strategy<Value = Sha1Resp> {
    prop_oneof![
        Just(Sha1Resp::Bueno),
        Just(Sha1Resp::Otro),
        prop::sample::select(&["", "<html>mantenimiento</html>"][..]).prop_map(Sha1Resp::Basura),
        prop::sample::select(&[404u16, 403, 500, 503][..]).prop_map(Sha1Resp::Estado),
    ]
}

/// Lo que ya hay en `libraries/` antes de instalar.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Previo {
    Ninguno,
    Bueno,
    /// Mismo tamaño, otro contenido.
    Corrupto,
}

fn previo() -> impl Strategy<Value = Previo> {
    prop_oneof![
        Just(Previo::Ninguno),
        Just(Previo::Bueno),
        Just(Previo::Corrupto)
    ]
}

fn verify() -> impl Strategy<Value = Verify> {
    prop_oneof![Just(Verify::Size), Just(Verify::Full)]
}

/// Instala un perfil con una librería Maven sin SHA-1 contra un Maven de
/// mentira. Devuelve el resultado y dónde habría quedado la librería.
fn intenta(
    resp: Sha1Resp,
    jar_ok: bool,
    previo: Previo,
    verify: Verify,
) -> (Result<Installed>, std::path::PathBuf, tempfile::TempDir) {
    let (res, dest, dir, _eventos) = intenta_con_eventos(resp, jar_ok, previo, verify);
    (res, dest, dir)
}

/// Como `intenta`, y además los eventos que emitió la instalación.
fn intenta_con_eventos(
    resp: Sha1Resp,
    jar_ok: bool,
    previo: Previo,
    verify: Verify,
) -> (
    Result<Installed>,
    std::path::PathBuf,
    tempfile::TempDir,
    Vec<Event>,
) {
    let dir = tempfile::tempdir().unwrap();
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let (res, dest, eventos) = rt.block_on(async {
        let server = MockServer::start().await;
        let (status, body) = match resp {
            Sha1Resp::Bueno => (200, sha1_hex(LIB)),
            Sha1Resp::Otro => (200, sha1_hex(b"otro")),
            Sha1Resp::Basura(t) => (200, t.to_owned()),
            Sha1Resp::Estado(s) => (s, String::new()),
        };
        Mock::given(method("GET"))
            .and(path(format!("{LIB_PATH}.sha1")))
            .respond_with(ResponseTemplate::new(status).set_body_string(body))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path(LIB_PATH))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(if jar_ok {
                LIB
            } else {
                &b"PK otro contenido"[..]
            }))
            .mount(&server)
            .await;
        let core = Core::open(Options {
            data_dir: Some(dir.path().to_path_buf()),
            secrets: Some(Arc::new(MemoryStore::default())),
            retry: Some(RetryPolicy {
                max_attempts: 2,
                base_delay: Duration::from_millis(1),
                max_delay: Duration::from_millis(2),
            }),
            ..Options::default()
        })
        .await
        .unwrap();
        let paths = core.paths();
        // `base` no hereda de nada y se resuelve como vanilla: con el manifiesto
        // en caché no sale a Mojang y el test no depende de la red.
        core.http()
            .seed_cache(
                crate::meta::MANIFEST_URL,
                r#"{"latest":{"release":"x","snapshot":"x"},"versions":[]}"#,
            )
            .await;

        // Base completa en disco (cliente e índice de assets con hash): lo único
        // que puede pedir la red es la librería.
        write(&paths.versions_dir().join("base/base.jar"), CLIENTE);
        let index = serde_json::to_vec(&json!({ "objects": {} })).unwrap();
        write(&paths.assets_dir().join("indexes/idx.json"), &index);
        let url = "http://sin-red.invalid/x";
        let base = json!({
            "id": "base",
            "downloads": { "client": { "url": url, "sha1": sha1_hex(CLIENTE), "size": CLIENTE.len() } },
            "assetIndex": { "id": "idx", "url": url, "sha1": sha1_hex(&index), "size": index.len() },
        });
        // Como el perfil de Quilt: solo `name` y `url`.
        let perfil = json!({
            "id": "q",
            "inheritsFrom": "base",
            "libraries": [{ "name": "org.q:lib:1", "url": format!("{}/maven/", server.uri()) }],
        });
        for v in [base, perfil] {
            let id = v["id"].as_str().unwrap().to_owned();
            write(
                &paths.versions_dir().join(&id).join(format!("{id}.json")),
                &serde_json::to_vec(&v).unwrap(),
            );
        }
        let dest = paths.libraries_dir().join("org/q/lib/1/lib-1.jar");
        match previo {
            Previo::Ninguno => {}
            Previo::Bueno => write(&dest, LIB),
            Previo::Corrupto => write(&dest, CORRUPTA),
        }
        let mut rx = core.subscribe();
        let res = core.install_version("q", verify).await;
        let mut eventos = Vec::new();
        while let Ok(e) = rx.try_recv() {
            eventos.push(e);
        }
        (res, dest, eventos)
    });
    (res, dest, dir, eventos)
}

/// El caso del PR: con el `.sha1` bueno, una librería sin hash en el JSON se
/// baja y se comprueba; con uno que no es el suyo no llega a `libraries/`.
#[test]
fn libreria_sin_sha1_en_el_json_se_comprueba_con_el_del_maven() {
    let (res, dest, _dir) = intenta(Sha1Resp::Bueno, true, Previo::Ninguno, Verify::Size);
    res.unwrap();
    assert_eq!(std::fs::read(&dest).unwrap(), LIB);

    let (res, dest, _dir) = intenta(Sha1Resp::Bueno, false, Previo::Ninguno, Verify::Size);
    assert!(res.is_err(), "se instaló sin verificar: {res:?}");
    assert!(!dest.exists());
}

/// Si el Maven no publica el `.sha1` (404) se baja igualmente.
#[test]
fn libreria_sin_sha1_publicado_se_instala() {
    let (res, dest, _dir) = intenta(Sha1Resp::Estado(404), false, Previo::Ninguno, Verify::Size);
    res.unwrap();
    assert_eq!(std::fs::read(&dest).unwrap(), b"PK otro contenido");
}

/// Sin `.sha1` publicado la librería se baja, y la tarea lo dice con un
/// `Event::Notice` (no solo en el log); con el `.sha1` bueno no hay aviso.
#[test]
fn libreria_sin_sha1_publicado_avisa_con_un_evento() {
    let (res, _dest, _dir, eventos) =
        intenta_con_eventos(Sha1Resp::Estado(404), false, Previo::Ninguno, Verify::Size);
    res.unwrap();
    let avisos: Vec<_> = eventos
        .iter()
        .filter_map(|e| match e {
            Event::Notice {
                task_id,
                stage,
                kind,
                target,
            } => Some((*task_id, stage.as_str(), *kind, target.as_str())),
            _ => None,
        })
        .collect();
    assert_eq!(avisos.len(), 1, "{eventos:?}");
    let (task_id, stage, kind, target) = avisos[0];
    assert_eq!(stage, "libraries");
    assert_eq!(kind, NoticeKind::UnverifiedDownload);
    assert!(target.ends_with(LIB_PATH), "{target}");
    // Es de la misma tarea que el progreso de la instalación.
    assert!(
        eventos
            .iter()
            .any(|e| matches!(e, Event::Progress { task_id: t, .. } if *t == task_id)),
        "{eventos:?}"
    );

    let (res, _dest, _dir, eventos) =
        intenta_con_eventos(Sha1Resp::Bueno, true, Previo::Ninguno, Verify::Size);
    res.unwrap();
    assert!(
        !eventos.iter().any(|e| matches!(e, Event::Notice { .. })),
        "{eventos:?}"
    );
}

/// El evento viaja a la CLI y al MCP como JSON con `type: "notice"`.
#[test]
fn el_aviso_se_serializa_como_notice() {
    let e = Event::Notice {
        task_id: 3,
        stage: "libraries".into(),
        kind: NoticeKind::UnverifiedDownload,
        target: "https://m/x.jar".into(),
    };
    assert_eq!(
        serde_json::to_value(&e).unwrap(),
        json!({"type": "notice", "task_id": 3, "stage": "libraries",
               "kind": "unverified_download", "target": "https://m/x.jar"})
    );
}

/// Reparar sustituye la librería corrupta cuando el Maven publica su hash.
#[test]
fn reparar_cambia_la_libreria_corrupta() {
    let (res, dest, _dir) = intenta(Sha1Resp::Bueno, true, Previo::Corrupto, Verify::Full);
    res.unwrap();
    assert_eq!(std::fs::read(&dest).unwrap(), LIB);
}

proptest! {
    #![proptest_config(config(24))]

    /// Sea cual sea el `.sha1` del Maven, lo que hubiera en `libraries/` y el
    /// modo: si se instala, lo que se baja coincide con el hash publicado (o el
    /// Maven no publica ninguno, 404); con un hash que no es el suyo, o sin una
    /// respuesta clara, da error y no deja nada nuevo.
    #[test]
    fn libreria_sin_sha1_valido_no_se_instala(
        resp in sha1_resp(),
        jar_ok in any::<bool>(),
        previo in previo(),
        verify in verify(),
    ) {
        let (res, dest, _dir) = intenta(resp, jar_ok, previo, verify);
        // El arranque rápido deja como están los archivos que ya existen.
        let se_queda = verify == Verify::Size && previo != Previo::Ninguno;
        let sin_hash_publicado = resp == Sha1Resp::Estado(404);
        match res {
            Ok(_) => {
                let leido = std::fs::read(&dest).unwrap();
                if se_queda {
                    let antes = if previo == Previo::Bueno { LIB } else { CORRUPTA };
                    prop_assert_eq!(leido, antes);
                } else if resp == Sha1Resp::Bueno {
                    prop_assert_eq!(leido, LIB);
                } else {
                    prop_assert!(sin_hash_publicado, "se instaló sin verificar: {:?}", resp);
                }
            }
            Err(e) => {
                prop_assert!(!se_queda && !sin_hash_publicado, "{e:?}");
                let se_podia = resp == Sha1Resp::Bueno && (jar_ok || previo == Previo::Bueno);
                prop_assert!(!se_podia, "{e:?}");
                if previo == Previo::Ninguno {
                    prop_assert!(!dest.exists());
                }
            }
        }
    }
}
