//! Controlador de cada pantalla, guardado en un `thread_local` del hilo de
//! la UI para que otros hilos le pidan trabajo con `post` (cada módulo expone
//! el suyo y delega aquí).

use std::cell::RefCell;
use std::rc::Rc;
use std::thread::LocalKey;

/// Dónde se guarda el controlador de una pantalla.
pub(crate) type Slot<T> = RefCell<Option<Rc<T>>>;

/// `f` con el controlador, ya en el hilo de la UI; no hace nada si aún no se
/// registró.
pub(crate) fn with_slot<T: 'static>(slot: &'static LocalKey<Slot<T>>, f: impl FnOnce(&Rc<T>)) {
    slot.with(|c| {
        if let Some(x) = c.borrow().as_ref() {
            f(x);
        }
    })
}

/// Ejecuta `f` en el hilo de la UI con el controlador (desde cualquier hilo).
pub(crate) fn post_to<T: 'static>(
    slot: &'static LocalKey<Slot<T>>,
    f: impl FnOnce(&Rc<T>) + Send + 'static,
) {
    let r = slint::invoke_from_event_loop(move || with_slot(slot, f));
    if let Err(e) = r {
        tracing::debug!(error = %e, "la UI ya no está");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    thread_local! {
        static SLOT: Slot<u32> = const { RefCell::new(None) };
    }

    #[test]
    fn sin_controlador_no_llama_y_con_el_registrado_si() {
        let mut calls = 0;
        with_slot(&SLOT, |_| calls += 1);
        assert_eq!(calls, 0);
        SLOT.with(|c| *c.borrow_mut() = Some(Rc::new(7)));
        let mut seen = None;
        with_slot(&SLOT, |v| seen = Some(**v));
        assert_eq!(seen, Some(7));
    }
}
