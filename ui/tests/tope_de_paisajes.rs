//! La caché de paisajes tiene tope (#20, B026): 64 MiB. Con un paisaje chico
//! y otro que por sí solo pasa del tope, el chico se saca y hay que pintarlo
//! otra vez, y el grande sigue guardado. Sin tope, nunca se repintaría el chico.
//!
//! Es el único test que pinta tanto: para pasar de 64 MiB hacen falta más de
//! 16,8 millones de píxeles (el lienzo es de f64, así que ocupa más de 500 MB
//! un momento y tarda unos segundos en debug); no se puede probar con menos
//! sin tocar la constante.

use shard_ui::MainWindow;
use shard_ui::controller::{Actions, Controller};
use shard_ui::fixtures;

/// Acciones que no hacen nada: aquí solo importan los paisajes.
struct Nada;

impl Actions for Nada {
    fn play(&self, _: &str) {}
}

#[test]
fn la_cache_de_paisajes_tiene_tope() {
    slint::platform::set_platform(Box::new(i_slint_backend_testing::TestingBackend::new(
        i_slint_backend_testing::TestingBackendOptions {
            mock_time: true,
            threading: false,
            renderer_name: Some("software".into()),
        },
    )))
    .unwrap();
    let ui = MainWindow::new().unwrap();
    let ctl = Controller::new(&ui, "es", Box::new(|| fixtures::NOW), Box::new(Nada));
    // A escala 1, 4400x4000 son 70,4 MB (más que los 64 MiB).
    ctl.landscape("chico", 18.0, 100.0, 100.0);
    ctl.landscape("grande", 18.0, 4400.0, 4000.0);
    assert_eq!(ctl.landscapes_painted(), 2);
    ctl.landscape("grande", 18.0, 4400.0, 4000.0);
    assert_eq!(ctl.landscapes_painted(), 2, "el último sigue en la caché");
    ctl.landscape("chico", 18.0, 100.0, 100.0);
    assert_eq!(ctl.landscapes_painted(), 3, "el chico se sacó por el tope");
}
