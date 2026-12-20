//! Lanzamiento: argumentos, proceso del juego, logs y fin de partida.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Instant;

use serde::Serialize;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::Command;

use crate::auth::Session;
use crate::download::Verify;
use crate::events::{Event, LogStream};
use crate::install::{Installed, next_task_id};
use crate::instance::Instance;
use crate::launcher::Core;
use crate::meta::rules::{Features, Platform};
use crate::meta::version::ArgEntry;
use crate::{Error, Result};

pub const LAUNCHER_NAME: &str = "shard";
/// Primer argumento con el que el ejecutable actual hace de relé del log en
/// las partidas desacopladas; quien lo reciba debe llamar a [`run_log_relay`].
pub const LOG_RELAY_ARG: &str = "__mask-log";
/// El token llega al relé por el entorno, no por la línea de comandos.
const LOG_RELAY_SECRET_ENV: &str = "SHARD_LOG_SECRET";
const MIN_HEAP_MB: u32 = 512;
const KEPT_LOGS: usize = 10;

#[derive(Debug, Clone, Default)]
pub struct LaunchOptions {
    /// Cuenta (id o nombre); `None` = la activa.
    pub account: Option<String>,
    /// Entrar directamente a un servidor (`host[:puerto]`).
    pub server: Option<String>,
    /// Comprobar hashes de todo lo instalado.
    pub verify_files: bool,
    /// Quien lanza no se queda escuchando (CLI con `--detach`): la salida del
    /// juego va a `logs/latest.log` a través de un relé que oculta el token
    /// (el ejecutable actual relanzado con [`LOG_RELAY_ARG`]).
    pub detached: bool,
}

/// Comando listo para ejecutar. Lleva el token en `args` (Java) o en `stdin`
/// (Horizon): no se serializa y `Debug` lo oculta; para mostrarlo usar `masked_args`.
#[derive(Clone)]
pub struct LaunchCommand {
    /// `java` o, en Horizon, `horizon-client`.
    pub program: PathBuf,
    pub args: Vec<String>,
    pub cwd: PathBuf,
    secret: String,
    /// Se escribe en la entrada del proceso y se cierra (sesión de Horizon).
    stdin: Option<String>,
    /// Bedrock: argumentos del mismo programa que se ejecutan antes de lanzar y tienen que
    /// terminar bien (dejar elegida la build). Solo al lanzar de verdad, no con `--print`.
    pub setup: Option<Vec<String>>,
}

impl LaunchCommand {
    /// Argumentos con el token sustituido por `***`.
    pub fn masked_args(&self) -> Vec<String> {
        self.args.iter().map(|a| mask(a, &self.secret)).collect()
    }

    /// La sesión va por la entrada estándar y no en `args`.
    pub fn session_on_stdin(&self) -> bool {
        self.stdin.is_some()
    }
}

impl std::fmt::Debug for LaunchCommand {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LaunchCommand")
            .field("program", &self.program)
            .field("args", &self.masked_args())
            .field("stdin", &self.stdin.as_ref().map(|_| "***"))
            .field("cwd", &self.cwd)
            .finish()
    }
}

/// Paso previo de un motor de Bedrock (dejar elegida la build). Puede tardar: baja el juego.
async fn run_setup(program: &Path, args: &[String], cwd: &Path) -> Result<()> {
    tracing::info!(program = %program.display(), ?args, "preparing Bedrock");
    let out = Command::new(program)
        .args(args)
        .current_dir(cwd)
        .stdin(Stdio::null())
        .output()
        .await
        .map_err(|e| Error::io(program, e))?;
    if out.status.success() {
        return Ok(());
    }
    // BoL escribe sus errores en la salida estándar: se miran las dos.
    let text = format!(
        "{}\n{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    let tail: Vec<&str> = text
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .rev()
        .take(3)
        .collect();
    Err(Error::InvalidInput(format!(
        "the engine could not prepare the version ({}): {}",
        out.status,
        tail.into_iter().rev().collect::<Vec<_>>().join(" · ")
    )))
}

/// Lo que sale de preparar un lanzamiento.
enum Prepared {
    /// Un proceso que Shard lanza y sigue, con la cuenta cuya sesión usa (si usa una).
    Command(Instance, LaunchCommand, Option<String>),
    /// Bedrock abierto por entrega: Shard no lo sigue.
    Handoff(Instance, crate::bedrock::Handoff),
}

fn mask(s: &str, secret: &str) -> String {
    if secret.len() > 1 && s.contains(secret) {
        s.replace(secret, "***")
    } else {
        s.to_owned()
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct GameInfo {
    pub game_id: u64,
    pub instance_id: String,
    pub pid: Option<u32>,
    pub started_at: i64,
}

/// Lo que aporta el núcleo para construir los argumentos (separado para probarlo).
pub struct ArgsInput<'a> {
    pub installed: &'a Installed,
    pub instance: &'a Instance,
    pub session: &'a Session,
    pub game_dir: &'a Path,
    pub libraries_dir: &'a Path,
    pub memory_mb: u32,
    pub jvm_args: Vec<String>,
    pub server: Option<(String, u16)>,
    pub platform: &'a Platform,
}

/// Construye la lista de argumentos (sin el ejecutable de Java).
pub fn build_args(input: &ArgsInput) -> Vec<String> {
    let v = &input.installed.version;
    let platform = input.platform;
    let mut features = Features::new();
    let window = &input.instance.window;
    let has_resolution = window.width.is_some() && window.height.is_some();
    features.insert("has_custom_resolution".into(), has_resolution);

    let modern = v.arguments.is_some();
    let quick_play = modern
        && input.server.is_some()
        && v.arguments.as_ref().is_some_and(|a| {
            a.game.iter().any(|e| matches!(e, ArgEntry::Conditional { rules, .. }
                if rules.iter().any(|r| r.features.as_ref().is_some_and(|f| f.contains_key("is_quick_play_multiplayer")))))
        });
    if quick_play {
        features.insert("is_quick_play_multiplayer".into(), true);
    }

    let sep = platform.classpath_separator();
    let mut classpath: Vec<String> = input
        .installed
        .classpath
        .iter()
        .map(|p| p.display().to_string())
        .collect();
    classpath.push(input.installed.client_jar.display().to_string());

    let mut vars: HashMap<&str, String> = HashMap::new();
    let s = input.session;
    vars.insert("auth_player_name", s.name.clone());
    vars.insert("auth_uuid", s.uuid.clone());
    vars.insert("auth_access_token", s.access_token.expose().to_owned());
    vars.insert(
        "auth_session",
        format!("token:{}:{}", s.access_token.expose(), s.uuid),
    );
    vars.insert("auth_xuid", String::new());
    vars.insert("clientid", String::new());
    vars.insert("user_type", s.user_type.as_arg().to_owned());
    vars.insert("user_properties", "{}".into());
    vars.insert("version_name", v.id.clone());
    vars.insert(
        "version_type",
        v.kind.clone().unwrap_or_else(|| "release".into()),
    );
    vars.insert("game_directory", input.game_dir.display().to_string());
    vars.insert(
        "assets_root",
        input.installed.assets.root.display().to_string(),
    );
    vars.insert(
        "game_assets",
        input.installed.assets.game_assets.display().to_string(),
    );
    vars.insert(
        "assets_index_name",
        input.installed.assets.index_name.clone(),
    );
    vars.insert(
        "natives_directory",
        input.installed.natives_dir.display().to_string(),
    );
    vars.insert(
        "library_directory",
        input.libraries_dir.display().to_string(),
    );
    vars.insert("classpath_separator", sep.to_owned());
    vars.insert("classpath", classpath.join(sep));
    vars.insert("launcher_name", LAUNCHER_NAME.into());
    vars.insert("launcher_version", env!("CARGO_PKG_VERSION").into());
    if let (Some(w), Some(h)) = (window.width, window.height) {
        vars.insert("resolution_width", w.to_string());
        vars.insert("resolution_height", h.to_string());
    }
    if let Some((host, port)) = &input.server {
        vars.insert("quickPlayMultiplayer", format!("{host}:{port}"));
    }
    let subst = |arg: &str| substitute(arg, &vars);

    let mut out = vec![
        format!("-Xmx{}M", input.memory_mb),
        format!("-Xms{}M", MIN_HEAP_MB.min(input.memory_mb)),
    ];

    // JVM: del JSON o, en el formato antiguo, los mínimos equivalentes.
    match &v.arguments {
        Some(args) if !args.jvm.is_empty() => {
            for e in &args.jvm {
                out.extend(e.values(platform, &features).iter().map(|a| subst(a)));
            }
        }
        _ => {
            if platform.os == crate::meta::rules::Os::Osx {
                out.push("-XstartOnFirstThread".into());
            }
            out.push(subst("-Djava.library.path=${natives_directory}"));
            out.push(subst("-Dminecraft.launcher.brand=${launcher_name}"));
            out.push(subst("-Dminecraft.launcher.version=${launcher_version}"));
            out.push("-cp".into());
            out.push(subst("${classpath}"));
        }
    }
    // Los del usuario van después para que ganen.
    out.extend(input.jvm_args.iter().cloned());

    out.push(v.main_class.clone().unwrap_or_default());

    let mut game: Vec<String> = Vec::new();
    match (&v.arguments, &v.minecraft_arguments) {
        (Some(args), _) if !args.game.is_empty() => {
            for e in &args.game {
                game.extend(e.values(platform, &features).iter().map(|a| subst(a)));
            }
        }
        (_, Some(legacy)) => {
            game.extend(legacy.split_whitespace().map(subst));
            if has_resolution {
                game.extend(["--width".into(), vars["resolution_width"].clone()]);
                game.extend(["--height".into(), vars["resolution_height"].clone()]);
            }
        }
        _ => {}
    }
    if window.fullscreen {
        game.push("--fullscreen".into());
    }
    if let Some((host, port)) = &input.server
        && !quick_play
    {
        game.extend([
            "--server".into(),
            host.clone(),
            "--port".into(),
            port.to_string(),
        ]);
    }
    out.extend(game);
    out
}

/// Sustituye `${var}`; las desconocidas se dejan tal cual.
fn substitute(arg: &str, vars: &HashMap<&str, String>) -> String {
    let mut out = String::with_capacity(arg.len());
    let mut rest = arg;
    while let Some(start) = rest.find("${") {
        out.push_str(&rest[..start]);
        let after = &rest[start + 2..];
        match after.find('}') {
            Some(end) => {
                let name = &after[..end];
                match vars.get(name) {
                    Some(v) => out.push_str(v),
                    None => out.push_str(&rest[start..start + 2 + end + 1]),
                }
                rest = &after[end + 1..];
            }
            None => {
                out.push_str(&rest[start..]);
                rest = "";
            }
        }
    }
    out.push_str(rest);
    out
}

pub fn parse_server(s: &str) -> Result<(String, u16)> {
    let s = s.trim();
    if s.is_empty() {
        return Err(Error::InvalidInput("empty server address".into()));
    }
    // IPv6 entre corchetes: [::1]:25565
    if let Some(rest) = s.strip_prefix('[') {
        let (host, tail) = rest
            .split_once(']')
            .ok_or_else(|| Error::InvalidInput(format!("invalid address: {s}")))?;
        let port = match tail.strip_prefix(':') {
            Some(p) => p
                .parse()
                .map_err(|_| Error::InvalidInput(format!("invalid port: {p}")))?,
            None => 25565,
        };
        return Ok((host.to_owned(), port));
    }
    match s.rsplit_once(':') {
        Some((host, port)) if !host.contains(':') => {
            let port = port
                .parse()
                .map_err(|_| Error::InvalidInput(format!("invalid port: {port}")))?;
            Ok((host.to_owned(), port))
        }
        _ => Ok((s.to_owned(), 25565)),
    }
}

impl Core {
    /// Instala lo que falte y devuelve el comando de lanzamiento. No toca
    /// `accounts.json` (salvo un nombre nuevo de Mojang): marcar la cuenta como
    /// usada es cosa de `launch`, con el juego ya abierto.
    pub async fn prepare_launch(
        &self,
        instance_id: &str,
        opts: &LaunchOptions,
    ) -> Result<(Instance, LaunchCommand)> {
        match self.prepare_launch_with_account(instance_id, opts).await? {
            Prepared::Command(instance, cmd, _) => Ok((instance, cmd)),
            Prepared::Handoff(instance, h) => Err(Error::InvalidInput(format!(
                "{} opens through '{h}' and Shard stops tracking it: there is no command to show",
                instance.id
            ))),
        }
    }

    /// `prepare_launch` y el id de la cuenta cuya sesión se usó (Bedrock no usa cuenta), o
    /// la entrega de una instancia Bedrock que no corre como proceso propio.
    async fn prepare_launch_with_account(
        &self,
        instance_id: &str,
        opts: &LaunchOptions,
    ) -> Result<Prepared> {
        let mut instance = self.get_instance(instance_id).await?;
        if instance.game.loader == crate::instance::LoaderKind::Horizon {
            let (instance, cmd, account) = self.prepare_horizon_launch(instance, opts).await?;
            return Ok(Prepared::Command(instance, cmd, Some(account)));
        }
        if instance.game.loader == crate::instance::LoaderKind::Bedrock {
            return self.prepare_bedrock_launch(instance).await;
        }
        let settings = self.settings().await;
        // Cuenta y sesión primero: sin ellas no se descarga nada.
        let account = self.resolve(opts.account.as_deref()).await?;
        let (session, yggdrasil_base) = self.session_with_account(&account).await?;
        let version_id = self.prepare_instance_loader(&mut instance).await?;
        let verify = if opts.verify_files {
            Verify::Full
        } else {
            Verify::Size
        };
        let installed = self
            .install_version_de(Some(&instance.id), &version_id, verify)
            .await?;

        let game_dir = self.instance_game_dir(&instance.id)?;
        tokio::fs::create_dir_all(&game_dir)
            .await
            .map_err(|e| Error::io(&game_dir, e))?;
        self.map_assets_to_resources_with(&installed.assets, &game_dir, verify)
            .await?;

        let major = installed.version.java_major();
        let java = match &instance.java.path {
            Some(p) => p.clone(),
            None => self.java_for(major, Some(&instance.id)).await?,
        };

        let server = opts.server.as_deref().map(parse_server).transpose()?;
        let mut jvm_args = instance
            .java
            .jvm_args
            .clone()
            .unwrap_or_else(|| settings.default_jvm_args.clone());
        if let Some(base) = yggdrasil_base {
            let cache = self
                .paths()
                .http_cache_dir()
                .with_file_name("authlib-injector");
            let injector = crate::auth::yggdrasil::launch_args(self.http(), &base, &cache).await?;
            jvm_args.extend(injector);
        }
        let platform = Platform::current();
        let libraries_dir = self.paths().libraries_dir();
        let args = build_args(&ArgsInput {
            installed: &installed,
            instance: &instance,
            session: &session,
            game_dir: &game_dir,
            libraries_dir: &libraries_dir,
            memory_mb: instance.memory_mb(settings.default_memory_mb),
            jvm_args,
            server,
            platform: &platform,
        });
        Ok(Prepared::Command(
            instance,
            LaunchCommand {
                program: java,
                args,
                cwd: game_dir,
                secret: session.access_token.expose().to_owned(),
                stdin: None,
                setup: None,
            },
            Some(account.id),
        ))
    }

    /// Bedrock: el motor da un proceso propio (se lanza como Java, sin cuenta ni secreto)
    /// o una entrega.
    async fn prepare_bedrock_launch(&self, instance: Instance) -> Result<Prepared> {
        match self.bedrock_launch(&instance).await? {
            crate::bedrock::Launch::Process {
                program,
                args,
                setup,
            } => {
                let cwd = self.instance_dir(&instance.id)?;
                Ok(Prepared::Command(
                    instance,
                    LaunchCommand {
                        program,
                        args,
                        cwd,
                        secret: String::new(),
                        stdin: None,
                        setup,
                    },
                    None,
                ))
            }
            crate::bedrock::Launch::Handoff(h) => Ok(Prepared::Handoff(instance, h)),
        }
    }

    /// Abre una entrega de Bedrock. Para quien escucha es una partida que empieza y termina
    /// enseguida (código 0, 0 s): Shard no puede seguirla.
    async fn launch_handoff(
        &self,
        instance: Instance,
        handoff: crate::bedrock::Handoff,
    ) -> Result<GameInfo> {
        tracing::info!(%handoff, "opening Bedrock (handoff)");
        crate::bedrock::host::open(&handoff).await?;
        let game_id = next_task_id();
        let info = GameInfo {
            game_id,
            instance_id: instance.id.clone(),
            pid: None,
            started_at: crate::fsutil::now_secs(),
        };
        if let Err(e) = self.record_play_session(&instance.id, 0).await {
            tracing::warn!(error = %e, "could not record the game");
        }
        self.inner.events.emit(Event::GameStarted {
            game_id,
            instance_id: instance.id.clone(),
            pid: None,
        });
        self.inner.events.emit(Event::GameExited {
            game_id,
            instance_id: instance.id,
            code: Some(0),
            seconds_played: 0,
        });
        Ok(info)
    }

    /// Horizon: `horizon-client` con la sesión por stdin (Launch API).
    async fn prepare_horizon_launch(
        &self,
        instance: Instance,
        opts: &LaunchOptions,
    ) -> Result<(Instance, LaunchCommand, String)> {
        use crate::horizon::api;
        let account = self.resolve(opts.account.as_deref()).await?;
        let (session, _) = self.session_with_account(&account).await?;
        // Antes de preparar: sin cuenta Microsoft no se sigue.
        let session_json = api::session_json(&session)?;
        let build = self
            .horizon_ready_build(&instance, opts.account.as_deref())
            .await?;
        let game_dir = self.instance_game_dir(&instance.id)?;
        tokio::fs::create_dir_all(&game_dir)
            .await
            .map_err(|e| Error::io(&game_dir, e))?;
        let prepared = self.horizon_prepared_dir(&build.tag)?;
        let server = opts.server.as_deref().map(parse_server).transpose()?;
        let args = api::client_args(&api::ClientArgs {
            info: &build.info,
            prepared: &prepared,
            game_dir: &game_dir,
            width: instance.window.width,
            height: instance.window.height,
            fullscreen: instance.window.fullscreen,
            server,
        });
        Ok((
            instance,
            LaunchCommand {
                program: build.dir.join(crate::horizon::exe("horizon-client")),
                args,
                cwd: game_dir,
                secret: session.access_token.expose().to_owned(),
                stdin: Some(session_json),
                setup: None,
            },
            account.id,
        ))
    }

    /// Java para una versión mayor: la encuentra o, con red, la instala.
    ///
    /// `owner` es la instancia que la pide, para el progreso de la descarga.
    pub(crate) async fn java_for(&self, major: u32, owner: Option<&str>) -> Result<PathBuf> {
        if let Some(found) = self.find_java(major).await? {
            return Ok(found.path);
        }
        if self.http().is_offline() {
            return Err(Error::JavaRequired { major });
        }
        Ok(self.install_java_para(owner, major).await?.path)
    }

    pub async fn running_games(&self) -> Vec<GameInfo> {
        self.inner.games.lock().await.values().cloned().collect()
    }

    /// Lanza la instancia. Devuelve al arrancar el proceso; el fin de la
    /// partida llega como `Event::GameExited`.
    pub async fn launch(&self, instance_id: &str, opts: LaunchOptions) -> Result<GameInfo> {
        // Si la instancia ya tiene una partida viva (p. ej. el juego de prueba de una
        // bisección cuyo dueño murió), restaurar mods y `options.txt` bajo ese juego
        // vivo es peor que negarse: se comprueba antes de tocar nada.
        self.check_instance_free(instance_id).await?;
        // Una bisección interrumpida deja mods desactivados: jugar así un mundo
        // le quita sus bloques. Primero se deshace.
        crate::doctor::bisect::warn_restored(
            instance_id,
            self.restore_pending_bisect(instance_id).await?,
        );
        self.launch_now(instance_id, opts).await
    }

    /// Ni otra partida si «varias partidas» está desactivado, ni dos sobre la misma
    /// instancia: dos juegos sobre la misma carpeta `game/` se pisan `options.txt`,
    /// `config/` y los registros, aunque se permitan varias partidas o la abriera
    /// otro proceso (`--detach`, otra CLI, una sesión anterior de la app).
    async fn check_instance_free(&self, instance_id: &str) -> Result<()> {
        let allow_multiple = self.settings().await.allow_multiple_games;
        if !allow_multiple && !self.inner.games.lock().await.is_empty() {
            return Err(Error::GameAlreadyRunning);
        }
        if self.is_instance_running(instance_id).await {
            return Err(Error::InstanceRunning(instance_id.to_owned()));
        }
        Ok(())
    }

    /// `launch` sin tocar la instantánea de la bisección (la usa la propia bisección).
    pub(crate) async fn launch_now(
        &self,
        instance_id: &str,
        opts: LaunchOptions,
    ) -> Result<GameInfo> {
        self.check_instance_free(instance_id).await?;
        let (instance, cmd, account_id) =
            match self.prepare_launch_with_account(instance_id, &opts).await? {
                Prepared::Command(instance, cmd, account) => (instance, cmd, account),
                Prepared::Handoff(instance, h) => return self.launch_handoff(instance, h).await,
            };
        // Preparar puede tardar minutos (sesión, descargas, Java): otro proceso o este
        // mismo pudo abrir la instancia mientras tanto. Se vuelve a mirar justo antes
        // de abrir el juego, así la ventana pasa de minutos a milisegundos. Entre esta
        // comprobación y el `.last_launch.json` de más abajo queda una ventana entre
        // procesos (dos lanzamientos que lleguen aquí a la vez); cerrarla del todo
        // pide un candado de archivo por instancia.
        if self.is_instance_running(instance_id).await {
            return Err(Error::InstanceRunning(instance_id.to_owned()));
        }
        // Un registro `running` de un proceso ya muerto, cuyo vigilante aún vacía
        // los logs, no se pisa sin sumarlo: el vigilante lo vería reemplazado y no
        // sumaría nada. Solo esta instancia: las demás las cierran el arranque de
        // la app y `instance list`, y el sondeo de la UI las que llegó a ver vivas,
        // sin hacer esperar a este lanzamiento.
        // Va antes de abrir el juego: su `latest.log` nuevo falsearía el final
        // estimado.
        if let Err(e) = self
            .reconcile_instances(std::slice::from_ref(&instance.id))
            .await
        {
            tracing::warn!(error = %e, "could not close the previous game of the instance");
        }
        if let Some(setup) = &cmd.setup {
            run_setup(&cmd.program, setup, &cmd.cwd).await?;
        }
        tracing::info!(program = %cmd.program.display(), args = ?cmd.masked_args(), "lanzando");

        let logs_dir = self.instance_dir(&instance.id)?.join("logs");
        let mut log_file = open_new_log(&logs_dir).await?;

        let mut command = Command::new(&cmd.program);
        command
            .args(&cmd.args)
            .current_dir(&cmd.cwd)
            .stdin(if cmd.stdin.is_some() {
                Stdio::piped()
            } else {
                Stdio::null()
            });
        if opts.detached {
            // El relé reabre `latest.log` en modo añadir.
            drop(log_file.take());
            let (out, err) = match spawn_log_relay(&logs_dir.join("latest.log"), &cmd.secret) {
                Ok(writer) => {
                    let err = writer.try_clone().map_err(|e| Error::io(&logs_dir, e))?;
                    (Stdio::from(writer), Stdio::from(err))
                }
                Err(e) => {
                    tracing::warn!(error = %e, "could not open the log relay; the game output is discarded");
                    (Stdio::null(), Stdio::null())
                }
            };
            command.stdout(out).stderr(err);
        } else {
            command.stdout(Stdio::piped()).stderr(Stdio::piped());
        }
        detach(&mut command);
        let mut child = command.spawn().map_err(|e| Error::io(&cmd.program, e))?;
        // Suelta las copias del extremo de escritura: el relé termina con el juego.
        drop(command);
        if let (Some(text), Some(mut stdin)) = (&cmd.stdin, child.stdin.take()) {
            // Escribir y cerrar: el juego lee la sesión hasta el fin de la entrada.
            if let Err(e) = stdin.write_all(text.as_bytes()).await {
                tracing::warn!(error = %e, "could not hand the session to the game");
            }
            drop(stdin);
        }

        let game_id = next_task_id();
        let info = GameInfo {
            game_id,
            instance_id: instance.id.clone(),
            pid: child.id(),
            started_at: crate::fsutil::now_secs(),
        };
        self.inner.games.lock().await.insert(game_id, info.clone());
        self.write_launch_record(
            &instance.id,
            &crate::sessions::LaunchRecord {
                started_at: info.started_at,
                pid: info.pid,
                running: true,
                ended_at: None,
                stop_requested: false,
            },
        )
        .await
        .unwrap_or_else(|e| tracing::warn!(error = %e, "could not save the game record"));
        self.inner.events.emit(Event::GameStarted {
            game_id,
            instance_id: instance.id.clone(),
            pid: info.pid,
        });

        let (tx, mut rx) = tokio::sync::mpsc::channel::<(LogStream, String)>(1024);
        if let Some(out) = child.stdout.take() {
            spawn_reader(out, LogStream::Stdout, tx.clone());
        }
        if let Some(err) = child.stderr.take() {
            spawn_reader(err, LogStream::Stderr, tx.clone());
        }
        drop(tx);

        let core = self.clone();
        let pid = info.pid;
        let started_at = info.started_at;
        let secret = cmd.secret.clone();
        let instance_id = instance.id.clone();
        tokio::spawn(async move {
            let started = Instant::now();
            let mut log_file = log_file;
            let mut crash_report = None;
            let mut lan = LanWatch::default();
            while let Some((stream, line)) = rx.recv().await {
                let line = mask(&line, &secret);
                if let Some(f) = log_file.as_mut() {
                    let _ = f.write_all(line.as_bytes()).await;
                    let _ = f.write_all(b"\n").await;
                }
                if let Some(path) = crate::logs::crash_report_path(&line) {
                    crash_report = Some(path);
                }
                let lan_event = lan.line(&line, game_id, &instance_id);
                core.inner.events.emit(Event::GameLog {
                    game_id,
                    stream,
                    line,
                });
                if let Some(e) = lan_event {
                    core.inner.events.emit(e);
                }
            }
            if let Some(f) = log_file.as_mut() {
                let _ = f.flush().await;
            }
            let status = child.wait().await.ok();
            let code = status.as_ref().and_then(|s| s.code());
            let signal = status.as_ref().and_then(exit_signal);
            let asked_here = core.inner.stopped.lock().unwrap().remove(&game_id);
            // También la cierra Shard desde otro proceso (`stop_instance`).
            let asked = asked_here || core.stop_requested(&instance_id, pid, started_at).await;
            let seconds = started.elapsed().as_secs();
            // Primero se cierra el registro: así otro proceso no la cuenta también.
            core.end_watched_session(&instance_id, pid, started_at, seconds)
                .await;
            core.inner.games.lock().await.remove(&game_id);
            if let Some(e) = lan.end(game_id, &instance_id) {
                core.inner.events.emit(e);
            }
            if let Some(signal) = crash_of(crash_report.is_some(), code, signal, asked) {
                core.inner.events.emit(Event::GameCrashed {
                    game_id,
                    instance_id: instance_id.clone(),
                    crash_report,
                    signal,
                });
            }
            core.inner.events.emit(Event::GameExited {
                game_id,
                instance_id,
                code,
                seconds_played: seconds,
            });
        });
        // Con el juego ya abierto: escribir `accounts.json` (fsync) y avisar a la UI
        // antes habría retrasado el arranque. Si falla, la partida sigue.
        if let Some(account_id) = account_id
            && let Err(e) = self.mark_account_used(&account_id).await
        {
            tracing::warn!(error = %e, "could not mark the account as used");
        }
        Ok(info)
    }
}

/// El link de e4mc de una partida, según las líneas que van pasando
/// (`crate::lan::parse_log_line`). Da el evento que toca cuando cambia.
#[derive(Default)]
struct LanWatch {
    domain: Option<String>,
}

impl LanWatch {
    fn line(&mut self, line: &str, game_id: u64, instance_id: &str) -> Option<Event> {
        match crate::lan::parse_log_line(line)? {
            crate::lan::LanLogLine::Link(domain) => {
                if self.domain.as_deref() == Some(domain.as_str()) {
                    return None;
                }
                self.domain = Some(domain.clone());
                Some(Event::LanLink {
                    game_id,
                    instance_id: instance_id.to_owned(),
                    domain,
                })
            }
            crate::lan::LanLogLine::Ended => self.end(game_id, instance_id),
        }
    }

    /// Fin de la publicación (o del juego): el evento solo si había link.
    fn end(&mut self, game_id: u64, instance_id: &str) -> Option<Event> {
        self.domain.take().map(|_| Event::LanLinkEnded {
            game_id,
            instance_id: instance_id.to_owned(),
        })
    }
}

/// Si el cierre del juego es un fallo: `Some(señal)` (la señal que lo mató, si
/// la hubo y no la pidió Shard) cuando hay crash report, un código distinto de
/// 0 o una señal que no pidió Shard; `None`, un cierre normal.
fn crash_of(
    has_report: bool,
    code: Option<i32>,
    signal: Option<i32>,
    asked: bool,
) -> Option<Option<i32>> {
    let signal = signal.filter(|_| !asked);
    (has_report || code.is_some_and(|c| c != 0) || signal.is_some()).then_some(signal)
}

/// La señal de Unix que mató al proceso (`None` si salió solo, y siempre en Windows).
fn exit_signal(status: &std::process::ExitStatus) -> Option<i32> {
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;
        status.signal()
    }
    #[cfg(not(unix))]
    {
        let _ = status;
        None
    }
}

/// Nombre de una señal de Unix (`11` → `SIGSEGV`); `None` si no es una común.
pub fn signal_name(signal: i32) -> Option<&'static str> {
    #[cfg(unix)]
    {
        Some(match signal {
            libc::SIGHUP => "SIGHUP",
            libc::SIGINT => "SIGINT",
            libc::SIGQUIT => "SIGQUIT",
            libc::SIGILL => "SIGILL",
            libc::SIGTRAP => "SIGTRAP",
            libc::SIGABRT => "SIGABRT",
            libc::SIGBUS => "SIGBUS",
            libc::SIGFPE => "SIGFPE",
            libc::SIGKILL => "SIGKILL",
            libc::SIGUSR1 => "SIGUSR1",
            libc::SIGSEGV => "SIGSEGV",
            libc::SIGUSR2 => "SIGUSR2",
            libc::SIGPIPE => "SIGPIPE",
            libc::SIGALRM => "SIGALRM",
            libc::SIGTERM => "SIGTERM",
            _ => return None,
        })
    }
    #[cfg(not(unix))]
    {
        let _ = signal;
        None
    }
}

impl Core {
    /// Cierra el juego `game_id` (y su grupo de procesos) y lo anota como pedido
    /// por Shard: que muera por la señal no se avisa como fallo. `false` si esa
    /// partida no está en marcha.
    pub async fn stop_game(&self, game_id: u64) -> bool {
        let Some(pid) = self
            .inner
            .games
            .lock()
            .await
            .get(&game_id)
            .and_then(|g| g.pid)
        else {
            return false;
        };
        // Antes de la señal: el vigilante mira la marca al saber cómo murió.
        self.inner.stopped.lock().unwrap().insert(game_id);
        kill_group(pid);
        true
    }
}

pub(crate) fn kill_group(pid: u32) {
    // 0 y 1 no son un juego: `kill(0)` cerraría el grupo de este proceso.
    if pid <= 1 {
        return;
    }
    #[cfg(unix)]
    unsafe {
        // El juego se lanza en su propio grupo: se cierra entero. Si no es jefe de
        // un grupo (lo abrió otro programa), al menos el proceso.
        if libc::kill(-(pid as i32), libc::SIGKILL) != 0 {
            libc::kill(pid as i32, libc::SIGKILL);
        }
    }
    #[cfg(windows)]
    {
        let _ = std::process::Command::new("taskkill")
            .args(["/PID", &pid.to_string(), "/T", "/F"])
            .status();
    }
}

/// Tope de bytes de una línea de la salida del juego. Más largo (una barra de
/// progreso con `\r`, un mod que no escribe `\n`) se corta en trozos, sin perder
/// bytes, para que la memoria del launcher y del relé no crezca sin límite.
const MAX_LINE: usize = 64 * 1024;

pub(crate) fn spawn_reader<R>(
    reader: R,
    stream: LogStream,
    tx: tokio::sync::mpsc::Sender<(LogStream, String)>,
) where
    R: tokio::io::AsyncRead + Unpin + Send + 'static,
{
    tokio::spawn(async move {
        let mut reader = BufReader::new(reader);
        // Cola de un carácter UTF-8 cortado por el tope, para la línea siguiente.
        let mut line = Vec::new();
        loop {
            let fin = match read_line_capped(&mut reader, &mut line, MAX_LINE).await {
                Ok(Lectura::Nada) => break,
                Ok(Lectura::Linea) => false,
                Ok(Lectura::Ultima) => true,
                Err(_) => break,
            };
            let mut tail = Vec::new();
            if line.last() == Some(&b'\n') {
                line.pop();
                if line.last() == Some(&b'\r') {
                    line.pop();
                }
            } else if !fin
                && let Err(e) = std::str::from_utf8(&line)
                && e.error_len().is_none()
            {
                // Corte a mitad de un carácter: se pasa a la línea siguiente.
                // Al final de la entrada no hay línea siguiente: queda no UTF-8.
                tail = line.split_off(e.valid_up_to());
            }
            // Bytes no UTF-8: se ignora la línea.
            if let Ok(text) = String::from_utf8(std::mem::take(&mut line))
                && tx.send((stream, text)).await.is_err()
            {
                break;
            }
            if fin {
                break;
            }
            line = tail;
        }
    });
}

/// Qué dejó `read_line_capped` en el búfer.
#[derive(Debug, PartialEq)]
enum Lectura {
    /// Nada: la entrada ya había terminado.
    Nada,
    /// Una línea (con `\n`) o un trozo de `cap` bytes; puede haber más detrás.
    Linea,
    /// Lo último de la entrada, sin `\n` final.
    Ultima,
}

/// Añade a `buf` hasta el próximo `\n` (incluido) o hasta que `buf` tenga `cap`
/// bytes.
async fn read_line_capped<R>(
    reader: &mut BufReader<R>,
    buf: &mut Vec<u8>,
    cap: usize,
) -> std::io::Result<Lectura>
where
    R: tokio::io::AsyncRead + Unpin,
{
    loop {
        let avail = reader.fill_buf().await?;
        if avail.is_empty() {
            return Ok(if buf.is_empty() {
                Lectura::Nada
            } else {
                Lectura::Ultima
            });
        }
        if buf.len() >= cap {
            // Una línea de justo `cap` bytes no deja una línea vacía detrás.
            if avail[0] == b'\n' {
                buf.push(b'\n');
                reader.consume(1);
            }
            return Ok(Lectura::Linea);
        }
        let room = (cap - buf.len()).min(avail.len());
        if let Some(i) = avail[..room].iter().position(|&b| b == b'\n') {
            buf.extend_from_slice(&avail[..=i]);
            reader.consume(i + 1);
            return Ok(Lectura::Linea);
        }
        buf.extend_from_slice(&avail[..room]);
        reader.consume(room);
    }
}

/// Arranca el relé de log (desacoplado) y devuelve el extremo de escritura de
/// su entrada.
///
/// Dentro del AppImage `current_exe` está en el montaje `/tmp/.mount_*`, y aun así
/// sirve: el runtime (type2) solo desmonta cuando se cierran todos los extremos de
/// lectura de su pipe de keepalive, que la CLI recibe como fd 3 sin `O_CLOEXEC`.
/// `Command` no cierra fds heredados, así que el relé (y el juego) lo heredan y el
/// montaje sigue vivo hasta que sale el último de ellos, no al salir la CLI.
fn spawn_log_relay(log: &Path, secret: &str) -> std::io::Result<std::io::PipeWriter> {
    let (reader, writer) = std::io::pipe()?;
    let mut relay = Command::new(std::env::current_exe()?);
    relay
        .arg(LOG_RELAY_ARG)
        .arg(log)
        .env(LOG_RELAY_SECRET_ENV, secret)
        .stdin(Stdio::from(reader))
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    detach(&mut relay);
    relay.spawn()?;
    Ok(writer)
}

/// Relé de las partidas desacopladas: copia stdin al final de `log` línea a
/// línea, con el token sustituido por `***`, hasta que el juego cierra su salida.
pub fn run_log_relay(log: &Path) -> std::io::Result<()> {
    let secret = std::env::var(LOG_RELAY_SECRET_ENV).unwrap_or_default();
    let file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(log)?;
    relay_masked(
        std::io::stdin().lock(),
        std::io::LineWriter::new(file),
        &secret,
    )
}

fn relay_masked(
    mut input: impl std::io::BufRead,
    mut out: impl std::io::Write,
    secret: &str,
) -> std::io::Result<()> {
    use std::io::Read;
    let secret = secret.as_bytes();
    // Lo pendiente: una línea a medias y, tras un corte por el tope, la cola
    // que podría ser el principio del token.
    let mut line = Vec::new();
    loop {
        let room = MAX_LINE.saturating_sub(line.len()).max(1) as u64;
        let n = std::io::BufRead::read_until(&mut (&mut input).take(room), b'\n', &mut line)?;
        if n == 0 {
            out.write_all(&mask_bytes(&line, secret))?;
            break;
        }
        if line.last() == Some(&b'\n') {
            out.write_all(&mask_bytes(&line, secret))?;
            line.clear();
        } else if line.len() >= MAX_LINE {
            // Corte por el tope: lo que podría ser un token a medias espera.
            let keep = secret.len().saturating_sub(1).min(MAX_LINE / 2);
            let (head, used) = mask_prefix(&line, secret, keep);
            out.write_all(&head)?;
            line.drain(..used);
        }
    }
    out.flush()
}

/// Enmascara el principio de `line` dejando sin tocar un final de a lo sumo
/// `keep` bytes que aún podrían ser el comienzo de un token. Devuelve lo
/// enmascarado y cuántos bytes de `line` se han consumido.
fn mask_prefix(line: &[u8], secret: &[u8], keep: usize) -> (Vec<u8>, usize) {
    if secret.len() <= 1 {
        return (line.to_vec(), line.len());
    }
    let mut out = Vec::with_capacity(line.len());
    let mut i = 0;
    while i < line.len() {
        if line[i..].starts_with(secret) {
            out.extend_from_slice(b"***");
            i += secret.len();
        } else if line.len() - i <= keep && secret.starts_with(&line[i..]) {
            break;
        } else {
            out.push(line[i]);
            i += 1;
        }
    }
    (out, i)
}

/// Como `mask`, sobre bytes (la salida del juego puede no ser UTF-8).
fn mask_bytes(line: &[u8], secret: &[u8]) -> Vec<u8> {
    mask_prefix(line, secret, 0).0
}

/// El juego no muere si se cierra el launcher o se pulsa Ctrl+C en la CLI.
pub(crate) fn detach(command: &mut Command) {
    #[cfg(unix)]
    {
        command.process_group(0);
    }
    #[cfg(windows)]
    {
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
        command.creation_flags(CREATE_NO_WINDOW | CREATE_NEW_PROCESS_GROUP);
    }
}

/// `(segundo, sufijo)` de un `launch-<dígitos>[-<dígitos>].log`; `None` si el nombre no encaja.
fn launch_log_key(name: &str) -> Option<(u64, u64)> {
    let rest = name.strip_prefix("launch-")?.strip_suffix(".log")?;
    let (secs, n) = match rest.split_once('-') {
        Some((secs, n)) => (secs, n),
        None => (rest, "0"),
    };
    let num = |t: &str| {
        (!t.is_empty() && t.bytes().all(|b| b.is_ascii_digit()))
            .then(|| t.parse().ok())
            .flatten()
    };
    Some((num(secs)?, num(n)?))
}

/// Rota `logs/latest.log` y abre uno nuevo; conserva los últimos `KEPT_LOGS`.
async fn open_new_log(dir: &Path) -> Result<Option<tokio::fs::File>> {
    tokio::fs::create_dir_all(dir)
        .await
        .map_err(|e| Error::io(dir, e))?;
    let latest = dir.join("latest.log");
    if latest.exists() {
        let stamp = crate::fsutil::now_secs();
        // Dos lanzamientos en el mismo segundo no deben pisar el log anterior: `rename` sobrescribe.
        let mut target = dir.join(format!("launch-{stamp}.log"));
        let mut n = 1;
        while target.exists() {
            target = dir.join(format!("launch-{stamp}-{n}.log"));
            n += 1;
        }
        let _ = tokio::fs::rename(&latest, target).await;
    }
    // Solo `launch-<segundo>[-<n>].log`: lo ajeno (`launch-notas.txt`) ni cuenta ni se borra.
    let mut old: Vec<((u64, u64), PathBuf)> = std::fs::read_dir(dir)
        .map(|rd| {
            rd.filter_map(|e| e.ok().map(|e| e.path()))
                .filter_map(|p| {
                    let key = launch_log_key(&p.file_name()?.to_string_lossy())?;
                    Some((key, p))
                })
                .collect()
        })
        .unwrap_or_default();
    // Por número (segundo y sufijo, ausente = 0): `-2` va antes que `-10`.
    old.sort();
    while old.len() > KEPT_LOGS {
        let _ = tokio::fs::remove_file(old.remove(0).1).await;
    }
    Ok(tokio::fs::File::create(&latest).await.ok())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::auth::UserType;
    use crate::install::AssetsLayout;
    use crate::instance::{GameVersion, LoaderKind};
    use crate::meta::VersionInfo;
    use crate::meta::rules::{Arch, Os};
    use crate::secrets::Secret;

    fn load(path: &str) -> VersionInfo {
        let text = std::fs::read_to_string(format!(
            "{}/tests/fixtures/{path}",
            env!("CARGO_MANIFEST_DIR")
        ))
        .unwrap();
        serde_json::from_str(&text).unwrap()
    }

    fn instance() -> Instance {
        serde_json::from_value(serde_json::json!({
            "schema": 1, "id": "prueba", "name": "Prueba",
            "game": { "mc": "26.2", "loader": "fabric", "loader_version": "0.19.3" },
            "created_at": 0
        }))
        .unwrap()
    }

    fn installed(version: VersionInfo, virtual_assets: bool) -> Installed {
        Installed {
            client_jar: PathBuf::from("/d/versions/x/x.jar"),
            classpath: vec![
                PathBuf::from("/d/libraries/a.jar"),
                PathBuf::from("/d/libraries/b.jar"),
            ],
            natives_dir: PathBuf::from(format!("/d/natives/{}", version.id)),
            assets: AssetsLayout {
                index_name: version.asset_index.as_ref().unwrap().id.clone(),
                root: PathBuf::from("/d/assets"),
                game_assets: PathBuf::from(if virtual_assets {
                    "/d/assets/virtual/legacy"
                } else {
                    "/d/assets"
                }),
                map_to_resources: false,
            },
            version,
        }
    }

    fn session(offline: bool) -> Session {
        Session {
            uuid: "5627dd98e6be3c21b8a8e92344183641".into(),
            name: "Steve".into(),
            access_token: Secret::new(if offline { "0" } else { "TOKEN_SECRETO" }),
            user_type: if offline {
                UserType::Legacy
            } else {
                UserType::Msa
            },
        }
    }

    fn args_for(
        version: VersionInfo,
        inst: &Instance,
        server: Option<(String, u16)>,
        os: Os,
    ) -> Vec<String> {
        let inst_val = installed(version, false);
        let platform = Platform::new(os, Arch::X86_64);
        build_args(&ArgsInput {
            installed: &inst_val,
            instance: inst,
            session: &session(false),
            game_dir: Path::new("/d/instances/prueba/game"),
            libraries_dir: Path::new("/d/libraries"),
            memory_mb: 8192,
            jvm_args: vec!["-XX:+UseG1GC".into()],
            server,
            platform: &platform,
        })
    }

    #[test]
    fn fabric_26_2_linux() {
        let v = load("fabric/fabric-loader-0.19.3-26.2.json").merge_onto(load("mojang/26.2.json"));
        let mut inst = instance();
        inst.window.width = Some(1600);
        inst.window.height = Some(900);
        let args = args_for(v, &inst, Some(("mc.example.org".into(), 25565)), Os::Linux);
        let joined = args.join(" ");
        assert_eq!(&args[..2], ["-Xmx8192M", "-Xms512M"]);
        assert!(joined.contains(
            "-Dorg.lwjgl.system.SharedLibraryExtractPath=/d/natives/fabric-loader-0.19.3-26.2/lwjgl"
        ));
        assert!(joined.contains("-cp /d/libraries/a.jar:/d/libraries/b.jar:/d/versions/x/x.jar"));
        assert!(!joined.contains("-XstartOnFirstThread"));
        // Usuario después de los del JSON; clase de Fabric; resolución y quickPlay.
        let main = args
            .iter()
            .position(|a| a == "net.fabricmc.loader.impl.launch.knot.KnotClient")
            .unwrap();
        assert_eq!(args[main - 1], "-XX:+UseG1GC");
        assert!(joined.contains("--width 1600 --height 900"));
        assert!(joined.contains("--quickPlayMultiplayer mc.example.org:25565"));
        assert!(!joined.contains("--server"));
        assert!(!joined.contains("--demo"));
        assert!(!joined.contains("${"), "{joined}");
        assert!(joined.contains("--accessToken TOKEN_SECRETO"));
    }

    #[test]
    fn shard_jvm_args_precede_main_class_and_use_yggdrasil_session() {
        let installed = installed(load("mojang/1.8.9.json"), false);
        let mut session = session(false);
        session.user_type = UserType::Mojang;
        let agent = "-javaagent:/d/cache with spaces/authlib-injector.jar=https://auth.example.org";
        let prefetched = "-Dauthlibinjector.yggdrasil.prefetched=e30=";
        let args = build_args(&ArgsInput {
            installed: &installed,
            instance: &instance(),
            session: &session,
            game_dir: Path::new("/d/game"),
            libraries_dir: Path::new("/d/libraries"),
            memory_mb: 8192,
            jvm_args: vec![agent.into(), prefetched.into()],
            server: None,
            platform: &Platform::new(Os::Linux, Arch::X86_64),
        });
        let main = args
            .iter()
            .position(|arg| arg == "net.minecraft.client.main.Main")
            .unwrap();
        assert_eq!(&args[main - 2..main], [agent, prefetched]);
        for (flag, value) in [
            ("--uuid", session.uuid.as_str()),
            ("--accessToken", session.access_token.expose()),
            ("--userType", "mojang"),
        ] {
            assert!(
                args[main + 1..]
                    .windows(2)
                    .any(|pair| pair[0] == flag && pair[1] == value)
            );
        }
    }

    #[test]
    fn legacy_1_8_9_windows() {
        let v = load("mojang/1.8.9.json");
        let inst = instance();
        let args = args_for(
            v,
            &inst,
            Some(("play.example.org".into(), 25570)),
            Os::Windows,
        );
        let joined = args.join(" ");
        assert!(joined.contains("-Djava.library.path=/d/natives/1.8.9"));
        assert!(joined.contains("/d/libraries/a.jar;/d/libraries/b.jar;/d/versions/x/x.jar"));
        assert!(joined.contains("net.minecraft.client.main.Main --username Steve"));
        assert!(joined.contains("--userType msa"));
        assert!(joined.contains("--server play.example.org --port 25570"));
        assert!(!joined.contains("--width"));
        assert!(!joined.contains("${"), "{joined}");
    }

    #[test]
    fn mac_pone_xstartonfirstthread() {
        let args = args_for(load("mojang/1.20.1.json"), &instance(), None, Os::Osx);
        assert!(args.contains(&"-XstartOnFirstThread".to_owned()));
    }

    #[test]
    fn servidores() {
        assert_eq!(parse_server("mc.org").unwrap(), ("mc.org".into(), 25565));
        assert_eq!(
            parse_server("mc.org:1234").unwrap(),
            ("mc.org".into(), 1234)
        );
        assert_eq!(parse_server("[::1]:7").unwrap(), ("::1".into(), 7));
        assert!(parse_server("mc.org:x").is_err());
        assert!(parse_server("").is_err());
    }

    #[test]
    fn mascara_y_crash() {
        assert_eq!(mask("--accessToken abc123", "abc123"), "--accessToken ***");
        assert_eq!(mask("x 0 y", "0"), "x 0 y");
        assert_eq!(
            crate::logs::crash_report_path(
                "#@!@# Game crashed! Crash report saved to: #@!@# /g/crash-reports/c.txt"
            ),
            Some(PathBuf::from("/g/crash-reports/c.txt"))
        );
        let _ = GameVersion {
            mc: "1".into(),
            loader: LoaderKind::Vanilla,
            loader_version: None,
        };
    }

    #[test]
    fn rele_oculta_el_token_en_cada_linea() {
        let input: &[u8] =
            b"arranca --accessToken tok123 ok\n\xff binario tok123tok123\nsin salto tok123";
        let mut out = Vec::new();
        relay_masked(input, &mut out, "tok123").unwrap();
        assert_eq!(
            out,
            b"arranca --accessToken *** ok\n\xff binario ******\nsin salto ***".to_vec()
        );
        let mut same = Vec::new();
        relay_masked(&b"x\n"[..], &mut same, "").unwrap();
        assert_eq!(same, b"x\n");
    }

    #[test]
    fn substitute_casos_borde() {
        let vars: HashMap<&str, String> = [
            ("a", "1".to_owned()),
            ("b", "2".to_owned()),
            ("vacia", String::new()),
        ]
        .into();
        // Adyacentes y vacías.
        assert_eq!(substitute("${a}${b}", &vars), "12");
        assert_eq!(substitute("x${vacia}y", &vars), "xy");
        // Desconocidas (incluido el nombre vacío) se dejan tal cual y no cortan las siguientes.
        assert_eq!(substitute("${nada}-${a}", &vars), "${nada}-1");
        assert_eq!(substitute("${}${a}", &vars), "${}1");
        // `${` sin cerrar: se copia el resto sin tocar.
        assert_eq!(substitute("pre ${a", &vars), "pre ${a");
        assert_eq!(substitute("${a} ${", &vars), "1 ${");
        // Un `$` o `{` sueltos no son variables.
        assert_eq!(substitute("$a {b} $", &vars), "$a {b} $");
    }

    #[test]
    fn mask_bytes_casos_borde() {
        // Secreto vacío o de 1 byte: no se enmascara (taparía casi todo el log).
        assert_eq!(mask_bytes(b"abc", b""), b"abc");
        assert_eq!(mask_bytes(b"a0b0", b"0"), b"a0b0");
        // Al final de la línea, con y sin salto.
        assert_eq!(mask_bytes(b"clave tok\n", b"tok"), b"clave ***\n");
        assert_eq!(mask_bytes(b"x tok", b"tok"), b"x ***");
        // Repetido y solapado: no se pierde ni se duplica texto.
        assert_eq!(mask_bytes(b"tok tok", b"tok"), b"*** ***");
        assert_eq!(mask_bytes(b"aaaa", b"aa"), b"******");
        assert_eq!(mask_bytes(b"aaa", b"aa"), b"***a");
        // Línea más corta que el secreto.
        assert_eq!(mask_bytes(b"to", b"tok"), b"to");
    }

    fn launch_logs(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|n| n.starts_with("launch-"))
            .collect();
        names.sort();
        names
    }

    #[tokio::test]
    async fn open_new_log_no_pierde_logs_en_el_mismo_segundo() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        // Tres lanzamientos seguidos: los dos primeros `latest.log` deben quedar archivados aunque
        // ambos renombres caigan en el mismo segundo.
        for contenido in ["primero", "segundo", ""] {
            let file = open_new_log(dir).await.unwrap();
            assert!(file.is_some());
            std::fs::write(dir.join("latest.log"), contenido).unwrap();
        }
        let mut archivados: Vec<String> = launch_logs(dir)
            .iter()
            .map(|n| std::fs::read_to_string(dir.join(n)).unwrap())
            .collect();
        archivados.sort();
        assert_eq!(archivados, ["primero", "segundo"]);
    }

    #[tokio::test]
    async fn open_new_log_conserva_los_ultimos_kept_logs() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        for i in 0..12 {
            std::fs::write(dir.join(format!("launch-10000000{i:02}.log")), "").unwrap();
        }
        std::fs::write(dir.join("otro.txt"), "").unwrap();
        std::fs::write(dir.join("latest.log"), "último").unwrap();
        open_new_log(dir).await.unwrap();
        let quedan = launch_logs(dir);
        assert_eq!(quedan.len(), KEPT_LOGS);
        // Se borran los más viejos y se conserva el recién archivado.
        assert!(!quedan.contains(&"launch-1000000000.log".to_owned()));
        assert!(!quedan.contains(&"launch-1000000002.log".to_owned()));
        assert!(quedan.contains(&"launch-1000000011.log".to_owned()));
        assert!(
            quedan
                .iter()
                .any(|n| std::fs::read_to_string(dir.join(n)).unwrap() == "último")
        );
        assert!(dir.join("otro.txt").exists());
        assert_eq!(std::fs::read_to_string(dir.join("latest.log")).unwrap(), "");
    }

    #[tokio::test]
    async fn open_new_log_ordena_los_sufijos_por_numero() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        // Doce archivados del mismo segundo (`S`, `S-1` … `S-11`) y el `latest.log` que se archiva
        // ahora: sobran tres, y son los de número más bajo (no `-10` y `-11`, que son más nuevos).
        std::fs::write(dir.join("launch-1000000000.log"), "").unwrap();
        for n in 1..=11 {
            std::fs::write(dir.join(format!("launch-1000000000-{n}.log")), "").unwrap();
        }
        std::fs::write(dir.join("latest.log"), "nuevo").unwrap();
        open_new_log(dir).await.unwrap();
        let quedan = launch_logs(dir);
        assert_eq!(quedan.len(), KEPT_LOGS);
        for n in ["", "-1", "-2"] {
            assert!(
                !quedan.contains(&format!("launch-1000000000{n}.log")),
                "{n} debía borrarse"
            );
        }
        for n in 3..=11 {
            assert!(
                quedan.contains(&format!("launch-1000000000-{n}.log")),
                "-{n} debía quedarse"
            );
        }
    }

    #[tokio::test]
    async fn open_new_log_ignora_lo_que_no_es_un_log_de_lanzamiento() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        for i in 0..KEPT_LOGS - 1 {
            std::fs::write(dir.join(format!("launch-10000000{i:02}.log")), "").unwrap();
        }
        // Con el archivado hay justo `KEPT_LOGS`: los ajenos no deben empujar el borrado de un log real.
        for ajeno in ["launch-notas.txt", "launch-x.log"] {
            std::fs::write(dir.join(ajeno), "ajeno").unwrap();
        }
        std::fs::write(dir.join("latest.log"), "").unwrap();
        open_new_log(dir).await.unwrap();
        assert_eq!(launch_logs(dir).len(), KEPT_LOGS + 2);
        assert!(dir.join("launch-1000000000.log").exists());
        assert_eq!(
            std::fs::read_to_string(dir.join("launch-notas.txt")).unwrap(),
            "ajeno"
        );
        assert_eq!(
            std::fs::read_to_string(dir.join("launch-x.log")).unwrap(),
            "ajeno"
        );
    }

    #[tokio::test]
    async fn open_new_log_rota_primero_el_sin_sufijo() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        // `launch-S.log` es anterior a `launch-S-1.log` (mismo segundo, archivado después).
        std::fs::write(dir.join("launch-1000000000.log"), "").unwrap();
        std::fs::write(dir.join("launch-1000000000-1.log"), "").unwrap();
        for i in 1..KEPT_LOGS - 1 {
            std::fs::write(dir.join(format!("launch-10000000{i:02}.log")), "").unwrap();
        }
        std::fs::write(dir.join("latest.log"), "").unwrap();
        open_new_log(dir).await.unwrap();
        let quedan = launch_logs(dir);
        assert_eq!(quedan.len(), KEPT_LOGS);
        assert!(!quedan.contains(&"launch-1000000000.log".to_owned()));
        assert!(quedan.contains(&"launch-1000000000-1.log".to_owned()));
    }
}

#[cfg(test)]
mod props {
    use proptest::prelude::*;

    use super::*;
    use crate::proptest_util::{config, weird_string};

    /// Nombres que empiezan por `launch-` pero no son un log de lanzamiento.
    const AJENOS: [&str; 7] = [
        "launch-notas.txt",
        "launch-x.log",
        "launch-.log",
        "launch--1.log",
        "launch-1000000000-a.log",
        "launch-1000000000-1-2.log",
        "launch-1000000000.log.bak",
    ];

    /// Entrega los bytes en trozos de los tamaños dados (rotando), como un pipe.
    struct Chunked<'a> {
        data: &'a [u8],
        pos: usize,
        sizes: &'a [usize],
        turn: usize,
    }

    impl std::io::Read for Chunked<'_> {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            let size = self.sizes[self.turn % self.sizes.len()];
            self.turn += 1;
            let n = size.min(buf.len()).min(self.data.len() - self.pos);
            buf[..n].copy_from_slice(&self.data[self.pos..self.pos + n]);
            self.pos += n;
            Ok(n)
        }
    }

    /// Trozo de la salida del juego: el token entero, un prefijo o un sufijo
    /// propios suyos, caracteres sacados de él (formen o no el token) o bytes
    /// cualquiera. Los índices se resuelven contra el token en `armar`.
    #[derive(Debug, Clone)]
    enum Pieza {
        Token,
        Prefijo(prop::sample::Index),
        Sufijo(prop::sample::Index),
        DelToken(Vec<prop::sample::Index>),
        Bytes(Vec<u8>),
    }

    impl Arbitrary for Pieza {
        type Parameters = ();
        type Strategy = BoxedStrategy<Pieza>;

        fn arbitrary_with((): ()) -> Self::Strategy {
            prop_oneof![
                3 => Just(Pieza::Token),
                3 => any::<prop::sample::Index>().prop_map(Pieza::Prefijo),
                1 => any::<prop::sample::Index>().prop_map(Pieza::Sufijo),
                3 => prop::collection::vec(any::<prop::sample::Index>(), 0..8).prop_map(Pieza::DelToken),
                2 => prop::collection::vec(any::<u8>(), 0..12).prop_map(Pieza::Bytes),
            ]
            .boxed()
        }
    }

    /// Tokens: hexadecimales cortos (con repeticiones fáciles de pegar entre
    /// sí), de alfabeto JWT (base64url y `.`) y a veces tan largos como un
    /// JWT de verdad, que ninguna ventana ni arrastre de tamaño fijo cubre.
    fn token() -> impl Strategy<Value = String> {
        prop_oneof![
            3 => "[0-9a-f]{6,40}",
            3 => "[A-Za-z0-9._-]{6,40}",
            1 => "[A-Za-z0-9._-]{300,1500}",
        ]
    }

    fn armar(pieces: &[Pieza], secret: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        for p in pieces {
            match p {
                Pieza::Token => out.extend_from_slice(secret),
                // Propios: de 1 a len-1 bytes.
                Pieza::Prefijo(i) => {
                    out.extend_from_slice(&secret[..1 + i.index(secret.len() - 1)]);
                }
                Pieza::Sufijo(i) => {
                    out.extend_from_slice(&secret[1 + i.index(secret.len() - 1)..]);
                }
                Pieza::DelToken(ix) => {
                    out.extend(ix.iter().map(|i| secret[i.index(secret.len())]));
                }
                Pieza::Bytes(b) => out.extend_from_slice(b),
            }
        }
        out
    }

    /// Oráculo: cada aparición del token, de izquierda a derecha y sin solapes,
    /// por `***`. Como el token no tiene `\n`, da lo mismo hacerlo por líneas.
    fn reemplazar(input: &[u8], secret: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        let mut rest = input;
        while let Some(at) = rest.windows(secret.len()).position(|w| w == secret) {
            out.extend_from_slice(&rest[..at]);
            out.extend_from_slice(b"***");
            rest = &rest[at + secret.len()..];
        }
        out.extend_from_slice(rest);
        out
    }

    /// Nombres `launch-*` de `dir`, ordenados.
    fn launch_logs(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|n| n.starts_with("launch-"))
            .collect();
        names.sort();
        names
    }

    /// `AsyncRead` que entrega los bytes en trozos de los tamaños dados (rotando).
    struct ChunkedAsync {
        data: Vec<u8>,
        pos: usize,
        sizes: Vec<usize>,
        turn: usize,
    }

    impl tokio::io::AsyncRead for ChunkedAsync {
        fn poll_read(
            mut self: std::pin::Pin<&mut Self>,
            _: &mut std::task::Context<'_>,
            buf: &mut tokio::io::ReadBuf<'_>,
        ) -> std::task::Poll<std::io::Result<()>> {
            let size = self.sizes[self.turn % self.sizes.len()];
            self.turn += 1;
            let n = size.min(buf.remaining()).min(self.data.len() - self.pos);
            buf.put_slice(&self.data[self.pos..self.pos + n]);
            self.pos += n;
            std::task::Poll::Ready(Ok(()))
        }
    }

    /// Salida sin saltos de línea (o con pocos): trozos de caracteres de 1, 2 y 4
    /// bytes repetidos hasta unos 400 KiB, para que el tope caiga en cualquier
    /// parte, también dentro de un carácter.
    fn texto_largo() -> impl Strategy<Value = String> {
        let pieza = (
            prop::sample::select(&['a', 'é', '€', '😀', '\n'][..]),
            1usize..60_000,
        )
            .prop_map(|(c, n)| {
                if c == '\n' {
                    "\n".to_owned()
                } else {
                    c.to_string().repeat(n)
                }
            });
        prop::collection::vec(pieza, 1..8).prop_map(|v| v.concat())
    }

    /// Lo que emite `spawn_reader` con esa entrada, en orden.
    fn lineas_del_juego(data: Vec<u8>, sizes: Vec<usize>) -> Vec<String> {
        let rt = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        rt.block_on(async {
            let (tx, mut rx) = tokio::sync::mpsc::channel(1024);
            spawn_reader(
                ChunkedAsync {
                    data,
                    pos: 0,
                    sizes,
                    turn: 0,
                },
                LogStream::Stdout,
                tx,
            );
            let mut lines = Vec::new();
            while let Some((_, line)) = rx.recv().await {
                lines.push(line);
                // Un lector que no termina llenaría esto sin parar.
                assert!(lines.len() < 10_000, "el lector no termina");
            }
            lines
        })
    }

    /// Una entrada que acaba a mitad de un carácter UTF-8 (el juego muere en
    /// plena escritura) termina el lector, sin líneas inventadas.
    #[test]
    fn el_lector_termina_si_la_entrada_acaba_en_medio_de_un_caracter() {
        for data in [&b"hola\xc3"[..], b"\xe2\x82", b"\xf0"] {
            assert!(
                lineas_del_juego(data.to_vec(), vec![3]).is_empty(),
                "{data:?}"
            );
        }
        // Las líneas completas de antes sí llegan.
        let lines = lineas_del_juego(b"uno\ndos\r\nhola\xc3".to_vec(), vec![2]);
        assert_eq!(lines, ["uno", "dos"]);
    }

    /// Cada escritura que hace el relé.
    #[derive(Default)]
    struct Escrituras(Vec<Vec<u8>>);

    impl std::io::Write for Escrituras {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            self.0.push(buf.to_vec());
            Ok(buf.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    proptest! {
        #![proptest_config(config(24))]

        /// Una línea sin `\n` (o con muy pocos) no llega entera a la consola: cada
        /// línea tiene como mucho `MAX_LINE` bytes, no se pierde ni se inventa
        /// nada (salvo los `\n`) y ningún carácter queda partido.
        #[test]
        fn el_lector_acota_las_lineas(
            text in texto_largo(),
            sizes in prop::collection::vec(1usize..70_000, 1..5),
        ) {
            let lines = lineas_del_juego(text.clone().into_bytes(), sizes);
            prop_assert!(lines.iter().all(|l| l.len() <= MAX_LINE));
            prop_assert_eq!(lines.concat(), text.replace('\n', ""));
        }

        /// El relé escribe como mucho `MAX_LINE` bytes de golpe, aunque el token
        /// caiga justo en el borde de un corte, y solo cambia el token por `***`.
        #[test]
        fn el_rele_acota_las_lineas_y_enmascara_en_el_corte(
            secret in "[A-Za-z0-9._-]{6,40}",
            before in (MAX_LINE - 45)..(MAX_LINE + 45),
            filler in prop::sample::select(&[b'a', b'\r', 0xffu8][..]),
            extra in 0usize..3 * MAX_LINE,
            read_sizes in prop::collection::vec(1usize..70_000, 1..5),
        ) {
            let mut input = vec![filler; before];
            input.extend_from_slice(secret.as_bytes());
            input.extend(std::iter::repeat_n(filler, extra));
            input.extend_from_slice(secret.as_bytes());
            let reader = std::io::BufReader::with_capacity(
                8 * 1024,
                Chunked { data: &input, pos: 0, sizes: &read_sizes, turn: 0 },
            );
            let mut out = Escrituras::default();
            relay_masked(reader, &mut out, &secret).unwrap();
            prop_assert!(out.0.iter().all(|w| w.len() <= MAX_LINE));
            prop_assert_eq!(out.0.concat(), reemplazar(&input, secret.as_bytes()));
        }
    }

    proptest! {
        #![proptest_config(config(256))]

        /// Sin variables conocidas el argumento queda igual; una conocida se
        /// sustituye y lo de alrededor no cambia.
        #[test]
        fn sustituciones(
            arg in "([a-z${}_]|\\PC){0,40}",
            pre in "[^$]{0,10}",
            post in "[^$]{0,10}",
            value in "\\PC{0,10}",
        ) {
            prop_assert_eq!(substitute(&arg, &HashMap::new()), arg.clone());
            let vars = HashMap::from([("auth_token", value.clone())]);
            let _ = substitute(&arg, &vars);
            let out = substitute(&format!("{pre}${{auth_token}}{post}"), &vars);
            prop_assert_eq!(out, format!("{pre}{value}{post}"));
        }

        /// El secreto (un token: sin `*`) nunca queda en lo que se escribe.
        #[test]
        fn el_secreto_no_se_escapa(
            line in prop::collection::vec(prop::sample::select(&[b'a', b'b', b'c', b'*', 0xff][..]), 0..40),
            secret in "[abc]{2,4}",
        ) {
            let masked = mask_bytes(&line, secret.as_bytes());
            prop_assert!(!masked.windows(secret.len()).any(|w| w == secret.as_bytes()));
            let text = String::from_utf8_lossy(&line).into_owned();
            prop_assert!(!mask(&text, &secret).contains(&secret));
        }

        /// El relé de las partidas desacopladas escribe la salida del juego con el
        /// token cambiado por `***` y nada más, sea cual sea el troceo de las
        /// lecturas, haya bytes que no son UTF-8 o falte el salto final. El
        /// resultado se compara con un reemplazo de izquierda a derecha, sin
        /// solapes, sobre toda la entrada; entre medias hay prefijos y sufijos
        /// del token y ruido con sus mismos caracteres (`aaab123` con `aab123`).
        #[test]
        fn el_rele_solo_cambia_el_token(
            secret in token(),
            pieces in prop::collection::vec(any::<Pieza>(), 0..24),
            cap in 1usize..9,
            read_sizes in prop::collection::vec(1usize..9, 1..6),
        ) {
            let input = armar(&pieces, secret.as_bytes());
            let reader = std::io::BufReader::with_capacity(cap, Chunked { data: &input, pos: 0, sizes: &read_sizes, turn: 0 });
            let mut out = Vec::new();
            relay_masked(reader, &mut out, &secret).unwrap();
            prop_assert!(!out.windows(secret.len()).any(|w| w == secret.as_bytes()));
            prop_assert_eq!(out, reemplazar(&input, secret.as_bytes()));
        }

        /// `launch-<stamp>[-<n>].log` que ya existían (también los del mismo
        /// segundo, `now`) más varios lanzamientos seguidos: ningún log anterior
        /// se pierde mientras no se rote (menos de `KEPT_LOGS`).
        /// Los nombres usan el reloj real (`now_secs`): si el segundo cambia a
        /// mitad del caso la propiedad se sigue cumpliendo, pero ese caso no
        /// ejercita las colisiones creadas de antemano.
        #[test]
        fn los_lanzamientos_seguidos_no_pierden_logs(
            had_latest in any::<bool>(),
            same_second in prop::collection::btree_set(0u32..6, 0..6),
            launches in 1usize..5,
        ) {
            let tmp = tempfile::tempdir().unwrap();
            let dir = tmp.path();
            let now = crate::fsutil::now_secs();
            let mut expected = Vec::new();
            for n in &same_second {
                let name = if *n == 0 { format!("launch-{now}.log") } else { format!("launch-{now}-{n}.log") };
                std::fs::write(dir.join(name), format!("previo-{n}")).unwrap();
                expected.push(format!("previo-{n}"));
            }
            if had_latest {
                std::fs::write(dir.join("latest.log"), "inicial").unwrap();
                expected.push("inicial".to_owned());
            }
            let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
            for i in 0..launches {
                prop_assert!(rt.block_on(open_new_log(dir)).unwrap().is_some());
                // El nuevo `latest.log` empieza vacío.
                prop_assert_eq!(std::fs::read(dir.join("latest.log")).unwrap(), b"");
                std::fs::write(dir.join("latest.log"), format!("lanzamiento-{i}")).unwrap();
                if i + 1 < launches {
                    expected.push(format!("lanzamiento-{i}"));
                }
            }
            let mut archived: Vec<String> = launch_logs(dir)
                .iter()
                .map(|n| std::fs::read_to_string(dir.join(n)).unwrap())
                .collect();
            archived.sort();
            expected.sort();
            prop_assert_eq!(archived, expected);
        }

        /// Con más de `KEPT_LOGS` archivados se borran los más antiguos según el
        /// orden real (segundo, y dentro del segundo el sin sufijo primero y
        /// luego `-1`, `-2`… como números); el recién archivado y lo que no
        /// encaja con `launch-<segundo>[-<n>].log` (aunque empiece por
        /// `launch-`) ni cuenta ni se borra.
        #[test]
        fn la_rotacion_borra_los_mas_antiguos(
            // (segundo, sufijo): 0 = sin sufijo. Pocos segundos y sufijos hasta 40
            // para que haya más de 10 archivos en el mismo segundo.
            old in prop::collection::btree_set((0u32..4, 0u32..40), 0..45),
            ajenos in prop::collection::btree_set(0usize..AJENOS.len(), 0..AJENOS.len()),
        ) {
            let tmp = tempfile::tempdir().unwrap();
            let dir = tmp.path();
            let name = |(s, n): (u32, u32)| {
                let stamp = 1_000_000_000 + s;
                if n == 0 { format!("launch-{stamp}.log") } else { format!("launch-{stamp}-{n}.log") }
            };
            for key in &old {
                std::fs::write(dir.join(name(*key)), "").unwrap();
            }
            std::fs::write(dir.join("otro.txt"), "ajeno").unwrap();
            for i in &ajenos {
                std::fs::write(dir.join(AJENOS[*i]), "ajeno").unwrap();
            }
            std::fs::write(dir.join("latest.log"), "nuevo").unwrap();
            let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
            rt.block_on(open_new_log(dir)).unwrap();

            // El archivado es de ahora: más nuevo que cualquiera de `old`.
            let keep = (KEPT_LOGS - 1).min(old.len());
            let mut expected: Vec<String> = old.iter().rev().take(keep).map(|k| name(*k)).collect();
            let archived: Vec<String> = launch_logs(dir)
                .into_iter()
                .filter(|n| std::fs::read_to_string(dir.join(n)).unwrap() == "nuevo")
                .collect();
            prop_assert_eq!(archived.len(), 1, "el recién archivado debe sobrevivir");
            expected.extend(archived);
            expected.extend(ajenos.iter().map(|i| AJENOS[*i].to_owned()));
            expected.sort();
            prop_assert_eq!(launch_logs(dir), expected);
            prop_assert_eq!(std::fs::read_to_string(dir.join("otro.txt")).unwrap(), "ajeno");
        }

        #[test]
        fn servidores_cualquiera(s in prop_oneof![weird_string(), "\\[?[a-z0-9.:]{0,12}\\]?(:[0-9]{0,6})?"]) {
            if let Ok((host, _)) = parse_server(&s) {
                prop_assert!(!host.is_empty() || s.trim().starts_with('['));
            }
        }
    }

    proptest! {
        #![proptest_config(config(256))]

        /// Un cierre es un fallo si hay crash report, un código ≠ 0 o una señal
        /// que no pidió Shard; la señal que se avisa es la que mató al juego,
        /// y ninguna si la pidió Shard.
        #[test]
        fn el_cierre_por_senal_es_un_fallo_salvo_si_lo_pidio_shard(
            has_report in any::<bool>(),
            code in proptest::option::of(any::<i32>()),
            signal in proptest::option::of(1i32..65),
            asked in any::<bool>(),
        ) {
            let fallo = crash_of(has_report, code, signal, asked);
            let por_senal = signal.is_some() && !asked;
            prop_assert_eq!(
                fallo.is_some(),
                has_report || code.is_some_and(|c| c != 0) || por_senal
            );
            if let Some(avisada) = fallo {
                prop_assert_eq!(avisada, signal.filter(|_| !asked));
            }
        }
    }

    #[test]
    fn el_cierre_normal_no_es_un_fallo() {
        assert_eq!(crash_of(false, Some(0), None, false), None);
        assert_eq!(crash_of(false, Some(0), None, true), None);
        assert_eq!(crash_of(false, None, None, false), None);
    }

    #[cfg(unix)]
    #[test]
    fn nombres_de_las_senales_comunes() {
        assert_eq!(signal_name(libc::SIGSEGV), Some("SIGSEGV"));
        assert_eq!(signal_name(libc::SIGABRT), Some("SIGABRT"));
        assert_eq!(signal_name(libc::SIGKILL), Some("SIGKILL"));
        assert_eq!(signal_name(0), None);
        assert_eq!(signal_name(1000), None);
    }
}
