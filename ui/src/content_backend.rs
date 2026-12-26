//! [`ContentActions`] against the core: search, versions, installation, what is installed,
//! worlds, Minecraft versions, icons and modpacks. Each response returns to the UI thread
//! with [`content::post`].
//!
//! The filters' edition chooses the API: Java, the usual one; Bedrock, CurseForge's for
//! Bedrock (`bedrock_*_content`); Horizon, the Horizon registry with the target instance.

use lcore::bedrock::content::{ContentType, ImportReport};
use lcore::bedrock::curseforge::{BedrockClass, BedrockQuery};
use lcore::content::{ContentKind, ContentQuery, ContentVersion, SortOrder, Source};
use lcore::instance::{Edition, LoaderKind};

use crate::backend::Backend;
use crate::bedrock_content;
use crate::content::{
    self, ContentActions, Filters, InstallRequest, Installed, ModpackDone, Outcome, Page, Project,
    VersionsQuery,
};
use crate::errors::Failure;
use crate::i18n::Lang;
use crate::instances::Record;

pub struct CoreContent {
    pub backend: Backend,
    pub lang: Lang,
}

fn source(s: &str) -> Source {
    Source::parse(s).unwrap_or(Source::Modrinth)
}

/// Core query for some filters.
pub fn query(f: &Filters, offset: u32) -> ContentQuery {
    ContentQuery {
        source: source(&f.source),
        kind: ContentKind::parse(&f.kind).unwrap_or(ContentKind::Mod),
        text: f.text.trim().to_owned(),
        mc: f.mc.clone(),
        loader: f.query_loader().and_then(LoaderKind::parse),
        offset,
        limit: content::PAGE,
        sort: SortOrder::parse(&f.sort).unwrap_or_default(),
    }
}

/// Bedrock query for some filters: the CurseForge class of its type, with no version or
/// loader.
pub fn bedrock_query(f: &Filters, offset: u32) -> BedrockQuery {
    BedrockQuery {
        class: BedrockClass::parse(&f.kind).unwrap_or_default(),
        text: f.text.trim().to_owned(),
        sort: SortOrder::parse(&f.sort).unwrap_or_default(),
        offset,
        limit: content::PAGE,
    }
}

/// A Bedrock project like the others: its class is its type and it carries its page.
fn bedrock_project(p: lcore::bedrock::curseforge::BedrockProject, asked: BedrockClass) -> Project {
    Project {
        kind: Some(p.class.unwrap_or(asked).as_str().into()),
        page_url: p.website_url.and_then(curseforge_page),
        ..Project::from(p.project)
    }
}

/// The page the API gives, only if it is CurseForge over https: it is handed to the system
/// to open, and another scheme would open anything. Otherwise, the project page does not
/// offer «Abrir página» ("Open page").
fn curseforge_page(url: String) -> Option<String> {
    let host = url
        .strip_prefix("https://")?
        .split(['/', '?', '#'])
        .next()?;
    // Nothing besides a host name: a `\` or an `@` makes another parser see another host.
    if !host
        .bytes()
        .all(|b| matches!(b, b'a'..=b'z' | b'0'..=b'9' | b'.' | b'-'))
    {
        return None;
    }
    (host == "curseforge.com" || host.ends_with(".curseforge.com")).then_some(url)
}

/// Modrinth gives the versions of a project's mod and of its datapack together: for a datapack,
/// only its own, each with the file that the core installs (a version without it is not offered).
fn of_datapack(q: &VersionsQuery, mut versions: Vec<ContentVersion>) -> Vec<ContentVersion> {
    if q.loader.as_deref() == Some("datapack") && source(&q.source) == Source::Modrinth {
        versions.retain_mut(|v| {
            v.files = v
                .file_for(ContentKind::Datapack)
                .cloned()
                .into_iter()
                .collect();
            !v.files.is_empty() && v.loaders.iter().any(|l| l == "datapack")
        });
    }
    versions
}

/// The file the core would install for a Bedrock project (the same `pick_best` it uses
/// when installing without a version), or the error that the author does not allow
/// downloading it from other apps.
async fn bedrock_pick(
    core: &lcore::Core,
    lang: &str,
    project: &str,
    title: &str,
) -> Result<Option<String>, Failure> {
    let versions = core
        .bedrock_content_versions(project)
        .await
        .map_err(|e| Failure::new(lang, &e))?;
    let Some(best) = lcore::content::pick_best(versions) else {
        // No files: let the core say why.
        return Ok(None);
    };
    let file = best
        .primary_file()
        .map(|f| (f.url.is_empty(), f.filename.clone()));
    match file {
        Some((true, filename)) => Err(Failure {
            kind: "invalid_input".into(),
            cause: Some(content::DOWNLOAD_BLOCKED.into()),
            message: content::message(lang, "contentBlocked", &[("name", title)]),
            detail: format!(
                "invalid_input: {project} ({filename}): CurseForge gives no download URL"
            ),
        }),
        _ => Ok(Some(best.id)),
    }
}

/// Result of an installation: new dependencies and those that could not be installed, are disabled
/// or do not fit. The core's `skipped` is what was already there.
pub fn outcome(o: &lcore::content::InstallOutcome, project: &str) -> Outcome {
    Outcome {
        new_dependencies: o
            .installed
            .iter()
            .filter(|i| i.dependency && i.project_id != project)
            .count(),
        skipped: o.missing_dependencies,
        ..Default::default()
    }
}

impl ContentActions for CoreContent {
    fn search(&self, f: &Filters, offset: u32, generation: u64) {
        let (core, lang, f) = (self.backend.core.clone(), self.lang.clone(), f.clone());
        self.backend.rt.spawn(async move {
            let r = match f.edition {
                Edition::Bedrock => {
                    let q = bedrock_query(&f, offset);
                    core.bedrock_search_content(&q).await.map(|p| Page {
                        items: p
                            .items
                            .into_iter()
                            .map(|x| bedrock_project(x, q.class))
                            .collect(),
                        total: p.total,
                    })
                }
                Edition::Horizon => core
                    .content()
                    .search_horizon(&query(&f, offset), f.instance.as_deref())
                    .await
                    .map(|p| Page {
                        items: p.items.into_iter().map(Into::into).collect(),
                        total: p.total,
                    }),
                Edition::Java => core.search_content(&query(&f, offset)).await.map(|p| Page {
                    items: p.items.into_iter().map(Into::into).collect(),
                    total: p.total,
                }),
            }
            .map_err(|e| Failure::new(&lang.get(), &e));
            content::post(move |c| c.page(generation, r));
        });
    }

    fn versions(&self, q: &VersionsQuery, seq: u64) {
        let (core, lang, q) = (self.backend.core.clone(), self.lang.clone(), q.clone());
        self.backend.rt.spawn(async move {
            let loader = q.loader.as_deref().and_then(LoaderKind::parse);
            let r = match q.edition {
                Edition::Bedrock => core.bedrock_content_versions(&q.project).await,
                Edition::Horizon => {
                    core.content()
                        .versions_horizon(&q.project, q.instance.as_deref(), q.mc.as_deref())
                        .await
                }
                Edition::Java => core
                    .content_versions(source(&q.source), &q.project, q.mc.as_deref(), loader)
                    .await
                    .map(|v| of_datapack(&q, v)),
            }
            .map(|v| v.into_iter().map(Into::into).collect())
            .map_err(|e| Failure::new(&lang.get(), &e));
            content::post(move |c| c.versions_loaded(seq, r));
        });
    }

    fn install(&self, r: &InstallRequest) {
        let (core, lang, r) = (self.backend.core.clone(), self.lang.clone(), r.clone());
        self.backend.rt.spawn(async move {
            let out = if r.edition == Edition::Bedrock {
                install_bedrock(&core, &lang, &r).await
            } else if let (Some(file), Some(version)) = (&r.replaces, &r.version) {
                core.change_content_version(&r.instance_id, file, version)
                    .await
                    .map(|(done, added)| Outcome {
                        new_dependencies: added.len(),
                        skipped: done.missing_dependencies,
                        updated_to: Some(done.to_version),
                        ..Default::default()
                    })
                    .map_err(|e| Failure::new(&lang.get(), &e))
            } else {
                core.install_content(
                    &r.instance_id,
                    source(&r.source),
                    &r.project,
                    r.version.as_deref(),
                    r.world.as_deref(),
                )
                .await
                .map(|o| outcome(&o, &r.project))
                .map_err(|e| Failure::new(&lang.get(), &e))
            };
            content::post(move |c| c.install_done(&r, out));
        });
    }

    fn load_installed(&self, instance_id: &str) {
        let (core, id) = (self.backend.core.clone(), instance_id.to_owned());
        self.backend.rt.spawn(async move {
            // Bedrock does not record which project each pack comes from: there is no «Instalado»
            // ("Installed").
            if is_bedrock(&core, &id).await {
                content::post(move |c| c.installed_loaded(&id, Vec::new()));
                return;
            }
            let list = match core.list_content(&id).await {
                Ok(l) => l
                    .into_iter()
                    .map(|x| Installed { project_id: x.project_id, version_id: x.version_id, version_number: x.version_number, kind: x.kind.as_str().into(), file: x.file })
                    .collect(),
                Err(e) => {
                    tracing::warn!(error = %e, instance = %id, "no se pudo leer el contenido instalado");
                    Vec::new()
                }
            };
            content::post(move |c| c.installed_loaded(&id, list));
        });
    }

    fn load_worlds(&self, instance_id: &str) {
        let (core, id) = (self.backend.core.clone(), instance_id.to_owned());
        self.backend.rt.spawn(async move {
            let list = if is_bedrock(&core, &id).await {
                bedrock_worlds(&core, &id).await
            } else {
                core.list_world_names(&id).await.unwrap_or_default()
            };
            content::post(move |c| c.worlds_loaded(&id, list));
        });
    }

    fn load_releases(&self) {
        let core = self.backend.core.clone();
        self.backend.rt.spawn(async move {
            match core.version_manifest().await {
                Ok(m) => {
                    let list = m
                        .versions
                        .into_iter()
                        .filter(|v| v.kind == "release")
                        .map(|v| v.id)
                        .collect();
                    content::post(move |c| c.releases_loaded(list));
                }
                Err(e) => {
                    tracing::warn!(error = %e, "no se pudo leer la lista de versiones");
                    content::post(|c| c.releases_failed());
                }
            }
        });
    }

    fn load_icon(&self, url: &str, scale: f32) {
        let (core, url) = (self.backend.core.clone(), url.to_owned());
        self.backend.rt.spawn(async move {
            let bytes = crate::media::cached_image(&core, &url).await;
            // Decoding and scaling to what is painted is costly: off the UI thread.
            let icon = tokio::task::spawn_blocking(move || {
                bytes
                    .as_deref()
                    .and_then(content::decode_icon)
                    .and_then(|src| content::scale_icon_px(src, scale))
            })
            .await
            .ok()
            .flatten();
            content::post(move |c| c.icon_scaled(&url, icon));
        });
    }

    fn pick_modpack(&self, filter_label: &str) {
        let label = filter_label.to_owned();
        self.backend.rt.spawn(async move {
            let f = rfd::AsyncFileDialog::new()
                .add_filter(label, &crate::backend::both_cases(&["mrpack", "zip"]))
                .pick_file()
                .await;
            let path = f.map(|h| h.path().display().to_string());
            content::post(move |c| c.modpack_picked(path));
        });
    }

    fn install_modpack(&self, source: &str, sha1: Option<&str>, name: Option<&str>, attempt: u64) {
        let (backend, lang, source, name) = (
            self.backend.clone(),
            self.lang.clone(),
            source.to_owned(),
            name.map(str::to_owned),
        );
        let sha1 = sha1.map(str::to_owned);
        self.backend.rt.spawn(async move {
            let r = backend
                .core
                .install_modpack_sha1(&source, name, sha1.as_deref())
                .await
                .map(|m| ModpackDone {
                    instance: Record::from(m.instance),
                    files_total: m.files_total as u32,
                    files_downloaded: m.files_downloaded as u32,
                    warnings: m.warnings.into_iter().collect(),
                })
                .map_err(|e| Failure::new(&lang.get(), &e));
            // La instancia nueva aparece en la lista.
            if r.is_ok() {
                backend.load();
            }
            content::post(move |c| c.modpack_done(attempt, r));
        });
    }

    fn editions(&self) -> bool {
        true
    }

    fn open_page(&self, url: &str) {
        if let Err(e) = webbrowser::open(url) {
            tracing::warn!(error = %e, "no se pudo abrir la página del proyecto");
        }
    }
}

async fn is_bedrock(core: &lcore::Core, id: &str) -> bool {
    core.find_instance(id)
        .await
        .is_ok_and(|i| i.game.loader == LoaderKind::Bedrock)
}

/// Worlds of a Bedrock instance as (id, name): the id (`minecraftWorlds/<folder>`) is the
/// one `world` accepts when installing. Without the engine's folder, none.
async fn bedrock_worlds(core: &lcore::Core, id: &str) -> Vec<(String, String)> {
    let Ok(inst) = core.find_instance(id).await else {
        return Vec::new();
    };
    core.bedrock_list_content(&inst)
        .await
        .map(|l| {
            l.into_iter()
                .filter(|c| c.kind == ContentType::World)
                .map(|c| (c.file, c.name))
                .collect()
        })
        .unwrap_or_default()
}

/// Installs a CurseForge project into a Bedrock instance. Without a version, the one the
/// core would choose; if the author does not allow downloading it from other apps, the
/// error that leads to their page.
async fn install_bedrock(
    core: &lcore::Core,
    lang: &Lang,
    r: &InstallRequest,
) -> Result<Outcome, Failure> {
    let fail = |e: lcore::Error| Failure::new(&lang.get(), &e);
    let inst = core.find_instance(&r.instance_id).await.map_err(fail)?;
    let version = match &r.version {
        Some(v) => Some(v.clone()),
        None => bedrock_pick(core, &lang.get(), &r.project, &r.project_title).await?,
    };
    let out = match core
        .bedrock_install_content(
            &inst,
            &[r.project.as_str()],
            version.as_deref(),
            r.world.as_deref(),
            false,
        )
        .await
    {
        Ok(o) => o,
        Err(e) => {
            let missing = bedrock_content::data_folder_missing(core, &inst, &e).await;
            return Err(bedrock_content::failure(&lang.get(), &e, missing));
        }
    };
    Ok(bedrock_outcome(out.projects.iter().map(|p| &p.report)))
}

/// Result of a Bedrock installation. A pack that was already there is not a failure.
fn bedrock_outcome<'a>(reports: impl Iterator<Item = &'a ImportReport>) -> Outcome {
    Outcome {
        skipped_packs: reports
            .flat_map(|r| &r.skipped)
            .filter(|s| !s.already)
            .count(),
        ..Default::default()
    }
}

#[cfg(test)]
mod tests {
    use lcore::bedrock::content::Skipped;
    use lcore::content::VersionFile;

    use super::*;

    fn installed_x(
        skipped: Vec<lcore::content::SkippedItem>,
        missing_dependencies: usize,
    ) -> lcore::content::InstallOutcome {
        lcore::content::InstallOutcome {
            instance_id: "survival".into(),
            dry_run: false,
            installed: vec![lcore::content::InstalledItem {
                kind: ContentKind::Mod,
                project_id: "X".into(),
                project_name: "X".into(),
                version_id: "v-x".into(),
                version_number: "1.0.0".into(),
                file: "x.jar".into(),
                dependency: false,
                already_present: false,
            }],
            skipped,
            warnings: Vec::new(),
            missing_dependencies,
        }
    }

    #[test]
    fn a_dependency_that_could_not_be_installed_is_said() {
        let o = installed_x(Vec::new(), 1);
        let toast = content::install_toast("en", "X", "Survival", &outcome(&o, "X"));
        let text = "X installed in Survival, but 1 mod is missing, disabled or not compatible";
        assert_eq!(toast, (text.to_owned(), true));
    }

    /// `skipped` of a new mod: its dependencies that were already there.
    #[test]
    fn a_dependency_already_installed_is_not_a_problem() {
        let o = installed_x(
            vec![lcore::content::SkippedItem {
                project_id: "P7dR8mSH".into(),
                project_name: Some("Fabric API".into()),
                reason: "already installed".into(),
            }],
            0,
        );
        let toast = content::install_toast("en", "X", "Survival", &outcome(&o, "X"));
        assert_eq!(toast, ("X installed in Survival".to_owned(), false));
    }

    /// Installing an add-on again, to activate it in a world, finds its packs there.
    #[test]
    fn only_the_packs_that_failed_are_a_problem() {
        let toast = |already| {
            let report = ImportReport {
                skipped: vec![Skipped {
                    name: "Texturas".into(),
                    reason: String::new(),
                    already,
                }],
                ..Default::default()
            };
            content::install_toast(
                "en",
                "X",
                "Bedrock",
                &bedrock_outcome([&report].into_iter()),
            )
        };
        assert_eq!(toast(true), ("X installed in Bedrock".to_owned(), false));
        let text = "X installed in Bedrock, but 1 pack couldn’t be installed";
        assert_eq!(toast(false), (text.to_owned(), true));
    }

    #[test]
    fn consulta_del_nucleo() {
        let f = Filters {
            source: "curseforge".into(),
            kind: "shader".into(),
            text: "  bsl ".into(),
            mc: Some("1.21.4".into()),
            loader: Some("fabric".into()),
            sort: "downloads".into(),
            ..Default::default()
        };
        let q = query(&f, 40);
        assert_eq!(q.source, Source::CurseForge);
        assert_eq!(q.kind, ContentKind::Shader);
        assert_eq!(q.text, "bsl");
        assert_eq!(q.loader, None, "los shaders no filtran por loader");
        assert_eq!((q.offset, q.limit), (40, content::PAGE));
        assert_eq!(q.sort, SortOrder::Downloads);
        let q = query(
            &Filters {
                loader: Some("quilt".into()),
                ..Default::default()
            },
            0,
        );
        assert_eq!(q.loader, Some(LoaderKind::Quilt));
    }

    #[test]
    fn the_page_of_a_datapack_does_not_offer_the_mod_of_its_project() {
        let file = |name: &str, primary: bool| VersionFile {
            filename: name.into(),
            url: String::new(),
            sha1: None,
            sha256: None,
            size: 1,
            primary,
            fallback_url: false,
        };
        let version = |id: &str, loader: &str, files: Vec<VersionFile>| ContentVersion {
            source: Source::Modrinth,
            id: id.into(),
            project_id: "BOTH".into(),
            name: String::new(),
            version_number: String::new(),
            mc_versions: Vec::new(),
            loaders: vec![loader.into()],
            release: lcore::content::ReleaseType::Release,
            date_published: String::new(),
            files,
            dependencies: Vec::new(),
        };
        let shown = |loader: &str| -> Vec<(String, String)> {
            let q = VersionsQuery {
                edition: Edition::Java,
                source: "modrinth".into(),
                project: "BOTH".into(),
                mc: None,
                loader: Some(loader.into()),
                instance: None,
            };
            let all = vec![
                version("mod", "fabric", vec![file("m.jar", true)]),
                version("jar", "datapack", vec![file("j.jar", true)]),
                version(
                    "both",
                    "datapack",
                    vec![file("b.jar", true), file("b.zip", false)],
                ),
            ];
            of_datapack(&q, all)
                .into_iter()
                .map(|v| (v.id.clone(), v.primary_file().unwrap().filename.clone()))
                .collect()
        };
        let is = |id: &str, file: &str| (id.to_owned(), file.to_owned());
        // Without a `.zip` there is no datapack to install.
        assert_eq!(shown("datapack"), [is("both", "b.zip")]);
        assert_eq!(
            shown("fabric"),
            [is("mod", "m.jar"), is("jar", "j.jar"), is("both", "b.jar")],
            "filtered by the core"
        );
    }

    #[test]
    fn solo_se_abre_la_pagina_de_curseforge_por_https() {
        for ok in [
            "https://www.curseforge.com/minecraft-bedrock/addons/muebles",
            "https://curseforge.com/x",
        ] {
            assert_eq!(curseforge_page(ok.into()).as_deref(), Some(ok));
        }
        for no in [
            "http://www.curseforge.com/x",
            "file:///etc/passwd",
            "javascript:alert(1)",
            "https://www.curseforge.com.evil.example/x",
            "https://www.curseforge.com@evil.example/x",
            "https://evilcurseforge.com/x",
            "https://evil.example\\.curseforge.com/x",
            "https://www.curseforge.com:8443@evil.example/x",
            "https://www.curseforge.com%2f.evil.example/x",
        ] {
            assert_eq!(curseforge_page(no.into()), None, "{no}");
        }
    }

    #[test]
    fn bedrock_busca_la_clase_de_su_tipo() {
        let f = Filters {
            edition: Edition::Bedrock,
            kind: "texture".into(),
            text: " casa ".into(),
            sort: "downloads".into(),
            ..Default::default()
        }
        .normalized();
        let q = bedrock_query(&f, 20);
        assert_eq!(q.class.curseforge_class(), 6929);
        assert_eq!((q.text.as_str(), q.offset), ("casa", 20));
        assert_eq!(q.sort, SortOrder::Downloads);
        for (kind, class) in [("addon", 4984), ("world", 6913)] {
            let f = Filters {
                kind: kind.into(),
                ..f.clone()
            };
            assert_eq!(bedrock_query(&f, 0).class.curseforge_class(), class);
        }
    }
}
