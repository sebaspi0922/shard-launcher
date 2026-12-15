//! Topes de las cachés de imágenes (#20, B026), vistos desde fuera: los
//! favicons de servidores, las vistas previas de capas y los fondos del visor
//! de skins no crecen sin límite. Una imagen que sigue en la caché sale con el
//! mismo búfer de píxeles; si salió, se vuelve a crear y el búfer es otro.
//!
//! Un solo `#[test]` (el backend de pruebas de Slint se inicia una vez por
//! proceso). El tope de los paisajes (64 MiB) está en `tope_de_paisajes.rs`.

use std::io::Cursor;
use std::rc::Rc;

use base64::Engine as _;
use shard_ui::accounts::Accounts;
use shard_ui::controller::{Actions, Controller};
use shard_ui::fixtures::{self, Recorder};
use shard_ui::skin::sample_cape;
use shard_ui::skins::{CapeRef, Profile, SkinRef, Skins};
use shard_ui::{MainWindow, SkinsState};
use slint::platform::WindowEvent;
use slint::{ComponentHandle, Image, Model, Rgba8Pixel};

/// Acciones que no hacen nada: aquí solo importan las cachés.
struct Nada;

impl Actions for Nada {
    fn play(&self, _: &str) {}
}

/// Dónde están los píxeles de la imagen: dos imágenes que salen de la misma
/// caché comparten búfer; una creada de nuevo, no.
fn bufer(img: &Image) -> *const Rgba8Pixel {
    img.to_rgba8()
        .expect("imagen de píxeles")
        .as_slice()
        .as_ptr()
}

/// PNG de `lado`×`lado` de un solo color (distinto para cada `n`), en base64.
fn favicon_png(n: u32, lado: u32) -> String {
    let color = image::Rgba([n as u8, (n >> 8) as u8, 99, 255]);
    let img = image::RgbaImage::from_pixel(lado, lado, color);
    let mut png = Vec::new();
    img.write_to(&mut Cursor::new(&mut png), image::ImageFormat::Png)
        .unwrap();
    base64::engine::general_purpose::STANDARD.encode(png)
}

/// Controlador y Skins sobre una cuenta de Microsoft activa, como en la app.
fn app() -> (MainWindow, Rc<Controller>, Rc<Skins>) {
    let ui = MainWindow::new().unwrap();
    ui.window().set_size(slint::LogicalSize::new(1280.0, 800.0));
    ui.set_animate_background(false);
    let ctl = Controller::new(&ui, "es", Box::new(|| fixtures::NOW), Box::new(Nada));
    let rec = Recorder::default();
    let acc = Accounts::new(&ui, ctl.clone(), Box::new(rec.clone()), Box::new(|| 0));
    let skins = Skins::new(&ui, ctl.clone(), acc.clone(), Box::new(rec.clone()));
    acc.set_accounts(Ok(fixtures::sample_accounts()));
    (ui, ctl, skins)
}

/// Favicons de servidores: el tope es de 8 MiB. Con favicons de 1 MiB (512x512)
/// el primero ya no está al llegar al noveno, y el último sí.
fn los_favicons_tienen_tope() {
    let (_ui, ctl, _skins) = app();
    let b64: Vec<String> = (0..12).map(|n| favicon_png(n, 512)).collect();
    let primero = ctl.favicon(&b64[0]).expect("favicon válido");
    assert_eq!(
        bufer(&ctl.favicon(&b64[0]).unwrap()),
        bufer(&primero),
        "un favicon recién guardado sale de la caché"
    );
    for b in &b64[1..11] {
        ctl.favicon(b).unwrap();
    }
    let ultimo = ctl.favicon(&b64[11]).unwrap();
    assert_eq!(
        bufer(&ctl.favicon(&b64[11]).unwrap()),
        bufer(&ultimo),
        "el último sigue en la caché"
    );
    assert_ne!(
        bufer(&ctl.favicon(&b64[0]).unwrap()),
        bufer(&primero),
        "el primero se sacó por el tope"
    );
}

/// Un favicon liso de 8192×8192 (1 bit) cabe en pocos KB pero ocuparía 256 MiB en
/// RGBA: no se decodifica (o, si se decodificara, no pasaría de 16 MiB).
/// Auxiliar (sin `#[test]`): la llama `las_caches_de_imagenes_tienen_tope`.
fn un_favicon_enorme_no_se_decodifica() {
    let (_ui, ctl, _skins) = app();
    let mut png = Vec::new();
    let mut enc = png::Encoder::new(&mut png, 8192, 8192);
    enc.set_color(png::ColorType::Grayscale);
    enc.set_depth(png::BitDepth::One);
    enc.set_compression(png::Compression::Fast);
    let mut w = enc.write_header().unwrap();
    w.write_image_data(&vec![0u8; 8192 / 8 * 8192]).unwrap();
    w.finish().unwrap();
    let b64 = base64::engine::general_purpose::STANDARD.encode(png);
    let bytes = ctl.favicon(&b64).map_or(0, |i| {
        i.size().width as usize * i.size().height as usize * 4
    });
    assert!(
        bytes <= 16 << 20,
        "el favicon ocupa {bytes} bytes (tope {})",
        16 << 20
    );
}

/// Fondos del visor de skins (`stage`): la caché guarda hasta 8 tamaños y no
/// más, aunque la ventana se redimensione sin parar.
fn los_fondos_del_visor_tienen_tope() {
    let (ui, _ctl, _skins) = app();
    let st = ui.global::<SkinsState>();
    let tamano = |i: u32| (200.0 + i as f32, 300.0);
    let fondo = |i: u32| st.invoke_stage(tamano(i).0, tamano(i).1);
    let primeros: Vec<Image> = (0..8).map(fondo).collect();
    for (i, img) in primeros.iter().enumerate() {
        assert_eq!(
            bufer(&fondo(i as u32)),
            bufer(img),
            "los 8 primeros tamaños siguen guardados ({i})"
        );
    }
    for i in 8..100 {
        fondo(i);
    }
    assert_ne!(
        bufer(&fondo(0)),
        bufer(&primeros[0]),
        "con cien tamaños el primero ya no está guardado"
    );
}

/// Vistas previas de capas: el tope es de 16 MiB. A escala 4 cada una pesa unos
/// 340 KB: con unas pocas siguen guardadas y con sesenta ya se sacaron.
fn las_vistas_previas_de_capas_tienen_tope() {
    let (ui, _ctl, skins) = app();
    ui.window()
        .dispatch_event(WindowEvent::ScaleFactorChanged { scale_factor: 4.0 });
    let capas: Vec<CapeRef> = (0..60)
        .map(|i| CapeRef {
            id: format!("c{i}"),
            url: format!("http://textures.minecraft.net/texture/capa-{i}"),
            alias: None,
            active: i == 0,
        })
        .collect();
    let perfil = Profile {
        skins: vec![SkinRef {
            url: fixtures::SKIN_URL.into(),
            slim: true,
            active: true,
        }],
        capes: capas.clone(),
    };
    skins.set_profile("a1", skins.profile_seq(), Ok(perfil));
    // La primera fila es «sin capa»: la capa i está en la fila i + 1.
    let previa = |i: usize| {
        ui.global::<SkinsState>()
            .get_capes()
            .row_data(i + 1)
            .unwrap()
            .preview
    };
    for (i, c) in capas.iter().enumerate().take(3) {
        skins.texture_loaded(
            &c.url,
            Some(sample_cape(0xFF000000 | (i as u32 * 40_000), 0xFFFFFFFF)),
        );
    }
    let primera = previa(0);
    skins.refresh();
    assert_eq!(
        bufer(&previa(0)),
        bufer(&primera),
        "con tres capas la previa sigue guardada"
    );
    for (i, c) in capas.iter().enumerate().skip(3) {
        skins.texture_loaded(
            &c.url,
            Some(sample_cape(0xFF000000 | (i as u32 * 40_000), 0xFFFFFFFF)),
        );
    }
    let primera = previa(0);
    skins.refresh();
    assert_ne!(
        bufer(&previa(0)),
        bufer(&primera),
        "con sesenta capas se sacó la primera"
    );
}

#[test]
fn las_caches_de_imagenes_tienen_tope() {
    slint::platform::set_platform(Box::new(i_slint_backend_testing::TestingBackend::new(
        i_slint_backend_testing::TestingBackendOptions {
            mock_time: true,
            threading: false,
            renderer_name: Some("software".into()),
        },
    )))
    .unwrap();
    los_favicons_tienen_tope();
    un_favicon_enorme_no_se_decodifica();
    los_fondos_del_visor_tienen_tope();
    las_vistas_previas_de_capas_tienen_tope();
}
