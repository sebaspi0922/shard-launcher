//! The states the parity scenes do not show: empty, loading, error, disabled, selected and
//! open menus of each screen, and the custom backgrounds. Each one starts from a scene and
//! changes the state globals, as the controllers would.

use crate::comun::{by_id, click, settle};
use crate::escenas::{Ctx, detail, parando, type_into};

use shard_ui::accounts::{Account, DeviceCode};
use shard_ui::instances::Phase;
use shard_ui::launch::Failure;
use shard_ui::*;
use slint::{Model, ModelRc, SharedString, VecModel};

/// A custom background: light or dark photo.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fondo {
    Claro,
    Oscuro,
}

/// The size of every parity scene.
pub const VENTANA: (f32, f32) = (1280.0, 800.0);

pub struct Estado {
    /// Scene it starts from.
    pub pantalla: &'static str,
    pub estado: &'static str,
    /// Custom background and its dimming.
    pub fondo: Option<(Fondo, f64)>,
    /// Size of the window.
    pub ventana: (f32, f32),
    pub poner: fn(&Ctx),
}

const fn est(pantalla: &'static str, estado: &'static str, poner: fn(&Ctx)) -> Estado {
    Estado {
        pantalla,
        estado,
        fondo: None,
        ventana: VENTANA,
        poner,
    }
}

/// The same in a narrow window, where the rail keeps only its icons.
const fn estrecha(pantalla: &'static str) -> Estado {
    Estado {
        pantalla,
        estado: "ventana estrecha",
        fondo: None,
        ventana: (960.0, 600.0),
        poner: |_| {},
    }
}

const fn foto(pantalla: &'static str, estado: &'static str, f: Fondo, dim: f64) -> Estado {
    Estado {
        pantalla,
        estado,
        fondo: Some((f, dim)),
        ventana: VENTANA,
        poner: |_| {},
    }
}

/// The same rows with a change in each one.
fn con<T: Clone + 'static>(m: ModelRc<T>, f: impl Fn(usize, &mut T)) -> ModelRc<T> {
    let v: Vec<T> = m
        .iter()
        .enumerate()
        .map(|(i, mut x)| {
            f(i, &mut x);
            x
        })
        .collect();
    ModelRc::new(VecModel::from(v))
}

fn nada<T: Clone + 'static>() -> ModelRc<T> {
    ModelRc::new(VecModel::from(Vec::new()))
}

fn lista<T: Clone + 'static>(v: Vec<T>) -> ModelRc<T> {
    ModelRc::new(VecModel::from(v))
}

const QUE: &str = "No se pudo conectar con el servidor";
const DETALLE: &str = "network: connection timed out after 30 s (api.example.net:443)";

fn que() -> SharedString {
    QUE.into()
}

fn detalle() -> SharedString {
    DETALLE.into()
}

fn primera_instancia(c: &Ctx) -> InstanceItem {
    c.ctl
        .instance_item("survival-amigos")
        .expect("instancia de ejemplo")
}

fn falla_el_inicio(c: &Ctx, kind: &str) {
    c.acc.login_failed(
        1,
        errors::Failure {
            kind: kind.into(),
            cause: None,
            message: QUE.into(),
            detail: DETALLE.into(),
        },
    );
}

fn se_cierra(c: &Ctx) {
    se_cierra_en(c, "survival-amigos");
}

fn se_cierra_en(c: &Ctx, id: &str) {
    c.ctl.set_failure(
        id,
        Failure::Crash {
            code: Some(1),
            crash_report: Some("crash-2026-12-21_20.17.00-client.txt".into()),
            signal: None,
        },
    );
}

/// Each recent of Inicio in another state: running, crashed and downloading.
fn recientes_con_todo(c: &Ctx) {
    c.ctl.set_phase("vanilla-puro", Phase::Running);
    c.ctl.set_failure(
        "create-aeronautica",
        Failure::Crash {
            code: Some(1),
            crash_report: None,
            signal: None,
        },
    );
    c.ctl.set_phase(
        "skyblock-tecnico",
        Phase::Downloading {
            done: 47,
            total: 100,
        },
    );
}

fn bedrock(c: &Ctx) {
    let st = c.ui.global::<InstanceState>();
    let mut it = st.get_item();
    it.edition = "bedrock".into();
    it.loader = "bedrock".into();
    st.set_item(it);
}

/// An action of the Doctor's plan: still to do, or done with that result.
fn accion(title: &str, done: Option<bool>) -> PlanItem {
    PlanItem {
        title: title.into(),
        description: "Descarga la versión que pide el mod".into(),
        error: "".into(),
        done: done.is_some(),
        ok: done == Some(true),
        result: if done.is_some() { QUE } else { "" }.into(),
    }
}

/// A plan of the Doctor already applied: one action went well and the other did not.
fn resultado_del_doctor(c: &Ctx) {
    let st = c.ui.global::<DoctorState>();
    st.set_plan(lista(vec![
        accion("Actualizar Fabric API", Some(true)),
        accion("Instalar Java 21", Some(false)),
    ]));
    st.set_can_undo(true);
    st.set_play_again(true);
}

/// The toast with that text of the app, which its timer would take away between styles.
fn aviso(c: &Ctx, clave: &str, error: bool) {
    let texto = i18n::text("es", clave)
        .replace("{name}", "Supervivencia con amigos")
        .replace("{reason}", "Microsoft did not answer");
    c.ui.set_toast_message(texto.into());
    c.ui.set_toast_error(error);
    c.ui.set_toast_shown(true);
}

/// The menu of the first server.
fn menu_de_servidor(c: &Ctx) {
    let st = c.ui.global::<ServersState>();
    let s = st.get_items().row_data(0).expect("servidor");
    st.set_menu_name(s.name);
    st.set_menu_x(700.0);
    st.set_menu_y(260.0);
    st.set_menu(s.id);
}

/// Prism and ATLauncher in the import of Instances, the first one ticked.
fn importar_otros(c: &Ctx) {
    let st = c.ui.global::<FirstRunState>();
    c.ui.set_route(Route::Instances);
    c.first_run.open_import();
    c.first_run.sources(Ok(shard_ui::first_run::Sources {
        others: shard_ui::fixtures::sample_others(),
        ..Default::default()
    }));
    st.invoke_other_toggled(0, true);
    c.first_run.other_plan(
        "/home/user/.local/share/PrismLauncher",
        Ok(shard_ui::fixtures::sample_prism_plan()),
    );
    settle();
}

pub const ESTADOS: &[Estado] = &[
    est("instances_grid_es", "importar", importar_otros),
    est("instances_grid_es", "importar, nada encontrado", |c| {
        c.first_run.open_import();
        c.first_run.sources(Ok(Default::default()));
        settle();
    }),
    // The rail with only its icons, and its tooltip.
    estrecha("home_es"),
    estrecha("instances_grid_es"),
    estrecha("instances_mixed_es"),
    estrecha("notices_both_es"),
    // Ajustes without its index.
    estrecha("settings_es"),
    estrecha("content_search_es"),
    estrecha("content_target_es"),
    estrecha("instances_noresults_es"),
    estrecha("skins_es"),
    estrecha("instance_content_es"),
    estrecha("instance_settings_es"),
    estrecha("instance_backups_es"),
    estrecha("instance_worlds_es"),
    estrecha("create_instance_es"),
    estrecha("server_dialog_en"),
    estrecha("join_mods_es"),
    // Custom background: the veil is all that separates the text from the photo.
    foto("home_es", "foto clara", Fondo::Claro, 0.45),
    foto("home_es", "foto oscura", Fondo::Oscuro, 0.45),
    foto("home_es", "foto clara sin atenuar", Fondo::Claro, 0.0),
    // The lists sit on the page itself, without a panel.
    Estado {
        poner: recientes_con_todo,
        ..foto(
            "home_es",
            "foto clara, recientes con todo",
            Fondo::Claro,
            0.45,
        )
    },
    foto("instances_grid_es", "foto clara", Fondo::Claro, 0.45),
    foto("instances_grid_es", "foto oscura", Fondo::Oscuro, 0.45),
    // The names of the columns sit on the page itself.
    foto("instances_list_en", "foto clara", Fondo::Claro, 0.45),
    // An empty state has no surface of its own either.
    foto("instances_empty_es", "foto clara", Fondo::Claro, 0.45),
    foto("instances_noresults_es", "foto clara", Fondo::Claro, 0.45),
    foto("settings_es", "foto clara", Fondo::Claro, 0.45),
    foto("settings_es", "foto oscura", Fondo::Oscuro, 0.45),
    foto("content_search_es", "foto clara", Fondo::Claro, 0.45),
    foto("content_target_es", "foto clara", Fondo::Claro, 0.45),
    foto("skins_es", "foto clara", Fondo::Claro, 0.45),
    Estado {
        poner: |c| c.ui.global::<SkinsState>().set_from_url(true),
        ..foto("skins_es", "foto clara, enlace", Fondo::Claro, 0.45)
    },
    foto("skins_offline_en", "foto clara", Fondo::Claro, 0.45),
    foto("instance_content_es", "foto clara", Fondo::Claro, 0.45),
    foto("instance_logs_es", "foto clara", Fondo::Claro, 0.45),
    foto("instance_settings_es", "foto clara", Fondo::Claro, 0.45),
    foto("instance_backups_es", "foto clara", Fondo::Claro, 0.45),
    foto("instance_worlds_es", "foto clara", Fondo::Claro, 0.45),
    foto("home_empty_en", "foto clara", Fondo::Claro, 0.45),
    foto("notices_both_es", "foto clara", Fondo::Claro, 0.45),
    foto("accounts_panel_es", "foto clara", Fondo::Claro, 0.45),
    Estado {
        poner: menu_de_servidor,
        ..foto("servers_es", "foto clara, menú", Fondo::Claro, 0.45)
    },
    Estado {
        poner: |c| click(&by_id(c.ui, "filter")[0]),
        ..foto("content_search_es", "foto clara, menú", Fondo::Claro, 0.45)
    },
    // Inicio.
    est("home_es", "cargando", |c| {
        c.ui.global::<HomeState>().set_state(LoadState::Loading)
    }),
    est("home_es", "error", |c| {
        let st = c.ui.global::<HomeState>();
        st.set_state(LoadState::Failed);
        st.set_error_message(que());
        st.set_error_detail(detalle());
    }),
    est("home_es", "preparando", |c| {
        c.ctl.set_phase("survival-amigos", Phase::Preparing)
    }),
    est("home_es", "en marcha", |c| {
        c.ctl.set_phase("survival-amigos", Phase::Running);
        c.ctl.set_phase("create-aeronautica", Phase::Running);
        // A recent and the instance of a server: their small buttons.
        c.ctl.set_phase("vanilla-puro", Phase::Running);
    }),
    est("home_es", "parando", |c| {
        for id in ["survival-amigos", "vanilla-puro"] {
            c.ctl.set_phase(id, Phase::Running);
            parando(c, id);
        }
    }),
    est("home_es", "botones pequeños ocupados y apagados", |c| {
        c.ctl.set_phase("vanilla-puro", Phase::Preparing);
        let mut s = shard_ui::fixtures::sample_servers();
        s[0].instance_id = None;
        c.ctl.set_servers(s);
    }),
    est("home_es", "descarga sin verificar", |c| {
        let st = c.ui.global::<HomeState>();
        let mut h = st.get_hero();
        h.launch.phase = LaunchPhase::Downloading;
        h.launch.progress = 0.4;
        h.launch.done = 400;
        h.launch.total = 1000;
        h.launch.notice = "Java se descargó sin suma de verificación".into();
        st.set_hero(h);
    }),
    est("home_es", "el juego se cerró", se_cierra),
    // The brightest art there is under the data line of the hero, with a long one that leaves the
    // veil of the left side, and behind the failure note and its technical text.
    est("home_es", "nieve en el héroe", |c| {
        let st = c.ui.global::<HomeState>();
        st.invoke_select("vanilla-puro".into());
        let mut h = st.get_hero();
        h.edition = "horizon".into();
        h.meta = "26.3 · nightly 2026-12-13".into();
        st.set_hero(h);
    }),
    est("home_es", "nieve en el héroe y un fallo", |c| {
        c.ui.global::<HomeState>()
            .invoke_select("vanilla-puro".into());
        c.ctl.set_failure(
            "vanilla-puro",
            Failure::Launch {
                kind: "java_required".into(),
                cause: None,
                message: "hace falta Java 21".into(),
            },
        );
    }),
    est(
        "home_es",
        "nieve en el héroe, un fallo y sus detalles",
        |c| {
            c.ui.global::<HomeState>()
                .invoke_select("vanilla-puro".into());
            se_cierra_en(c, "vanilla-puro");
            settle();
            click(&by_id(c.ui, "failure-details")[0]);
        },
    ),
    est("home_es", "nieve en el héroe, en marcha", |c| {
        c.ui.global::<HomeState>()
            .invoke_select("vanilla-puro".into());
        c.ctl.set_phase("vanilla-puro", Phase::Running);
    }),
    est("home_es", "nieve en el héroe, parando", |c| {
        c.ui.global::<HomeState>()
            .invoke_select("vanilla-puro".into());
        c.ctl.set_phase("vanilla-puro", Phase::Running);
        parando(c, "vanilla-puro");
    }),
    // With two notices docked the hero is so low that its name is level with the sun, and this
    // one goes right over it.
    Estado {
        ventana: (960.0, 600.0),
        ..est("notices_both_es", "nombre sobre el sol", |c| {
            let id = "vanilla-puro";
            let mut l = shard_ui::fixtures::sample_instances();
            let r = l.iter_mut().find(|r| r.id == id).unwrap();
            r.name = "Supervivencia con los amigos".into();
            c.ctl.set_instances(l);
            c.ui.global::<HomeState>().invoke_select(id.into());
        })
    },
    est("home_es", "sin servidores", |c| c.ctl.set_servers(vec![])),
    est("home_es", "sin cuenta", |c| c.ctl.set_account(None)),
    est("home_es", "recientes con todo", recientes_con_todo),
    est("home_empty_en", "sin servidores", |c| {
        c.ctl.set_servers(vec![])
    }),
    est("home_es", "elegir instancia", |c| {
        click(&by_id(c.ui, "hero-picker-btn")[0])
    }),
    // Instancias.
    est("instances_grid_es", "cargando", |c| {
        c.ui.global::<InstancesState>()
            .set_state(LoadState::Loading)
    }),
    est("instances_grid_es", "error", |c| {
        c.ctl.set_failed(QUE.into(), DETALLE.into())
    }),
    est("instances_grid_es", "fases", |c| {
        let st = c.ui.global::<InstancesState>();
        st.set_items(con(st.get_items(), |i, x| {
            x.launch.phase = [
                LaunchPhase::Downloading,
                LaunchPhase::Error,
                LaunchPhase::Starting,
            ][i % 3];
            x.launch.progress = 0.5;
            x.launch.done = 50;
            x.launch.total = 100;
        }));
    }),
    est("instances_list_en", "fases", |c| {
        let st = c.ui.global::<InstancesState>();
        st.set_items(con(st.get_items(), |i, x| {
            x.launch.phase = [
                LaunchPhase::Running,
                LaunchPhase::Downloading,
                LaunchPhase::Error,
            ][i % 3];
            x.launch.progress = 0.5;
            x.launch.done = 50;
            x.launch.total = 100;
        }));
    }),
    est("instances_grid_es", "parando", |c| {
        parando(c, "create-aeronautica")
    }),
    est("instances_list_en", "parando", |c| {
        c.ctl.set_phase("survival-amigos", Phase::Running);
        parando(c, "survival-amigos");
    }),
    // One of each edition, and the cover of «Vanilla puro» is snow.
    est("instances_mixed_es", "en marcha", |c| {
        for id in ["survival-amigos", "vanilla-puro", "skyblock-tecnico"] {
            c.ctl.set_phase(id, Phase::Running);
        }
    }),
    est("instances_mixed_es", "parando", |c| {
        for id in ["survival-amigos", "vanilla-puro", "skyblock-tecnico"] {
            c.ctl.set_phase(id, Phase::Running);
            parando(c, id);
        }
    }),
    est("instances_grid_es", "no se pudo parar", |c| {
        aviso(c, "stopFailed", true)
    }),
    est("instances_grid_es", "abierto fuera de Shard", |c| {
        aviso(c, "launchOutside", false)
    }),
    est("instances_grid_es", "aviso breve", |c| {
        c.ui.set_toast_message("Se copió la dirección".into());
        c.ui.set_toast_error(false);
        c.ui.set_toast_shown(true);
    }),
    est("instances_grid_es", "aviso breve de error", |c| {
        c.ui.set_toast_message(que());
        c.ui.set_toast_error(true);
        c.ui.set_toast_shown(true);
    }),
    est("instances_grid_es", "cerrar Shard", |c| {
        c.ui.set_close_dialog_open(true)
    }),
    est("update_banner_es", "instalando", |c| {
        let n = c.ui.global::<Notices>();
        n.set_update_phase(UpdatePhase::Installing);
        n.set_update_progress(0.4);
        n.set_update_line("Descargando y verificando…".into());
    }),
    est("update_banner_es", "lista", |c| {
        let n = c.ui.global::<Notices>();
        n.set_update_phase(UpdatePhase::Ready);
        n.set_update_line("Lista. Reinicia Shard para usar la nueva versión.".into());
    }),
    est("update_banner_es", "a mano", |c| {
        let n = c.ui.global::<Notices>();
        n.set_update_can_install(false);
        n.set_update_line("Descárgala e instálala a mano.".into());
    }),
    est("update_banner_es", "falló", |c| {
        let n = c.ui.global::<Notices>();
        n.set_update_phase(UpdatePhase::Failed);
        n.set_update_line(que());
    }),
    est("crash_banner_es", "sin instancia", |c| {
        c.ui.global::<Notices>().set_crash_has_instance(false)
    }),
    // Cuentas.
    est("accounts_panel_es", "cargando", |c| {
        c.ui.global::<AccountsState>().set_loading(true)
    }),
    est("accounts_panel_es", "sin acceso", |c| {
        let st = c.ui.global::<AccountsState>();
        st.set_items(con(st.get_items(), |i, x| x.unavailable = i > 0));
    }),
    est("accounts_panel_es", "quitar", |c| {
        let st = c.ui.global::<AccountsState>();
        st.set_remove_name("NadiaK".into());
        st.set_remove_id("a1".into());
    }),
    est("accounts_panel_es", "muchas cuentas", |c| {
        let accounts = (0..12).map(|i| Account {
            id: format!("c{i}"),
            name: match i {
                1 => "Una_cuenta_con_un_nombre_demasiado_largo".into(),
                _ => format!("Cuenta_{i:02}"),
            },
            microsoft: i % 2 == 0,
            unavailable: i == 1,
            skin_url: None,
            active: i == 0,
        });
        c.acc.set_accounts(Ok(accounts.collect()));
    }),
    est("ms_login_es", "caduca pronto", |c| {
        c.acc.login_code(
            1,
            DeviceCode {
                expires_in: 45,
                ..fixtures::sample_device_code()
            },
        )
    }),
    est("ms_login_es", "pidiendo código", |c| {
        // The countdown of the code would bring its phase back.
        falla_el_inicio(c, "network");
        c.ui.global::<AccountsState>()
            .set_login_phase(LoginPhase::Requesting);
    }),
    est("ms_login_es", "caducado", |c| {
        falla_el_inicio(c, "auth_device_code_expired")
    }),
    est("ms_login_es", "error", |c| falla_el_inicio(c, "network")),
    est("offline_account_en", "error", |c| {
        let st = c.ui.global::<AccountsState>();
        st.set_offline_error(que());
        st.set_offline_error_detail(detalle());
    }),
    est("offline_account_en", "guardando", |c| {
        type_into(c.ui, "field", "Steve");
        c.ui.global::<AccountsState>().set_offline_busy(true);
    }),
    // Skins.
    est("skins_es", "cargando", |c| {
        c.ui.global::<SkinsState>().set_state(LoadState::Loading)
    }),
    est("skins_es", "error", |c| {
        let st = c.ui.global::<SkinsState>();
        st.set_error_message(que());
        st.set_error_detail(detalle());
        st.set_state(LoadState::Failed);
    }),
    est("skins_es", "sin textura", |c| {
        let st = c.ui.global::<SkinsState>();
        st.set_has_texture(false);
        st.set_texture_loading(false);
    }),
    est("skins_es", "aplicando", |c| {
        let st = c.ui.global::<SkinsState>();
        st.set_file_name("mi-skin.png".into());
        st.set_preview(true);
        st.set_busy(true);
        st.set_cape_busy(true);
    }),
    est("skins_es", "archivo que no vale", |c| {
        let st = c.ui.global::<SkinsState>();
        st.set_file_name("foto.png".into());
        st.set_preview_error(true);
    }),
    est("skins_es", "desde un enlace", |c| {
        c.ui.global::<SkinsState>().set_from_url(true)
    }),
    est("skins_es", "lista para aplicar", |c| {
        let st = c.ui.global::<SkinsState>();
        st.set_file_name("mi-skin.png".into());
        st.set_preview(true);
        st.set_can_apply(true);
    }),
    est("skins_es", "restablecer", |c| {
        c.ui.global::<SkinsState>().set_reset_confirm(true)
    }),
    est("skins_es", "sin capas", |c| {
        let st = c.ui.global::<SkinsState>();
        st.set_capes(nada());
        st.set_capes_count(0);
    }),
    // Contenido.
    est("content_search_es", "cargando", |c| {
        let st = c.ui.global::<ContentState>();
        st.set_items(nada());
        st.set_loading(true);
    }),
    est("content_search_es", "error", |c| {
        let st = c.ui.global::<ContentState>();
        st.set_items(nada());
        st.set_has_error(true);
        st.set_error_message(que());
        st.set_error_detail(detalle());
    }),
    est("content_search_es", "sin resultados", |c| {
        let st = c.ui.global::<ContentState>();
        st.set_items(nada());
        st.set_total(0);
    }),
    est("content_search_es", "sin resultados con filtros", |c| {
        let st = c.ui.global::<ContentState>();
        st.set_items(nada());
        st.set_total(0);
        st.set_has_filters(true);
    }),
    est("content_target_es", "instalando", |c| {
        let st = c.ui.global::<ContentState>();
        st.set_items(con(st.get_items(), |i, x| {
            x.installed = i % 2 == 1;
            x.busy = i % 2 == 0;
        }));
    }),
    est("content_search_es", "modpacks", |c| {
        c.ui.global::<ContentState>().set_kind("modpack".into())
    }),
    est("content_target_es", "elegir destino", |c| {
        click(&by_id(c.ui, "target")[0])
    }),
    est("content_search_es", "menú abierto", |c| {
        click(&by_id(c.ui, "filter")[0])
    }),
    est("content_search_es", "Bedrock", |c| {
        let st = c.ui.global::<ContentState>();
        st.set_show_editions(true);
        st.set_edition_items(lista(vec![
            PillItem {
                value: "java".into(),
                label: "Java".into(),
                count: -1,
            },
            PillItem {
                value: "bedrock".into(),
                label: "Bedrock".into(),
                count: 3,
            },
        ]));
        st.set_edition("bedrock".into());
        st.set_needs_key(true);
    }),
    est("project_sheet_es", "cargando", |c| {
        c.ui.global::<ContentState>()
            .set_sheet_state(LoadState::Loading)
    }),
    est("project_sheet_es", "error", |c| {
        let st = c.ui.global::<ContentState>();
        st.set_sheet_error_message(que());
        st.set_sheet_error_detail(detalle());
        st.set_sheet_state(LoadState::Failed);
    }),
    est("project_sheet_es", "sin versiones", |c| {
        let st = c.ui.global::<ContentState>();
        st.set_sheet_versions(nada());
        st.set_sheet_count(0);
        st.set_sheet_empty_text("No hay versiones para esta instancia".into());
        st.set_sheet_can_latest(false);
    }),
    est("project_sheet_es", "filas apagadas", |c| {
        let st = c.ui.global::<ContentState>();
        st.set_sheet_latest_busy(true);
        st.set_sheet_versions(con(st.get_sheet_versions(), |i, x| {
            x.busy = i == 0;
            x.enabled = false;
            x.blocked = i == 1;
        }));
        st.set_sheet_blocked("El autor no deja descargarlo desde otras apps".into());
    }),
    est("project_sheet_es", "instalada, beta y al día", |c| {
        let st = c.ui.global::<ContentState>();
        st.set_sheet_versions(con(st.get_sheet_versions(), |i, x| {
            x.installed = i == 0;
            x.release = ["release", "beta", "alpha"][i % 3].into();
        }));
        st.set_sheet_primary("".into());
        st.set_sheet_up_to_date(true);
    }),
    est("project_sheet_es", "actualizar a", |c| {
        let st = c.ui.global::<ContentState>();
        st.set_sheet_versions(con(st.get_sheet_versions(), |i, x| x.installed = i == 1));
        st.set_sheet_primary("Actualizar a 0.6.14".into());
    }),
    est("project_sheet_es", "cambiar a, ocupado", |c| {
        let st = c.ui.global::<ContentState>();
        st.set_sheet_installed("Ya está instalado en otro mundo".into());
        st.set_sheet_primary("Cambiar a 0.6.14".into());
        st.set_sheet_can_latest(false);
        st.set_sheet_versions(con(st.get_sheet_versions(), |i, x| {
            x.installed = i == 1;
            x.enabled = false;
            x.busy = i == 0;
        }));
    }),
    est("modpack_installing_es", "formulario", |c| {
        c.ui.global::<ContentState>()
            .set_modpack_phase(ModpackPhase::Form)
    }),
    est("modpack_installing_es", "error", |c| {
        let st = c.ui.global::<ContentState>();
        st.set_modpack_phase(ModpackPhase::Form);
        st.set_modpack_has_error(true);
        st.set_modpack_error_message(que());
        st.set_modpack_error_detail(detalle());
    }),
    est("modpack_installing_es", "terminado", |c| {
        let st = c.ui.global::<ContentState>();
        st.set_modpack_instance(primera_instancia(c));
        st.set_modpack_instance_line("1.21.4 · Fabric".into());
        st.set_modpack_done_body("Ya puedes jugar.".into());
        st.set_modpack_warnings(lista(vec!["Falta un archivo opcional".into()]));
        st.set_modpack_phase(ModpackPhase::Done);
    }),
    estrecha("modpack_background_es"),
    foto("modpack_background_es", "foto clara", Fondo::Claro, 0.45),
    est("modpack_background_es", "preparando", |c| {
        c.content.set_modpack_progress(0, 0)
    }),
    est("modpack_background_es", "terminado con avisos", |c| {
        c.content.modpack_done(
            1,
            Ok(content::ModpackDone {
                instance: fixtures::sample_instances()[0].clone(),
                files_total: 212,
                files_downloaded: 210,
                warnings: vec![
                    lcore::notice::pack_file_no_hash("a.jar"),
                    lcore::notice::pack_file_no_hash("b.jar"),
                ],
            }),
        )
    }),
    est("modpack_background_es", "falló", |c| {
        c.content.modpack_done(
            1,
            Err(errors::Failure {
                kind: "network".into(),
                cause: None,
                message: QUE.into(),
                detail: DETALLE.into(),
            }),
        )
    }),
    // The title bar and the strip at once.
    est("modpack_background_es", "con una partida en marcha", |c| {
        c.ctl.set_phase("survival-amigos", Phase::Running)
    }),
    est("modpack_background_es", "con una partida parando", |c| {
        c.ctl.set_phase("survival-amigos", Phase::Running);
        parando(c, "survival-amigos");
    }),
    est("modpack_background_es", "cerrar Shard", |c| {
        c.ui.set_close_dialog_open(true)
    }),
    // Servidores.
    est("servers_es", "cargando", |c| {
        c.ui.global::<ServersState>().set_loaded(false)
    }),
    est("servers_es", "sin servidores", |c| {
        c.ctl.set_servers(vec![])
    }),
    est("servers_es", "sin respuesta", |c| {
        let st = c.ui.global::<ServersState>();
        st.set_pinging(true);
        st.set_items(con(st.get_items(), |i, x| {
            x.known = i != 0;
            x.online = false;
            x.motd = "".into();
            x.status = if i == 0 {
                "Consultando…"
            } else {
                "No responde"
            }
            .into();
            x.can_join = false;
            x.busy = i == 1;
        }));
    }),
    est("servers_es", "en juego y ocupado", |c| {
        let st = c.ui.global::<ServersState>();
        st.set_items(con(st.get_items(), |i, x| {
            x.running = i == 0;
            x.busy = i == 1;
            x.can_join = i == 2;
        }));
    }),
    est("servers_es", "menú", menu_de_servidor),
    est("servers_es", "quitar", |c| {
        let st = c.ui.global::<ServersState>();
        let s = st.get_items().row_data(0).expect("servidor");
        st.set_confirm_name(s.name);
        st.set_confirm_id(s.id);
    }),
    est("server_dialog_en", "lista abierta", |c| {
        click(&by_id(c.ui, "select")[0])
    }),
    est("server_dialog_en", "error", |c| {
        let st = c.ui.global::<ServersState>();
        st.set_dialog_error("Type an address".into());
        st.set_dialog_has_error(true);
        st.set_dialog_error_message(que());
        st.set_dialog_error_detail(detalle());
    }),
    est("server_dialog_en", "guardando", |c| {
        let st = c.ui.global::<ServersState>();
        st.set_dialog_address("play.example.net".into());
        st.set_dialog_name("Example".into());
        st.set_dialog_busy(true);
    }),
    est("join_mods_es", "error", |c| {
        let st = c.ui.global::<shard_ui::JoinState>();
        st.invoke_edited();
        st.set_error(que());
    }),
    est("join_mods_es", "preguntando al mundo", |c| {
        let st = c.ui.global::<shard_ui::JoinState>();
        st.invoke_edited();
        st.set_busy(true);
    }),
    // Detalle de instancia.
    est("instance_worlds_es", "cargando la instancia", |c| {
        let st = c.ui.global::<InstanceState>();
        st.set_found(false);
        st.set_loading(true);
    }),
    est("instance_worlds_es", "nieve en la cabecera", |c| {
        detail(c, "vanilla-puro", InstanceTab::Worlds)
    }),
    est(
        "instance_worlds_es",
        "nieve en la cabecera, en marcha",
        |c| {
            detail(c, "vanilla-puro", InstanceTab::Worlds);
            c.ctl.set_phase("vanilla-puro", Phase::Running);
        },
    ),
    est("instance_worlds_es", "nieve en la cabecera, parando", |c| {
        detail(c, "vanilla-puro", InstanceTab::Worlds);
        c.ctl.set_phase("vanilla-puro", Phase::Running);
        parando(c, "vanilla-puro");
    }),
    // The text ends nearer the light part of the veil.
    Estado {
        ventana: (960.0, 600.0),
        ..est(
            "instance_worlds_es",
            "nieve en la cabecera estrecha, en marcha",
            |c| {
                detail(c, "vanilla-puro", InstanceTab::Worlds);
                c.ctl.set_phase("vanilla-puro", Phase::Running);
            },
        )
    },
    est("instance_worlds_es", "no existe", |c| {
        let st = c.ui.global::<InstanceState>();
        st.set_found(false);
        st.set_loading(false);
    }),
    est("instance_worlds_es", "el juego se cerró", se_cierra),
    est("instance_worlds_es", "el juego se cerró, detalles", |c| {
        se_cierra(c);
        settle();
        click(&by_id(c.ui, "failure-details")[0]);
    }),
    est("instance_worlds_es", "el lanzamiento falló", |c| {
        c.ctl.set_failure(
            "survival-amigos",
            Failure::Launch {
                kind: "java_required".into(),
                cause: None,
                message: "hace falta Java 21: instálala con `lcore java install 21`".into(),
            },
        );
    }),
    est("instance_worlds_es", "borrar la instancia", |c| {
        c.ui.global::<InstanceState>().set_confirm_delete(true)
    }),
    est("instance_content_es", "cargando", |c| {
        c.ui.global::<InstContentState>()
            .set_load(LoadState::Loading)
    }),
    est("instance_content_es", "error", |c| {
        let st = c.ui.global::<InstContentState>();
        st.set_error(que());
        st.set_error_detail(detalle());
        st.set_load(LoadState::Failed);
    }),
    est("instance_content_es", "vacío", |c| {
        let st = c.ui.global::<InstContentState>();
        st.set_rows(nada());
        st.set_any(false);
    }),
    est("instance_content_es", "filtro vacío", |c| {
        c.ui.global::<InstContentState>().set_rows(nada())
    }),
    est("instance_content_es", "sin actualizaciones", |c| {
        let st = c.ui.global::<InstContentState>();
        st.set_updates_count(0);
        st.set_unknown_count(0);
        st.set_status("No se pudieron buscar actualizaciones".into());
    }),
    Estado {
        ventana: (960.0, 600.0),
        ..est("instance_content_es", "Horizon estrecha", |c| {
            let st = c.ui.global::<InstContentState>();
            st.set_horizon(true);
            st.set_filter("shader".into());
        })
    },
    est("instance_content_es", "filas desactivadas", |c| {
        let st = c.ui.global::<InstContentState>();
        st.set_updating_all(true);
        st.set_identifying(true);
        st.set_rows(con(st.get_rows(), |i, x| {
            x.enabled = i % 2 == 1;
            x.update = "2.1.0".into();
            x.updating = i < 2;
        }));
    }),
    est("instance_content_es", "origen desconocido", |c| {
        let st = c.ui.global::<InstContentState>();
        st.set_rows(con(st.get_rows(), |i, x| {
            x.unknown = true;
            x.has_icon = false;
            x.enabled = i != 1;
            x.kind = ["mod", "resourcepack", "shader"][i % 3].into();
        }));
    }),
    est("instance_content_es", "quitar", |c| {
        let st = c.ui.global::<InstContentState>();
        st.set_remove_name("Sodium".into());
        st.set_remove_key("sodium".into());
    }),
    est("instance_worlds_es", "cargando", |c| {
        let st = c.ui.global::<WorldsState>();
        st.set_items(nada());
        st.set_loading(true);
    }),
    est("instance_worlds_es", "error", |c| {
        let st = c.ui.global::<WorldsState>();
        st.set_items(nada());
        st.set_error(que());
        st.set_error_detail(detalle());
    }),
    est("instance_worlds_es", "vacío", |c| {
        c.ui.global::<WorldsState>().set_items(nada())
    }),
    est("instance_worlds_es", "con el juego abierto", |c| {
        let st = c.ui.global::<WorldsState>();
        st.set_running(true);
        st.set_datapacks(con(st.get_datapacks(), |i, x| x.enabled = i % 2 == 1));
    }),
    est("instance_worlds_es", "mundo dañado", |c| {
        let st = c.ui.global::<WorldsState>();
        st.set_items(con(st.get_items(), |_, x| {
            x.error = "level.dat no se puede leer".into()
        }));
        st.set_datapacks(nada());
    }),
    est("instance_worlds_es", "renombrar", |c| {
        c.ui.global::<WorldsState>().set_rename_open(true)
    }),
    est("instance_worlds_es", "borrar", |c| {
        c.ui.global::<WorldsState>().set_delete_open(true)
    }),
    est("instance_worlds_es", "amigos sin preparar", |c| {
        c.ui.global::<InstanceState>().set_tab(InstanceTab::Friends);
        c.ui.global::<FriendsState>().set_view(FriendsView::Setup);
    }),
    est("instance_worlds_es", "amigos no se puede", |c| {
        c.ui.global::<InstanceState>().set_tab(InstanceTab::Friends);
        let st = c.ui.global::<FriendsState>();
        st.set_version("1.12.2".into());
        st.set_view(FriendsView::Unsupported);
    }),
    est("instance_worlds_es", "amigos esperando", |c| {
        c.ui.global::<InstanceState>().set_tab(InstanceTab::Friends);
        c.ui.global::<FriendsState>().set_view(FriendsView::Waiting);
    }),
    est("instance_worlds_es", "amigos con enlace", |c| {
        c.ui.global::<InstanceState>().set_tab(InstanceTab::Friends);
        let st = c.ui.global::<FriendsState>();
        st.set_domain("brave-fox.eu.e4mc.link".into());
        st.set_view(FriendsView::Link);
    }),
    est("instance_screenshots_es", "cargando", |c| {
        let st = c.ui.global::<ScreenshotsState>();
        st.set_items(nada());
        st.set_loading(true);
    }),
    est("instance_screenshots_es", "vacío", |c| {
        c.ui.global::<ScreenshotsState>().set_items(nada())
    }),
    est("instance_screenshots_es", "error", |c| {
        let st = c.ui.global::<ScreenshotsState>();
        st.set_items(nada());
        st.set_error(que());
        st.set_error_detail(detalle());
    }),
    est("instance_screenshots_es", "visor", |c| {
        let st = c.ui.global::<ScreenshotsState>();
        st.set_viewer_image(st.get_items().row_data(0).expect("captura").image);
        st.set_viewer_open(true);
    }),
    est("instance_screenshots_es", "borrar", |c| {
        c.ui.global::<ScreenshotsState>().set_confirm_delete(true)
    }),
    est("instance_backups_es", "cargando", |c| {
        let st = c.ui.global::<BackupsState>();
        st.set_items(nada());
        st.set_loading(true);
    }),
    est("instance_backups_es", "error", |c| {
        let st = c.ui.global::<BackupsState>();
        st.set_items(nada());
        st.set_error(que());
        st.set_error_detail(detalle());
    }),
    est("instance_backups_es", "vacío", |c| {
        c.ui.global::<BackupsState>().set_items(nada())
    }),
    est(
        "instance_backups_es",
        "automáticas apagadas y bloqueado",
        |c| {
            let st = c.ui.global::<BackupsState>();
            st.set_settings_ready(true);
            st.set_auto(false);
            st.set_locked(true);
        },
    ),
    est("instance_backups_es", "automáticas encendidas", |c| {
        let st = c.ui.global::<BackupsState>();
        st.set_settings_ready(true);
        st.set_auto(true);
    }),
    est("instance_backups_es", "crear", |c| {
        c.ui.global::<BackupsState>().set_create_open(true)
    }),
    est("instance_backups_es", "creando", |c| {
        let st = c.ui.global::<BackupsState>();
        st.set_create_busy(true);
        st.set_progress(0.4);
        st.set_progress_text("412 de 1.030 archivos".into());
        st.set_create_open(true);
    }),
    est("instance_backups_es", "error al crear", |c| {
        let st = c.ui.global::<BackupsState>();
        st.set_create_error(que());
        st.set_create_error_detail(detalle());
        st.set_create_open(true);
    }),
    est("backup_restore_es", "restaurando", |c| {
        let st = c.ui.global::<BackupsState>();
        st.set_restore_step(1);
        st.set_progress(0.4);
        st.set_progress_text("412 de 1.030 archivos".into());
    }),
    est("backup_restore_es", "sin copia antes", |c| {
        c.ui.global::<BackupsState>().set_restore_safety(false)
    }),
    est("backup_restore_es", "solo los mundos", |c| {
        c.ui.global::<BackupsState>().set_restore_worlds(true)
    }),
    est("backup_restore_es", "restaurando sin copia antes", |c| {
        let st = c.ui.global::<BackupsState>();
        st.set_restore_safety(false);
        st.set_restore_step(1);
    }),
    est("backup_restore_es", "error", |c| {
        let st = c.ui.global::<BackupsState>();
        st.set_restore_error(que());
        st.set_restore_error_detail(detalle());
    }),
    est("instance_backups_es", "menú", |c| {
        let st = c.ui.global::<BackupsState>();
        st.set_menu_item(st.get_items().row_data(0).expect("copia"));
        st.set_menu_x(1000.0);
        st.set_menu_y(300.0);
        st.set_menu_open(true);
    }),
    est("instance_backups_es", "renombrar", |c| {
        let st = c.ui.global::<BackupsState>();
        st.set_menu_item(st.get_items().row_data(0).expect("copia"));
        st.set_rename_open(true);
    }),
    est("instance_logs_es", "vacío", |c| {
        let st = c.ui.global::<ConsoleState>();
        st.set_rows(nada());
        st.set_total(0);
        st.set_shown(0);
    }),
    est("instance_logs_es", "abierta fuera de esta sesión", |c| {
        c.ctl.set_phase("survival-amigos", Phase::Idle);
        c.ctl.sync_external_games(&["survival-amigos".into()]);
        let st = c.ui.global::<ConsoleState>();
        st.set_rows(nada());
        st.set_total(0);
        st.set_shown(0);
    }),
    est("instance_logs_es", "nada coincide", |c| {
        let st = c.ui.global::<ConsoleState>();
        st.set_rows(nada());
        st.set_shown(0);
        st.set_query("zzz".into());
    }),
    est("instance_logs_es", "niveles ocultos", |c| {
        let st = c.ui.global::<ConsoleState>();
        st.set_hidden(lista(vec![true, true, true, false]));
        st.set_follow(false);
    }),
    est("instance_settings_es", "valores propios", |c| {
        let st = c.ui.global::<InstSettingsState>();
        st.set_custom_memory(true);
        st.set_memory_mb(st.get_total_mb());
        st.set_custom_jvm(true);
        st.set_jvm("-XX:+UseZGC -Xss4m".into());
        st.set_dirty(true);
    }),
    est("instance_settings_es", "valores globales", |c| {
        let st = c.ui.global::<InstSettingsState>();
        st.set_custom_memory(false);
        st.set_custom_jvm(false);
    }),
    est("instance_settings_es", "guardando", |c| {
        let st = c.ui.global::<InstSettingsState>();
        st.set_dirty(true);
        st.set_saving(true);
    }),
    est("instance_settings_es", "error", |c| {
        let st = c.ui.global::<InstSettingsState>();
        st.set_dirty(true);
        st.set_error(que());
        st.set_error_detail(detalle());
    }),
    est("instance_bedrock_xbox_es", "iniciando sesión", |c| {
        c.ui.global::<InstanceState>().set_xbox_signing_in(true)
    }),
    est("instance_bedrock_xbox_es", "con un fallo encima", se_cierra),
    est("instance_bedrock_xbox_es", "sesión iniciada", |c| {
        c.ui.global::<InstanceState>().set_xbox_signed_out(false);
        aviso(c, "bedrockXboxSignedIn", false);
    }),
    est("instance_bedrock_xbox_es", "no se pudo iniciar", |c| {
        aviso(c, "bedrockXboxSignInFailed", true)
    }),
    est("instances_grid_es", "aviso de Xbox al jugar", |c| {
        aviso(c, "bedrockXboxSignedOutLaunched", false)
    }),
    est("instance_content_es", "contenido de Bedrock", |c| {
        bedrock(c);
        let st = c.ui.global::<BedrockContentState>();
        st.set_engine_title("Los mundos los guarda el juego".into());
        st.set_engine_body("Cierra Minecraft antes de cambiar algo.".into());
        st.set_load(LoadState::Ready);
        st.set_any(true);
        st.set_rows(lista(vec![
            BedrockRow {
                file: "a".into(),
                kind: "behavior".into(),
                name: "Más animales".into(),
                details: "Pack de comportamiento · 1.2.0 · Activo en Isla".into(),
                removable: true,
                activable: true,
            },
            BedrockRow {
                file: "b".into(),
                kind: "resource".into(),
                name: "Texturas suaves".into(),
                details: "Pack de recursos · Marketplace".into(),
                removable: false,
                activable: false,
            },
        ]));
    }),
    est("instance_bedrock_content_es", "filtro vacío", |c| {
        c.ui.global::<BedrockContentState>().set_rows(nada())
    }),
    est("instance_content_es", "Bedrock vacío", |c| {
        bedrock(c);
        let st = c.ui.global::<BedrockContentState>();
        st.set_load(LoadState::Ready);
        st.set_any(false);
        st.set_rows(nada());
    }),
    // Nueva instancia y cambiar versión.
    est("create_instance_es", "cargando", |c| {
        let st = c.ui.global::<CreateInstanceState>();
        let mut p = st.get_picker();
        p.rows = nada();
        p.loading = true;
        p.lv_state = 1;
        st.set_picker(p);
        st.set_can_create(false);
    }),
    est("create_instance_es", "errores", |c| {
        let st = c.ui.global::<CreateInstanceState>();
        let mut p = st.get_picker();
        p.rows = nada();
        p.error = que();
        p.error_detail = detalle();
        p.lv_state = 4;
        p.lv_error = que();
        p.lv_error_detail = detalle();
        st.set_picker(p);
        st.set_name_error("Ponle un nombre.".into());
    }),
    est("create_instance_es", "creando", |c| {
        let st = c.ui.global::<CreateInstanceState>();
        st.set_name("Mi mundo".into());
        st.set_busy(true);
    }),
    est("create_instance_es", "nombre largo", |c| {
        c.ui.global::<CreateInstanceState>()
            .set_name("Aeronáutica ".repeat(10).into())
    }),
    est("create_instance_es", "falló al crear", |c| {
        let st = c.ui.global::<CreateInstanceState>();
        st.set_name("Mi mundo".into());
        st.set_error(que());
        st.set_error_detail(detalle());
    }),
    est("create_instance_es", "sin compilaciones", |c| {
        let st = c.ui.global::<CreateInstanceState>();
        let mut p = st.get_picker();
        p.lv_state = 3;
        p.lv_empty = "No hay Fabric para esta versión".into();
        p.snapshots = true;
        st.set_picker(p);
    }),
    est("create_instance_es", "elegir edición", |c| {
        let st = c.ui.global::<CreateInstanceState>();
        let e = |id: &str, name: &str, status: &str| EditionInfo {
            id: id.into(),
            name: name.into(),
            line: "Mundos y mods de siempre".into(),
            status: status.into(),
            art: "".into(),
        };
        st.set_editions(lista(vec![
            e("java", "Java", ""),
            e("bedrock", "Bedrock", "Necesita un motor"),
            e("horizon", "Horizon", "Experimental"),
        ]));
        st.set_picking(true);
    }),
    est("create_instance_es", "motores de Bedrock", |c| {
        let st = c.ui.global::<CreateInstanceState>();
        st.set_edition("bedrock".into());
        st.set_edition_name("Bedrock".into());
        st.set_bedrock(true);
        let mut p = st.get_picker();
        p.engines_state = 1;
        p.engine = "bol".into();
        let m = |id: &str, available: bool, action: &str, warning: &str| EngineRow {
            id: id.into(),
            name: id.into(),
            status: if available {
                "Instalado"
            } else {
                "No está instalado"
            }
            .into(),
            available,
            selectable: available,
            action: action.into(),
            warning: warning.into(),
        };
        p.engines = lista(vec![
            m("bol", true, "", ""),
            m("mcpelauncher", false, "Instalar", ""),
            m("waydroid", false, "", "No verificado"),
        ]);
        st.set_picker(p);
    }),
    est("change_version_es", "sin nada que avisar", |c| {
        let st = c.ui.global::<ChangeVersionState>();
        st.set_downgrade(false);
        st.set_mods_at_risk(false);
    }),
    est("change_version_es", "nada que cambiar", |c| {
        let st = c.ui.global::<ChangeVersionState>();
        st.set_downgrade(false);
        st.set_mods_at_risk(false);
        st.set_changed(false);
        st.set_can_apply(false);
    }),
    est("change_version_es", "cambiando", |c| {
        let st = c.ui.global::<ChangeVersionState>();
        st.set_busy(true);
    }),
    est("change_version_es", "cambiando sin copia", |c| {
        let st = c.ui.global::<ChangeVersionState>();
        st.set_backup(false);
        st.set_busy(true);
    }),
    est("change_version_es", "error", |c| {
        let st = c.ui.global::<ChangeVersionState>();
        st.set_error(que());
        st.set_error_detail(detalle());
        st.set_backup(false);
    }),
    est("change_version_es", "going up with mods", |c| {
        let st = c.ui.global::<ChangeVersionState>();
        st.set_downgrade(false);
        st.set_mods_at_risk(false);
        st.set_mods_left_behind(true);
    }),
    est("upgrade_offer_es", "only its mods are old", |c| {
        c.ui.global::<InstanceState>().set_upgrade_same_mc(true);
    }),
    est("upgrade_ready_es", "planning", |c| {
        let st = c.ui.global::<UpgradeState>();
        st.set_phase(UpgradePhase::Planning);
    }),
    est("upgrade_ready_es", "without a plan", |c| {
        let st = c.ui.global::<UpgradeState>();
        st.set_error(que());
        st.set_error_detail(detalle());
        st.set_phase(UpgradePhase::Failed);
    }),
    est("upgrade_ready_es", "not applied", |c| {
        let st = c.ui.global::<UpgradeState>();
        st.set_error(que());
        st.set_error_detail(detalle());
    }),
    est("upgrade_ready_es", "nothing to do", |c| {
        c.ui.global::<UpgradeState>().set_nothing(true);
    }),
    est("upgrade_working_es", "cancelling", |c| {
        c.ui.global::<UpgradeState>().set_cancelling(true);
    }),
    // Papelera.
    est("trash_en", "cargando", |c| {
        c.ui.global::<TrashState>().set_state(0)
    }),
    est("trash_en", "vacía", |c| {
        let st = c.ui.global::<TrashState>();
        st.set_items(nada());
        st.set_state(1);
    }),
    est("trash_en", "error", |c| {
        let st = c.ui.global::<TrashState>();
        st.set_error(que());
        st.set_error_detail(detalle());
        st.set_state(3);
    }),
    est("trash_en", "recuperando", |c| {
        let st = c.ui.global::<TrashState>();
        st.set_busy(true);
        st.set_items(con(st.get_items(), |i, x| x.busy = i == 0));
    }),
    est("trash_en", "vaciar", |c| {
        let st = c.ui.global::<TrashState>();
        st.set_confirm_count(3);
        st.set_confirm_open(true);
    }),
    est("trash_en", "muchas", |c| {
        let st = c.ui.global::<TrashState>();
        let row = st.get_items().row_data(0).unwrap();
        st.set_items(lista(vec![row; 8]));
    }),
    est("trash_en", "borrar Bedrock", |c| {
        let st = c.ui.global::<TrashState>();
        st.set_confirm_name("Survival con amigos".into());
        st.set_confirm_bedrock(2);
        st.set_confirm_open(true);
    }),
    // Doctor.
    est("doctor_es", "analizando", |c| {
        c.ui.global::<DoctorState>().set_state(LoadState::Loading)
    }),
    est("doctor_es", "error", |c| {
        let st = c.ui.global::<DoctorState>();
        st.set_error_message(que());
        st.set_error_detail(detalle());
        st.set_state(LoadState::Failed);
    }),
    est("doctor_es", "todo bien", |c| {
        let st = c.ui.global::<DoctorState>();
        st.set_diagnoses(nada());
        st.set_critical(0);
        st.set_warnings(0);
        st.set_notes(0);
    }),
    est("doctor_es", "aplicando", |c| {
        let st = c.ui.global::<DoctorState>();
        st.set_applying(true);
        st.set_diagnoses(con(st.get_diagnoses(), |i, x| x.applying = i == 0));
    }),
    est("doctor_es", "plan", |c| {
        let st = c.ui.global::<DoctorState>();
        let blocked = PlanItem {
            error: QUE.into(),
            ..accion("Instalar Java 21", None)
        };
        st.set_plan(lista(vec![
            accion("Actualizar Fabric API", None),
            blocked,
            accion("Quitar un mod duplicado", None),
        ]));
        st.set_plan_runnable(2);
        st.set_plan_offline(true);
        st.set_auto_stage(2);
    }),
    est("doctor_es", "resultado", |c| {
        resultado_del_doctor(c);
        c.ui.global::<DoctorState>().set_auto_stage(4);
    }),
    est("doctor_es", "comprobando", |c| {
        resultado_del_doctor(c);
        let st = c.ui.global::<DoctorState>();
        st.set_rechecking(true);
        st.set_applying(true);
        st.set_auto_stage(4);
    }),
    est("doctor_es", "deshaciendo", |c| {
        resultado_del_doctor(c);
        let st = c.ui.global::<DoctorState>();
        st.set_undoing(true);
        st.set_applying(true);
        st.set_auto_stage(3);
    }),
    est("doctor_es", "sin Bedrock", |c| {
        c.ui.global::<DoctorState>().set_unsupported(true)
    }),
    est("doctor_es", "solo informe", |c| {
        c.ui.global::<DoctorState>().set_crash_excerpt("".into())
    }),
    Estado {
        ventana: (960.0, 600.0),
        ..est("doctor_es", "ventana estrecha", |c| {
            let st = c.ui.global::<DoctorState>();
            let long = "un-mod-con-un-nombre-muy-largo-que-no-cabe-1.21.4+fabric.jar ";
            st.set_diagnoses(con(st.get_diagnoses(), |_, x| {
                x.title = format!("{} {}", x.title, long.repeat(2)).into();
                x.detail = long.repeat(4).into();
                x.fix = format!("Desactivar el mod {}", long.repeat(3)).into();
            }));
        })
    },
    // Primer arranque.
    est("first_run_import_es", "buscando", |c| {
        c.ui.global::<FirstRunState>()
            .set_sources_state(LoadState::Loading)
    }),
    est("first_run_import_es", "error", |c| {
        let st = c.ui.global::<FirstRunState>();
        st.set_roxy_plan_error(que());
        st.set_roxy_plan_state(LoadState::Failed);
        st.set_minecraft_plan_error(que());
        st.set_minecraft_plan_state(LoadState::Failed);
    }),
    est("first_run_import_es", "importando", |c| {
        let st = c.ui.global::<FirstRunState>();
        st.set_import_phase(1);
        st.set_roxy_status(1);
        st.set_import_done(40);
        st.set_import_total(100);
    }),
    est("first_run_import_es", "importando solo uno", |c| {
        let st = c.ui.global::<FirstRunState>();
        st.set_minecraft_selected(false);
        st.set_import_phase(1);
        st.set_roxy_status(1);
        st.set_import_done(40);
        st.set_import_total(100);
    }),
    est("first_run_import_es", "falló al importar", |c| {
        let st = c.ui.global::<FirstRunState>();
        st.set_import_phase(2);
        st.set_import_count(3);
        st.set_import_error(que());
        st.set_import_error_detail(detalle());
        st.set_roxy_status(2);
        st.set_minecraft_status(3);
    }),
    est("first_run_import_es", "importado", |c| {
        let st = c.ui.global::<FirstRunState>();
        st.set_import_phase(2);
        st.set_import_count(4);
        st.set_roxy_status(2);
        st.set_minecraft_status(2);
    }),
    est("first_run_import_es", "muchas instancias", |c| {
        let mut plan = fixtures::sample_roxy_plan();
        plan.instances = plan.instances.into_iter().cycle().take(40).collect();
        c.first_run.roxy_plan(Ok(plan));
    }),
    Estado {
        ventana: (960.0, 600.0),
        ..est(
            "first_run_import_es",
            "otros launchers, ventana mínima",
            |c| {
                c.first_run.sources(Ok(shard_ui::first_run::Sources {
                    others: fixtures::sample_others(),
                    ..fixtures::sample_sources()
                }));
                let st = c.ui.global::<FirstRunState>();
                st.set_roxy_selected(false);
                st.set_minecraft_selected(false);
                st.invoke_other_toggled(0, true);
                c.first_run.other_plan(
                    "/home/user/.local/share/PrismLauncher",
                    Ok(fixtures::sample_prism_plan()),
                );
            },
        )
    },
    est("first_run_import_es", "avisos, y uno falló", |c| {
        let mut plan = fixtures::sample_roxy_plan();
        let notice = |i| lcore::notice::unreadable_skipped(format!("/r/{i}"));
        plan.instances[0].skipped = Some(notice(1));
        plan.warnings = (1..=25).map(notice).collect();
        plan.unread = true;
        c.first_run.roxy_plan(Ok(plan));
        let st = c.ui.global::<FirstRunState>();
        st.set_import_phase(2);
        st.set_import_error(que());
        st.set_import_error_detail(detalle());
        st.set_roxy_status(3);
    }),
    est("first_run_account_empty_es", "no se pudo entrar", |c| {
        let st = c.ui.global::<AccountsState>();
        st.invoke_add_microsoft();
        falla_el_inicio(c, "network");
        st.invoke_login_cancel();
    }),
    est("first_run_done_es", "sin nada", |c| {
        c.ctl.set_instances(vec![]);
        c.acc.set_accounts(Ok(vec![]));
    }),
    estrecha("first_run_welcome_es"),
    estrecha("first_run_import_es"),
    estrecha("first_run_account_en"),
    // Ajustes.
    est("settings_es", "cargando", |c| {
        c.ui.global::<SettingsState>().set_state(LoadState::Loading)
    }),
    est("settings_es", "error", |c| {
        let st = c.ui.global::<SettingsState>();
        st.set_error_message(que());
        st.set_error_detail(detalle());
        st.set_state(LoadState::Failed);
    }),
    est("settings_appearance_es", "modo rendimiento", |c| {
        let st = c.ui.global::<SettingsState>();
        st.set_performance(true);
        st.set_tunable(true);
    }),
    est("settings_appearance_es", "con imagen propia", |c| {
        let st = c.ui.global::<SettingsState>();
        st.set_has_image(true);
        st.set_uses_image(true);
        st.set_tunable(true);
        st.set_accent_mode(2);
        st.set_preset(1);
    }),
    est("settings_appearance_es", "acento guardado", |c| {
        let st = c.ui.global::<SettingsState>();
        let mut presets: Vec<_> = st.get_presets().iter().collect();
        presets.push(slint::Color::from_argb_encoded(0xFF9B7BFF));
        st.set_presets(lista(presets));
        st.set_accent_mode(2);
        st.set_preset(2);
    }),
    est("settings_java_es", "instalando Java", |c| {
        let st = c.ui.global::<SettingsState>();
        st.set_java_installing(true);
        st.set_installs(con(st.get_installs(), |i, x| {
            x.installed = i == 1;
            x.installing = i == 0;
            x.fraction = 0.4;
        }));
    }),
    est("settings_java_es", "buscando Java", |c| {
        c.ui.global::<SettingsState>()
            .set_java_state(LoadState::Loading)
    }),
    est("settings_java_es", "error de Java", |c| {
        let st = c.ui.global::<SettingsState>();
        st.set_java_error(que());
        st.set_java_error_detail(detalle());
        st.set_java_state(LoadState::Failed);
    }),
    est("settings_integrations_es", "sin clave", |c| {
        c.ui.global::<CurseforgeKey>().set_has_key(false)
    }),
    est("settings_integrations_es", "poner la clave", |c| {
        c.ui.global::<CurseforgeKey>().set_dialog_open(true)
    }),
    est("settings_update_en", "buscando", |c| {
        c.ui.global::<SettingsState>().set_update_checking(true)
    }),
    est("settings_update_en", "instalando", |c| {
        let nt = c.ui.global::<Notices>();
        nt.set_update_phase(UpdatePhase::Installing);
        nt.set_update_progress(0.4);
    }),
    est("settings_update_en", "falló", |c| {
        let nt = c.ui.global::<Notices>();
        nt.set_update_phase(UpdatePhase::Failed);
        nt.set_update_can_install(true);
        nt.set_update_status(que());
    }),
];
