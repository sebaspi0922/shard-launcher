//! `shard mcp`: servidor MCP por stdio. Ofrece unas pocas herramientas
//! gruesas sobre el núcleo (no un espejo de cada subcomando) y la skill
//! `shard` como recurso. Las herramientas que cambian una instancia existente
//! hacen un backup antes y se marcan con `destructiveHint`.

use lcore::backup::{BackupEntry, BackupRequest, RestoreMode};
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
    CallToolRequestParams, CallToolResponse, CallToolResult, ContentBlock, ListResourcesResult,
    PaginatedRequestParams, ReadResourceRequestParams, ReadResourceResponse, ReadResourceResult,
    Resource, ResourceContents, ServerCapabilities, ServerConfig,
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

#[derive(Deserialize, schemars::JsonSchema)]
pub struct InstanceArg {
    /// Id de la instancia (o nombre / prefijo de id si es único).
    pub instance: String,
}

#[derive(Deserialize, schemars::JsonSchema)]
pub struct DiagnoseArgs {
    /// Id de la instancia.
    pub instance: String,
    /// Líneas del final de `latest.log` que se incluyen (por defecto 150).
    #[serde(default)]
    pub log_lines: Option<usize>,
}

#[derive(Deserialize, schemars::JsonSchema)]
pub struct SearchArgs {
    /// Texto a buscar.
    pub query: String,
    /// mod (por defecto), resourcepack, shader, datapack o modpack.
    #[serde(default)]
    pub kind: Option<String>,
    /// Toma la versión de Minecraft y el loader de esta instancia.
    #[serde(default)]
    pub instance: Option<String>,
    /// Versión de Minecraft (manda sobre la de la instancia).
    #[serde(default)]
    pub mc: Option<String>,
    /// fabric, quilt, forge o neoforge (manda sobre el de la instancia).
    #[serde(default)]
    pub loader: Option<String>,
    /// Resultados (por defecto 10, máximo 50).
    #[serde(default)]
    pub limit: Option<u32>,
}

#[derive(Deserialize, schemars::JsonSchema)]
pub struct CreateArgs {
    pub name: String,
    /// java (por defecto), bedrock o horizon.
    #[serde(default)]
    pub edition: Option<String>,
    /// Versión de Minecraft, p. ej. "1.21.1". Obligatoria en Java.
    #[serde(default)]
    pub mc: Option<String>,
    /// Bedrock: motor (`engines_status`); por defecto, el del sistema.
    #[serde(default)]
    pub engine: Option<String>,
    /// Alias de `edition: "bedrock"` con este motor; entonces no van `mc` ni `loader`.
    #[serde(default)]
    pub bedrock: Option<String>,
    /// Bedrock: la build del juego (por defecto, la que tenga el motor). Horizon: `latest` o un tag.
    #[serde(default)]
    pub build: Option<String>,
    /// vanilla (por defecto), fabric, quilt, forge o neoforge.
    #[serde(default)]
    pub loader: Option<String>,
    /// Versión del loader (por defecto, la estable más nueva).
    #[serde(default)]
    pub loader_version: Option<String>,
}

#[derive(Deserialize, schemars::JsonSchema)]
pub struct ListArgs {
    /// Solo las de esta edición: java, bedrock o horizon.
    #[serde(default)]
    pub edition: Option<String>,
}

#[derive(Deserialize, schemars::JsonSchema)]
pub struct LaunchArgs {
    /// Id de la instancia (o nombre / prefijo de id si es único).
    #[serde(default)]
    pub instance: Option<String>,
    /// Sin `instance`: abre la de esta edición jugada más recientemente.
    #[serde(default)]
    pub edition: Option<String>,
}

#[derive(Deserialize, schemars::JsonSchema)]
pub struct BedrockArgs {
    /// Con un motor, devuelve sus versiones elegibles en vez de la lista de motores.
    #[serde(default)]
    pub engine: Option<String>,
}

#[derive(Deserialize, schemars::JsonSchema)]
pub struct EnginesArgs {
    /// `bedrock` u `horizon`; sin ella, las dos.
    #[serde(default)]
    pub edition: Option<String>,
}

#[derive(Deserialize, schemars::JsonSchema)]
pub struct InstallEngineArgs {
    /// `bedrock_on_linux`, `blockintosh` o `horizon`.
    pub engine: String,
    /// Solo Horizon: `latest` (por defecto) o el tag de una build.
    #[serde(default)]
    pub build: Option<String>,
    /// Comprueba sin descargar ni instalar.
    #[serde(default)]
    pub dry_run: Option<bool>,
}

#[derive(Deserialize, schemars::JsonSchema)]
pub struct InstallArgs {
    pub instance: String,
    /// Slugs o ids de Modrinth. Lo ya instalado se omite.
    pub projects: Vec<String>,
    /// Solo devuelve el plan, sin backup ni cambios.
    #[serde(default)]
    pub dry_run: bool,
}

#[derive(Deserialize, schemars::JsonSchema)]
pub struct DryRunArgs {
    pub instance: String,
    /// Solo devuelve el plan, sin backup ni cambios.
    #[serde(default)]
    pub dry_run: bool,
}

#[derive(Deserialize, schemars::JsonSchema)]
pub struct ModpackArgs {
    /// Ruta o URL de un .mrpack o de un zip de CurseForge.
    pub source: String,
    /// Nombre de la instancia (por defecto, el del pack).
    #[serde(default)]
    pub name: Option<String>,
    /// Solo lee el pack y devuelve qué instalaría.
    #[serde(default)]
    pub dry_run: bool,
}

#[derive(Deserialize, schemars::JsonSchema)]
pub struct ToggleArgs {
    pub instance: String,
    /// Archivo tal como sale en `list_content` (`file`).
    pub file: String,
    pub enabled: bool,
    /// Bedrock: mundo (carpeta o nombre) donde activar o desactivar el pack. Obligatorio en
    /// Bedrock; no vale en Java ni Horizon.
    #[serde(default)]
    pub world: Option<String>,
}

#[derive(Deserialize, schemars::JsonSchema)]
pub struct ImportArgs {
    pub instance: String,
    /// Ruta de un archivo local: `.zip` o `.hshader` en Java y Horizon; `.mcpack`, `.mcaddon`,
    /// `.mcworld`, `.mctemplate` o `.zip` en Bedrock.
    pub path: String,
    /// Bedrock: mundo (carpeta o nombre) donde dejar activos los packs importados.
    #[serde(default)]
    pub world: Option<String>,
}

#[derive(Deserialize, schemars::JsonSchema)]
pub struct RemoveArgs {
    pub instance: String,
    /// Archivo tal como sale en `list_content` (`file`).
    pub file: String,
}

#[derive(Deserialize, schemars::JsonSchema)]
pub struct FixArgs {
    pub instance: String,
    /// `id` de un diagnóstico de `diagnose` que tenga `fix`.
    pub diagnosis_id: String,
}

#[derive(Deserialize, schemars::JsonSchema)]
pub struct RestoreArgs {
    pub instance: String,
    pub backup_id: String,
    /// Solo restaura los mundos (saves/).
    #[serde(default)]
    pub worlds_only: bool,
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

#[tool_router]
impl Shard {
    #[tool(
        description = "Lista las instancias de Minecraft (id, nombre, edición, versión, loader, tiempo \
                       jugado). Con `edition` (java, bedrock o horizon), solo las de esa edición. \
                       Si hay ids que solo difieren en mayúsculas, un segundo bloque trae \
                       {\"warnings\": [...]}.",
        annotations(read_only_hint = true, open_world_hint = false)
    )]
    async fn list_instances(&self, Parameters(a): Parameters<ListArgs>) -> ToolResult {
        let edition = match a.edition.as_deref().map(crate::parse_edition).transpose() {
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
        description = "Detalle de una instancia: ajustes, contenido instalado (mods, packs…) y backups.",
        annotations(read_only_hint = true, open_world_hint = false)
    )]
    async fn instance_details(&self, Parameters(a): Parameters<InstanceArg>) -> ToolResult {
        let r = async {
            let instance = self.core.find_instance(&a.instance).await?;
            let content = self.core.list_content(&instance.id).await?;
            let backups = self.core.list_backups(&instance.id).await?;
            Ok(serde_json::json!({
                "instance": crate::instance_json(&instance)?,
                "content": content,
                "backups": backups,
            }))
        }
        .await;
        done(r)
    }

    #[tool(
        description = "Por qué crashea una instancia: diagnóstico del doctor (causas, culpable, \
                       arreglo automático si lo hay), el crash report más reciente y el final de \
                       latest.log. Se basa en la última partida. Si una bisección quedó a \
                       medias, primero restaura sus mods y ajustes.",
        annotations(
            read_only_hint = false,
            destructive_hint = true,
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
        description = "Busca mods, resource packs, shaders, datapacks o modpacks en Modrinth, \
                       filtrando por versión de Minecraft y loader (o por los de una instancia).",
        annotations(read_only_hint = true, open_world_hint = true)
    )]
    async fn search_content(&self, Parameters(a): Parameters<SearchArgs>) -> ToolResult {
        let r = async {
            let kind = match a.kind.as_deref().unwrap_or("mod") {
                "mod" => ContentKind::Mod,
                "resourcepack" => ContentKind::ResourcePack,
                "shader" => ContentKind::Shader,
                "datapack" => ContentKind::Datapack,
                "modpack" => ContentKind::Modpack,
                other => return Err(Error::InvalidInput(format!("tipo desconocido: {other}"))),
            };
            let mut mc = a.mc;
            let mut loader = a
                .loader
                .as_deref()
                .map(LoaderKind::parse_or_err)
                .transpose()?;
            if let Some(q) = &a.instance {
                let inst = self.core.find_instance(q).await?;
                mc = mc.or(Some(inst.game.mc));
                loader = loader.or(Some(inst.game.loader));
            }
            self.core
                .search_content(&ContentQuery {
                    source: Source::Modrinth,
                    kind,
                    text: a.query,
                    mc,
                    loader: loader.filter(|_| kind.uses_loader()),
                    offset: 0,
                    limit: a.limit.unwrap_or(10).clamp(1, 50),
                    sort: SortOrder::Relevance,
                })
                .await
        }
        .await;
        done(r)
    }

    #[tool(
        description = "Actualizaciones disponibles del contenido de una instancia (Modrinth). \
                       Fíjate en latest.release: beta o alpha puede romper.",
        annotations(read_only_hint = true, open_world_hint = true)
    )]
    async fn check_updates(&self, Parameters(a): Parameters<InstanceArg>) -> ToolResult {
        done(self.core.check_content_updates(&a.instance).await)
    }

    #[tool(
        description = "Minecraft Bedrock: motores que lo abren (Microsoft Store, BedrockOnLinux, \
                       Blockintosh, mcpelauncher), si sirven en este sistema y si están \
                       instalados. Con `engine`, las versiones que ese motor deja elegir.",
        annotations(read_only_hint = true, open_world_hint = false)
    )]
    async fn bedrock_engines(&self, Parameters(a): Parameters<BedrockArgs>) -> ToolResult {
        match a.engine {
            None => ok(&self.core.bedrock_engines().await),
            Some(e) => done(
                async {
                    let engine = lcore::bedrock::EngineId::parse_or_err(&e)?;
                    self.core.bedrock_versions(engine).await
                }
                .await,
            ),
        }
    }

    #[tool(
        description = "Motores de Bedrock y builds de Horizon, con la edición de cada uno, si sirven \
                       en este sistema y si están instalados. Con `edition` (bedrock u horizon), \
                       solo los de esa edición.",
        annotations(read_only_hint = true, open_world_hint = false)
    )]
    async fn engines_status(&self, Parameters(a): Parameters<EnginesArgs>) -> ToolResult {
        let r = async {
            let edition = a.edition.as_deref().map(crate::parse_edition).transpose()?;
            self.core.engines_status(edition).await
        }
        .await;
        done(r)
    }

    #[tool(
        description = "Descarga y comprueba un motor. Úsala solo cuando el usuario lo pida.",
        annotations(
            read_only_hint = false,
            destructive_hint = false,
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
        description = "Crea una instancia vacía de Java (por defecto), de Bedrock (`edition: \"bedrock\"`, con \
                       `engine` opcional) o de Horizon (`edition: \"horizon\"`, con `build` opcional; \
                       descarga la build si falta). Valida la versión de Minecraft. No toca \
                       instancias existentes.",
        annotations(
            read_only_hint = false,
            destructive_hint = false,
            open_world_hint = true
        )
    )]
    async fn create_instance(&self, Parameters(a): Parameters<CreateArgs>) -> ToolResult {
        let r = async {
            let explicit = a.edition.as_deref().map(crate::parse_edition).transpose()?;
            // `bedrock` es el alias de `edition: "bedrock"` con ese motor.
            let edition = match (explicit, &a.bedrock) {
                (Some(e), _) => e,
                (None, Some(_)) => Edition::Bedrock,
                (None, None) => Edition::Java,
            };
            if a.bedrock.is_some() && edition != Edition::Bedrock {
                return Err(Error::InvalidInput(
                    "`bedrock` solo va con edition \"bedrock\"".into(),
                ));
            }
            let sin_java = a.mc.is_some() || a.loader.is_some() || a.loader_version.is_some();
            let mut extra = serde_json::Map::new();
            let instance = match edition {
                Edition::Bedrock => {
                    if sin_java {
                        return Err(Error::InvalidInput(
                            "una instancia Bedrock no lleva mc, loader ni loader_version".into(),
                        ));
                    }
                    let engine = match a.bedrock.as_deref().or(a.engine.as_deref()) {
                        Some(e) => lcore::bedrock::EngineId::parse_or_err(e)?,
                        None => lcore::bedrock::default_engine(lcore::bedrock::Os::current())
                            .ok_or_else(|| {
                                Error::InvalidInput(
                                    "Bedrock no tiene un motor para este sistema: elige uno con `engine`".into(),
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
                            "una instancia Horizon no lleva mc, loader ni engine".into(),
                        ));
                    }
                    let build = a.build.as_deref().unwrap_or("latest");
                    let (instance, install) =
                        self.core.create_horizon_instance(&a.name, build, false).await?;
                    extra.insert(
                        "build".into(),
                        serde_json::to_value(&install).map_err(|e| Error::Json {
                            context: "build".into(),
                            source: e,
                        })?,
                    );
                    instance.ok_or_else(|| {
                        Error::InvalidInput("Horizon no devolvió la instancia".into())
                    })?
                }
                Edition::Java => {
                    if a.engine.is_some() || a.build.is_some() {
                        return Err(Error::InvalidInput(
                            "`engine` y `build` son de Bedrock y Horizon".into(),
                        ));
                    }
                    let mc = a.mc.ok_or_else(|| Error::InvalidInput("falta mc".into()))?;
                    let loader = LoaderKind::parse_or_err(a.loader.as_deref().unwrap_or("vanilla"))?;
                    if explicit.is_some() && loader.edition() != Edition::Java {
                        return Err(Error::InvalidInput(format!(
                            "{} no es un loader de Java: usa `edition`",
                            loader.as_str()
                        )));
                    }
                    let warning = crate::mc_version_warning(&self.core, &mc).await?;
                    extra.insert(
                        "warnings".into(),
                        serde_json::json!(warning.into_iter().collect::<Vec<_>>()),
                    );
                    self.core
                        .create_instance(NewInstance {
                            name: a.name,
                            game: GameVersion {
                                mc,
                                loader,
                                loader_version: a.loader_version,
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
        description = "Abre el juego. Úsala solo cuando el usuario pida jugar o abrir una instancia.",
        annotations(
            read_only_hint = false,
            destructive_hint = false,
            open_world_hint = true
        )
    )]
    async fn launch_instance(&self, Parameters(a): Parameters<LaunchArgs>) -> ToolResult {
        let r = async {
            let edition = a.edition.as_deref().map(crate::parse_edition).transpose()?;
            let instance = match (&a.instance, edition) {
                (Some(name), edition) => {
                    let i = self.core.find_instance(name).await?;
                    if let Some(e) = edition
                        && i.game.loader.edition() != e
                    {
                        return Err(Error::InvalidInput(format!(
                            "{} es una instancia de {}, no de {}",
                            i.id,
                            i.game.loader.edition().as_str(),
                            e.as_str()
                        )));
                    }
                    i
                }
                (None, Some(e)) => self.core.latest_instance_of(e).await?,
                (None, None) => {
                    return Err(Error::InvalidInput("falta `instance` o `edition`".into()));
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
        description = "Instala mods u otro contenido de Modrinth (con sus dependencias) en una \
                       instancia. Todo o nada; lo ya instalado se omite. Hace un backup antes. \
                       Usa dry_run primero para ver el plan.",
        annotations(
            read_only_hint = false,
            destructive_hint = true,
            idempotent_hint = true,
            open_world_hint = true
        )
    )]
    async fn install_content(&self, Parameters(a): Parameters<InstallArgs>) -> ToolResult {
        let r = async {
            let id = self.id(&a.instance).await?;
            let projects: Vec<&str> = a.projects.iter().map(String::as_str).collect();
            let content = self.core.content();
            let plan = content
                .install_many(&id, Source::Modrinth, &projects, None, None, true)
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
                    .install_many(&id, Source::Modrinth, &projects, None, None, false)
                    .await?;
                return Ok(WithBackup {
                    backup: None,
                    result,
                });
            }
            let backup = self.backup(&id, "antes de instalar contenido").await?;
            let result = content
                .install_many(&id, Source::Modrinth, &projects, None, None, false)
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
        description = "Aplica todas las actualizaciones de contenido de una instancia, con un \
                       backup antes. Usa dry_run primero y avisa si hay betas.",
        annotations(
            read_only_hint = false,
            destructive_hint = true,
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
        description = "Instala un modpack (.mrpack o zip de CurseForge, ruta o URL) en una \
                       instancia NUEVA. Con dry_run solo lee el pack. No toca instancias existentes.",
        annotations(
            read_only_hint = false,
            destructive_hint = false,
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
        description = "Contenido de una instancia (mods, packs, mundos…) de Java, Horizon o \
                       Bedrock. En Bedrock salen los packs, mundos y plantillas, con el mundo \
                       donde está activo cada pack.",
        annotations(read_only_hint = true, open_world_hint = false)
    )]
    async fn list_content(&self, Parameters(a): Parameters<InstanceArg>) -> ToolResult {
        let r = async {
            let instance = self.core.find_instance(&a.instance).await?;
            if instance.game.loader == LoaderKind::Bedrock {
                Ok(serde_json::json!(
                    self.core.bedrock_list_content(&instance).await?
                ))
            } else {
                Ok(serde_json::json!(
                    self.core.list_content(&instance.id).await?
                ))
            }
        }
        .await;
        done::<serde_json::Value>(r)
    }

    #[tool(
        description = "Instala un archivo local. Bedrock: .mcpack, .mcaddon, .mcworld, \
                       .mctemplate o .zip (con `world`, deja los packs activos en ese mundo). \
                       Java y Horizon: .zip o .hshader. Cierra el juego antes.",
        annotations(
            read_only_hint = false,
            destructive_hint = false,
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
                    "`world` solo vale con una instancia de Bedrock".into(),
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
        description = "Borra un archivo de contenido por su `file` de `list_content`. Java y \
                       Horizon: hace un backup antes. Bedrock: solo packs y plantillas (los \
                       mundos y lo de Marketplace se quitan desde el juego); también lo quita \
                       de los mundos donde estaba activo. Cierra el juego antes.",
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
                .backup(&instance.id, &format!("antes de borrar {}", a.file))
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
        description = "Activa o desactiva un archivo de contenido (un mod que estorba se \
                       desactiva, no se borra). Si cambia algo, hace un backup antes. En \
                       Bedrock activa o desactiva un pack en el mundo `world` (obligatorio), \
                       con sus dependencias, sin backup; cierra el juego antes.",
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
                    Error::InvalidInput(
                        "En Bedrock los packs se activan por mundo: indica `world`.".into(),
                    )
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
                    "`world` solo vale con una instancia de Bedrock".into(),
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
            let what = if a.enabled { "activar" } else { "desactivar" };
            let backup = self
                .backup(&id, &format!("antes de {what} {}", a.file))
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
        description = "Aplica el arreglo automático de un diagnóstico de `diagnose` (campo fix). \
                       Si toca archivos, hace un backup antes.",
        annotations(
            read_only_hint = false,
            destructive_hint = true,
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
                    Error::InvalidInput(format!("no hay ningún diagnóstico con id {:?}", a.diagnosis_id))
                })?
                .fix
                .clone()
                .ok_or_else(|| {
                    Error::InvalidInput(format!(
                        "el diagnóstico {:?} no tiene arreglo automático",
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
        description = "Vuelve una instancia al estado de un backup (con el juego cerrado). Antes \
                       guarda el estado actual en otro backup.",
        annotations(
            read_only_hint = false,
            destructive_hint = true,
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
                return Err(
                    Error::InvalidInput(format!("no existe el backup {}", a.backup_id)).into(),
                );
            }
            let backup = self
                .core
                .create_backup_before_restore(
                    &id,
                    &a.backup_id,
                    format!("antes de restaurar {}", a.backup_id),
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
        .with_instructions(
            "Shard: launcher de Minecraft. Lee el recurso shard://skill/SKILL.md antes de \
             cambiar nada. Usa los ids de instancia de list_instances. Antes de cambiar, \
             dry_run; las herramientas que cambian una instancia hacen backup solas.",
        )
    }

    async fn list_resources(
        &self,
        _request: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> Result<ListResourcesResult, ErrorData> {
        let skill = Resource::new(SKILL_URI, "skill shard").with_mime_type("text/markdown");
        Ok(ListResourcesResult::with_all_items(vec![skill]))
    }

    async fn read_resource(
        &self,
        request: ReadResourceRequestParams,
        _context: RequestContext<RoleServer>,
    ) -> Result<ReadResourceResponse, ErrorData> {
        if request.uri != SKILL_URI {
            return Err(ErrorData::resource_not_found(
                format!("no existe el recurso {}", request.uri),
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
