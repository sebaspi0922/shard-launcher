//! Controller of each screen, stored in a `thread_local` of the UI thread so other threads
//! can request work from it with `post` (each module exposes its own and delegates here).

use std::cell::RefCell;
use std::rc::Rc;
use std::thread::LocalKey;

/// Where the controller of a screen is stored.
pub(crate) type Slot<T> = RefCell<Option<Rc<T>>>;

/// `f` with the controller, already on the UI thread; it does nothing if it is not yet
/// registered.
pub(crate) fn with_slot<T: 'static>(slot: &'static LocalKey<Slot<T>>, f: impl FnOnce(&Rc<T>)) {
    slot.with(|c| {
        if let Some(x) = c.borrow().as_ref() {
            f(x);
        }
    })
}

/// Runs `f` on the UI thread with the controller (from any thread).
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
