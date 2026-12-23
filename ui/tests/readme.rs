//! Screenshots for the README, in English and Spanish: the scenes of the parity harness
//! (`escenas`) with the sample data in the language of the UI, and the Doctor with what the
//! real core says about a log of `core/tests/doctor_real`.
//!
//!   README_OUT=dir README_JAR=mod.jar cargo test -p shard-ui --test readme
//!
//! `README_SHOTS=instances,doctor` paints only those. README_JAR is a zip with only the
//! `fabric.mod.json` of the mod that crashes (see RESUMEN-NUBE.md).

mod comun;
mod escenas;

use comun::by_id;
use escenas::{Ctx, Scene, asentar, home, iniciar_plataforma, montar, settings, styled, write_png};

use std::path::{Path, PathBuf};

use lcore::instance::{GameVersion, INSTANCE_SCHEMA, Instance, LoaderKind};
use shard_ui::content::{Filters, Page, Project};
use shard_ui::fixtures;
use shard_ui::instances::Record;
use shard_ui::launch::Failure;
use shard_ui::notices::CrashNotice;
use shard_ui::theme::Style;
use shard_ui::{InstanceTab, Route};
use slint::ComponentHandle;

/// A public crash (https://github.com/barribob/bosses-of-mass-destruction/issues/46): the
/// reporter confirmed that installing the missing mod fixed it.
const CASE: &str = "fabric-1.16.5-bomd-kotlin-missing";
const CRASHED: &str = "jefes";
const H: i64 = 3600;
const D: i64 = 86_400;

fn t<'a>(lang: &str, en: &'a str, es: &'a str) -> &'a str {
    if lang == "en" { en } else { es }
}

/// The library of the screenshots: Java and Bedrock.
fn library(lang: &str) -> Vec<Record> {
    let games: [(&str, &str, &str, GameVersion, i64, u64); 8] = [
        ("survival-amigos", "Survival with friends", "Survival con amigos",
            comun::game(LoaderKind::Fabric, "1.21.1", Some("0.20.1")), 2 * H, 86 * 60),
        ("bedrock-primos", "Bedrock with my cousins", "Bedrock con mis primos",
            comun::game(LoaderKind::Bedrock, "latest", Some("windows_store")), 26 * H, 0),
        ("create-aeronautica", "Create: Aeronautics", "Create: Aeronáutica",
            comun::game(LoaderKind::Forge, "1.20.1", Some("47.3.0")), 3 * D, 41 * 60),
        ("vanilla-puro", "Pure vanilla", "Vanilla puro",
            comun::game(LoaderKind::Vanilla, "26.3", None), 5 * D, 640),
        (CRASHED, "Boss fights", "Peleas de jefes",
            comun::game(LoaderKind::Fabric, "1.16.5", Some("0.12.5")), 8 * D, 9 * 60),
        ("quilt-pruebas", "Shader tests", "Pruebas de shaders",
            comun::game(LoaderKind::Quilt, "1.21.5", None), 9 * D, 95),
        ("bedrock-addons", "Bedrock add-ons", "Bedrock con add-ons",
            comun::game(LoaderKind::Bedrock, "latest", Some("windows_store")), 12 * D, 0),
        ("skyblock-tecnico", "Technical skyblock", "Skyblock técnico",
            comun::game(LoaderKind::NeoForge, "1.21.1", Some("21.1.200")), 64 * D, 19 * 60),
    ];
    games
        .into_iter()
        .map(|(id, en, es, game, ago, min)| Record::from(instance(id, t(lang, en, es), game, ago, min)))
        .collect()
}

fn instance(id: &str, name: &str, game: GameVersion, ago: i64, min: u64) -> Instance {
    Instance {
        schema: INSTANCE_SCHEMA,
        id: id.into(),
        name: name.into(),
        game,
        created_at: fixtures::NOW - 200 * D,
        last_played: Some(fixtures::NOW - ago),
        playtime_seconds: min * 60,
        java: Default::default(),
        window: Default::default(),
        backups: fixtures::backups::sample_settings(),
        dev_console: false,
        imported_from: None,
        extra: Default::default(),
    }
}

/// The same library a minute after playing [`CRASHED`].
fn just_played(lang: &str) -> Vec<Record> {
    let mut l = library(lang);
    l.iter_mut().find(|r| r.id == CRASHED).unwrap().last_played = Some(fixtures::NOW - 60);
    l
}

fn start(c: &Ctx, lang: &str) {
    home(c.ctl, c.ui);
    let mut s = fixtures::sample_servers();
    s[0].name = t(lang, "Friends server", "Servidor de los amigos").into();
    c.ctl.set_servers(s);
    c.ctl.set_instances(library(lang));
}

/// What the real core says about the log and the jars of [`CASE`].
fn diagnosis(lang: &str) -> shard_ui::doctor::Report {
    let dir = tempfile::tempdir().unwrap();
    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    let case = Path::new(env!("CARGO_MANIFEST_DIR")).join("../core/tests/doctor_real").join(CASE);
    rt.block_on(async {
        let core = lcore::Core::open(lcore::Options {
            data_dir: Some(dir.path().into()),
            offline: true,
            secrets: Some(std::sync::Arc::new(lcore::secrets::MemoryStore::default())),
            ..Default::default()
        })
        .await
        .unwrap();
        let mut i = instance(CRASHED, "x", comun::game(LoaderKind::Fabric, "1.16.5", None), 0, 0);
        i.java.memory_mb = Some(4096);
        core.save_instance(&i).await.unwrap();
        let game = core.instance_game_dir(&i.id).unwrap();
        std::fs::create_dir_all(game.join("mods")).unwrap();
        std::fs::create_dir_all(game.join("logs")).unwrap();
        std::fs::copy(case.join("latest.log"), game.join("logs/latest.log")).unwrap();
        // The corpus has no jar for this case: README_JAR is one with only its `fabric.mod.json`.
        let jar = PathBuf::from(std::env::var_os("README_JAR").expect("README_JAR"));
        std::fs::copy(&jar, game.join("mods").join(jar.file_name().unwrap())).unwrap();
        let r = core.diagnose(&i.id).await.unwrap();
        println!("{r:#?}");
        shard_ui::doctor::Report::localized(&r, lang)
    })
}

fn projects(lang: &str) -> Vec<Project> {
    let all = [
        ("sodium", "Smoother graphics and many more frames per second."),
        ("lithium", "Speeds up physics, mob AI and world generation without changing the game."),
        ("iris", "Shaders that work together with Sodium."),
        ("entityculling", "Stops drawing mobs and blocks you can't see."),
        ("modmenu", "Adds a menu to see and set up the mods you have."),
        ("ferrite-core", "Lowers the memory the game uses."),
    ];
    fixtures::sample_projects()
        .into_iter()
        .filter(|p| p.kind() == "mod")
        .map(|mut p| {
            if lang == "en" {
                p.description = all.iter().find(|a| a.0 == p.id).unwrap().1.into();
                for c in &mut p.categories {
                    *c = match c.as_str() {
                        "optimización" => "optimization",
                        "decoración" => "decoration",
                        "utilidad" => "utility",
                        o => o,
                    }
                    .to_owned();
                }
            }
            p
        })
        .collect()
}

fn explore(c: &Ctx, lang: &str) {
    escenas::with_key(c);
    c.content.open_for("survival-amigos", Some("mod"), None);
    c.ctl.set_instances(library(lang));
    c.content.installed_loaded("survival-amigos", fixtures::sample_installed());
    c.content.shown();
    let items = projects(lang);
    let total = items.len() as u32;
    let icons: Vec<String> = items.iter().filter_map(|p| p.icon_url.clone()).collect();
    c.content.page(c.content.search_state().generation(), Ok(Page { items, total }));
    for url in icons {
        c.content.icon_loaded(&url, fixtures::sample_icon(&url));
    }
    let _: Filters = c.content.filters();
}

fn open_detail(c: &Ctx, lang: &str, tab: InstanceTab) {
    let id = "survival-amigos";
    let mut d = fixtures::detail::sample_detail(id).unwrap();
    d.instance.name = t(lang, "Survival with friends", "Survival con amigos").into();
    c.ctl.set_instances(library(lang));
    c.detail.open(id, Some(tab));
    c.detail.loaded(id, Ok(d));
}

type Paint = fn(&Ctx, &str);

const SHOTS: &[(&str, Paint)] = &[
    ("home", |c, l| start(c, l)),
    ("instances", |c, l| c.ctl.set_instances(library(l))),
    ("crash", |c, l| {
        start(c, l);
        c.ctl.set_instances(just_played(l));
        c.ctl.set_failure(CRASHED, Failure::Crash { code: Some(1), crash_report: None, signal: None });
        c.ctl.show_crash(CrashNotice {
            game_id: 2,
            instance_id: CRASHED.into(),
            code: Some(1),
            crash_report: None,
            signal: None,
        });
    }),
    ("doctor", |c, l| {
        c.ctl.set_instances(just_played(l));
        c.doctor.open(CRASHED);
        c.doctor.report(1, Ok(diagnosis(l)));
    }),
    ("explore", explore),
    ("create", |c, l| {
        c.ctl.set_instances(library(l));
        by_id(c.ui, "new")[0].mock_single_click(slint::platform::PointerEventButton::Left);
        let st = c.ui.global::<shard_ui::CreateInstanceState>();
        st.invoke_select_edition("java".into());
        shard_ui::create_instance::with(|d| {
            d.versions_loaded(false, Ok(fixtures::versions::sample_versions(false)))
        });
        comun::by_label(c.ui, "Fabric").mock_single_click(slint::platform::PointerEventButton::Left);
        shard_ui::create_instance::with(|d| {
            d.loader_versions_loaded("fabric", "1.21.5", Ok(fixtures::versions::sample_loader_versions()))
        });
        // As in the app, where choosing the edition comes first and the title names it.
        st.set_bedrock(true);
    }),
    ("content", |c, l| {
        open_detail(c, l, InstanceTab::Content);
        fixtures::inst_content::deliver(c.inst_content, "survival-amigos");
    }),
    ("backups", |c, l| {
        open_detail(c, l, InstanceTab::Backups);
        let mut b = fixtures::backups::sample_backups();
        if l == "en" {
            b[1].label = Some("Before the 1.21.4 update".into());
            b[3].label = Some("Base finished".into());
        }
        c.backups.listed("survival-amigos", Ok(b));
    }),
    ("appearance", |c, l| settings(c, Some(if l == "en" { "en" } else { "es" }))),
    ("style-shard", |c, l| style(c, l, Style::Shard)),
    ("style-graphite", |c, l| style(c, l, Style::Graphite)),
    ("style-sebaspi", |c, l| style(c, l, Style::Sebaspi)),
    ("style-landscape", |c, l| style(c, l, Style::Landscape)),
    ("style-aurora", |c, l| style(c, l, Style::Aurora)),
];

fn style(c: &Ctx, lang: &str, s: Style) {
    styled(c.ctl, c.ui, s);
    start(c, lang);
}

#[test]
fn readme() {
    iniciar_plataforma();
    let out = PathBuf::from(std::env::var_os("README_OUT").expect("README_OUT"));
    let refs = Path::new(env!("CARGO_MANIFEST_DIR")).join("../tools/paridad/ref");
    let only = std::env::var("README_SHOTS").unwrap_or_default();
    for lang in ["en", "es"] {
        std::fs::create_dir_all(out.join(lang)).unwrap();
        for (name, paint) in SHOTS {
            if !only.is_empty() && !only.split(',').any(|o| o == *name) {
                continue;
            }
            let scene = Scene { name, lang, language: Some(lang), setup: |_| {} };
            let m = montar(&scene, &refs, Some((2560, 1600, 2.0)));
            m.ui.set_route(Route::Instances);
            paint(&m.ctx(), lang);
            asentar(&m.ui);
            let snap = m.ui.window().take_snapshot().unwrap();
            write_png(&out.join(lang).join(format!("{name}.png")), &snap);
            m.ui.hide().unwrap();
        }
    }
}
