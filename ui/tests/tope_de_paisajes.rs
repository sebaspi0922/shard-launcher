//! The landscape cache has a cap (#20, B026): 64 MiB. With a small landscape and another
//! that alone exceeds the cap, the small one is evicted and has to be painted again, and the
//! large one stays stored. Without a cap, the small one would never be repainted.
//!
//! It is the only test that paints this much: to go over 64 MiB more than 16.8 million
//! pixels are needed (the canvas is f64, so it takes more than 500 MB for a moment and takes
//! a few seconds in debug); it cannot be tested with less without touching the constant.

mod comun;
use comun::NoActions;

use shard_ui::MainWindow;
use shard_ui::controller::Controller;
use shard_ui::fixtures;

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
    let ctl = Controller::new(&ui, "es", Box::new(|| fixtures::NOW), Box::new(NoActions));
    // At scale 1, 4400x4000 is 70.4 MB (more than the 64 MiB).
    ctl.landscape("chico", 18.0, 100.0, 100.0);
    ctl.landscape("grande", 18.0, 4400.0, 4000.0);
    assert_eq!(ctl.landscapes_painted(), 2);
    ctl.landscape("grande", 18.0, 4400.0, 4000.0);
    assert_eq!(ctl.landscapes_painted(), 2, "el último sigue en la caché");
    ctl.landscape("chico", 18.0, 100.0, 100.0);
    assert_eq!(ctl.landscapes_painted(), 3, "el chico se sacó por el tope");
}
