//! Manifiesto de versiones de Mojang y JSON de versión en `versions/<id>/<id>.json`.
//!
//! A diferencia del original, el JSON se guarda en disco: con todo instalado se
//! puede lanzar sin red.

pub mod library;
#[cfg(test)]
mod props;
#[cfg(test)]
mod props_descarga;
pub mod rules;
pub mod version;

use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::download::sha1_file;
use crate::fsutil::write_atomic;
use crate::launcher::Core;
use crate::paths::single_segment;
use crate::{Error, Result};

pub use version::VersionInfo;

pub const MANIFEST_URL: &str = "https://piston-meta.mojang.com/mc/game/version_manifest_v2.json";
const MANIFEST_TTL: Duration = Duration::from_secs(10 * 60);

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Manifest {
    pub latest: Latest,
    pub versions: Vec<ManifestEntry>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Latest {
    pub release: String,
    pub snapshot: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ManifestEntry {
    pub id: String,
    #[serde(rename = "type")]
    pub kind: String,
    pub url: String,
    #[serde(default)]
    pub sha1: Option<String>,
    #[serde(default)]
    pub release_time: Option<String>,
}

impl Manifest {
    pub fn find(&self, id: &str) -> Option<&ManifestEntry> {
        self.versions.iter().find(|v| v.id == id)
    }
}

impl Core {
    pub async fn version_manifest(&self) -> Result<Manifest> {
        self.http()
            .get_json_cached(MANIFEST_URL, MANIFEST_TTL)
            .await
    }

    fn version_json_path(&self, id: &str) -> Result<std::path::PathBuf> {
        let id = single_segment(id)?;
        Ok(self
            .paths()
            .versions_dir()
            .join(id)
            .join(format!("{id}.json")))
    }

    /// Lee `versions/<id>/<id>.json` si existe.
    pub async fn installed_version_json(&self, id: &str) -> Result<Option<VersionInfo>> {
        crate::fsutil::read_json(&self.version_json_path(id)?).await
    }

    /// Guarda un JSON de versión (perfil de loader, instalador…).
    pub async fn save_version_json(&self, raw: &[u8]) -> Result<VersionInfo> {
        let info: VersionInfo =
            serde_json::from_slice(raw).map_err(|e| Error::json("JSON de versión", e))?;
        write_atomic(&self.version_json_path(&info.id)?, raw).await?;
        Ok(info)
    }

    /// JSON de una versión de Mojang: de disco si coincide el SHA-1 del
    /// manifiesto (o si no hay red), si no, se descarga.
    pub async fn vanilla_version(&self, id: &str) -> Result<VersionInfo> {
        let path = self.version_json_path(id)?;
        let local_exists = tokio::fs::try_exists(&path).await.unwrap_or(false);

        let manifest = match self.version_manifest().await {
            Ok(m) => Some(m),
            Err(e) if local_exists => {
                tracing::warn!(error = %e, "sin manifiesto; uso el JSON local de {id}");
                None
            }
            Err(e) => return Err(e),
        };
        let entry = match &manifest {
            Some(m) => Some(
                m.find(id)
                    .ok_or_else(|| Error::VersionNotFound(id.to_owned()))?
                    .clone(),
            ),
            None => None,
        };

        // En modo offline el local vale aunque el manifiesto en caché tenga
        // otro SHA-1: no se pide nada a la red.
        let offline = self.http().is_offline();
        if local_exists {
            let up_to_date = match entry.as_ref().and_then(|e| e.sha1.as_ref()) {
                Some(_) if offline => true,
                Some(expected) => sha1_file(&path).await?.eq_ignore_ascii_case(expected),
                None => true,
            };
            if up_to_date && let Some(info) = self.installed_version_json(id).await? {
                return Ok(info);
            }
        }

        let entry = entry.expect("sin manifiesto solo se llega con JSON local");
        if offline {
            return Err(Error::Offline { url: entry.url });
        }
        let resp = match self.http().send(|c| c.get(&entry.url)).await {
            Ok(resp) => resp,
            // Sin red, el JSON local desactualizado es mejor que nada.
            Err(e @ Error::Network(_)) if local_exists => {
                match self.installed_version_json(id).await? {
                    Some(info) => {
                        tracing::warn!(error = %e, "sin red; uso el JSON local de {id} aunque no esté al día");
                        return Ok(info);
                    }
                    None => return Err(e),
                }
            }
            Err(e) => return Err(e),
        };
        let bytes = crate::net::leer_cuerpo(crate::net::check_status(resp)?).await?;
        if let Some(expected) = &entry.sha1 {
            let actual = hex::encode(<sha1::Sha1 as sha1::Digest>::digest(&bytes));
            if !actual.eq_ignore_ascii_case(expected) {
                return Err(Error::HashMismatch {
                    url: entry.url.clone(),
                    expected: expected.clone(),
                    actual,
                });
            }
        }
        self.save_version_json(&bytes).await
    }

    /// Resuelve `id` con toda su cadena `inheritsFrom` ya fusionada.
    pub async fn resolve_version(&self, id: &str) -> Result<VersionInfo> {
        let mut chain = Vec::new();
        let mut current = id.to_owned();
        loop {
            if chain.len() > 8 {
                return Err(Error::InvalidInput(format!(
                    "cadena inheritsFrom demasiado larga en {id}"
                )));
            }
            // Las de Mojang se validan contra el manifiesto; los perfiles de
            // loaders y las versiones importadas se usan tal cual.
            let info = match self.installed_version_json(&current).await? {
                Some(info) if info.inherits_from.is_some() => info,
                Some(info) => match self.vanilla_version(&current).await {
                    Ok(v) => v,
                    Err(Error::VersionNotFound(_)) => info,
                    Err(e) => return Err(e),
                },
                None => self.vanilla_version(&current).await?,
            };
            let parent = info.inherits_from.clone();
            chain.push(info);
            match parent {
                Some(p) => current = p,
                None => break,
            }
        }
        let mut merged = chain.pop().expect("al menos una versión");
        while let Some(child) = chain.pop() {
            merged = child.merge_onto(merged);
        }
        // El id sale de la carpeta pedida (ya validada por `version_json_path`), no
        // del JSON: un `id` ajeno, aunque sea un nombre válido, apuntaría a la
        // carpeta de otra versión (`versions/<id>`, `natives/<id>`). También es el
        // `${version_name}` y el nombre del jar (`-DignoreList` de Forge 1.17+).
        merged.id = id.to_owned();
        // `assetIndex.id` acaba en rutas (`assets/indexes/<id>.json`, `virtual/<id>`)
        // y viene de JSONs ajenos (perfiles `Custom` importados de `.minecraft`).
        merged.check_asset_index_name()?;
        Ok(merged)
    }
}

/// `fuzz_json_red`: el manifiesto de versiones de Mojang. Si se lee, se escribe
/// y se vuelve a leer igual, y `find` da la primera entrada con ese id.
#[cfg(any(test, fuzzing))]
pub(crate) fn manifiesto_para_fuzz(bytes: &[u8]) {
    use crate::json_red::{ida_y_vuelta_bytes, leer};

    let Some(m) = leer::<Manifest>(bytes, "manifiesto de versiones") else {
        return;
    };
    ida_y_vuelta_bytes(&m);
    for (i, e) in m.versions.iter().enumerate() {
        let hallada = m
            .find(&e.id)
            .expect("una entrada del manifiesto no se encuentra");
        assert_eq!(hallada.id, e.id);
        let primera = m.versions.iter().position(|v| v.id == e.id).unwrap();
        assert!(primera <= i);
        let _ = single_segment(&e.id);
    }
}

#[cfg(test)]
mod tests {

    use serde_json::{Value, json};
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use super::*;
    use crate::testutil::{core_un_intento, sha1_hex};

    /// Escribe `versions/<id>/<id>.json` y devuelve sus bytes.
    async fn local(core: &Core, json: Value) -> Vec<u8> {
        let raw = serde_json::to_vec(&json).unwrap();
        core.save_version_json(&raw).await.unwrap();
        raw
    }

    /// Manifiesto en la caché HTTP con las entradas `(id, url, sha1)`.
    async fn manifiesto(core: &Core, entries: &[(&str, &str, Option<&str>)]) {
        let versions: Vec<Value> = entries
            .iter()
            .map(|(id, url, sha1)| json!({"id": id, "type": "release", "url": url, "sha1": sha1}))
            .collect();
        let body = json!({"latest": {"release": "x", "snapshot": "x"}, "versions": versions});
        core.http()
            .seed_cache(MANIFEST_URL, &body.to_string())
            .await;
    }

    async fn servidor(body: &[u8], peticiones: u64) -> MockServer {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/1.21.1.json"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(body.to_vec()))
            .expect(peticiones)
            .mount(&server)
            .await;
        server
    }

    #[tokio::test]
    async fn sin_manifiesto_usa_el_json_local() {
        let dir = tempfile::tempdir().unwrap();
        let core = core_un_intento(dir.path(), true).await;
        local(&core, json!({"id": "1.21.1", "mainClass": "local"})).await;

        let info = core.vanilla_version("1.21.1").await.unwrap();
        assert_eq!(info.main_class.as_deref(), Some("local"));
    }

    #[tokio::test]
    async fn sin_manifiesto_ni_json_local_da_error() {
        let dir = tempfile::tempdir().unwrap();
        let core = core_un_intento(dir.path(), true).await;
        let err = core.vanilla_version("1.21.1").await.unwrap_err();
        assert!(matches!(err, Error::Offline { .. }), "{err:?}");
    }

    #[tokio::test]
    async fn json_local_con_sha1_al_dia_no_se_descarga() {
        let dir = tempfile::tempdir().unwrap();
        let core = core_un_intento(dir.path(), false).await;
        let raw = local(&core, json!({"id": "1.21.1", "mainClass": "local"})).await;
        let server = servidor(b"{}", 0).await;
        let url = format!("{}/1.21.1.json", server.uri());
        manifiesto(
            &core,
            &[("1.21.1", &url, Some(&sha1_hex(&raw).to_uppercase()))],
        )
        .await;

        let info = core.vanilla_version("1.21.1").await.unwrap();
        assert_eq!(info.main_class.as_deref(), Some("local"));
    }

    #[tokio::test]
    async fn json_local_con_sha1_desactualizado_se_vuelve_a_descargar() {
        let dir = tempfile::tempdir().unwrap();
        let core = core_un_intento(dir.path(), false).await;
        local(&core, json!({"id": "1.21.1", "mainClass": "viejo"})).await;
        let nuevo = serde_json::to_vec(&json!({"id": "1.21.1", "mainClass": "nuevo"})).unwrap();
        let server = servidor(&nuevo, 1).await;
        let url = format!("{}/1.21.1.json", server.uri());
        manifiesto(&core, &[("1.21.1", &url, Some(&sha1_hex(&nuevo)))]).await;

        let info = core.vanilla_version("1.21.1").await.unwrap();
        assert_eq!(info.main_class.as_deref(), Some("nuevo"));
        // Y queda guardado: la siguiente vez no se descarga (`expect(1)`).
        let guardado = core
            .installed_version_json("1.21.1")
            .await
            .unwrap()
            .unwrap();
        assert_eq!(guardado.main_class.as_deref(), Some("nuevo"));
        core.vanilla_version("1.21.1").await.unwrap();
    }

    #[tokio::test]
    async fn hash_incorrecto_da_hash_mismatch_y_no_guarda() {
        let dir = tempfile::tempdir().unwrap();
        let core = core_un_intento(dir.path(), false).await;
        let body = serde_json::to_vec(&json!({"id": "1.21.1"})).unwrap();
        let server = servidor(&body, 1).await;
        let url = format!("{}/1.21.1.json", server.uri());
        manifiesto(&core, &[("1.21.1", &url, Some(&"0".repeat(40)))]).await;

        let err = core.vanilla_version("1.21.1").await.unwrap_err();
        assert!(matches!(err, Error::HashMismatch { .. }), "{err:?}");
        assert!(
            core.installed_version_json("1.21.1")
                .await
                .unwrap()
                .is_none()
        );
    }

    #[tokio::test]
    async fn version_ausente_del_manifiesto_da_version_not_found() {
        let dir = tempfile::tempdir().unwrap();
        let core = core_un_intento(dir.path(), false).await;
        manifiesto(&core, &[("1.20.1", "http://127.0.0.1:9/no", None)]).await;

        let err = core.vanilla_version("1.21.1").await.unwrap_err();
        assert!(
            matches!(&err, Error::VersionNotFound(id) if id == "1.21.1"),
            "{err:?}"
        );
    }

    #[tokio::test]
    async fn offline_con_manifiesto_en_cache_no_descarga() {
        let dir = tempfile::tempdir().unwrap();
        let core = core_un_intento(dir.path(), true).await;
        local(&core, json!({"id": "1.21.1", "mainClass": "local"})).await;
        let server = servidor(b"{}", 0).await;
        let url = format!("{}/1.21.1.json", server.uri());
        // El SHA-1 no coincide con el local: con red se volvería a descargar.
        manifiesto(&core, &[("1.21.1", &url, Some(&"0".repeat(40)))]).await;

        let info = core.vanilla_version("1.21.1").await.unwrap();
        assert_eq!(info.main_class.as_deref(), Some("local"));

        // Sin JSON local no hay nada que usar: error de sin red, sin pedir nada.
        let otra = tempfile::tempdir().unwrap();
        let core = super::tests::core_un_intento(otra.path(), true).await;
        manifiesto(&core, &[("1.21.1", &url, None)]).await;
        let err = core.vanilla_version("1.21.1").await.unwrap_err();
        assert!(matches!(err, Error::Offline { .. }), "{err:?}");
    }

    #[tokio::test]
    async fn sin_red_con_sha1_desactualizado_usa_el_json_local() {
        let dir = tempfile::tempdir().unwrap();
        let core = core_un_intento(dir.path(), false).await;
        local(&core, json!({"id": "1.21.1", "mainClass": "local"})).await;
        // Puerto cerrado: la descarga falla por red.
        manifiesto(
            &core,
            &[(
                "1.21.1",
                "http://127.0.0.1:9/1.21.1.json",
                Some(&"0".repeat(40)),
            )],
        )
        .await;

        let info = core.vanilla_version("1.21.1").await.unwrap();
        assert_eq!(info.main_class.as_deref(), Some("local"));
    }

    #[tokio::test]
    async fn resolve_fusiona_la_cadena_de_hija_a_padre() {
        let dir = tempfile::tempdir().unwrap();
        let core = core_un_intento(dir.path(), true).await;
        local(
            &core,
            json!({
                "id": "1.21.1", "mainClass": "vanilla", "assets": "17", "type": "release",
                "libraries": [{"name": "g:x:1"}, {"name": "g:base:1"}],
                "arguments": {"game": ["--a"], "jvm": []},
            }),
        )
        .await;
        local(
            &core,
            json!({
                "id": "loader", "inheritsFrom": "1.21.1", "mainClass": "loader",
                "libraries": [{"name": "g:x:2"}, {"name": "g:y:1"}],
                "arguments": {"game": ["--b"]},
            }),
        )
        .await;
        local(
            &core,
            json!({
                "id": "pack", "inheritsFrom": "loader",
                "libraries": [{"name": "g:z:1"}, {"name": "g:y:9"}],
                "arguments": {"game": ["--c"]},
            }),
        )
        .await;

        let info = core.resolve_version("pack").await.unwrap();
        assert_eq!(info.id, "pack");
        assert_eq!(info.inherits_from, None);
        assert_eq!(info.main_class.as_deref(), Some("loader"));
        assert_eq!(info.assets.as_deref(), Some("17"));
        assert_eq!(info.kind.as_deref(), Some("release"));
        let libs: Vec<&str> = info.libraries.iter().map(|l| l.name.as_str()).collect();
        assert_eq!(libs, ["g:z:1", "g:y:9", "g:x:2", "g:base:1"]);
        let game = &info.arguments.unwrap().game;
        assert_eq!(
            serde_json::to_value(game).unwrap(),
            json!(["--a", "--b", "--c"])
        );
    }

    #[tokio::test]
    async fn resolve_corta_cadenas_de_mas_de_nueve() {
        let dir = tempfile::tempdir().unwrap();
        let core = core_un_intento(dir.path(), true).await;
        local(&core, json!({"id": "v0", "mainClass": "base"})).await;
        for i in 1..10 {
            local(
                &core,
                json!({"id": format!("v{i}"), "inheritsFrom": format!("v{}", i - 1)}),
            )
            .await;
        }
        // v8 → … → v0 son nueve versiones: vale.
        let info = core.resolve_version("v8").await.unwrap();
        assert_eq!(info.main_class.as_deref(), Some("base"));
        // Diez, no.
        let err = core.resolve_version("v9").await.unwrap_err();
        assert!(
            matches!(&err, Error::InvalidInput(m) if m.contains("v9")),
            "{err:?}"
        );
    }

    #[tokio::test]
    async fn resolve_con_ciclo_da_error_sin_colgarse() {
        let dir = tempfile::tempdir().unwrap();
        let core = core_un_intento(dir.path(), true).await;
        local(&core, json!({"id": "a", "inheritsFrom": "b"})).await;
        local(&core, json!({"id": "b", "inheritsFrom": "a"})).await;

        let res = tokio::time::timeout(Duration::from_secs(10), core.resolve_version("a")).await;
        let err = res.expect("bucle en inheritsFrom").unwrap_err();
        assert!(matches!(err, Error::InvalidInput(_)), "{err:?}");
    }

    #[tokio::test]
    async fn resolve_usa_tal_cual_un_json_local_que_el_manifiesto_no_conoce() {
        let dir = tempfile::tempdir().unwrap();
        let core = core_un_intento(dir.path(), false).await;
        manifiesto(&core, &[("1.21.1", "http://127.0.0.1:9/no", None)]).await;
        local(&core, json!({"id": "importada", "mainClass": "propia"})).await;

        let info = core.resolve_version("importada").await.unwrap();
        assert_eq!(info.main_class.as_deref(), Some("propia"));
        // Sin JSON local ni entrada en el manifiesto sí es un error.
        let err = core.resolve_version("otra").await.unwrap_err();
        assert!(matches!(err, Error::VersionNotFound(_)), "{err:?}");
    }

    #[tokio::test]
    async fn save_version_json_rechaza_ids_que_no_son_un_segmento() {
        let dir = tempfile::tempdir().unwrap();
        let core = core_un_intento(dir.path(), true).await;
        for id in ["../fuera", "a/b", "..", "a\\b", ""] {
            let raw = serde_json::to_vec(&json!({"id": id})).unwrap();
            let err = core.save_version_json(&raw).await.unwrap_err();
            assert!(matches!(err, Error::InvalidPath(_)), "{id:?}: {err:?}");
        }
        assert!(!dir.path().join("datos/fuera").exists());
        assert!(!core.paths().versions_dir().exists());
    }
}
