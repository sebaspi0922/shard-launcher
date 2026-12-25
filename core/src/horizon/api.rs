//! Horizon Launch API (Horizon's docs/api/launch.md): what `--launch-api` answers, the
//! `--progress json` lines, the `horizon-client` arguments and the session JSON. All
//! pure, to test it without the build.

use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::auth::{Session, UserType};
use crate::{Error, Result};

/// Launch API line that Shard understands: within it, a new build only adds.
pub const SUPPORTED_LINE: &str = "0.1";

#[derive(Debug, Clone, Deserialize)]
struct RawReply {
    launch_api: String,
    #[serde(default)]
    horizon: Option<String>,
    #[serde(default)]
    minecraft: Option<String>,
    #[serde(default)]
    java_major: Option<u32>,
    #[serde(default)]
    options: Vec<RawOption>,
    /// It only serves to filter the mod registry: if a build sends it with another shape, it
    /// is ignored (and the fallback lines apply) instead of leaving the build uninstalled.
    #[serde(default, deserialize_with = "lenient_content")]
    content: Option<BuildContent>,
}

fn lenient_content<'de, D>(d: D) -> std::result::Result<Option<BuildContent>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let raw = serde_json::Value::deserialize(d)?;
    Ok(serde_json::from_value(raw).ok())
}

#[derive(Debug, Clone, Deserialize)]
struct RawOption {
    name: String,
}

/// What a build says about itself (`horizon-client` and `horizon-prepare`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BuildInfo {
    pub launch_api: String,
    /// Horizon version that the build declares.
    pub horizon: Option<String>,
    /// Minecraft version whose files it needs (`26.3`).
    pub minecraft: String,
    /// Java that `horizon-prepare` runs with.
    pub java_major: u32,
    pub client_options: Vec<String>,
    pub prepare_options: Vec<String>,
    /// What content the build loads (`content` of `horizon-client --launch-api`). `None` in
    /// builds that do not declare it and in those installed before Shard saved it: see
    /// [`BuildContent::mod_api`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content: Option<BuildContent>,
}

/// Content API lines that are taken as good when the build does not give its own. It is
/// the only one the registry publishes today (all its mod and shader versions are 0.2):
/// the prudent choice is not to offer another blindly.
pub const FALLBACK_CONTENT_API: &str = "0.2";

/// The part of `content` of `--launch-api` that Shard uses: which lines of the mod and
/// shader APIs the build loads. The rest (pack formats, modpacks, native mods) is
/// ignored.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct BuildContent {
    #[serde(default, rename = "mod", skip_serializing_if = "Option::is_none")]
    pub mods: Option<ApiLines>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shader: Option<ApiLines>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ApiLines {
    #[serde(default)]
    pub api: Vec<String>,
}

impl BuildContent {
    /// Mod lines that the build loads; if it does not declare them, only the fallback one.
    pub fn mod_api(content: Option<&Self>) -> Vec<String> {
        lines(content.and_then(|c| c.mods.as_ref()))
    }

    /// Shader lines (`.hshader`) that the build loads; same.
    pub fn shader_api(content: Option<&Self>) -> Vec<String> {
        lines(content.and_then(|c| c.shader.as_ref()))
    }
}

fn lines(declared: Option<&ApiLines>) -> Vec<String> {
    match declared {
        Some(l) => l.api.clone(),
        None => vec![FALLBACK_CONTENT_API.to_owned()],
    }
}

impl BuildInfo {
    /// Joins the two answers and checks that Shard can talk to the build.
    pub fn from_replies(client: &str, prepare: &str) -> Result<Self> {
        let parse = |who: &str, text: &str| -> Result<RawReply> {
            serde_json::from_str(text.trim()).map_err(|_| {
                Error::HorizonIncompatible(format!(
                    "{who} --launch-api did not return the Launch API JSON (build older than the API?)"
                ))
            })
        };
        let client = parse("horizon-client", client)?;
        let prepare = parse("horizon-prepare", prepare)?;
        for reply in [&client, &prepare] {
            if !line_supported(&reply.launch_api) {
                return Err(Error::HorizonIncompatible(format!(
                    "the build uses Launch API {} and Shard understands {SUPPORTED_LINE}.x",
                    reply.launch_api
                )));
            }
        }
        let minecraft = prepare.minecraft.or(client.minecraft).ok_or_else(|| {
            Error::HorizonIncompatible("the build does not state its Minecraft version".into())
        })?;
        let java_major = prepare.java_major.ok_or_else(|| {
            Error::HorizonIncompatible("horizon-prepare does not say which Java it needs".into())
        })?;
        let info = BuildInfo {
            launch_api: client.launch_api,
            horizon: client.horizon.or(prepare.horizon),
            minecraft,
            java_major,
            client_options: client.options.into_iter().map(|o| o.name).collect(),
            prepare_options: prepare.options.into_iter().map(|o| o.name).collect(),
            content: client.content,
        };
        for needed in ["--resources", "--game-dir", "--home", "--session-stdin"] {
            if !info.client_takes(needed) {
                return Err(Error::HorizonIncompatible(format!(
                    "horizon-client does not accept {needed}"
                )));
            }
        }
        for needed in [
            "--prepare",
            "--check",
            "--output",
            "--minecraft-dir",
            "--server-jar",
        ] {
            if !info.prepare_takes(needed) {
                return Err(Error::HorizonIncompatible(format!(
                    "horizon-prepare does not accept {needed}"
                )));
            }
        }
        Ok(info)
    }

    pub fn client_takes(&self, option: &str) -> bool {
        self.client_options.iter().any(|o| o == option)
    }

    pub fn prepare_takes(&self, option: &str) -> bool {
        self.prepare_options.iter().any(|o| o == option)
    }
}

fn line_supported(version: &str) -> bool {
    version
        .strip_prefix(SUPPORTED_LINE)
        .is_some_and(|rest| rest.is_empty() || rest.starts_with('.'))
}

/// A line of `horizon-prepare --progress json`.
#[derive(Debug, Clone, PartialEq)]
pub enum PrepareLine {
    Message(String),
    Fraction(f64),
    Error(String),
    /// Without any known key: it is ignored.
    Other,
}

pub fn parse_progress_line(line: &str) -> PrepareLine {
    #[derive(Deserialize)]
    struct Raw {
        message: Option<String>,
        fraction: Option<f64>,
        error: Option<String>,
    }
    match serde_json::from_str::<Raw>(line.trim()) {
        Ok(Raw { error: Some(e), .. }) => PrepareLine::Error(e),
        Ok(Raw {
            fraction: Some(f), ..
        }) => PrepareLine::Fraction(f.clamp(0.0, 1.0)),
        Ok(Raw {
            message: Some(m), ..
        }) => PrepareLine::Message(m),
        _ => PrepareLine::Other,
    }
}

/// What is needed for the `horizon-client` arguments.
pub struct ClientArgs<'a> {
    pub info: &'a BuildInfo,
    pub prepared: &'a Path,
    pub game_dir: &'a Path,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub fullscreen: bool,
    pub server: Option<(String, u16)>,
}

/// `horizon-client` arguments. Only those the build lists; the session always goes
/// through stdin, never here.
pub fn client_args(a: &ClientArgs) -> Vec<String> {
    let mut out = vec![
        "--resources".to_owned(),
        a.prepared.display().to_string(),
        "--game-dir".to_owned(),
        a.game_dir.display().to_string(),
        // Logs and crash reports inside the game, as in vanilla (`shard logs`).
        "--home".to_owned(),
        a.game_dir.display().to_string(),
    ];
    if let (Some(w), Some(h)) = (a.width, a.height)
        && a.info.client_takes("--width")
        && a.info.client_takes("--height")
    {
        out.extend([
            "--width".into(),
            w.to_string(),
            "--height".into(),
            h.to_string(),
        ]);
    }
    if a.fullscreen && a.info.client_takes("--fullscreen") {
        out.push("--fullscreen".into());
    }
    if let Some((host, port)) = &a.server
        && a.info.client_takes("--quickPlayMultiplayer")
    {
        out.extend([
            "--quickPlayMultiplayer".into(),
            crate::servers::display_endpoint(host, *port),
        ]);
    }
    out.push("--session-stdin".into());
    out
}

/// Session JSON that `horizon-client` reads from stdin. Microsoft accounts only: it is
/// the condition Horizon puts on external launchers.
pub fn session_json(session: &Session) -> Result<String> {
    if session.user_type != UserType::Msa {
        return Err(crate::auth::AuthError::MicrosoftRequired.into());
    }
    Ok(serde_json::json!({
        "name": session.name,
        "uuid": session.uuid,
        "access_token": session.access_token.expose(),
        "user_type": "msa",
    })
    .to_string())
}

/// The SHA-1s of the `mc` JSONs that a build accepts, according to its
/// `research-lock.json`: first `manifest_sha1` (the one horizon-launcher downloads) and
/// then those that Mojang republished (`accepted_manifest_sha1`). `None` if the lock is
/// for another version or has no valid `manifest_sha1`. Those that are not a SHA-1 are
/// discarded: they go into a URL.
pub fn pinned_version_jsons(lock: &serde_json::Value, mc: &str) -> Option<Vec<String>> {
    let game = lock.get("minecraft")?;
    if game.get("version")?.as_str()? != mc {
        return None;
    }
    let sha1 = |v: &serde_json::Value| {
        v.as_str()
            .filter(|s| {
                s.len() == 40
                    && s.bytes()
                        .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
            })
            .map(str::to_owned)
    };
    let mut all = vec![sha1(game.get("manifest_sha1")?)?];
    if let Some(list) = game
        .get("accepted_manifest_sha1")
        .and_then(|l| l.as_array())
    {
        all.extend(list.iter().filter_map(sha1));
    }
    Some(all)
}

/// Where Mojang publishes the `mc` JSON with that SHA-1: piston-meta keeps each one.
pub fn version_json_url(sha1: &str, mc: &str) -> String {
    format!("https://piston-meta.mojang.com/v1/packages/{sha1}/{mc}.json")
}

/// Respuestas reales de `--launch-api` (Launch API 0.1.1).
#[cfg(test)]
pub(crate) mod tests_fixtures {
    pub(crate) const CLIENT: &str =
        include_str!("../../tests/fixtures/horizon/client-launch-api.json");
    pub(crate) const PREPARE: &str =
        include_str!("../../tests/fixtures/horizon/prepare-launch-api.json");
}

#[cfg(test)]
mod tests {
    use super::tests_fixtures::{CLIENT, PREPARE};
    use super::*;
    use crate::secrets::Secret;

    /// The `minecraft` of the `research-lock.json` of the nightly of 13-Dec-2026 (7ec3f5b),
    /// trimmed: it does not know the 26.3 JSON that Mojang published on 17-Dec (8a56e718…).
    #[test]
    fn json_fijados_del_lock_de_la_nightly_del_13_dic() {
        let lock = serde_json::json!({"minecraft": {
            "version": "26.3",
            "manifest_sha1": "11f1aefe473eefba0af62e3286c33b692807b2eb",
            "accepted_manifest_sha1": [
                "4fe1aa1ef8da1cb95c5bad1fb98890ca56dd8ca3",
                "a49f7d618fe9028d0a983d6dc24c8194b0e5dfb7",
                "../../no-es-un-sha1",
            ],
            "client_sha1": "e877b6a07acd633fb3bb475002175cec036e7b87",
        }});
        let fijados = pinned_version_jsons(&lock, "26.3").unwrap();
        assert_eq!(
            fijados,
            [
                "11f1aefe473eefba0af62e3286c33b692807b2eb",
                "4fe1aa1ef8da1cb95c5bad1fb98890ca56dd8ca3",
                "a49f7d618fe9028d0a983d6dc24c8194b0e5dfb7",
            ]
        );
        assert!(!fijados.iter().any(|s| s.starts_with("8a56e718")));
        assert_eq!(
            version_json_url(&fijados[0], "26.3"),
            "https://piston-meta.mojang.com/v1/packages/11f1aefe473eefba0af62e3286c33b692807b2eb/26.3.json"
        );
        // Another version, without `minecraft` or with a `manifest_sha1` that is not a SHA-1:
        // nothing.
        assert_eq!(pinned_version_jsons(&lock, "26.4.1"), None);
        assert_eq!(pinned_version_jsons(&serde_json::json!({}), "26.3"), None);
        let roto = serde_json::json!({"minecraft": {"version": "26.3", "manifest_sha1": "x/../y"}});
        assert_eq!(pinned_version_jsons(&roto, "26.3"), None);
    }

    #[test]
    fn respuestas_reales_de_la_launch_api() {
        let info = BuildInfo::from_replies(CLIENT, PREPARE).unwrap();
        assert_eq!(info.minecraft, "26.3");
        assert_eq!(info.java_major, 25);
        assert!(info.client_takes("--quickPlayMultiplayer"));
        assert!(info.prepare_takes("--java-home"));
        let content = info.content.as_ref();
        assert_eq!(BuildContent::mod_api(content), ["0.2"]);
        assert_eq!(BuildContent::shader_api(content), ["0.2"]);
    }

    #[test]
    fn content_se_guarda_y_sin_el_se_usa_la_linea_de_reserva() {
        let info = BuildInfo::from_replies(CLIENT, PREPARE).unwrap();
        let json = serde_json::to_value(&info).unwrap();
        assert_eq!(json["content"]["mod"]["api"], serde_json::json!(["0.2"]));
        let back: BuildInfo = serde_json::from_value(json.clone()).unwrap();
        assert_eq!(back, info);
        // An older `builds/<tag>.json` has no `content`.
        let mut viejo = json;
        viejo.as_object_mut().unwrap().remove("content");
        let viejo: BuildInfo = serde_json::from_value(viejo).unwrap();
        assert_eq!(viejo.content, None);
        assert_eq!(BuildContent::mod_api(None), [FALLBACK_CONTENT_API]);
        // A build that declares other lines takes precedence over the fallback.
        let otra = CLIENT.replace(r#""0.2""#, r#""0.3""#);
        let info = BuildInfo::from_replies(&otra, PREPARE).unwrap();
        assert_eq!(BuildContent::mod_api(info.content.as_ref()), ["0.3"]);
        // A `content` with another shape does not bring the build down: it is ignored.
        let mut rara: serde_json::Value = serde_json::from_str(CLIENT).unwrap();
        rara["content"]["mod"]["api"] = serde_json::json!("0.2");
        let info = BuildInfo::from_replies(&rara.to_string(), PREPARE).unwrap();
        assert_eq!(info.content, None);
        assert_eq!(
            BuildContent::mod_api(info.content.as_ref()),
            [FALLBACK_CONTENT_API]
        );
    }

    #[test]
    fn otra_linea_de_la_api_o_sin_api_no_es_compatible() {
        let newer = CLIENT.replace("\"0.1.1\"", "\"0.2.0\"");
        let err = BuildInfo::from_replies(&newer, PREPARE).unwrap_err();
        assert_eq!(err.kind(), "horizon_incompatible");
        // v0.2.97 has no `--launch-api`: it starts the game and prints no JSON.
        let err = BuildInfo::from_replies("Horizon 0.2.97\n", PREPARE).unwrap_err();
        assert_eq!(err.kind(), "horizon_incompatible");
        assert!(line_supported("0.1") && line_supported("0.1.9"));
        assert!(!line_supported("0.10.0"));
    }

    #[test]
    fn lineas_de_progreso() {
        assert_eq!(
            parse_progress_line(r#"{"fraction": 0.5}"#),
            PrepareLine::Fraction(0.5)
        );
        assert_eq!(
            parse_progress_line(r#"{"message": "hola", "x": 1}"#),
            PrepareLine::Message("hola".into())
        );
        assert_eq!(
            parse_progress_line(r#"{"error": "falta"}"#),
            PrepareLine::Error("falta".into())
        );
        assert_eq!(parse_progress_line("texto suelto"), PrepareLine::Other);
        assert_eq!(
            parse_progress_line(r#"{"fraction": 3}"#),
            PrepareLine::Fraction(1.0)
        );
    }

    fn session(user_type: UserType) -> Session {
        Session {
            uuid: "069a79f444e94726a5befca90e38aaf5".into(),
            name: "Alex".into(),
            access_token: Secret::new("eyJ.token.secreto"),
            user_type,
        }
    }

    #[test]
    fn el_token_va_en_la_sesion_y_nunca_en_los_argumentos() {
        let info = BuildInfo::from_replies(CLIENT, PREPARE).unwrap();
        let args = client_args(&ClientArgs {
            info: &info,
            prepared: Path::new("/d/horizon/prepared/v1"),
            game_dir: Path::new("/d/instances/h/game"),
            width: Some(1280),
            height: Some(720),
            fullscreen: true,
            server: Some(("mc.example.org".into(), 25565)),
        });
        assert!(args.iter().all(|a| !a.contains("eyJ")));
        assert_eq!(args.last().unwrap(), "--session-stdin");
        assert!(
            args.windows(2)
                .any(|w| w == ["--quickPlayMultiplayer", "mc.example.org:25565"])
        );
        assert!(args.windows(2).any(|w| w == ["--width", "1280"]));
        let json: serde_json::Value =
            serde_json::from_str(&session_json(&session(UserType::Msa)).unwrap()).unwrap();
        assert_eq!(json["access_token"], "eyJ.token.secreto");
        assert_eq!(json["user_type"], "msa");
    }

    #[test]
    fn quick_play_keeps_the_brackets_of_an_ipv6_server() {
        let info = BuildInfo::from_replies(CLIENT, PREPARE).unwrap();
        let args = client_args(&ClientArgs {
            info: &info,
            prepared: Path::new("p"),
            game_dir: Path::new("g"),
            width: None,
            height: None,
            fullscreen: false,
            server: Some(crate::launch::parse_server("[2001:db8::1]:25565").unwrap()),
        });
        let at = args
            .iter()
            .position(|a| a == "--quickPlayMultiplayer")
            .unwrap();
        assert_eq!(args[at + 1], "[2001:db8::1]:25565");
    }

    #[test]
    fn solo_opciones_que_la_build_lista() {
        let mut info = BuildInfo::from_replies(CLIENT, PREPARE).unwrap();
        info.client_options
            .retain(|o| o != "--fullscreen" && o != "--width");
        let args = client_args(&ClientArgs {
            info: &info,
            prepared: Path::new("p"),
            game_dir: Path::new("g"),
            width: Some(1),
            height: Some(1),
            fullscreen: true,
            server: None,
        });
        assert!(!args.iter().any(|a| a == "--fullscreen" || a == "--width"));
    }

    #[test]
    fn cuentas_offline_o_shard_no_lanzan_horizon() {
        for t in [UserType::Legacy, UserType::Mojang] {
            let err = session_json(&session(t)).unwrap_err();
            assert_eq!(err.kind(), "microsoft_required");
        }
    }
}
