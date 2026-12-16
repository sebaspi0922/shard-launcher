//! Los iconos de los mundos que guarda la UI son solo los de la lista de la
//! instancia abierta: al cambiar de instancia o al quitar un mundo se sueltan,
//! y cada uno ocupa como mucho `ICON_SIDE`² píxeles.
//!
//! Un solo `#[test]`: el backend de pruebas de Slint se inicia una vez por
//! proceso.

use std::path::{Path, PathBuf};

use lcore::world::WorldInfo;
use shard_ui::controller::{Actions, Controller};
use shard_ui::fixtures::{self, Recorder};
use shard_ui::instance::InstanceDetail;
use shard_ui::worlds::{ICON_SIDE, Worlds};
use shard_ui::{InstanceTab, MainWindow};
use slint::ComponentHandle;

struct NoActions;

impl Actions for NoActions {
    fn play(&self, _: &str) {}
}

const ID: &str = "survival-amigos";
const MUNDOS: usize = 4;
/// Lo que ocupa un icono ya reducido.
const ICONO: usize = (ICON_SIDE * ICON_SIDE * 4) as usize;

/// Mundo de la fixture con el icono en `icon`.
fn mundo(i: usize, icon: PathBuf) -> WorldInfo {
    let mut w = fixtures::worlds::sample_worlds().remove(0);
    w.folder = format!("mundo{i}");
    w.name = format!("Mundo {i}");
    w.icon = Some(icon);
    w
}

fn escribe_icono(dir: &Path, i: usize) -> PathBuf {
    let ruta = dir.join(format!("mundo{i}.png"));
    // Más grande que ICON_SIDE: al guardarlo se reduce.
    image::RgbaImage::from_pixel(256, 256, image::Rgba([40 + i as u8, 90, 140, 255]))
        .save(&ruta)
        .unwrap();
    ruta
}

#[test]
fn los_iconos_de_mundos_se_sueltan_al_quitarlos_y_al_cambiar_de_instancia() {
    slint::platform::set_platform(Box::new(i_slint_backend_testing::TestingBackend::new(
        i_slint_backend_testing::TestingBackendOptions {
            mock_time: true,
            threading: false,
            renderer_name: Some("software".into()),
        },
    )))
    .unwrap();
    let ui = MainWindow::new().unwrap();
    ui.window().set_size(slint::LogicalSize::new(1280.0, 800.0));
    let ctl = Controller::new(&ui, "es", Box::new(|| fixtures::NOW), Box::new(NoActions));
    ctl.set_instances(fixtures::sample_instances());
    let rec = Recorder::default();
    let detail = InstanceDetail::new(&ui, ctl.clone(), Box::new(rec.clone()));
    let worlds = Worlds::new(
        &ui,
        &detail,
        Box::new(rec.clone()),
        Box::new(|| fixtures::NOW),
    );
    ui.show().unwrap();

    let dir = tempfile::tempdir().unwrap();
    let lista: Vec<WorldInfo> = (0..MUNDOS)
        .map(|i| mundo(i, escribe_icono(dir.path(), i)))
        .collect();

    detail.open(ID, Some(InstanceTab::Worlds));
    detail.loaded(ID, Ok(fixtures::detail::sample_detail(ID).unwrap()));
    worlds.listed(ID, Ok(lista.clone()));
    assert_eq!(
        worlds.icons_bytes(),
        MUNDOS * ICONO,
        "uno por mundo, reducido"
    );

    // Quitar un mundo suelta su icono.
    worlds.deleted(ID, "mundo0", "Mundo 0", Ok(()));
    assert_eq!(worlds.icons_bytes(), (MUNDOS - 1) * ICONO);

    // Una lista nueva sin dos de ellos también.
    worlds.listed(ID, Ok(lista[2..].to_vec()));
    assert_eq!(worlds.icons_bytes(), (MUNDOS - 2) * ICONO);

    // Otra instancia: no se arrastra nada de la anterior.
    detail.open("vanilla-puro", Some(InstanceTab::Worlds));
    assert_eq!(
        worlds.icons_bytes(),
        0,
        "los iconos de la instancia anterior"
    );
}
