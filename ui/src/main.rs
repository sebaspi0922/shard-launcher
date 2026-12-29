//! Shard (Slint UI).
//!
//!   shard-ui [--data-dir DIR] [--background]
//!   shard-ui --seed DIR        writes the sample instances and exits
//!
//! Renderer: software by default. On the RTX 4070 at 144 Hz it scrolls without dropping
//! frames and paints a new page in ~8 ms, against ~50 ms for femtovg (docs/renderers.md,
//! D9). `SLINT_BACKEND=winit-femtovg` uses OpenGL. `SHARD_TIMING=1` prints
//! `SHARD_FIRST_FRAME` (stdout, for `tools/medir.sh`) and the `SHARD_T` stamps per phase
//! (stderr, `timing.rs`).

// Without a console: otherwise Windows opens one with the app, and closing it ends Shard.
#![windows_subsystem = "windows"]

use std::path::PathBuf;
use std::time::Instant;

use lcore::{Core, Options};
use shard_ui::accounts::Accounts;
use shard_ui::accounts_backend::{CoreAccounts, CoreSkins};
use shard_ui::backend::{self, Backend, CoreActions};
use shard_ui::content::Content;
use shard_ui::content_backend::CoreContent;
use shard_ui::controller::Controller;
use shard_ui::curseforge::{CoreKeys, Keys, NoKeys};
use shard_ui::servers::{CoreServers, Servers};
use shard_ui::settings::Settings;
use shard_ui::settings_backend::CoreSettings;
use shard_ui::skins::Skins;
use shard_ui::stamp;
use shard_ui::window::Shell;
use shard_ui::{MainWindow, i18n, prefs};
use slint::ComponentHandle;

struct Args {
    data_dir: Option<PathBuf>,
    seed: Option<PathBuf>,
    background: bool,
}

fn parse_args() -> Result<Args, String> {
    let mut out = Args {
        // Without it, the core reads `SHARD_DATA_DIR`.
        data_dir: None,
        seed: None,
        background: false,
    };
    let mut it = std::env::args().skip(1);
    while let Some(a) = it.next() {
        match a.as_str() {
            "--data-dir" => {
                out.data_dir = Some(it.next().ok_or("--data-dir needs a folder")?.into())
            }
            "--seed" => out.seed = Some(it.next().ok_or("--seed needs a folder")?.into()),
            "--background" => out.background = true,
            o => return Err(format!("unknown argument: {o}")),
        }
    }
    Ok(out)
}

/// Window name for the compositor (app_id on Wayland, WM_CLASS on X11): the one from the
/// `.desktop` file (`dev.shard.Shard`), so the window gets its icon and groups with the
/// taskbar launcher. Without this winit sets no app_id and on X11 the class is
/// "shard-ui".
///
/// On macOS the window keeps the native frame (see `Chrome` in theme.slint) with a
/// transparent, untitled title bar and the content under it: the traffic lights float over
/// Shard's own top strip, and the green button and Ctrl+Cmd+F give fullscreen in its own
/// Space.
fn app_id(
    attrs: slint::winit_030::winit::window::WindowAttributes,
) -> slint::winit_030::winit::window::WindowAttributes {
    #[cfg(target_os = "linux")]
    {
        use shard_ui::window::APP_ID;
        use slint::winit_030::winit::platform::{
            wayland::WindowAttributesExtWayland, x11::WindowAttributesExtX11,
        };
        let attrs = WindowAttributesExtWayland::with_name(attrs, APP_ID, "");
        WindowAttributesExtX11::with_name(attrs, APP_ID, APP_ID)
    }
    #[cfg(target_os = "macos")]
    {
        use slint::winit_030::winit::platform::macos::WindowAttributesExtMacOS;
        // Dark like Shard: in fullscreen the system draws the title bar again when the pointer
        // goes up, and on a light Mac it came down white.
        attrs
            .with_theme(Some(slint::winit_030::winit::window::Theme::Dark))
            .with_titlebar_transparent(true)
            .with_fullsize_content_view(true)
            .with_title_hidden(true)
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    attrs
}

/// The event loop or the window could not be created. On Linux, the known winit errors
/// (no session, missing libraries) exit with the message from `libs_linux`; the rest, as
/// they are. `nucleo` waits for the core to finish opening (it runs on another thread):
/// exiting earlier could cut `reconcile` between adding the play time and marking the game
/// as closed.
fn sin_ventana(error: &str, nucleo: impl FnOnce()) -> ! {
    eprintln!("no se pudo iniciar la ventana: {error}");
    nucleo();
    shard_ui::crash_log::record("the window could not open", error);
    #[cfg(target_os = "linux")]
    if let Some(d) = shard_ui::libs_linux::diagnosticar_error(error, shard_ui::libs_linux::sonda) {
        shard_ui::libs_linux::avisar_y_salir(&d)
    }
    std::process::exit(1)
}

fn main() {
    // Hidden mode the core starts: `Core::start_hosted_server` relaunches the current
    // executable as the hosted server's supervisor, with no window.
    let mut argv = std::env::args_os().skip(1);
    if argv
        .next()
        .is_some_and(|a| a == lcore::hosting::HOST_RUN_ARG)
    {
        let code = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_or(1, |rt| {
                rt.block_on(lcore::hosting::run_host_supervisor(argv))
            });
        std::process::exit(code);
    }
    // Before creating threads: malloc arenas that already exist are not undone.
    shard_ui::arenas::limitar();
    let started = shard_ui::timing::init();
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_env("SHARD_LOG")
                .unwrap_or_else(|_| "warn".into())
                // Its debug lines have the address, and that of a world in 3D has its key.
                .add_directive("webbrowser=warn".parse().expect("valid directive")),
        )
        .init();
    stamp!("tracing");
    let args = parse_args().unwrap_or_else(|e| {
        eprintln!("{e}");
        std::process::exit(2)
    });
    if let Some(root) = args
        .data_dir
        .clone()
        .or_else(|| lcore::paths::Paths::default_root().ok())
    {
        shard_ui::crash_log::install(lcore::paths::Paths::new(root).logs_dir());
    }
    stamp!("args");
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .expect("tokio");
    // Where it goes before the event loop, for `Shell::on_end`. Declared here so that it is still
    // the last thing to drop.
    #[cfg(target_os = "macos")]
    let running = std::rc::Rc::new(std::cell::RefCell::new(None));
    stamp!("runtime");

    if let Some(dir) = args.seed {
        let r = rt.block_on(async {
            let core = Core::open(Options {
                data_dir: Some(dir.clone()),
                offline: true,
                ..Default::default()
            })
            .await?;
            shard_ui::fixtures::seed(&core).await
        });
        match r {
            Ok(()) => println!("sembrado en {}", dir.display()),
            Err(e) => {
                eprintln!("no se pudo sembrar: {e}");
                std::process::exit(1)
            }
        }
        return;
    }

    // Opening the core means reading a few local JSON files, and the graphics backend takes
    // about as long to connect to the session: they run at the same time, on a runtime
    // thread, and are joined right before the language and the settings are needed.
    let data_dir = args.data_dir;
    let mut abrir = rt.spawn(async move {
        let core = Core::open(Options {
            data_dir,
            ..Default::default()
        })
        .await;
        stamp!("core_open");
        match core {
            Ok(core) => {
                if let Err(e) = core.reconcile_sessions().await {
                    tracing::warn!(error = %e, "no se pudieron revisar las partidas");
                }
                stamp!("reconcile");
                let settings = core.settings().await;
                (Ok(core), settings)
            }
            Err(e) => (Err(e), Default::default()),
        }
    });

    let mut selector = slint::BackendSelector::new().with_winit_window_attributes_hook(app_id);
    if std::env::var_os("SLINT_BACKEND").is_none() {
        selector = selector
            .backend_name("winit".into())
            .renderer_name("software".into());
    }
    // Without a graphical session or without the libraries that winit opens with dlopen:
    // a message with the package to install instead of the generic winit error.
    #[cfg(target_os = "linux")]
    {
        use shard_ui::libs_linux::{self, Diagnostico};
        let diagnostico = libs_linux::comprobar();
        stamp!("libs");
        match diagnostico {
            Diagnostico::Ok => {}
            Diagnostico::ForzarX11 => {
                tracing::warn!("falta libwayland-client.so.0: se abre con X11");
                selector = selector.with_winit_event_loop_builder(libs_linux::bucle_x11());
            }
            d => {
                let _ = rt.block_on(&mut abrir);
                let why = format!("{d:?}").replace('"', "");
                shard_ui::crash_log::record("the window could not open", &why);
                libs_linux::avisar_y_salir(&d)
            }
        }
    }
    if let Err(e) = selector.select() {
        sin_ventana(&e.to_string(), || drop(rt.block_on(&mut abrir)))
    }
    stamp!("select");

    let ui = MainWindow::new()
        .unwrap_or_else(|e| sin_ventana(&e.to_string(), || drop(rt.block_on(&mut abrir))));
    stamp!("ventana");
    // Before the first show: the window is created with or without a frame from this.
    ui.global::<shard_ui::Chrome>()
        .set_native(shard_ui::window::native_frame());
    // With the first frame already having language and settings.
    let (core, settings) = rt.block_on(abrir).expect("abrir el núcleo");
    stamp!("union");
    let (core, open_error) = match core {
        Ok(core) => (Some(core), None),
        Err(e) => {
            tracing::error!(error = %e, detail = %e.detail(), "no se pudo abrir el núcleo");
            (None, Some(e))
        }
    };
    let lang = i18n::resolve(settings.language.as_deref(), &i18n::system_locales());
    // Without a core, the real error (permission, full disk...) goes to Home and Settings.
    let open_failure = open_error.map(|e| shard_ui::errors::Failure::new(lang, &e));
    let backend = core.map(|core| Backend::new(core, rt.handle().clone()));
    stamp!("ajustes");
    let has_instances = |b: &Backend| {
        rt.block_on(b.core.list_instances())
            .is_ok_and(|l| !l.is_empty())
    };
    let has_accounts = |b: &Backend| {
        rt.block_on(b.core.accounts())
            .is_ok_and(|a| !a.accounts.is_empty())
    };
    let ui_prefs = backend
        .as_ref()
        .map(|b| b.load_ui_prefs(|| has_instances(b) || has_accounts(b)))
        .unwrap_or_default();
    stamp!("prefs");

    let actions: Box<dyn shard_ui::controller::Actions> = match &backend {
        Some(b) => Box::new(CoreActions(b.clone())),
        None => Box::new(NoCore),
    };
    let now = || {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0)
    };
    let ctl = Controller::new(&ui, lang, Box::new(now), actions);
    ctl.set_prefs(ui_prefs.clone());
    backend::install(ctl.clone());
    // Accounts and skins (without a core there are no accounts: empty lists).
    let (acc_actions, skin_actions): (
        Box<dyn shard_ui::accounts::AccountActions>,
        Box<dyn shard_ui::skins::SkinActions>,
    ) = match &backend {
        Some(b) => (
            Box::new(CoreAccounts::new(b.clone(), ctl.shared_lang())),
            Box::new(CoreSkins {
                backend: b.clone(),
                lang: ctl.shared_lang(),
            }),
        ),
        None => (Box::new(NoCore), Box::new(NoCore)),
    };
    let clock = Instant::now();
    let accounts = Accounts::new(
        &ui,
        ctl.clone(),
        acc_actions,
        Box::new(move || clock.elapsed().as_millis() as u64),
    );
    let _skins = Skins::new(&ui, ctl.clone(), accounts.clone(), skin_actions);
    // Phase 3: instance detail, tabs and instance dialogs.
    let detail_actions: Box<dyn shard_ui::instance::InstanceActions> = match &backend {
        Some(b) => Box::new(shard_ui::instance::CoreInstance(b.clone())),
        None => Box::new(NoCore),
    };
    let detail = shard_ui::instance::InstanceDetail::new(&ui, ctl.clone(), detail_actions);
    // F3 contenido
    let content_actions: Box<dyn shard_ui::inst_content::ContentActions> = match &backend {
        Some(b) => Box::new(shard_ui::inst_content::CoreContent(b.clone())),
        None => Box::new(NoCore),
    };
    let _content = shard_ui::inst_content::InstContent::new(&ui, &detail, content_actions);
    // Content of Bedrock instances.
    let bedrock_actions: Box<dyn shard_ui::bedrock_content::BedrockActions> = match &backend {
        Some(b) => Box::new(shard_ui::bedrock_content::CoreBedrock(b.clone())),
        None => Box::new(NoCore),
    };
    let _bedrock_content =
        shard_ui::bedrock_content::BedrockContent::new(&ui, &detail, bedrock_actions);
    // F3 logs and settings: the console receives the lines from `pump_events`.
    let _console = shard_ui::console::Console::new(&ui, &detail);
    let inst_settings_actions: Box<dyn shard_ui::inst_settings::InstSettingsActions> =
        match &backend {
            Some(b) => Box::new(shard_ui::inst_settings::CoreInstSettings(b.clone())),
            None => Box::new(NoCore),
        };
    let _inst_settings =
        shard_ui::inst_settings::InstSettings::new(&ui, &detail, inst_settings_actions);
    // F3 copias
    let backup_actions: Box<dyn shard_ui::backups::BackupActions> = match &backend {
        Some(b) => Box::new(shard_ui::backups::CoreBackups::new(b.clone())),
        None => Box::new(NoCore),
    };
    let _backups = shard_ui::backups::Backups::new(&ui, detail.clone(), backup_actions);
    // F3 mundos y capturas
    let world_actions: Box<dyn shard_ui::worlds::WorldActions> = match &backend {
        Some(b) => Box::new(shard_ui::worlds::CoreWorlds(b.clone())),
        None => Box::new(NoCore),
    };
    let _worlds = shard_ui::worlds::Worlds::new(&ui, &detail, world_actions, Box::new(now));
    let friend_actions: Box<dyn shard_ui::friends::FriendsActions> = match &backend {
        Some(b) => Box::new(shard_ui::friends::CoreFriends(b.clone())),
        None => Box::new(NoCore),
    };
    let _friends = shard_ui::friends::Friends::new(&ui, &detail, friend_actions);
    let shot_actions: Box<dyn shard_ui::screenshots::ScreenshotActions> = match &backend {
        Some(b) => Box::new(shard_ui::screenshots::CoreScreenshots(b.clone())),
        None => Box::new(NoCore),
    };
    let utc_offset = |t: i64| {
        chrono::DateTime::from_timestamp(t, 0).map_or(0, |d| {
            i64::from(d.with_timezone(&chrono::Local).offset().local_minus_utc())
        })
    };
    let _screenshots =
        shard_ui::screenshots::Screenshots::new(&ui, &detail, shot_actions, Box::new(utc_offset));
    // F3 create instance, change version and trash.
    let (create_actions, change_actions, trash_actions): (
        Box<dyn shard_ui::create_instance::CreateActions>,
        Box<dyn shard_ui::change_version::ChangeVersionActions>,
        Box<dyn shard_ui::trash::TrashActions>,
    ) = match &backend {
        Some(b) => (
            Box::new(shard_ui::create_instance::CoreCreate::new(b.clone())),
            Box::new(shard_ui::change_version::CoreChangeVersion(b.clone())),
            Box::new(shard_ui::trash::CoreTrash(b.clone())),
        ),
        None => (Box::new(NoCore), Box::new(NoCore), Box::new(NoCore)),
    };
    let create = shard_ui::create_instance::CreateInstance::new(&ui, ctl.clone(), create_actions);
    let trash = shard_ui::trash::Trash::new(&ui, ctl.clone(), trash_actions, Box::new(now));
    shard_ui::create_instance::dialog_hooks(&ctl, &create, &trash);
    let _change = shard_ui::change_version::ChangeVersion::new(&ui, detail.clone(), change_actions);
    let upgrade_actions: Box<dyn shard_ui::upgrade::UpgradeActions> = match &backend {
        Some(b) => Box::new(shard_ui::upgrade::CoreUpgrade::new(b.clone())),
        None => Box::new(NoCore),
    };
    let _upgrade = shard_ui::upgrade::Upgrade::new(&ui, detail.clone(), upgrade_actions);
    // (fin de la fase 3)
    // Clave de CurseForge (Contenido y Ajustes).
    let key_actions: Box<dyn shard_ui::curseforge::KeyActions> = match &backend {
        Some(b) => Box::new(CoreKeys {
            backend: b.clone(),
            lang: ctl.shared_lang(),
        }),
        None => Box::new(NoKeys),
    };
    let keys = Keys::new(&ui, ctl.clone(), key_actions);
    // Contenido (Modrinth y CurseForge).
    let content_actions: Box<dyn shard_ui::content::ContentActions> = match &backend {
        Some(b) => Box::new(CoreContent {
            backend: b.clone(),
            lang: ctl.shared_lang(),
        }),
        None => Box::new(NoCore),
    };
    let content = Content::new(&ui, ctl.clone(), content_actions);
    {
        let weak = std::rc::Rc::downgrade(&content);
        keys.on_change(move |has| {
            if let Some(c) = weak.upgrade() {
                c.key_state(has);
            }
        });
        if let Some(has) = keys.has_key() {
            content.key_state(has);
        }
        let weak = std::rc::Rc::downgrade(&content);
        ctl.on_refresh(move |_| {
            if let Some(c) = weak.upgrade() {
                c.refresh();
            }
        });
    }
    // Servers (the controller keeps the list and the statuses).
    let server_actions: Box<dyn shard_ui::servers::ServerActions> = match &backend {
        Some(b) => Box::new(CoreServers {
            backend: b.clone(),
            lang: ctl.shared_lang(),
        }),
        None => Box::new(NoCore),
    };
    let join_actions: Box<dyn shard_ui::join::JoinActions> = match &backend {
        Some(b) => Box::new(shard_ui::join::CoreJoin(b.clone())),
        None => Box::new(NoCore),
    };
    let _join = shard_ui::join::JoinFriend::new(&ui, ctl.clone(), join_actions);
    let servers = Servers::new(&ui, ctl.clone(), accounts.clone(), server_actions);
    {
        let weak = std::rc::Rc::downgrade(&servers);
        ctl.on_refresh(move |_| {
            if let Some(s) = weak.upgrade() {
                s.refresh();
            }
        });
    }
    stamp!("controladores");
    let shell = Shell::new(&ui, settings.close_behavior, backend.clone());
    shell.pause_background(&ctl.appearance);
    stamp!("shell");
    // Settings (without a core, the page shows the load error).
    let total_mb = {
        let mut sys = sysinfo::System::new();
        sys.refresh_memory();
        sys.total_memory() / (1024 * 1024)
    };
    stamp!("sysinfo");
    let data_dir = backend
        .as_ref()
        .map(|b| b.core.paths().root().display().to_string())
        .unwrap_or_default();
    let settings_actions: Box<dyn shard_ui::settings::SettingsActions> =
        match (&backend, &open_failure) {
            (Some(b), _) => Box::new(CoreSettings::new(b.clone(), ctl.shared_lang())),
            (None, f) => Box::new(NoCoreSettings(shard_ui::errors::Failure::without_core(
                f.as_ref(),
                lang,
            ))),
        };
    let _doctor = backend.as_ref().map(|b| {
        shard_ui::doctor::Doctor::new(
            &ui,
            ctl.clone(),
            Box::new(shard_ui::doctor::CoreDoctor {
                backend: b.clone(),
                lang: ctl.shared_lang(),
            }),
        )
    });
    stamp!("doctor_new");
    let settings_ctl = Settings::new(
        &ui,
        ctl.clone(),
        settings_actions,
        total_mb,
        &data_dir,
        env!("CARGO_PKG_VERSION"),
    );
    stamp!("settings_new");
    {
        let shell = shell.clone();
        settings_ctl.on_close_changed(move |c| shell.set_close_behavior(c));
    }
    {
        let shell = shell.clone();
        ctl.on_refresh(move |m| {
            shell.set_tray_last(m.all.first().map(|r| r.name.as_str()).unwrap_or(""))
        });
    }
    stamp!("ajustes_ui");
    match &backend {
        Some(b) => {
            b.load();
            b.warn_damaged_settings();
            b.pump_events();
            b.schedule_update_checks();
            b.schedule_maintenance();
            if ui_prefs.accent == prefs::AccentMode::Auto
                && let Some(path) = ui_prefs.uses_image()
            {
                b.image_accent(path.to_owned());
            }
        }
        None => {
            let f = shard_ui::errors::Failure::without_core(open_failure.as_ref(), lang);
            ctl.set_failed(f.message, f.detail)
        }
    }
    stamp!("load");

    // First start: decided before painting so Home is not shown for a moment (main.dart).
    let first_run = match &backend {
        Some(b) if ui_prefs.first_run_done != Some(true) => shard_ui::first_run::needs_first_run(
            &ui_prefs,
            b.core.import_running(),
            has_instances(b),
            has_accounts(b),
        ),
        _ => false,
    };
    let _first_run = backend.as_ref().map(|b| {
        let fr = shard_ui::first_run::FirstRun::new(
            &ui,
            ctl.clone(),
            Box::new(shard_ui::first_run::CoreFirstRun {
                backend: b.clone(),
                lang: ctl.shared_lang(),
            }),
            settings.language.clone(),
        );
        fr.start(first_run, &ui_prefs);
        fr
    });

    stamp!("primer_arranque", "asistente={first_run}");
    if shard_ui::timing::enabled() {
        stamp_first_frame(&ui, started);
    }
    // With the wizard pending, it does not start hidden.
    // Hidden only with a tray (like Flutter): otherwise there would be no way back.
    let opened = if shard_ui::window::start_hidden(
        args.background,
        first_run,
        shard_ui::window::tray_host_available,
    ) {
        shell.to_background();
        shard_ui::fit::open(&ui, false)
    } else {
        shard_ui::fit::open(&ui, true)
    };
    opened.expect("mostrar la ventana");
    stamp!("show");
    // Adding the icon to the tray holds the UI thread until the panel of the system answers. With
    // this wait, the first frame normally goes before.
    let after_frame = std::time::Duration::from_millis(150);
    let tray = std::rc::Rc::downgrade(&shell);
    slint::Timer::single_shot(after_frame, move || {
        if let Some(shell) = tray.upgrade() {
            shell.start_tray();
        }
    });
    // The HTTP client is built after the first frame and off the UI thread, so the first
    // search or ping does not pay its ~3 ms.
    let _http = backend.as_ref().map(|b| {
        let (http, rt) = (b.core.http().clone(), b.rt.clone());
        let timer = slint::Timer::default();
        timer.start(slint::TimerMode::SingleShot, after_frame, move || {
            let listo = shard_ui::backend::precalentar_http(&http, &rt);
            if shard_ui::timing::enabled() {
                rt.spawn(async move {
                    let ok = listo.await.unwrap_or(false);
                    stamp!("http_listo", "ok={}", u8::from(ok));
                });
            }
        });
        timer
    });
    // Dropping the runtime waits for what it is writing (a backup, a restore).
    #[cfg(target_os = "macos")]
    {
        running.replace(Some(rt));
        let running = std::rc::Rc::downgrade(&running);
        shell.on_end(move || drop(running.upgrade().map(|rt| rt.take())));
    }
    slint::run_event_loop_until_quit().expect("bucle de eventos");
    drop(shell);
}

/// Without a core (unreadable data folder): the UI shows the error and the buttons do
/// nothing.
struct NoCore;

impl shard_ui::controller::Actions for NoCore {
    fn play(&self, _: &str) {}
}

impl shard_ui::accounts::AccountActions for NoCore {
    fn load(&self) {
        shard_ui::accounts::post(|a| a.set_accounts(Ok(Vec::new())));
    }
    fn set_active(&self, _: &str) {}
    fn remove(&self, _: &str, _: &str) {}
    fn add_offline(&self, _: &str, _: u64) {}
    fn begin_login(&self, _: u64) {}
    fn cancel_login(&self) {}
    fn open_url(&self, _: &str) {}
    fn load_face(&self, _: &str) {}
}

impl shard_ui::instance::InstanceActions for NoCore {
    fn load(&self, _: &str) {}
    fn open_folder(&self, _: &std::path::Path) {}
    fn delete(&self, _: &str, _: &str) {}
    fn update_loader(&self, _: &str, _: &str) {}
}

// F3 contenido
impl shard_ui::inst_content::ContentActions for NoCore {
    fn list(&self, _: &str, _: u64) {}
    fn icons(&self, _: &str) {}
    fn icon_image(&self, _: &str) {}
    fn check_updates(&self, _: &str, _: u64) {}
    fn set_enabled(&self, _: &str, _: &str, _: bool) {}
    fn remove(&self, _: &str, _: &str, _: &str) {}
    fn update(&self, _: &str, _: &str, _: &str) {}
    fn update_all(&self, _: &str, _: &[String]) {}
    fn identify(&self, _: &str) {}
    fn browse(&self, _: &str, _: &str) {}
}

impl shard_ui::bedrock_content::BedrockActions for NoCore {
    fn list(&self, _: &str, _: u64) {}
    fn import(&self, _: &str, _: &str) {}
    fn remove(&self, _: &str, _: &str, _: &str) {}
    fn set_active(&self, _: &str, _: &str, _: &str, _: bool) {}
}

impl shard_ui::inst_settings::InstSettingsActions for NoCore {
    fn load_globals(&self) {}
    fn save(
        &self,
        _: &str,
        _: &shard_ui::inst_settings::Values,
        _: shard_ui::inst_settings::Fields,
    ) {
    }
}

// F3 copias
impl shard_ui::backups::BackupActions for NoCore {
    fn list(&self, instance: &str, seq: u64) {
        let id = instance.to_owned();
        shard_ui::backups::post(move |b| b.listed_seq(&id, seq, Ok(Vec::new())));
    }
    fn create(&self, _: &str, _: Option<String>, _: bool) {}
    fn set_pinned(&self, _: &str, _: &str, _: bool) {}
    fn set_label(&self, _: &str, _: &str, _: Option<String>) {}
    fn delete(&self, _: &str, _: &str) {}
    fn restore(&self, _: &str, _: &str, _: bool, _: Option<String>) {}
    fn save_settings(
        &self,
        _: &str,
        _: lcore::instance::BackupSettings,
        _: shard_ui::backups::Edited,
    ) {
    }
}

impl shard_ui::worlds::WorldActions for NoCore {
    fn list(&self, _: &str, _: u64) {}
    fn rename(&self, _: &str, _: &str, _: &str) {}
    fn update(&self, _: &str, _: &str, _: lcore::world::WorldPatch) {}
    fn delete(&self, _: &str, _: &str, _: &str) {}
    fn list_datapacks(&self, _: &str, _: &str) {}
    fn set_datapack(&self, _: &str, _: &str, _: &str, _: bool) {}
    fn remove_datapack(&self, _: &str, _: &str, _: &str) {}
    fn add_datapacks(&self, _: &str, _: &str) {}
    fn open_folder(&self, _: &std::path::Path) {}
    fn view_3d(&self, _: &str, _: &str, _: lcore::world_viewer::ViewerTexts) {}
}

impl shard_ui::friends::FriendsActions for NoCore {
    fn check(&self, _: &str) {}
    fn setup(&self, _: &str, _: bool, _: &str) {}
    fn turn_off(&self, _: &str) {}
    fn read_link(&self, _: &str, _: u64) {}
    fn invite(&self, _: &str, _: &str) {}
    fn copy(&self, _: &str) -> bool {
        false
    }
}

impl shard_ui::screenshots::ScreenshotActions for NoCore {
    fn list(&self, _: &str, _: u64) {}
    fn load_image(&self, _: &std::path::Path, _: u32) {}
    fn delete(&self, _: &str, _: &str) {}
    fn open_path(&self, _: &std::path::Path) {}
}

// F3 create instance, change version and trash: without a core there are no versions
// and no trash (empty lists).
impl shard_ui::create_instance::CreateActions for NoCore {
    fn list_versions(&self, snapshots: bool, attempt: u64) {
        shard_ui::create_instance::post(move |c| {
            c.answer(attempt, |c| c.versions_loaded(snapshots, Ok(Vec::new())))
        });
    }
    fn loader_versions(&self, _: &str, _: &str, _: u64) {}
    fn create(&self, _: &shard_ui::create_instance::NewInstance, _: u64) {}
}

impl shard_ui::change_version::ChangeVersionActions for NoCore {
    fn list_versions(&self, snapshots: bool, attempt: u64) {
        shard_ui::change_version::post(move |c| {
            c.answer(attempt, |c| c.versions_loaded(snapshots, Ok(Vec::new())))
        });
    }
    fn loader_versions(&self, _: &str, _: &str, _: u64) {}
    fn change(&self, _: &shard_ui::change_version::Change, _: u64) {}
}

// Without a core nothing says that there is something to upgrade.
impl shard_ui::upgrade::UpgradeActions for NoCore {
    fn plan(&self, _: &str, _: Option<&str>, _: u64) {}
    fn apply(&self, _: &str, _: &str, _: u64) {}
    fn stop(&self, _: &str, _: u64) {}
}

impl shard_ui::trash::TrashActions for NoCore {
    fn list(&self, seq: u64) {
        shard_ui::trash::post(move |t| t.listed_seq(seq, Ok(Vec::new())));
    }
    fn restore(&self, _: &str) {}
    fn purge(&self, _: &[String]) {}
}

/// Settings without a core: the page shows why it could not be opened.
struct NoCoreSettings(shard_ui::errors::Failure);

impl shard_ui::settings::SettingsActions for NoCoreSettings {
    fn load(&self, req: u64) {
        let f = self.0.clone();
        shard_ui::settings::post(move |s| s.loaded(req, Err(f)));
    }
    fn save(&self, _: &shard_ui::settings::Values, _: shard_ui::settings::Fields, _: u64) {}
    fn list_java(&self) {}
    fn install_java(&self, _: u32, _: u64) {}
    fn load_autostart(&self) {}
    fn set_autostart(&self, _: bool) {}
    fn save_prefs(&self, _: &prefs::UiPrefs) {}
    fn pick_background(&self) {}
    fn image_accent(&self, _: &std::path::Path) {}
    fn copy_text(&self, _: &str) -> bool {
        false
    }
    fn check_update(&self) {}
}

impl shard_ui::skins::SkinActions for NoCore {
    fn load_profile(&self, _: &str, _: u64) {}
    fn load_texture(&self, _: &str) {}
    fn pick_file(&self, _: &str) {}
    fn load_local(&self, _: &str) {}
    fn apply(&self, _: &str, _: &shard_ui::skins::Apply, _: u64) {}
    fn reset(&self, _: &str, _: u64) {}
    fn cape(&self, _: &str, _: Option<&str>, _: u64) {}
}

impl shard_ui::content::ContentActions for NoCore {
    fn search(&self, _: &shard_ui::content::Filters, _: u32, generation: u64) {
        let page = shard_ui::content::Page {
            items: Vec::new(),
            total: 0,
        };
        shard_ui::content::post(move |c| c.page(generation, Ok(page)));
    }
    fn versions(&self, _: &shard_ui::content::VersionsQuery, seq: u64) {
        shard_ui::content::post(move |c| c.versions_loaded(seq, Ok(Vec::new())));
    }
    fn install(&self, _: &shard_ui::content::InstallRequest) {}
    fn load_installed(&self, _: &str) {}
    fn load_worlds(&self, _: &str) {}
    fn load_releases(&self) {}
    fn load_icon(&self, _: &str, _: f32) {}
    fn pick_modpack(&self, _: &str) {}
    fn install_modpack(&self, _: &str, _: Option<&str>, _: Option<&str>, _: u64) {}
}

impl shard_ui::servers::ServerActions for NoCore {
    fn save(&self, _: &shard_ui::servers::Draft) {}
    fn remove(&self, _: &str, _: &str) {}
    fn move_to(&self, _: &str, _: usize) {}
    fn import(&self, _: &str, _: &str) {}
    fn reload(&self) {}
    fn copy_address(&self, _: &str) -> bool {
        false
    }
}

impl shard_ui::join::JoinActions for NoCore {
    fn plan(&self, _: &str, _: u64) {}
    fn prepare(&self, _: &lcore::lan::JoinPlan, _: &str, _: u64) {}
}

/// `SHARD_FIRST_FRAME unix_ms=…` after painting the first frame (the software renderer
/// has no notifier: it is marked on the first pass of the loop, when that frame has
/// already been requested).
fn stamp_first_frame(ui: &MainWindow, started: Instant) {
    let print = move |note: &str| {
        let unix_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis())
            .unwrap_or(0);
        println!(
            "SHARD_FIRST_FRAME unix_ms={unix_ms} desde_main_ms={}{note}",
            started.elapsed().as_millis()
        );
        stamp!("primer_frame", "aprox={}", u8::from(!note.is_empty()));
    };
    let mut done = false;
    let r = ui.window().set_rendering_notifier(move |state, _| {
        if !done && matches!(state, slint::RenderingState::AfterRendering) {
            done = true;
            print("");
        }
    });
    if r.is_err() {
        slint::Timer::single_shot(std::time::Duration::ZERO, move || {
            print(" (aprox, software)")
        });
    }
}
