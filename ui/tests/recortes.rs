//! Texts that do not fit in some language: it lays out every parity scene and the states they
//! lack, at 1280 × 800 and in the smallest window, and says which texts end in «…», leave
//! their box or step on another one there and not in Spanish nor in English. Not part of the
//! usual run, because a translation does not hold a pull request up:
//!
//!   cargo test -p shard-ui --test recortes -- --ignored --nocapture
//!
//!   RECORTES_IDIOMAS=de,ru         only those languages
//!   RECORTES_ESCENAS=home_es,...   only those screens
//!   RECORTES_OUT=dir               also paints them: `<language>/<screen>--<state>@<width>.png`

mod comun;
mod escenas;
#[path = "contraste/estados.rs"]
mod estados;
#[path = "contraste/medidor.rs"]
#[allow(dead_code)]
mod medidor;

use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::pin::Pin;

use i_slint_core::item_rendering::RenderString;
use i_slint_core::item_tree::ItemRc;
use i_slint_core::items::{ComplexText, SimpleText, StyledTextItem, TextWrap};
use i_slint_core::lengths::LogicalLength;
use i_slint_core::window::WindowInner;
use shard_ui::{MainWindow, i18n};
use slint::ComponentHandle;

use escenas::{SCENES, Scene, asentar, iniciar_plataforma, montar, write_png};
use estados::{ESTADOS, Estado, VENTANA};
use medidor::{Caja, Nodo, arbol, corta};

/// A text on the screen: what it says, its box, and what it measures if nothing holds it.
struct Texto {
    dice: String,
    caja: Caja,
    recorte: Caja,
    natural: (f32, f32),
    varias_lineas: bool,
}

fn medida(ui: &MainWindow, item: &ItemRc, caja: Caja) -> Option<(String, (f32, f32), bool)> {
    let window = WindowInner::from_pub(ui.window()).window_adapter();
    let mide = |t: Pin<&dyn RenderString>, wrap: TextWrap| {
        let ancho = (wrap != TextWrap::NoWrap).then(|| LogicalLength::new(caja[2]));
        let s = window.renderer().text_size(t, item, ancho, wrap);
        (s.width, s.height)
    };
    if let Some(t) = item.downcast::<SimpleText>() {
        let t = t.as_pin_ref();
        return Some((t.text().to_string(), mide(t, TextWrap::NoWrap), false));
    }
    if let Some(t) = item.downcast::<ComplexText>() {
        let t = t.as_pin_ref();
        return Some((
            t.text().to_string(),
            mide(t, t.wrap()),
            t.wrap() != TextWrap::NoWrap,
        ));
    }
    let t = item.downcast::<StyledTextItem>()?;
    let t = t.as_pin_ref();
    let dice = i_slint_core::styled_text::get_raw_text(&t.text()).into_owned();
    Some((dice, mide(t, TextWrap::WordWrap), true))
}

/// The texts that are seen, by their place in the tree, which is the same in every language.
fn textos(ui: &MainWindow) -> BTreeMap<String, Texto> {
    let nodos: Vec<Nodo> = arbol(ui);
    let mut sitio: Vec<String> = Vec::with_capacity(nodos.len());
    let mut hijos = vec![0; nodos.len()];
    let mut out = BTreeMap::new();
    for n in &nodos {
        let lugar = match n.padre {
            Some(p) => {
                hijos[p] += 1;
                format!("{}.{}", sitio[p], hijos[p])
            }
            None => String::new(),
        };
        sitio.push(lugar.clone());
        let vista = n.visible();
        if n.opacidad < 0.05 || vista[2] < 1.0 || vista[3] < 1.0 {
            continue;
        }
        if let Some((dice, natural, varias_lineas)) =
            medida(ui, &n.item, n.caja).filter(|(t, ..)| !t.is_empty())
        {
            let texto = Texto {
                dice,
                caja: n.caja,
                recorte: n.recorte,
                natural,
                varias_lineas,
            };
            out.insert(lugar, texto);
        }
    }
    out
}

/// What is wrong with the texts of a screen: place, problem and text.
fn problemas(t: &BTreeMap<String, Texto>) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    let mut pon = |k: String, v: String| {
        out.insert(k, v);
    };
    for (k, x) in t {
        let [cx, cy, w, h] = x.caja;
        // The width of a wrapped text counts the space after its last word, and `Wrapped` gives
        // the last line 2 px of slack.
        let holgura = if x.varias_lineas { 6.0 } else { 0.6 };
        if x.natural.0 > w + holgura || x.natural.1 > h + 3.0 {
            pon(
                format!("{k} cortado"),
                format!(
                    "cut, needs {:.0}×{:.0} of {w:.0}×{h:.0}: «{}»",
                    x.natural.0, x.natural.1, x.dice
                ),
            );
        }
        let ve = corta(x.caja, x.recorte);
        let sobra = (w.min(x.natural.0) - ve[2]).max(0.0);
        if sobra > 1.0 {
            pon(
                format!("{k} fuera"),
                format!(
                    "{sobra:.0} px out of its box at {cx:.0},{cy:.0}: «{}»",
                    x.dice
                ),
            );
        }
    }
    out
}

/// Pairs of texts of the same group that step on each other.
fn encimados(t: &BTreeMap<String, Texto>) -> BTreeMap<String, String> {
    let tinta = |x: &Texto| {
        corta(
            [x.caja[0], x.caja[1], x.caja[2].min(x.natural.0), x.caja[3]],
            x.recorte,
        )
    };
    let v: Vec<_> = t.iter().collect();
    let mut out = BTreeMap::new();
    for (i, (ka, a)) in v.iter().enumerate() {
        for (kb, b) in &v[i + 1..] {
            // A dialog covers what is under it: only the ones that share their last boxes.
            let comun = ka
                .bytes()
                .zip(kb.bytes())
                .take_while(|(x, y)| x == y)
                .count();
            let hondo = |k: &str| k[comun..].matches('.').count();
            if hondo(ka).max(hondo(kb)) > 6 {
                continue;
            }
            let c = corta(tinta(a), tinta(b));
            if c[2] > 2.0 && c[3] > 4.0 {
                out.insert(
                    format!("{ka} {kb}"),
                    format!("«{}» over «{}»", a.dice, b.dice),
                );
            }
        }
    }
    out
}

struct Caso {
    escena: &'static Scene,
    estado: Option<&'static Estado>,
    ventana: (f32, f32),
}

impl Caso {
    fn nombre(&self) -> String {
        let estado = self.estado.map_or(String::new(), |e| {
            format!("--{}", e.estado.replace(' ', "-"))
        });
        format!("{}{estado}@{}", self.escena.name, self.ventana.0)
    }
}

fn casos() -> Vec<Caso> {
    let pedidas = std::env::var("RECORTES_ESCENAS").ok();
    let mut out = Vec::new();
    for ventana in [VENTANA, (960.0, 600.0)] {
        for escena in SCENES {
            if pedidas
                .as_ref()
                .is_some_and(|p| !p.split(',').any(|n| n == escena.name))
            {
                continue;
            }
            let estados = ESTADOS
                .iter()
                .filter(|e| e.pantalla == escena.name && e.ventana == VENTANA && e.fondo.is_none());
            out.extend(
                std::iter::once(None)
                    .chain(estados.map(Some))
                    .map(|estado| Caso {
                        escena,
                        estado,
                        ventana,
                    }),
            );
        }
    }
    out
}

/// The problems of `caso` in `lang`, or nothing if the scene cannot be set up in it.
fn mira(
    caso: &Caso,
    lang: &'static str,
    refs: &Path,
    out: Option<&Path>,
) -> (BTreeMap<String, String>, BTreeMap<String, String>) {
    let escena = Scene {
        name: caso.escena.name,
        lang,
        language: caso.escena.language.map(|_| lang),
        setup: caso.escena.setup,
    };
    let (w, h) = caso.ventana;
    let m = montar(&escena, refs, Some((w as u32, h as u32, 1.0)));
    (escena.setup)(&m.ctx());
    asentar(&m.ui);
    if let Some(e) = caso.estado {
        (e.poner)(&m.ctx());
        asentar(&m.ui);
    }
    if let Some(out) = out {
        let dir = out.join(lang);
        std::fs::create_dir_all(&dir).unwrap();
        write_png(
            &dir.join(format!("{}.png", caso.nombre())),
            &m.ui.window().take_snapshot().unwrap(),
        );
    }
    let t = textos(&m.ui);
    m.ui.hide().unwrap();
    (problemas(&t), encimados(&t))
}

#[test]
#[ignore = "of the translations, not of a pull request: see the top of the file"]
fn textos_recortados() {
    iniciar_plataforma();
    let refs = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../tools/paridad/ref");
    let out = std::env::var_os("RECORTES_OUT").map(PathBuf::from);
    let pedidos = std::env::var("RECORTES_IDIOMAS").ok();
    let idiomas: Vec<_> = i18n::LANGS
        .into_iter()
        .filter(|l| {
            !["es", "en"].contains(l)
                && pedidos
                    .as_ref()
                    .is_none_or(|p| p.split(',').any(|x| x == *l))
        })
        .collect();
    let (mut total, mut vistos) = (0, HashSet::new());
    for caso in casos() {
        let base = ["es", "en"].map(|l| mira(&caso, l, &refs, None));
        for &lang in &idiomas {
            let (corta, pisa) = mira(&caso, lang, &refs, out.as_deref());
            let nuevos = corta
                .iter()
                .filter(|(k, _)| !base.iter().any(|b| b.0.contains_key(*k)))
                .chain(
                    pisa.iter()
                        .filter(|(k, _)| !base.iter().any(|b| b.1.contains_key(*k))),
                );
            for (_, v) in nuevos {
                // The same text of the frame is on every screen: once is enough.
                if vistos.insert((lang, v.clone())) {
                    total += 1;
                    println!("{lang} {}: {v}", caso.nombre());
                }
            }
        }
    }
    assert_eq!(total, 0, "texts that do not fit");
}
