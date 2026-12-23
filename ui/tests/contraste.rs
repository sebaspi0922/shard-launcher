//! Contrast of what is painted: every parity scene and the states they lack, in the five
//! styles, with the real software renderer.
//!
//! Needed: 4.5:1 for text, 3:1 for large text (24 px, or 18.66 px in bold), for icons,
//! control edges and the focus ring, and 3:1 for the text of a disabled control (WCAG asks
//! nothing there, but it has to be readable), whose outline has to be fainter than when it
//! is on. A filled button that is off keeps a shape: a fill apart from what is under it.
//! A control whose fill changes under the pointer has to look different there.
//! The app has no light mode: the five styles
//! of `Style::ALL` are dark, which `los_cinco_estilos_son_oscuros` checks.
//!
//! All that is measured at three pixels per logical one. The edges are measured again at 0.8,
//! where the app paints a small window: there a border of 1 px is less than a pixel.
//!
//! How it measures is in `contraste/medidor.rs`, and `el_medidor_acierta` proves it with
//! known pairs.
//!
//!   CONTRASTE_ESCENAS=home_es,...   only those screens
//!   CONTRASTE_ESTILOS=shard,...     only those styles
//!   CONTRASTE_OUT=dir               leaves there `medicion-<n>.csv` with every failure and
//!                                   `conocidos-<n>.txt` with their keys, and does not fail
//!   CONTRASTE_FOTOS=2               only paints: leaves `<style>/<screen>--<state>.png` in
//!                                   CONTRASTE_OUT at that scale
//!
//! What cannot reach its ratio is in `contraste/conocidos.txt`, with the reason and the
//! ratio after a `#`; anything else fails.

mod comun;
mod escenas;
#[path = "contraste/estados.rs"]
mod estados;
#[path = "contraste/medidor.rs"]
mod medidor;

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::path::{Path, PathBuf};
use std::time::Instant;

use i_slint_backend_testing::testing_backend::mock_elapsed_time;
use i_slint_core::graphics::{Brush, Color};
use i_slint_core::items::TextInput;
use shard_ui::prefs::UiPrefs;
use shard_ui::theme::{Colors, Style};
use shard_ui::{Backdrop, MainWindow, Palette, SettingsState, Theme};
use slint::ComponentHandle;
use slint::platform::{Key, WindowEvent};

use escenas::{Montada, SCENES, Scene, asentar, iniciar_plataforma, montar, write_png};
use estados::{ESTADOS, Estado, Fondo, VENTANA};
use medidor::{Clase, Foto, Medida, Nodo, Par, Tinta, Toma, contiene, hex, linaje, medir_tinta};

/// How much the fill of a control has to change under the pointer.
const PUNTERO: f64 = 1.03;

/// How far the fill of a control that is off, with no outline, is from what is around it: one
/// step of surface in the style with the closest ones.
const FORMA: f64 = 1.1;

/// The scenes are shared out among this many tests, which run in parallel.
const TANDAS: usize = 10;

/// Physical pixels per logical one: at 3 the thinnest stem of the app (regular Inter at
/// 9 px) has pixels it covers whole. `CONTRASTE_ESCALA` changes it to compare.
fn escala() -> f32 {
    std::env::var("CONTRASTE_ESCALA").map_or(3.0, |v| v.parse().expect("CONTRASTE_ESCALA"))
}

const CONOCIDOS: &str = include_str!("contraste/conocidos.txt");

// ---------------------------------------------------------------- names for the report

/// Names of the palette, to say which token a colour is.
fn fichas(ui: &MainWindow) -> Vec<(&'static str, Color)> {
    let p = ui.global::<Palette>();
    macro_rules! f {
        ($($n:literal $g:ident),* $(,)?) => { vec![$(($n, p.$g())),*] };
    }
    let mut v = f![
        "text" get_text,
        "text-secondary" get_text_secondary,
        "text-muted" get_text_muted,
        "text-disabled" get_text_disabled,
        "accent" get_accent,
        "accent-hover" get_accent_hover,
        "on-accent" get_on_accent,
        "accent-container" get_accent_container,
        "on-accent-container" get_on_accent_container,
        "success" get_success,
        "warning" get_warning,
        "danger" get_danger,
        "info" get_info,
        "on-danger" get_on_danger,
        "border" get_border,
        "border-strong" get_border_strong,
        "surface1" get_surface1,
        "surface2" get_surface2,
        "surface3" get_surface3,
        "background" get_background,
        "background-deep" get_background_deep,
        "panel-base" get_panel_base,
        "scrim" get_scrim,
        "scrim-light" get_scrim_light,
        "scrim-sheet" get_scrim_sheet,
        "hairline" get_hairline,
        "hairline-strong" get_hairline_strong,
        "on-tile" get_on_tile,
        "art-button" get_art_button,
        "art-button-soft" get_art_button_soft,
        "art-button-rim" get_art_button_rim,
        "art-chip" get_art_chip,
        "inset-soft" get_inset_soft,
        "window-close" get_window_close,
        "on-window-close" get_on_window_close,
        "selection" get_selection,
        "hover" get_hover,
        "disabled-fill" get_disabled_fill,
    ];
    // The surfaces the screens blend by hand: cards, dialogs, menus, notices.
    let t = ui.global::<Theme>();
    let (s1, s2, s3) = (p.get_surface1(), p.get_surface2(), p.get_surface3());
    let (bg, deep) = (p.get_background(), p.get_background_deep());
    v.extend([
        ("card(surface1)", p.invoke_card(s1)),
        ("card(surface2)", p.invoke_card(s2)),
        ("surface1 over background", t.invoke_blend(s1, bg)),
        ("surface2 over background", t.invoke_blend(s2, bg)),
        ("surface3 over background", t.invoke_blend(s3, bg)),
        ("surface2 over background-deep", t.invoke_blend(s2, deep)),
        ("surface3 over background-deep", t.invoke_blend(s3, deep)),
        ("dialog", p.get_dialog()),
    ]);
    v
}

/// The token (or tokens, if two have the same value) of a colour: `text-muted`,
/// `text @ 38 %`, or the value if none matches.
fn ficha(f: &[(&str, Color)], b: &Brush) -> String {
    let Brush::SolidColor(c) = b else {
        return "degradado".into();
    };
    let mut igual: Vec<_> = f.iter().filter(|(_, x)| x == c).map(|(n, _)| *n).collect();
    // In a style without glass the blended surfaces are the plain ones.
    if igual.iter().any(|n| !n.contains(' ') && !n.contains('(')) {
        igual.retain(|n| !n.contains(' ') && !n.contains('('));
    }
    if !igual.is_empty() {
        return igual[..igual.len().min(3)].join("/");
    }
    let rgb = |c: &Color| (c.red(), c.green(), c.blue());
    let mut parte: Vec<_> = f
        .iter()
        .filter(|(_, x)| rgb(x) == rgb(c) && x.alpha() > c.alpha())
        .map(|(n, x)| {
            let p = c.alpha() as f32 / x.alpha() as f32 * 100.0;
            format!("{n} @ {p:.0} %")
        })
        .collect();
    parte.truncate(2);
    if !parte.is_empty() {
        return parte.join("/");
    }
    format!(
        "#{:02X}{:02X}{:02X}{:02X}",
        c.red(),
        c.green(),
        c.blue(),
        c.alpha()
    )
}

/// Built-in elements: they say nothing of where something is.
const DE_SERIE: &[&str] = &[
    "",
    "Empty",
    "Rectangle",
    "BorderRectangle",
    "BasicBorderRectangle",
    "Text",
    "SimpleText",
    "ComplexText",
    "TextInput",
    "Image",
    "ClippedImage",
    "Path",
    "TouchArea",
    "FocusScope",
    "Flickable",
    "HorizontalLayout",
    "VerticalLayout",
    "GridLayout",
    "Clip",
    "Opacity",
    "Layer",
    "BoxShadow",
    "Window",
    "WindowItem",
    "PopupWindow",
    "Timer",
    "MainWindow",
    "PageFade",
    "ListCell",
    "GroupItem",
    "ModalScope",
];

/// The components around an item, from the inside out: `Txt < FilledButton < EmptyState`.
fn cadena(n: &[Nodo], i: usize) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for k in linaje(n, i) {
        if let Some(t) = n[k].tipos.iter().find(|t| {
            !DE_SERIE.contains(&t.as_str()) && t.chars().next().is_some_and(char::is_uppercase)
        }) && out.last() != Some(t)
        {
            out.push(t.clone());
        }
        if out.len() == 5 {
            break;
        }
    }
    out
}

/// A component of the .slint files: its name, its file and its numbered lines.
struct Componente {
    nombre: String,
    archivo: String,
    lineas: Vec<(usize, String)>,
}

struct Fuentes(Vec<Componente>);

impl Fuentes {
    fn leer() -> Self {
        fn slints(d: &Path, out: &mut Vec<PathBuf>) {
            let mut e: Vec<_> = std::fs::read_dir(d).unwrap().flatten().collect();
            e.sort_by_key(|e| e.path());
            for p in e.into_iter().map(|e| e.path()) {
                if p.is_dir() {
                    slints(&p, out);
                } else if p.extension().is_some_and(|x| x == "slint") {
                    out.push(p);
                }
            }
        }
        let raiz = Path::new(env!("CARGO_MANIFEST_DIR")).join("slint");
        let mut rutas = Vec::new();
        slints(&raiz, &mut rutas);
        let mut out = Vec::new();
        for p in rutas {
            let archivo = p
                .strip_prefix(&raiz)
                .unwrap()
                .to_string_lossy()
                .replace('\\', "/");
            let mut dentro = false;
            for (k, l) in std::fs::read_to_string(&p).unwrap().lines().enumerate() {
                let l1 = l.strip_prefix("export ").unwrap_or(l);
                if let Some(r) = l1.strip_prefix("component ") {
                    let nombre: String = r.chars().take_while(|c| c.is_alphanumeric()).collect();
                    out.push(Componente {
                        nombre,
                        archivo: archivo.clone(),
                        lineas: Vec::new(),
                    });
                    dentro = true;
                }
                if dentro {
                    out.last_mut().unwrap().lineas.push((k + 1, l.to_owned()));
                }
                if l == "}" {
                    dentro = false;
                }
            }
        }
        Self(out)
    }

    /// The nearest component of the chain whose code names the token, with its lines;
    /// otherwise the nearest one that is not a bare text or icon.
    fn donde(&self, cadena: &[String], token: &str) -> String {
        let usa = |l: &str, t: &str| {
            l.match_indices(&format!("Palette.{t}")).any(|(k, m)| {
                !l[k + m.len()..].starts_with(|c: char| c.is_alphanumeric() || c == '-')
            })
        };
        let de = |nombre: &str| {
            let mut v: Vec<_> = self.0.iter().filter(|c| c.nombre == nombre).collect();
            // Two screens may have a component of the same name: the one in the file of
            // another component of the chain.
            if v.len() > 1 {
                let cerca: Vec<_> = v
                    .iter()
                    .copied()
                    .filter(|c| {
                        cadena.iter().any(|o| {
                            o != nombre
                                && self
                                    .0
                                    .iter()
                                    .any(|x| &x.nombre == o && x.archivo == c.archivo)
                        })
                    })
                    .collect();
                if !cerca.is_empty() {
                    v = cerca;
                }
            }
            v
        };
        for nombre in cadena {
            for c in de(nombre) {
                let lineas: Vec<_> = c
                    .lineas
                    .iter()
                    .filter(|(_, l)| {
                        token
                            .split('/')
                            .any(|t| usa(l, t.split(" @").next().unwrap()))
                    })
                    .map(|(k, _)| k.to_string())
                    .take(4)
                    .collect();
                if !lineas.is_empty()
                    && !["Txt", "Para", "Wrapped", "Icon"].contains(&c.nombre.as_str())
                {
                    return format!("{}:{}", c.archivo, lineas.join(","));
                }
            }
        }
        cadena
            .iter()
            .filter(|n| {
                !["Txt", "Para", "Wrapped", "Icon", "FocusRing", "FocusMark"].contains(&n.as_str())
            })
            .find_map(|n| {
                de(n)
                    .first()
                    .map(|c| format!("{}:{}", c.archivo, c.lineas[0].0))
            })
            .unwrap_or_else(|| "app.slint".into())
    }
}

// ---------------------------------------------------------------- what is looked at

/// Roles of what the user operates.
fn es_control(rol: &str) -> bool {
    matches!(
        rol,
        "Button"
            | "Checkbox"
            | "RadioButton"
            | "Switch"
            | "Combobox"
            | "TextInput"
            | "Slider"
            | "Tab"
    )
}

/// The other roles of the .slint files, none of which is pressed by itself. A role that is in
/// neither list fails `ningun_rol_se_queda_sin_mirar`.
const NO_SON_CONTROLES: &[&str] = &[
    "groupbox",
    "image",
    "list",
    "list-item",
    "none",
    "progress-indicator",
    "tab-list",
    "text",
];

/// The control an item belongs to.
fn control(n: &[Nodo], i: usize) -> Option<usize> {
    linaje(n, i).find(|&k| n[k].acc.as_ref().is_some_and(|a| es_control(&a.rol)))
}

/// It belongs to something that is off and looks so: a disabled control, a dimmed row, or a
/// text in the colour of the disabled ones.
fn apagado(n: &[Nodo], i: usize, token: &str) -> bool {
    if n[i].opacidad < 0.999 || token.split('/').any(|t| t.starts_with("text-disabled")) {
        return true;
    }
    let Some(c) = control(n, i) else {
        return false;
    };
    // The state of the game is on its button, which cannot be pressed meanwhile: it is
    // information, not a dead control.
    if n[c].es("PlayButton") {
        return false;
    }
    let campo_apagado = || {
        n[c].acc.as_ref().is_some_and(|a| a.rol == "TextInput")
            && (c..n.len()).any(|j| {
                n[j].item
                    .downcast::<TextInput>()
                    .is_some_and(|t| !t.as_pin_ref().enabled())
                    && linaje(n, j).any(|k| k == c)
            })
    };
    n[c].acc.as_ref().is_some_and(|a| a.apagado) || campo_apagado()
}

/// The control whose edge is `i` is off. The outline of a group of segments is not in any of
/// them: the group is off when its first segment is.
fn borde_apagado(n: &[Nodo], i: usize) -> bool {
    if apagado(n, i, "") {
        return true;
    }
    let Some(g) = grupo_de_segmentos(n, i) else {
        return false;
    };
    (g..n.len())
        .find(|&j| {
            linaje(n, j).any(|k| k == g) && n[j].acc.as_ref().is_some_and(|a| es_control(&a.rol))
        })
        .is_some_and(|j| n[j].acc.as_ref().is_some_and(|a| a.apagado))
}

/// The group of segments an item belongs to.
fn grupo_de_segmentos(n: &[Nodo], i: usize) -> Option<usize> {
    linaje(n, i).find(|&k| n[k].es("SegmentedButton") || n[k].es("SegmentedIcons"))
}

/// The last thing painted that covers the whole window: a dialog's veil. What was painted
/// before is behind it.
fn velo(n: &[Nodo]) -> usize {
    let v = n[0].caja;
    (1..n.len())
        .rev()
        .find(|&i| {
            let c = n[i].visible();
            n[i].opacidad > 0.0
                && c[2] >= v[2] * 0.9
                && c[3] >= v[3] * 0.85
                && match &n[i].fondo {
                    Some(Brush::SolidColor(c)) => c.alpha() >= 20,
                    Some(_) => true,
                    None => false,
                }
        })
        .unwrap_or(0)
}

/// What is painted right under the item: up to two surfaces, the top one first.
fn debajo(n: &[Nodo], i: usize, f: &[(&str, Color)]) -> String {
    let v = n[i].visible();
    let (x, y) = (v[0] + v[2] / 2.0, v[1] + v[3] / 2.0);
    let mut out: Vec<String> = Vec::new();
    for j in (0..i).rev() {
        if n[j].opacidad <= 0.0 || !contiene(n[j].visible(), x, y) {
            continue;
        }
        if n[j].imagen {
            out.push("imagen".into());
            break;
        }
        if let Some(b) = &n[j].fondo {
            out.push(ficha(f, b));
            if matches!(b, Brush::SolidColor(c) if c.alpha() == 255) {
                return out.join(" < ");
            }
        }
        if out.len() == 3 {
            return out.join(" < ");
        }
    }
    if out.last().is_none_or(|u| u != "imagen") {
        // What the window itself paints.
        out.push("background".into());
    }
    out.join(" < ")
}

/// The rectangle that draws the shape of each control: its border or, without one, its fill.
/// Not the cards, whose content already says where they are, nor the buttons with a faint
/// fill and an icon: there the icon is the control, and it is measured.
fn bordes(n: &[Nodo]) -> Vec<usize> {
    let mut vistos = HashSet::new();
    let mut out = Vec::new();
    for i in 0..n.len() {
        if n[i].opacidad <= 0.0 || (n[i].borde.is_none() && n[i].fondo.is_none()) {
            continue;
        }
        let v = n[i].visible();
        if v[2] < 8.0 || v[3] < 8.0 {
            continue;
        }
        // The ring and its black line, or they would pass for the edge of what has none.
        if linaje(n, i).take(2).any(|k| n[k].es("FocusMark")) {
            continue;
        }
        // The group of segments is one shape.
        let Some(c) = grupo_de_segmentos(n, i).or_else(|| control(n, i)) else {
            continue;
        };
        let rol = n[c].acc.as_ref().map_or("", |a| a.rol.as_str());
        // A card, unless it is an option: there the edge says which one is chosen.
        if n[i].caja[3] > 72.0 && rol != "RadioButton" {
            continue;
        }
        let con_relleno = matches!(rol, "Checkbox" | "Switch")
            || n[c].es("FilledButton")
            || n[c].es("PlayButton");
        if rol == "Slider" || (n[i].borde.is_none() && !con_relleno) {
            continue;
        }
        // An icon or a badge inside a wide button is not its shape; the box of a checkbox and
        // the track of a switch are smaller than the row they are in.
        let area = |k: usize| n[k].caja[2] * n[k].caja[3];
        let es_su_forma = match rol {
            "Checkbox" => n[i].caja[2] <= 28.0 && n[i].caja[3] <= 28.0,
            "Switch" => true,
            // A field also has its name above its box and its help or an error below.
            "TextInput" => area(i) >= area(c) * 0.3,
            _ => area(i) >= area(c) * 0.5,
        };
        if !es_su_forma {
            continue;
        }
        if vistos.insert(c) {
            out.push(i);
        }
    }
    out
}

struct Fila {
    estilo: &'static str,
    pantalla: String,
    estado: String,
    escala: f32,
    clase: Clase,
    que: String,
    cuerpo: f32,
    medida: Medida,
    pide: f64,
    token: String,
    sobre: String,
    cadena: Vec<String>,
    donde: String,
}

impl Fila {
    fn falla(&self) -> bool {
        // To two decimals, as the ratios are given.
        self.medida.ratio + 0.005 < self.pide
    }

    /// What identifies a failure from one run to another: without the screen, so that one
    /// cause is one line. With its scale in a small window: what is known there is not known at
    /// full size.
    fn clave(&self) -> String {
        format!(
            "{} | {} | {} | {}{}{}",
            self.estilo,
            self.clase.nombre(),
            self.cadena[..self.cadena.len().min(3)].join(" < "),
            self.token,
            if self.pide < 4.0 && self.clase == Clase::Texto {
                " | 3:1"
            } else {
                ""
            },
            if self.escala < 1.0 {
                format!(" | a {:.2}", self.escala)
            } else {
                String::new()
            },
        )
    }

    fn csv(&self) -> String {
        let q = |s: &str| format!("\"{}\"", s.replace('"', "\"\"").replace('\n', " "));
        [
            self.estilo.to_owned(),
            q(&self.pantalla),
            q(&self.estado),
            q(&self.que),
            if self.cuerpo > 0.0 {
                format!("{:.1}", self.cuerpo)
            } else {
                String::new()
            },
            hex(self.medida.tinta),
            hex(self.medida.fondo),
            format!("{:.2}", self.medida.ratio),
            format!("{:.1}", self.pide),
            q(&self.token),
            q(&self.sobre),
            self.clase.nombre().to_owned(),
            q(&self.cadena.join(" < ")),
            q(&self.donde),
        ]
        .join(",")
    }
}

const CABECERA: &str = "style,screen,state,text or control,size,foreground,background,ratio,needed,token,painted over,kind,component,source";

#[derive(Default)]
struct Cuenta {
    medidos: usize,
    /// Painted, but with too few pixels covered whole to read its colour.
    sin_nucleo: usize,
    /// The ones whose best pixels are not covered whole: their real contrast is higher than
    /// read. Coverage and what they are.
    finos: BTreeMap<String, f64>,
    filas: Vec<Fila>,
    /// Visible elements by style, to notice a style change that resets a state.
    vistos: BTreeMap<String, BTreeSet<usize>>,
}

struct Lugar<'a> {
    estilo: &'static str,
    pantalla: &'a str,
    estado: String,
}

/// Measures a paint. `solo` = only what belongs to that control (hover and focus).
fn medir(
    par: &Par<MainWindow>,
    t: &Toma,
    l: &Lugar,
    solo: Option<usize>,
    fu: &Fuentes,
    out: &mut Cuenta,
) {
    let n = &t.nodos;
    let f = fichas(&par.vista);
    let fuerte = par.vista.global::<Palette>().get_border_strong();
    let velo = velo(n);
    let toca = |i: usize| i > velo && solo.is_none_or(|c| linaje(n, i).any(|k| k == c));
    let mut anota =
        |i: usize, clase: Clase, que: String, cuerpo: f32, pide: f64, token: String, m: Medida| {
            out.medidos += 1;
            if m.ratio >= pide {
                return;
            }
            let cadena = cadena(n, i);
            let fila = Fila {
                estilo: l.estilo,
                pantalla: l.pantalla.to_owned(),
                estado: l.estado.clone(),
                escala: par.escala,
                clase,
                que,
                cuerpo,
                medida: m,
                pide,
                sobre: debajo(n, i, &f),
                donde: fu.donde(&cadena, &token),
                token,
                cadena,
            };
            if fila.falla() {
                out.filas.push(fila);
            }
        };
    // Who it is: its text, or the name of the control it is in.
    let nombre = |i: usize| {
        linaje(n, i)
            .find_map(|k| {
                let a = n[k].acc.as_ref()?;
                (!a.etiqueta.is_empty()).then(|| a.etiqueta.clone())
            })
            .unwrap_or_default()
    };
    for (i, tinta, mascara) in &t.tintas {
        let (i, tinta): (usize, &Tinta) = (*i, tinta);
        if !toca(i) || (solo.is_none() && tinta.clase == Clase::Foco) {
            continue;
        }
        if mascara.vacia() {
            if mascara.cobertura > 0.0 {
                out.sin_nucleo += 1;
            }
            continue;
        }
        let Some(m) = medir_tinta(&t.vista, &t.ground, mascara, tinta.clase) else {
            continue;
        };
        if mascara.cobertura < 0.98 {
            let que = format!(
                "{} {} {}",
                cadena(n, i).join(" < "),
                tinta.texto,
                tinta.cuerpo
            );
            out.finos.insert(que, mascara.cobertura);
        }
        if m.ratio >= 4.5 {
            // Enough whatever it is: the rest is only for the report.
            anota(i, tinta.clase, String::new(), 0.0, 0.0, String::new(), m);
            continue;
        }
        let token = ficha(&f, &tinta.color)
            + &if n[i].opacidad < 0.999 {
                format!(" · opacity {:.2}", n[i].opacidad)
            } else {
                String::new()
            };
        // The empty part of a disabled slider is an outline too: the thumb and the full part say
        // its value, and they are measured.
        if tinta.clase == Clase::Marca
            && token.split('/').any(|t| t == "border")
            && apagado(n, i, "")
        {
            continue;
        }
        let grande = tinta.cuerpo >= 24.0 || (tinta.cuerpo >= 18.66 && tinta.peso >= 700);
        let pide = if tinta.clase != Clase::Texto || grande || apagado(n, i, &token) {
            3.0
        } else {
            4.5
        };
        let que = match tinta.clase {
            Clase::Texto => tinta.texto.clone(),
            _ => format!("{} {}", tinta.texto, nombre(i)).trim().to_owned(),
        };
        anota(i, tinta.clase, que, tinta.cuerpo, pide, token, m);
    }
    for i in bordes(n) {
        if !toca(i) {
            continue;
        }
        let propio = control(n, i).unwrap_or(i);
        let tapado = |x: f32, y: f32| {
            (i + 1..n.len()).any(|j| {
                n[j].opacidad > 0.0
                    && (n[j].imagen || n[j].fondo.is_some())
                    && contiene(n[j].visible(), x, y)
                    && !linaje(n, j).any(|k| k == propio || Some(k) == n[i].padre)
            })
        };
        // A strip as thick as the border, painted over it.
        let hueco = |x: f32, y: f32| {
            (i + 1..n.len()).any(|j| {
                n[j].fondo.is_some()
                    && n[j].caja[3] <= 4.0
                    && contiene(n[j].visible(), x, y)
                    && linaje(n, j).any(|k| k == i)
            })
        };
        let Some(m) = medidor::medir_borde(&t.ground, &n[i], par.escala, tapado, hueco) else {
            continue;
        };
        let token = match (&n[i].borde, &n[i].fondo) {
            (Some((_, b)), _) => ficha(&f, b),
            (None, Some(b)) => ficha(&f, b),
            _ => String::new(),
        };
        let mut que = nombre(i);
        if que.is_empty() {
            que = cadena(n, i).into_iter().next().unwrap_or_default();
        }
        if borde_apagado(n, i) {
            // A disabled control only has to be read, not outlined, but it has to look off: its
            // outline is fainter than the one of the same control when it is on.
            if n[i].borde.is_some() {
                let encendido = medidor::contraste(medidor::sobre(fuerte, m.fondo), m.fondo);
                let m = Medida {
                    ratio: encendido / m.ratio,
                    ..m
                };
                anota(i, Clase::Apagado, que, 0.0, 1.2, token, m);
            } else {
                // Without an outline its fill is all its shape: a dialog can have the very
                // colour of the button.
                anota(i, Clase::Apagado, que, 0.0, FORMA, token, m);
            }
            continue;
        }
        anota(i, Clase::Borde, que, 0.0, 3.0, token, m);
    }
}

/// Paints and measures. What fails is painted and measured again with new masks, and only
/// what fails both times counts: a list that Tab has scrolled leaves a text a fraction of a
/// pixel from where its mask was taken, which reads as a text that is not there.
fn tomar_y_medir(
    par: &mut Par<MainWindow>,
    quiero: impl Fn(&[Nodo], usize) -> bool,
    l: &Lugar,
    solo: impl Fn(&[Nodo]) -> Option<usize>,
    fu: &Fuentes,
    out: &mut Cuenta,
) -> Toma {
    let t = tomar(par, &quiero);
    let desde = out.filas.len();
    medir(par, &t, l, solo(&t.nodos), fu, out);
    if out.filas.len() > desde {
        let mascaras = std::mem::take(&mut par.mascaras);
        let otra = tomar(par, &quiero);
        let mut segunda = Cuenta::default();
        medir(par, &otra, l, solo(&otra.nodos), fu, &mut segunda);
        par.mascaras = mascaras;
        let repetidas: HashSet<_> = segunda
            .filas
            .iter()
            .map(|f| (f.clave(), f.que.clone()))
            .collect();
        let nuevas = out.filas.split_off(desde);
        out.filas.extend(
            nuevas
                .into_iter()
                .filter(|f| repetidas.contains(&(f.clave(), f.que.clone()))),
        );
    }
    t
}

// ---------------------------------------------------------------- the walk

/// A light and a dark photo, with detail at every size. Painted here: the repository has no
/// photos.
fn foto(f: Fondo) -> PathBuf {
    let ruta = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("contraste-{f:?}.png"));
    let (w, h) = (960u32, 600u32);
    let azar = |x: u32, y: u32| {
        let mut v = x.wrapping_mul(374_761_393) ^ y.wrapping_mul(668_265_263);
        v = (v ^ (v >> 13)).wrapping_mul(1_274_126_177);
        ((v ^ (v >> 16)) & 0xff) as f32 / 255.0
    };
    // Smooth noise with patches of `lado` pixels.
    let manchas = |x: u32, y: u32, lado: u32| {
        let (fx, fy) = (
            (x % lado) as f32 / lado as f32,
            (y % lado) as f32 / lado as f32,
        );
        let (i, j) = (x / lado, y / lado);
        let m = |a: f32, b: f32, t: f32| a + (b - a) * t * t * (3.0 - 2.0 * t);
        m(
            m(azar(i, j), azar(i + 1, j), fx),
            m(azar(i, j + 1), azar(i + 1, j + 1), fx),
            fy,
        )
    };
    let mut buf = slint::SharedPixelBuffer::<slint::Rgba8Pixel>::new(w, h);
    for (k, p) in buf.make_mut_slice().iter_mut().enumerate() {
        let (x, y) = (k as u32 % w, k as u32 / w);
        let alto = y as f32 / h as f32;
        let d = manchas(x, y, 160) * 0.5 + manchas(x, y, 40) * 0.3 + manchas(x, y, 8) * 0.2;
        let c = match f {
            // Snow under a bright sky, with a few dark trees at the bottom.
            Fondo::Claro if alto > 0.7 && manchas(x, y, 24) > 0.72 => [70.0, 84.0, 74.0],
            Fondo::Claro => [205.0 + 50.0 * d, 214.0 + 41.0 * d, 226.0 + 29.0 * d],
            // A night street with lit windows.
            Fondo::Oscuro if alto > 0.45 && manchas(x, y, 16) > 0.86 => [255.0, 214.0, 140.0],
            Fondo::Oscuro => [10.0 + 40.0 * d, 14.0 + 40.0 * d, 28.0 + 52.0 * d],
        };
        *p = slint::Rgba8Pixel::new(c[0] as u8, c[1] as u8, c[2] as u8, 255);
    }
    // Several tests may want it at once, in threads of one process (cargo test) or in one
    // process each (nextest): each writes its own and leaves it in place.
    let mio = ruta.with_extension(format!(
        "{}-{:?}.png",
        std::process::id(),
        std::thread::current().id()
    ));
    write_png(&mio, &buf);
    std::fs::rename(&mio, &ruta).unwrap();
    ruta
}

fn prefs(estilo: Style, fondo: Option<(Fondo, f64)>) -> UiPrefs {
    let d = UiPrefs::default();
    UiPrefs {
        style: estilo,
        background_image: fondo.is_some(),
        background_path: fondo.map(|(f, _)| foto(f)),
        dim: fondo.map_or(d.dim, |(_, dim)| dim),
        first_run_done: Some(true),
        ..d
    }
}

/// Puts on a window a value that `Appearance::apply` set in another.
type Prenda = Box<dyn Fn(&MainWindow)>;

/// The look of the app in each style, copied from a window dressed by the app itself:
/// painting a landscape, a halo or a photo at this scale takes seconds and every screen
/// uses the same.
struct Vestidor {
    escala: f32,
    /// By style and custom background: colours and radii, and the background.
    trajes: BTreeMap<String, (Vec<Prenda>, Vec<Prenda>)>,
}

impl Vestidor {
    fn new(escala: f32) -> Self {
        Self {
            escala,
            trajes: BTreeMap::new(),
        }
    }

    /// Everything `Appearance::apply` sets. `el_vestidor_viste_como_la_app` checks that
    /// nothing is missing.
    fn traje(
        &mut self,
        estilo: Style,
        fondo: Option<(Fondo, f64)>,
        (ancho, alto): (f32, f32),
    ) -> &(Vec<Prenda>, Vec<Prenda>) {
        let escala = self.escala;
        self.trajes
            .entry(format!("{estilo:?} {fondo:?} {ancho}"))
            .or_insert_with(|| {
                let ui = MainWindow::new().unwrap();
                ui.window().dispatch_event(WindowEvent::ScaleFactorChanged {
                    scale_factor: escala,
                });
                let ctl = shard_ui::controller::Controller::new(
                    &ui,
                    "es",
                    Box::new(|| shard_ui::fixtures::NOW),
                    Box::new(comun::NoActions),
                );
                ctl.appearance.set_prefs(prefs(estilo, fondo));
                ctl.appearance.set_sphere_time(Some(0.0));
                ctl.appearance.resized(ancho, alto);
                macro_rules! copia {
                    ($g:ident: $($lee:ident $pone:ident),* $(,)?) => {
                        vec![$({
                            let v = ui.global::<$g>().$lee();
                            Box::new(move |ui: &MainWindow| ui.global::<$g>().$pone(v.clone())) as Prenda
                        }),*]
                    };
                }
                let mut colores = copia!(Palette:
                    get_background set_background,
                    get_background_deep set_background_deep,
                    get_surface1 set_surface1,
                    get_surface2 set_surface2,
                    get_surface3 set_surface3,
                    get_border set_border,
                    get_border_strong set_border_strong,
                    get_text set_text,
                    get_text_secondary set_text_secondary,
                    get_text_muted set_text_muted,
                    get_text_disabled set_text_disabled,
                    get_accent set_accent,
                    get_accent_hover set_accent_hover,
                    get_on_accent set_on_accent,
                    get_accent_container set_accent_container,
                    get_on_accent_container set_on_accent_container,
                    get_glow set_glow,
                    get_success set_success,
                    get_warning set_warning,
                    get_danger set_danger,
                    get_info set_info,
                    get_panel_base set_panel_base,
                    get_hairline set_hairline,
                    get_scrim set_scrim,
                    get_on_danger set_on_danger,
                    get_window_close set_window_close,
                    get_brand set_brand,
                );
                colores.extend(copia!(Theme:
                    get_radius_control set_radius_control,
                    get_radius_card set_radius_card,
                    get_radius_panel set_radius_panel,
                    get_card_border set_card_border,
                ));
                let telon = copia!(Backdrop:
                    get_kind set_kind,
                    get_base set_base,
                    get_dim set_dim,
                    get_sphere set_sphere,
                    get_sphere_x set_sphere_x,
                    get_sphere_y set_sphere_y,
                );
                (colores, telon)
            })
    }

    fn viste(
        &mut self,
        ui: &MainWindow,
        estilo: Style,
        fondo: Option<(Fondo, f64)>,
        ventana: (f32, f32),
    ) {
        // The photo is the same in every style.
        let telon = if fondo.is_some() {
            Style::Shard
        } else {
            estilo
        };
        self.traje(telon, fondo, ventana)
            .1
            .iter()
            .for_each(|p| p(ui));
        // The colours over a photo are the style's own, and do not depend on its size.
        let lado = fondo.map_or(ventana, |_| (64.0, 40.0));
        self.traje(estilo, fondo, lado).0.iter().for_each(|p| p(ui));
    }
}

/// Scenes that are already about one style: only measured in it.
fn estilo_propio(escena: &str) -> Option<Style> {
    match escena {
        "web_home_graphite_es" => Some(Style::Graphite),
        _ => Style::ALL
            .into_iter()
            .find(|s| escena == format!("home_style_{}_es", s.name())),
    }
}

fn los_dos(a: &Montada, b: &Montada, mut f: impl FnMut(&MainWindow)) {
    f(&a.ui);
    f(&b.ui);
}

fn puntero(ui: &MainWindow, en: Option<(f32, f32)>) {
    ui.window().dispatch_event(match en {
        Some((x, y)) => WindowEvent::PointerMoved {
            position: slint::LogicalPosition::new(x, y),
        },
        None => WindowEvent::PointerExited,
    });
}

/// What tells one kind of control from another on a screen: its component, the colours of
/// what it holds, whether it is chosen, and whether it is in a dialog or a narrow window.
fn especie(n: &[Nodo], c: usize, f: &[(&str, Color)], velo: usize) -> Option<String> {
    let nombre = cadena(n, c).into_iter().next()?;
    let mut tokens = BTreeSet::new();
    for i in c..n.len() {
        if !linaje(n, i).any(|k| k == c) {
            if i > c {
                break;
            }
            continue;
        }
        if let Some(t) = medidor::tinta(n, i, |_, _| false) {
            tokens.insert(ficha(f, &t.color));
        }
    }
    let a = n[c].acc.as_ref()?;
    Some(format!(
        "{nombre} {}{}{}{tokens:?}",
        if n[0].caja[2] < VENTANA.0 {
            "estrecha "
        } else {
            ""
        },
        if a.marcado { "elegido " } else { "" },
        if velo > 0 { "en diálogo " } else { "" }
    ))
}

/// The control at the same place in another list.
fn otra_vez(n: &[Nodo], caja: medidor::Caja, rol: &str) -> Option<usize> {
    n.iter()
        .position(|x| x.caja == caja && x.acc.as_ref().is_some_and(|a| a.rol == rol))
}

fn se_puede_pulsar(n: &[Nodo], c: usize, velo: usize) -> bool {
    let Some(a) = &n[c].acc else { return false };
    if !(es_control(&a.rol) || a.rol == "ListItem") || a.apagado || n[c].opacidad <= 0.0 || c < velo
    {
        return false;
    }
    let v = n[c].visible();
    if v[2] < 8.0 || v[3] < 8.0 {
        return false;
    }
    let (x, y) = (
        n[c].caja[0] + n[c].caja[2] / 2.0,
        n[c].caja[1] + n[c].caja[3] / 2.0,
    );
    contiene(v, x, y)
}

/// The fills of a control that change under the pointer have to be seen: a panel can have the
/// very colour of the hover of its rows. `n` and `antes` are the window without the pointer.
fn se_nota_el_puntero(
    (n, antes): (&[Nodo], &Foto),
    t: &Toma,
    c: usize,
    (l, escala): (&Lugar, f32),
    f: &[(&str, Color)],
    fu: &Fuentes,
    out: &mut Cuenta,
) {
    let m = &t.nodos;
    for i in (c..m.len()).filter(|&i| linaje(m, i).any(|k| k == c)) {
        let Some(relleno) = &m[i].fondo else { continue };
        let igual = n
            .iter()
            .any(|x| x.caja == m[i].caja && x.tipos == m[i].tipos && x.fondo == m[i].fondo);
        if igual {
            continue;
        }
        // The thumbnail of a card, or a notice that is over the control.
        let encima: Vec<_> = m[i + 1..]
            .iter()
            .filter(|x| x.opacidad > 0.99 && (x.imagen || x.macizo()))
            .map(Nodo::visible)
            .collect();
        let tapado = |x, y| encima.iter().any(|c| contiene(*c, x, y));
        let visible = m[i].visible();
        let Some(medida) = medidor::medir_cambio(antes, &t.vista, visible, escala, tapado) else {
            continue;
        };
        out.medidos += 1;
        let (cadena, token) = (cadena(m, i), ficha(f, relleno));
        let fila = Fila {
            estilo: l.estilo,
            pantalla: l.pantalla.to_owned(),
            estado: l.estado.clone(),
            escala,
            clase: Clase::Puntero,
            que: cadena.first().cloned().unwrap_or_default(),
            cuerpo: 0.0,
            medida,
            pide: PUNTERO,
            sobre: debajo(m, i, f),
            donde: fu.donde(&cadena, &token),
            token,
            cadena,
        };
        if fila.falla() {
            out.filas.push(fila);
        }
    }
}

/// Hover of one control of each kind that this test has not seen yet.
#[allow(clippy::too_many_arguments)]
fn pasar_el_puntero(
    par: &mut Par<MainWindow>,
    a: &Montada,
    b: &Montada,
    l: &Lugar,
    foto: &str,
    vistas: &mut HashSet<String>,
    fu: &Fuentes,
    out: &mut Cuenta,
) {
    let n = medidor::arbol(&a.ui);
    let f = fichas(&a.ui);
    let vel = velo(&n);
    let mut reposo = None;
    for c in 0..n.len() {
        if !se_puede_pulsar(&n, c, vel) {
            continue;
        }
        let Some(esp) = especie(&n, c, &f, vel) else {
            continue;
        };
        if !vistas.insert(format!("puntero {} {foto}{esp}", l.estilo)) {
            continue;
        }
        let antes = reposo.get_or_insert_with(|| Foto::de(&par.vista, par.detras));
        let caja = n[c].caja;
        let rol = n[c].acc.as_ref().unwrap().rol.clone();
        let en = (caja[0] + caja[2] / 2.0, caja[1] + caja[3] / 2.0);
        los_dos(a, b, |ui| puntero(ui, Some(en)));
        // The colour has changed (150 ms) and the tooltip is not there yet (350 ms).
        mock_elapsed_time(200);
        mock_elapsed_time(0);
        let quiero = |n: &[Nodo], i: usize| {
            otra_vez(n, caja, &rol).is_some_and(|c| linaje(n, i).any(|k| k == c))
        };
        let l = Lugar {
            estilo: l.estilo,
            pantalla: l.pantalla,
            estado: format!(
                "{}puntero encima de {}",
                prefijo(&l.estado),
                esp.split(' ').next().unwrap()
            ),
        };
        let esta = |n: &[Nodo]| otra_vez(n, caja, &rol);
        if esta(&medidor::arbol(&par.vista)).is_some() {
            let t = tomar_y_medir(par, quiero, &l, |n| Some(esta(n).unwrap()), fu, out);
            let c = esta(&t.nodos).unwrap();
            se_nota_el_puntero((&n, antes), &t, c, (&l, par.escala), &f, fu, out);
        }
        los_dos(a, b, |ui| puntero(ui, None));
        mock_elapsed_time(200);
    }
}

/// The help bubble of an item of the narrow rail, which comes out after 350 ms.
fn globo_de_ayuda(
    par: &mut Par<MainWindow>,
    a: &Montada,
    b: &Montada,
    l: &Lugar,
    fu: &Fuentes,
    out: &mut Cuenta,
) {
    los_dos(a, b, |ui| puntero(ui, Some((30.0, 160.0))));
    for ms in [0, 400, 400, 0] {
        mock_elapsed_time(ms);
    }
    let capa = |n: &[Nodo]| n.iter().position(|x| x.es("TipLayer"));
    let suya = |n: &[Nodo], i: usize| capa(n).is_some_and(|c| linaje(n, i).any(|k| k == c));
    let antes = out.medidos;
    let l = Lugar {
        estilo: l.estilo,
        pantalla: l.pantalla,
        estado: "globo de ayuda".into(),
    };
    tomar_y_medir(par, suya, &l, capa, fu, out);
    assert!(out.medidos > antes, "no salió el globo de ayuda");
    los_dos(a, b, |ui| puntero(ui, None));
    mock_elapsed_time(400);
}

fn prefijo(estado: &str) -> String {
    if estado == "reposo" {
        String::new()
    } else {
        format!("{estado}, ")
    }
}

/// Focus of one control of each kind that this test has not seen yet, going with Tab.
#[allow(clippy::too_many_arguments)]
fn recorrer_con_tab(
    par: &mut Par<MainWindow>,
    a: &Montada,
    b: &Montada,
    l: &Lugar,
    vistas: &mut HashSet<String>,
    fu: &Fuentes,
    out: &mut Cuenta,
) {
    let mut pasos = HashSet::new();
    for _ in 0..80 {
        los_dos(a, b, |ui| comun::key(ui, Key::Tab.into()));
        // The list that scrolls to it has arrived (220 ms).
        mock_elapsed_time(300);
        let n = medidor::arbol(&a.ui);
        let Some(i) = medidor::enfocado(&a.ui, &n) else {
            continue;
        };
        if !pasos.insert(n[i].caja.map(|v| v.to_bits())) {
            break;
        }
        let vel = velo(&n);
        let Some(c) = linaje(&n, i).find(|&k| {
            n[k].acc
                .as_ref()
                .is_some_and(|a| es_control(&a.rol) || a.rol == "ListItem")
        }) else {
            continue;
        };
        let Some(esp) = especie(&n, c, &fichas(&a.ui), vel) else {
            continue;
        };
        if !vistas.insert(format!("foco {} {esp}", l.estilo)) {
            continue;
        }
        let caja = n[c].caja;
        let rol = n[c].acc.as_ref().unwrap().rol.clone();
        let quiero = |n: &[Nodo], i: usize| {
            otra_vez(n, caja, &rol).is_some_and(|c| linaje(n, i).any(|k| k == c))
        };
        let l = Lugar {
            estilo: l.estilo,
            pantalla: l.pantalla,
            estado: format!(
                "{}foco en {}",
                prefijo(&l.estado),
                esp.split(' ').next().unwrap()
            ),
        };
        let esta = |n: &[Nodo]| otra_vez(n, caja, &rol);
        if esta(&medidor::arbol(&par.vista)).is_some() {
            tomar_y_medir(par, quiero, &l, |n| Some(esta(n).unwrap()), fu, out);
        }
    }
    los_dos(a, b, comun::teclado::quitar_foco);
}

fn tomar(par: &mut Par<MainWindow>, quiero: impl Fn(&[Nodo], usize) -> bool) -> Toma {
    let p = par.vista.global::<Palette>();
    let senales = [
        p.get_accent(),
        p.get_success(),
        p.get_warning(),
        p.get_danger(),
        p.get_info(),
        p.get_on_accent(),
        p.get_text_secondary(),
    ];
    let superficies = [
        p.get_surface1(),
        p.get_surface2(),
        p.get_surface3(),
        p.get_border(),
        p.get_border_strong(),
    ];
    par.tomar(
        |c, punto| senales.contains(&c) || (punto && !superficies.contains(&c)),
        quiero,
    )
}

struct Caso {
    escena: &'static Scene,
    estado: Option<&'static Estado>,
}

fn casos() -> Vec<Caso> {
    let de = |n: &str| {
        SCENES
            .iter()
            .find(|s| s.name == n)
            .unwrap_or_else(|| panic!("no hay escena {n}"))
    };
    SCENES
        .iter()
        .map(|escena| Caso {
            escena,
            estado: None,
        })
        .chain(ESTADOS.iter().map(|e| Caso {
            escena: de(e.pantalla),
            estado: Some(e),
        }))
        .collect()
}

/// Which test measures each case. All the states of a screen go together, so that the hover
/// and focus of a kind of control are measured once; the heaviest screens are dealt first.
fn reparto(casos: &[Caso]) -> Vec<usize> {
    let mut grupos: BTreeMap<&str, Vec<usize>> = BTreeMap::new();
    for (i, c) in casos.iter().enumerate() {
        grupos.entry(c.escena.name).or_default().push(i);
    }
    let mut grupos: Vec<_> = grupos.into_values().collect();
    grupos.sort_by_key(|g| std::cmp::Reverse(g.len()));
    let (mut carga, mut de) = ([0; TANDAS], vec![0; casos.len()]);
    for g in grupos {
        let k = (0..TANDAS).min_by_key(|&k| carga[k]).unwrap();
        // Mounting a screen with all its controls costs like another state.
        carga[k] += g.len() + 1;
        for i in g {
            de[i] = k;
        }
    }
    de
}

fn pedidos(var: &str) -> Option<Vec<String>> {
    let v = std::env::var(var).ok()?;
    (v != "all" && !v.is_empty()).then(|| v.split(',').map(str::to_owned).collect())
}

fn ventana(c: &Caso) -> (f32, f32) {
    c.estado.map_or(VENTANA, |e| e.ventana)
}

fn monta(c: &Caso, refs: &Path, escala: f32) -> Montada {
    let vp = ((1280.0 * escala) as u32, (800.0 * escala) as u32, escala);
    let m = montar(c.escena, refs, Some(vp));
    (c.escena.setup)(&m.ctx());
    if let Some(e) = c.estado {
        mock_elapsed_time(0);
        (e.poner)(&m.ctx());
    }
    let (w, h) = ventana(c);
    if (w, h) != VENTANA {
        // The app shrinks the whole UI with the window, and a layout this narrow is only
        // reached at 0.8 pixels per logical one, which is too few to measure: without its
        // notice the size changes and the scale does not.
        m.ui.on_resized(|_, _| {});
        let fisico = slint::PhysicalSize::new((w * escala) as u32, (h * escala) as u32);
        m.ui.window().set_size(fisico);
        m.ui.window().dispatch_event(WindowEvent::Resized {
            size: slint::LogicalSize::new(w, h),
        });
    }
    m
}

fn poner_estilo(m: &Montada, c: &Caso, estilo: Style, v: &mut Vestidor) {
    let fondo = c.estado.and_then(|e| e.fondo);
    v.viste(&m.ui, estilo, fondo, ventana(c));
    // Ajustes also shows which style is chosen, and what can be changed in it.
    let st = m.ui.global::<SettingsState>();
    st.set_style(Style::ALL.iter().position(|s| *s == estilo).unwrap() as i32);
    st.set_accent_fixed(estilo.fixed_accent());
    if c.estado.is_none() {
        st.set_tunable(estilo == Style::Landscape);
    }
}

/// The styles a screen is measured in.
fn estilos(c: &Caso) -> Vec<Style> {
    let pedidos = pedidos("CONTRASTE_ESTILOS");
    let propio = estilo_propio(c.escena.name);
    Style::ALL
        .into_iter()
        .filter(|e| propio.is_none_or(|p| p == *e))
        .filter(|e| {
            pedidos
                .as_ref()
                .is_none_or(|v| v.iter().any(|x| x == e.name()))
        })
        .collect()
}

/// The capture for the web has no background: the page of the site is behind.
fn detras(ui: &MainWindow, estilo: Style) -> Option<medidor::Rgb> {
    let c = Colors::for_style(estilo, None).background;
    ui.global::<Backdrop>()
        .get_hidden()
        .then_some([(c >> 16) as u8, (c >> 8) as u8, c as u8])
}

/// Measures one screen in every style.
fn medir_caso(
    c: &Caso,
    refs: &Path,
    v: &mut Vestidor,
    vistas: &mut HashSet<String>,
    fu: &Fuentes,
    out: &mut Cuenta,
) {
    let propio = estilo_propio(c.escena.name);
    let (a, b) = (monta(c, refs, escala()), monta(c, refs, escala()));
    let mut par = Par::new(a.ui.clone_strong(), b.ui.clone_strong());
    let lugar = |estilo: Style| Lugar {
        estilo: estilo.name(),
        pantalla: c.escena.name,
        estado: c.estado.map_or("reposo", |e| e.estado).to_owned(),
    };
    let estilos = estilos(c);
    for &estilo in &estilos {
        if propio.is_none() {
            for m in [&a, &b] {
                poner_estilo(m, c, estilo, v);
            }
        }
        par.detras = detras(&a.ui, estilo).unwrap_or(par.detras);
        los_dos(&a, &b, asentar);
        let t = tomar_y_medir(&mut par, |_, _| true, &lugar(estilo), |_| None, fu, out);
        let textos = t.tintas.iter().filter(|(_, t, _)| t.clase == Clase::Texto);
        out.vistos
            .entry(format!("{}--{}", c.escena.name, lugar(estilo).estado))
            .or_default()
            .insert(textos.count());
    }
    // Afterwards, because Tab scrolls the lists.
    let foto = c.estado.is_some_and(|e| e.fondo.is_some());
    if propio.is_none() {
        for &estilo in &estilos {
            for m in [&a, &b] {
                poner_estilo(m, c, estilo, v);
            }
            los_dos(&a, &b, asentar);
            let l = lugar(estilo);
            if c.escena.name == "instances_grid_es" && ventana(c) != VENTANA {
                globo_de_ayuda(&mut par, &a, &b, &l, fu, out);
            }
            let clave = if foto { "sobre una foto " } else { "" };
            pasar_el_puntero(&mut par, &a, &b, &l, clave, vistas, fu, out);
            // The black line of the focus ring is what it stands out from over a photo:
            // `foco_y_objetivos.rs`.
            if foto {
                continue;
            }
            recorrer_con_tab(&mut par, &a, &b, &l, vistas, fu, out);
        }
    }
    los_dos(&a, &b, |ui| ui.hide().unwrap());
}

/// Only paints the screen in every style, at `escala`.
fn fotografiar(c: &Caso, refs: &Path, escala: f32, dir: &Path, v: &mut Vestidor) {
    let m = monta(c, refs, escala);
    for estilo in Style::ALL {
        if estilo_propio(c.escena.name).is_some_and(|p| p != estilo) {
            continue;
        }
        if estilo_propio(c.escena.name).is_none() {
            poner_estilo(&m, c, estilo, v);
        }
        asentar(&m.ui);
        let nombre = match c.estado {
            Some(e) => format!("{}--{}.png", c.escena.name, e.estado.replace(' ', "-")),
            None => format!("{}.png", c.escena.name),
        };
        let d = dir.join(estilo.name());
        std::fs::create_dir_all(&d).unwrap();
        write_png(&d.join(nombre), &m.ui.window().take_snapshot().unwrap());
    }
    m.ui.hide().unwrap();
}

fn tanda(k: usize) {
    iniciar_plataforma();
    let refs = Path::new(env!("CARGO_MANIFEST_DIR")).join("../tools/paridad/ref");
    let salida = std::env::var_os("CONTRASTE_OUT").map(PathBuf::from);
    let escenas = pedidos("CONTRASTE_ESCENAS");
    let fotos: Option<f32> = std::env::var("CONTRASTE_FOTOS")
        .ok()
        .map(|v| v.parse().expect("CONTRASTE_FOTOS=escala"));
    let fu = Fuentes::leer();
    let (mut vistas, mut out) = (HashSet::new(), Cuenta::default());
    let mut v = Vestidor::new(fotos.unwrap_or_else(escala));
    let casos = casos();
    let de = reparto(&casos);
    for (i, c) in casos.iter().enumerate() {
        if de[i] != k
            || escenas
                .as_ref()
                .is_some_and(|e| !e.iter().any(|x| x == c.escena.name))
        {
            continue;
        }
        let t0 = Instant::now();
        match (fotos, &salida) {
            (Some(e), Some(d)) => fotografiar(c, &refs, e, d, &mut v),
            _ => medir_caso(c, &refs, &mut v, &mut vistas, &fu, &mut out),
        }
        println!(
            "[{k}] {} · {}: {:.1} s",
            c.escena.name,
            c.estado.map_or("reposo", |e| e.estado),
            t0.elapsed().as_secs_f32()
        );
    }
    if fotos.is_some() {
        return;
    }
    for (que, cuentas) in &out.vistos {
        // A style may show one text more or less (the accent row of Ajustes); a state that
        // the change of style undoes loses many.
        let (min, max) = (cuentas.first().unwrap(), cuentas.last().unwrap());
        if max - min > 6 {
            println!("[{k}] {que}: entre {min} y {max} textos según el estilo");
        }
    }
    for (que, c) in &out.finos {
        println!("[{k}] fino ({c:.2}): {que}");
    }
    println!(
        "[{k}] medidos {}, por debajo {}, sin núcleo macizo {}",
        out.medidos,
        out.filas.len(),
        out.sin_nucleo
    );
    let claves: BTreeSet<String> = out.filas.iter().map(Fila::clave).collect();
    if let Some(d) = salida {
        std::fs::create_dir_all(&d).unwrap();
        let mut csv = CABECERA.to_owned() + "\n";
        for f in &out.filas {
            csv += &(f.csv() + "\n");
        }
        std::fs::write(d.join(format!("medicion-{k}.csv")), csv).unwrap();
        let v: Vec<_> = claves.into_iter().collect();
        std::fs::write(d.join(format!("conocidos-{k}.txt")), v.join("\n") + "\n").unwrap();
        return;
    }
    sin_fallos(&out);
}

/// Every failure is in `conocidos.txt`.
fn sin_fallos(out: &Cuenta) {
    let conocidos: HashSet<&str> = CONOCIDOS
        .lines()
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .collect();
    let nuevos: Vec<String> = out
        .filas
        .iter()
        .filter(|f| !conocidos.contains(f.clave().as_str()))
        .map(|f| f.csv())
        .collect();
    assert!(
        nuevos.is_empty(),
        "{} textos o controles por debajo del contraste pedido:\n{CABECERA}\n{}",
        nuevos.len(),
        nuevos[..nuevos.len().min(40)].join("\n")
    );
}

macro_rules! tandas {
    ($($nombre:ident $k:literal),* $(,)?) => {
        $(#[test]
        fn $nombre() {
            tanda($k);
        })*
        const _: () = assert!([$($k),*].len() == TANDAS);
    };
}

tandas! {
    contraste_0 0, contraste_1 1, contraste_2 2, contraste_3 3, contraste_4 4,
    contraste_5 5, contraste_6 6, contraste_7 7, contraste_8 8, contraste_9 9,
}

/// The smallest scale of the app, in a window of 960 × 600 or less (`ui_scale_for`).
const ESCALA_MENOR: f32 = 0.8;

/// Measures the edges of a screen in every style, painted at `escala` as the app would. Every
/// border and divider, also the faint ones that no ratio is asked of, needs a pixel to be on,
/// and in a small window one that its neighbour does not cover.
fn medir_bordes(
    c: &Caso,
    refs: &Path,
    escala: f32,
    v: &mut Vestidor,
    fu: &Fuentes,
    out: &mut Cuenta,
    ralos: &mut BTreeSet<String>,
) {
    let m = monta(c, refs, escala);
    let mut par = Par::new(m.ui.clone_strong(), m.ui.clone_strong());
    // Whole pixels do not give every scale exactly.
    let real = par.escala;
    assert!(
        (real - escala).abs() < 0.01,
        "se pinta a {real}, no a {escala}"
    );
    for estilo in estilos(c) {
        if estilo_propio(c.escena.name).is_none() {
            poner_estilo(&m, c, estilo, v);
        }
        par.detras = detras(&m.ui, estilo).unwrap_or(par.detras);
        asentar(&m.ui);
        let vista = Foto::de(&m.ui, par.detras);
        let t = Toma {
            nodos: medidor::arbol(&m.ui),
            tintas: Vec::new(),
            ground: vista.clone(),
            vista,
        };
        let l = Lugar {
            estilo: estilo.name(),
            pantalla: c.escena.name,
            estado: format!("{} a {escala}", c.estado.map_or("reposo", |e| e.estado)),
        };
        medir(&par, &t, &l, None, fu, out);
        let mut perdidos = medidor::menos_de_un_pixel(&t.nodos, real);
        // From 1 up the divider of the grid/list toggle has always been under its neighbour.
        if real < 1.0 {
            perdidos.extend(medidor::lineas_tapadas(&t.nodos, real));
        }
        ralos.extend(
            perdidos
                .into_iter()
                .map(|i| format!("{escala}: {}", cadena(&t.nodos, i).join(" < "))),
        );
    }
    m.ui.hide().unwrap();
}

/// The owner's rule in a small window: every edge of a control is seen, 3:1 on what is painted.
#[test]
fn los_bordes_se_ven_en_una_ventana_pequena() {
    iniciar_plataforma();
    let refs = Path::new(env!("CARGO_MANIFEST_DIR")).join("../tools/paridad/ref");
    let escenas = pedidos("CONTRASTE_ESCENAS");
    let fu = Fuentes::leer();
    let (mut out, mut ralos) = (Cuenta::default(), BTreeSet::new());
    let mut v = Vestidor::new(ESCALA_MENOR);
    for c in &casos() {
        if escenas
            .as_ref()
            .is_none_or(|e| e.iter().any(|x| x == c.escena.name))
        {
            medir_bordes(c, &refs, ESCALA_MENOR, &mut v, &fu, &mut out, &mut ralos);
        }
    }
    println!("medidos {}, por debajo {}", out.medidos, out.filas.len());
    // A meter that finds no edges proves nothing.
    assert!(escenas.is_some() || out.medidos > 2000, "{}", out.medidos);
    println!("sin un píxel a la vista:\n{ralos:#?}");
    sin_fallos(&out);
    assert!(ralos.is_empty(), "bordes o líneas que no se ven");
}

/// The scales between the usual ones: a window a little small, screens at 125 %, 150 % and
/// 175 %, and the smallest window on a screen at 80 %. What changes from one to another is the rounding, not the colours.
#[test]
fn los_bordes_se_ven_con_escalas_partidas() {
    iniciar_plataforma();
    let refs = Path::new(env!("CARGO_MANIFEST_DIR")).join("../tools/paridad/ref");
    let fu = Fuentes::leer();
    let (mut out, mut ralos) = (Cuenta::default(), BTreeSet::new());
    for escala in [0.64, 0.87, 0.93, 0.99, 1.0, 1.25, 1.5, 1.75] {
        let mut v = Vestidor::new(escala);
        for c in casos().iter().filter(|c| {
            c.estado.is_none()
                && ["create_instance_es", "server_dialog_en", "settings_es"]
                    .contains(&c.escena.name)
        }) {
            medir_bordes(c, &refs, escala, &mut v, &fu, &mut out, &mut ralos);
        }
    }
    println!("medidos {}, por debajo {}", out.medidos, out.filas.len());
    assert!(out.medidos > 300, "{}", out.medidos);
    println!("sin un píxel a la vista:\n{ralos:#?}");
    sin_fallos(&out);
    assert!(ralos.is_empty(), "bordes o líneas que no se ven");
}

/// Copying the look from a model window gives the same pixels as choosing the style.
#[test]
fn el_vestidor_viste_como_la_app() {
    iniciar_plataforma();
    let refs = Path::new(env!("CARGO_MANIFEST_DIR")).join("../tools/paridad/ref");
    let escena = SCENES
        .iter()
        .find(|s| s.name == "instances_grid_es")
        .unwrap();
    let c = Caso {
        escena,
        estado: None,
    };
    let mut v = Vestidor::new(1.0);
    let fondos = Style::ALL.map(|s| (s, None));
    for (estilo, fondo) in fondos
        .into_iter()
        .chain([(Style::Aurora, Some((Fondo::Claro, 0.45)))])
    {
        let app = monta(&c, &refs, 1.0);
        app.ctl.set_prefs(prefs(estilo, fondo));
        asentar(&app.ui);
        let copia = monta(&c, &refs, 1.0);
        v.viste(&copia.ui, estilo, fondo, VENTANA);
        asentar(&copia.ui);
        let foto = |m: &Montada| m.ui.window().take_snapshot().unwrap();
        let (x, y) = (foto(&app), foto(&copia));
        let distintos = x
            .as_slice()
            .iter()
            .zip(y.as_slice())
            .filter(|(a, b)| a != b)
            .count();
        assert_eq!(distintos, 0, "{estilo:?} {fondo:?}: píxeles distintos");
        app.ui.hide().unwrap();
        copia.ui.hide().unwrap();
    }
}

#[test]
fn los_cinco_estilos_son_oscuros() {
    for s in Style::ALL {
        let c = Colors::for_style(s, None);
        let rgb = |c: u32| [(c >> 16) as u8, (c >> 8) as u8, c as u8];
        assert!(medidor::luminancia(rgb(c.background)) < 0.05, "{s:?}");
        assert!(medidor::luminancia(rgb(c.text)) > 0.7, "{s:?}");
    }
}

/// A role this test does not know is a kind of control it does not measure.
#[test]
fn ningun_rol_se_queda_sin_mirar() {
    for c in &Fuentes::leer().0 {
        for (k, l) in &c.lineas {
            let Some((_, r)) = l.split_once("accessible-role:") else {
                continue;
            };
            let r = r.trim().trim_start_matches("AccessibleRole.");
            let rol = r.split(|c: char| c != '-' && !c.is_alphanumeric()).next();
            let rol = rol.unwrap();
            let camel: String = rol
                .split('-')
                .map(|p| p[..1].to_uppercase() + &p[1..])
                .collect();
            assert!(
                es_control(&camel) || NO_SON_CONTROLES.contains(&rol),
                "{}:{k}: accessible-role {rol}",
                c.archivo
            );
        }
    }
}

// ---------------------------------------------------------------- the proof of the meter

mod muestra {
    slint::slint! {
        #[edition = "1.19"]
        // Known pairs. The names say what the meter has to read.
        export component Muestra inherits Window {
            in property <color> tinta;
            in property <color> fondo;
            in property <length> cuerpo: 13px;
            in property <int> peso: 400;
            in property <float> opacidad: 1;
            in property <bool> degradado;
            in property <bool> tapada;
            in property <length> grosor: 1px;
            width: 300px;
            height: 120px;
            background: fondo;
            default-font-family: "Inter";
            if degradado: Rectangle {
                background: @linear-gradient(90deg, #000000 0%, #FFFFFF 100%);
            }
            Text {
                x: 20px;
                y: 20px;
                width: 260px;
                text: "Hill 1l iii mundo";
                color: root.tinta;
                font-size: root.cuerpo;
                font-weight: root.peso;
                opacity: root.opacidad;
                overflow: clip;
            }
            Rectangle {
                x: 20px;
                y: 70px;
                width: 200px;
                height: 40px;
                border-radius: 8px;
                border-width: root.grosor;
                border-color: root.tinta;
                accessible-role: text-input;
            }
            if tapada: Rectangle { background: #204060; }
        }
    }
}

fn argb(c: u32) -> Color {
    Color::from_argb_encoded(c)
}

fn rgb(c: u32) -> medidor::Rgb {
    [(c >> 16) as u8, (c >> 8) as u8, c as u8]
}

/// `sobre` seen through `capa` with opacity `a`.
fn mezcla(capa: medidor::Rgb, sobre: medidor::Rgb, a: f64) -> medidor::Rgb {
    std::array::from_fn(|i| (capa[i] as f64 * a + sobre[i] as f64 * (1.0 - a)).round() as u8)
}

/// Text and edge as measured with that sample.
fn leer(poner: impl Fn(&muestra::Muestra)) -> (Option<Medida>, Option<Medida>) {
    leer_a(escala(), poner)
}

fn leer_a(escala: f32, poner: impl Fn(&muestra::Muestra)) -> (Option<Medida>, Option<Medida>) {
    let nueva = || {
        let m = muestra::Muestra::new().unwrap();
        m.window().dispatch_event(WindowEvent::ScaleFactorChanged {
            scale_factor: escala,
        });
        m.window().set_size(slint::PhysicalSize::new(
            (300.0 * escala) as u32,
            (120.0 * escala) as u32,
        ));
        poner(&m);
        m.show().unwrap();
        m
    };
    let mut par = Par::new(nueva(), nueva());
    let t = par.tomar(|_, _| false, |_, _| true);
    let texto = t
        .tintas
        .iter()
        .find(|(_, x, _)| x.clase == Clase::Texto)
        .and_then(|(_, _, m)| medir_tinta(&t.vista, &t.ground, m, Clase::Texto));
    let borde = bordes(&t.nodos).first().and_then(|&i| {
        medidor::medir_borde(
            &t.ground,
            &t.nodos[i],
            par.escala,
            |_, _| false,
            |_, _| false,
        )
    });
    los_dos_de(&par, |m| m.hide().unwrap());
    (texto, borde)
}

fn los_dos_de(p: &Par<muestra::Muestra>, f: impl Fn(&muestra::Muestra)) {
    f(&p.vista);
    f(&p.ground);
}

/// The error of the meter: on a flat background the reading is the exact ratio of the two
/// colours, whatever the size and weight; with opacity the renderer rounds each channel to
/// a whole level, which moves the ratio by less than 0.07.
#[test]
fn el_medidor_acierta() {
    iniciar_plataforma();
    // The app window brings the fonts.
    let _fuentes = MainWindow::new().unwrap();
    let mut peor = 0f64;
    let mut cerca = |que: &str, lee: f64, es: f64, margen: f64| {
        println!("{que}: lee {lee:.3}, es {es:.3}");
        assert!(
            (lee - es).abs() <= margen,
            "{que}: lee {lee:.3}, es {es:.3}"
        );
        peor = peor.max((lee - es).abs());
    };
    // Exact and near both limits: #767676 on white is 4.54 and #777777 is 4.48;
    // #949494 is 3.03 and #959595 is 2.99. Both polarities.
    for (t, f) in [
        (0xFF000000, 0xFFFFFFFF),
        (0xFFFFFFFF, 0xFF000000),
        (0xFF767676, 0xFFFFFFFF),
        (0xFF777777, 0xFFFFFFFF),
        (0xFF949494, 0xFFFFFFFF),
        (0xFF959595, 0xFFFFFFFF),
        (0xFFFFFFFF, 0xFF777777),
        (0xFFF9AE24, 0xFF14110E),
        (0xFF9C9792, 0xFF302D2A),
    ] {
        let es = medidor::contraste(rgb(t), rgb(f));
        // From the smallest and thinnest text of the app (9 px, regular) to a big one.
        for (cuerpo, peso) in [(9.0, 400), (12.0, 400), (13.5, 600), (34.0, 700)] {
            let (texto, borde) = leer(|m| {
                m.set_tinta(argb(t));
                m.set_fondo(argb(f));
                m.set_cuerpo(cuerpo);
                m.set_peso(peso);
            });
            let que = format!("{:08X} sobre {:08X} a {cuerpo} px/{peso}", t, f);
            cerca(&que, texto.expect(&que).ratio, es, 0.001);
            cerca(&format!("borde {que}"), borde.expect(&que).ratio, es, 0.001);
        }
    }
    // Fewer pixels than logical ones: a border of one pixel reads what it is, wherever it
    // falls, and one of less, which the renderer leaves out, does not pass for one.
    for escala in [0.8, 0.87, 1.25, 1.75] {
        for (grosor, es) in [(1.01 / escala, 4.54), (0.9 / escala, 1.0)] {
            let (_, borde) = leer_a(escala, |m| {
                m.set_tinta(argb(0xFF767676));
                m.set_fondo(argb(0xFFFFFFFF));
                m.set_grosor(grosor);
            });
            let que = format!("borde de {grosor} px a {escala}");
            cerca(&que, borde.expect(&que).ratio, es, 0.01);
        }
    }
    // Same colour as the background: it is found, and reads 1:1.
    let (texto, _) = leer(|m| {
        m.set_tinta(argb(0xFF14110E));
        m.set_fondo(argb(0xFF14110E));
    });
    cerca("invisible", texto.expect("invisible").ratio, 1.0, 0.001);
    // Transparency of the colour and opacity of the element: what reaches the eye.
    for (alfa, opacidad) in [(0.38, 1.0), (1.0, 0.45), (0.6, 0.75)] {
        let (t, f) = (rgb(0xEEEBE5), rgb(0x14110E));
        let es = medidor::contraste(mezcla(t, f, alfa * opacidad), f);
        let (texto, _) = leer(|m| {
            m.set_tinta(Color::from_argb_u8(
                (alfa * 255.0f64).round() as u8,
                t[0],
                t[1],
                t[2],
            ));
            m.set_fondo(argb(0xFF14110E));
            m.set_opacidad(opacidad as f32);
        });
        let que = format!("color al {alfa} y elemento al {opacidad}");
        cerca(&que, texto.expect(&que).ratio, es, 0.07);
    }
    // Over a gradient from black to white the mean would say 5.3; under the words the grey
    // text meets its own grey, and the worst character is what counts. The text spans
    // from x = 20 to about 130 of 300, where the background goes from 7 % to 43 % of white.
    let (texto, _) = leer(|m| {
        m.set_tinta(argb(0xFF404040));
        m.set_degradado(true);
    });
    let r = texto.expect("degradado").ratio;
    assert!(r < 1.15, "sobre el degradado lee {r:.3}");
    let (texto, _) = leer(|m| {
        m.set_tinta(argb(0xFFFFFFFF));
        m.set_degradado(true);
    });
    let m = texto.expect("degradado");
    println!("blanco sobre degradado: {m:?}");
    let g = m.fondo[0] as f64 / 255.0;
    // The last letter, not the first nor the mean.
    assert!((0.36..0.46).contains(&g), "fondo {g:.3} en el degradado");
    // Behind something opaque there is nothing to measure.
    let (texto, _) = leer(|m| {
        m.set_tinta(argb(0xFFFFFFFF));
        m.set_fondo(argb(0xFF000000));
        m.set_tapada(true);
    });
    assert!(texto.is_none(), "mide un texto tapado: {texto:?}");
    println!("mayor error: {peor:.4}");
}
