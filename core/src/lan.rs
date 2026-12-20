//! Jugar con amigos sin servidor: e4mc (`docs/jugar-con-amigos.md`, «Java con e4mc»
//! y «Leer el link de e4mc»).
//!
//! e4mc es un mod libre: al abrir el mundo a LAN lo publica por un relay y escribe en el
//! log el dominio que se comparte. Aquí se instala desde Modrinth con el instalador de
//! contenido (que elige la build por loader y versión y trae Fabric API), se desactiva sin
//! borrarlo y se lee ese dominio del log. El texto del log es un dato: nunca se interpreta
//! como orden ni se abre como URL.

use std::sync::LazyLock;

use regex::Regex;
use serde::Serialize;

use crate::backup::BackupEntry;
use crate::content::types::{DependencyKind, loader_names};
use crate::content::{
    Content, ContentKind, ContentVersion, InstallOutcome, InstalledContent, Source, pick_best,
};
use crate::instance::{GameVersion, Instance, LoaderKind};
use crate::logs::{LogSource, strip_ansi};
use crate::{Core, Error, Result};

#[cfg(test)]
mod tests;

/// Id de e4mc en Modrinth (slug `e4mc`).
pub const E4MC_PROJECT: &str = "qANg5Jrr";

/// Etiqueta por defecto de la copia previa al cambio de Vanilla a Fabric. Se ve en la
/// lista de copias de la UI, como la de `update_loader`.
const BACKUP_LABEL: &str = "antes de cambiar a Fabric para jugar con amigos";

/// Estado de e4mc en una instancia.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct LanStatus {
    pub instance_id: String,
    /// e4mc está en `mods/`, activo o `.disabled`.
    pub installed: bool,
    /// Y activo, con un loader que lo carga: al abrir el mundo a LAN, lo publica. En
    /// Vanilla es `false` aunque el archivo esté activo.
    pub enabled: bool,
    /// Archivo en `mods/` (sin `.disabled`).
    pub file: Option<String>,
    pub version: Option<String>,
}

/// Opciones de [`Content::lan_setup`].
#[derive(Debug, Clone, Default)]
pub struct LanSetupOptions {
    /// En una instancia Vanilla, permite pasarla a Fabric (con una copia antes). Sin
    /// esto, Vanilla da `invalid_input`: cambiar el loader lo tiene que pedir alguien.
    pub switch_to_fabric: bool,
    /// Solo planificar: no se baja, ni se copia, ni se cambia nada.
    pub dry_run: bool,
    /// Etiqueta de la copia previa al cambio a Fabric; sin ella, una por defecto.
    pub backup_label: Option<String>,
}

/// Resultado de [`Content::lan_setup`].
#[derive(Debug, Clone, Serialize)]
pub struct LanSetup {
    pub instance_id: String,
    pub dry_run: bool,
    /// Algo cambió (o cambiaría, en un `dry_run`). Repetir sobre una instancia lista da `false`.
    pub changed: bool,
    /// La instancia pasó (o pasaría) de Vanilla a Fabric.
    pub switched_to_fabric: bool,
    /// Copia hecha antes del cambio a Fabric.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub backup: Option<BackupEntry>,
    /// e4mc estaba desactivado y se volvió a activar.
    pub reenabled: bool,
    /// Archivos de e4mc quitados (o que se quitarían) porque su build no es para el
    /// loader o la versión de Minecraft de la instancia.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub removed: Vec<String>,
    /// Lo que hizo el instalador de contenido: e4mc y sus dependencias. No hay si no hizo
    /// falta instalar, ni en un `dry_run` que pasa a Fabric o quita un e4mc viejo (el plan
    /// depende de eso, que aún no se hizo).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub install: Option<InstallOutcome>,
    /// Estado al terminar.
    pub status: LanStatus,
}

/// El link de e4mc de la partida abierta (ver [`Core::lan_link`]).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct LanLink {
    pub instance_id: String,
    /// Hay una partida abierta de la instancia.
    pub running: bool,
    /// Dominio que se comparte (`palabra-palabra.cl.e4mc.link`), sin puerto. `None` si el
    /// juego está cerrado, si todavía no se abrió a LAN o si se dejó de publicar.
    pub domain: Option<String>,
}

fn unsupported(loader: LoaderKind, mc: &str, dependency: Option<&str>) -> Error {
    Error::LanUnsupported {
        loader: loader.as_str().to_owned(),
        mc: mc.to_owned(),
        dependency: dependency.map(str::to_owned),
    }
}

/// Loader con el que se instala e4mc: el de la instancia si acepta mods de Modrinth, Fabric
/// si es Vanilla (hay que cambiarlo). Con otro (LabyMod, Horizon, Bedrock…) no hay build.
fn lan_loader(game: &GameVersion) -> Result<LoaderKind> {
    match game.loader {
        LoaderKind::Vanilla => Ok(LoaderKind::Fabric),
        l if !loader_names(l).is_empty() => Ok(l),
        l => Err(unsupported(l, &game.mc, None)),
    }
}

/// La instancia carga mods de Modrinth: en Vanilla (o LabyMod, Horizon…) un e4mc que
/// esté en `mods/` no se carga.
fn loads_e4mc(game: &GameVersion) -> bool {
    lan_loader(game).is_ok_and(|l| l == game.loader)
}

fn is_e4mc(c: &InstalledContent) -> bool {
    c.kind == ContentKind::Mod
        && c.source == Source::Modrinth.as_str()
        && c.project_id.as_deref() == Some(E4MC_PROJECT)
}

impl Content {
    /// Si e4mc está instalado y activo en la instancia. Solo mira el disco y el loader (sin
    /// red): no sabe si la build instalada sirve para la versión de Minecraft actual;
    /// eso lo comprueba y lo arregla [`Content::lan_setup`].
    pub async fn lan_status(&self, instance: &str) -> Result<LanStatus> {
        let inst = self.core.find_instance(instance).await?;
        self.lan_status_of(&inst).await
    }

    async fn lan_files(&self, instance_id: &str) -> Result<Vec<InstalledContent>> {
        let mut files = self.list_disk(instance_id).await?;
        files.retain(is_e4mc);
        Ok(files)
    }

    async fn lan_status_of(&self, inst: &Instance) -> Result<LanStatus> {
        let files = self.lan_files(&inst.id).await?;
        let shown = files.iter().find(|c| c.enabled).or(files.first());
        Ok(LanStatus {
            instance_id: inst.id.clone(),
            installed: shown.is_some(),
            enabled: shown.is_some_and(|c| c.enabled) && loads_e4mc(&inst.game),
            file: shown.map(|c| c.file.clone()),
            version: shown.and_then(|c| c.version_number.clone()),
        })
    }

    /// Que todas las dependencias obligatorias de la build que se va a instalar tengan
    /// versión para ese loader y esa Minecraft. El instalador las salta con un aviso; aquí,
    /// sin ellas, e4mc no arranca.
    async fn check_dependencies(
        &self,
        builds: &[ContentVersion],
        loader: LoaderKind,
        mc: &str,
    ) -> Result<()> {
        let Some(best) = pick_best(builds.to_vec()) else {
            return Err(unsupported(loader, mc, None));
        };
        for dep in &best.dependencies {
            let (DependencyKind::Required, Some(project)) = (dep.kind, &dep.project_id) else {
                continue;
            };
            if self
                .versions(Source::Modrinth, project, Some(mc), Some(loader))
                .await?
                .is_empty()
            {
                return Err(unsupported(loader, mc, Some(project)));
            }
        }
        Ok(())
    }

    /// «Preparar para amigos»: deja e4mc instalado y activo.
    ///
    /// Primero pide a Modrinth las builds de e4mc para el loader y la versión de Minecraft
    /// de la instancia (en Vanilla, las de Fabric); sin ninguna da `lan_unsupported` y sin
    /// red `offline`, sin tocar nada. Con eso:
    ///
    /// - Una build de esas ya instalada y activa: no toca nada (`changed: false`).
    /// - Instalada y desactivada: la vuelve a activar.
    /// - Un e4mc que no es de esas builds (la instancia cambió de versión o de loader): lo
    ///   quita (`removed`) e instala el bueno.
    /// - Si no hay, lo instala con [`Content::install_many`], que elige la build para el
    ///   loader y la versión de Minecraft de la instancia (para 26.x Modrinth solo da la
    ///   `-modern`), la verifica con el hash de la API e instala Fabric API cuando la build
    ///   lo pide. Antes comprueba que esas dependencias tengan versión.
    /// - En Vanilla, aunque e4mc ya esté en `mods/` (Vanilla no lo carga), con
    ///   `switch_to_fabric` hace una copia y pasa la instancia a Fabric (la versión del
    ///   loader queda en «la más reciente»). Si después la instalación falla, la instancia
    ///   vuelve a Vanilla; la copia queda.
    pub async fn lan_setup(&self, instance: &str, opts: LanSetupOptions) -> Result<LanSetup> {
        let inst = self.core.find_instance(instance).await?;
        let mc = inst.game.mc.as_str();
        let loader = lan_loader(&inst.game)?;
        let builds = self
            .versions(Source::Modrinth, E4MC_PROJECT, Some(mc), Some(loader))
            .await?;
        if builds.is_empty() {
            return Err(unsupported(loader, mc, None));
        }
        let mut out = LanSetup {
            instance_id: inst.id.clone(),
            dry_run: opts.dry_run,
            changed: false,
            switched_to_fabric: false,
            backup: None,
            reenabled: false,
            removed: Vec::new(),
            install: None,
            status: self.lan_status_of(&inst).await?,
        };

        // Lo que hay en `mods/`: una build que sirve (mejor si está activa) y las que no.
        let fits = |c: &InstalledContent| {
            c.version_id
                .as_deref()
                .is_some_and(|v| builds.iter().any(|b| b.id == v))
        };
        let (good, stale): (Vec<_>, Vec<_>) = self
            .lan_files(&inst.id)
            .await?
            .into_iter()
            .partition(|c| fits(c));
        let good = good.iter().find(|c| c.enabled).or(good.first()).cloned();
        let switch = loader != inst.game.loader;
        if !switch && stale.is_empty() && good.as_ref().is_some_and(|c| c.enabled) {
            return Ok(out);
        }
        if good.is_none() {
            self.check_dependencies(&builds, loader, mc).await?;
        }
        out.changed = true;
        out.removed = stale.iter().map(|c| c.file.clone()).collect();
        out.reenabled = good.as_ref().is_some_and(|c| !c.enabled);
        if switch && !opts.switch_to_fabric {
            return Err(Error::InvalidInput(format!(
                "{} is a vanilla instance and e4mc needs Fabric: allow the switch to \
                 Fabric (a backup is made first)",
                inst.id
            )));
        }
        out.switched_to_fabric = switch;
        if opts.dry_run {
            // El plan del instalador depende del cambio a Fabric y de quitar lo viejo:
            // solo se da cuando no hay ni lo uno ni lo otro.
            if good.is_none() && !switch && stale.is_empty() {
                out.install = Some(self.install_e4mc(&inst.id, true).await?);
            }
            return Ok(out);
        }

        if switch {
            let game = GameVersion {
                mc: mc.to_owned(),
                loader,
                loader_version: None,
                extra: Default::default(),
            };
            let label = opts.backup_label.unwrap_or_else(|| BACKUP_LABEL.into());
            let (_, backup) = self
                .core
                .change_instance_version(&inst.id, game, Some(label))
                .await?;
            out.backup = backup;
        }
        let done = self.lan_finish(&inst.id, &stale, good.as_ref()).await;
        let install = match done {
            Ok(install) => install,
            Err(e) => {
                if switch {
                    let previous = inst.game.clone();
                    if let Err(re) = self
                        .core
                        .update_instance(&inst.id, |i| i.game = previous)
                        .await
                    {
                        tracing::warn!(error = %re, "could not switch the instance back to vanilla");
                    }
                }
                return Err(e);
            }
        };
        out.install = install;
        let now = self.core.get_instance(&inst.id).await?;
        out.status = self.lan_status_of(&now).await?;
        Ok(out)
    }

    /// Quita los e4mc que no sirven y deja activo el bueno, o lo instala.
    async fn lan_finish(
        &self,
        instance_id: &str,
        stale: &[InstalledContent],
        good: Option<&InstalledContent>,
    ) -> Result<Option<InstallOutcome>> {
        for c in stale {
            self.remove(instance_id, &format!("mod/{}", c.file)).await?;
        }
        match good {
            Some(c) => {
                if !c.enabled {
                    self.set_enabled(instance_id, &format!("mod/{}", c.file), true)
                        .await?;
                }
                Ok(None)
            }
            None => self.install_e4mc(instance_id, false).await.map(Some),
        }
    }

    async fn install_e4mc(&self, instance_id: &str, dry_run: bool) -> Result<InstallOutcome> {
        self.install_many(
            instance_id,
            Source::Modrinth,
            &[E4MC_PROJECT],
            None,
            None,
            dry_run,
        )
        .await
    }

    /// «Quitar e4mc»: lo desactiva (`.disabled`) sin borrarlo. Sin e4mc no hace nada.
    pub async fn lan_off(&self, instance: &str) -> Result<LanStatus> {
        let inst = self.core.find_instance(instance).await?;
        for c in self.lan_files(&inst.id).await? {
            if c.enabled {
                self.set_enabled(&inst.id, &format!("mod/{}", c.file), false)
                    .await?;
            }
        }
        self.lan_status_of(&inst).await
    }
}

impl Core {
    /// Ver [`Content::lan_setup`].
    pub async fn lan_setup(&self, instance: &str, opts: LanSetupOptions) -> Result<LanSetup> {
        self.content().lan_setup(instance, opts).await
    }

    /// Ver [`Content::lan_off`].
    pub async fn lan_off(&self, instance: &str) -> Result<LanStatus> {
        self.content().lan_off(instance).await
    }

    /// Ver [`Content::lan_status`].
    pub async fn lan_status(&self, instance: &str) -> Result<LanStatus> {
        self.content().lan_status(instance).await
    }

    /// El link de e4mc de la partida abierta, leído de su log (`read_log`). Sirve también
    /// cuando el juego se abrió desacoplado y sus líneas no pasan por el bus; con el juego
    /// cerrado no hay link, aunque el último log lo tenga.
    pub async fn lan_link(&self, instance: &str) -> Result<LanLink> {
        let inst = self.find_instance(instance).await?;
        let running = self.is_instance_running(&inst.id).await;
        let domain = if running {
            let log = self.read_log(&inst.id, LogSource::Latest, 0).await?;
            link_in(log.lines.iter().map(String::as_str))
        } else {
            None
        };
        Ok(LanLink {
            instance_id: inst.id,
            running,
            domain,
        })
    }
}

// ---------------------------------------------------------------------------
// Leer el log
// ---------------------------------------------------------------------------

/// Lo que dice de e4mc una línea del log.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LanLogLine {
    /// e4mc publicó el mundo con este dominio.
    Link(String),
    /// El link dejó de valer: `/e4mc stop`, un fallo de e4mc o el mundo se cerró.
    Ended,
}

macro_rules! re {
    ($name:ident, $pat:expr) => {
        static $name: LazyLock<Regex> =
            LazyLock::new(|| Regex::new($pat).expect("valid regular expression"));
    };
}

// Cabecera de log4j: `[hora] [hilo/NIVEL] ` y el logger justo detrás, como lo escriben
// Fabric y Quilt (`(e4mc) `) y Forge y NeoForge (`[e4mc/]: `). Anclada al principio: el
// chat que el servidor integrado escribe sin `[CHAT]` (`(Minecraft) <Ana> …`) lleva el
// logger del juego delante y no pasa por el de e4mc.
// [VERIFICAR el prefijo exacto con una sesión real; sale de los patrones de log4j de cada
// loader, no de un log visto.]
const CABECERA: &str = r"^\[[^\[\]]*\] \[[^\[\]]*/[A-Z]+\] ";
const LOGGER_E4MC: &str = r"(?:\(e4mc\) |\[e4mc/[^\[\]]*\]: )";
const CUALQUIER_LOGGER: &str = r"(?:\([^()]*\) |\[[^\[\]]*\]: )";

// `LOGGER.info("Domain assigned: {}", domain)` en `QuiclimeSession.java`.
re!(
    DOMINIO_ASIGNADO,
    &format!(r"{CABECERA}{LOGGER_E4MC}Domain assigned: (?P<domain>\S+)$")
);
// `LOGGER.error("error in e4mc", e)`: la sesión queda rota.
re!(
    FALLO_E4MC,
    &format!(r"{CABECERA}{LOGGER_E4MC}error in e4mc$")
);
// Respuesta de `/e4mc stop` (`text.e4mc_minecraft.closeServer`): llega por el chat, así que
// solo vale el mensaje del sistema tal cual, sin el `<nombre>` de un jugador delante. Desde
// 1.19.1 `ChatComponent` escribe la etiqueta del mensaje antes de `[CHAT]`, y la de un
// mensaje del sistema es `[System]` (la del chat sin firmar, `[Not Secure]`, no vale).
re!(
    PUBLICACION_PARADA,
    &format!(
        r"{CABECERA}{CUALQUIER_LOGGER}(?:\[System\] )?\[CHAT\] Local game no longer publicly hosted$"
    )
);
// El servidor integrado se para al salir del mundo, y con él la publicación.
// [VERIFICAR con una sesión real que e4mc no sigue publicando tras esa línea.]
re!(
    SERVIDOR_PARADO,
    &format!(r"{CABECERA}{CUALQUIER_LOGGER}Stopping server$")
);
// Formato que da el relay (`palabra-palabra.<relay>.e4mc.link`), en minúsculas.
re!(
    DOMINIO_E4MC,
    r"^[a-z0-9-]+-[a-z0-9-]+\.([a-z0-9-]+\.)*e4mc\.link$"
);

/// Largo máximo de un nombre de dominio.
const MAX_DOMINIO: usize = 253;

/// Lee una línea del log del juego. Solo acepta el dominio que escribe el logger de e4mc
/// (nunca una línea con `[CHAT]`, que cualquiera en la partida puede escribir) y con el
/// formato de los dominios de e4mc.
pub fn parse_log_line(line: &str) -> Option<LanLogLine> {
    // El vigilante pasa por aquí cada línea: lo barato primero.
    let candidata = [
        "Domain assigned: ",
        "error in e4mc",
        "publicly hosted",
        "Stopping server",
    ]
    .iter()
    .any(|m| line.contains(m));
    if !candidata {
        return None;
    }
    let limpia = strip_ansi(line);
    let linea = limpia.trim_end();
    if linea.contains("[CHAT]") {
        return PUBLICACION_PARADA
            .is_match(linea)
            .then_some(LanLogLine::Ended);
    }
    if let Some(c) = DOMINIO_ASIGNADO.captures(linea) {
        let domain = &c["domain"];
        return (domain.len() <= MAX_DOMINIO && DOMINIO_E4MC.is_match(domain))
            .then(|| LanLogLine::Link(domain.to_owned()));
    }
    (FALLO_E4MC.is_match(linea) || SERVIDOR_PARADO.is_match(linea)).then_some(LanLogLine::Ended)
}

/// El link vigente tras estas líneas, en orden: el último dominio, salvo que después se
/// haya dejado de publicar.
pub fn link_in<'a>(lines: impl IntoIterator<Item = &'a str>) -> Option<String> {
    lines
        .into_iter()
        .fold(None, |link, line| match parse_log_line(line) {
            Some(LanLogLine::Link(d)) => Some(d),
            Some(LanLogLine::Ended) => None,
            None => link,
        })
}
