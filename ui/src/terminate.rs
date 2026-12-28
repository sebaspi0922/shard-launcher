//! Quitting from macOS: Cmd+Q, «Quit» in the Dock and logging out call `terminate:`, which ends
//! the process without going back to the event loop. AppKit asks the application delegate first,
//! but winit's (0.30) does not answer; this adds the answer to it. The same with the Dock icon,
//! Finder and Spotlight, which tell the open app that it was opened again.

use std::cell::RefCell;
use std::ffi::CStr;
use std::rc::Rc;

use objc2::rc::Retained;
use objc2::runtime::{AnyObject, Bool, Imp, Sel};
use objc2::{MainThreadMarker, class, ffi, msg_send, sel};

/// `NSApplicationTerminateReply`.
const CANCEL: usize = 0;
const NOW: usize = 1;

type May = Rc<dyn Fn() -> bool>;

thread_local! {
    static MAY: RefCell<Option<May>> = const { RefCell::new(None) };
    static REOPEN: RefCell<Option<Rc<dyn Fn()>>> = const { RefCell::new(None) };
}

extern "C-unwind" fn should_terminate(_: &AnyObject, _: Sel, _: *mut AnyObject) -> usize {
    let may = MAY.with_borrow(Clone::clone);
    if may.is_none_or(|may| may()) {
        NOW
    } else {
        CANCEL
    }
}

extern "C-unwind" fn should_handle_reopen(
    _: &AnyObject,
    _: Sel,
    _: *mut AnyObject,
    visible: Bool,
) -> Bool {
    let reopen = REOPEN.with_borrow(Clone::clone);
    match reopen {
        // Out of sight in the background or minimized. AppKit already raises the ones in sight.
        Some(reopen) if visible.is_false() => {
            reopen();
            Bool::NO
        }
        _ => Bool::YES,
    }
}

/// Before macOS ends the process it calls `may`: with `false`, Shard stays open. Without winit's
/// application (tests with another backend) it does nothing.
pub fn on_terminate(may: impl Fn() -> bool + 'static) {
    MAY.set(Some(Rc::new(may)));
    let answer: extern "C-unwind" fn(&AnyObject, Sel, *mut AnyObject) -> usize = should_terminate;
    // SAFETY: the function has the signature that the method has in AppKit (`Q@:@`).
    unsafe {
        let imp = std::mem::transmute::<
            extern "C-unwind" fn(&AnyObject, Sel, *mut AnyObject) -> usize,
            Imp,
        >(answer);
        answer_for_delegate(sel!(applicationShouldTerminate:), imp, c"Q@:@");
    }
}

/// Calls `reopen` when Shard, open and with no window in sight, is opened again (Dock, Finder,
/// Launchpad, Spotlight).
/// Without winit's application it does nothing.
pub fn on_reopen(reopen: impl Fn() + 'static) {
    type Answer = extern "C-unwind" fn(&AnyObject, Sel, *mut AnyObject, Bool) -> Bool;
    REOPEN.set(Some(Rc::new(reopen)));
    // `BOOL` is a `bool` on Apple silicon and a `signed char` on Intel.
    let types = if cfg!(target_arch = "aarch64") {
        c"B@:@B"
    } else {
        c"c@:@c"
    };
    // SAFETY: the function has the signature that the method has in AppKit, the one in `types`.
    unsafe {
        let imp = std::mem::transmute::<Answer, Imp>(should_handle_reopen);
        let method = sel!(applicationShouldHandleReopen:hasVisibleWindows:);
        answer_for_delegate(method, imp, types);
    }
}

/// Adds the method to the class of winit's delegate.
///
/// # Safety
/// `imp` has the signature that `method` has in AppKit, and `types` describes it.
unsafe fn answer_for_delegate(method: Sel, imp: Imp, types: &CStr) {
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
    // SAFETY: the caller answers for the signature, and the class lives as long as the process.
    let added = unsafe {
        ffi::class_addMethod(
            std::ptr::from_ref(delegate.class()).cast_mut(),
            method,
            imp,
            types.as_ptr(),
        )
    };
    if !added.as_bool() {
        tracing::warn!(?method, "macOS already has who answers this for the app");
        return;
    }
    // SAFETY: the same delegate it had. AppKit may note which methods it has when it is set.
    unsafe { msg_send![&app, setDelegate: &*delegate] }
}
