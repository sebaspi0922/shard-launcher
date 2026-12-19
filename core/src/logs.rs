//! Salida de consola del juego: quita secuencias ANSI, detecta la ruta del
//! crash report y lee el final de `latest.log` o del último crash report.

use std::borrow::Cow;
use std::path::PathBuf;
use std::sync::LazyLock;

use regex::Regex;
use serde::Serialize;

use crate::doctor::{newest_file, read_tail};
use crate::{Core, Error, Result};

/// Capacidad por defecto del anillo de líneas de una instancia.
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

// Credenciales que el propio juego escribe en su log: Minecraft 1.7.x pone
// «(Session ID is token:<accessToken>:<uuid>)» en `latest.log`, y una línea de
// comandos copiada al log lleva `--accessToken <token>` (o, en la lista que escriben
// launchers y loaders, `[--accessToken, <token>, ...]`). Los tokens de Microsoft son
// JWT (`eyJ….….…`).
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

/// La línea de un log con los tokens de sesión cambiados por `***`. El juego los
/// escribe en sus propios archivos (que Shard no enmascara al lanzar, como sí su
/// salida): quien lee un log con `Core::read_log` (la CLI, un agente por MCP) no los
/// ve. Sin nada que tapar devuelve la misma línea, sin copiarla.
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

/// Quita secuencias de escape ANSI (colores, cursor, selección de juego de
/// caracteres como `ESC ( B`) y, al final, cualquier ESC o carácter de control
/// C1 suelto: el resultado nunca contiene secuencias de terminal.
pub fn strip_ansi(s: &str) -> String {
    ANSI.replace_all(s, "").into_owned()
}

/// Texto de la red listo para imprimir en una terminal: quita las secuencias
/// ESC, CSI y OSC completas y cualquier otro carácter de control (C0, DEL y
/// C1) salvo `\n`. Sin controles devuelve el mismo texto, sin copiarlo.
pub fn texto_seguro(s: &str) -> Cow<'_, str> {
    let sobra = |c: char| c.is_control() && c != '\n';
    if !s.contains(sobra) {
        return Cow::Borrowed(s);
    }
    let mut limpio = strip_ansi(s);
    limpio.retain(|c| !sobra(c));
    Cow::Owned(limpio)
}

/// Ruta del crash report si la línea anuncia que se guardó uno.
pub fn crash_report_path(line: &str) -> Option<PathBuf> {
    let line = strip_ansi(line);
    let c = CRASH_PATH.captures(&line)?;
    let path = c["path"].trim().trim_matches(['"', '\'']).trim();
    (!path.is_empty()).then(|| PathBuf::from(path))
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
    /// instancia o de su crash report más reciente, sin secuencias ANSI ni tokens
    /// de sesión (`redact_secrets`).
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
        // sgr0 de ncurses/jansi, modos del teclado, CSI mal formada, OSC sin
        // terminar y CSI de 8 bits.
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

        /// Texto cualquiera mezclado con trozos de secuencias de escape.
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

        /// Texto cualquiera con secuencias de terminal (completas, partidas y
        /// de 8 bits) y otros controles metidos por medio.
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
                // Título de ventana y portapapeles (OSC 0 y 52), borrado de
                // pantalla (CSI) y color: no deja ni la carga.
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

        // El log de un 1.7.10 lleva el token de la sesión: no sale.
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
