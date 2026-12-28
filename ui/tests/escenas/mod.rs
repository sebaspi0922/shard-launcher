//! The scenes: each one mounts the window with its controllers and the data from `fixtures`
//! and leaves it on one screen. `paridad.rs` compares them with the Flutter references and
//! `contraste.rs` measures them.

#![allow(dead_code)]

use crate::comun::{NoActions, by_id, by_label, juego_de, mixta, papelera_mixta};

use std::path::{Path, PathBuf};
use std::rc::Rc;

use shard_ui::accounts::Accounts;
use shard_ui::backups::Backups; // F3 copias
use shard_ui::bedrock_content::{BedrockContent, Listing};
use shard_ui::console::Console;
use shard_ui::content::{Content, Filters, Page};
use shard_ui::controller::Controller;
use shard_ui::doctor::Doctor;
use shard_ui::first_run::FirstRun;
use shard_ui::fixtures;
use shard_ui::inst_content::{InstContent, Item};
use shard_ui::inst_settings::InstSettings;
use shard_ui::instance::InstanceDetail;
use shard_ui::instances::Phase;
use shard_ui::join::JoinFriend;
use shard_ui::launch::Failure;
use shard_ui::notices::{CrashNotice, StoppedGame};
use shard_ui::prefs::UiPrefs;
use shard_ui::servers::Servers;
use shard_ui::settings::Settings;
use shard_ui::skins::Skins;
use shard_ui::theme::Style;
use shard_ui::{AccountsState, Backdrop, HomeState, InstContentState, InstanceTab, InstancesState};
use shard_ui::{Chrome, change_version, create_instance, trash, upgrade};
use shard_ui::{MainWindow, Route, Theme};
use slint::ComponentHandle;
use slint::platform::{PointerEventButton, WindowEvent};

/// The upgrade dialog of an instance with that plan.
fn upgrade_plan(c: &Ctx, plan: upgrade::Preview) {
    detail(c, "survival-amigos", InstanceTab::Settings);
    c.detail.upgrade(None);
    upgrade::with(|u| u.planned(Ok(plan)));
}

/// What a scene can touch.
pub struct Ctx<'a> {
    pub ui: &'a MainWindow,
    pub ctl: &'a Controller,
    pub acc: &'a Accounts,
    pub skins: &'a Skins,
    // Fase 3.
    pub detail: &'a InstanceDetail,
    // F3 content
    pub inst_content: &'a InstContent,
    pub bedrock: &'a BedrockContent,
    pub console: &'a Console,
    pub inst_settings: &'a InstSettings,
    // F3 backups
    pub backups: &'a Backups,
    pub worlds: &'a shard_ui::worlds::Worlds,
    pub shots: &'a shard_ui::screenshots::Screenshots,
    // Fase 4.
    pub content: &'a Content,
    pub servers: &'a Servers,
    pub join: &'a JoinFriend,
    pub settings: &'a std::rc::Rc<Settings>,
    pub doctor: &'a Doctor,
    pub first_run: &'a FirstRun,
    /// Desplazamiento de la referencia de Flutter (`scroll_y`).
    pub scroll: f32,
}

/// Detail of `id` on tab `tab` with the sample data (like `/instances/:id?tab=`), with the
/// full instance already loaded.
pub fn detail(c: &Ctx, id: &str, tab: InstanceTab) {
    c.ctl.set_instances(fixtures::sample_instances());
    c.detail.open(id, Some(tab));
    c.detail.loaded(
        id,
        Ok(fixtures::detail::sample_detail(id).expect("instancia de ejemplo")),
    );
}

/// Stop was accepted for the game of `id`, which is running.
pub fn parando(c: &Ctx, id: &str) {
    c.ctl.ask_stop(id);
    c.ctl.accept_stop();
}

/// Fabulously Optimized downloading its files, with its dialog open over Contenido.
fn modpack_installing(c: &Ctx) {
    c.ctl.set_instances(fixtures::sample_instances());
    content_ready(c);
    c.content.open_modpack(
        Some("https://cdn.modrinth.com/data/fo/pack.mrpack".into()),
        "Fabulously Optimized",
    );
    by_id(c.ui, "filled")[0].mock_single_click(PointerEventButton::Left);
    c.content.set_modpack_progress(87, 212);
}

/// `survival-amigos` turned into a Bedrock instance of BedrockOnLinux, in the list; returns its
/// detail, to open it on a tab.
pub fn bedrock_instance(c: &Ctx) -> shard_ui::instance::Detail {
    let mut d = fixtures::detail::sample_detail("survival-amigos").unwrap();
    d.instance.game = lcore::instance::GameVersion {
        mc: "latest".into(),
        loader: lcore::instance::LoaderKind::Bedrock,
        loader_version: Some("bedrock_on_linux".into()),
        extra: Default::default(),
    };
    let mut list = fixtures::sample_instances();
    let r = list.iter_mut().find(|r| r.id == "survival-amigos").unwrap();
    *r = shard_ui::instances::Record::from(d.instance.clone());
    c.ctl.set_instances(list);
    let worlds = PathBuf::from(
        "/home/ana/.local/share/bedrock-on-linux/profiles/shard-survival-amigos/compatdata/pfx/drive_c/users/steamuser/AppData/Roaming/Minecraft Bedrock",
    );
    d.game_dir = worlds.clone();
    d.bedrock_worlds = Some(worlds);
    d
}

/// A scene: language and what to do after loading the sample data.
pub struct Scene {
    pub name: &'static str,
    pub lang: &'static str,
    /// Settings language (`None` = the system's).
    pub language: Option<&'static str>,
    pub setup: fn(&Ctx),
}

/// Sample profile with its textures already downloaded.
pub fn sample_skins(c: &Ctx) {
    c.skins
        .set_profile("a1", c.skins.profile_seq(), Ok(fixtures::sample_profile()));
    for url in [
        fixtures::SKIN_URL,
        fixtures::CAPE_1_URL,
        fixtures::CAPE_2_URL,
    ] {
        c.skins
            .texture_loaded(url, Some(fixtures::sample_texture(url)));
    }
}

/// Inicio with the golden sample data (instances and servers with their status).
pub fn home(c: &Controller, ui: &MainWindow) {
    ui.set_route(Route::Home);
    c.set_instances(fixtures::sample_instances());
    c.set_servers(fixtures::sample_servers());
    c.set_statuses(fixtures::sample_statuses());
}

/// `home_style_*`: the style with the golden's blur and darkening.
pub fn styled(c: &Controller, ui: &MainWindow, style: Style) {
    c.set_prefs(UiPrefs {
        style,
        blur: 10.0,
        dim: 0.5,
        first_run_done: Some(true),
        ..Default::default()
    });
    home(c, ui);
}

/// Contenido with a saved CurseForge key: the Flutter app always shows the Modrinth |
/// CurseForge selector; Slint only with a key.
pub fn with_key(c: &Ctx) {
    c.ui.global::<shard_ui::CurseforgeKey>().set_has_key(true);
    c.content.key_state(true);
}

/// Contenido with the search answered (FakeBridge) and the icons loaded.
pub fn content_ready(c: &Ctx) {
    with_key(c);
    c.ui.set_route(Route::Content);
    c.content.shown();
    answer_search(c);
}

/// Answers the search in progress with the sample data.
pub fn answer_search(c: &Ctx) {
    let s = c.content.search_state();
    c.content.page(
        s.generation(),
        Ok(fixtures::search_page(
            &s.filters,
            0,
            shard_ui::content::PAGE,
        )),
    );
    for p in fixtures::sample_projects() {
        let url = p.icon_url.unwrap();
        c.content.icon_loaded(&url, fixtures::sample_icon(&url));
    }
}

/// `/content?instance=survival-amigos&kind=mod`: the target is set before the list, and the
/// filters arrive with it.
pub fn content_target(c: &Ctx) {
    with_key(c);
    c.content.open_for("survival-amigos", Some("mod"), None);
    c.ctl.set_instances(fixtures::sample_instances());
    c.content
        .installed_loaded("survival-amigos", fixtures::sample_installed());
    c.content.shown();
    answer_search(c);
}

/// Servers with the list and statuses from `FakeBridge`.
pub fn servers_ready(c: &Ctx) {
    c.ctl.set_instances(fixtures::sample_instances());
    c.ctl.set_servers(fixtures::sample_servers());
    c.ctl.set_statuses(fixtures::sample_statuses_all());
    c.ui.set_route(Route::Servers);
}

/// Ajustes with the data from fake_bridge.dart, at the reference's scroll position.
pub fn settings(c: &Ctx, language: Option<&str>) {
    c.ui.set_route(Route::Settings);
    // As when arriving through the rail: opening Ajustes prepares cards and values.
    c.ui.invoke_route_changed(Route::Settings);
    c.settings.loaded(
        c.settings.last_load(),
        Ok(fixtures::sample_values(language)),
    );
    c.settings.java_listed(Ok(fixtures::sample_javas()));
    c.settings.autostart_loaded(false);
    c.settings.scroll_to(c.scroll);
}

pub const SCENES: &[Scene] = &[
    Scene {
        name: "instances_grid_es",
        lang: "es",
        language: Some("es"),
        setup: |c| {
            c.ctl.set_instances(fixtures::sample_instances());
            c.ctl.set_phase("create-aeronautica", Phase::Running);
        },
    },
    // The question before stopping a game.
    Scene {
        name: "stop_confirm_es",
        lang: "es",
        language: Some("es"),
        setup: |c| {
            c.ctl.set_instances(fixtures::sample_instances());
            c.ctl.set_phase("create-aeronautica", Phase::Running);
            c.ctl.ask_stop("create-aeronautica");
        },
    },
    // The same for BedrockOnLinux, which may not save, and with a name of two lines.
    Scene {
        name: "stop_confirm_bedrock_en",
        lang: "en",
        language: Some("en"),
        setup: |c| {
            let mut l = mixta();
            l[0].name = "Survival with friends season 3".into();
            c.ctl.set_instances(l);
            c.ctl.set_phase("survival-amigos", Phase::Running);
            c.ctl.ask_stop("survival-amigos");
        },
    },
    Scene {
        name: "instances_list_en",
        lang: "en",
        language: Some("en"),
        setup: |c| {
            c.ctl.set_instances(fixtures::sample_instances());
            c.ui.global::<InstancesState>().set_grid(false);
            c.ctl.model.borrow_mut().grid = false;
        },
    },
    Scene {
        name: "instances_empty_es",
        lang: "es",
        language: Some("es"),
        setup: |c| c.ctl.set_instances(vec![]),
    },
    Scene {
        name: "instances_search_es",
        lang: "es",
        language: Some("es"),
        setup: |c| {
            c.ctl.set_instances(fixtures::sample_instances());
            type_into(c.ui, "search", "sur");
        },
    },
    Scene {
        name: "instances_noresults_es",
        lang: "es",
        language: Some("es"),
        setup: |c| {
            c.ctl.set_instances(fixtures::sample_instances());
            type_into(c.ui, "search", "zzz");
        },
    },
    Scene {
        name: "instances_error_es",
        lang: "es",
        language: Some("es"),
        setup: |c| {
            c.ctl.set_failed(
                "No se pudieron leer las instancias".into(),
                "io: permission denied".into(),
            )
        },
    },
    // Mixed library: the edition word on the cards, the rows and the hero (a Bedrock one).
    Scene {
        name: "instances_mixed_es",
        lang: "es",
        language: Some("es"),
        setup: |c| c.ctl.set_instances(mixta()),
    },
    Scene {
        name: "instances_mixed_list_en",
        lang: "en",
        language: Some("en"),
        setup: |c| {
            c.ctl.model.borrow_mut().grid = false;
            c.ctl.set_instances(mixta());
        },
    },
    Scene {
        name: "home_mixed_es",
        lang: "es",
        language: Some("es"),
        setup: |c| {
            home(c.ctl, c.ui);
            c.ctl.set_instances(mixta());
        },
    },
    // Fase 2. Panel and dialogs over Instancias (like their references).
    Scene {
        name: "accounts_panel_es",
        lang: "es",
        language: Some("es"),
        setup: |c| {
            c.ctl.set_instances(fixtures::sample_instances());
            by_label(c.ui, "NadiaK").mock_single_click(PointerEventButton::Left);
        },
    },
    Scene {
        name: "ms_login_es",
        lang: "es",
        language: Some("es"),
        setup: |c| {
            c.ctl.set_instances(fixtures::sample_instances());
            c.ui.global::<AccountsState>().invoke_add_microsoft();
            c.acc.login_code(1, fixtures::sample_device_code());
        },
    },
    Scene {
        name: "offline_account_en",
        lang: "en",
        language: Some("en"),
        setup: |c| {
            c.ctl.set_instances(fixtures::sample_instances());
            c.ui.global::<AccountsState>().invoke_add_offline();
        },
    },
    Scene {
        name: "skins_es",
        lang: "es",
        language: Some("es"),
        setup: |c| {
            c.ui.set_route(Route::Skins);
            sample_skins(c);
        },
    },
    // A PNG chosen and not applied yet: the stage says so.
    Scene {
        name: "skins_preview_es",
        lang: "es",
        language: Some("es"),
        setup: |c| {
            c.ui.set_route(Route::Skins);
            sample_skins(c);
            let path = "/home/ana/mi-skin.png";
            c.skins.file_picked(Some(path.into()));
            c.skins
                .local_loaded(path, Some(shard_ui::skin::sample_skin()));
        },
    },
    Scene {
        name: "skins_offline_en",
        lang: "en",
        language: Some("en"),
        setup: |c| {
            c.acc.set_accounts(Ok(fixtures::offline_accounts()));
            c.ui.set_route(Route::Skins);
        },
    },
    Scene {
        name: "home_es",
        lang: "es",
        language: Some("es"),
        setup: |x| home(x.ctl, x.ui),
    },
    Scene {
        name: "home_downloading_es",
        lang: "es",
        language: Some("es"),
        setup: |x| {
            let (c, ui) = (x.ctl, x.ui);
            home(c, ui);
            c.set_phase(
                "survival-amigos",
                Phase::Downloading {
                    done: 1834,
                    total: 3920,
                },
            );
        },
    },
    Scene {
        name: "home_error_es",
        lang: "es",
        language: Some("es"),
        setup: |x| {
            let (c, ui) = (x.ctl, x.ui);
            home(c, ui);
            c.set_failure(
                "survival-amigos",
                Failure::Launch {
                    kind: "java_required".into(),
                    cause: None,
                    message: "hace falta Java 21: instálala con `lcore java install 21`".into(),
                },
            );
        },
    },
    Scene {
        name: "home_empty_en",
        lang: "en",
        language: Some("en"),
        setup: |x| {
            let (c, ui) = (x.ctl, x.ui);
            home(c, ui);
            c.set_account(None);
            c.set_instances(vec![]);
        },
    },
    // Without an account the hero has one more line under «Jugar».
    Scene {
        name: "home_no_account_en",
        lang: "en",
        language: Some("en"),
        setup: |x| {
            home(x.ctl, x.ui);
            x.ctl.set_account(None);
        },
    },
    // A name of 60 characters across the whole hero, over snow, the brightest art there is.
    Scene {
        name: "home_long_name_es",
        lang: "es",
        language: Some("es"),
        setup: |x| {
            let (c, ui) = (x.ctl, x.ui);
            home(c, ui);
            let id = "vanilla-puro";
            let mut l = fixtures::sample_instances();
            let r = l.iter_mut().find(|r| r.id == id).unwrap();
            r.name = "Supervivencia con los amigos del instituto, cuarta temporada".into();
            c.set_instances(l);
            ui.global::<HomeState>().invoke_select(id.into());
            c.set_phase(
                id,
                Phase::Downloading {
                    done: 1834,
                    total: 3920,
                },
            );
        },
    },
    Scene {
        name: "home_style_shard_es",
        lang: "es",
        language: Some("es"),
        setup: |x| styled(x.ctl, x.ui, Style::Shard),
    },
    Scene {
        name: "home_style_graphite_es",
        lang: "es",
        language: Some("es"),
        setup: |x| styled(x.ctl, x.ui, Style::Graphite),
    },
    Scene {
        name: "home_style_sebaspi_es",
        lang: "es",
        language: Some("es"),
        setup: |x| styled(x.ctl, x.ui, Style::Sebaspi),
    },
    Scene {
        name: "home_style_landscape_es",
        lang: "es",
        language: Some("es"),
        setup: |x| styled(x.ctl, x.ui, Style::Landscape),
    },
    Scene {
        name: "home_style_aurora_es",
        lang: "es",
        language: Some("es"),
        setup: |x| styled(x.ctl, x.ui, Style::Aurora),
    },
    Scene {
        name: "web_home_graphite_es",
        lang: "es",
        language: Some("es"),
        setup: |x| {
            let (c, ui) = (x.ctl, x.ui);
            // The web capture stays on Grafito until the site moves to Shard.
            c.set_prefs(UiPrefs {
                style: Style::Graphite,
                ..Default::default()
            });
            ui.global::<Backdrop>().set_hidden(true);
            home(c, ui);
        },
    },
    Scene {
        name: "crash_banner_es",
        lang: "es",
        language: Some("es"),
        setup: |x| {
            let (c, ui) = (x.ctl, x.ui);
            home(c, ui);
            c.show_crash(CrashNotice {
                game_id: 2,
                instance_id: "create-aeronautica".into(),
                code: Some(1),
                crash_report: None,
                signal: None,
            });
        },
    },
    Scene {
        name: "stopped_banner_es",
        lang: "es",
        language: Some("es"),
        setup: |x| {
            let (c, ui) = (x.ctl, x.ui);
            home(c, ui);
            c.ask_froze(StoppedGame {
                instance_id: "create-aeronautica".into(),
                started_at: 0,
            });
        },
    },
    Scene {
        name: "update_banner_es",
        lang: "es",
        language: Some("es"),
        setup: |x| {
            let (c, ui) = (x.ctl, x.ui);
            home(c, ui);
            c.update_checked(Some(fixtures::sample_update()), false);
        },
    },
    // Both notices at once: the crash on top.
    Scene {
        name: "notices_both_es",
        lang: "es",
        language: Some("es"),
        setup: |x| {
            let (c, ui) = (x.ctl, x.ui);
            home(c, ui);
            c.show_crash(CrashNotice {
                game_id: 2,
                instance_id: "create-aeronautica".into(),
                code: Some(1),
                crash_report: None,
                signal: None,
            });
            c.update_checked(Some(fixtures::sample_update()), false);
        },
    },
    // Fase 3: instance detail. Each tab or dialog adds its scenes below its marker (so the
    // branches do not collide).
    // F3 menu
    Scene {
        name: "instance_menu_es",
        lang: "es",
        language: Some("es"),
        setup: |c| {
            detail(c, "survival-amigos", InstanceTab::Worlds);
            c.worlds
                .listed("survival-amigos", Ok(fixtures::worlds::sample_worlds()));
            c.worlds.datapacks_listed(
                "survival-amigos",
                "Mundo de verano",
                Ok(fixtures::worlds::sample_datapacks()),
            );
            by_label(c.ui, "Más opciones").mock_single_click(PointerEventButton::Left);
        },
    },
    // F3 content
    Scene {
        name: "instance_content_es",
        lang: "es",
        language: Some("es"),
        setup: |c| {
            detail(c, "survival-amigos", InstanceTab::Content);
            fixtures::inst_content::deliver(c.inst_content, "survival-amigos");
        },
    },
    // The same tab of a Bedrock instance: its own rows.
    Scene {
        name: "instance_bedrock_content_es",
        lang: "es",
        language: Some("es"),
        setup: |c| {
            let d = bedrock_instance(c);
            c.detail.open("survival-amigos", Some(InstanceTab::Content));
            c.detail.loaded("survival-amigos", Ok(d));
            c.bedrock.listed_now(
                "survival-amigos",
                Ok(Listing::Items(fixtures::sample_bedrock_content())),
            );
        },
    },
    // And of a Horizon one, with the Shaders filter: the file button and the hint.
    Scene {
        name: "instance_horizon_content_es",
        lang: "es",
        language: Some("es"),
        setup: |c| {
            let id = "skyblock-tecnico";
            let mut d = fixtures::detail::sample_detail(id).expect("instancia de ejemplo");
            d.instance.game = juego_de(id).expect("instancia de Horizon");
            c.ctl.set_instances(mixta());
            c.detail.open(id, Some(InstanceTab::Content));
            c.detail.loaded(id, Ok(d));
            let item = |kind: &str, file: &str, name: &str, version: &str, enabled| Item {
                kind: kind.into(),
                file: file.into(),
                enabled,
                source: "horizon".into(),
                project_name: Some(name.into()),
                version_number: Some(version.into()),
                size: 180 * 1024,
                is_dir: false,
            };
            c.inst_content.listed(
                id,
                Ok(vec![
                    item("mod", "minimap.hmod", "Minimap", "1.0.0", true),
                    item("shader", "lumina-1.1.0.hshader", "Lumina", "1.1.0", false),
                    item("shader", "aurora-2.0.0.hshader", "Aurora", "2.0.0", true),
                ]),
            );
            c.inst_content.updates_loaded(id, Ok(vec![]));
            c.ui.global::<InstContentState>()
                .invoke_select_filter("shader".into());
        },
    },
    // F3 worlds
    Scene {
        name: "instance_worlds_es",
        lang: "es",
        language: Some("es"),
        setup: |c| {
            detail(c, "survival-amigos", InstanceTab::Worlds);
            c.worlds
                .listed("survival-amigos", Ok(fixtures::worlds::sample_worlds()));
            c.worlds.datapacks_listed(
                "survival-amigos",
                "Mundo de verano",
                Ok(fixtures::worlds::sample_datapacks()),
            );
        },
    },
    // The game closed on its own: its note between the header and the tabs.
    Scene {
        name: "instance_crash_en",
        lang: "en",
        language: Some("en"),
        setup: |c| {
            let id = "survival-amigos";
            detail(c, id, InstanceTab::Worlds);
            c.worlds.listed(id, Ok(fixtures::worlds::sample_worlds()));
            c.ctl.set_failure(
                id,
                Failure::Crash {
                    code: Some(1),
                    crash_report: Some(
                        "/home/ana/.local/share/shard/instances/survival-amigos/crash-reports/crash-2026-12-21_20.17.00-client.txt"
                            .into(),
                    ),
                    signal: None,
                },
            );
        },
    },
    // F3 screenshots
    Scene {
        name: "instance_screenshots_es",
        lang: "es",
        language: Some("es"),
        setup: |c| {
            detail(c, "survival-amigos", InstanceTab::Screenshots);
            c.shots.listed(
                "survival-amigos",
                Ok(fixtures::screenshots::sample_screenshots()),
            );
        },
    },
    // F3 backups
    Scene {
        name: "instance_backups_es",
        lang: "es",
        language: Some("es"),
        setup: |c| {
            detail(c, "survival-amigos", InstanceTab::Backups);
            c.backups
                .listed("survival-amigos", Ok(fixtures::backups::sample_backups()));
        },
    },
    Scene {
        name: "backup_restore_es",
        lang: "es",
        language: Some("es"),
        setup: |c| {
            detail(c, "survival-amigos", InstanceTab::Backups);
            c.backups
                .listed("survival-amigos", Ok(fixtures::backups::sample_backups()));
            by_id(c.ui, "restore")[1].mock_single_click(PointerEventButton::Left);
        },
    },
    // F3 logs
    Scene {
        name: "instance_logs_es",
        lang: "es",
        language: Some("es"),
        setup: |c| {
            detail(c, "survival-amigos", InstanceTab::Logs);
            c.ctl.set_phase("survival-amigos", Phase::Running);
            c.console.started(1, "survival-amigos");
            c.console.lines(1, fixtures::logs::sample_log());
        },
    },
    // Asked to close and still open: the header and the title bar.
    Scene {
        name: "instance_stopping_en",
        lang: "en",
        language: Some("en"),
        setup: |c| {
            detail(c, "survival-amigos", InstanceTab::Logs);
            c.ctl.set_phase("survival-amigos", Phase::Running);
            c.console.started(1, "survival-amigos");
            c.console.lines(1, fixtures::logs::sample_log());
            parando(c, "survival-amigos");
        },
    },
    // F3 settings
    Scene {
        name: "instance_settings_es",
        lang: "es",
        language: Some("es"),
        setup: |c| {
            detail(c, "survival-amigos", InstanceTab::Settings);
            c.inst_settings
                .globals_loaded(fixtures::logs::sample_globals());
        },
    },
    // The same instance without values of its own: the global ones, inline.
    Scene {
        name: "instance_settings_global_en",
        lang: "en",
        language: Some("en"),
        setup: |c| {
            let id = "survival-amigos";
            let mut d = fixtures::detail::sample_detail(id).expect("instancia de ejemplo");
            d.instance.java.memory_mb = None;
            d.instance.java.jvm_args = None;
            d.instance.window = Default::default();
            c.ctl.set_instances(fixtures::sample_instances());
            c.detail.open(id, Some(InstanceTab::Settings));
            c.detail.loaded(id, Ok(d));
            c.inst_settings
                .globals_loaded(fixtures::logs::sample_globals());
        },
    },
    // BedrockOnLinux played signed out of Xbox: the notice with «Iniciar sesión en Xbox».
    Scene {
        name: "instance_bedrock_xbox_es",
        lang: "es",
        language: Some("es"),
        setup: |c| {
            let mut d = bedrock_instance(c);
            d.xbox_signed_out = true;
            c.detail
                .open("survival-amigos", Some(InstanceTab::Settings));
            c.detail.loaded("survival-amigos", Ok(d));
            c.inst_settings
                .globals_loaded(fixtures::logs::sample_globals());
        },
    },
    // F3 create instance
    Scene {
        name: "create_instance_es",
        lang: "es",
        language: Some("es"),
        setup: |c| {
            c.ctl.set_instances(fixtures::sample_instances());
            by_id(c.ui, "new")[0].mock_single_click(PointerEventButton::Left);
            create_instance::with(|d| {
                d.versions_loaded(false, Ok(fixtures::versions::sample_versions(false)))
            });
            by_label(c.ui, "Fabric").mock_single_click(PointerEventButton::Left);
            create_instance::with(|d| {
                d.loader_versions_loaded(
                    "fabric",
                    "1.21.5",
                    Ok(fixtures::versions::sample_loader_versions()),
                )
            });
        },
    },
    // And of Bedrock: the engine as a row and the version with its name above.
    Scene {
        name: "create_instance_bedrock_es",
        lang: "es",
        language: Some("es"),
        setup: |c| {
            use create_instance::{Engine, EngineInstall};
            c.ctl.set_instances(fixtures::sample_instances());
            by_id(c.ui, "new")[0].mock_single_click(PointerEventButton::Left);
            let st = c.ui.global::<shard_ui::CreateInstanceState>();
            st.invoke_select_edition("bedrock".into());
            let engine = |id: &str, name: &str, version: Option<&str>| Engine {
                id: id.into(),
                name: name.into(),
                available: true,
                installed: version.is_some(),
                version: version.map(str::to_owned),
                install: EngineInstall::Page("https://example.invalid".into()),
                chooses_version: version.is_some(),
                warning: None,
                version_warning: None,
            };
            create_instance::with(|d| {
                d.engines_loaded(Ok(vec![
                    engine("bedrock_on_linux", "BedrockOnLinux", Some("3.0.2")),
                    engine("mcpelauncher", "mcpelauncher", None),
                ]));
                d.loader_versions_loaded(
                    "bedrock",
                    "bedrock_on_linux",
                    Ok(vec!["1.21.130.4".into()]),
                );
            });
            // The recorder only offers Java: with this the title names the edition.
            st.set_bedrock(true);
        },
    },
    // F3 change version
    Scene {
        name: "change_version_es",
        lang: "es",
        language: Some("es"),
        setup: |c| {
            detail(c, "survival-amigos", InstanceTab::Settings);
            by_label(c.ui, "Más opciones").mock_single_click(PointerEventButton::Left);
            by_label(c.ui, "Cambiar versión").mock_single_click(PointerEventButton::Left);
            change_version::with(|d| {
                d.versions_loaded(false, Ok(fixtures::versions::sample_versions(false)))
            });
            // A downgrade to another loader: the two lines that warn.
            by_label(c.ui, "1.21.3").mock_single_click(PointerEventButton::Left);
            by_label(c.ui, "NeoForge").mock_single_click(PointerEventButton::Left);
            change_version::with(|d| {
                d.loader_versions_loaded(
                    "neoforge",
                    "1.21.3",
                    Ok(fixtures::versions::sample_loader_versions()),
                )
            });
        },
    },
    // A new Minecraft for the pack and the mods: the button, and each answer of the dialog.
    Scene {
        name: "upgrade_offer_es",
        lang: "es",
        language: Some("es"),
        setup: |c| {
            detail(c, "survival-amigos", InstanceTab::Settings);
            c.detail.upgrade_checked("survival-amigos", "1.21.8");
        },
    },
    Scene {
        name: "upgrade_ready_es",
        lang: "es",
        language: Some("es"),
        setup: |c| upgrade_plan(c, fixtures::upgrade::ready()),
    },
    Scene {
        name: "upgrade_missing_es",
        lang: "es",
        language: Some("es"),
        setup: |c| {
            upgrade_plan(c, fixtures::upgrade::missing());
            // The list of the person's mods, open.
            by_id(c.ui, "upgrade-more")[1].mock_single_click(PointerEventButton::Left);
        },
    },
    Scene {
        name: "upgrade_pack_late_es",
        lang: "es",
        language: Some("es"),
        setup: |c| upgrade_plan(c, fixtures::upgrade::pack_late()),
    },
    Scene {
        name: "upgrade_working_es",
        lang: "es",
        language: Some("es"),
        setup: |c| {
            upgrade_plan(c, fixtures::upgrade::ready());
            by_id(c.ui, "filled")[0].mock_single_click(PointerEventButton::Left);
            upgrade::with(|u| u.progress("upgrade", 21, 34));
        },
    },
    Scene {
        name: "upgrade_done_es",
        lang: "es",
        language: Some("es"),
        setup: |c| {
            upgrade_plan(c, fixtures::upgrade::missing());
            by_id(c.ui, "filled")[0].mock_single_click(PointerEventButton::Left);
            upgrade::with(|u| u.applied(Ok(())));
        },
    },
    // F3 trash
    Scene {
        name: "trash_en",
        lang: "en",
        language: Some("en"),
        setup: |c| {
            c.ctl.set_instances(fixtures::sample_instances());
            by_id(c.ui, "trash")[0].mock_single_click(PointerEventButton::Left);
            trash::with(|t| t.listed(Ok(fixtures::trash::sample_trash())));
        },
    },
    // One of each edition: with weeks, days and nothing left.
    Scene {
        name: "trash_mixed_es",
        lang: "es",
        language: Some("es"),
        setup: |c| {
            c.ctl.set_instances(mixta());
            by_id(c.ui, "trash")[0].mock_single_click(PointerEventButton::Left);
            trash::with(|t| t.listed(Ok(papelera_mixta())));
        },
    },
    // Fase 4: contenido y servidores.
    Scene {
        name: "content_search_es",
        lang: "es",
        language: Some("es"),
        setup: content_ready,
    },
    // The only kind with «Importar modpack».
    Scene {
        name: "content_modpacks_es",
        lang: "es",
        language: Some("es"),
        setup: |c| {
            content_ready(c);
            c.ui.global::<shard_ui::ContentState>()
                .invoke_kind_changed("modpack".into());
            answer_search(c);
        },
    },
    // Nothing for that version and loader: the empty state offers to remove them.
    Scene {
        name: "content_noresults_es",
        lang: "es",
        language: Some("es"),
        setup: |c| {
            with_key(c);
            c.ui.set_route(Route::Content);
            c.content.shown();
            c.content.set_filters(
                Filters {
                    mc: Some("1.21.4".into()),
                    loader: Some("fabric".into()),
                    ..c.content.filters()
                },
                false,
            );
            let nothing = Page {
                items: vec![],
                total: 0,
            };
            c.content
                .page(c.content.search_state().generation(), Ok(nothing));
        },
    },
    Scene {
        name: "content_target_es",
        lang: "es",
        language: Some("es"),
        setup: content_target,
    },
    // Explorar in Bedrock (CurseForge), with the second project installing.
    Scene {
        name: "content_target_bedrock_en",
        lang: "en",
        language: Some("en"),
        setup: |c| {
            // Before the target: it takes its edition from the instance.
            bedrock_instance(c);
            with_key(c);
            c.content.open_for("survival-amigos", Some("addon"), None);
            c.content.shown();
            answer_search(c);
            by_id(c.ui, "card-play")[1].mock_single_click(PointerEventButton::Left);
        },
    },
    // The longest target: its build gives way and its name is read.
    Scene {
        name: "content_target_horizon_en",
        lang: "en",
        language: Some("en"),
        setup: |c| {
            with_key(c);
            let mut list = mixta();
            let r = list
                .iter_mut()
                .find(|r| r.id == "skyblock-tecnico")
                .unwrap();
            r.name = "Skyblock técnico con islas, comercio y misiones".into();
            c.ctl.set_instances(list);
            c.content.open_for("skyblock-tecnico", Some("mod"), None);
            c.content.shown();
            answer_search(c);
        },
    },
    Scene {
        name: "project_sheet_es",
        lang: "es",
        language: Some("es"),
        setup: |c| {
            content_target(c);
            c.content.open_sheet("sodium");
            c.content.versions_loaded(
                c.content.versions_seq(),
                Ok(fixtures::sample_versions(
                    "sodium",
                    Some("1.21.4"),
                    Some("fabric"),
                )),
            );
        },
    },
    Scene {
        name: "modpack_installing_es",
        lang: "es",
        language: Some("es"),
        setup: modpack_installing,
    },
    // The same with its dialog closed: the strip under the page.
    Scene {
        name: "modpack_background_es",
        lang: "es",
        language: Some("es"),
        setup: |c| {
            modpack_installing(c);
            by_id(c.ui, "modpack-background")[0].mock_single_click(PointerEventButton::Left);
            // The button is gone: without this the card that was under it shows as hovered.
            c.ui.window()
                .dispatch_event(slint::platform::WindowEvent::PointerExited);
        },
    },
    Scene {
        name: "servers_es",
        lang: "es",
        language: Some("es"),
        setup: servers_ready,
    },
    Scene {
        name: "server_dialog_en",
        lang: "en",
        language: Some("en"),
        setup: |c| {
            servers_ready(c);
            c.servers.open_dialog(None);
        },
    },
    // The friend's world has mods that the instance does not: what the dialog says at its longest.
    Scene {
        name: "join_mods_es",
        lang: "es",
        language: Some("es"),
        setup: |c| {
            servers_ready(c);
            let st = c.ui.global::<shard_ui::JoinState>();
            st.invoke_show();
            st.set_code("quiet-otter.cl.e4mc.link neoforge create farmersdelight".into());
            c.join.planned(
                c.join.attempt(),
                Ok(lcore::lan::JoinPlan {
                    address: "quiet-otter.cl.e4mc.link".into(),
                    mc: "1.21.1".into(),
                    loader: lcore::instance::LoaderKind::NeoForge,
                    instance: Some(lcore::lan::JoinInstance {
                        id: "create-aeronautica".into(),
                        name: "Create: Aeronáutica".into(),
                    }),
                    missing_mods: vec!["create".into(), "farmersdelight".into()],
                    unnamed_mods: 0,
                    account: Some("nadia".into()),
                }),
            );
        },
    },
    // Fase 5.
    // First launch. Welcome: system language (in the test, Spanish, like the scene's name).
    Scene {
        name: "first_run_welcome_es",
        lang: "es",
        language: None,
        setup: |c| {
            c.acc.set_accounts(Ok(vec![]));
            c.ctl.set_account(None);
            c.ctl.set_instances(vec![]);
            c.first_run.show(0);
        },
    },
    Scene {
        name: "first_run_import_es",
        lang: "es",
        language: Some("es"),
        setup: |c| {
            c.acc.set_accounts(Ok(vec![]));
            c.ctl.set_account(None);
            c.ctl.set_instances(vec![]);
            c.first_run.show(1);
            c.first_run.sources(Ok(fixtures::sample_sources()));
            c.first_run.roxy_plan(Ok(fixtures::sample_roxy_plan()));
            // Check .minecraft (the golden clicks its icon).
            let st = c.ui.global::<shard_ui::FirstRunState>();
            st.set_minecraft_selected(true);
            st.invoke_minecraft_toggled(true);
            c.first_run
                .minecraft_plan(Ok(fixtures::sample_minecraft_plan()));
        },
    },
    Scene {
        name: "first_run_import_none_en",
        lang: "en",
        language: Some("en"),
        setup: |c| {
            c.acc.set_accounts(Ok(vec![]));
            c.ctl.set_instances(vec![]);
            c.first_run.show(1);
            c.first_run
                .sources(Ok(shard_ui::first_run::Sources::default()));
        },
    },
    // What a new person sees: no account yet.
    Scene {
        name: "first_run_account_empty_es",
        lang: "es",
        language: Some("es"),
        setup: |c| {
            c.acc.set_accounts(Ok(vec![]));
            c.ctl.set_instances(vec![]);
            c.first_run.show(2);
        },
    },
    Scene {
        name: "first_run_account_en",
        lang: "en",
        language: Some("en"),
        setup: |c| {
            c.ctl.set_instances(vec![]);
            c.first_run.show(2);
        },
    },
    Scene {
        name: "first_run_done_es",
        lang: "es",
        language: Some("es"),
        setup: |c| {
            c.ctl.set_instances(fixtures::sample_instances());
            c.first_run.show(3);
        },
    },
    Scene {
        name: "doctor_es",
        lang: "es",
        language: Some("es"),
        setup: |c| {
            c.ctl.set_instances(fixtures::sample_instances());
            c.doctor.open("survival-amigos");
            c.doctor.report(1, Ok(fixtures::sample_report()));
        },
    },
    Scene {
        name: "doctor_plan_es",
        lang: "es",
        language: Some("es"),
        setup: |c| {
            c.ctl.set_instances(fixtures::sample_instances());
            c.doctor.open("survival-amigos");
            c.doctor.report(1, Ok(fixtures::sample_report()));
            c.ui.global::<shard_ui::DoctorState>().invoke_auto_fix();
            c.doctor.planned(2, Ok(fixtures::sample_plan(false)));
        },
    },
    Scene {
        name: "settings_es",
        lang: "es",
        language: Some("es"),
        setup: |c| settings(c, Some("es")),
    },
    Scene {
        name: "settings_appearance_es",
        lang: "es",
        language: Some("es"),
        setup: |c| settings(c, Some("es")),
    },
    // The sliders of the background and the accent row, which Shard does not have.
    Scene {
        name: "settings_appearance_landscape_en",
        lang: "en",
        language: Some("en"),
        setup: |c| {
            settings(c, Some("en"));
            c.ui.global::<shard_ui::SettingsState>()
                .invoke_style_changed(3);
            c.settings.scroll_to(c.scroll);
        },
    },
    Scene {
        name: "settings_java_es",
        lang: "es",
        language: Some("es"),
        setup: |c| settings(c, Some("es")),
    },
    Scene {
        name: "settings_integrations_es",
        lang: "es",
        language: Some("es"),
        setup: |c| {
            c.ui.global::<shard_ui::CurseforgeKey>().set_has_key(true);
            settings(c, Some("es"));
        },
    },
    // The dialog of a single field: its name above and its help below.
    Scene {
        name: "curseforge_key_en",
        lang: "en",
        language: Some("en"),
        setup: |c| {
            settings(c, Some("en"));
            c.ui.global::<shard_ui::CurseforgeKey>()
                .set_dialog_open(true);
        },
    },
    Scene {
        name: "settings_update_en",
        lang: "en",
        language: Some("en"),
        setup: |c| {
            c.ctl
                .update_checked(Some(fixtures::flatpak_update()), false);
            c.ctl.update.borrow_mut().dismissed = true;
            c.ctl.refresh_notices();
            settings(c, Some("en"));
        },
    },
];

/// Click the element and type `text` (like a user).
pub fn type_into(ui: &MainWindow, id: &str, text: &str) {
    let field = by_id(ui, id).into_iter().next().expect("campo");
    field.mock_single_click(PointerEventButton::Left);
    for ch in text.chars() {
        let t: slint::SharedString = ch.to_string().into();
        ui.window()
            .dispatch_event(WindowEvent::KeyPressed { text: t.clone() });
        ui.window()
            .dispatch_event(WindowEvent::KeyReleased { text: t });
    }
}

/// A clock from the Flutter reference: second of the animated background (`atmosphere_s`)
/// or of the sphere's spin (`sphere_s`).
pub fn ref_clock(refs: &Path, scene: &str, key: &str) -> Option<f64> {
    std::fs::read_to_string(refs.join(format!("{scene}.json")))
        .ok()
        .and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok())
        .and_then(|v| v.get(key).and_then(|t| t.as_f64()))
}

/// The window of a scene with its controllers. They live as long as this does.
pub struct Montada {
    pub ui: MainWindow,
    pub ctl: Rc<Controller>,
    pub acc: Rc<Accounts>,
    pub skins: Rc<Skins>,
    pub detail: Rc<InstanceDetail>,
    pub inst_content: Rc<InstContent>,
    pub bedrock: Rc<BedrockContent>,
    pub console: Rc<Console>,
    pub inst_settings: Rc<InstSettings>,
    pub backups: Rc<Backups>,
    pub worlds: Rc<shard_ui::worlds::Worlds>,
    pub shots: Rc<shard_ui::screenshots::Screenshots>,
    pub content: Rc<Content>,
    pub servers: Rc<Servers>,
    pub join: Rc<JoinFriend>,
    pub settings: Rc<Settings>,
    pub doctor: Rc<Doctor>,
    pub first_run: Rc<FirstRun>,
    pub scroll: f32,
    _create: Rc<create_instance::CreateInstance>,
    _trash: Rc<trash::Trash>,
}

impl Montada {
    pub fn ctx(&self) -> Ctx<'_> {
        Ctx {
            ui: &self.ui,
            ctl: &self.ctl,
            acc: &self.acc,
            skins: &self.skins,
            content: &self.content,
            servers: &self.servers,
            join: &self.join,
            detail: &self.detail,
            worlds: &self.worlds,
            shots: &self.shots,
            backups: &self.backups,
            console: &self.console,
            inst_settings: &self.inst_settings,
            inst_content: &self.inst_content,
            bedrock: &self.bedrock,
            settings: &self.settings,
            doctor: &self.doctor,
            first_run: &self.first_run,
            scroll: self.scroll,
        }
    }
}

/// Mounts the window in the language of `scene`, with its controllers and the sample
/// accounts, still on Instancias: [`Scene::setup`] takes it to its screen. `viewport` is the
/// physical size and the system scale (`None` = 1280 × 800 at 1).
pub fn montar(scene: &Scene, refs: &Path, viewport: Option<(u32, u32, f32)>) -> Montada {
    let ui = MainWindow::new().unwrap();
    match viewport {
        Some((w, h, scale)) => {
            ui.window().dispatch_event(WindowEvent::ScaleFactorChanged {
                scale_factor: scale,
            });
            ui.window().set_size(slint::PhysicalSize::new(w, h));
            // The test window announces the new size as if the scale were 1: with a larger one
            // the layout is that of a window `scale` times too big until the first paint, and
            // the lists and buttons a scene looks for are not where they should be, or not
            // there at all.
            ui.window().dispatch_event(WindowEvent::Resized {
                size: slint::LogicalSize::new(w as f32 / scale, h as f32 / scale),
            });
        }
        None => ui.window().set_size(slint::LogicalSize::new(1280.0, 800.0)),
    }
    ui.set_animate_background(false);
    ui.set_background_still_at(
        (ref_clock(refs, scene.name, "atmosphere_s").unwrap_or(0.0) * 1000.0).round() as i64,
    );
    let ctl = Controller::new(
        &ui,
        scene.lang,
        Box::new(|| fixtures::NOW),
        Box::new(NoActions),
    );
    // Without an event loop the window's `changed width` does not always arrive: the UI scale
    // is requested by hand, as that notice would do.
    if viewport.is_some() {
        let size = ui.window().size().to_logical(ui.window().scale_factor());
        ctl.appearance.resized(size.width, size.height);
    }
    ctl.appearance
        .set_sphere_time(Some(ref_clock(refs, scene.name, "sphere_s").unwrap_or(0.0)));
    let rec = fixtures::Recorder::default();
    let acc = Accounts::new(&ui, ctl.clone(), Box::new(rec.clone()), Box::new(|| 0));
    let skins = Skins::new(&ui, ctl.clone(), acc.clone(), Box::new(rec.clone()));
    let content = Content::new(&ui, ctl.clone(), Box::new(rec.clone()));
    let servers = Servers::new(&ui, ctl.clone(), acc.clone(), Box::new(rec.clone()));
    let join = JoinFriend::new(&ui, ctl.clone(), Box::new(rec.clone()));
    {
        let s = servers.clone();
        ctl.on_refresh(move |_| s.refresh());
    }
    let settings = Settings::new(
        &ui,
        ctl.clone(),
        Box::new(rec.clone()),
        fixtures::TOTAL_MB,
        fixtures::DATA_DIR,
        fixtures::CORE_VERSION,
    );
    acc.set_accounts(Ok(fixtures::sample_accounts()));
    // Fase 3: detail, tabs and dialogs (each one adds its controller here).
    let detail = InstanceDetail::new(&ui, ctl.clone(), Box::new(rec.clone()));
    // F3 content
    let inst_content = InstContent::new(&ui, &detail, Box::new(rec.clone()));
    let bedrock = BedrockContent::new(&ui, &detail, Box::new(rec.clone()));
    let console = Console::new(&ui, &detail);
    let inst_settings = InstSettings::new(&ui, &detail, Box::new(rec.clone()));
    // F3 backups
    let backups = Backups::new(&ui, detail.clone(), Box::new(rec.clone()));
    backups.set_utc_offset(|_| fixtures::backups::UTC_OFFSET);
    let worlds = shard_ui::worlds::Worlds::new(
        &ui,
        &detail,
        Box::new(rec.clone()),
        Box::new(|| fixtures::NOW),
    );
    let shots = shard_ui::screenshots::Screenshots::new(
        &ui,
        &detail,
        Box::new(rec.clone()),
        Box::new(|_| fixtures::screenshots::UTC_OFFSET),
    );
    // F3 create instance, change version and trash (reached with `with`).
    let create = create_instance::CreateInstance::new(&ui, ctl.clone(), Box::new(rec.clone()));
    let trash_ctl = trash::Trash::new(
        &ui,
        ctl.clone(),
        Box::new(rec.clone()),
        Box::new(|| fixtures::NOW),
    );
    create_instance::dialog_hooks(&ctl, &create, &trash_ctl);
    change_version::ChangeVersion::new(&ui, detail.clone(), Box::new(rec.clone()));
    upgrade::Upgrade::new(&ui, detail.clone(), Box::new(rec.clone()));
    // (fin de la fase 3)
    ui.set_route(Route::Instances);
    ui.show().unwrap();
    let doctor = Doctor::new(&ui, ctl.clone(), Box::new(rec.clone()));
    let first_run = FirstRun::new(
        &ui,
        ctl.clone(),
        Box::new(rec.clone()),
        scene.language.map(str::to_owned),
    );
    let scroll = ref_clock(refs, scene.name, "scroll_y").unwrap_or(0.0) as f32;
    Montada {
        ui,
        ctl,
        acc,
        skins,
        detail,
        inst_content,
        bedrock,
        console,
        inst_settings,
        backups,
        worlds,
        shots,
        content,
        servers,
        join,
        settings,
        doctor,
        first_run,
        scroll,
        _create: create,
        _trash: trash_ctl,
    }
}

/// Leaves the scene still, as it is captured and measured.
pub fn asentar(ui: &MainWindow) {
    // Flutter's animated background stays still in the scene's mode.
    ui.set_animate_background(false);
    // Motion off, as with "reduce motion": what moves by itself (the Spinner, the
    // skeletons) is painted at its still frame instead of wherever the clock left it.
    // After the setup, which may apply preferences that turn it back on.
    ui.global::<Theme>().set_motion(false);
    // `PARIDAD_MACOS=1`: Shard's side of the native macOS frame (no window buttons of its
    // own, room for the traffic lights, which macOS draws). Not parity: no reference has it.
    if std::env::var_os("PARIDAD_MACOS").is_some() {
        ui.global::<Chrome>().set_native(true);
    }
    // Let the transitions (150–260 ms) finish before capturing.
    i_slint_backend_testing::testing_backend::mock_elapsed_time(1000);
    // Another turn: the landscapes are painted in a 0 ms Timer that is armed with the last
    // size (like the event loop before the frame).
    i_slint_backend_testing::testing_backend::mock_elapsed_time(0);
}

pub fn write_png(path: &Path, buf: &slint::SharedPixelBuffer<slint::Rgba8Pixel>) {
    let file = std::fs::File::create(path).expect("png");
    let mut enc = png::Encoder::new(std::io::BufWriter::new(file), buf.width(), buf.height());
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    enc.write_header()
        .unwrap()
        .write_image_data(buf.as_bytes())
        .unwrap();
}

/// Test backend with the real software renderer (not the one with fake metrics), simulated
/// time and no threads.
pub fn iniciar_plataforma() {
    slint::platform::set_platform(Box::new(i_slint_backend_testing::TestingBackend::new(
        i_slint_backend_testing::TestingBackendOptions {
            mock_time: true,
            threading: false,
            renderer_name: Some("software".into()),
        },
    )))
    .expect("plataforma");
}
