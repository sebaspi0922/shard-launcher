//! Which modpack an instance is, and which version of it goes with a Minecraft.

use std::collections::{HashMap, HashSet};
use std::path::Path;

use super::record::{PackFile, PackRecord};
use crate::content::modpack::{PackContents, PackFormat};
use crate::content::types::{
    ContentKind, ContentQuery, ContentVersion, DependencyKind, Source, loader_names,
};
use crate::content::{Content, pick_best};
use crate::instance::Instance;
use crate::{Error, Result};

/// Packs with a similar name that are looked at when the instance does not say which one it is.
const MAX_CANDIDATES: u32 = 5;
/// Versions of those packs that are downloaded to compare their files.
const MAX_COMPARED: usize = 3;

/// The page of the pack of an instance.
pub(super) struct Origin {
    pub source: Source,
    pub project_id: String,
    pub title: String,
    pub installed: ContentVersion,
}

impl PackRecord {
    pub(super) fn from_contents(pack: &PackContents) -> Self {
        let files = pack.files.iter().filter_map(|f| {
            let entry = f.entry.as_ref();
            Some(PackFile {
                path: f.path.clone(),
                sha1: f.sha1.clone()?,
                project: entry.and_then(|e| Some((e.source.clone(), e.project_id.clone()?))),
                mods: Vec::new(),
            })
        });
        Self {
            format: pack.format,
            name: pack.name.clone(),
            sha1: pack.sha1.clone(),
            curseforge_file: None,
            game: pack.game.clone(),
            files: files.collect(),
            extra: Default::default(),
        }
    }
}

impl Content {
    /// The page of the pack in `record`. `None`: neither Modrinth nor CurseForge has that file.
    pub(super) async fn pack_origin(&self, record: &PackRecord) -> Result<Option<Origin>> {
        let installed = match record.format {
            PackFormat::Modrinth => {
                let sha1 = record.sha1.clone();
                let mut found = self.modrinth.versions_by_hashes(&[sha1]).await?;
                found.drain().next().map(|(_, v)| v)
            }
            PackFormat::CurseForge => self.curseforge_pack(record).await?,
        };
        let Some(installed) = installed else {
            return Ok(None);
        };
        let project = self
            .project(installed.source, &installed.project_id)
            .await?;
        Ok(Some(Origin {
            source: installed.source,
            project_id: project.id,
            title: project.title,
            installed,
        }))
    }

    /// By the id of its file or, for a zip that was opened from the disk, by its name and its SHA-1.
    async fn curseforge_pack(&self, record: &PackRecord) -> Result<Option<ContentVersion>> {
        if !self.core.has_curseforge_key().await? {
            return Err(Error::CurseForgeKeyMissing);
        }
        if let Some(id) = record.curseforge_file {
            return Ok(self.curseforge.files_bulk(&[id]).await?.into_iter().next());
        }
        let query = ContentQuery {
            source: Source::CurseForge,
            kind: ContentKind::Modpack,
            text: record.name.clone(),
            limit: MAX_CANDIDATES,
            ..ContentQuery::default()
        };
        for hit in self.curseforge.search(&query).await?.items {
            let mc = Some(record.game.mc.as_str());
            let versions = self.curseforge.project_versions(&hit.id, mc, &[]).await?;
            let same = |v: &ContentVersion| {
                let mut hashes = v.files.iter().filter_map(|f| f.sha1.as_deref());
                hashes.any(|h| h.eq_ignore_ascii_case(&record.sha1))
            };
            if let Some(v) = versions.into_iter().find(same) {
                return Ok(Some(v));
            }
        }
        Ok(None)
    }

    /// The best version of the pack for Minecraft `mc`: with the loader of the instance if there is
    /// one, and never less stable than the installed one.
    pub(super) async fn pack_version(
        &self,
        inst: &Instance,
        origin: &Origin,
        mc: &str,
    ) -> Result<Option<ContentVersion>> {
        let found = self
            .versions(origin.source, &origin.project_id, Some(mc), None)
            .await;
        let mut all = match found {
            Ok(all) => all,
            // The author took the pack down.
            Err(Error::HttpStatus { status: 404, .. }) => Vec::new(),
            Err(e) => return Err(e),
        };
        all.retain(|v| v.release.rank() >= origin.installed.release.rank());
        let loaders = loader_names(inst.game.loader, mc);
        let ours = |v: &ContentVersion| {
            let mut names = v.loaders.iter();
            v.loaders.is_empty() || names.any(|l| loaders.iter().any(|o| l.eq_ignore_ascii_case(o)))
        };
        if all.iter().any(ours) {
            all.retain(ours);
        }
        Ok(pick_best(all))
    }

    /// Downloads a version of a pack and reads what it brings. What is inside it is left with the
    /// other files of the upgrade.
    pub(super) async fn read_pack(&self, version: &ContentVersion) -> Result<PackContents> {
        let file = version
            .primary_file()
            .ok_or_else(|| Error::InvalidInput("the modpack version has no files".into()))?;
        self.check_origin(version.source, &file.url)
            .map_err(|why| Error::InvalidInput(format!("{}: {why}", file.filename)))?;
        let fetched = self.fetch_pack(&file.url, file.sha1.as_deref()).await?;
        let pack = self.pack_contents(&fetched.path).await?;
        self.keep_overrides(&fetched.path, &pack).await?;
        fetched.keep().await;
        Ok(pack)
    }

    /// For an instance without a record: the pack of Modrinth with its name, if most of the files of
    /// one of its versions are installed. The name alone proves nothing.
    pub(super) async fn detect_pack(
        &self,
        inst: &Instance,
        installed: &HashSet<String>,
        known: &HashMap<String, ContentVersion>,
    ) -> Result<Option<(PackRecord, Origin)>> {
        if installed.is_empty() {
            return Ok(None);
        }
        let mut hits = Vec::new();
        for text in searches(&inst.name) {
            let query = ContentQuery {
                kind: ContentKind::Modpack,
                text,
                limit: MAX_CANDIDATES,
                ..ContentQuery::default()
            };
            hits = self.modrinth.search(&query).await?.items;
            if !hits.is_empty() {
                break;
            }
        }
        // The page of a version says which versions of mods it has: the ones to look into are those
        // that have more of the installed ones.
        let here: HashSet<&str> = known.values().map(|v| v.id.as_str()).collect();
        let mut candidates = Vec::new();
        for hit in &hits {
            let versions = self.modrinth.project_versions(&hit.id, None, &[]).await?;
            for v in versions {
                let mods = v.dependencies.iter().filter_map(|d| {
                    (d.kind != DependencyKind::Incompatible).then_some(d.version_id.as_deref()?)
                });
                let (mut all, mut same) = (0, 0);
                for id in mods {
                    all += 1;
                    same += usize::from(here.contains(id));
                }
                let same_game = v.mc_versions.contains(&inst.game.mc);
                // Some pages do not list them: then, only a pack with this name.
                let named = || {
                    searches(&inst.name)
                        .iter()
                        .any(|n| n.eq_ignore_ascii_case(&hit.title))
                };
                if same > 0 || all == 0 && same_game && named() {
                    candidates.push((same, v.date_published.clone(), v, hit));
                }
            }
        }
        candidates.sort_by(|a, b| (b.0, &b.1).cmp(&(a.0, &a.1)));
        let mut best: Option<(usize, usize, PackRecord, Origin)> = None;
        for (_, _, version, hit) in candidates.into_iter().take(MAX_COMPARED) {
            let pack = match self.read_pack(&version).await {
                Ok(pack) => pack,
                // One that cannot be read is not the one installed.
                Err(Error::InvalidInput(_) | Error::Json { .. } | Error::InvalidPath(_)) => {
                    continue;
                }
                Err(e) => return Err(e),
            };
            let of_index = || pack.files.iter().filter(|f| !f.urls.is_empty());
            let all = of_index().count();
            let same = of_index()
                .filter(|f| f.sha1.as_ref().is_some_and(|h| installed.contains(h)))
                .count();
            // Compared as fractions: `same / all`.
            let better = best.as_ref().is_none_or(|(s, a, ..)| same * a > s * all);
            if same * 2 > all && better {
                let origin = Origin {
                    source: Source::Modrinth,
                    project_id: hit.id.clone(),
                    title: hit.title.clone(),
                    installed: version,
                };
                best = Some((same, all, PackRecord::from_contents(&pack), origin));
            }
        }
        Ok(best.map(|(_, _, record, origin)| (record, origin)))
    }

    /// Leaves the files inside the zip of `pack` in the cache of the upgrades.
    async fn keep_overrides(&self, archive: &Path, pack: &PackContents) -> Result<()> {
        let wanted: HashMap<String, String> = (pack.files.iter())
            .filter(|f| f.urls.is_empty())
            .filter_map(|f| Some((f.path.clone(), f.sha1.clone()?)))
            .collect();
        let (archive, prefixes) = (archive.to_owned(), pack.overrides.clone());
        let store = self.upgrade_store();
        crate::fsutil::blocking(move || store.fill(&archive, &prefixes, &wanted)).await
    }
}

/// What to look for with the name of an instance: people add the version to it, and Modrinth finds
/// nothing with a word that is not in the pack.
fn searches(name: &str) -> Vec<String> {
    let plain: Vec<&str> = name
        .split(|c: char| c.is_whitespace() || "()[]_".contains(c))
        .filter(|w| !w.is_empty() && !w.starts_with(|c: char| c.is_ascii_digit()))
        .filter(|w| {
            let version = w.trim_start_matches(['v', 'V']);
            !(version.len() < w.len() && version.starts_with(|c: char| c.is_ascii_digit()))
        })
        .filter(|w| !matches!(w.to_ascii_lowercase().as_str(), "-" | "copia" | "copy"))
        .collect();
    let mut out = vec![name.trim().to_owned()];
    let plain = plain.join(" ");
    if !plain.is_empty() && plain != out[0] {
        out.push(plain);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::searches;

    #[test]
    fn the_version_in_the_name_of_the_instance_is_left_out() {
        assert_eq!(
            searches("Fabulously Optimized 1.21.1 (copia)"),
            [
                "Fabulously Optimized 1.21.1 (copia)",
                "Fabulously Optimized"
            ]
        );
        assert_eq!(
            searches("Simply Optimized v5"),
            ["Simply Optimized v5", "Simply Optimized"]
        );
        assert_eq!(searches("Vanillish"), ["Vanillish"]);
        assert_eq!(searches("1.21"), ["1.21"]);
    }
}
