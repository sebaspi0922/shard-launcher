//! Mojang version manifest and version JSON in `versions/<id>/<id>.json`.
//!
//! Unlike the original, the JSON is saved to disk: with everything installed it can
//! be launched without a network.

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

/// Is `name`, what the game calls its version in a server's status or in `level.dat`, the version
/// `id`? Releases and weekly snapshots write both the same, the rest do not: `1.20-rc1` is
/// `1.20 Release Candidate 1` and `26.1-snapshot-3` is `26.1 Snapshot 3`. In some old
/// pre-releases the id is the name: `1.14.2 Pre-Release 4`.
pub fn is_version(id: &str, name: &str) -> bool {
    let as_id = |v: &str| {
        v.to_ascii_lowercase()
            .replace(" snapshot ", "-snapshot-")
            .replace(" pre-release ", "-pre")
            .replace(" release candidate ", "-rc")
            // Since 26.1 the id has one more hyphen: `26.1-pre-1`.
            .replace("-pre-", "-pre")
            .replace("-rc-", "-rc")
    };
    id == name || as_id(id) == as_id(name)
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

    /// Reads `versions/<id>/<id>.json` if it exists.
    pub async fn installed_version_json(&self, id: &str) -> Result<Option<VersionInfo>> {
        crate::fsutil::read_json(&self.version_json_path(id)?).await
    }

    /// Like [`Self::installed_version_json`], for a loader that can put its profile back: with a
    /// network, a damaged one (cut by a power loss) counts as missing.
    pub(crate) async fn readable_version_json(&self, id: &str) -> Result<Option<VersionInfo>> {
        match self.installed_version_json(id).await {
            Err(e @ Error::Json { .. }) if !self.http().is_offline() => {
                tracing::warn!(error = %e, "damaged loader profile; installing it again");
                Ok(None)
            }
            r => r,
        }
    }

    /// Saves a version JSON (loader profile, installer...).
    pub async fn save_version_json(&self, raw: &[u8]) -> Result<VersionInfo> {
        let info: VersionInfo =
            serde_json::from_slice(raw).map_err(|e| Error::json("version JSON", e))?;
        write_atomic(&self.version_json_path(&info.id)?, raw).await?;
        Ok(info)
    }

    /// JSON of a Mojang version: from disk if the SHA-1 of the manifest matches (or if
    /// there is no network), otherwise it is downloaded.
    pub async fn vanilla_version(&self, id: &str) -> Result<VersionInfo> {
        self.vanilla_version_with(id, &mut None).await
    }

    /// Like [`Self::vanilla_version`], with the answer to the manifest request in `manifest`: it
    /// is only asked for if it is not there yet.
    async fn vanilla_version_with(
        &self,
        id: &str,
        manifest: &mut Option<Result<Manifest>>,
    ) -> Result<VersionInfo> {
        let path = self.version_json_path(id)?;
        let local_exists = tokio::fs::try_exists(&path).await.unwrap_or(false);

        let answer = match manifest.take() {
            Some(answer) => answer,
            None => self.version_manifest().await,
        };
        let entry = match manifest.insert(answer) {
            Ok(m) => Some(
                m.find(id)
                    .ok_or_else(|| Error::VersionNotFound(id.to_owned()))?
                    .clone(),
            ),
            Err(e) if local_exists => {
                tracing::warn!(error = %e, "no manifest; using the local JSON of {id}");
                None
            }
            Err(_) => return Err(manifest.take().and_then(Result::err).expect("just seen")),
        };

        // In offline mode the local one is valid even if the cached manifest has another
        // SHA-1: nothing is requested from the network.
        let offline = self.http().is_offline();
        if local_exists {
            let up_to_date = match entry.as_ref().and_then(|e| e.sha1.as_ref()) {
                Some(_) if offline => true,
                Some(expected) => sha1_file(&path).await?.eq_ignore_ascii_case(expected),
                None => true,
            };
            // Mojang's never inherit: one that does was imported under the id of an official one.
            if up_to_date
                && let Some(info) = self.installed_version_json(id).await?
                && (entry.is_none() || info.inherits_from.is_none())
            {
                return Ok(info);
            }
        }

        let entry = entry.expect("without a manifest this is reached only with a local JSON");
        if offline {
            return Err(Error::Offline { url: entry.url });
        }
        let resp = match self.http().send(|c| c.get(&entry.url)).await {
            Ok(resp) => resp,
            // Without a network, the outdated local JSON is better than nothing.
            Err(e @ Error::Network(_)) if local_exists => {
                match self
                    .installed_version_json(id)
                    .await?
                    .filter(|i| i.inherits_from.is_none())
                {
                    Some(info) => {
                        tracing::warn!(error = %e, "no network; using the local JSON of {id} even if it is out of date");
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
        // The folder was taken by an imported version: its jar goes too, and is downloaded again.
        if let Ok(Some(taken)) = self.installed_version_json(id).await
            && taken.inherits_from.is_some()
        {
            let jar = path.with_file_name(format!("{id}.jar"));
            match tokio::fs::remove_file(&jar).await {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                    return Err(Error::io(&jar, e));
                }
                _ => {}
            }
        }
        self.save_version_json(&bytes).await
    }

    /// Resolves `id` with its whole `inheritsFrom` chain already merged.
    pub async fn resolve_version(&self, id: &str) -> Result<VersionInfo> {
        let mut chain = Vec::new();
        let mut current = id.to_owned();
        // One request for the whole chain: without a network each one is a wait.
        let mut manifest = None;
        loop {
            if chain.len() > 8 {
                return Err(Error::InvalidInput(format!(
                    "inheritsFrom chain too long in {id}"
                )));
            }
            // Mojang ones are validated against the manifest; loader profiles and imported
            // versions are used as they are.
            let info = match self.installed_version_json(&current).await {
                Ok(Some(info)) => match self.vanilla_version_with(&current, &mut manifest).await {
                    Ok(v) => v,
                    Err(Error::VersionNotFound(_)) => info,
                    Err(e) => return Err(e),
                },
                Ok(None) => self.vanilla_version_with(&current, &mut manifest).await?,
                // Damaged: Mojang's are downloaded again. An imported one cannot be, and its
                // error is the one that says what is wrong.
                Err(damaged @ Error::Json { .. }) => {
                    match self.vanilla_version_with(&current, &mut manifest).await {
                        Err(Error::VersionNotFound(_)) => return Err(damaged),
                        r => r?,
                    }
                }
                Err(e) => return Err(e),
            };
            let parent = info.inherits_from.clone();
            chain.push(info);
            match parent {
                Some(p) => current = p,
                None => break,
            }
        }
        let mut merged = chain.pop().expect("at least one version");
        while let Some(child) = chain.pop() {
            merged = child.merge_onto(merged);
        }
        // The id comes from the requested folder (already validated by `version_json_path`),
        // not from the JSON: a foreign `id`, even if it is a valid name, would point to the
        // folder of another version (`versions/<id>`, `natives/<id>`). It is also the
        // `${version_name}` and the jar name (`-DignoreList` of Forge 1.17+).
        merged.id = id.to_owned();
        // `assetIndex.id` acaba en rutas (`assets/indexes/<id>.json`, `virtual/<id>`)
        // y viene de JSONs ajenos (perfiles `Custom` importados de `.minecraft`).
        merged.check_asset_index_name()?;
        Ok(merged)
    }
}

/// `fuzz_json_red`: the Mojang version manifest. If it is read, written and read
/// again, it comes out the same, and `find` gives the first entry with that id.
#[cfg(any(test, fuzzing))]
pub(crate) fn manifiesto_para_fuzz(bytes: &[u8]) {
    use crate::json_red::{ida_y_vuelta_bytes, leer};

    let Some(m) = leer::<Manifest>(bytes, "version manifest") else {
        return;
    };
    ida_y_vuelta_bytes(&m);
    for (i, e) in m.versions.iter().enumerate() {
        let hallada = m.find(&e.id).expect("a manifest entry was not found");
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

    /// Ids and names of the game's `version.json`.
    #[test]
    fn a_version_is_recognized_by_the_name_that_the_game_gives_it() {
        let versions = [
            ("1.21.1", "1.21.1"),
            ("25w14a", "25w14a"),
            ("1.14.2 Pre-Release 4", "1.14.2 Pre-Release 4"),
            ("1.18-pre1", "1.18 Pre-release 1"),
            ("1.21.5-pre1", "1.21.5 Pre-Release 1"),
            ("1.20-rc1", "1.20 Release Candidate 1"),
            ("26.1-snapshot-1", "26.1 Snapshot 1"),
            ("26.1-snapshot-11", "26.1 Snapshot 11"),
            ("26.1-pre-1", "26.1 Pre-Release 1"),
            ("26.1-rc-1", "26.1 Release Candidate 1"),
        ];
        for (id, _) in versions {
            for (other, name) in versions {
                assert_eq!(is_version(id, name), id == other, "{id}, {name}");
            }
        }
    }

    /// Escribe `versions/<id>/<id>.json` y devuelve sus bytes.
    async fn local(core: &Core, json: Value) -> Vec<u8> {
        let raw = serde_json::to_vec(&json).unwrap();
        core.save_version_json(&raw).await.unwrap();
        raw
    }

    /// Manifest in the HTTP cache with the entries `(id, url, sha1)`.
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
        // And it stays saved: the next time it is not downloaded (`expect(1)`).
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
        // The SHA-1 does not match the local one: with a network it would be downloaded again.
        manifiesto(&core, &[("1.21.1", &url, Some(&"0".repeat(40)))]).await;

        let info = core.vanilla_version("1.21.1").await.unwrap();
        assert_eq!(info.main_class.as_deref(), Some("local"));

        // Without a local JSON there is nothing to use: a no-network error, requesting nothing.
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
        // Closed port: the download fails with a network error.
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
        // Without a local JSON and without a manifest entry it is an error.
        let err = core.resolve_version("otra").await.unwrap_err();
        assert!(matches!(err, Error::VersionNotFound(_)), "{err:?}");
    }

    #[tokio::test]
    async fn una_importada_no_ocupa_el_id_de_una_oficial() {
        let oficial = serde_json::to_vec(&json!({"id": "1.21.1", "mainClass": "oficial"})).unwrap();
        let server = servidor(&oficial, 1).await;
        let url = format!("{}/1.21.1.json", server.uri());
        for offline in [true, false] {
            let dir = tempfile::tempdir().unwrap();
            let core = core_un_intento(dir.path(), offline).await;
            manifiesto(
                &core,
                &[
                    ("1.21.1", &url, Some(&sha1_hex(&oficial))),
                    ("1.21", "http://127.0.0.1:9/no", None),
                ],
            )
            .await;
            local(&core, json!({"id": "1.21", "mainClass": "base"})).await;
            local(
                &core,
                json!({"id": "1.21.1", "inheritsFrom": "1.21", "mainClass": "ajena"}),
            )
            .await;
            local(
                &core,
                json!({"id": "1.21-OptiFine", "inheritsFrom": "1.21", "mainClass": "optifine"}),
            )
            .await;
            let jar = core.paths().versions_dir().join("1.21.1/1.21.1.jar");
            std::fs::write(&jar, "jar ajeno").unwrap();
            let r = core.resolve_version("1.21.1").await;
            if offline {
                assert!(matches!(r, Err(Error::Offline { .. })), "{r:?}");
            } else {
                assert_eq!(r.unwrap().main_class.as_deref(), Some("oficial"));
                assert!(!jar.exists(), "the jar that came with it stays");
            }
            let o = core.resolve_version("1.21-OptiFine").await.unwrap();
            assert_eq!(o.main_class.as_deref(), Some("optifine"));
        }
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
