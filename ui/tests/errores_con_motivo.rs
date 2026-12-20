//! The error notices of the screens give the reason that the core provides
//! (`errors::Failure`), not a fixed «Algo salió mal»: deleting an instance with the game
//! open asks to close it; switching or removing an account shows its cause.
//!
//! A single `#[test]`: the Slint test backend starts once per process.

mod comun;
use comun::NoActions;

use std::rc::Rc;

use shard_ui::MainWindow;
use shard_ui::accounts::Accounts;
use shard_ui::controller::Controller;
use shard_ui::errors::Failure;
use shard_ui::fixtures::{self, Recorder};
use shard_ui::i18n;
use shard_ui::instance::InstanceDetail;
use slint::ComponentHandle;

struct App {
    ui: MainWindow,
    detail: Rc<InstanceDetail>,
    acc: Rc<Accounts>,
}

fn app(lang: &str) -> App {
    let ui = MainWindow::new().unwrap();
    ui.set_animate_background(false);
    let ctl = Controller::new(&ui, lang, Box::new(|| fixtures::NOW), Box::new(NoActions));
    ctl.set_instances(fixtures::sample_instances());
    ui.set_animate_background(false);
    let rec = Recorder::default();
    let detail = InstanceDetail::new(&ui, ctl.clone(), Box::new(rec.clone()));
    let acc = Accounts::new(&ui, ctl, Box::new(rec.clone()), Box::new(|| 0));
    acc.set_accounts(Ok(fixtures::sample_accounts()));
    ui.show().unwrap();
    App { ui, detail, acc }
}

/// The already translated failure, as the backend builds it with `Failure::new`.
fn fallo(lang: &str, e: lcore::Error) -> Failure {
    Failure::new(lang, &e)
}

fn aviso_de_error(ui: &MainWindow) -> Option<String> {
    ui.get_toast_error()
        .then(|| ui.get_toast_message().to_string())
}

#[test]
fn los_avisos_de_error_dicen_el_motivo() {
    slint::platform::set_platform(Box::new(i_slint_backend_testing::TestingBackend::new(
        i_slint_backend_testing::TestingBackendOptions {
            mock_time: true,
            threading: false,
            renderer_name: Some("software".into()),
        },
    )))
    .unwrap();
    for lang in ["es", "en"] {
        let a = app(lang);
        let texto = |k| i18n::text(lang, k);

        // Deleting with the game open: it asks to close it.
        a.detail.deleted(
            "survival-amigos",
            "Survival",
            Err(fallo(
                lang,
                lcore::Error::InstanceRunning("survival-amigos".into()),
            )),
        );
        assert_eq!(
            aviso_de_error(&a.ui),
            Some(texto("closeGameFirst")),
            "{lang}: borrar con el juego abierto"
        );

        // Switching to an account that no longer exists.
        a.acc
            .activated(Err(fallo(lang, lcore::Error::AccountNotFound("a2".into()))));
        assert_eq!(
            aviso_de_error(&a.ui),
            Some(texto("errAccountNotFound")),
            "{lang}: cambiar de cuenta"
        );

        // Removing an account when the secret store fails.
        a.acc.removed(
            "NadiaK",
            Err(fallo(lang, lcore::Error::Secrets("sin llavero".into()))),
        );
        assert_eq!(
            aviso_de_error(&a.ui),
            Some(texto("errSecrets")),
            "{lang}: quitar cuenta"
        );
    }
}
