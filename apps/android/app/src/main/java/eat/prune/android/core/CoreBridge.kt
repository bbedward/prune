package eat.prune.android.core

import android.content.Context
import eat.prune.android.BuildConfig
import eat.prune.core.Core
import eat.prune.core.EventListener
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.flow.MutableSharedFlow
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.SharedFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asSharedFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonNull
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.booleanOrNull
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.atomic.AtomicLong

/** What the core said went wrong. */
class CoreError(override val message: String) : Exception(message)

/** A source of lyrics for the playing track; `sync` is "word", "line" or "none". */
data class LyricsChoice(val source: String, val name: String, val sync: String, val problem: String?)

/** The audio settings the core keeps. */
data class AudioSettings(val quality: String, val equalizer: String)

/**
 * The app's end of the Rust core. Commands go in as `{"id": n, "command": {...}}`; the core's
 * events come out on its own threads and land in flows, and a `reply` answers the request with
 * its id.
 */
class CoreBridge {
    private val _state = MutableStateFlow(PlayerState())
    /** The player, from the latest `state` event (and `seeked`'s new clock). */
    val state: StateFlow<PlayerState> = _state.asStateFlow()

    private val _lyrics = MutableStateFlow<Lyrics?>(null)
    /** The latest `lyrics` event; its video id says which track it is for. */
    val lyrics: StateFlow<Lyrics?> = _lyrics.asStateFlow()

    private val _account = MutableStateFlow<Account?>(null)
    val account: StateFlow<Account?> = _account.asStateFlow()

    private val _toasts = MutableSharedFlow<String>(extraBufferCapacity = 16)
    val toasts: SharedFlow<String> = _toasts.asSharedFlow()

    private val _seeked = MutableSharedFlow<Double>(extraBufferCapacity = 16)
    /** Real jumps in position: a seek, a track change, drift. Never play or pause. */
    val seeked: SharedFlow<Double> = _seeked.asSharedFlow()

    private val _ended = MutableSharedFlow<String>(extraBufferCapacity = 16)
    /** The video ids of tracks that played to their end. */
    val trackEnded: SharedFlow<String> = _ended.asSharedFlow()

    private val nextId = AtomicLong(0)
    private val waiting = ConcurrentHashMap<Long, CompletableDeferred<JsonElement>>()
    @Volatile
    var started = false
        private set
    private var context: Context? = null
    private var lastTry = 0L

    /**
     * Starts the core. It can fail when the audio output can't be opened yet (just after the phone
     * starts, say); the next command then tries again.
     */
    fun start(context: Context): Boolean {
        if (started) return true
        this.context = context.applicationContext
        lastTry = System.currentTimeMillis()
        val config = jsonOf(
            mapOf(
                "data_dir" to context.filesDir.resolve("core").path,
                "cache_dir" to context.cacheDir.resolve("core").path,
                "platform" to "android",
                "app_version" to BuildConfig.VERSION_NAME,
            ),
        )
        started = runCatching { Core.nativeStart(context.applicationContext, config.toString(), EventListener(::received)) }.getOrDefault(false)
        if (started) send(mapOf("type" to "state"))
        return started
    }

    /** Tries to start again, at most every two seconds, if the first start failed. */
    private fun ready(): Boolean {
        if (started) return true
        val context = context ?: return false
        if (System.currentTimeMillis() - lastTry < 2000) return false
        return start(context)
    }

    /** Sends a `prune_core::Command` ([PlayerCommand]) to the player. */
    fun player(command: JsonElement) = send(mapOf("type" to "player", "command" to command))

    /** Sends a command nobody waits on. */
    fun send(command: Map<String, Any?>) {
        if (!ready()) return
        Core.nativeCommand(jsonOf(mapOf("id" to 0, "command" to command)).toString())
    }

    /** Sends a command and waits for its reply's value. */
    suspend fun request(command: Map<String, Any?>): JsonElement {
        if (!ready()) throw CoreError("Prune’s core didn’t start.")
        val id = nextId.incrementAndGet()
        val answer = CompletableDeferred<JsonElement>()
        waiting[id] = answer
        try {
            Core.nativeCommand(jsonOf(mapOf("id" to id, "command" to command)).toString())
            return answer.await()
        } finally {
            waiting.remove(id)
        }
    }

    private suspend fun requestObject(command: Map<String, Any?>): JSON = request(command) as? JsonObject ?: EmptyJSON

    suspend fun home(): List<Shelf> = Shelf.list(requestObject(mapOf("type" to "home"))["shelves"] ?: JsonNull)
    suspend fun explore(): Explore = Explore.read(requestObject(mapOf("type" to "explore")))
    suspend fun mood(id: String): List<Shelf> = Shelf.list(request(mapOf("type" to "mood", "id" to id)))
    suspend fun search(query: String): SearchResults = SearchResults.read(requestObject(mapOf("type" to "search", "query" to query)))
    suspend fun suggestions(query: String): List<String> =
        (request(mapOf("type" to "suggestions", "query" to query)) as? kotlinx.serialization.json.JsonArray)
            ?.mapNotNull { (it as? JsonPrimitive)?.content } ?: emptyList()
    suspend fun album(id: String): Album = Album.read(requestObject(mapOf("type" to "album", "id" to id)))
    suspend fun artist(id: String): Artist = Artist.read(requestObject(mapOf("type" to "artist", "id" to id)))
    suspend fun playlist(id: String): Playlist = Playlist.read(requestObject(mapOf("type" to "playlist", "id" to id)))
    suspend fun library(): Library = Library.read(requestObject(mapOf("type" to "library")))

    suspend fun refreshAccount(): Account? = Account.read(request(mapOf("type" to "account")) as? JsonObject).also { _account.value = it }

    suspend fun signIn(cookieHeader: String): Account? =
        Account.read(request(mapOf("type" to "sign_in", "cookie_header" to cookieHeader)) as? JsonObject).also { _account.value = it }

    suspend fun signOut() {
        request(mapOf("type" to "sign_out"))
        _account.value = null
    }

    suspend fun settings(): AudioSettings {
        val json = requestObject(mapOf("type" to "settings"))
        return AudioSettings(json.string("quality").ifEmpty { "best" }, json.string("equalizer").ifEmpty { "flat" })
    }

    suspend fun setQuality(quality: String) = request(mapOf("type" to "set_quality", "quality" to quality))
    suspend fun setEqualizer(preset: String) = request(mapOf("type" to "set_equalizer", "preset" to preset))

    /** Whether the release key signed `sha256` for `file` of `version`. */
    suspend fun verifyUpdate(version: String, file: String, sha256: String, signature: String): Boolean {
        val answer = request(mapOf("type" to "verify_update", "version" to version, "file" to file, "sha256" to sha256, "signature" to signature))
        return (answer as? JsonPrimitive)?.booleanOrNull == true
    }

    /** The sources that have lyrics for the playing track, and the one chosen (null for the best). */
    suspend fun lyricsChoices(): Pair<List<LyricsChoice>, String?> {
        val json = requestObject(mapOf("type" to "lyrics_choices"))
        val choices = json.objects("choices").map {
            val name = it.obj("attribution")?.optionalString("name")
            LyricsChoice(it.string("source"), name?.ifEmpty { null } ?: it.string("source"), it.string("sync"), it.optionalString("problem"))
        }
        return choices to json.optionalString("chosen")
    }

    /** Shows the playing track's lyrics from `provider` from now on; a new `lyrics` event follows. */
    fun chooseLyrics(provider: String) = send(mapOf("type" to "choose_lyrics", "provider" to provider))

    /** Asks for the playing track's lyrics again. */
    fun reloadLyrics() = send(mapOf("type" to "lyrics"))

    fun flush() {
        if (started) Core.nativeFlush()
    }

    private fun received(text: String) {
        val event = parseJSON(text) as? JsonObject ?: return
        when (event.string("type")) {
            "state" -> _state.value = PlayerState.read(event)
            "seeked" -> {
                val position = event.double("position")
                _state.update { it.copy(position = position, sampledAtMs = System.currentTimeMillis()) }
                _seeked.tryEmit(position)
            }
            "reply" -> {
                val answer = waiting[event.long("id")] ?: return
                if (event.bool("ok")) answer.complete(event["value"] ?: JsonNull)
                else answer.completeExceptionally(CoreError(event.optionalString("error") ?: "Something went wrong."))
            }
            "lyrics" -> _lyrics.value = Lyrics.read(event.string("video_id"), event.obj("result") ?: EmptyJSON)
            "toast" -> _toasts.tryEmit(event.string("message"))
            "track_ended" -> _ended.tryEmit(event.string("video_id"))
        }
    }
}
