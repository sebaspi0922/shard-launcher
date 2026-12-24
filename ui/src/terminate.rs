//! Quitting from macOS: Cmd+Q, «Quit» in the Dock and logging out call `terminate:`, which ends
//! the process without going back to the event loop. AppKit asks the application delegate first,
//! but winit's (0.30) does not answer; this adds the answer to it.

use std::cell::RefCell;
use std::rc::Rc;

use objc2::rc::Retained;
use objc2::runtime::{AnyObject, Imp, Sel};
use objc2::{MainThreadMarker, class, ffi, msg_send, sel};

/// `NSApplicationTerminateReply`.
const CANCEL: usize = 0;
const NOW: usize = 1;

type May = Rc<dyn Fn() -> bool>;

thread_local! {
    static MAY: RefCell<Option<May>> = const { RefCell::new(None) };
}

extern "C-unwind" fn should_terminate(_: &AnyObject, _: Sel, _: *mut AnyObject) -> usize {
    let may = MAY.with_borrow(Clone::clone);
    if may.is_none_or(|may| may()) {
        NOW
    } else {
        CANCEL
    }
}

/// Before macOS ends the process it calls `may`: with `false`, Shard stays open. Without winit's
/// application (tests with another backend) it does nothing.
pub fn on_terminate(may: impl Fn() -> bool + 'static) {
    if MainThreadMarker::new().is_none() {
        return;
    }
    // SAFETY: on the main thread, where `NSApplication` has to be used, and with the types of
    // these messages.
    let (app, delegate): (Retained<AnyObject>, Option<Retained<AnyObject>>) = unsafe {
        let app: Retained<AnyObject> = msg_send![class!(NSApplication), sharedApplication];
        let delegate = msg_send![&app, delegate];
        (app, delegate)
    };
    let Some(delegate) = delegate else { return };
    MAY.set(Some(Rc::new(may)));
    let answer: extern "C-unwind" fn(&AnyObject, Sel, *mut AnyObject) -> usize = should_terminate;
    // SAFETY: the function has the signature that `applicationShouldTerminate:` has in AppKit
    // (`Q@:@`), and its class lives as long as the process.
    let added = unsafe {
        ffi::class_addMethod(
            std::ptr::from_ref(delegate.class()).cast_mut(),
            sel!(applicationShouldTerminate:),
            std::mem::transmute::<
                extern "C-unwind" fn(&AnyObject, Sel, *mut AnyObject) -> usize,
                Imp,
            >(answer),
            c"Q@:@".as_ptr(),
        )
    };
    if !added.as_bool() {
        tracing::warn!("macOS already has who answers when it quits the app");
        return;
    }
    // SAFETY: the same delegate it had. AppKit may note which methods it has when it is set.
    unsafe { msg_send![&app, setDelegate: &*delegate] }
}
