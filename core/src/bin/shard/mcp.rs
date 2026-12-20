//! `shard mcp`: servidor MCP por stdio. Ofrece unas pocas herramientas
//! gruesas sobre el núcleo (no un espejo de cada subcomando) y la skill
//! `shard` como recurso. Las que cambian una instancia existente se marcan con
//! `destructiveHint` y, en Java y Horizon, casi todas hacen un backup antes; cada
//! descripción dice cuáles no. Todo lo que lee la IA (descripciones, parámetros,
//! instrucciones, recursos, etiquetas de backup y los errores que arma este
//! archivo) va en inglés; `core/tests/mcp.rs` lo comprueba.

use lcore::backup::{BackupEntry, BackupRequest, RestoreMode};
use lcore::bedrock::curseforge::{BedrockClass, BedrockQuery};
use lcore::content::{ContentKind, ContentQuery, SortOrder, Source};
use lcore::instance::{Edition, GameVersion, LoaderKind, NewInstance};
use lcore::launch::LaunchOptions;
use lcore::logs::LogSource;
use lcore::{Core, Error};
use std::sync::Arc;

use rmcp::handler::server::router::tool::ToolRouter;
use rmcp::handler::server::tool::ToolCallContext;
use rmcp::handler::server::wrapper::Parameters;
use rmcp::model::{
    CallToolRequestParams, CallToolResponse, CallToolResult, ContentBlock, Implementation,
    ListResourcesResult, PaginatedRequestParams, ReadResourceRequestParams, ReadResourceResponse,
    ReadResourceResult, Resource, ResourceContents, ServerCapabilities, ServerConfig,
};
use rmcp::service::RequestContext;
use rmcp::{
    ErrorData, RoleServer, ServerHandler, ServiceExt, schemars, tool, tool_handler, tool_router,
};
use serde::{Deserialize, Serialize};
use tokio::sync::RwLock;

use crate::SKILL_MD;

/// URI de la skill como recurso.
pub const SKILL_URI: &str = "shard://skill/SKILL.md";

type ToolResult = Result<CallToolResult, ErrorData>;

/// Sirve por stdin/stdout hasta que el cliente cierra. Si cierra con
/// herramientas en curso, espera a que terminen antes de volver.
pub async fn serve(core: Core) -> lcore::Result<()> {
    let to_err = |e: String| Error::Io {
        path: "<stdio>".into(),
        source: std::io::Error::other(e),
    };
    let shard = Shard::new(core);
    let busy = shard.busy.clone();
    let service = shard
        .serve(rmcp::transport::stdio())
        .await
        .map_err(|e| to_err(e.to_string()))?;
    let r = service.waiting().await;
    // rmcp solo espera 5 s a las llamadas en vuelo; al salir del proceso se
    // cortarían a medias (un mod a medio instalar, una instancia a medias).
    let _ = busy.write().await;
    r.map_err(|e| to_err(e.to_string()))?;
    Ok(())
}

#[derive(Clone)]
pub struct Shard {
    core: Core,
    tool_router: ToolRouter<Shard>,
    /// Cada llamada a una herramienta lo toma para leer mientras dura.
    busy: Arc<RwLock<()>>,
}

/// Resultado correcto: el JSON del valor, como en `shard --json`.
fn ok<T: Serialize>(value: &T) -> ToolResult {
    let text = serde_json::to_string_pretty(value)
        .map_err(|e| ErrorData::internal_error(e.to_string(), None))?;
    Ok(CallToolResult::success(vec![ContentBlock::text(text)]))
}

/// Un error del núcleo, con el backup hecho antes si la operación falló
/// después de hacerlo.
struct Failed {
    error: Error,
    backup: Option<BackupEntry>,
}

impl From<Error> for Failed {
    fn from(error: Error) -> Self {
        Failed {
            error,
            backup: None,
        }
    }
}

impl Failed {
    /// La operación falló a medias: `backup` permite volver atrás.
    fn after(backup: &BackupEntry) -> impl FnOnce(Error) -> Failed + '_ {
        move |error| Failed {
            error,
            backup: Some(backup.clone()),
        }
    }
}

/// Un error del núcleo es un resultado de herramienta con `isError` (el
/// modelo lo lee y puede corregirse), con el mismo JSON que la CLI, más
/// `backup` si se llegó a hacer uno.
fn fail(f: Failed) -> ToolResult {
    let e = f.error;
    let mut body = super::error_body(&e);
    if let Some(backup) = f.backup {
        body["backup"] = serde_json::json!(backup);
    }
    Ok(CallToolResult::error(vec![ContentBlock::text(
        body.to_string(),
    )]))
}

fn done<T: Serialize>(r: lcore::Result<T>) -> ToolResult {
    done_after(r.map_err(Failed::from))
}

/// Como `done`, para las herramientas que hacen un backup antes de cambiar algo.
fn done_after<T: Serialize>(r: Result<T, Failed>) -> ToolResult {
    match r {
        Ok(v) => ok(&v),
        Err(f) => fail(f),
    }
}

// Los comentarios `///` de los argumentos son la `description` de cada parámetro en
// `tools/list` (schemars): van en inglés, como todo lo que lee la IA en el MCP. Los
// conjuntos cerrados se anuncian con `enum` solo en el esquema; el servidor sigue
// aceptando lo de antes (mayúsculas en loaders y motores, el alias `bedrock`…).

/// Descripción del parámetro `instance`, igual en todas las herramientas.
macro_rules! instance_doc {
    () => {
        "Instance id from list_instances, e.g. \"my-fabric-pack\". A unique name or id prefix \
         also works."
    };
}

#[derive(Deserialize, schemars::JsonSchema)]
pub struct InstanceArg {
    #[doc = instance_doc!()]
    pub instance: String,
}

#[derive(Deserialize, schemars::JsonSchema)]
pub struct DiagnoseArgs {
    #[doc = instance_doc!()]
    pub instance: String,
    /// How many lines from the end of latest.log to include.
    #[serde(default)]
    #[schemars(extend("default" = 150))]
    pub log_lines: Option<usize>,
}

/// Which game the content is for.
#[derive(Clone, Copy, PartialEq, Eq, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum ContentEdition {
    /// Minecraft Java, also for Horizon instances: Modrinth or the Horizon registry.
    Java,
    /// Minecraft Bedrock: CurseForge, with the user's CurseForge key.
    Bedrock,
}

#[derive(Deserialize, schemars::JsonSchema)]
pub struct SearchArgs {
    /// Words to search for in names, summaries and tags, e.g. "minimap" or "sodium"; ""
    /// lists everything.
    pub query: String,
    /// Content type. Java and Horizon: `mod` (default), `resourcepack`, `shader`, `datapack`
    /// or `modpack` (modpacks only on Modrinth). Bedrock: `addon` (default), `texture` or
    /// `world`. Example: "texture".
    #[serde(default)]
    #[schemars(extend(
        "enum" = [
            "mod",
            "resourcepack",
            "shader",
            "datapack",
            "modpack",
            "addon",
            "texture",
            "world",
            null
        ]
    ))]
    pub kind: Option<String>,
    /// Which game's content to search: `java` (Modrinth or the Horizon registry, see
    /// `source`) or `bedrock` (CurseForge add-ons, textures and worlds; needs the user's
    /// CurseForge key). Default: the edition of `instance`, or `java` without one. Example:
    /// "bedrock".
    #[serde(default)]
    pub edition: Option<ContentEdition>,
    /// Take the Minecraft version and loader from this instance (id from list_instances).
    /// `mc` and `loader` override them. A Bedrock instance searches Bedrock content; a
    /// Horizon instance picks source "horizon" and only lists what its Horizon build loads.
    #[serde(default)]
    pub instance: Option<String>,
    /// Minecraft version to filter by, e.g. "1.21.1". Overrides the instance's.
    #[serde(default)]
    pub mc: Option<String>,
    /// Mod loader to filter by; overrides the instance's. Only applies to mods and modpacks,
    /// and source "horizon" ignores it.
    #[serde(default)]
    #[schemars(extend("enum" = ["fabric", "quilt", "forge", "neoforge", null]))]
    pub loader: Option<String>,
    /// Where to search Java and Horizon content: "modrinth" or "horizon" (the official
    /// Horizon mod registry: Horizon mods, shaders, resource packs and data packs). Default:
    /// "horizon" when `instance` is a Horizon instance, else "modrinth". Not for Bedrock,
    /// which always uses CurseForge.
    #[serde(default)]
    #[schemars(extend("enum" = ["modrinth", "horizon", null]))]
    pub source: Option<String>,
    /// Maximum number of results; values outside 1-50 are clamped.
    #[serde(default)]
    #[schemars(extend("default" = 10))]
    pub limit: Option<u32>,
}

#[derive(Deserialize, schemars::JsonSchema)]
pub struct CreateArgs {
    /// Display name of the new instance, e.g. "Survival 1.21". The `id` is derived from it.
    pub name: String,
    /// Which game the instance runs. It decides which other fields apply: Java takes `mc`,
    /// `loader` and `loader_version`; Bedrock takes `engine` and `build`; Horizon takes `build`.
    #[serde(default)]
    #[schemars(extend("enum" = ["java", "bedrock", "horizon", null], "default" = "java"))]
    pub edition: Option<String>,
    /// Minecraft version, e.g. "1.21.1". Required for Java; not allowed for Bedrock or Horizon.
    #[serde(default)]
    pub mc: Option<String>,
    /// Bedrock only: engine that runs the game (see engines_status). Default: this system's
    /// engine (Microsoft Store on Windows, BedrockOnLinux on Linux, Blockintosh on macOS).
    #[serde(default)]
    #[schemars(extend(
        "enum" = ["windows_store", "bedrock_on_linux", "blockintosh", "mcpelauncher", null]
    ))]
    pub engine: Option<String>,
    // Alias antiguo de `edition: "bedrock"` con ese motor: se sigue aceptando, pero no sale
    // en el esquema (`edition` + `engine` dicen lo mismo).
    #[serde(default)]
    #[schemars(skip)]
    pub bedrock: Option<String>,
    /// Bedrock: game version to use, e.g. "preview" (default: whatever the engine has).
    /// Horizon: "latest" (default) or a release tag. Not allowed for Java.
    #[serde(default)]
    pub build: Option<String>,
    /// Java only: mod loader. "vanilla" means no mods.
    #[serde(default)]
    #[schemars(extend(
        "enum" = ["vanilla", "fabric", "quilt", "forge", "neoforge", null],
        "default" = "vanilla"
    ))]
    pub loader: Option<String>,
    /// Java only: loader version, e.g. "0.16.9" for Fabric. Default: the newest stable one.
    #[serde(default)]
    pub loader_version: Option<String>,
}

#[derive(Deserialize, schemars::JsonSchema)]
pub struct ListArgs {
    /// Only return instances of this exact edition (lowercase); omit it to list all editions.
    #[serde(default)]
    #[schemars(extend("enum" = ["java", "bedrock", "horizon", null]))]
    pub edition: Option<String>,
}

#[derive(Deserialize, schemars::JsonSchema)]
pub struct LaunchArgs {
    /// Instance to open (id from list_instances). Required unless `edition` is given.
    #[serde(default)]
    pub instance: Option<String>,
    /// Without `instance`: open the most recently played instance of this edition. With
    /// `instance`: must be that instance's edition.
    #[serde(default)]
    #[schemars(extend("enum" = ["java", "bedrock", "horizon", null]))]
    pub edition: Option<String>,
}

#[derive(Deserialize, schemars::JsonSchema)]
pub struct EnginesArgs {
    /// Only engines of this edition; omit it for both. Java has no engines.
    #[serde(default)]
    #[schemars(extend("enum" = ["bedrock", "horizon", null]))]
    pub edition: Option<String>,
    /// A Bedrock engine id: return the game versions that engine lets you pick (for
    /// create_instance `build`) instead of the engine list. Only bedrock_on_linux offers a
    /// choice; the others return an empty list.
    #[serde(default)]
    #[schemars(extend(
        "enum" = ["windows_store", "bedrock_on_linux", "blockintosh", "mcpelauncher", null]
    ))]
    pub engine: Option<String>,
}

#[derive(Deserialize, schemars::JsonSchema)]
pub struct InstallEngineArgs {
    /// Engine to install; "horizon" installs a Horizon build (pick it with `build`).
    #[schemars(extend("enum" = ["bedrock_on_linux", "blockintosh", "horizon"]))]
    pub engine: String,
    /// Horizon only: "latest" (default) or a release tag, as listed in engines_status `builds`.
    #[serde(default)]
    pub build: Option<String>,
    /// Horizon only: check what would be downloaded without installing anything.
    #[serde(default)]
    #[schemars(extend("default" = false))]
    pub dry_run: Option<bool>,
}

#[derive(Deserialize, schemars::JsonSchema)]
pub struct InstallArgs {
    #[doc = instance_doc!()]
    pub instance: String,
    /// Java: Modrinth project slugs or ids, e.g. ["sodium", "fabric-api"]; dependencies are
    /// added on their own. Horizon: ids from the Horizon registry, e.g. ["additional_lights"].
    /// Projects already installed are skipped. Bedrock: CurseForge project ids or slugs from
    /// search_content, e.g. ["123456"].
    pub projects: Vec<String>,
    /// Only return the plan (`installed`, `skipped`, `warnings`): no backup, no changes.
    #[serde(default)]
    #[schemars(extend("default" = false))]
    pub dry_run: bool,
    /// Bedrock only: world (folder id or exact name) where the installed packs are turned on.
    /// Default: none, the packs are installed but not turned on. Example: "Survival".
    #[serde(default)]
    pub world: Option<String>,
}

#[derive(Deserialize, schemars::JsonSchema)]
pub struct DryRunArgs {
    #[doc = instance_doc!()]
    pub instance: String,
    /// Only list `updates`; `applied` stays empty and nothing is backed up or changed.
    #[serde(default)]
    #[schemars(extend("default" = false))]
    pub dry_run: bool,
}

#[derive(Deserialize, schemars::JsonSchema)]
pub struct ModpackArgs {
    /// Local path or https URL of a Modrinth .mrpack or a CurseForge modpack zip, e.g.
    /// "/home/me/Downloads/pack.mrpack".
    pub source: String,
    /// Name for the new instance. Default: the pack's own name.
    #[serde(default)]
    pub name: Option<String>,
    /// Only read the pack and return what would be installed; creates nothing.
    #[serde(default)]
    #[schemars(extend("default" = false))]
    pub dry_run: bool,
}

#[derive(Deserialize, schemars::JsonSchema)]
pub struct ToggleArgs {
    #[doc = instance_doc!()]
    pub instance: String,
    /// Content item as listed in instance_details `content[].file`, e.g. "sodium.jar"
    /// (Java) or "resource_packs/Textures_55555555" (Bedrock).
    pub file: String,
    /// true to enable the item, false to disable it.
    pub enabled: bool,
    /// Bedrock only, and required there: the world where the pack is enabled or disabled,
    /// by folder or display name, e.g. "My World". Not allowed for Java or Horizon.
    #[serde(default)]
    pub world: Option<String>,
}

#[derive(Deserialize, schemars::JsonSchema)]
pub struct ImportArgs {
    #[doc = instance_doc!()]
    pub instance: String,
    /// Path of a local file. Java and Horizon: a .zip resource pack or a .hshader shader.
    /// Bedrock: .mcpack, .mcaddon, .mcworld, .mctemplate or .zip.
    pub path: String,
    /// Bedrock only: world (folder or display name) where the imported packs are left
    /// active. Not allowed for Java or Horizon.
    #[serde(default)]
    pub world: Option<String>,
}

#[derive(Deserialize, schemars::JsonSchema)]
pub struct RemoveArgs {
    #[doc = instance_doc!()]
    pub instance: String,
    /// Content item to delete, as listed in instance_details `content[].file`, e.g.
    /// "sodium.jar" (Java) or "resource_packs/Textures_55555555" (Bedrock).
    pub file: String,
}

#[derive(Deserialize, schemars::JsonSchema)]
pub struct FixArgs {
    #[doc = instance_doc!()]
    pub instance: String,
    /// `id` of a diagnosis returned by diagnose whose `fix` is not null.
    pub diagnosis_id: String,
}

#[derive(Deserialize, schemars::JsonSchema)]
pub struct RestoreArgs {
    #[doc = instance_doc!()]
    pub instance: String,
    /// Backup id, e.g. "backup-1734500000": from instance_details `backups[].id`, from
    /// create_backup, or the `backup.id` another tool returned.
    pub backup_id: String,
    /// Restore only the worlds (saves/) and keep the rest as it is now. By default the
    /// whole game folder is restored.
    #[serde(default)]
    #[schemars(extend("default" = false))]
    pub worlds_only: bool,
}

#[derive(Deserialize, schemars::JsonSchema)]
pub struct BackupArgs {
    #[doc = instance_doc!()]
    pub instance: String,
    /// Short note stored with the backup, e.g. "before editing options.txt".
    #[serde(default)]
    pub label: Option<String>,
}

/// `edition` de los argumentos; el error va en inglés, como todo lo que arma el MCP (el
/// `parse_edition` de la CLI habla a personas, en español).
fn edition(s: &str) -> lcore::Result<Edition> {
    Edition::parse(s).ok_or_else(|| {
        Error::InvalidInput(format!(
            "unknown edition \"{s}\": use java, bedrock or horizon"
        ))
    })
}

/// Un cambio hecho después de un backup.
#[derive(Serialize)]
struct WithBackup<T> {
    backup: Option<BackupEntry>,
    #[serde(flatten)]
    result: T,
}

impl Shard {
    pub fn new(core: Core) -> Self {
        Self {
            core,
            tool_router: Self::tool_router(),
            busy: Arc::default(),
        }
    }

    async fn id(&self, query: &str) -> lcore::Result<String> {
        Ok(self.core.find_instance(query).await?.id)
    }

    async fn backup(&self, id: &str, label: &str) -> lcore::Result<BackupEntry> {
        self.core
            .create_backup(
                id,
                BackupRequest {
                    label: Some(label.to_owned()),
                    pinned: false,
                    automatic: false,
                },
            )
            .await
    }
}

// Cada descripción, en inglés y en este orden: qué hace; cuándo usarla y qué hermana
// usar si no; qué devuelve (lo que la siguiente herramienta necesita); efectos (escribe,
// backup, red, juego abierto). Las cuatro anotaciones van explícitas en todas.
#[tool_router]
impl Shard {
    #[tool(
        title = "List instances",
        description = "Lists the Minecraft instances Shard manages, of every edition unless \
                       `edition` is given. Call it first to get the `id` every other tool \
                       takes as `instance`; use instance_details for one instance's content \
                       and backups. Returns an array of {id, name, edition, game: {mc, \
                       loader, loader_version}, last_played, ...}. If two ids differ only in \
                       letter case, a second text block {\"warnings\": [...]} names them. \
                       Read-only, local.",
        annotations(
            read_only_hint = true,
            destructive_hint = false,
            idempotent_hint = true,
            open_world_hint = false
        )
    )]
    async fn list_instances(&self, Parameters(a): Parameters<ListArgs>) -> ToolResult {
        let edition = match a.edition.as_deref().map(edition).transpose() {
            Ok(e) => e,
            Err(e) => return fail(e.into()),
        };
        let mut list = match self.core.list_instances().await {
            Ok(l) => l,
            Err(e) => return fail(e.into()),
        };
        // La lista no cambia de forma: los avisos van en otro bloque, como la línea
        // `{"warnings": [...]}` que la CLI escribe en stderr.
        let warnings: Vec<String> = lcore::instance::case_conflicts(&list)
            .iter()
            .map(|ids| lcore::instance::case_conflict_warning(ids))
            .collect();
        if let Some(e) = edition {
            list.retain(|i| i.game.loader.edition() == e);
        }
        let json = match list
            .iter()
            .map(crate::instance_json)
            .collect::<Result<Vec<_>, _>>()
        {
            Ok(j) => j,
            Err(e) => return fail(e.into()),
        };
        let mut r = ok(&json)?;
        if !warnings.is_empty() {
            r.content.push(ContentBlock::text(
                serde_json::json!({ "warnings": warnings }).to_string(),
            ));
        }
        Ok(r)
    }

    #[tool(
        title = "Show instance details",
        description = "Shows one instance in full: settings, installed content and backups. \
                       Use it to get the `file` that remove_content and set_content_enabled \
                       take and the backup `id` that restore_backup takes. Returns {instance, \
                       content, backups: [{id, created_at, label, automatic}]}. Java and \
                       Horizon `content` items: {kind, file, enabled, project_id, \
                       version_number}. Bedrock `content` items: {type, file, name, uuid, \
                       worlds (ids of the worlds where a pack is active), packs (uuids active \
                       in a world)}; if the engine's folders cannot be read, `content` is \
                       empty and `content_error` says why. Read-only, local.",
        annotations(
            read_only_hint = true,
            destructive_hint = false,
            idempotent_hint = true,
            open_world_hint = false
        )
    )]
    async fn instance_details(&self, Parameters(a): Parameters<InstanceArg>) -> ToolResult {
        let r = async {
            let instance = self.core.find_instance(&a.instance).await?;
            let backups = self.core.list_backups(&instance.id).await?;
            let mut details = serde_json::json!({
                "instance": crate::instance_json(&instance)?,
                "content": [],
                "backups": backups,
            });
            if instance.game.loader != LoaderKind::Bedrock {
                details["content"] = serde_json::json!(self.core.list_content(&instance.id).await?);
                return Ok(details);
            }
            // Bedrock guarda su contenido en la carpeta del motor, no en `game/`. Si no se
            // puede leer (motor de otro sistema, sin instalar…), la ficha sale igual, con el
            // porqué en `content_error`.
            match self.core.bedrock_list_content(&instance).await {
                Ok(c) => details["content"] = serde_json::json!(c),
                Err(e) => details["content_error"] = super::error_body(&e),
            }
            Ok(details)
        }
        .await;
        done(r)
    }

    #[tool(
        title = "Diagnose a crash",
        description = "Explains why an instance crashed or fails to start, from its last run: \
                       the doctor's diagnoses (cause, culprit mod, automatic fix if any), the \
                       latest crash report and the end of latest.log. It is not read-only for \
                       one reason: a mod bisection left half-done is undone first, \
                       re-enabling the mods and restoring the settings it changed. Use it \
                       after a failed run and before apply_fix, which takes a diagnosis `id` \
                       from here; if launch_instance itself failed, its error is the answer, \
                       and until the game runs again this shows the old run. Returns \
                       {instance_id, doctor: {healthy, diagnoses: [{id, title, explanation, \
                       culprit, fix}]}, crash_report, latest_log}. Local, no network.",
        annotations(
            read_only_hint = false,
            destructive_hint = true,
            idempotent_hint = true,
            open_world_hint = false
        )
    )]
    async fn diagnose(&self, Parameters(a): Parameters<DiagnoseArgs>) -> ToolResult {
        let r = async {
            let id = self.id(&a.instance).await?;
            let report = self.core.diagnose(&id).await?;
            let crash = self.core.read_log(&id, LogSource::Crash, 200).await?;
            let log = self
                .core
                .read_log(&id, LogSource::Latest, a.log_lines.unwrap_or(150))
                .await?;
            Ok(serde_json::json!({
                "instance_id": id,
                "doctor": report,
                "crash_report": crash,
                "latest_log": log,
            }))
        }
        .await;
        done(r)
    }

    #[tool(
        title = "Search content",
        description = "Searches for content to install. Java (the default): mods, resource \
                       packs, shaders, datapacks or modpacks on Modrinth, filtered by \
                       Minecraft version and loader, given directly or taken from an \
                       instance. Horizon (`source: \"horizon\"` or a Horizon `instance`): the \
                       official Horizon mod registry, listing only what that instance's build \
                       loads (no native mods, modpacks or revoked files). Bedrock (`edition: \
                       \"bedrock\"` or a Bedrock `instance`): add-ons, textures or worlds on \
                       CurseForge with the user's key; without a key it fails with \
                       curseforge_key_missing. Use it to choose projects for install_content; \
                       for a file already on disk use import_content. Returns {items: [{id, \
                       slug, title, description, downloads, date_modified}], offset, limit, \
                       total}, and Bedrock items also carry `type` and `website_url`; pass \
                       `slug` or `id` to install_content. A modpack result cannot be \
                       installed by slug: install_modpack needs the .mrpack file or its \
                       download URL, which the user has to provide. Read-only; needs network.",
        annotations(
            read_only_hint = true,
            destructive_hint = false,
            idempotent_hint = true,
            open_world_hint = true
        )
    )]
    async fn search_content(&self, Parameters(a): Parameters<SearchArgs>) -> ToolResult {
        let r = async {
            let inst = match &a.instance {
                Some(q) => Some(self.core.find_instance(q).await?),
                None => None,
            };
            let of_instance = inst.as_ref().map(|i| i.game.loader == LoaderKind::Bedrock);
            let bedrock = match (a.edition, of_instance) {
                (Some(e), Some(i)) if (e == ContentEdition::Bedrock) != i => {
                    return Err(Error::InvalidInput(
                        "`edition` does not match the edition of `instance`.".into(),
                    ));
                }
                (Some(e), _) => e == ContentEdition::Bedrock,
                (None, i) => i.unwrap_or(false),
            };
            let limit = a.limit.unwrap_or(10).clamp(1, 50);
            if bedrock {
                if a.mc.is_some() || a.loader.is_some() {
                    return Err(Error::InvalidInput(
                        "`mc` and `loader` do not apply to Bedrock content.".into(),
                    ));
                }
                if a.source.is_some() {
                    return Err(Error::InvalidInput(
                        "Bedrock content comes only from CurseForge: drop `source`.".into(),
                    ));
                }
                let class = match a.kind.as_deref() {
                    None => BedrockClass::Addon,
                    Some(k) => BedrockClass::parse(k).ok_or_else(|| {
                        Error::InvalidInput(format!(
                            "Unknown Bedrock kind {k:?}: use addon, texture or world."
                        ))
                    })?,
                };
                return Ok(serde_json::json!(
                    self.core
                        .bedrock_search_content(&BedrockQuery {
                            class,
                            text: a.query,
                            sort: SortOrder::Relevance,
                            offset: 0,
                            limit,
                        })
                        .await?
                ));
            }
            let kind = match a.kind.as_deref().unwrap_or("mod") {
                "mod" => ContentKind::Mod,
                "resourcepack" => ContentKind::ResourcePack,
                "shader" => ContentKind::Shader,
                "datapack" => ContentKind::Datapack,
                "modpack" => ContentKind::Modpack,
                other => {
                    return Err(Error::InvalidInput(format!(
                        "unknown kind \"{other}\": use mod, resourcepack, shader, datapack or \
                         modpack"
                    )));
                }
            };
            let mut mc = a.mc;
            let mut loader = a
                .loader
                .as_deref()
                .map(LoaderKind::parse_or_err)
                .transpose()?;
            // Un texto y no un enum de serde: un valor desconocido es un error
            // JSON de la herramienta, como los demás.
            let mut source = match a.source.as_deref() {
                None => None,
                Some("modrinth") => Some(Source::Modrinth),
                Some("horizon") => Some(Source::Horizon),
                Some(other) => {
                    return Err(Error::InvalidInput(format!(
                        "unknown source {other:?}: use \"modrinth\" or \"horizon\""
                    )));
                }
            };
            if let Some(inst) = inst {
                source = source.or(Some(Source::default_for(inst.game.loader)));
                mc = mc.or(Some(inst.game.mc));
                loader = loader.or(Some(inst.game.loader));
            }
            let source = source.unwrap_or(Source::Modrinth);
            let query = ContentQuery {
                source,
                kind,
                text: a.query,
                mc,
                loader: loader.filter(|_| kind.uses_loader()),
                offset: 0,
                limit,
                sort: SortOrder::Relevance,
            };
            let page = if source == Source::Horizon {
                self.core
                    .content()
                    .search_horizon(&query, a.instance.as_deref())
                    .await?
            } else {
                self.core.search_content(&query).await?
            };
            Ok(serde_json::json!(page))
        }
        .await;
        done::<serde_json::Value>(r)
    }

    #[tool(
        title = "Check content updates",
        description = "Lists the updates available for an instance's mods, resource packs, \
                       shaders and datapacks, without applying anything. Only files Shard \
                       knows come from Modrinth or, in a Horizon instance, from the Horizon \
                       registry are checked: not CurseForge files, local imports or Bedrock \
                       content. Use it to review updates before \
                       update_content, which applies all of them. Returns an array of {file, \
                       kind, project_id, project_name, current_version, latest: \
                       {version_number, release}}; a `latest.release` of beta or alpha can \
                       break the game. Read-only; needs network.",
        annotations(
            read_only_hint = true,
            destructive_hint = false,
            idempotent_hint = true,
            open_world_hint = true
        )
    )]
    async fn check_updates(&self, Parameters(a): Parameters<InstanceArg>) -> ToolResult {
        done(self.core.check_content_updates(&a.instance).await)
    }

    #[tool(
        title = "Show engine status",
        description = "Lists the engines that run Bedrock (Microsoft Store, BedrockOnLinux, \
                       Blockintosh, mcpelauncher) and the installed Horizon builds or, with \
                       `engine`, the game versions that Bedrock engine can pick. Use it \
                       before create_instance with edition bedrock or horizon, and to decide \
                       whether install_engine is needed; Java needs no engine. Returns an \
                       array of {edition, id, name, available (works on this system), \
                       detected (installed path and version, or null), install (how to get \
                       it: {kind: verified|store|page, url or uri}), chooses_version (takes a \
                       create_instance `build`), builds (Horizon tags)}; with `engine`, an \
                       array of {id, channel, installed}. Read-only; `engine` asks the engine \
                       itself and needs network.",
        annotations(
            read_only_hint = true,
            destructive_hint = false,
            idempotent_hint = true,
            open_world_hint = true
        )
    )]
    async fn engines_status(&self, Parameters(a): Parameters<EnginesArgs>) -> ToolResult {
        let r = async {
            let edition = a.edition.as_deref().map(edition).transpose()?;
            let Some(engine) = a.engine else {
                return Ok(serde_json::json!(self.core.engines_status(edition).await?));
            };
            if edition.is_some_and(|e| e != Edition::Bedrock) {
                return Err(Error::InvalidInput(
                    "`engine` is a Bedrock engine: omit `edition` or use \"bedrock\"".into(),
                ));
            }
            let engine = lcore::bedrock::EngineId::parse_or_err(&engine)?;
            Ok(serde_json::json!(self.core.bedrock_versions(engine).await?))
        }
        .await;
        done::<serde_json::Value>(r)
    }

    #[tool(
        title = "Install an engine",
        description = "Downloads, verifies and installs BedrockOnLinux, Blockintosh or a \
                       Horizon build. Use it only when the user asks for it, after \
                       engines_status shows the engine missing; Microsoft Store and \
                       mcpelauncher are not installed by Shard, and engines_status `install` \
                       says where to get them. Running it again downloads the newest \
                       BedrockOnLinux or Blockintosh release and replaces the installed one; \
                       a Horizon build already present is not downloaded again \
                       (`already_installed: true`). Returns the engine as detected ({path, \
                       version, via}) or the Horizon build ({tag, already_installed, size, \
                       ...}). A large download that can take minutes; writes only to Shard's \
                       engine folders, never to an instance.",
        annotations(
            read_only_hint = false,
            destructive_hint = false,
            idempotent_hint = false,
            open_world_hint = true
        )
    )]
    async fn install_engine(&self, Parameters(a): Parameters<InstallEngineArgs>) -> ToolResult {
        done(
            self.core
                .install_engine(&a.engine, a.build.as_deref(), a.dry_run.unwrap_or(false))
                .await,
        )
    }

    #[tool(
        title = "Create an instance",
        description = "Creates a new, empty instance of one edition: Java (default), Bedrock \
                       or Horizon; `edition` says which other fields apply. Use \
                       install_modpack instead to build one from a modpack, and \
                       install_content afterwards to add mods. The `id` comes from the name \
                       (lowercase ASCII and hyphens: \"Survival 1.21\" gives \
                       \"survival-1-21\"), with \"-2\", \"-3\"... added if taken, so existing \
                       instances are never touched. Returns {id, name, edition, game}, plus \
                       `warnings` (Java) or `build` (Horizon). Uses the network to check the \
                       Java version and to download a missing Horizon build; Java game and \
                       loader files are downloaded at the first launch_instance.",
        annotations(
            read_only_hint = false,
            destructive_hint = false,
            idempotent_hint = false,
            open_world_hint = true
        )
    )]
    async fn create_instance(&self, Parameters(a): Parameters<CreateArgs>) -> ToolResult {
        let r = async {
            let explicit = a.edition.as_deref().map(edition).transpose()?;
            // `bedrock` es el alias de `edition: "bedrock"` con ese motor.
            let edition = match (explicit, &a.bedrock) {
                (Some(e), _) => e,
                (None, Some(_)) => Edition::Bedrock,
                (None, None) => Edition::Java,
            };
            if a.bedrock.is_some() && edition != Edition::Bedrock {
                return Err(Error::InvalidInput(
                    "`bedrock` only goes with edition \"bedrock\"".into(),
                ));
            }
            let sin_java = a.mc.is_some() || a.loader.is_some() || a.loader_version.is_some();
            let mut extra = serde_json::Map::new();
            let instance = match edition {
                Edition::Bedrock => {
                    if sin_java {
                        return Err(Error::InvalidInput(
                            "a Bedrock instance takes no mc, loader or loader_version".into(),
                        ));
                    }
                    let engine = match a.bedrock.as_deref().or(a.engine.as_deref()) {
                        Some(e) => lcore::bedrock::EngineId::parse_or_err(e)?,
                        None => lcore::bedrock::default_engine(lcore::bedrock::Os::current())
                            .ok_or_else(|| {
                                Error::InvalidInput(
                                    "Bedrock has no engine for this system: choose one with \
                                     `engine` (see engines_status)"
                                        .into(),
                                )
                            })?,
                    };
                    self.core
                        .create_bedrock_instance(&a.name, engine, a.build.as_deref())
                        .await?
                }
                Edition::Horizon => {
                    if sin_java || a.engine.is_some() {
                        return Err(Error::InvalidInput(
                            "a Horizon instance takes no mc, loader or engine".into(),
                        ));
                    }
                    let build = a.build.as_deref().unwrap_or("latest");
                    let (instance, install) = self
                        .core
                        .create_horizon_instance(&a.name, build, false)
                        .await?;
                    extra.insert(
                        "build".into(),
                        serde_json::to_value(&install).map_err(|e| Error::Json {
                            context: "build".into(),
                            source: e,
                        })?,
                    );
                    instance
                        .ok_or_else(|| Error::InvalidInput("Horizon returned no instance".into()))?
                }
                Edition::Java => {
                    if a.engine.is_some() || a.build.is_some() {
                        return Err(Error::InvalidInput(
                            "`engine` and `build` are for Bedrock and Horizon".into(),
                        ));
                    }
                    let mc = a
                        .mc
                        .ok_or_else(|| Error::InvalidInput("a Java instance needs `mc`".into()))?;
                    let loader =
                        LoaderKind::parse_or_err(a.loader.as_deref().unwrap_or("vanilla"))?;
                    if explicit.is_some() && loader.edition() != Edition::Java {
                        return Err(Error::InvalidInput(format!(
                            "{} is not a Java loader: use `edition`",
                            loader.as_str()
                        )));
                    }
                    let warning = crate::mc_version_unchecked(&self.core, &mc).await?;
                    extra.insert(
                        "warnings".into(),
                        serde_json::json!(warning.iter().map(|w| w.en(&mc)).collect::<Vec<_>>()),
                    );
                    self.core
                        .create_instance(NewInstance {
                            name: a.name,
                            game: GameVersion {
                                mc,
                                loader,
                                loader_version: a.loader_version,
                                extra: Default::default(),
                            },
                        })
                        .await?
                }
            };
            let mut v = crate::instance_json(&instance)?;
            for (k, x) in extra {
                v[k] = x;
            }
            Ok(v)
        }
        .await;
        done(r)
    }

    #[tool(
        title = "Launch the game",
        description = "Opens the game for an instance, or for the most recently played \
                       instance of an `edition`; give one of the two. Use it only when the \
                       user asks to play or to open an instance; to find out why one fails, \
                       use diagnose. Returns at once with {game_id, instance_id, pid, \
                       started_at}; no tool watches or stops the game, so ask the user when \
                       it has closed. Java and Horizon play with the account selected in \
                       Shard (account_not_found if there is none) and may first download \
                       missing files; Bedrock needs its engine installed (see \
                       engines_status). Fails with instance_running if that instance is \
                       already open. A mod bisection left half-done on that instance is undone \
                       first, re-enabling the mods and restoring the settings it changed.",
        annotations(
            read_only_hint = false,
            destructive_hint = true,
            idempotent_hint = false,
            open_world_hint = true
        )
    )]
    async fn launch_instance(&self, Parameters(a): Parameters<LaunchArgs>) -> ToolResult {
        let r = async {
            let edition = a.edition.as_deref().map(edition).transpose()?;
            let instance = match (&a.instance, edition) {
                (Some(name), edition) => {
                    let i = self.core.find_instance(name).await?;
                    if let Some(e) = edition
                        && i.game.loader.edition() != e
                    {
                        return Err(Error::InvalidInput(format!(
                            "{} is a {} instance, not {}",
                            i.id,
                            i.game.loader.edition().as_str(),
                            e.as_str()
                        )));
                    }
                    i
                }
                (None, Some(e)) => self.core.latest_instance_of(e).await?,
                (None, None) => {
                    return Err(Error::InvalidInput("give `instance` or `edition`".into()));
                }
            };
            // Como `shard launch --detach`: no espera a que se cierre.
            self.core
                .launch(
                    &instance.id,
                    LaunchOptions {
                        account: None,
                        server: None,
                        verify_files: false,
                        detached: true,
                    },
                )
                .await
        }
        .await;
        done(r)
    }

    #[tool(
        title = "Install catalog content",
        description = "Installs catalog content into an existing instance. Java: Modrinth \
                       projects (mods, resource packs, shaders, datapacks) with their \
                       dependencies. Horizon: projects from the official Horizon mod \
                       registry, each file checked against the registry's SHA-256 and the \
                       author's signature; mods are turned on in horizon-mods.txt. Both are \
                       all or nothing. Bedrock: CurseForge projects (ids from search_content \
                       with edition bedrock) with the user's key, into the engine's folders; \
                       `world` turns the packs on in that world. If a Bedrock author does not \
                       allow downloads from other apps, it fails with the project page: \
                       download the file there and use import_content. Use import_content \
                       for a local file and install_modpack for a whole modpack. Call it \
                       with `dry_run: true` first and review the returned plan (Java and \
                       Horizon: `installed`, `skipped`, `warnings`; Bedrock: `projects`, \
                       `warnings`). On Java and Horizon it backs up the instance first \
                       (returned as `backup`; undo with restore_backup), unless everything is \
                       already on disk; Bedrock makes no backup. Needs network. The game must \
                       be closed.",
        annotations(
            read_only_hint = false,
            destructive_hint = true,
            idempotent_hint = true,
            open_world_hint = true
        )
    )]
    async fn install_content(&self, Parameters(a): Parameters<InstallArgs>) -> ToolResult {
        if let Ok(instance) = self.core.find_instance(&a.instance).await
            && instance.game.loader == LoaderKind::Bedrock
        {
            let projects: Vec<&str> = a.projects.iter().map(String::as_str).collect();
            let r = self
                .core
                .bedrock_install_content(&instance, &projects, None, a.world.as_deref(), a.dry_run)
                .await;
            return done(r.map(|result| WithBackup {
                backup: None,
                result,
            }));
        }
        let r = async {
            if a.world.is_some() {
                return Err(Failed::from(Error::InvalidInput(
                    "`world` only works with a Bedrock instance.".into(),
                )));
            }
            let inst = self.core.find_instance(&a.instance).await?;
            let (id, source) = (inst.id, Source::default_for(inst.game.loader));
            let projects: Vec<&str> = a.projects.iter().map(String::as_str).collect();
            let content = self.core.content();
            let plan = content
                .install_many(&id, source, &projects, None, None, true)
                .await?;
            if a.dry_run {
                return Ok(WithBackup {
                    backup: None,
                    result: plan,
                });
            }
            // Todo está ya en disco: solo se registra en content.json, sin backup.
            if plan.installed.iter().all(|i| i.already_present) {
                let result = content
                    .install_many(&id, source, &projects, None, None, false)
                    .await?;
                return Ok(WithBackup {
                    backup: None,
                    result,
                });
            }
            let backup = self.backup(&id, "before installing content").await?;
            let result = content
                .install_many(&id, source, &projects, None, None, false)
                .await
                .map_err(Failed::after(&backup))?;
            Ok(WithBackup {
                backup: Some(backup),
                result,
            })
        }
        .await;
        done_after(r)
    }

    #[tool(
        title = "Apply content updates",
        description = "Applies every update check_updates finds (Modrinth or the Horizon \
                       registry) to an instance's content in one go; it cannot pick files or skip betas. Review them first with \
                       check_updates or `dry_run: true` and warn the user if any is a beta or \
                       alpha; to update only some projects, use remove_content and then \
                       install_content for those. Returns {updates (as check_updates lists \
                       them), applied: [{kind, file, from_version, to_version}], backup}. \
                       Without dry_run it backs up the instance before changing anything \
                       (undo with restore_backup) and stops at the first update that fails. \
                       Needs network and a closed game.",
        annotations(
            read_only_hint = false,
            destructive_hint = true,
            idempotent_hint = true,
            open_world_hint = true
        )
    )]
    async fn update_content(&self, Parameters(a): Parameters<DryRunArgs>) -> ToolResult {
        let mut backup = None;
        let r = self
            .core
            .content()
            .apply_updates(&a.instance, a.dry_run, &mut backup)
            .await
            .map_err(|error| Failed { error, backup });
        done_after(r)
    }

    #[tool(
        title = "Install a modpack",
        description = "Creates a NEW instance from a modpack: a Modrinth .mrpack or a \
                       CurseForge zip, by local path or https URL. Use install_content \
                       instead to add projects to an existing instance. With `dry_run: true` \
                       it only reads the pack and returns {name, game, files_total, files, \
                       warnings}; otherwise {instance, files_total, files_downloaded, \
                       overrides_extracted, warnings}, where `instance.id` is the new id for \
                       the other tools. It downloads every file of the pack, which can take \
                       minutes; if anything fails, the half-built instance is deleted. Never \
                       touches existing instances. CurseForge packs need a CurseForge API key \
                       that only the user can set in Shard: on curseforge_key_missing, ask \
                       them.",
        annotations(
            read_only_hint = false,
            destructive_hint = false,
            idempotent_hint = false,
            open_world_hint = true
        )
    )]
    async fn install_modpack(&self, Parameters(a): Parameters<ModpackArgs>) -> ToolResult {
        if a.dry_run {
            done(self.core.content().preview_modpack(&a.source, a.name).await)
        } else {
            done(self.core.install_modpack(&a.source, a.name).await)
        }
    }

    #[tool(
        title = "Import a local file",
        description = "Copies a file from disk into an instance. Use it for local files; use \
                       install_content for Modrinth projects and install_modpack for \
                       modpacks. Java and Horizon: a .zip resource pack or a .hshader shader; \
                       fails if that file is already installed. Bedrock: .mcpack, .mcaddon, \
                       .mcworld, .mctemplate or .zip; a pack with the same uuid is replaced \
                       and, with `world`, the new packs are left active there. A wrong \
                       extension or an unknown `world` fails before anything is copied. \
                       Returns the new item {kind, file, enabled} or, in Bedrock, {installed, \
                       skipped, activated, world}. Makes no backup, and none covers Bedrock \
                       packs (they live in the engine's folder). Close the game first.",
        annotations(
            read_only_hint = false,
            destructive_hint = true,
            idempotent_hint = false,
            open_world_hint = false
        )
    )]
    async fn import_content(&self, Parameters(a): Parameters<ImportArgs>) -> ToolResult {
        let r = async {
            let instance = self.core.find_instance(&a.instance).await?;
            let path = std::path::Path::new(&a.path);
            if instance.game.loader == LoaderKind::Bedrock {
                return Ok(serde_json::json!(
                    self.core
                        .bedrock_import_content(&instance, path, a.world.as_deref())
                        .await?
                ));
            }
            if a.world.is_some() {
                return Err(Error::InvalidInput(
                    "`world` only applies to Bedrock instances".into(),
                ));
            }
            Ok(serde_json::json!(
                self.core
                    .content()
                    .add_file(&instance.id, path, None)
                    .await?
            ))
        }
        .await;
        done::<serde_json::Value>(r)
    }

    #[tool(
        title = "Remove content",
        description = "Deletes one content item from an instance, by the `file` that \
                       instance_details lists. Use set_content_enabled instead to switch \
                       something off without deleting it. Java and Horizon: backs up the \
                       instance first (returned as `backup`; undo with restore_backup) and \
                       returns the removed item {kind, file, enabled, project_id, \
                       version_number}. Bedrock: packs and templates only (worlds and \
                       Marketplace content are removed in the game); the pack also leaves the \
                       worlds that used it, and the item {type, file, name, uuid, worlds} is \
                       returned. Bedrock removal cannot be undone: the engine's folder is in \
                       no backup. Fails if the game is open.",
        annotations(
            read_only_hint = false,
            destructive_hint = true,
            idempotent_hint = false,
            open_world_hint = false
        )
    )]
    async fn remove_content(&self, Parameters(a): Parameters<RemoveArgs>) -> ToolResult {
        let r = async {
            let instance = self.core.find_instance(&a.instance).await?;
            if instance.game.loader == LoaderKind::Bedrock {
                return Ok(WithBackup {
                    backup: None,
                    result: serde_json::json!(
                        self.core.bedrock_remove_content(&instance, &a.file).await?
                    ),
                });
            }
            // Antes del backup: un archivo que no existe no cambia nada.
            self.core.find_content(&instance.id, &a.file).await?;
            let backup = self
                .backup(&instance.id, &format!("before removing {}", a.file))
                .await?;
            let result = self
                .core
                .remove_content(&instance.id, &a.file)
                .await
                .map_err(Failed::after(&backup))?;
            Ok(WithBackup {
                backup: Some(backup),
                result: serde_json::json!(result),
            })
        }
        .await;
        done_after(r)
    }

    #[tool(
        title = "Enable or disable content",
        description = "Switches one content item on or off without deleting it, by the `file` \
                       that instance_details lists. Use it to disable a mod that causes \
                       trouble; use remove_content to delete it for good. Java and Horizon: \
                       renames the file (.disabled) and, only if the state changes, backs up \
                       the instance first (returned as `backup`; undo with restore_backup); \
                       returns the item {kind, file, enabled, ...}. Bedrock: turns a pack on \
                       or off in the world `world` (required), enabling its installed \
                       dependencies too; no backup; returns the pack {type, file, name, uuid, \
                       worlds}. It never closes the game: when a change needs it closed, it \
                       fails with instance_running.",
        annotations(
            read_only_hint = false,
            destructive_hint = true,
            idempotent_hint = true,
            open_world_hint = false
        )
    )]
    async fn set_content_enabled(&self, Parameters(a): Parameters<ToggleArgs>) -> ToolResult {
        let r = async {
            let instance = self.core.find_instance(&a.instance).await?;
            let id = instance.id.clone();
            if instance.game.loader == LoaderKind::Bedrock {
                let world = a.world.as_deref().ok_or_else(|| {
                    Error::InvalidInput("Bedrock enables packs per world: give `world`.".into())
                })?;
                let result = self
                    .core
                    .bedrock_set_content_enabled(&instance, &a.file, world, a.enabled)
                    .await?;
                return Ok(WithBackup {
                    backup: None,
                    result: serde_json::json!(result),
                });
            }
            if a.world.is_some() {
                return Err(Error::InvalidInput(
                    "`world` only applies to Bedrock instances".into(),
                )
                .into());
            }
            // El núcleo no hace backup al activar o desactivar (la UI y la CLI
            // lo hacen a cada clic); aquí sí, porque lo pide un agente. Antes
            // del backup: un archivo que no existe o que ya está así no cambia
            // nada.
            let current = self.core.find_content(&id, &a.file).await?;
            if current.enabled == a.enabled {
                return Ok(WithBackup {
                    backup: None,
                    result: serde_json::json!(current),
                });
            }
            let what = if a.enabled { "enabling" } else { "disabling" };
            let backup = self
                .backup(&id, &format!("before {what} {}", a.file))
                .await?;
            let result = self
                .core
                .set_content_enabled(&id, &a.file, a.enabled)
                .await
                .map_err(Failed::after(&backup))?;
            Ok(WithBackup {
                backup: Some(backup),
                result: serde_json::json!(result),
            })
        }
        .await;
        done_after(r)
    }

    #[tool(
        title = "Apply a diagnosis fix",
        description = "Applies the automatic fix of one diagnosis from diagnose. Use it only \
                       with a diagnosis `id` whose `fix` is not null; when `fix` is null, act \
                       on the `culprit` with set_content_enabled or remove_content, or \
                       explain the cause to the user. It diagnoses again, so the id must \
                       still be current. `fix` is {type, ...}: disable_mod, \
                       delete_instance_file, select_resource_pack, set_shader_pack, \
                       install_dependency and update_mod change the instance's files and back \
                       it up first (returned as `backup`; undo with restore_backup); \
                       set_memory, remove_jvm_arg and clear_jvm_args only change settings; \
                       clear_world_locks, reinstall_loader and install_java delete lock \
                       files, the shared loader install or add a Java runtime, with no \
                       backup. Returns {applied, fix, message, backup}. Fixes that touch \
                       files fail if the game is open; install_java, install_dependency and \
                       update_mod need network.",
        annotations(
            read_only_hint = false,
            destructive_hint = true,
            idempotent_hint = false,
            open_world_hint = true
        )
    )]
    async fn apply_fix(&self, Parameters(a): Parameters<FixArgs>) -> ToolResult {
        let r = async {
            let id = self.id(&a.instance).await?;
            let report = self.core.diagnose(&id).await?;
            let fix = report
                .diagnoses
                .iter()
                .find(|d| d.id == a.diagnosis_id)
                .ok_or_else(|| {
                    Error::InvalidInput(format!(
                        "no diagnosis with id {:?}: run diagnose again",
                        a.diagnosis_id
                    ))
                })?
                .fix
                .clone()
                .ok_or_else(|| {
                    Error::InvalidInput(format!(
                        "diagnosis {:?} has no automatic fix",
                        a.diagnosis_id
                    ))
                })?;
            // El núcleo hace el backup si el arreglo toca archivos, ya validado.
            let mut backup = None;
            match self
                .core
                .apply_fix_with_backup(&id, &fix, &mut backup)
                .await
            {
                Ok(message) => Ok(WithBackup {
                    backup,
                    result: serde_json::json!({ "applied": a.diagnosis_id, "fix": fix, "message": message }),
                }),
                Err(error) => Err(Failed { error, backup }),
            }
        }
        .await;
        done_after(r)
    }

    #[tool(
        title = "Create a backup",
        description = "Makes a manual backup of an instance: instance.json, content.json and \
                       the game folder (worlds, mods, config), without logs or crash reports. \
                       Use it before a risky change that no tool backs up, such as editing \
                       files by hand; it does not cover Bedrock packs and worlds, which live \
                       in the engine's folder. Returns {id, created_at, size_bytes, label}; \
                       pass `id` to restore_backup to go back. The zip is about the size of \
                       the game folder, so big worlds take a while; manual backups are never \
                       deleted automatically. If the game is running it fails with \
                       instance_running and writes nothing.",
        annotations(
            read_only_hint = false,
            destructive_hint = false,
            idempotent_hint = false,
            open_world_hint = false
        )
    )]
    async fn create_backup(&self, Parameters(a): Parameters<BackupArgs>) -> ToolResult {
        // Lo mismo que `shard backup create` (BackupCmd::Create), sin fijarlo.
        let r = async {
            let id = self.id(&a.instance).await?;
            self.core
                .create_backup(
                    &id,
                    BackupRequest {
                        label: a.label,
                        pinned: false,
                        automatic: false,
                    },
                )
                .await
        }
        .await;
        done(r)
    }

    #[tool(
        title = "Restore a backup",
        description = "Returns an instance to the state of one of its backups: the whole game \
                       folder, or only the worlds (`worlds_only`). Use it to undo a change: \
                       the tools that change an instance return the `backup` they made, and \
                       instance_details lists the rest. Do not use it to see what a backup \
                       holds (it overwrites the instance), nor for Bedrock packs and worlds, \
                       which no backup covers. Before restoring it saves the current state in \
                       a new backup, returned as `backup`, so the restore can be undone too. \
                       Returns {backup_id, mode, files (extracted), content_restored \
                       (content.json was restored), notes, backup}. Fails if the game is \
                       open.",
        annotations(
            read_only_hint = false,
            destructive_hint = true,
            idempotent_hint = false,
            open_world_hint = false
        )
    )]
    async fn restore_backup(&self, Parameters(a): Parameters<RestoreArgs>) -> ToolResult {
        let r = async {
            let id = self.id(&a.instance).await?;
            let mode = if a.worlds_only {
                RestoreMode::WorldsOnly
            } else {
                RestoreMode::Full
            };
            let known = self.core.list_backups(&id).await?;
            if !known.iter().any(|b| b.id == a.backup_id) {
                return Err(Error::InvalidInput(format!(
                    "no backup {} in {id}: see instance_details `backups`",
                    a.backup_id
                ))
                .into());
            }
            let backup = self
                .core
                .create_backup_before_restore(
                    &id,
                    &a.backup_id,
                    format!("before restoring {}", a.backup_id),
                )
                .await?;
            let result = self
                .core
                .restore_backup_without_safety_copy(&id, &a.backup_id, mode)
                .await
                .map_err(Failed::after(&backup))?;
            Ok(WithBackup {
                backup: Some(backup),
                result,
            })
        }
        .await;
        done_after(r)
    }
}

#[tool_handler(router = self.tool_router)]
impl ServerHandler for Shard {
    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        context: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, ErrorData> {
        let _busy = self.busy.read().await;
        let tcc = ToolCallContext::new(self, request, context);
        self.tool_router.call(tcc).await
    }

    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(
            ServerCapabilities::builder()
                .enable_tools()
                .enable_resources()
                .build(),
        )
        .with_server_info(
            Implementation::new("shard", env!("CARGO_PKG_VERSION")).with_title("Shard"),
        )
        .with_instructions(
            "Shard is a Minecraft launcher for Java, Bedrock and Horizon instances. Read the \
             resource shard://skill/SKILL.md before changing anything. Take instance ids from \
             list_instances. Preview changes with dry_run where a tool has it (install_content, \
             update_content, install_modpack). Most tools that change a Java or Horizon \
             instance back it up first and return that `backup`, which restore_backup undoes; \
             import_content and the Bedrock side of install_content, remove_content and \
             set_content_enabled make none, and no backup covers Bedrock packs and worlds. Before a risky change no tool \
             backs up, call create_backup. Open the game (launch_instance) or install an engine \
             (install_engine) only when the user asks.",
        )
    }

    async fn list_resources(
        &self,
        _request: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> Result<ListResourcesResult, ErrorData> {
        let skill = Resource::new(SKILL_URI, "shard-skill")
            .with_title("Shard skill")
            .with_description(
                "How to drive Shard from an agent, by CLI or by these tools: safety rules, the \
                 crash, update and new-pack workflows, and editions. Read it before changing \
                 anything.",
            )
            .with_mime_type("text/markdown");
        Ok(ListResourcesResult::with_all_items(vec![skill]))
    }

    async fn read_resource(
        &self,
        request: ReadResourceRequestParams,
        _context: RequestContext<RoleServer>,
    ) -> Result<ReadResourceResponse, ErrorData> {
        if request.uri != SKILL_URI {
            return Err(ErrorData::resource_not_found(
                format!("no resource {}: the only one is {SKILL_URI}", request.uri),
                None,
            ));
        }
        Ok(ReadResourceResult::new(vec![
            ResourceContents::text(SKILL_MD, SKILL_URI).with_mime_type("text/markdown"),
        ])
        .into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;
    use proptest::test_runner::{Config, RngSeed};

    fn config() -> ProptestConfig {
        Config {
            cases: 128,
            rng_seed: RngSeed::Fixed(0x53_4841_5244),
            failure_persistence: None,
            ..Config::default()
        }
    }

    /// Errores del núcleo con mensajes cualquiera.
    fn error() -> impl Strategy<Value = Error> {
        prop_oneof![
            "\\PC{0,24}".prop_map(Error::InvalidInput),
            "\\PC{0,24}".prop_map(Error::InstanceNotFound),
            "\\PC{0,24}".prop_map(Error::VersionNotFound),
            "\\PC{0,24}".prop_map(|url| Error::Offline { url }),
            ("\\PC{0,24}", 400u16..600).prop_map(|(url, status)| Error::HttpStatus { status, url }),
            ("\\PC{0,12}", prop::collection::vec("\\PC{0,8}", 2..4))
                .prop_map(|(query, candidates)| Error::AmbiguousInstance { query, candidates }),
            "\\PC{0,24}".prop_map(|p| Error::Io {
                path: p.into(),
                source: std::io::Error::other("fallo"),
            }),
        ]
    }

    fn entry() -> impl Strategy<Value = BackupEntry> {
        (
            "backup-[0-9]{1,12}",
            any::<i64>(),
            any::<u64>(),
            any::<bool>(),
            prop::option::of("\\PC{0,24}"),
            any::<bool>(),
        )
            .prop_map(|(id, created_at, size_bytes, pinned, label, automatic)| {
                BackupEntry {
                    id,
                    created_at,
                    size_bytes,
                    pinned,
                    label,
                    automatic,
                }
            })
    }

    proptest! {
        #![proptest_config(config())]

        /// Un fallo es siempre un resultado con `isError` y el JSON de la CLI;
        /// lleva `backup` (entero) si y solo si se había hecho uno.
        #[test]
        fn el_error_lleva_el_backup_si_y_solo_si_lo_hubo(
            e in error(),
            backup in prop::option::of(entry()),
        ) {
            let esperado = super::super::error_body(&e);
            let r = fail(Failed { error: e, backup: backup.clone() }).unwrap();
            let v = serde_json::to_value(&r).unwrap();
            prop_assert_eq!(&v["isError"], &serde_json::json!(true));
            let body: serde_json::Value =
                serde_json::from_str(v["content"][0]["text"].as_str().unwrap()).unwrap();
            match &backup {
                Some(b) => prop_assert_eq!(&body["backup"], &serde_json::json!(b)),
                None => prop_assert!(body.get("backup").is_none(), "{body}"),
            }
            // Lo demás es lo mismo que da la CLI.
            let mut sin_backup = body.clone();
            sin_backup.as_object_mut().unwrap().remove("backup");
            prop_assert_eq!(sin_backup, esperado);
        }
    }
}
