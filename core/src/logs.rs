//! Análisis de la salida de consola del juego: niveles, hilos, continuaciones
//! (stack traces), ruta del crash report y un anillo de líneas recientes.

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::LazyLock;

use regex::Regex;
use serde::Serialize;

use crate::doctor::{newest_file, read_tail};
use crate::{Core, Error, Result};

/// Capacidad por defecto del anillo de líneas de una instancia.
pub const DEFAULT_LOG_CAPACITY: usize = 5000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum LogLevel {
    Trace,
    Debug,
    Info,
    Warn,
    Error,
    Fatal,
    Unknown,
}

impl LogLevel {
    /// Interpreta el nombre de nivel de log4j/java.util.logging.
    pub fn parse(s: &str) -> LogLevel {
        match s.to_ascii_uppercase().as_str() {
            "TRACE" | "FINEST" | "FINER" => LogLevel::Trace,
            "DEBUG" | "FINE" | "CONFIG" => LogLevel::Debug,
            "INFO" => LogLevel::Info,
            "WARN" | "WARNING" => LogLevel::Warn,
            "ERROR" | "SEVERE" => LogLevel::Error,
            "FATAL" => LogLevel::Fatal,
            _ => LogLevel::Unknown,
        }
    }
}

pub use crate::events::LogStream;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct LogLine {
    /// Número de orden dentro del `LogBuffer` (0 hasta que se inserta).
    pub seq: u64,
    /// Instante en que se leyó la línea (ms desde la época Unix).
    pub timestamp_ms: i64,
    /// `HH:MM:SS` tal como aparece en la línea.
    pub time: Option<String>,
    pub level: LogLevel,
    pub thread: Option<String>,
    pub logger: Option<String>,
    pub message: String,
    /// Línea original sin secuencias ANSI ni salto final.
    pub raw: String,
    /// Línea sin cabecera (stack trace, salida de un mod…).
    pub continuation: bool,
    pub stream: LogStream,
}

macro_rules! re {
    ($name:ident, $pat:expr) => {
        static $name: LazyLock<Regex> =
            LazyLock::new(|| Regex::new($pat).expect("expresión regular válida"));
    };
}

re!(
    ANSI,
    r"\x1b\[[0-9;?]*[ -/]*[@-~]|\x1b\][^\x07\x1b]*(?:\x07|\x1b\\)|\x1b[@-Z\\-_]"
);
// `[12:34:56] [Render thread/INFO] [logger/]: msg`, `[main/WARN] (Minecraft) msg`,
// y la variante de Forge con fecha: `[12Oct2026 12:34:56.789]`.
re!(
    BRACKET_THREAD_LEVEL,
    r"^\[(?P<time>(?:\d{1,2}[A-Za-z]{3}\d{4} )?\d{2}:\d{2}:\d{2}(?:[.,]\d+)?)\] \[(?P<thread>[^\]]*?)/(?P<level>[A-Za-z]+)\](?: \[(?P<logger>[^\]]*)\])?(?: \((?P<logger2>[^)]*)\))?:? ?(?P<msg>.*)$"
);
// `[12:34:56 INFO]: msg` (servidor vanilla y launchers antiguos).
re!(
    BRACKET_TIME_LEVEL,
    r"^\[(?P<time>\d{2}:\d{2}:\d{2}) (?P<level>[A-Za-z]+)\]:? ?(?P<msg>.*)$"
);
// `2026-10-11 12:34:56,123 [INFO] msg` / `2026-10-11T12:34:56 WARN msg`.
re!(
    ISO_LEVEL,
    r"^\d{4}-\d{2}-\d{2}[ T](?P<time>\d{2}:\d{2}:\d{2})(?:[.,]\d+)?\s+\[?(?P<level>TRACE|DEBUG|INFO|WARN|WARNING|ERROR|SEVERE|FATAL)\]?:?\s*(?P<msg>.*)$"
);
re!(TIME_ONLY, r"\d{2}:\d{2}:\d{2}");
re!(
    CRASH_PATH,
    r"(?i)crash report (?:has been )?saved to:?\s+(?:#@!@#\s*)?(?P<path>.+?)\s*$"
);

/// Quita secuencias de escape ANSI (colores, cursor).
pub fn strip_ansi(s: &str) -> String {
    ANSI.replace_all(s, "").into_owned()
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

fn non_empty(s: Option<regex::Match<'_>>) -> Option<String> {
    s.map(|m| m.as_str().trim().trim_end_matches('/').trim().to_owned())
        .filter(|s| !s.is_empty())
}

/// Parsea una línea de consola. `prev_level` es el nivel de la línea anterior:
/// las líneas sin cabecera lo heredan.
pub fn parse_line(raw: &str, stream: LogStream, prev_level: LogLevel) -> LogLine {
    let raw = strip_ansi(raw.trim_end_matches(['\n', '\r']));
    let mut line = LogLine {
        seq: 0,
        timestamp_ms: now_ms(),
        time: None,
        level: prev_level,
        thread: None,
        logger: None,
        message: raw.clone(),
        raw: raw.clone(),
        continuation: true,
        stream,
    };
    let time_of = |m: Option<regex::Match<'_>>| {
        m.and_then(|m| TIME_ONLY.find(m.as_str()))
            .map(|t| t.as_str().to_owned())
    };

    if let Some(c) = BRACKET_THREAD_LEVEL.captures(&raw) {
        line.time = time_of(c.name("time"));
        line.thread = non_empty(c.name("thread"));
        line.level = LogLevel::parse(&c["level"]);
        line.logger = non_empty(c.name("logger")).or_else(|| non_empty(c.name("logger2")));
        line.message = c["msg"].to_owned();
        line.continuation = false;
    } else if let Some(c) = BRACKET_TIME_LEVEL.captures(&raw) {
        line.time = time_of(c.name("time"));
        line.level = LogLevel::parse(&c["level"]);
        line.message = c["msg"].to_owned();
        line.continuation = false;
    } else if let Some(c) = ISO_LEVEL.captures(&raw) {
        line.time = time_of(c.name("time"));
        line.level = LogLevel::parse(&c["level"]);
        line.message = c["msg"].to_owned();
        line.continuation = false;
    }
    line
}

/// Ruta del crash report si la línea anuncia que se guardó uno.
pub fn crash_report_path(line: &str) -> Option<PathBuf> {
    let line = strip_ansi(line);
    let c = CRASH_PATH.captures(&line)?;
    let path = c["path"].trim().trim_matches(['"', '\'']).trim();
    (!path.is_empty()).then(|| PathBuf::from(path))
}

/// Anillo de las últimas líneas de una instancia.
#[derive(Debug, Clone)]
pub struct LogBuffer {
    lines: VecDeque<LogLine>,
    capacity: usize,
    next_seq: u64,
}

impl LogBuffer {
    pub fn new(capacity: usize) -> Self {
        let capacity = capacity.max(1);
        Self {
            lines: VecDeque::with_capacity(capacity.min(1024)),
            capacity,
            next_seq: 0,
        }
    }

    /// Asigna el siguiente `seq`, descarta la línea más antigua si está lleno
    /// y devuelve la línea guardada.
    pub fn push(&mut self, mut line: LogLine) -> &LogLine {
        line.seq = self.next_seq;
        self.next_seq += 1;
        if self.lines.len() == self.capacity {
            self.lines.pop_front();
        }
        self.lines.push_back(line);
        self.lines.back().expect("acaba de insertarse")
    }

    /// Copia de las líneas retenidas, de la más antigua a la más reciente.
    pub fn snapshot(&self) -> Vec<LogLine> {
        self.lines.iter().cloned().collect()
    }

    /// Nivel de la última línea (para heredarlo en continuaciones).
    pub fn last_level(&self) -> LogLevel {
        self.lines.back().map_or(LogLevel::Unknown, |l| l.level)
    }

    pub fn len(&self) -> usize {
        self.lines.len()
    }

    pub fn is_empty(&self) -> bool {
        self.lines.is_empty()
    }

    pub fn capacity(&self) -> usize {
        self.capacity
    }

    pub fn clear(&mut self) {
        self.lines.clear();
    }
}

impl Default for LogBuffer {
    fn default() -> Self {
        Self::new(DEFAULT_LOG_CAPACITY)
    }
}

/// Máximo que lee `Core::read_log` del final de un archivo.
const READ_LOG_MAX_BYTES: u64 = 4 * 1024 * 1024;

/// Qué archivo lee `Core::read_log`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum LogSource {
    /// `logs/latest.log` de la última partida.
    Latest,
    /// El crash report más reciente de `crash-reports/`.
    Crash,
}

#[derive(Debug, Clone, Serialize)]
pub struct LogTail {
    pub instance_id: String,
    pub source: LogSource,
    /// `None` si la instancia todavía no tiene ese archivo.
    pub path: Option<PathBuf>,
    pub lines: Vec<String>,
    /// Faltan líneas del principio (por `tail` o por el tope de lectura).
    pub truncated: bool,
}

impl Core {
    /// Las últimas `tail` líneas (todas con 0, hasta 4 MiB) del log de la
    /// instancia o de su crash report más reciente, sin secuencias ANSI.
    pub async fn read_log(
        &self,
        instance_id: &str,
        source: LogSource,
        tail: usize,
    ) -> Result<LogTail> {
        let instance_dir = self.instance_dir(instance_id)?;
        let game_dir = self.instance_game_dir(instance_id)?;
        let path = match source {
            LogSource::Latest => {
                let mut found = None;
                for candidate in [
                    instance_dir.join("logs").join("latest.log"),
                    game_dir.join("logs").join("latest.log"),
                ] {
                    if tokio::fs::try_exists(&candidate).await.unwrap_or(false) {
                        found = Some(candidate);
                        break;
                    }
                }
                found
            }
            LogSource::Crash => {
                newest_file(&game_dir.join("crash-reports"), None, |n| {
                    n.to_lowercase().ends_with(".txt")
                })
                .await?
            }
        };
        let mut out = LogTail {
            instance_id: instance_id.to_owned(),
            source,
            path: None,
            lines: Vec::new(),
            truncated: false,
        };
        let Some(path) = path else {
            return Ok(out);
        };
        let len = tokio::fs::metadata(&path)
            .await
            .map_err(|e| Error::io(&path, e))?
            .len();
        let text = read_tail(&path, READ_LOG_MAX_BYTES).await?;
        let mut lines: Vec<String> = text.lines().map(strip_ansi).collect();
        out.truncated = len > READ_LOG_MAX_BYTES;
        if tail > 0 && lines.len() > tail {
            lines.drain(..lines.len() - tail);
            out.truncated = true;
        }
        out.path = Some(path);
        out.lines = lines;
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(raw: &str) -> LogLine {
        parse_line(raw, LogStream::Stdout, LogLevel::Unknown)
    }

    #[test]
    fn vanilla_con_hilo_y_nivel() {
        let l = p("[12:34:56] [Render thread/INFO]: Reloading ResourceManager: vanilla");
        assert_eq!(l.time.as_deref(), Some("12:34:56"));
        assert_eq!(l.thread.as_deref(), Some("Render thread"));
        assert_eq!(l.level, LogLevel::Info);
        assert_eq!(l.logger, None);
        assert_eq!(l.message, "Reloading ResourceManager: vanilla");
        assert!(!l.continuation);
    }

    #[test]
    fn fabric_con_logger_entre_parentesis() {
        let l = p("[12:34:56] [main/WARN] (Minecraft) Failed to parse option 'x'");
        assert_eq!(l.level, LogLevel::Warn);
        assert_eq!(l.thread.as_deref(), Some("main"));
        assert_eq!(l.logger.as_deref(), Some("Minecraft"));
        assert_eq!(l.message, "Failed to parse option 'x'");
    }

    #[test]
    fn fabric_con_logger_y_dos_puntos() {
        let l = p("[12:34:56] [Worker-Main-3/ERROR] (sodium) Boom");
        assert_eq!(l.level, LogLevel::Error);
        assert_eq!(l.thread.as_deref(), Some("Worker-Main-3"));
        assert_eq!(l.logger.as_deref(), Some("sodium"));
    }

    #[test]
    fn servidor_clasico_sin_hilo() {
        let l = p("[12:34:56 INFO]: Starting minecraft server version 1.20.1");
        assert_eq!(l.time.as_deref(), Some("12:34:56"));
        assert_eq!(l.level, LogLevel::Info);
        assert_eq!(l.thread, None);
        assert_eq!(l.message, "Starting minecraft server version 1.20.1");
        assert!(!l.continuation);
    }

    #[test]
    fn forge_con_fecha_y_logger_entre_corchetes() {
        let l = p(
            "[12Oct2026 12:34:56.789] [main/INFO] [net.minecraftforge.fml.loading.moddiscovery.ModDiscoverer/SCAN]: Found 12 mods",
        );
        assert_eq!(l.time.as_deref(), Some("12:34:56"));
        assert_eq!(l.level, LogLevel::Info);
        assert_eq!(l.thread.as_deref(), Some("main"));
        assert_eq!(
            l.logger.as_deref(),
            Some("net.minecraftforge.fml.loading.moddiscovery.ModDiscoverer/SCAN")
        );
        assert_eq!(l.message, "Found 12 mods");
    }

    #[test]
    fn forge_con_logger_terminado_en_barra() {
        let l = p(
            "[12:34:56] [Server thread/WARN] [net.minecraft.server.MinecraftServer/]: Can't keep up!",
        );
        assert_eq!(l.level, LogLevel::Warn);
        assert_eq!(
            l.logger.as_deref(),
            Some("net.minecraft.server.MinecraftServer")
        );
        assert_eq!(l.message, "Can't keep up!");
    }

    #[test]
    fn formato_con_fecha_iso() {
        let l = p("2026-10-11 12:34:56,123 [ERROR] Something failed");
        assert_eq!(l.level, LogLevel::Error);
        assert_eq!(l.time.as_deref(), Some("12:34:56"));
        assert_eq!(l.message, "Something failed");
    }

    #[test]
    fn niveles_equivalentes() {
        for (name, level) in [
            ("TRACE", LogLevel::Trace),
            ("DEBUG", LogLevel::Debug),
            ("INFO", LogLevel::Info),
            ("WARN", LogLevel::Warn),
            ("WARNING", LogLevel::Warn),
            ("ERROR", LogLevel::Error),
            ("SEVERE", LogLevel::Error),
            ("FATAL", LogLevel::Fatal),
            ("FOO", LogLevel::Unknown),
        ] {
            let l = p(&format!("[01:02:03] [main/{name}]: x"));
            assert_eq!(l.level, level, "{name}");
            assert!(!l.continuation);
        }
    }

    #[test]
    fn continuaciones_heredan_el_nivel() {
        for raw in [
            "\tat net.minecraft.client.Minecraft.run(Minecraft.java:782)",
            "Caused by: java.lang.NullPointerException: boom",
            "\t... 12 more",
            "java.lang.RuntimeException: Mixin apply failed",
            "",
        ] {
            let l = parse_line(raw, LogStream::Stderr, LogLevel::Error);
            assert!(l.continuation, "{raw:?}");
            assert_eq!(l.level, LogLevel::Error);
            assert_eq!(l.stream, LogStream::Stderr);
            assert_eq!(l.thread, None);
            assert_eq!(l.message, raw);
        }
    }

    #[test]
    fn quita_ansi_y_saltos() {
        let l = p("\x1b[33m[12:34:56] [main/WARN]\x1b[0m: \x1b[1;31mcuidado\x1b[m\r\n");
        assert_eq!(l.level, LogLevel::Warn);
        assert_eq!(l.message, "cuidado");
        assert_eq!(l.raw, "[12:34:56] [main/WARN]: cuidado");
        assert_eq!(strip_ansi("\x1b[2K\x1b[1Gok"), "ok");
    }

    #[test]
    fn ruta_de_crash_report() {
        let esperado = Some(PathBuf::from(
            "/home/u/instances/a/game/crash-reports/crash-2026-10-11_12.34.56-client.txt",
        ));
        assert_eq!(
            crash_report_path(
                "[12:34:56] [Render thread/INFO]: This crash report has been saved to: /home/u/instances/a/game/crash-reports/crash-2026-10-11_12.34.56-client.txt"
            ),
            esperado
        );
        assert_eq!(
            crash_report_path(
                "#@!@# Game crashed! Crash report saved to: #@!@# /home/u/instances/a/game/crash-reports/crash-2026-10-11_12.34.56-client.txt"
            ),
            esperado
        );
        assert_eq!(
            crash_report_path(
                "[12:34:56] [Render thread/ERROR]: Crash report saved to: /home/u/instances/a/game/crash-reports/crash-2026-10-11_12.34.56-client.txt  "
            ),
            esperado
        );
        // Horizon (Launch API): sin dos puntos.
        assert_eq!(
            crash_report_path(
                "Horizon: crash report saved to /home/u/instances/a/game/crash-reports/crash-2026-10-11_12.34.56-client.txt"
            ),
            esperado
        );
        assert_eq!(crash_report_path("[12:34:56] [main/INFO]: todo bien"), None);
        assert_eq!(crash_report_path("Crash report saved to:   "), None);
    }

    #[test]
    fn anillo_da_la_vuelta() {
        let mut buf = LogBuffer::new(3);
        assert!(buf.is_empty());
        for i in 0..5 {
            let l = p(&format!("[00:00:0{i}] [main/INFO]: m{i}"));
            let seq = buf.push(l).seq;
            assert_eq!(seq, i);
        }
        assert_eq!(buf.len(), 3);
        assert_eq!(buf.capacity(), 3);
        let snap = buf.snapshot();
        assert_eq!(
            snap.iter().map(|l| l.seq).collect::<Vec<_>>(),
            vec![2, 3, 4]
        );
        assert_eq!(snap[0].message, "m2");
        assert_eq!(buf.last_level(), LogLevel::Info);
        buf.clear();
        assert_eq!(buf.len(), 0);
        // El contador sigue creciendo tras limpiar.
        assert_eq!(buf.push(p("x")).seq, 5);
    }

    #[test]
    fn capacidad_por_defecto_y_minima() {
        assert_eq!(LogBuffer::default().capacity(), 5000);
        assert_eq!(LogBuffer::new(0).capacity(), 1);
    }

    #[tokio::test]
    async fn lee_el_final_del_log_y_el_ultimo_crash() {
        use crate::instance::{GameVersion, LoaderKind, NewInstance};
        let dir = tempfile::tempdir().unwrap();
        let core = Core::open(crate::Options {
            data_dir: Some(dir.path().to_path_buf()),
            secrets: Some(std::sync::Arc::new(crate::secrets::MemoryStore::default())),
            ..crate::Options::default()
        })
        .await
        .unwrap();
        let inst = core
            .create_instance(NewInstance {
                name: "Logs".into(),
                game: GameVersion {
                    mc: "1.21.1".into(),
                    loader: LoaderKind::Vanilla,
                    loader_version: None,
                },
            })
            .await
            .unwrap();

        // Sin archivos: vacío, sin error.
        let none = core
            .read_log(&inst.id, LogSource::Latest, 10)
            .await
            .unwrap();
        assert!(none.path.is_none() && none.lines.is_empty());
        let none = core.read_log(&inst.id, LogSource::Crash, 10).await.unwrap();
        assert!(none.path.is_none());

        let game = core.instance_game_dir(&inst.id).unwrap();
        std::fs::create_dir_all(game.join("logs")).unwrap();
        std::fs::write(
            game.join("logs/latest.log"),
            "uno\ndos\n\u{1b}[31mtres\u{1b}[0m\n",
        )
        .unwrap();
        let t = core.read_log(&inst.id, LogSource::Latest, 2).await.unwrap();
        assert_eq!(t.lines, ["dos", "tres"]);
        assert!(t.truncated);
        let all = core.read_log(&inst.id, LogSource::Latest, 0).await.unwrap();
        assert_eq!(all.lines.len(), 3);
        assert!(!all.truncated);

        let crashes = game.join("crash-reports");
        std::fs::create_dir_all(&crashes).unwrap();
        let old = crashes.join("crash-viejo.txt");
        std::fs::write(&old, "viejo").unwrap();
        std::fs::File::options()
            .write(true)
            .open(&old)
            .unwrap()
            .set_modified(std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_000))
            .unwrap();
        std::fs::write(crashes.join("crash-nuevo.txt"), "nuevo").unwrap();
        let c = core.read_log(&inst.id, LogSource::Crash, 0).await.unwrap();
        assert!(c.path.unwrap().ends_with("crash-nuevo.txt"));
        assert_eq!(c.lines, ["nuevo"]);
    }
}

#[cfg(test)]
mod props {
    use proptest::prelude::*;

    use super::*;
    use crate::proptest_util::config;

    proptest! {
        #![proptest_config(config(256))]

        /// Líneas de consola cualquiera (con escapes ANSI y cabeceras a medias).
        #[test]
        fn lineas_cualquiera(
            raw in prop_oneof![
                "\\PC{0,80}",
                "(\x1b\\[[0-9;]{0,6}m)?\\[[0-9:]{0,8}\\] \\[[A-Za-z /#-]{0,12}(/[A-Z]{0,5})?\\]:? ?\\PC{0,20}",
                "[Cc]rash report (has been )?saved to:? *(#@!@#)? *\\PC{0,20}",
            ],
            prev in prop::sample::select(&[LogLevel::Info, LogLevel::Warn, LogLevel::Error][..]),
        ) {
            let line = parse_line(&raw, LogStream::Stdout, prev);
            // Sin cabecera reconocida, la línea hereda el nivel anterior.
            if line.continuation {
                prop_assert_eq!(line.level, prev);
            }
            let _ = crash_report_path(&raw);
        }
    }
}
