//! Proof of running on the UI thread, which is the main thread on macOS, where `Tray::new` must run
//! ("macOS tray must be created on the main thread"). Tray items are created and rebuilt only
//! with a `UiThread` in hand. `update` makes one inside `AppHandle::update`, and `at_launch` makes
//! one on the main thread before `App::run`. A `UiThread` is neither `Send` nor `Sync`, so a
//! worker thread can't receive one.

use std::marker::PhantomData;

use rune::{AppHandle, Tx};

/// Held only on the UI thread (see the module doc).
#[derive(Clone, Copy)]
pub struct UiThread(PhantomData<*const ()>);

impl UiThread {
    /// On the main thread before `App::run`. Panics on any other thread.
    pub fn at_launch() -> Self {
        let here = std::thread::current();
        assert_eq!(
            here.name(),
            Some("main"),
            "UiThread::at_launch called on thread {:?}, not the main thread",
            here.name()
        );
        UiThread(PhantomData)
    }
}

/// `AppHandle::update` with the UI-thread proof: `f` runs on the UI thread, from any caller.
pub fn update<S: 'static>(app: &AppHandle<S>, f: impl FnOnce(&mut S, &mut Tx, UiThread) + Send + 'static) {
    app.update(move |s, tx| f(s, tx, UiThread(PhantomData)));
}
