//! Piezas comunes de las propiedades con la UI de verdad: la configuración de
//! proptest, la ventana de pruebas y un registro estructurado de lo que la UI
//! pide al núcleo (con los números de turno que el backend devolvería).

use std::cell::RefCell;
use std::rc::Rc;

use proptest::test_runner::{Config, RngSeed, TestError, TestRunner};
use shard_ui::MainWindow;
use shard_ui::accounts::{AccountActions, Accounts};
use shard_ui::controller::{Actions, Controller};
use shard_ui::fixtures;
use shard_ui::skins::{Apply, SkinActions, Skins};
use slint::ComponentHandle;

/// Semilla fija y sin persistencia: CI determinista.
pub fn config(cases: u32) -> Config {
    Config {
        cases,
        rng_seed: RngSeed::Fixed(0x53_4841_5244),
        failure_persistence: None,
        ..Config::default()
    }
}

/// Backend de pruebas de Slint (una vez por proceso, antes de crear nada).
pub fn iniciar_backend() {
    slint::platform::set_platform(Box::new(i_slint_backend_testing::TestingBackend::new(
        i_slint_backend_testing::TestingBackendOptions {
            mock_time: true,
            threading: false,
            renderer_name: Some("software".into()),
        },
    )))
    .unwrap();
}

/// Corre una propiedad y, si falla, se detiene con el caso mínimo.
pub fn run<S: proptest::strategy::Strategy>(
    cases: u32,
    strategy: S,
    test: impl Fn(S::Value) -> Result<(), proptest::test_runner::TestCaseError>,
) where
    S::Value: std::fmt::Debug,
{
    let mut runner = TestRunner::new(config(cases));
    match runner.run(&strategy, test) {
        Ok(()) => {}
        Err(TestError::Fail(why, input)) => panic!("{why}\nentrada mínima: {input:#?}"),
        Err(e) => panic!("{e}"),
    }
}

pub struct NoActions;

impl Actions for NoActions {
    fn open_instance(&self, _: &str) {}
    fn play(&self, _: &str) {}
    fn new_instance(&self) {}
    fn show_trash(&self) {}
}

/// Ventana y controlador de pruebas, sin cuentas ni nada más.
pub fn shell() -> (MainWindow, Rc<Controller>) {
    let ui = MainWindow::new().unwrap();
    ui.window().set_size(slint::LogicalSize::new(1280.0, 800.0));
    ui.set_animate_background(false);
    let ctl = Controller::new(&ui, "es", Box::new(|| fixtures::NOW), Box::new(NoActions));
    ctl.set_instances(fixtures::sample_instances());
    ui.set_animate_background(false);
    (ui, ctl)
}

/// Lo que la UI pidió al núcleo.
#[derive(Debug, Clone, PartialEq)]
pub enum Req {
    LoadAccounts,
    Profile {
        account: String,
        seq: u64,
    },
    Texture(String),
    Apply {
        account: String,
        turn: u64,
    },
    Reset {
        account: String,
        turn: u64,
    },
    Cape {
        account: String,
        id: Option<String>,
        turn: u64,
    },
    AddOffline {
        attempt: u64,
    },
    BeginLogin {
        attempt: u64,
    },
    CancelLogin,
}

#[derive(Clone, Default)]
pub struct Rec(pub Rc<RefCell<Vec<Req>>>);

impl Rec {
    fn push(&self, r: Req) {
        self.0.borrow_mut().push(r);
    }

    /// Lo pedido desde la última vez (y lo vacía).
    pub fn take(&self) -> Vec<Req> {
        std::mem::take(&mut self.0.borrow_mut())
    }
}

impl AccountActions for Rec {
    fn load(&self) {
        self.push(Req::LoadAccounts);
    }
    fn set_active(&self, _: &str) {}
    fn remove(&self, _: &str, _: &str) {}
    fn add_offline(&self, _: &str, attempt: u64) {
        self.push(Req::AddOffline { attempt });
    }
    fn begin_login(&self, attempt: u64) {
        self.push(Req::BeginLogin { attempt });
    }
    fn cancel_login(&self) {
        self.push(Req::CancelLogin);
    }
    fn open_url(&self, _: &str) {}
    fn load_face(&self, _: &str) {}
}

impl SkinActions for Rec {
    fn load_profile(&self, account: &str, seq: u64) {
        self.push(Req::Profile {
            account: account.into(),
            seq,
        });
    }
    fn load_texture(&self, url: &str) {
        self.push(Req::Texture(url.into()));
    }
    fn pick_file(&self, _: &str) {}
    fn load_local(&self, _: &str) {}
    fn apply(&self, account: &str, _: &Apply, turn: u64) {
        self.push(Req::Apply {
            account: account.into(),
            turn,
        });
    }
    fn reset(&self, account: &str, turn: u64) {
        self.push(Req::Reset {
            account: account.into(),
            turn,
        });
    }
    fn cape(&self, account: &str, id: Option<&str>, turn: u64) {
        self.push(Req::Cape {
            account: account.into(),
            id: id.map(str::to_owned),
            turn,
        });
    }
}

/// Cuentas y Skins con el registro `Rec`; el reloj del login lo mueve el test.
pub struct App {
    pub ui: MainWindow,
    pub acc: Rc<Accounts>,
    pub skins: Rc<Skins>,
    pub rec: Rec,
    pub clock: Rc<std::cell::Cell<u64>>,
}

/// `ids` = cuentas de Microsoft; la primera está activa. Lo pedido al crear
/// la ventana queda en `rec` (la lista y el perfil de la primera).
pub fn app(ids: &[&str]) -> App {
    let (ui, ctl) = shell();
    let rec = Rec::default();
    let clock = Rc::new(std::cell::Cell::new(0u64));
    let c = clock.clone();
    let acc = Accounts::new(
        &ui,
        ctl.clone(),
        Box::new(rec.clone()),
        Box::new(move || c.get()),
    );
    let skins = Skins::new(&ui, ctl, acc.clone(), Box::new(rec.clone()));
    acc.set_accounts(Ok(accounts(ids, 0)));
    ui.show().unwrap();
    App {
        ui,
        acc,
        skins,
        rec,
        clock,
    }
}

/// Cuentas de Microsoft con la `active`-ésima marcada.
pub fn accounts(ids: &[&str], active: usize) -> Vec<shard_ui::accounts::Account> {
    ids.iter()
        .enumerate()
        .map(|(i, id)| shard_ui::accounts::Account {
            id: (*id).into(),
            name: format!("Jugador_{id}"),
            microsoft: true,
            unavailable: false,
            skin_url: None,
            active: i == active,
        })
        .collect()
}

pub fn failure(kind: &str) -> shard_ui::errors::Failure {
    shard_ui::errors::Failure {
        kind: kind.into(),
        cause: None,
        message: "falló".into(),
        detail: "detalle".into(),
    }
}

/// Secuencias por rondas: unas cuantas acciones del usuario y después algunas
/// respuestas (que así llegan tarde, cuando ya cambió lo que se pidió). Una
/// mezcla uniforme casi nunca junta «pedir, cambiar, y que llegue la vieja».
pub fn rounds<T: std::fmt::Debug + 'static>(
    actions: impl proptest::strategy::Strategy<Value = T> + 'static,
    answers: impl proptest::strategy::Strategy<Value = T> + 'static,
) -> impl proptest::strategy::Strategy<Value = Vec<T>> {
    use proptest::prelude::*;
    prop::collection::vec(
        (
            prop::collection::vec(actions, 1..5),
            prop::collection::vec(answers, 0..5),
        ),
        1..4,
    )
    .prop_map(|rounds| {
        rounds
            .into_iter()
            .flat_map(|(a, d)| a.into_iter().chain(d))
            .collect()
    })
}
