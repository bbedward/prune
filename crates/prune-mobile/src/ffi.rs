//! The C functions the iOS app calls (and the JNI functions in `android.rs` wrap). Everything
//! crossing the boundary is JSON text: commands go in through `prune_core_command`, events come
//! out through the callback given to `prune_core_start`.

use crate::api::{Config, Envelope, Event};
use crate::run::Running;
use std::ffi::{CStr, CString, c_char, c_void};
use std::sync::{Arc, OnceLock};

/// Called on a background thread with one event as NUL-terminated JSON. The text is only valid
/// during the call.
pub type EventCallback = extern "C" fn(event_json: *const c_char, context: *mut c_void);

pub(crate) static RUNNING: OnceLock<Running> = OnceLock::new();

struct Context(*mut c_void);
unsafe impl Send for Context {}
unsafe impl Sync for Context {}

fn text(pointer: *const c_char) -> Option<String> {
    if pointer.is_null() {
        return None;
    }
    unsafe { CStr::from_ptr(pointer) }.to_str().ok().map(String::from)
}

/// Starts the core with a sink for its events. Starting twice keeps the first.
pub(crate) fn start(config: Config, sink: Arc<dyn Fn(Event) + Send + Sync>) -> bool {
    if RUNNING.get().is_some() {
        return true;
    }
    match Running::start(config, sink) {
        Ok(r) => RUNNING.set(r).is_ok(),
        Err(e) => {
            tracing::error!("prune core couldn't start: {e}");
            false
        }
    }
}

pub(crate) fn command_json(json: &str) {
    let Some(running) = RUNNING.get() else { return };
    match serde_json::from_str::<Envelope>(json) {
        Ok(env) => running.command(env.id, env.command),
        Err(e) => tracing::warn!("bad command {json}: {e}"),
    }
}

/// Starts the core. `config_json` is an `api::Config`. Returns false if it couldn't start.
#[unsafe(no_mangle)]
pub extern "C" fn prune_core_start(config_json: *const c_char, callback: EventCallback, context: *mut c_void) -> bool {
    let Some(config) = text(config_json).and_then(|j| serde_json::from_str::<Config>(&j).ok()) else { return false };
    let context = Context(context);
    let sink = Arc::new(move |event: Event| {
        let context = &context;
        let Ok(json) = serde_json::to_string(&event) else { return };
        let Ok(json) = CString::new(json) else { return };
        callback(json.as_ptr(), context.0);
    });
    start(config, sink)
}

/// Sends one command: an `api::Envelope` as JSON. Its answer arrives as a `reply` event.
#[unsafe(no_mangle)]
pub extern "C" fn prune_core_command(envelope_json: *const c_char) {
    if let Some(json) = text(envelope_json) {
        command_json(&json);
    }
}

/// Saves settings now (call when the app goes to the background).
#[unsafe(no_mangle)]
pub extern "C" fn prune_core_flush() {
    if let Some(r) = RUNNING.get() {
        r.flush();
    }
}
