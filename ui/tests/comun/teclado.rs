//! Keyboard harness: what has the focus (read from `WindowInner::focus_item`, which
//! `ElementHandle` does not expose), Tab and Shift+Tab, and keys with modifiers.

#![allow(dead_code)]

use std::fmt;

use i_slint_core::accessibility::AccessibleStringProperty;
use i_slint_core::input::FocusReason;
use i_slint_core::item_tree::ParentItemTraversalMode;
use i_slint_core::items::{FocusScope, TextInput};
use i_slint_core::window::WindowInner;
use slint::ComponentHandle;
use slint::platform::{Key, WindowEvent};

/// The element with the focus and the accessible properties of its nearest ancestor with a
/// label (or id).
#[derive(Debug, Clone, PartialEq)]
pub struct Foco {
    /// Type and id of the element in the .slint, e.g. `TextInput#input`.
    pub elemento: String,
    pub rol: String,
    pub etiqueta: String,
    pub id: String,
    pub ancho: f32,
    pub alto: f32,
}

impl Foco {
    /// How it is named in the walks: the label, or `#id`, or the element.
    pub fn nombre(&self) -> String {
        if !self.etiqueta.is_empty() {
            self.etiqueta.clone()
        } else if !self.id.is_empty() {
            format!("#{}", self.id)
        } else {
            self.elemento.clone()
        }
    }

    /// It is visible and a screen reader can name it.
    pub fn es_valido(&self) -> bool {
        self.ancho > 0.0 && self.alto > 0.0 && !self.etiqueta.is_empty()
    }
}

impl fmt::Display for Foco {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{} ({}, {} «{}» id={}, {}x{})",
            self.nombre(),
            self.elemento,
            self.rol,
            self.etiqueta,
            self.id,
            self.ancho,
            self.alto
        )
    }
}

/// What has the focus now, or `None`.
///
/// Careful: if Tab finds nobody that accepts focus, Slint leaves in `focus_item` the last
/// element that rejected it (e.g. a `TouchArea`). That is why only a `TextInput` or
/// `FocusScope` with `has-focus` counts.
pub fn focused<C: ComponentHandle>(ui: &C) -> Option<Foco> {
    let item = WindowInner::from_pub(ui.window())
        .focus_item
        .borrow()
        .upgrade()?;
    let tiene = item
        .downcast::<TextInput>()
        .is_some_and(|t| t.as_pin_ref().has_focus())
        || item
            .downcast::<FocusScope>()
            .is_some_and(|f| f.as_pin_ref().has_focus());
    if !tiene {
        return None;
    }
    let elemento = item
        .element_type_names_and_ids(0)
        .unwrap_or_default()
        .iter()
        .map(|(t, i)| {
            if i.is_empty() {
                t.to_string()
            } else {
                format!("{t}#{i}")
            }
        })
        .collect::<Vec<_>>()
        .join(" < ");
    let g = item.geometry();
    let mut foco = Foco {
        elemento,
        rol: String::new(),
        etiqueta: String::new(),
        id: String::new(),
        ancho: g.size.width,
        alto: g.size.height,
    };
    let mut cur = Some(item);
    while let Some(it) = cur {
        if it.is_accessible() {
            let etiqueta = it
                .accessible_string_property(AccessibleStringProperty::Label)
                .unwrap_or_default();
            let id = it
                .accessible_string_property(AccessibleStringProperty::Id)
                .unwrap_or_default();
            if foco.rol.is_empty() || !etiqueta.is_empty() || !id.is_empty() {
                foco.rol = format!("{:?}", it.accessible_role());
                foco.etiqueta = etiqueta.to_string();
                foco.id = id.to_string();
            }
            if !foco.etiqueta.is_empty() || !foco.id.is_empty() {
                break;
            }
        }
        cur = it.parent_item(ParentItemTraversalMode::StopAtPopups);
    }
    Some(foco)
}

/// Removes the focus from whoever has it (like `clear-focus()` in the .slint).
pub fn quitar_foco<C: ComponentHandle>(ui: &C) {
    let inner = WindowInner::from_pub(ui.window());
    let item = inner.focus_item.borrow().upgrade();
    if let Some(item) = item {
        inner.set_focus_item(&item, false, FocusReason::Programmatic);
    }
    settle();
}

/// Deja correr animaciones y temporizadores.
pub fn settle() {
    i_slint_backend_testing::testing_backend::mock_elapsed_time(500);
}

/// Modifiers that are held down around a key.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mod {
    Shift,
    Ctrl,
    Alt,
    Meta,
}

impl Mod {
    fn tecla(self) -> Key {
        match self {
            Mod::Shift => Key::Shift,
            Mod::Ctrl => Key::Control,
            Mod::Alt => Key::Alt,
            Mod::Meta => Key::Meta,
        }
    }
}

fn press<C: ComponentHandle>(ui: &C, text: slint::SharedString) {
    ui.window().dispatch_event(WindowEvent::KeyPressed { text });
}

fn release<C: ComponentHandle>(ui: &C, text: slint::SharedString) {
    ui.window()
        .dispatch_event(WindowEvent::KeyReleased { text });
}

/// Presses and releases `texto` (a key or a character) with `mods` held.
pub fn pulsar_texto<C: ComponentHandle>(ui: &C, mods: &[Mod], texto: &str) {
    for m in mods {
        press(ui, m.tecla().into());
    }
    press(ui, texto.into());
    release(ui, texto.into());
    for m in mods.iter().rev() {
        release(ui, m.tecla().into());
    }
    settle();
}

/// Presses and releases `k` with `mods` held.
pub fn pulsar<C: ComponentHandle>(ui: &C, mods: &[Mod], k: Key) {
    let t: slint::SharedString = k.into();
    pulsar_texto(ui, mods, &t);
}

pub fn tab<C: ComponentHandle>(ui: &C) {
    pulsar(ui, &[], Key::Tab);
}

/// Presses Tab until the focus meets `pred` (or `max` times).
pub fn tab_hasta<C: ComponentHandle>(
    ui: &C,
    max: usize,
    pred: impl Fn(&Foco) -> bool,
) -> Option<Foco> {
    for _ in 0..max {
        tab(ui);
        if let Some(f) = focused(ui).filter(|f| pred(f)) {
            return Some(f);
        }
    }
    None
}

/// Shift+Tab arrives as `Backtab` with Shift held.
pub fn shift_tab<C: ComponentHandle>(ui: &C) {
    pulsar(ui, &[Mod::Shift], Key::Backtab);
}

pub fn esc<C: ComponentHandle>(ui: &C) {
    pulsar(ui, &[], Key::Escape);
}

pub fn enter<C: ComponentHandle>(ui: &C) {
    pulsar(ui, &[], Key::Return);
}

pub fn espacio<C: ComponentHandle>(ui: &C) {
    pulsar_texto(ui, &[], " ");
}

pub fn arriba<C: ComponentHandle>(ui: &C, mods: &[Mod]) {
    pulsar(ui, mods, Key::UpArrow);
}

pub fn abajo<C: ComponentHandle>(ui: &C, mods: &[Mod]) {
    pulsar(ui, mods, Key::DownArrow);
}

pub fn izquierda<C: ComponentHandle>(ui: &C, mods: &[Mod]) {
    pulsar(ui, mods, Key::LeftArrow);
}

pub fn derecha<C: ComponentHandle>(ui: &C, mods: &[Mod]) {
    pulsar(ui, mods, Key::RightArrow);
}

/// Presses Tab until it returns to the first element reached (or `max` times) and returns
/// each stop. Empty if Tab leads nowhere.
pub fn recorrer_con_tab_focos<C: ComponentHandle>(ui: &C, max: usize) -> Vec<Foco> {
    let mut paradas: Vec<Foco> = Vec::new();
    for _ in 0..max {
        tab(ui);
        let Some(f) = focused(ui) else { break };
        if paradas.first() == Some(&f) {
            break;
        }
        paradas.push(f);
    }
    paradas
}

/// Like [`recorrer_con_tab_focos`], with the name of each stop.
pub fn recorrer_con_tab<C: ComponentHandle>(ui: &C, max: usize) -> Vec<String> {
    recorrer_con_tab_focos(ui, max)
        .iter()
        .map(Foco::nombre)
        .collect()
}

/// The Tab cycle is exactly `esperado` (by name).
#[track_caller]
pub fn assert_orden_tab<C: ComponentHandle>(ui: &C, esperado: &[&str]) {
    let visto = recorrer_con_tab(ui, esperado.len() * 2 + 4);
    assert_eq!(visto, esperado, "orden de Tab");
}

/// No Tab stop is invisible (size 0) or lacks a label.
#[track_caller]
pub fn assert_tab_sin_paradas_invisibles<C: ComponentHandle>(ui: &C, donde: &str) {
    let malas: Vec<String> = recorrer_con_tab_focos(ui, 40)
        .iter()
        .filter(|f| !f.es_valido())
        .map(Foco::to_string)
        .collect();
    assert!(malas.is_empty(), "{donde}: Tab pasa por {malas:?}");
}

/// Compares the real objects, not their labels: several cards have a «Jugar» button. In a
/// dialog only the content of that layer counts.
#[track_caller]
pub fn comprobar_acciones<C: ComponentHandle>(ui: &C, pantalla: &str, dialogo: bool) {
    let nombres = faltan_acciones(ui, dialogo);
    assert!(nombres.is_empty(), "{pantalla}: Tab no llegó a {nombres:?}");
}

/// What `comprobar_acciones` does, returning what Tab does not reach (empty if it reaches
/// everything).
pub fn faltan_acciones<C: ComponentHandle>(ui: &C, dialogo: bool) -> Vec<String> {
    use i_slint_core::accessibility::{
        AccessibleStringProperty as Prop, SupportedAccessibilityAction,
    };
    use i_slint_core::item_tree::ItemRc;
    use i_slint_core::items::AccessibleRole;

    fn acciones(item: &ItemRc, out: &mut Vec<ItemRc>) {
        // Tab enters the active option. rail_y_pestanas tests the arrow keys.
        let id = item.accessible_string_property(Prop::Id);
        let checked = item.accessible_string_property(Prop::Checked);
        if item.accessible_role() == AccessibleRole::Tab {
            let selected = item.accessible_string_property(Prop::ItemSelected);
            if selected.as_deref().or(checked.as_deref()) == Some("false") {
                return;
            }
        }
        if matches!(id.as_deref(), Some("segment" | "interval"))
            && checked.as_deref() == Some("false")
        {
            return;
        }
        // A group of options has a single stop, the chosen option.
        if checked.as_deref() == Some("false")
            && item
                .element_type_names_and_ids(0)
                .is_some_and(|t| t.iter().any(|(t, _)| t == "GroupItem"))
        {
            return;
        }
        // These segmented controls take the focus as a unit.
        if matches!(
            id.as_deref(),
            Some("view-toggle" | "mode" | "difficulty" | "seg")
        ) && item.is_visible()
        {
            out.push(item.clone());
            return;
        }
        if item.is_accessible()
            && item.is_visible()
            && matches!(
                item.accessible_role(),
                AccessibleRole::Button
                    | AccessibleRole::Tab
                    | AccessibleRole::ListItem
                    | AccessibleRole::Checkbox
                    | AccessibleRole::Switch
            )
            && item
                .supported_accessibility_actions()
                .contains(SupportedAccessibilityAction::Default)
            && item.accessible_string_property(Prop::Enabled).as_deref() != Some("false")
        {
            out.push(item.clone());
        }
        let mut child = item.first_child();
        while let Some(node) = child {
            acciones(&node, out);
            child = node.next_sibling();
        }
    }

    let window = WindowInner::from_pub(ui.window());
    let focus = || {
        window
            .focus_item
            .borrow()
            .upgrade()
            .expect("sin foco tras Tab")
    };
    let root = if dialogo {
        focus()
    } else {
        ItemRc::new(window.component(), 0)
    };
    let mut pendientes = Vec::new();
    acciones(&root, &mut pendientes);
    assert!(
        !pendientes.is_empty(),
        "no hay acciones que alcanzar con Tab"
    );
    let mut visitados = Vec::new();
    loop {
        tab(ui);
        let item = focus();
        if visitados.contains(&item) {
            break;
        }
        visitados.push(item.clone());
        let mut parent = Some(item);
        while let Some(node) = parent {
            if let Some(i) = pendientes.iter().position(|p| p == &node) {
                pendientes.swap_remove(i);
                break;
            }
            parent = node.parent_item(ParentItemTraversalMode::StopAtPopups);
        }
    }
    pendientes
        .iter()
        .map(|p| {
            format!(
                "{:?} {:?} {:?}",
                p.accessible_role(),
                p.accessible_string_property(Prop::Id),
                p.accessible_string_property(Prop::Label)
            )
        })
        .collect()
}
