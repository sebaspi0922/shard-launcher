//! Game console output: strips ANSI sequences, detects the crash report path and
//! reads the end of `latest.log` or of the last crash report.

use std::borrow::Cow;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use std::time::Duration;

use regex::Regex;
use serde::Serialize;

use crate::doctor::{newest_file, read_tail};
use crate::{Core, Error, Result};

/// Default capacity of the ring of lines of an instance.
pub const DEFAULT_LOG_CAPACITY: usize = 5000;

macro_rules! re {
    ($name:ident, $pat:expr) => {
        static $name: LazyLock<Regex> =
            LazyLock::new(|| Regex::new($pat).expect("valid regular expression"));
    };
}

re!(
    ANSI,
    r"\x1b\[[0-9;?]*[ -/]*[@-~]|\x1b\][^\x07\x1b]*(?:\x07|\x1b\\)|\x1b[ -/]*[0-~]|[\x1b\x{80}-\x{9f}]"
);
re!(
    CRASH_PATH,
    r"(?i)crash report (?:has been )?saved to:?\s+(?:#@!@#\s*)?(?P<path>.+?)\s*$"
);

// Credentials that the game itself writes in its log: Minecraft 1.7.x puts
// "(Session ID is token:<accessToken>:<uuid>)" in `latest.log`, and a command line
// copied into the log carries `--accessToken <token>` (or, in the list that
// launchers and loaders write, `[--accessToken, <token>, ...]`). Microsoft tokens
// are JWTs (`eyJ….….…`).
re!(SESSION_ID, r"(?i)(session id is )[^)\s]+");
re!(
    TOKEN_ARG,
    r"(--(?:accessToken|session)(?:[ =]|,\s*))[^\s,\]]+"
);
re!(
    TOKEN_KEY,
    r#"(?i)(access_?token["']?\s*[:=]\s*["']?)[^"'\s,;)}]+"#
);
re!(
    JWT,
    r"eyJ[A-Za-z0-9_-]{8,}\.[A-Za-z0-9_-]{8,}\.[A-Za-z0-9_-]+"
);

/// The line of a log with the session tokens replaced by `***`. The game writes them
/// in its own files (which Shard does not mask when launching, unlike its output):
/// whoever reads a log with `Core::read_log` (the CLI, an agent over MCP) does not
/// see them. With nothing to cover, it returns the same line, without copying it.
pub fn redact_secrets(line: &str) -> Cow<'_, str> {
    let mut out = Cow::Borrowed(line);
    for (re, por) in [
        (&*SESSION_ID, "${1}***"),
        (&*TOKEN_ARG, "${1}***"),
        (&*TOKEN_KEY, "${1}***"),
        (&*JWT, "***"),
    ] {
        let nueva = match re.replace_all(&out, por) {
            Cow::Owned(nueva) => Some(nueva),
            Cow::Borrowed(_) => None,
        };
        if let Some(nueva) = nueva {
            out = Cow::Owned(nueva);
        }
    }
    out
}

/// Strips ANSI escape sequences (colors, cursor, character set selection such as
/// `ESC ( B`) and, at the end, any stray ESC or C1 control character: the result
/// never contains terminal sequences.
pub fn strip_ansi(s: &str) -> String {
    ANSI.replace_all(s, "").into_owned()
}

/// Network text ready to print on a terminal: strips complete ESC, CSI and OSC
/// sequences and any other control character (C0, DEL and C1) except `\n`. Without
/// controls it returns the same text, without copying it.
pub fn texto_seguro(s: &str) -> Cow<'_, str> {
    let sobra = |c: char| c.is_control() && c != '\n';
    if !s.contains(sobra) {
        return Cow::Borrowed(s);
    }
    let mut limpio = strip_ansi(s);
    limpio.retain(|c| !sobra(c));
    Cow::Owned(limpio)
}

/// Path of the crash report if the line announces that one was saved. A path with letters that
/// could not be read (U+FFFD) does not exist, so it does not count. Neither does the chat, which
/// other people write: the client marks it with `[CHAT]`, and the world of whoever hosts logs it
/// at the INFO level of its server thread, where a real notice is an ERROR.
pub fn crash_report_path(line: &str) -> Option<PathBuf> {
    let line = strip_ansi(line);
    if line.contains("[CHAT]") || line.contains("[Server thread/INFO]") {
        return None;
    }
    let c = CRASH_PATH.captures(&line)?;
    let path = c["path"].trim().trim_matches(['"', '\'']).trim();
    (!path.is_empty() && !path.contains('\u{FFFD}')).then(|| PathBuf::from(path))
}

/// With Shard open, its copy of the log and the game's own are written almost at once. The margin
/// also covers file systems that round the time (FAT, 2 s).
const SAME_TIME: Duration = Duration::from_secs(2);

/// The `latest.log` of the last game: Shard's copy, or the game's own if there is no copy or if
/// the game went on writing after Shard closed and its copy stopped.
pub(crate) async fn latest_log(instance_dir: &Path, game_dir: &Path) -> Option<PathBuf> {
    let modified = async |p: &Path| tokio::fs::metadata(p).await.and_then(|m| m.modified()).ok();
    let copy = instance_dir.join("logs").join("latest.log");
    let own = game_dir.join("logs").join("latest.log");
    match (modified(&copy).await, modified(&own).await) {
        (Some(c), Some(o)) if o.duration_since(c).is_ok_and(|d| d > SAME_TIME) => Some(own),
        (Some(_), _) => Some(copy),
        (None, Some(_)) => Some(own),
        (None, None) => None,
    }
}

/// The most that `Core::read_log` reads from the end of a file.
pub(crate) const READ_LOG_MAX_BYTES: u64 = 4 * 1024 * 1024;

/// Which file `Core::read_log` reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum LogSource {
    /// `logs/latest.log` of the last game.
    Latest,
    /// The most recent crash report in `crash-reports/`.
    Crash,
}

#[derive(Debug, Clone, Serialize)]
pub struct LogTail {
    pub instance_id: String,
    pub source: LogSource,
    /// `None` if the instance does not have that file yet.
    pub path: Option<PathBuf>,
    pub lines: Vec<String>,
    /// Lines from the beginning are missing (because of `tail` or the read cap).
    pub truncated: bool,
}

impl Core {
    /// The last `tail` lines (all with 0, up to 4 MiB) of the instance log or of its most
    /// recent crash report, without ANSI sequences or session tokens (`redact_secrets`).
    pub async fn read_log(
        &self,
        instance_id: &str,
        source: LogSource,
        tail: usize,
    ) -> Result<LogTail> {
        let instance_dir = self.instance_dir(instance_id)?;
        let game_dir = self.instance_game_dir(instance_id)?;
        let path = match source {
            LogSource::Latest => latest_log(&instance_dir, &game_dir).await,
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
        let mut lines: Vec<String> = text
            .lines()
            .map(|l| {
                let l = strip_ansi(l);
                match redact_secrets(&l) {
                    Cow::Borrowed(_) => l,
                    Cow::Owned(tapada) => tapada,
                }
            })
            .collect();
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

    #[test]
    fn quita_ansi() {
        assert_eq!(strip_ansi("\x1b[2K\x1b[1Gok"), "ok");
        assert_eq!(
            strip_ansi("\x1b[33m[12:34:56] [main/WARN]\x1b[0m: \x1b[1;31mcuidado\x1b[m"),
            "[12:34:56] [main/WARN]: cuidado"
        );
    }

    #[test]
    fn quita_escapes_raros() {
        // ncurses/jansi sgr0, keyboard modes, malformed CSI, unterminated OSC and 8-bit CSI.
        for (entrada, esperado) in [
            ("\x1b(B", ""),
            ("a\x1b(Bb", "ab"),
            ("\x1b=", ""),
            ("\x1b>", ""),
            ("\x1b[\x01", "\x01"),
            ("\x1b]0;titulo", "0;titulo"),
            ("\u{9b}", ""),
            ("\x1b", ""),
        ] {
            assert_eq!(strip_ansi(entrada), esperado, "entrada {entrada:?}");
        }
    }

    #[test]
    fn conserva_texto_visible() {
        let texto = "\tcanción ñandú 日本語 🎮 [INFO] a\\b";
        assert_eq!(strip_ansi(texto), texto);
        assert_eq!(
            strip_ansi("\x1b[32m\tcanción 🎮\x1b(B\x1b[0m"),
            "\tcanción 🎮"
        );
    }

    mod propiedades {
        use proptest::prelude::*;

        use super::*;
        use crate::proptest_util::config;

        /// Any text mixed with pieces of escape sequences.
        fn entrada() -> impl Strategy<Value = String> {
            let trozo = prop_oneof![
                "\\PC{0,6}",
                any::<String>(),
                Just("\x1b".to_owned()),
                Just("[".to_owned()),
                Just("]".to_owned()),
                Just("(".to_owned()),
                Just("B".to_owned()),
                Just("\x07".to_owned()),
                Just(";".to_owned()),
                Just("\\".to_owned()),
                Just("\u{9b}".to_owned()),
                Just("\t".to_owned()),
                "[0-9]{1,3}",
            ];
            prop::collection::vec(trozo, 0..12).prop_map(|v| v.concat())
        }

        proptest! {
            #![proptest_config(config(256))]

            #[test]
            fn sin_escapes_ni_c1(s in entrada()) {
                let limpio = strip_ansi(&s);
                prop_assert!(!limpio.contains('\x1b'), "queda ESC: {limpio:?}");
                prop_assert!(
                    !limpio.chars().any(|c| ('\u{80}'..='\u{9f}').contains(&c)),
                    "queda un C1: {limpio:?}"
                );
            }

            #[test]
            fn idempotente(s in entrada()) {
                let una = strip_ansi(&s);
                prop_assert_eq!(strip_ansi(&una), una);
            }

            #[test]
            fn sin_escape_no_cambia(s in entrada()) {
                prop_assume!(!s.contains('\x1b') && !s.chars().any(|c| ('\u{80}'..='\u{9f}').contains(&c)));
                prop_assert_eq!(strip_ansi(&s), s);
            }
        }
    }

    mod texto_seguro {
        use proptest::prelude::*;

        use super::*;
        use crate::proptest_util::config;

        fn sobra(c: char) -> bool {
            c.is_control() && c != '\n'
        }

        /// Any text with terminal sequences (complete, split and 8-bit) and other controls
        /// mixed in.
        fn entrada() -> impl Strategy<Value = String> {
            let trozo = prop_oneof![
                "\\PC{0,8}",
                any::<String>(),
                "[a-zA-Z0-9 ñ日🎮]{0,6}",
                "\x1b\\][0-9]{1,3};[ -~]{0,8}(\x07|\x1b\\\\)",
                "\x1b\\[[0-9;?]{0,6}[A-Za-z]",
                "\x1b[()][0-9A-B]",
                Just("\x1b]0;x".to_owned()),
                Just("\x1b".to_owned()),
                Just("\u{9b}2J".to_owned()),
                Just("\u{9d}0;x\u{9c}".to_owned()),
                Just("\r\x08\x7f\0\t\n".to_owned()),
            ];
            prop::collection::vec(trozo, 0..10).prop_map(|v| v.concat())
        }

        proptest! {
            #![proptest_config(config(256))]

            #[test]
            fn no_queda_ningun_control(s in entrada()) {
                let limpio = texto_seguro(&s);
                prop_assert!(!limpio.chars().any(sobra), "queda un control: {limpio:?}");
            }

            #[test]
            fn idempotente(s in entrada()) {
                let una = texto_seguro(&s).into_owned();
                prop_assert_eq!(texto_seguro(&una), Cow::Borrowed(una.as_str()));
            }

            #[test]
            fn sin_controles_es_identico(s in "\\PC*", salto in any::<bool>()) {
                let s = if salto { format!("{s}\n{s}") } else { s };
                prop_assume!(!s.chars().any(sobra));
                prop_assert_eq!(texto_seguro(&s), Cow::Borrowed(s.as_str()));
            }

            #[test]
            fn quita_la_secuencia_completa(
                a in "[a-z ñ]{0,8}",
                b in "[a-z ñ]{0,8}",
                carga in "[ -~]{0,16}",
                fin in prop::sample::select(vec!["\x07", "\x1b\\"]),
            ) {
                // Window title and clipboard (OSC 0 and 52), screen clear (CSI) and color: not even
                // the payload is left.
                let osc = format!("{a}\x1b]52;c;{carga}{fin}{b}");
                prop_assert_eq!(texto_seguro(&osc), format!("{a}{b}"));
                let csi = format!("{a}\x1b[2J\x1b[1;31m{b}");
                prop_assert_eq!(texto_seguro(&csi), format!("{a}{b}"));
            }
        }

        #[test]
        fn conserva_texto_y_saltos_de_linea() {
            let texto = "Mi servidor §a canción 日本語 🎮\nsegunda línea";
            assert!(matches!(texto_seguro(texto), Cow::Borrowed(t) if t == texto));
            assert_eq!(texto_seguro("a\r\nb\tc\x7fd"), "a\nbcd");
        }
    }

    #[test]
    fn tapa_los_tokens_de_sesion() {
        let jwt = "eyJhbGciOiJIUzI1NiJ9.eyJ4dWlkIjoiMTIzNDUifQ.c2lnbmF0dXJlX2Zha2U";
        for (entrada, esperado) in [
            (
                "[12:00:00] [Client thread/INFO]: (Session ID is token:abc123def456:0123456789abcdef0123456789abcdef)".to_owned(),
                "[12:00:00] [Client thread/INFO]: (Session ID is ***)".to_owned(),
            ),
            (
                "args: --username Steve --accessToken abc123 --version 1.7.10".to_owned(),
                "args: --username Steve --accessToken *** --version 1.7.10".to_owned(),
            ),
            (
                "--session=tok123 --uuid x".to_owned(),
                "--session=*** --uuid x".to_owned(),
            ),
            (
                "[main/INFO]: [--username, Steve, --accessToken, tok123, --version, 1.20.1]"
                    .to_owned(),
                "[main/INFO]: [--username, Steve, --accessToken, ***, --version, 1.20.1]"
                    .to_owned(),
            ),
            (
                "args [--accessToken,tok123]".to_owned(),
                "args [--accessToken,***]".to_owned(),
            ),
            (
                r#"{"accessToken": "tok123", "name": "Steve"}"#.to_owned(),
                r#"{"accessToken": "***", "name": "Steve"}"#.to_owned(),
            ),
            (format!("Authorization: Bearer {jwt}"), "Authorization: Bearer ***".to_owned()),
        ] {
            assert_eq!(redact_secrets(&entrada), esperado);
        }
        let normal = "[12:00:00] [main/INFO]: Setting user: Steve; accessToken refresh skipped";
        assert!(matches!(redact_secrets(normal), Cow::Borrowed(_)));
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
        // Horizon (Launch API): without a colon.
        assert_eq!(
            crash_report_path(
                "Horizon: crash report saved to /home/u/instances/a/game/crash-reports/crash-2026-10-11_12.34.56-client.txt"
            ),
            esperado
        );
        assert_eq!(crash_report_path("[12:34:56] [main/INFO]: todo bien"), None);
        assert_eq!(crash_report_path("Crash report saved to:   "), None);
        // An accent that did not come in UTF-8: that path does not exist.
        assert_eq!(
            crash_report_path("Crash report saved to: C:/Users/Jos\u{FFFD}/crash.txt"),
            None
        );
    }

    /// While Shard is open both logs grow at once: its copy, which also has what the game only
    /// says on its output, is the one read.
    #[tokio::test]
    async fn the_games_own_log_is_read_only_if_shards_copy_stopped() {
        let dir = tempfile::tempdir().unwrap();
        let (instance, game) = (dir.path().join("a"), dir.path().join("a/game"));
        assert_eq!(latest_log(&instance, &game).await, None);
        let write = |folder: &Path, secs: u64| {
            std::fs::create_dir_all(folder.join("logs")).unwrap();
            let path = folder.join("logs/latest.log");
            let time = std::time::SystemTime::UNIX_EPOCH + Duration::from_secs(secs);
            std::fs::File::create(&path)
                .unwrap()
                .set_modified(time)
                .unwrap();
            path
        };
        let own = write(&game, 1_000);
        assert_eq!(latest_log(&instance, &game).await, Some(own.clone()));
        for (secs, reads_own) in [(900, true), (998, false), (1_000, false), (1_100, false)] {
            let copy = write(&instance, secs);
            let expected = if reads_own { own.clone() } else { copy };
            assert_eq!(latest_log(&instance, &game).await, Some(expected), "{secs}");
        }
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
                    extra: Default::default(),
                },
            })
            .await
            .unwrap();

        // Without files: empty, no error.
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

        // The log of a 1.7.10 carries the session token: it does not come out.
        std::fs::write(
            game.join("logs/latest.log"),
            "[12:00:00] [Client thread/INFO]: Setting user: Steve\n\
             [12:00:00] [Client thread/INFO]: (Session ID is token:SECRETO123:0123456789abcdef)\n",
        )
        .unwrap();
        let viejo = core.read_log(&inst.id, LogSource::Latest, 0).await.unwrap();
        assert!(
            !viejo.lines.concat().contains("SECRETO123"),
            "{:?}",
            viejo.lines
        );
        assert_eq!(
            viejo.lines[1],
            "[12:00:00] [Client thread/INFO]: (Session ID is ***)"
        );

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
