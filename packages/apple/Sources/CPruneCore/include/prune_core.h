// The Rust core's C interface (crates/prune-mobile/src/ffi.rs). Everything is JSON text.

#ifndef PRUNE_CORE_H
#define PRUNE_CORE_H

#include <stdbool.h>

// Called on a background thread with one event. The text is only valid during the call.
typedef void (*prune_core_event_callback)(const char *event_json, void *context);

// Starts the core with an `api::Config`. Returns false if it couldn't start.
bool prune_core_start(const char *config_json, prune_core_event_callback callback, void *context);

// Sends one command, an `api::Envelope`. Its answer arrives as a `reply` event.
void prune_core_command(const char *envelope_json);

// Saves the settings now (when the app goes to the background).
void prune_core_flush(void);

#endif
