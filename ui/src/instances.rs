//! Lógica de la pantalla Instancias, sin Slint ni núcleo: orden «recientes»,
//! búsqueda y estado de lanzamiento por instancia. Rust es la fuente de
//! verdad; `controller` copia el resultado a los modelos de Slint.

use lcore::instance::Edition;

/// Lo que la pantalla necesita de una instancia del núcleo.
#[derive(Debug, Clone, PartialEq)]
pub struct Record {
    pub id: String,
    pub name: String,
    pub mc: String,
    pub loader: String,
    /// `java`, `bedrock` o `horizon` (`LoaderKind::edition`).
    pub edition: String,
    /// Línea de versión sin la edición (ver [`meta_line`]).
    pub meta: String,
    pub created_at: i64,
    pub last_played: Option<i64>,
    pub playtime_seconds: u64,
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

/// La versión de una instancia como se escribe junto a su insignia de edición (la edición ya
/// la dice la insignia, así que no se repite): `1.21.4 · Fabric`, `BedrockOnLinux · Preview`,
/// `26.3 · nightly 2026-12-13`. Un loader personalizado deja solo la versión: su nombre
/// depende del idioma y aquí no se conoce; [`display_meta`] se lo agrega.
pub fn meta_line(game: &lcore::instance::GameVersion) -> String {
    use lcore::instance::LoaderKind;
    match game.loader {
        LoaderKind::Bedrock => bedrock_meta(game),
        LoaderKind::Horizon => match game.loader_version.as_deref().filter(|t| !t.is_empty()) {
            Some(tag) => format!("{} · {}", game.mc, horizon_build(tag)),
            None => game.mc.clone(),
        },
        LoaderKind::Custom => game.mc.clone(),
        // Estos nombres son los mismos en los dos idiomas (el único que cambia es el de `Custom`).
        other => format!("{} · {}", game.mc, loader_label("en", other.as_str())),
    }
}

/// `meta` como se muestra en el idioma `lang`: igual que `r.meta`, salvo en Java con loader
/// personalizado (`1.19.2 · Personalizado` / `1.19.2 · Custom`).
pub fn display_meta(lang: &str, r: &Record) -> String {
    if r.loader == lcore::instance::LoaderKind::Custom.as_str() {
        format!("{} · {}", r.meta, loader_label(lang, &r.loader))
    } else {
        r.meta.clone()
    }
}

/// Motor y, si no es «la última», canal o build. Sin motor reconocible, el motor tal cual está
/// guardado o, si no hay, la build (nunca «latest» ni «preview»).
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

/// `nightly-2026-12-13-7ec3f5b` se muestra `nightly 2026-12-13`; otro tag, tal cual.
fn horizon_build(tag: &str) -> String {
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

/// Lo que se ve como «versión» de una instancia Bedrock: el motor si abre la que tenga
/// («BedrockOnLinux · Bedrock»), o la build elegida. `None` si no es Bedrock.
fn bedrock_version(game: &lcore::instance::GameVersion) -> Option<String> {
    use lcore::bedrock::{LATEST, PREVIEW};
    let engine = lcore::bedrock::engine_of(game).ok()?;
    Some(match game.mc.as_str() {
        LATEST => engine.name().to_owned(),
        PREVIEW => format!("{} Preview", engine.name()),
        build => build.to_owned(),
    })
}

/// `recentInstancesProvider`: última partida primero, «nunca» al final y,
/// a igualdad, la creada más tarde primero.
pub fn sort_recent(list: &mut [Record]) {
    list.sort_by(|a, b| {
        let (la, lb) = (a.last_played.unwrap_or(-1), b.last_played.unwrap_or(-1));
        lb.cmp(&la).then(b.created_at.cmp(&a.created_at))
    });
}

/// `_matches` de instances_page.dart: cada palabra de la búsqueda tiene que
/// estar en «nombre versión loader» (sin mayúsculas).
pub fn matches(r: &Record, query: &str, loader_label: &str) -> bool {
    let q = query.trim().to_lowercase();
    if q.is_empty() {
        return true;
    }
    let hay = format!("{} {} {}", r.name, r.mc, loader_label).to_lowercase();
    q.split_whitespace().all(|w| hay.contains(w))
}

/// Nombre de una edición en el idioma de la UI (insignias, chips y «Nueva instancia»).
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

/// Nombre visible del loader (`loaderName`); `vanilla` y desconocidos van
/// traducidos.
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

/// Fase de lanzamiento de una instancia (core/launch.dart).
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
    /// Ya en orden «recientes».
    pub all: Vec<Record>,
    pub query: String,
    /// Filtro de la Biblioteca: `all` o una edición (`Edition::as_str`). Es la preferencia
    /// guardada: puede nombrar una edición que ya no está (ver [`Model::edition_filter`]).
    pub edition: String,
    pub grid: bool,
    pub launches: crate::launch::Launches,
    /// Orden de arranque de la última lectura de la lista que se aplicó.
    pub(crate) read_applied: u64,
}

impl Model {
    /// ¿Se aplica la lectura de la lista que arrancó en el puesto `seq`? Una
    /// lectura que llega tarde, cuando ya se aplicó otra que arrancó después,
    /// se descarta: la lista que vale es la de la lectura iniciada más tarde,
    /// no la que llega más tarde.
    fn accept_read(&mut self, seq: u64) -> bool {
        if seq <= self.read_applied {
            return false;
        }
        self.read_applied = seq;
        true
    }

    /// La lectura `seq` trajo `list`. `false` si llegó tarde y se descartó.
    pub fn set_all_read(&mut self, seq: u64, list: Vec<Record>) -> bool {
        let accepted = self.accept_read(seq);
        if accepted {
            self.set_all(list);
        }
        accepted
    }

    /// La lectura `seq` falló. `false` si llegó tarde y se descartó.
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

    /// Ediciones con al menos una instancia (Java, Bedrock, Horizon) y cuántas tiene cada una.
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

    /// Con una sola edición no hay nada que filtrar: la fila de chips solo se ve con dos o más.
    pub fn shows_editions(&self) -> bool {
        self.editions().len() >= 2
    }

    /// La edición por la que se filtra de verdad. `None` = todas: no hay fila de chips, o la
    /// guardada ya no tiene instancias (la preferencia se conserva por si vuelven).
    pub fn edition_filter(&self) -> Option<Edition> {
        let wanted = Edition::parse(&self.edition)?;
        let editions = self.editions();
        (editions.len() >= 2 && editions.iter().any(|(e, _)| *e == wanted)).then_some(wanted)
    }

    /// Los chips de la fila: «Todas» (con el total) y una por edición presente, como
    /// (valor, texto, cuántas). Vacía si la fila no se ve.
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

    /// Lanzamiento más relevante para la píldora del título
    /// (`activeLaunchProvider`): el primero ocupado o, si no, uno en juego.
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
        // «Personalizado» depende del idioma: aquí solo queda la versión...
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
        // El resto no cambia con el idioma.
        let fabric = rec("f", "F", None, 0);
        assert_eq!(display_meta("es", &fabric), "1.21.4 · Fabric");
        assert_eq!(display_meta("en", &fabric), "1.21.4 · Fabric");
    }

    #[test]
    fn meta_de_bedrock_es_el_motor_y_el_canal_o_la_build() {
        let m = |engine: &str, mc: &str| meta_line(&juego(LoaderKind::Bedrock, mc, Some(engine)));
        // La última es lo normal y no se escribe.
        assert_eq!(m("bedrock_on_linux", "latest"), "BedrockOnLinux");
        assert_eq!(m("windows_store", "preview"), "Microsoft Store · Preview");
        assert_eq!(
            m("bedrock_on_linux", "1.26.70.3"),
            "BedrockOnLinux · 1.26.70.3"
        );
        // Sin motor reconocible no se inventa nada: lo guardado, y nunca «latest».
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
        // Parece nightly pero la fecha no es una fecha: tal cual.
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
        // `mc` sigue siendo lo de siempre: lo usan Contenido, Inicio y la papelera.
        assert_eq!(r.mc, "Microsoft Store Preview");
        let r = inst(LoaderKind::Forge, "1.20.1", Some("47.2.0"));
        assert_eq!(
            (r.edition.as_str(), r.meta.as_str(), r.mc.as_str()),
            ("java", "1.20.1 · Forge", "1.20.1")
        );
        assert_eq!(inst(LoaderKind::Horizon, "26.3", None).edition, "horizon");
    }

    /// Una biblioteca con las tres ediciones: 2 Java, 1 Bedrock, 1 Horizon.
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
        // El total no cambia con los filtros.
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

        // Sin Bedrock ni Horizon la fila no sale ni se filtra, aunque haya filtro guardado.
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

        // Dos ediciones sin Horizon: solo sus dos chips, en el orden de siempre.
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
        // Se borra la única instancia Horizon: se ve todo, pero la preferencia sigue.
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
        // Vuelve una y el filtro se retoma.
        m.set_all(mixta().all);
        assert_eq!(ids(&m), ["d"]);
        // Valor que no es de ninguna edición: todas.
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
