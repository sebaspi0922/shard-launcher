//! The two things a pointer and a keyboard need: a focus ring that is seen over any art, and
//! controls that answer in at least 36 × 36.

mod comun;
mod escenas;
#[path = "contraste/medidor.rs"]
#[allow(dead_code)]
mod medidor;

use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};

use comun::teclado::{quitar_foco, tab_hasta};
use escenas::{Ctx, Montada, SCENES, Scene, asentar, iniciar_plataforma, montar};
use i_slint_core::items::TouchArea;
use medidor::{Caja, Nodo, Rgb, arbol, corta, enfocado, hex, linaje};
use shard_ui::prefs::UiPrefs;
use shard_ui::theme::Style;
use shard_ui::{HomeState, LoadState, MainWindow, Palette, SettingsState, i18n};
use slint::{Color, ComponentHandle, Image, Rgba8Pixel, SharedPixelBuffer};

fn refs() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../tools/paridad/ref")
}

fn monta(name: &str, viewport: Option<(u32, u32, f32)>) -> Montada {
    let scene = SCENES.iter().find(|s| s.name == name).expect(name);
    let m = montar(scene, &refs(), viewport);
    (scene.setup)(&m.ctx());
    m
}

fn rgb(c: Color) -> Rgb {
    [c.red(), c.green(), c.blue()]
}

fn cerca(a: Rgb, b: Rgb) -> bool {
    a.iter().zip(b).all(|(a, b)| a.abs_diff(b) <= 3)
}

/// The ring around the focused control, in the middle of its top and of its left edge: the
/// accent and, between it and the control, the black line. With 9:1 from one to the other, one of
/// the two has 3:1 with whatever is behind (3 × 3), so the background is not measured.
fn el_anillo_lleva_su_halo(ui: &MainWindow, donde: &str) {
    let n = arbol(ui);
    let c = n[enfocado(ui, &n).expect(donde)].caja;
    let escala = ui.window().scale_factor();
    let foto = ui.window().take_snapshot().expect("captura");
    let pixel = |x: f32, y: f32| {
        let (x, y) = ((x * escala) as usize, (y * escala) as usize);
        let p = foto.as_slice()[y * foto.width() as usize + x];
        [p.r, p.g, p.b]
    };
    let accent = rgb(ui.global::<Palette>().get_accent());
    let (mx, my) = (c[0] + c[2] / 2.0, c[1] + c[3] / 2.0);
    for (borde, anillo, halo) in [
        ("arriba", pixel(mx, c[1] - 3.0), pixel(mx, c[1] - 1.0)),
        ("izquierda", pixel(c[0] - 3.0, my), pixel(c[0] - 1.0, my)),
    ] {
        let que = format!("{donde}, {borde}: {} y {}", hex(anillo), hex(halo));
        assert!(cerca(anillo, accent), "{que}: el anillo no es del acento");
        assert!(cerca(halo, [0, 0, 0]), "{que}: el halo no es negro");
        let ratio = medidor::contraste(anillo, halo);
        assert!(ratio >= 9.0, "{que}: {ratio:.2}:1");
    }
}

#[test]
fn el_halo_separa_el_anillo_del_arte() {
    iniciar_plataforma();
    let grande = Some((2560, 1600, 2.0));
    for estilo in Style::ALL {
        let viste = |m: &Montada| {
            m.ctl.set_prefs(UiPrefs {
                style: estilo,
                first_run_done: Some(true),
                ..Default::default()
            });
            asentar(&m.ui);
        };

        let m = monta("home_es", grande);
        viste(&m);
        // White shows a halo that is not opaque; on the accent the ring alone disappears.
        let accent = m.ui.global::<Palette>().get_accent();
        for liso in [Color::from_rgb_u8(255, 255, 255), accent] {
            let [r, g, b] = rgb(liso);
            let mut buf = SharedPixelBuffer::<Rgba8Pixel>::new(8, 8);
            buf.make_mut_slice().fill(Rgba8Pixel::new(r, g, b, 255));
            m.ui.global::<HomeState>()
                .set_hero_art(Image::from_rgba8(buf));
            tab_hasta(&m.ui, 60, |f| f.id == "hero-play-btn").expect("Tab llega a «Jugar»");
            let donde = format!("{estilo:?}, el héroe sobre {}", hex([r, g, b]));
            el_anillo_lleva_su_halo(&m.ui, &donde);
            quitar_foco(&m.ui);
        }
        m.ui.hide().unwrap();

        let m = monta("instances_grid_es", grande);
        viste(&m);
        tab_hasta(&m.ui, 60, |f| f.id == "card-play").expect("Tab llega a una tarjeta");
        el_anillo_lleva_su_halo(&m.ui, &format!("{estilo:?}, una tarjeta"));
        m.ui.hide().unwrap();
    }
}

/// The ring of a selector. In some it is inside the group, clear of the edge that is painted over
/// it, also where both are a single pixel. In the others it is around, and the page scrolls enough
/// to show all of it.
#[test]
fn el_anillo_de_un_selector_se_ve_entero() {
    iniciar_plataforma();
    for (w, h, sistema) in [
        (768, 480, 1.0),
        (960, 600, 1.0),
        (1280, 800, 1.0),
        (2560, 1600, 2.0),
    ] {
        for (escena, opcion) in [
            ("content_target_es", "Modrinth"),
            ("skins_es", "Archivo PNG"),
            ("settings_es", "Canal de actualizaciones"),
            ("settings_appearance_es", "Idioma"),
        ] {
            let donde = format!("{escena}, «{opcion}», a {w} × {h}");
            let m = monta(escena, Some((w, h, sistema)));
            asentar(&m.ui);
            tab_hasta(&m.ui, 60, |f| f.etiqueta == opcion).expect(&donde);
            let n = arbol(&m.ui);
            let [x, y, ancho, alto] = n.iter().find(|k| k.es("FocusMark")).expect(&donde).caja;
            let escala = m.ui.window().scale_factor();
            let foto = m.ui.window().take_snapshot().expect("captura");
            let accent = rgb(m.ui.global::<Palette>().get_accent());
            // Some pixel of the 2 px of the line is all accent.
            let linea = |x: f32, y: f32| {
                let (x, y) = ((x * escala) as usize, (y * escala) as usize);
                // Cut by the edge of the window, there is no pixel.
                foto.as_slice()
                    .get(y * foto.width() as usize + x)
                    .is_some_and(|p| cerca([p.r, p.g, p.b], accent))
            };
            let (mx, my) = (x + ancho / 2.0, y + alto / 2.0);
            let grueso = [0.0, 0.5, 1.0, 1.5];
            for (lado, se_ve) in [
                ("arriba", grueso.iter().any(|d| linea(mx, y + d))),
                (
                    "abajo",
                    grueso.iter().any(|d| linea(mx, y + alto - 0.1 - d)),
                ),
                ("izquierda", grueso.iter().any(|d| linea(x + d, my))),
                (
                    "derecha",
                    grueso.iter().any(|d| linea(x + ancho - 0.1 - d, my)),
                ),
            ] {
                assert!(se_ve, "{donde}: {lado} no se ve el anillo");
            }
            m.ui.hide().unwrap();
        }
    }
}

/// Roles of what is pressed. A text field is not: its box is what the design says, and all of it
/// takes the click.
const SE_PULSAN: [&str; 8] = [
    "Button",
    "Checkbox",
    "RadioButton",
    "Switch",
    "Combobox",
    "Slider",
    "Tab",
    "ListItem",
];

const LADO: f32 = 36.0;

/// Smaller on purpose: closing a game asks for aim, and the small «Parar» keeps the 34 px it was
/// accepted with.
fn es_un_parar_pequeno(n: &Nodo, lang: &str) -> bool {
    let label = &n.acc.as_ref().unwrap().etiqueta;
    n.es("PlayButton")
        && ["launchStop", "launchStopping"]
            .iter()
            .any(|k| *label == i18n::text(lang, k))
}

/// The controls that are whole on screen, with what of each one answers to the pointer.
fn areas(n: &[Nodo]) -> HashMap<usize, Vec<Caja>> {
    let se_pulsa = |k: usize| {
        n[k].acc
            .as_ref()
            .is_some_and(|a| SE_PULSAN.contains(&a.rol.as_str()))
    };
    let mut out: HashMap<usize, Vec<Caja>> = HashMap::new();
    for j in 0..n.len() {
        if n[j].item.downcast::<TouchArea>().is_none() {
            continue;
        }
        let Some(c) = linaje(n, j).find(|&k| se_pulsa(k)) else {
            continue;
        };
        // A row can have areas that only show a tooltip.
        if n[c].acc.as_ref().unwrap().rol == "ListItem" && n[j].es("TipArea") {
            continue;
        }
        let (caja, v) = (n[c].caja, n[c].visible());
        let entero = caja[2] >= 1.0 && caja.iter().zip(v).all(|(a, b)| (a - b).abs() < 0.01);
        if entero {
            out.entry(c).or_default().push(n[j].visible());
        }
    }
    out
}

/// The layer of the window (page, menu, dialog) an item is in.
fn capa(n: &[Nodo], i: usize) -> Option<usize> {
    let l: Vec<usize> = linaje(n, i).collect();
    l.len().checked_sub(2).map(|k| l[k])
}

/// What one screen has, for the whole test.
#[derive(Default)]
struct Cuenta {
    medidos: usize,
    vistos: BTreeSet<String>,
    pequenos: BTreeSet<String>,
    encimados: BTreeSet<String>,
}

fn medir(ui: &MainWindow, donde: &str, lang: &str, out: &mut Cuenta) {
    let n = arbol(ui);
    let areas = areas(&n);
    let nombre = |c: usize| {
        let a = n[c].acc.as_ref().unwrap();
        format!("{} «{}»", a.rol, a.etiqueta)
    };
    for (&c, suyas) in &areas {
        out.medidos += 1;
        out.vistos
            .insert(n[c].acc.as_ref().unwrap().etiqueta.clone());
        let llega = suyas
            .iter()
            .any(|v| v[2] >= LADO - 0.5 && v[3] >= LADO - 0.5);
        if !llega && !es_un_parar_pequeno(&n[c], lang) {
            let mide: Vec<_> = suyas
                .iter()
                .map(|v| format!("{:.0} × {:.0}", v[2], v[3]))
                .collect();
            out.pequenos
                .insert(format!("{donde}: {}, {}", nombre(c), mide.join(" y ")));
        }
        // An area that sticks out of its control takes nothing from another one, unless that one
        // is around it.
        let caja = n[c].caja;
        for v in suyas.iter().filter(|v| {
            let dentro = corta(**v, caja);
            v[2] * v[3] - dentro[2] * dentro[3] > 0.1
        }) {
            for (&o, otras) in &areas {
                let parientes = linaje(&n, c).any(|k| k == o) || linaje(&n, o).any(|k| k == c);
                if parientes || capa(&n, c) != capa(&n, o) {
                    continue;
                }
                if otras.iter().any(|w| {
                    let x = corta(*v, *w);
                    x[2] > 0.01 && x[3] > 0.01
                }) {
                    out.encimados
                        .insert(format!("{donde}: {} sobre {}", nombre(c), nombre(o)));
                }
            }
        }
    }
}

/// Every control of every scene, and two that no scene shows: the pencil of the background image
/// and «Detalles» of an error.
#[test]
fn todo_lo_que_se_pulsa_mide_36() {
    iniciar_plataforma();
    let refs = refs();
    let mut out = Cuenta::default();
    let mut mira = |s: &Scene, estado: &str, poner: fn(&Ctx)| {
        let m = montar(s, &refs, None);
        (s.setup)(&m.ctx());
        poner(&m.ctx());
        asentar(&m.ui);
        medir(&m.ui, &format!("{}{estado}", s.name), s.lang, &mut out);
        m.ui.hide().unwrap();
    };
    for s in SCENES {
        mira(s, "", |_| {});
    }
    let de = |name: &str| SCENES.iter().find(|s| s.name == name).expect("escena");
    mira(de("settings_appearance_es"), ", con imagen", |c| {
        c.ui.global::<SettingsState>().set_has_image(true)
    });
    mira(de("home_es"), ", con error", |c| {
        let st = c.ui.global::<HomeState>();
        st.set_state(LoadState::Failed);
        st.set_error_message("No se pudo leer la carpeta".into());
        st.set_error_detail("io: permission denied".into());
    });
    // A walk that finds nothing proves nothing.
    assert!(out.medidos >= 300, "solo se midieron {}", out.medidos);
    for clave in ["appearanceChangeImage", "details"] {
        let label = i18n::text("es", clave);
        assert!(out.vistos.contains(&label), "no se midió «{label}»");
    }
    assert!(
        out.pequenos.is_empty(),
        "responden en menos de {LADO} × {LADO}:\n{:#?}",
        out.pequenos
    );
    assert!(
        out.encimados.is_empty(),
        "invaden el sitio de otro control:\n{:#?}",
        out.encimados
    );
}
