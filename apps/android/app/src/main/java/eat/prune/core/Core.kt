package eat.prune.core

import android.content.Context

/** Hears the core's events, one JSON object each, on the core's threads. */
fun interface EventListener {
    fun onEvent(json: String)
}

/** The Rust core, crates/prune-mobile (`android.rs`): JSON commands in, JSON events out. */
object Core {
    init {
        System.loadLibrary("prune_mobile")
    }

    /**
     * Starts the core with an `api::Config` as JSON. Starting twice keeps the first. `context` is
     * the application's, which the audio output (cpal on AAudio) reaches through JNI.
     */
    @JvmStatic
    external fun nativeStart(context: Context, configJson: String, listener: EventListener): Boolean

    /** Sends one command, an `api::Envelope` as JSON. Its answer arrives as a `reply` event. */
    @JvmStatic
    external fun nativeCommand(envelopeJson: String)

    /** Saves the settings now. */
    @JvmStatic
    external fun nativeFlush()
}
