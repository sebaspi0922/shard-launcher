//! Bedrock in the UI: «Nueva instancia → Bedrock» with each state of the engine selector and
//! the detail of a Bedrock instance. It leaves screenshots in `target/bedrock-capturas/` (or
//! `BEDROCK_CAPTURAS`) for review.

mod comun;
use comun::{NoActions, by_id, by_label};

use std::path::{Path, PathBuf};

use i_slint_backend_testing::ElementHandle;
use shard_ui::controller::Controller;
use shard_ui::create_instance::{self, CreateActions, Engine, EngineInstall, NewInstance};
use shard_ui::errors::Failure;
use shard_ui::fixtures::{self, Recorder};
use shard_ui::inst_settings::InstSettings;
use shard_ui::instance::InstanceDetail;
use shard_ui::instances::Record;
use shard_ui::{InstSettingsState, InstanceState, InstanceTab, MainWindow, Route, trash};
use slint::ComponentHandle;
use slint::platform::PointerEventButton;

/// Like the real app: it offers Horizon and Bedrock.
struct ComoLaApp(Recorder);

impl CreateActions for ComoLaApp {
    fn list_versions(&self, snapshots: bool, attempt: u64) {
        self.0.list_versions(snapshots, attempt)
    }
    fn loader_versions(&self, loader: &str, mc: &str, attempt: u64) {
        self.0.loader_versions(loader, mc, attempt)
    }
    fn create(&self, new: &NewInstance, attempt: u64) {
        self.0.create(new, attempt)
    }
    fn horizon(&self) -> bool {
        true
    }
    fn bedrock(&self) -> bool {
        true
    }
    fn bedrock_engines(&self) {
        self.0.bedrock_engines()
    }
    fn engine_action(&self, engine: &Engine) {
        self.0.engine_action(engine)
    }
}

fn out_dir() -> PathBuf {
    let dir = std::env::var_os("BEDROCK_CAPTURAS")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../target/bedrock-capturas")
        });
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn snap(ui: &MainWindow, path: &Path) {
    i_slint_backend_testing::testing_backend::mock_elapsed_time(1000);
    i_slint_backend_testing::testing_backend::mock_elapsed_time(0);
    let buf = ui.window().take_snapshot().expect("captura");
    let file = std::fs::File::create(path).unwrap();
    let mut enc = png::Encoder::new(std::io::BufWriter::new(file), buf.width(), buf.height());
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    enc.write_header()
        .unwrap()
        .write_image_data(buf.as_bytes())
        .unwrap();
}

fn engine(id: &str, name: &str, available: bool, version: Option<&str>) -> Engine {
    Engine {
        id: id.into(),
        name: name.into(),
        available,
        installed: version.is_some(),
        version: version.filter(|v| !v.is_empty()).map(str::to_owned),
        install: match id {
            "windows_store" => EngineInstall::Store("ms-windows-store://pdp/?productid=x".into()),
            "bedrock_on_linux" | "blockintosh" => EngineInstall::Verified,
            _ => EngineInstall::Page("https://example.invalid".into()),
        },
        chooses_version: id == "bedrock_on_linux",
        warning: None,
        version_warning: None,
    }
}

/// What Linux sees with BedrockOnLinux installed.
fn linux(bol: Option<&str>) -> Vec<Engine> {
    vec![
        engine("windows_store", "Microsoft Store", false, None),
        engine("bedrock_on_linux", "BedrockOnLinux", true, bol),
        engine("blockintosh", "Blockintosh", false, None),
        engine("mcpelauncher", "mcpelauncher", true, None),
    ]
}

/// What Windows sees with the Store game.
fn windows() -> Vec<Engine> {
    vec![
        engine(
            "windows_store",
            "Microsoft Store",
            true,
            Some("1.21.13004.0"),
        ),
        engine("bedrock_on_linux", "BedrockOnLinux", false, None),
        engine("blockintosh", "Blockintosh", false, None),
        engine("mcpelauncher", "mcpelauncher", false, None),
    ]
}

fn instances() -> Vec<Record> {
    let mut list = fixtures::sample_instances();
    let r = list.iter_mut().find(|r| r.id == "survival-amigos").unwrap();
    r.loader = "bedrock".into();
    r.mc = "BedrockOnLinux".into();
    list
}

fn abrir_bedrock(ui: &MainWindow, ctl: &Controller, rec: &Recorder) {
    rec.take();
    ctl.new_instance();
    create_instance::with(|d| {
        d.versions_loaded(false, Ok(fixtures::versions::sample_versions(false)))
    });
    assert_eq!(
        rec.take(),
        ["versions false", "bedrock-engines"],
        "pide los motores al abrir, para la tarjeta"
    );
    by_label(ui, "Bedrock").invoke_accessible_default_action();
    assert!(
        rec.take().is_empty(),
        "al elegir Bedrock no los pide otra vez"
    );
}

/// The Store, Blockintosh and mcpelauncher open the game on their own and Shard receives nothing
/// of what it writes: Logs does not ask to launch the instance to see it.
fn logs_do_not_promise_the_output_of_a_handoff() {
    let ui = MainWindow::new().unwrap();
    ui.window().set_size(slint::LogicalSize::new(1280.0, 800.0));
    ui.set_animate_background(false);
    let rec = Recorder::default();
    let ctl = Controller::new(&ui, "es", Box::new(|| fixtures::NOW), Box::new(rec.clone()));
    let detail = InstanceDetail::new(&ui, ctl.clone(), Box::new(rec.clone()));
    let _console = shard_ui::console::Console::new(&ui, &detail);
    ui.set_route(Route::Instances);
    ui.show().unwrap();
    let asks_to_launch = |engine: &str| {
        let mut d = fixtures::detail::sample_detail("survival-amigos").unwrap();
        d.instance.game = comun::game(lcore::instance::LoaderKind::Bedrock, "latest", Some(engine));
        ctl.set_instances(vec![Record::from(d.instance.clone())]);
        detail.open("survival-amigos", Some(InstanceTab::Logs));
        detail.loaded("survival-amigos", Ok(d));
        comun::settle();
        !comun::all_by_label(&ui, &shard_ui::i18n::text("es", "consoleEmptyBody")).is_empty()
    };
    assert!(
        asks_to_launch("bedrock_on_linux"),
        "Shard does see what BedrockOnLinux writes"
    );
    for engine in ["windows_store", "blockintosh", "mcpelauncher"] {
        assert!(!asks_to_launch(engine), "{engine}");
    }
    ui.hide().unwrap();
}

#[test]
fn bedrock_en_crear_y_en_el_detalle() {
    slint::platform::set_platform(Box::new(i_slint_backend_testing::TestingBackend::new(
        i_slint_backend_testing::TestingBackendOptions {
            mock_time: true,
            threading: false,
            renderer_name: Some("software".into()),
        },
    )))
    .expect("plataforma");
    let out = out_dir();
    let ui = MainWindow::new().unwrap();
    ui.window().set_size(slint::LogicalSize::new(1280.0, 800.0));
    ui.set_animate_background(false);
    let ctl = Controller::new(&ui, "es", Box::new(|| fixtures::NOW), Box::new(NoActions));
    let rec = Recorder::default();
    let detail = InstanceDetail::new(&ui, ctl.clone(), Box::new(rec.clone()));
    let settings = InstSettings::new(&ui, &detail, Box::new(rec.clone()));
    let create =
        create_instance::CreateInstance::new(&ui, ctl.clone(), Box::new(ComoLaApp(rec.clone())));
    let trash_ctl = trash::Trash::new(
        &ui,
        ctl.clone(),
        Box::new(rec.clone()),
        Box::new(|| fixtures::NOW),
    );
    create_instance::dialog_hooks(&ctl, &create, &trash_ctl);
    ui.set_route(Route::Instances);
    ui.show().unwrap();
    ctl.set_instances(instances());

    // 1. Linux without engines installed: it cannot be created; «Instalar» and «Cómo instalar».
    abrir_bedrock(&ui, &ctl, &rec);
    snap(&ui, &out.join("0-crear-bedrock-cargando.png"));
    create_instance::with(|d| d.engines_loaded(Ok(linux(None))));
    snap(&ui, &out.join("1-crear-bedrock-sin-motores.png"));
    assert_eq!(
        create.pending(),
        None,
        "sin motor instalado no hay instancia"
    );
    let st = ui.global::<shard_ui::CreateInstanceState>();
    assert!(!st.get_can_create());
    st.invoke_engine_action("mcpelauncher".into());
    assert_eq!(rec.take(), ["engine-action mcpelauncher"]);
    // An engine that is not there cannot be chosen.
    st.invoke_select_engine("mcpelauncher".into());
    assert_eq!(create.pending(), None);
    // «Instalar» BedrockOnLinux: it is downloaded and checked; meanwhile, it cannot be
    // repeated.
    st.invoke_engine_action("bedrock_on_linux".into());
    assert_eq!(rec.take(), ["engine-action bedrock_on_linux"]);
    let fila = |i: usize| {
        use slint::Model;
        st.get_picker().engines.row_data(i).unwrap()
    };
    assert_eq!(fila(1).status, "Instalando y comprobando…");
    assert_eq!(fila(1).action, "");
    snap(&ui, &out.join("1b-crear-bedrock-instalando.png"));
    // The download fails: the dialog says so, and «Instalar» is there again.
    create_instance::with(|d| {
        d.engine_installed(Err(shard_ui::errors::Failure {
            kind: "network".into(),
            cause: None,
            message: "Sin conexión".into(),
            detail: "network: x".into(),
        }));
        d.engines_loaded(Ok(linux(None)));
    });
    assert_eq!(st.get_error(), "Sin conexión");
    assert_eq!(fila(1).action, "Instalar");
    // Trying again clears the error of the first try, like «Crear» does.
    st.invoke_engine_action("bedrock_on_linux".into());
    assert_eq!(rec.take(), ["engine-action bedrock_on_linux"]);
    assert_eq!(fila(1).status, "Instalando y comprobando…");
    assert_eq!(st.get_error(), "", "while retrying");
    create_instance::with(|d| {
        d.engine_installed(Ok(()));
        d.engines_loaded(Ok(linux(Some("3.0.2"))));
    });
    assert_eq!(
        create.pending().unwrap().loader_version.as_deref(),
        Some("bedrock_on_linux"),
        "recién instalado, queda elegido"
    );
    assert_eq!(st.get_error(), "", "once installed");
    create.close();

    // 2. Linux with BedrockOnLinux: it is chosen by itself and requests its versions.
    abrir_bedrock(&ui, &ctl, &rec);
    create_instance::with(|d| d.engines_loaded(Ok(linux(Some("3.0.2")))));
    assert_eq!(rec.take(), ["loader-versions bedrock bedrock_on_linux"]);
    create_instance::with(|d| {
        d.loader_versions_loaded(
            "bedrock",
            "bedrock_on_linux",
            Ok(vec!["1.21.130.4".into(), "1.21.124.2".into()]),
        )
    });
    snap(&ui, &out.join("2-crear-bedrock-linux.png"));
    let pending = create.pending().unwrap();
    assert_eq!(
        (
            pending.name.as_str(),
            pending.mc.as_str(),
            pending.loader.as_str(),
            pending.loader_version.as_deref()
        ),
        ("Bedrock", "latest", "bedrock", Some("bedrock_on_linux"))
    );
    st.invoke_select_loader_version("1.21.130.4".into());
    assert_eq!(create.pending().unwrap().mc, "1.21.130.4");
    by_label(&ui, "Crear").mock_single_click(PointerEventButton::Left);
    assert!(
        rec.take()
            .iter()
            .any(|l| l.starts_with("create Bedrock|1.21.130.4|bedrock|bedrock_on_linux")),
        "crea con el motor y la build"
    );
    create.close();

    // 2b. The dialog is closed while the engine is still being installed (nothing stops the
    // download) and opened again: it is still being installed, and it cannot be repeated.
    abrir_bedrock(&ui, &ctl, &rec);
    create_instance::with(|d| d.engines_loaded(Ok(linux(None))));
    by_id(&ui, "engine-action")[0].invoke_accessible_default_action();
    assert_eq!(rec.take(), ["engine-action bedrock_on_linux"]);
    by_label(&ui, "Cancelar").invoke_accessible_default_action();
    assert!(!st.get_open());
    abrir_bedrock(&ui, &ctl, &rec);
    create_instance::with(|d| d.engines_loaded(Ok(linux(None))));
    let reabierto = fila(1);
    st.invoke_engine_action("bedrock_on_linux".into());
    assert_eq!(
        (
            reabierto.status.as_str(),
            reabierto.action.as_str(),
            rec.take()
        ),
        ("Instalando y comprobando…", "", vec![]),
        "reopened while it installs: a second install of the same engine"
    );
    // It fails with the dialog closed: a notice says so, and it can be installed again.
    create.close();
    create_instance::with(|d| {
        d.engine_installed(Err(shard_ui::errors::Failure {
            kind: "network".into(),
            cause: None,
            message: "Sin conexión".into(),
            detail: "network: x".into(),
        }));
        d.engines_loaded(Ok(linux(None)));
    });
    assert_eq!(ui.get_toast_message(), "Sin conexión");
    ui.set_toast_message("".into());
    abrir_bedrock(&ui, &ctl, &rec);
    create_instance::with(|d| d.engines_loaded(Ok(linux(None))));
    assert_eq!(fila(1).action, "Instalar");
    create.close();

    // 3. Windows: only the Store, without choosing a version.
    abrir_bedrock(&ui, &ctl, &rec);
    create_instance::with(|d| d.engines_loaded(Ok(windows())));
    assert!(
        rec.take().is_empty(),
        "la Store no tiene lista de versiones"
    );
    snap(&ui, &out.join("3-crear-bedrock-windows.png"));
    assert_eq!(
        create.pending().unwrap().loader_version.as_deref(),
        Some("windows_store")
    );
    assert!(st.get_can_create());
    create.close();

    // 4. Detail of a Bedrock instance: Content, Logs and Settings, and where the worlds are.
    let mut d = fixtures::detail::sample_detail("survival-amigos").unwrap();
    d.instance.game = lcore::instance::GameVersion {
        mc: "latest".into(),
        loader: lcore::instance::LoaderKind::Bedrock,
        loader_version: Some("bedrock_on_linux".into()),
        extra: Default::default(),
    };
    // Before the engine's first run its folder is not known: no line about the worlds (it
    // used to say «Los mundos los guarda el motor (latest).»).
    let mut sin_carpeta = d.clone();
    sin_carpeta.game_dir = PathBuf::from("/home/ana/.local/share/shard/instances/survival-amigos");
    detail.open("survival-amigos", Some(InstanceTab::Settings));
    detail.loaded("survival-amigos", Ok(sin_carpeta));
    snap(&ui, &out.join("4-instancia-bedrock-sin-carpeta.png"));
    assert!(
        by_id(&ui, "bedrock-worlds").is_empty(),
        "sin carpeta conocida no hay línea de mundos"
    );
    let worlds = PathBuf::from(
        "/home/ana/.local/share/bedrock-on-linux/profiles/shard-survival-amigos/compatdata/pfx/drive_c/users/steamuser/AppData/Roaming/Minecraft Bedrock",
    );
    d.game_dir = worlds.clone();
    d.bedrock_worlds = Some(worlds.clone());
    let d_bol = d.clone();
    detail.open("survival-amigos", Some(InstanceTab::Worlds));
    assert_eq!(
        ui.global::<InstanceState>().get_tab(),
        InstanceTab::Settings,
        "Bedrock no tiene Mundos (su Contenido lo prueba contenido_ediciones.rs)"
    );
    detail.loaded("survival-amigos", Ok(d));
    settings.globals_loaded(fixtures::logs::sample_globals());
    let form = ui.global::<InstSettingsState>();
    assert!(form.get_ready());
    // Its Settings are only the name, and with such a short form the unsaved bar stays at the
    // bottom of the page.
    assert_eq!(by_id(&ui, "section").len(), 1);
    assert_eq!(by_id(&ui, "name-field").len(), 1);
    for id in ["own-memory", "own-jvm", "width-field"] {
        assert!(by_id(&ui, id).is_empty(), "{id}");
    }
    form.set_name("Isla".into());
    form.invoke_edited();
    comun::settle();
    let bar = &by_id(&ui, "unsaved")[0];
    assert_eq!(bar.absolute_position().y + bar.size().height, 800.0 - 24.0);
    form.invoke_discard();
    assert!(!form.get_dirty());
    assert_eq!(
        ui.global::<InstanceState>().get_bedrock_worlds(),
        worlds.display().to_string()
    );
    assert_eq!(by_id(&ui, "bedrock-worlds").len(), 1);
    snap(&ui, &out.join("4-instancia-bedrock.png"));
    // «Cambiar versión» and its warnings are only for Java.
    ui.global::<InstanceState>().set_menu_open(true);
    assert_eq!(by_id(&ui, "menu").len(), 1);
    assert!(
        ElementHandle::find_by_accessible_label(&ui, "Cambiar versión")
            .next()
            .is_none()
    );
    ui.global::<InstanceState>().set_menu_open(false);
    rec.take();
    ui.global::<InstanceState>().invoke_open_folder();
    assert_eq!(
        rec.take(),
        [format!("open-folder {}", worlds.display())],
        "abre la carpeta de los mundos"
    );

    // 5. BedrockOnLinux played without an Xbox session: the notice and «Iniciar sesión en
    // Xbox», which runs its sign-in once at a time and goes away when it is done.
    let ist = ui.global::<InstanceState>();
    assert!(
        by_id(&ui, "xbox-note").is_empty(),
        "con sesión no hay aviso"
    );
    let mut sin_xbox = d_bol.clone();
    sin_xbox.xbox_signed_out = true;
    detail.loaded("survival-amigos", Ok(sin_xbox.clone()));
    assert_eq!(by_id(&ui, "xbox-note").len(), 1);
    assert_eq!(by_id(&ui, "xbox-signin").len(), 1);
    snap(&ui, &out.join("5-instancia-bedrock-sin-xbox.png"));
    rec.take();
    by_id(&ui, "xbox-signin")[0].invoke_accessible_default_action();
    assert_eq!(rec.take(), ["bedrock-sign-in survival-amigos"]);
    assert!(ist.get_xbox_signing_in());
    snap(&ui, &out.join("5-instancia-bedrock-iniciando-xbox.png"));
    ist.invoke_xbox_sign_in();
    assert!(
        rec.take().is_empty(),
        "una sola ventana de Microsoft a la vez"
    );
    let falla = |kind: &str, detail: &str| Failure {
        kind: kind.into(),
        cause: None,
        message: "generic".into(),
        detail: format!("{kind}: {detail}"),
    };
    let bol_dijo = "unexpected response from BedrockOnLinux: sign-in did not finish: ";
    // The person closed the window, as the notice says they can: a cancel, not a red
    // failure, and not BoL's English. The notice stays, and it can be tried again.
    detail.xbox_signed_in(
        "survival-amigos",
        Err(falla(
            "auth_unexpected",
            &format!("{bol_dijo}The Microsoft sign-in window was closed before sign-in finished."),
        )),
    );
    assert!(!ist.get_xbox_signing_in());
    assert!(ist.get_xbox_signed_out());
    assert!(!ui.get_toast_error());
    assert_eq!(
        ui.get_toast_message(),
        shard_ui::i18n::text("es", "bedrockXboxSignInCanceled")
    );
    // Microsoft refused: BoL's own reason, all of it, not a bare "try again" (some failures
    // repeat every time).
    ist.invoke_xbox_sign_in();
    assert_eq!(rec.take(), ["bedrock-sign-in survival-amigos"]);
    let razon = "Microsoft stopped this sign-in on a page of its account site. Sign in once at \
                 https://account.microsoft.com in your web browser, then click Sign in here again.";
    detail.xbox_signed_in(
        "survival-amigos",
        Err(falla("auth_unexpected", &format!("{bol_dijo}{razon}"))),
    );
    assert!(ui.get_toast_error());
    assert_eq!(
        ui.get_toast_message(),
        shard_ui::i18n::text("es", "bedrockXboxSignInFailed").replace("{reason}", razon)
    );
    // BoL printed nothing: Shard's "exit code N" is not presented as BoL's words.
    ist.invoke_xbox_sign_in();
    rec.take();
    detail.xbox_signed_in(
        "survival-amigos",
        Err(falla(
            "auth_unexpected",
            "unexpected response from BedrockOnLinux: sign-in did not finish (exit code 3)",
        )),
    );
    assert!(ui.get_toast_error());
    assert_eq!(
        ui.get_toast_message(),
        shard_ui::i18n::text("es", "bedrockXboxSignInFailedQuiet")
    );
    // An engine too old to sign in from Shard: it says what to do, and the notice stays.
    ist.invoke_xbox_sign_in();
    assert_eq!(rec.take(), ["bedrock-sign-in survival-amigos"]);
    detail.xbox_signed_in(
        "survival-amigos",
        Err(falla(
            "invalid_input",
            "BedrockOnLinux 2.3.1 signs in with a device code that Shard cannot show",
        )),
    );
    assert_eq!(
        ui.get_toast_message(),
        shard_ui::i18n::text("es", "bedrockXboxSignInTerminal")
    );
    assert!(ist.get_xbox_signed_out());
    // The engine is gone: no advice to update it, and the notice goes (the core removed the
    // marker), since its button can only fail.
    ist.invoke_xbox_sign_in();
    rec.take();
    detail.xbox_signed_in(
        "survival-amigos",
        Err(falla(
            "invalid_input",
            "BedrockOnLinux is not installed (install it with `shard bedrock install \
             bedrock_on_linux`)",
        )),
    );
    assert!(ui.get_toast_error());
    assert_eq!(
        ui.get_toast_message(),
        shard_ui::i18n::text("es", "bedrockXboxSignInNoEngine")
    );
    assert!(!ist.get_xbox_signed_out());
    assert!(by_id(&ui, "xbox-note").is_empty());
    detail.loaded("survival-amigos", Ok(sin_xbox.clone()));
    assert!(ist.get_xbox_signed_out());
    ist.invoke_xbox_sign_in();
    rec.take();
    detail.xbox_signed_in("survival-amigos", Ok(()));
    assert!(!ist.get_xbox_signed_out());
    assert!(by_id(&ui, "xbox-note").is_empty());
    assert!(!ui.get_toast_error());
    assert_eq!(
        ui.get_toast_message(),
        shard_ui::i18n::text("es", "bedrockXboxSignedIn")
    );
    // The next `play` says it again: the notice comes back on its own.
    ctl.on_event(&lcore::events::Event::BedrockSignIn {
        game_id: 1,
        instance_id: "survival-amigos".into(),
        needed: true,
    });
    assert_eq!(by_id(&ui, "xbox-note").len(), 1);
    ctl.on_event(&lcore::events::Event::BedrockSignIn {
        game_id: 2,
        instance_id: "survival-amigos".into(),
        needed: false,
    });
    assert!(by_id(&ui, "xbox-note").is_empty());
    // The relay lost events (`Lagged`), maybe that one: the open instance reads its marker.
    rec.take();
    detail.recheck_xbox();
    assert_eq!(rec.take(), ["bedrock-sign-in-needed survival-amigos"]);

    // Only BedrockOnLinux has this sign-in: not the Store, not Java.
    let mut tienda = sin_xbox.clone();
    tienda.instance.game.loader_version = Some("windows_store".into());
    detail.loaded("survival-amigos", Ok(tienda));
    assert!(!ist.get_xbox_signed_out());
    assert!(by_id(&ui, "xbox-note").is_empty());
    ist.invoke_xbox_sign_in();
    ctl.on_event(&lcore::events::Event::BedrockSignIn {
        game_id: 3,
        instance_id: "survival-amigos".into(),
        needed: true,
    });
    assert!(by_id(&ui, "xbox-note").is_empty());
    assert!(
        rec.take().is_empty(),
        "la Store no inicia sesión desde Shard"
    );
    rec.take();
    detail.recheck_xbox();
    assert!(rec.take().is_empty(), "la Store no tiene esa marca");
    let mut java = fixtures::detail::sample_detail("survival-amigos").unwrap();
    java.xbox_signed_out = true;
    detail.loaded("survival-amigos", Ok(java));
    assert!(by_id(&ui, "xbox-note").is_empty());

    // Launched from Home, the list or the tray (no BedrockOnLinux page open): a toast says
    // it, once per launch, and where to sign in. Signed in, nothing.
    detail.close();
    ui.set_toast_message("".into());
    ctl.on_event(&lcore::events::Event::BedrockSignIn {
        game_id: 4,
        instance_id: "survival-amigos".into(),
        needed: false,
    });
    assert_eq!(ui.get_toast_message(), "");
    ctl.on_event(&lcore::events::Event::BedrockSignIn {
        game_id: 5,
        instance_id: "survival-amigos".into(),
        needed: true,
    });
    let nombre = ctl
        .instance_item("survival-amigos")
        .map_or("survival-amigos".into(), |i| i.name.to_string());
    assert_eq!(
        ui.get_toast_message(),
        shard_ui::i18n::text("es", "bedrockXboxSignedOutLaunched").replace("{name}", &nombre)
    );
    assert!(!ui.get_toast_error());
    ui.hide().unwrap();

    comun::la_partida_se_para(comun::mixta(), "survival-amigos");
    logs_do_not_promise_the_output_of_a_handoff();
}
