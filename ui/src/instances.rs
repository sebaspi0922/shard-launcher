//! Logic of the Instances screen, without Slint or core: "recents" order, search and launch
//! state per instance. Rust is the source of truth; `controller` copies the result to the
//! Slint models.

use lcore::instance::Edition;

/// What the screen needs from a core instance.
#[derive(Debug, Clone, PartialEq)]
pub struct Record {
    pub id: String,
    pub name: String,
    pub mc: String,
    pub loader: String,
    /// `java`, `bedrock` o `horizon` (`LoaderKind::edition`).
    pub edition: String,
    /// Version line without the edition (see [`meta_line`]).
    pub meta: String,
    pub created_at: i64,
    pub last_played: Option<i64>,
    pub playtime_seconds: u64,
}

impl Record {
    /// Whether the game can be opened straight into a server: Bedrock takes no address.
    pub fn enters_servers(&self) -> bool {
        self.edition != Edition::Bedrock.as_str()
    }
}

impl From<lcore::instance::Instance> for Record {
    fn from(i: lcore::instance::Instance) -> Self {
        Self {
            id: i.id,
            name: i.name,
            mc: bedrock_version(&i.game).unwrap_or_else(|| i.game.mc.clone()),
            loader: i.game.loader.as_str().to_owned(),
            edition: i.game.loader.edition().as_str().to_owned(),
            meta: meta_line(&i.game),
            created_at: i.created_at,
            last_played: i.last_played,
            playtime_seconds: i.playtime_seconds,
        }
    }
}

/// An instance's version as written next to its edition badge (the badge already says the
/// edition, so it is not repeated): `1.21.4 · Fabric`, `BedrockOnLinux · Preview`,
/// `26.3 · nightly 2026-12-13`. A custom loader leaves only the version: its name depends on
/// the language and is not known here; [`display_meta`] adds it.
pub fn meta_line(game: &lcore::instance::GameVersion) -> String {
    use lcore::instance::LoaderKind;
    match game.loader {
        LoaderKind::Bedrock => bedrock_meta(game),
        LoaderKind::Horizon => match game.loader_version.as_deref().filter(|t| !t.is_empty()) {
            Some(tag) => format!("{} · {}", game.mc, horizon_build(tag)),
            None => game.mc.clone(),
        },
        LoaderKind::Custom => game.mc.clone(),
        // These names are the same in both languages (the only one that changes is `Custom`'s).
        other => format!("{} · {}", game.mc, loader_label("en", other.as_str())),
    }
}

/// `meta` as shown in language `lang`: the same as `r.meta`, except in Java with a custom
/// loader (`1.19.2 · Personalizado` / `1.19.2 · Custom`).
pub fn display_meta(lang: &str, r: &Record) -> String {
    if r.loader == lcore::instance::LoaderKind::Custom.as_str() {
        format!("{} · {}", r.meta, loader_label(lang, &r.loader))
    } else {
        r.meta.clone()
    }
}

/// Engine and, if it is not "the latest", channel or build. Without a recognizable engine,
/// the engine as stored or, if there is none, the build (never «latest» or «preview»).
fn bedrock_meta(game: &lcore::instance::GameVersion) -> String {
    use lcore::bedrock::{LATEST, PREVIEW};
    let Ok(engine) = lcore::bedrock::engine_of(game) else {
        return match (game.loader_version.as_deref(), game.mc.as_str()) {
            (Some(raw), _) if !raw.is_empty() => raw.to_owned(),
            (_, LATEST | PREVIEW) => String::new(),
            (_, build) => build.to_owned(),
        };
    };
    match game.mc.as_str() {
        LATEST => engine.name().to_owned(),
        PREVIEW => format!("{} · Preview", engine.name()),
        build => format!("{} · {build}", engine.name()),
    }
}

/// `nightly-2026-12-13-7ec3f5b` is shown as `nightly 2026-12-13`; another tag, as is.
pub(crate) fn horizon_build(tag: &str) -> String {
    let date = tag.strip_prefix("nightly-").and_then(|r| r.get(..10));
    match date {
        Some(d) if is_date(d) => format!("nightly {d}"),
        _ => tag.to_owned(),
    }
}

/// `AAAA-MM-DD`.
fn is_date(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() == 10
        && b.iter().enumerate().all(|(i, c)| {
            if i == 4 || i == 7 {
                *c == b'-'
            } else {
                c.is_ascii_digit()
            }
        })
}

/// What is seen as the "version" of a Bedrock instance: the engine if it opens whichever one
/// there is («BedrockOnLinux · Bedrock»), or the chosen build. `None` if it is not Bedrock.
fn bedrock_version(game: &lcore::instance::GameVersion) -> Option<String> {
    use lcore::bedrock::{LATEST, PREVIEW};
    let engine = lcore::bedrock::engine_of(game).ok()?;
    Some(match game.mc.as_str() {
        LATEST => engine.name().to_owned(),
        PREVIEW => format!("{} Preview", engine.name()),
        build => build.to_owned(),
    })
}

/// `recentInstancesProvider`: last game first, "never" at the end and, on a tie, the one
/// created later first.
pub fn sort_recent(list: &mut [Record]) {
    list.sort_by(|a, b| {
        let (la, lb) = (a.last_played.unwrap_or(-1), b.last_played.unwrap_or(-1));
        lb.cmp(&la).then(b.created_at.cmp(&a.created_at))
    });
}

/// `_matches` of instances_page.dart: each word of the search has to be in "name version
/// loader" (case-insensitive).
pub fn matches(r: &Record, query: &str, loader_label: &str) -> bool {
    let q = query.trim().to_lowercase();
    if q.is_empty() {
        return true;
    }
    let hay = format!("{} {} {}", r.name, r.mc, loader_label).to_lowercase();
    q.split_whitespace().all(|w| hay.contains(w))
}

/// Name of an edition in the UI's language (badges, chips and «Nueva instancia» ("New
/// instance")).
pub fn edition_label(lang: &str, e: Edition) -> String {
    crate::i18n::text(
        lang,
        match e {
            Edition::Java => "editionJava",
            Edition::Bedrock => "editionBedrock",
            Edition::Horizon => "editionHorizon",
        },
    )
}

/// Visible name of the loader (`loaderName`); `vanilla` and unknown ones are translated.
pub fn loader_label(lang: &str, loader: &str) -> String {
    match loader {
        "vanilla" => crate::i18n::text(lang, "loaderVanilla"),
        "fabric" => "Fabric".into(),
        "quilt" => "Quilt".into(),
        "forge" => "Forge".into(),
        "neoforge" => "NeoForge".into(),
        "labymod" => "LabyMod".into(),
        "horizon" => "Horizon".into(),
        "bedrock" => "Bedrock".into(),
        _ => crate::i18n::text(lang, "loaderCustom"),
    }
}

/// Launch phase of an instance (core/launch.dart).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Phase {
    #[default]
    Idle,
    Preparing,
    Downloading {
        done: u64,
        total: u64,
    },
    Starting,
    Running,
    Error,
}

/// Estado de la pantalla.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum Load {
    #[default]
    Loading,
    Ready,
    Failed {
        message: String,
        detail: String,
    },
}

#[derive(Debug, Default)]
pub struct Model {
    pub load: Load,
    /// Already in "recents" order.
    pub all: Vec<Record>,
    pub query: String,
    /// Library filter: `all` or an edition (`Edition::as_str`). It is the saved preference: it
    /// can name an edition that is no longer there (see [`Model::edition_filter`]).
    pub edition: String,
    pub grid: bool,
    pub launches: crate::launch::Launches,
    /// Start order of the last list read that was applied.
    pub(crate) read_applied: u64,
}

impl Model {
    /// Is the list read that started at position `seq` applied? A read that arrives late, when
    /// another one that started later was already applied, is discarded: the list that counts is
    /// that of the read started later, not the one that arrives later.
    fn accept_read(&mut self, seq: u64) -> bool {
        if seq <= self.read_applied {
            return false;
        }
        self.read_applied = seq;
        true
    }

    /// Read `seq` brought `list`. `false` if it arrived late and was discarded.
    pub fn set_all_read(&mut self, seq: u64, list: Vec<Record>) -> bool {
        let accepted = self.accept_read(seq);
        if accepted {
            self.set_all(list);
        }
        accepted
    }

    /// Read `seq` failed. `false` if it arrived late and was discarded.
    pub fn fail_read(&mut self, seq: u64, message: String, detail: String) -> bool {
        let accepted = self.accept_read(seq);
        if accepted {
            self.load = Load::Failed { message, detail };
        }
        accepted
    }

    pub fn set_all(&mut self, mut list: Vec<Record>) {
        sort_recent(&mut list);
        self.all = list;
        self.load = Load::Ready;
    }

    /// Editions with at least one instance (Java, Bedrock, Horizon) and how many each has.
    pub fn editions(&self) -> Vec<(Edition, usize)> {
        Edition::ALL
            .into_iter()
            .map(|e| {
                (
                    e,
                    self.all.iter().filter(|r| r.edition == e.as_str()).count(),
                )
            })
            .filter(|(_, n)| *n > 0)
            .collect()
    }

    /// With a single edition there is nothing to filter: the chip row only shows with two or
    /// more.
    pub fn shows_editions(&self) -> bool {
        self.editions().len() >= 2
    }

    /// The edition actually filtered by. `None` = all: there is no chip row, or the saved one
    /// has no instances anymore (the preference is kept in case they come back).
    pub fn edition_filter(&self) -> Option<Edition> {
        let wanted = Edition::parse(&self.edition)?;
        let editions = self.editions();
        (editions.len() >= 2 && editions.iter().any(|(e, _)| *e == wanted)).then_some(wanted)
    }

    /// The chips of the row: «Todas» ("All") (with the total) and one per present edition, as
    /// (value, text, how many). Empty if the row is not shown.
    pub fn edition_chips(&self, lang: &str) -> Vec<(&'static str, String, usize)> {
        if !self.shows_editions() {
            return Vec::new();
        }
        let all = (
            "all",
            crate::i18n::text(lang, "libraryEditionAll"),
            self.all.len(),
        );
        std::iter::once(all)
            .chain(
                self.editions()
                    .into_iter()
                    .map(|(e, n)| (e.as_str(), edition_label(lang, e), n)),
            )
            .collect()
    }

    pub fn visible(&self, lang: &str) -> Vec<&Record> {
        let edition = self.edition_filter().map(Edition::as_str);
        self.all
            .iter()
            .filter(|r| edition.is_none_or(|e| r.edition == e))
            .filter(|r| matches(r, &self.query, &loader_label(lang, &r.loader)))
            .collect()
    }

    pub fn phase(&self, id: &str) -> Phase {
        self.launches.phase(id)
    }

    pub fn by_id(&self, id: &str) -> Option<&Record> {
        self.all.iter().find(|r| r.id == id)
    }

    /// Most relevant launch for the title pill (`activeLaunchProvider`): the first busy one or,
    /// otherwise, one in game.
    pub fn active(&self) -> Option<(&Record, Phase)> {
        let (id, p) = self
            .launches
            .active(self.all.iter().map(|r| r.id.as_str()))?;
        Some((self.by_id(id)?, p))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lcore::instance::{GameVersion, LoaderKind};

    fn rec(id: &str, name: &str, last: Option<i64>, created: i64) -> Record {
        Record {
            id: id.into(),
            name: name.into(),
            mc: "1.21.4".into(),
            loader: "fabric".into(),
            edition: "java".into(),
            meta: "1.21.4 · Fabric".into(),
            created_at: created,
            last_played: last,
            playtime_seconds: 0,
        }
    }

    #[test]
    fn recientes_primero_y_nunca_al_final() {
        let mut v = vec![
            rec("a", "A", None, 5),
            rec("b", "B", Some(10), 1),
            rec("c", "C", Some(20), 1),
            rec("d", "D", None, 9),
        ];
        sort_recent(&mut v);
        let ids: Vec<_> = v.iter().map(|r| r.id.as_str()).collect();
        assert_eq!(ids, ["c", "b", "d", "a"]);
    }

    #[test]
    fn busqueda_por_palabras_en_nombre_version_y_loader() {
        let r = rec("s", "Survival con amigos", None, 0);
        assert!(matches(&r, "", "Fabric"));
        assert!(matches(&r, "  SUR  ", "Fabric"));
        assert!(matches(&r, "amigos fabric", "Fabric"));
        assert!(matches(&r, "1.21", "Fabric"));
        assert!(!matches(&r, "amigos forge", "Fabric"));
    }

    fn juego(loader: LoaderKind, mc: &str, loader_version: Option<&str>) -> GameVersion {
        GameVersion {
            mc: mc.into(),
            loader,
            loader_version: loader_version.map(Into::into),
            extra: Default::default(),
        }
    }

    #[test]
    fn meta_de_java_es_la_linea_de_siempre() {
        let m = |l, mc| meta_line(&juego(l, mc, Some("0.16.9")));
        assert_eq!(m(LoaderKind::Fabric, "1.21.4"), "1.21.4 · Fabric");
        assert_eq!(m(LoaderKind::NeoForge, "1.21.1"), "1.21.1 · NeoForge");
        assert_eq!(m(LoaderKind::Vanilla, "1.20.1"), "1.20.1 · Vanilla");
        // «Personalizado» ("Custom") depends on the language: only the version is left here...
        assert_eq!(m(LoaderKind::Custom, "1.19.2"), "1.19.2");
    }

    #[test]
    fn meta_a_mostrar_de_un_loader_personalizado_lleva_su_nombre_en_cada_idioma() {
        let custom = Record {
            loader: "custom".into(),
            meta: "1.19.2".into(),
            ..rec("c", "Importada", None, 0)
        };
        assert_eq!(display_meta("es", &custom), "1.19.2 · Personalizado");
        assert_eq!(display_meta("en", &custom), "1.19.2 · Custom");
        // The rest does not change with the language.
        let fabric = rec("f", "F", None, 0);
        assert_eq!(display_meta("es", &fabric), "1.21.4 · Fabric");
        assert_eq!(display_meta("en", &fabric), "1.21.4 · Fabric");
    }

    #[test]
    fn meta_de_bedrock_es_el_motor_y_el_canal_o_la_build() {
        let m = |engine: &str, mc: &str| meta_line(&juego(LoaderKind::Bedrock, mc, Some(engine)));
        // The latest is the normal case and is not written.
        assert_eq!(m("bedrock_on_linux", "latest"), "BedrockOnLinux");
        assert_eq!(m("windows_store", "preview"), "Microsoft Store · Preview");
        assert_eq!(
            m("bedrock_on_linux", "1.26.70.3"),
            "BedrockOnLinux · 1.26.70.3"
        );
        // Without a recognizable engine nothing is invented: what is stored, and never «latest».
        assert_eq!(m("no_existe", "latest"), "no_existe");
        assert_eq!(meta_line(&juego(LoaderKind::Bedrock, "latest", None)), "");
        assert_eq!(
            meta_line(&juego(LoaderKind::Bedrock, "1.26.70.3", None)),
            "1.26.70.3"
        );
    }

    #[test]
    fn meta_de_horizon_es_la_version_y_la_build() {
        let m = |tag: Option<&str>| meta_line(&juego(LoaderKind::Horizon, "26.3", tag));
        assert_eq!(
            m(Some("nightly-2026-12-13-7ec3f5b")),
            "26.3 · nightly 2026-12-13"
        );
        assert_eq!(m(Some("v0.7.1-beta.85")), "26.3 · v0.7.1-beta.85");
        // It looks like nightly but the date is not a date: as is.
        assert_eq!(m(Some("nightly-ayer-abc")), "26.3 · nightly-ayer-abc");
        assert_eq!(m(None), "26.3");
        assert_eq!(m(Some("")), "26.3");
    }

    #[test]
    fn el_registro_trae_edicion_y_meta_del_nucleo() {
        let inst = |loader, mc: &str, lv: Option<&str>| {
            Record::from(lcore::instance::Instance {
                schema: lcore::instance::INSTANCE_SCHEMA,
                id: "x".into(),
                name: "X".into(),
                game: juego(loader, mc, lv),
                created_at: 1,
                last_played: None,
                playtime_seconds: 0,
                java: Default::default(),
                window: Default::default(),
                backups: Default::default(),
                dev_console: false,
                imported_from: None,
                extra: Default::default(),
            })
        };
        let r = inst(LoaderKind::Bedrock, "preview", Some("windows_store"));
        assert_eq!(
            (r.edition.as_str(), r.meta.as_str()),
            ("bedrock", "Microsoft Store · Preview")
        );
        // `mc` is still what it always was: Content, Home and the trash use it.
        assert_eq!(r.mc, "Microsoft Store Preview");
        let r = inst(LoaderKind::Forge, "1.20.1", Some("47.2.0"));
        assert_eq!(
            (r.edition.as_str(), r.meta.as_str(), r.mc.as_str()),
            ("java", "1.20.1 · Forge", "1.20.1")
        );
        assert_eq!(inst(LoaderKind::Horizon, "26.3", None).edition, "horizon");
    }

    /// A library with the three editions: 2 Java, 1 Bedrock, 1 Horizon.
    fn mixta() -> Model {
        let mut m = Model::default();
        let en = |id: &str, name: &str, edition: &str, loader: &str| Record {
            edition: edition.into(),
            loader: loader.into(),
            ..rec(id, name, None, 0)
        };
        m.set_all(vec![
            en("a", "Survival", "java", "fabric"),
            en("b", "Bedrock amigos", "bedrock", "bedrock"),
            en("c", "Create", "java", "forge"),
            en("d", "Prueba nocturna", "horizon", "horizon"),
        ]);
        m
    }

    fn ids(m: &Model) -> Vec<&str> {
        m.visible("es").iter().map(|r| r.id.as_str()).collect()
    }

    #[test]
    fn el_filtro_de_edicion_se_combina_con_la_busqueda() {
        let mut m = mixta();
        assert_eq!(ids(&m).len(), 4);
        m.edition = "java".into();
        assert_eq!(ids(&m), ["a", "c"]);
        m.query = "create".into();
        assert_eq!(ids(&m), ["c"]);
        m.edition = "bedrock".into();
        assert!(ids(&m).is_empty(), "Create no es Bedrock");
        m.query = "amigos".into();
        assert_eq!(ids(&m), ["b"]);
        // The total does not change with the filters.
        assert_eq!(m.all.len(), 4);
    }

    #[test]
    fn los_chips_solo_salen_con_dos_ediciones_y_cuentan_cada_una() {
        let m = mixta();
        assert!(m.shows_editions());
        let chips = m.edition_chips("es");
        let chips: Vec<_> = chips.iter().map(|(v, l, n)| (*v, l.as_str(), *n)).collect();
        assert_eq!(
            chips,
            [
                ("all", "Todas", 4),
                ("java", "Java", 2),
                ("bedrock", "Bedrock", 1),
                ("horizon", "Horizon", 1)
            ]
        );
        assert_eq!(m.edition_chips("en")[0].1, "All");

        // Without Bedrock or Horizon the row neither appears nor filters, even if there is a saved
        // filter.
        let mut solo = Model {
            edition: "bedrock".into(),
            ..Default::default()
        };
        solo.set_all(
            mixta()
                .all
                .into_iter()
                .filter(|r| r.edition == "java")
                .collect(),
        );
        assert!(!solo.shows_editions());
        assert!(solo.edition_chips("es").is_empty());
        assert_eq!(solo.edition_filter(), None);
        assert_eq!(ids(&solo), ["a", "c"]);

        // Two editions without Horizon: only their two chips, in the usual order.
        let mut dos = mixta();
        dos.set_all(
            mixta()
                .all
                .into_iter()
                .filter(|r| r.edition != "horizon")
                .collect(),
        );
        let valores: Vec<_> = dos.edition_chips("es").iter().map(|c| c.0).collect();
        assert_eq!(valores, ["all", "java", "bedrock"]);
    }

    #[test]
    fn el_filtro_guardado_de_una_edicion_ausente_filtra_como_todas_sin_borrarse() {
        let mut m = mixta();
        m.edition = "horizon".into();
        assert_eq!(ids(&m), ["d"]);
        // The only Horizon instance is deleted: everything is shown, but the preference remains.
        m.set_all(
            mixta()
                .all
                .into_iter()
                .filter(|r| r.edition != "horizon")
                .collect(),
        );
        assert_eq!(m.edition_filter(), None);
        assert_eq!(ids(&m), ["a", "b", "c"]);
        assert_eq!(m.edition, "horizon");
        // One comes back and the filter is resumed.
        m.set_all(mixta().all);
        assert_eq!(ids(&m), ["d"]);
        // A value that belongs to no edition: all.
        m.edition = "consola".into();
        assert_eq!(ids(&m).len(), 4);
    }

    #[test]
    fn activa_es_la_primera_en_marcha() {
        let mut m = Model::default();
        m.set_all(vec![rec("a", "A", Some(2), 0), rec("b", "B", Some(1), 0)]);
        assert_eq!(m.active(), None);
        m.launches.force("b", Phase::Running, None);
        m.launches.force("a", Phase::Error, None);
        assert_eq!(
            m.active().map(|(r, p)| (r.id.as_str(), p)),
            Some(("b", Phase::Running))
        );
        m.launches.force("a", Phase::Preparing, None);
        assert_eq!(
            m.active().map(|(r, p)| (r.id.as_str(), p)),
            Some(("a", Phase::Preparing))
        );
    }
}
