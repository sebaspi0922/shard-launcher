//! Home logic (`app/lib/ui/home/home_page.dart`), without Slint or core: instance of the
//! big card, recents and the first servers with their ping status.

use crate::instances::Record;

/// `homeInstanceProvider`: the chosen one if it still exists; otherwise, the last one
/// played. `recent` already comes in "recents" order.
pub fn home_instance<'a>(recent: &'a [Record], selected: Option<&str>) -> Option<&'a Record> {
    selected
        .and_then(|id| recent.iter().find(|r| r.id == id))
        .or_else(|| recent.first())
}

/// The three after the big card's. One that is `live` (in game or on its way) always has its row:
/// it takes the place of the oldest idle one, and the rest stay where they were.
pub fn recent_cards<'a>(
    recent: &'a [Record],
    home: Option<&str>,
    live: impl Fn(&Record) -> bool,
) -> Vec<&'a Record> {
    let rest = || recent.iter().filter(|r| Some(r.id.as_str()) != home);
    let mut idle = 3usize.saturating_sub(rest().filter(|r| live(r)).count());
    rest()
        .filter(|r| {
            live(r) || {
                let fits = idle > 0;
                idle = idle.saturating_sub(1);
                fits
            }
        })
        .take(3)
        .collect()
}

/// Saved server (what Home needs from `lcore::servers::Server`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Server {
    pub id: String,
    pub name: String,
    pub address: String,
    pub instance_id: Option<String>,
    pub account_id: Option<String>,
}

impl From<lcore::servers::Server> for Server {
    fn from(s: lcore::servers::Server) -> Self {
        Self {
            id: s.id,
            name: s.name,
            address: s.address,
            instance_id: s.instance_id,
            account_id: s.account_id,
        }
    }
}

/// Live status of an address.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Status {
    pub online: bool,
    pub latency_ms: u64,
    pub players_online: u32,
    pub players_max: u32,
    pub favicon_png_base64: Option<String>,
    /// What Servers uses (phase 4): version, MOTD without colors and sample player names.
    pub version_name: String,
    pub motd: String,
    pub sample: Vec<String>,
}

impl From<lcore::servers::ServerStatus> for Status {
    fn from(s: lcore::servers::ServerStatus) -> Self {
        Self {
            online: s.online,
            latency_ms: s.latency_ms,
            players_online: s.players_online,
            players_max: s.players_max,
            favicon_png_base64: s.favicon_png_base64,
            version_name: s.version_name,
            motd: s.motd_plain,
            sample: s.sample,
        }
    }
}

/// intl's `NumberFormat.compact` for es and en (only used from 10 000): three significant
/// digits, «mil»/«M» in Spanish and «K»/«M»/«B» in English.
pub fn compact(lang: &str, n: u64) -> String {
    let es = lang == "es";
    let (div, suffix) = match n {
        0..1_000 => return n.to_string(),
        1_000..1_000_000 => (1e3, if es { "\u{a0}mil" } else { "K" }),
        1_000_000..1_000_000_000 => (1e6, if es { "\u{a0}M" } else { "M" }),
        _ => (1e9, if es { "\u{a0}mil\u{a0}M" } else { "B" }),
    };
    let v = n as f64 / div;
    let decimals = if v >= 100.0 {
        0
    } else if v >= 10.0 {
        1
    } else {
        2
    };
    let mut s = format!("{v:.decimals$}");
    if s.contains('.') {
        s = s.trim_end_matches('0').trim_end_matches('.').to_owned();
    }
    if es {
        s = s.replace('.', ",");
    }
    format!("{s}{suffix}")
}

/// `serverPlayers`: «3 / 20» or «31,8 mil / 200 mil».
fn players(lang: &str, s: &Status) -> String {
    let n = |v: u32| {
        if v >= 10_000 {
            compact(lang, v as u64)
        } else {
            v.to_string()
        }
    };
    crate::i18n::text(lang, "serverPlayersText")
        .replace("{online}", &n(s.players_online))
        .replace("{max}", &n(s.players_max))
}

/// `serverPlayers` + latency: «3 / 20 · 23 ms», «No responde» or «…».
pub fn status_line(lang: &str, s: Option<&Status>) -> String {
    let t = |k| crate::i18n::text(lang, k);
    let Some(s) = s else { return "…".into() };
    if !s.online {
        return t("serverUnreachable");
    }
    format!(
        "{} · {}",
        players(lang, s),
        t("serverPing").replace("{ms}", &s.latency_ms.to_string())
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rec(id: &str) -> Record {
        Record {
            id: id.into(),
            name: id.into(),
            mc: "1.21".into(),
            loader: "vanilla".into(),
            edition: "java".into(),
            meta: "1.21 · Vanilla".into(),
            created_at: 0,
            last_played: None,
            playtime_seconds: 0,
        }
    }

    #[test]
    fn la_elegida_o_la_ultima_jugada() {
        let v = vec![rec("a"), rec("b"), rec("c"), rec("d"), rec("e")];
        assert_eq!(home_instance(&v, None).unwrap().id, "a");
        assert_eq!(home_instance(&v, Some("c")).unwrap().id, "c");
        assert_eq!(home_instance(&v, Some("borrada")).unwrap().id, "a");
        assert!(home_instance(&[], Some("a")).is_none());
        let cards = |live: &[&str]| -> Vec<String> {
            recent_cards(&v, Some("c"), |r| live.contains(&r.id.as_str()))
                .iter()
                .map(|r| r.id.clone())
                .collect()
        };
        assert_eq!(cards(&[]), ["a", "b", "d"]);
        // The big card and the rows that are already there change nothing.
        assert_eq!(cards(&["c", "b"]), ["a", "b", "d"]);
        assert_eq!(cards(&["c", "e"]), ["a", "b", "e"]);
        assert_eq!(cards(&["a", "d", "e"]), ["a", "d", "e"]);
        assert_eq!(cards(&["a", "b", "d", "e"]), ["a", "b", "d"]);
    }

    #[test]
    fn numeros_compactos_como_intl() {
        assert_eq!(compact("es", 31_842), "31,8\u{a0}mil");
        assert_eq!(compact("es", 200_000), "200\u{a0}mil");
        assert_eq!(compact("en", 31_842), "31.8K");
        assert_eq!(compact("en", 200_000), "200K");
        assert_eq!(compact("en", 1_234_567), "1.23M");
        assert_eq!(compact("en", 12_000), "12K");
        assert_eq!(compact("es", 98_400_000), "98,4\u{a0}M");
        assert_eq!(compact("es", 1_093_333), "1,09\u{a0}M");
        assert_eq!(compact("es", 568_888), "569\u{a0}mil");
    }

    #[test]
    fn linea_de_estado() {
        let s = Status {
            online: true,
            latency_ms: 118,
            players_online: 31_842,
            players_max: 200_000,
            ..Default::default()
        };
        assert_eq!(
            status_line("es", Some(&s)),
            "31,8\u{a0}mil / 200\u{a0}mil · 118 ms"
        );
        assert_eq!(status_line("en", Some(&s)), "31.8K / 200K · 118 ms");
        assert_eq!(status_line("es", Some(&Status::default())), "No responde");
        assert_eq!(status_line("es", None), "…");
    }
}
