//! Pestaña Amigos del detalle de instancia (docs/jugar-con-amigos.md, «Java
//! con e4mc»): cada estado de la tabla, los eventos `LanLink`, `LanLinkEnded`
//! y `GameExited`, «Copiar invitación», el menú «Más», el aviso de privacidad y
//! el diálogo de Vanilla. Lo que se pide al núcleo se apunta
//! (`fixtures::Recorder`) y el test entrega los resultados al controlador, como
//! haría `CoreFriends`. Deja capturas de cada estado en es y en en
//! `target/amigos-capturas/` (o `AMIGOS_CAPTURAS`) para revisarlas.
//!
//! Un solo `#[test]`: el backend de pruebas de Slint se inicia una vez por
//! proceso.

mod comun;
use comun::click_y_settle as click;
use comun::{by_id, settle};

use std::path::{Path, PathBuf};
use std::rc::Rc;

use i_slint_backend_testing::{AccessibleRole, ElementHandle};
use lcore::events::Event;
use shard_ui::controller::Controller;
use shard_ui::errors::Failure;
use shard_ui::fixtures::{self, Recorder};
use shard_ui::friends::{Check, E4MC_URL, Friends};
use shard_ui::instance::InstanceDetail;
use shard_ui::instances::Record;
use shard_ui::{FriendsState, FriendsView, InstanceState, InstanceTab, MainWindow, i18n};
use slint::ComponentHandle;

const FABRIC: &str = "survival-amigos";
const FORGE: &str = "create-aeronautica";
const VANILLA: &str = "vanilla-puro";
const DOMINIO: &str = "tierra-roja.sa.e4mc.link";

struct App {
    ui: MainWindow,
    ctl: Rc<Controller>,
    detail: Rc<InstanceDetail>,
    friends: Rc<Friends>,
    rec: Recorder,
    lang: &'static str,
    out: PathBuf,
}

impl App {
    fn new(lang: &'static str, list: Vec<Record>) -> App {
        let ui = MainWindow::new().unwrap();
        ui.window().set_size(slint::LogicalSize::new(1280.0, 800.0));
        ui.set_animate_background(false);
        let rec = Recorder::default();
        let ctl = Controller::new(&ui, lang, Box::new(|| fixtures::NOW), Box::new(rec.clone()));
        ctl.set_instances(list);
        let detail = InstanceDetail::new(&ui, ctl.clone(), Box::new(rec.clone()));
        let friends = Friends::new(&ui, &detail, Box::new(rec.clone()));
        ui.show().unwrap();
        rec.take();
        App {
            ui,
            ctl,
            detail,
            friends,
            rec,
            lang,
            out: out_dir(),
        }
    }

    /// Pestaña Amigos de `id` con la instancia completa ya cargada.
    fn open(&self, id: &str) {
        self.detail.open(id, Some(InstanceTab::Friends));
        self.detail
            .loaded(id, Ok(fixtures::detail::sample_detail(id).unwrap()));
        settle();
    }

    fn t(&self, key: &str) -> String {
        i18n::text(self.lang, key)
    }

    fn view(&self) -> FriendsView {
        self.ui.global::<FriendsState>().get_view()
    }

    fn snap(&self, name: &str) {
        snap(
            &self.ui,
            &self.out.join(format!("{}-{name}.png", self.lang)),
        );
    }

    fn toast(&self) -> String {
        self.ui.get_toast_message().to_string()
    }

    /// El único elemento con ese id.
    fn one(&self, id: &str) -> ElementHandle {
        let v = by_id(&self.ui, id);
        assert_eq!(v.len(), 1, "«{id}»: {} a la vista", v.len());
        v.into_iter().next().unwrap()
    }

    fn label(&self, id: &str) -> String {
        self.one(id)
            .accessible_label()
            .unwrap_or_default()
            .to_string()
    }

    /// Botón con ese nombre accesible.
    fn button(&self, label: &str) -> ElementHandle {
        ElementHandle::find_by_accessible_label(&self.ui, label)
            .filter(|e| e.accessible_role() == Some(AccessibleRole::Button))
            .last()
            .unwrap_or_else(|| panic!("no hay botón «{label}»"))
    }

    fn event(&self, e: Event) {
        self.ctl.on_event(&e);
        settle();
    }
}

fn out_dir() -> PathBuf {
    let dir = std::env::var_os("AMIGOS_CAPTURAS")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../target/amigos-capturas")
        });
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn snap(ui: &MainWindow, path: &Path) {
    i_slint_backend_testing::testing_backend::mock_elapsed_time(1000);
    // Otra vuelta para el paisaje aplazado (Timer de 0 ms).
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

fn fail(kind: &str, message: &str) -> Failure {
    Failure {
        kind: kind.into(),
        cause: None,
        message: message.into(),
        detail: format!("{kind}: algo"),
    }
}

/// Fabric sin e4mc → aviso de privacidad → instalar → listo → Jugar → esperando
/// → link → copiar → fin del link → cierre del juego → menú «Más».
fn fabric(lang: &'static str) {
    let a = App::new(lang, fixtures::sample_instances());
    a.open(FABRIC);
    assert!(a.ui.global::<InstanceState>().get_friends());
    assert_eq!(
        by_id(&a.ui, "tab").len(),
        7,
        "Amigos entre Mundos y Capturas"
    );
    assert_eq!(
        a.rec.take(),
        [
            format!("load-instance {FABRIC}"),
            format!("lan-status {FABRIC}")
        ]
    );
    assert_eq!(a.view(), FriendsView::Loading);
    a.snap("0-cargando");

    // Sin e4mc: un botón relleno, «Preparar para amigos», y el aviso antes de instalar.
    a.friends.checked(FABRIC, Ok(Check::Missing));
    settle();
    assert_eq!(a.view(), FriendsView::Setup);
    assert_eq!(a.label("friends-lead"), a.t("friendsIntroTitle"));
    assert_eq!(a.label("friends-action"), a.t("friendsSetup"));
    assert!(by_id(&a.ui, "friends-close-game").is_empty());
    a.snap("1-sin-e4mc");
    click(&a.one("friends-action"));
    assert!(a.ui.global::<FriendsState>().get_confirm_open());
    assert!(a.rec.take().is_empty(), "nada se instala sin confirmar");
    assert!(
        ElementHandle::find_by_accessible_label(&a.ui, &a.t("friendsConfirmTitle"))
            .next()
            .is_some(),
        "el diálogo"
    );
    assert!(
        ElementHandle::find_by_accessible_label(&a.ui, &a.t("friendsPrivacy"))
            .next()
            .is_some(),
        "el aviso de privacidad"
    );
    assert!(
        ElementHandle::find_by_accessible_label(&a.ui, &a.t("friendsVanillaBody"))
            .next()
            .is_none(),
        "sin el cambio a Fabric"
    );
    a.snap("2-aviso-de-privacidad");
    // Cancelar no instala.
    click(&a.button(&a.t("cancel")));
    assert!(!a.ui.global::<FriendsState>().get_confirm_open());
    assert!(a.rec.take().is_empty());
    click(&a.one("friends-action"));
    click(&a.button(&a.t("friendsInstall")));
    assert_eq!(
        a.rec.take(),
        [format!(
            "lan-setup {FABRIC} switch=false {}",
            a.t("friendsBackupLabel")
        )]
    );
    assert!(a.ui.global::<FriendsState>().get_busy());
    a.snap("3-instalando");

    // Instalado y el juego cerrado: «Jugar».
    a.friends.set_up(FABRIC, Ok(Check::Enabled));
    settle();
    assert!(!a.ui.global::<FriendsState>().get_busy());
    assert_eq!(a.view(), FriendsView::Ready);
    // El detalle se vuelve a leer (el loader pudo cambiar) y con él el estado.
    assert_eq!(
        a.rec.take(),
        [format!("load-instance {FABRIC}")],
        "recarga la instancia"
    );
    a.detail
        .loaded(FABRIC, Ok(fixtures::detail::sample_detail(FABRIC).unwrap()));
    assert_eq!(a.rec.take(), [format!("lan-status {FABRIC}")]);
    a.friends.checked(FABRIC, Ok(Check::Enabled));
    settle();
    assert_eq!(a.label("friends-action"), a.t("play"));
    a.snap("4-listo");
    click(&a.one("friends-action"));
    assert_eq!(a.rec.take(), [format!("play {FABRIC}")]);
    assert!(a.ui.global::<FriendsState>().get_launching());
    assert_eq!(a.view(), FriendsView::Ready);

    // Juego abierto, sin link: se lee el log (por si lo abrió otro proceso).
    a.ctl.launch_done(FABRIC, Ok(7));
    settle();
    assert_eq!(a.view(), FriendsView::Waiting);
    assert!(
        by_id(&a.ui, "friends-action").is_empty(),
        "esperando: sin botón"
    );
    assert_eq!(a.rec.take(), [format!("lan-link {FABRIC}")]);
    a.snap("5-esperando-el-link");
    // Mientras espera, vuelve a mirar el log.
    i_slint_backend_testing::testing_backend::mock_elapsed_time(
        shard_ui::friends::LINK_POLL.as_millis() as u64,
    );
    assert_eq!(a.rec.take(), [format!("lan-link {FABRIC}")]);
    // Una lectura vacía no cambia nada.
    a.friends
        .link_read(FABRIC, a.friends.epoch(FABRIC), Ok(None));
    assert_eq!(a.view(), FriendsView::Waiting);

    // El link por el bus.
    a.event(Event::LanLink {
        game_id: 7,
        instance_id: FABRIC.into(),
        domain: DOMINIO.into(),
    });
    assert_eq!(a.view(), FriendsView::Link);
    assert_eq!(a.label("friends-domain"), DOMINIO);
    assert_eq!(a.label("friends-action"), a.t("friendsCopy"));
    a.snap("6-link-recibido");
    // Con el link no se sigue leyendo el log.
    i_slint_backend_testing::testing_backend::mock_elapsed_time(
        2 * shard_ui::friends::LINK_POLL.as_millis() as u64,
    );
    assert!(a.rec.take().is_empty());
    // «Copiar invitación» copia solo la dirección.
    click(&a.one("friends-action"));
    assert_eq!(a.rec.take(), [format!("copy {DOMINIO}")]);
    assert_eq!(a.toast(), a.t("friendsCopied"));

    // El link de otra instancia no se mezcla.
    a.event(Event::LanLinkEnded {
        game_id: 99,
        instance_id: FORGE.into(),
    });
    assert_eq!(a.view(), FriendsView::Link);
    // Dejó de publicar: vuelve a esperar.
    a.event(Event::LanLinkEnded {
        game_id: 7,
        instance_id: FABRIC.into(),
    });
    assert_eq!(a.view(), FriendsView::Waiting);
    a.event(Event::LanLink {
        game_id: 7,
        instance_id: FABRIC.into(),
        domain: "otra-vez.sa.e4mc.link".into(),
    });
    assert_eq!(a.label("friends-domain"), "otra-vez.sa.e4mc.link");
    // Se cierra el juego: sin link y listo para otra partida.
    a.event(Event::GameExited {
        game_id: 7,
        instance_id: FABRIC.into(),
        code: Some(0),
        seconds_played: 600,
    });
    assert_eq!(a.view(), FriendsView::Ready);
    assert!(by_id(&a.ui, "friends-domain").is_empty());
    a.rec.take();

    // Menú «Más»: «Qué es e4mc» abre la web; «Desactivar e4mc» lo desactiva.
    click(&a.one("friends-more"));
    assert!(a.ui.global::<FriendsState>().get_menu_open());
    a.snap("7-menu-mas");
    click(&a.button(&a.t("friendsAbout")));
    assert!(!a.ui.global::<FriendsState>().get_menu_open());
    assert_eq!(a.rec.take(), [format!("open {E4MC_URL}")]);
    click(&a.one("friends-more"));
    click(&a.button(&a.t("friendsTurnOff")));
    assert_eq!(a.rec.take(), [format!("lan-off {FABRIC}")]);
    a.friends.turned_off(FABRIC, Ok(Check::Missing));
    settle();
    assert_eq!(a.view(), FriendsView::Setup);
    assert_eq!(a.toast(), a.t("friendsTurnedOff"));
    // Sin e4mc, el menú no ofrece quitarlo.
    click(&a.one("friends-more"));
    assert!(
        ElementHandle::find_by_accessible_label(&a.ui, &a.t("friendsTurnOff"))
            .next()
            .is_none()
    );
    a.ui.global::<FriendsState>().set_menu_open(false);
    settle();

    // Con el juego abierto no se prepara: el botón se apaga y lo dice.
    a.ctl.set_phase(FABRIC, shard_ui::instances::Phase::Running);
    settle();
    assert_eq!(a.view(), FriendsView::Setup);
    assert_eq!(a.one("friends-action").accessible_enabled(), Some(false));
    assert_eq!(a.label("friends-close-game"), a.t("closeGameFirst"));
    a.snap("8-juego-abierto-sin-e4mc");
    // Un fallo al instalar se avisa y deja el botón como estaba.
    a.ctl.set_phase(FABRIC, shard_ui::instances::Phase::Idle);
    settle();
    a.ui.global::<FriendsState>().invoke_setup();
    a.rec.take();
    a.friends
        .set_up(FABRIC, Err(fail("offline", "Sin conexión")));
    settle();
    assert_eq!(a.toast(), "Sin conexión");
    assert_eq!(a.view(), FriendsView::Setup);
    assert!(!a.ui.global::<FriendsState>().get_busy());

    // El aviso quedó abierto y el juego arrancó por otro lado: aceptar no instala.
    click(&a.one("friends-action"));
    assert!(a.ui.global::<FriendsState>().get_confirm_open());
    a.ctl
        .set_phase(FABRIC, shard_ui::instances::Phase::Preparing);
    settle();
    click(&a.button(&a.t("friendsInstall")));
    assert!(
        a.rec.take().is_empty(),
        "con el juego en marcha no se instala"
    );
    a.ctl.set_phase(FABRIC, shard_ui::instances::Phase::Idle);
    settle();

    // Instalando en una, ir a otra y volver: sigue ocupada y no se lanza otra vez.
    a.ui.global::<FriendsState>().invoke_setup();
    assert_eq!(a.rec.take().len(), 1);
    a.open(FORGE);
    a.open(FABRIC);
    a.friends.checked(FABRIC, Ok(Check::Missing));
    settle();
    assert!(a.ui.global::<FriendsState>().get_busy(), "sigue instalando");
    a.ui.global::<FriendsState>().invoke_setup();
    assert!(
        !a.rec.take().iter().any(|c| c.starts_with("lan-setup")),
        "un solo lan_setup a la vez"
    );
    // El resultado llega aunque se esté viendo otra instancia y la libera.
    a.open(FORGE);
    a.friends.set_up(FABRIC, Ok(Check::Enabled));
    a.open(FABRIC);
    a.friends.checked(FABRIC, Ok(Check::Enabled));
    settle();
    assert!(!a.ui.global::<FriendsState>().get_busy());
    assert_eq!(a.view(), FriendsView::Ready);
    a.ui.hide().unwrap();
}

/// Un juego que ya estaba abierto (otra sesión, la CLI o el MCP): el link sale
/// del log al mostrar la pestaña.
fn juego_de_otro_proceso() {
    let a = App::new("es", fixtures::sample_instances());
    a.ctl.set_phase(FABRIC, shard_ui::instances::Phase::Running);
    a.open(FABRIC);
    a.friends.checked(FABRIC, Ok(Check::Enabled));
    settle();
    assert_eq!(a.view(), FriendsView::Waiting);
    assert_eq!(
        a.rec.take(),
        [
            format!("load-instance {FABRIC}"),
            format!("lan-status {FABRIC}"),
            format!("lan-link {FABRIC}"),
        ]
    );
    a.friends
        .link_read(FABRIC, a.friends.epoch(FABRIC), Ok(Some(DOMINIO.into())));
    settle();
    assert_eq!(a.view(), FriendsView::Link);
    // Una lectura pedida antes de que el link terminara (`/e4mc stop`) vuelve
    // tarde con el link viejo: no lo trae de vuelta.
    let antes = a.friends.epoch(FABRIC);
    a.event(Event::LanLinkEnded {
        game_id: 7,
        instance_id: FABRIC.into(),
    });
    assert_eq!(a.view(), FriendsView::Waiting);
    a.friends.link_read(FABRIC, antes, Ok(Some(DOMINIO.into())));
    settle();
    assert_eq!(a.view(), FriendsView::Waiting, "lectura vieja");
    // Una pedida después sí vale.
    a.friends.link_read(
        FABRIC,
        a.friends.epoch(FABRIC),
        Ok(Some("nuevo.sa.e4mc.link".into())),
    );
    settle();
    assert_eq!(a.label("friends-domain"), "nuevo.sa.e4mc.link");
    // Con el juego cerrado, una lectura tardía no trae un link viejo.
    a.ctl.set_phase(FABRIC, shard_ui::instances::Phase::Idle);
    settle();
    assert_eq!(a.view(), FriendsView::Ready);
    a.friends
        .link_read(FABRIC, a.friends.epoch(FABRIC), Ok(Some(DOMINIO.into())));
    settle();
    assert_eq!(a.view(), FriendsView::Ready);
    a.ui.hide().unwrap();
}

/// Vanilla: el diálogo dice que pasa a Fabric con una copia, con el aviso de
/// privacidad, y pide el cambio.
fn vanilla(lang: &'static str) {
    let a = App::new(lang, fixtures::sample_instances());
    a.open(VANILLA);
    a.rec.take();
    a.friends.checked(VANILLA, Ok(Check::Missing));
    settle();
    assert_eq!(a.view(), FriendsView::Vanilla);
    assert_eq!(a.label("friends-action"), a.t("friendsSetup"));
    a.snap("9-vanilla");
    click(&a.one("friends-action"));
    a.snap("10-cambiar-a-fabric");
    for key in ["friendsVanillaBody", "friendsPrivacy"] {
        assert!(
            ElementHandle::find_by_accessible_label(&a.ui, &a.t(key))
                .next()
                .is_some(),
            "el diálogo explica el cambio y el aviso: {key}"
        );
    }
    click(&a.button(&a.t("friendsSwitchInstall")));
    assert_eq!(
        a.rec.take(),
        [format!(
            "lan-setup {VANILLA} switch=true {}",
            a.t("friendsBackupLabel")
        )]
    );
    a.ui.hide().unwrap();
}

/// Sin build de e4mc: lo dice con el loader y la versión, sin botón.
fn sin_build(lang: &'static str) {
    let a = App::new(lang, fixtures::sample_instances());
    a.open(FORGE);
    a.friends.checked(
        FORGE,
        Ok(Check::Unsupported {
            loader: "forge".into(),
            mc: "1.20.1".into(),
        }),
    );
    settle();
    assert_eq!(a.view(), FriendsView::Unsupported);
    assert!(a.label("friends-lead").ends_with("Forge 1.20.1"));
    assert!(by_id(&a.ui, "friends-action").is_empty());
    a.snap("11-sin-build");
    // También si lo descubre al instalar.
    let b = App::new(lang, fixtures::sample_instances());
    b.open(FABRIC);
    b.friends.checked(FABRIC, Ok(Check::Missing));
    b.ui.global::<FriendsState>().invoke_setup();
    b.friends.set_up(
        FABRIC,
        Ok(Check::Unsupported {
            loader: "fabric".into(),
            mc: "1.21.4".into(),
        }),
    );
    settle();
    assert_eq!(b.view(), FriendsView::Unsupported);
    a.ui.hide().unwrap();
    b.ui.hide().unwrap();
}

/// Bedrock y Horizon no tienen la pestaña todavía; pedirla abre Ajustes.
fn sin_pestana() {
    let mut list = fixtures::sample_instances();
    list[1].loader = "horizon".into();
    list[2].loader = "bedrock".into();
    let (horizon, bedrock) = (list[1].id.clone(), list[2].id.clone());
    let a = App::new("es", list);
    // Bedrock has Content, Logs and Settings.
    for (id, tabs) in [(horizon, 6), (bedrock, 3)] {
        a.detail.open(&id, Some(InstanceTab::Friends));
        settle();
        assert!(!a.ui.global::<InstanceState>().get_friends(), "{id}");
        assert_eq!(a.detail.tab(), InstanceTab::Settings, "{id}");
        assert_eq!(by_id(&a.ui, "tab").len(), tabs, "{id}");
        assert!(by_id(&a.ui, "friends").is_empty(), "{id}");
    }
    a.ui.hide().unwrap();
}

#[test]
fn pestana_amigos() {
    slint::platform::set_platform(Box::new(i_slint_backend_testing::TestingBackend::new(
        i_slint_backend_testing::TestingBackendOptions {
            mock_time: true,
            threading: false,
            renderer_name: Some("software".into()),
        },
    )))
    .expect("plataforma");
    for lang in ["es", "en"] {
        fabric(lang);
        vanilla(lang);
        sin_build(lang);
    }
    juego_de_otro_proceso();
    sin_pestana();
}
