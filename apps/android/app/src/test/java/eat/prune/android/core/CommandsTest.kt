package eat.prune.android.core

import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonObject
import org.junit.Assert.assertEquals
import org.junit.Test
import java.io.File

/**
 * What the app sends, compared with crates/prune-mobile/tests/fixtures/commands.json, which the
 * Rust side's `commands` test checks against `prune_core::Command` and `api::Envelope`.
 */
class CommandsTest {
    private val fixture = parseJSON(File(System.getProperty("prune.commands")!!).readText()) as JsonObject
    private val track = Track.read(fixture.obj("track")!!)
    private val player = fixture.obj("player")!!
    private val envelopes = fixture.obj("envelopes")!!

    @Test
    fun playerCommandsAreRusts() {
        val built: Map<String, JsonElement> = mapOf(
            "play" to PlayerCommand.play,
            "pause" to PlayerCommand.pause,
            "play_pause" to PlayerCommand.playPause,
            "stop" to PlayerCommand.stop,
            "next" to PlayerCommand.next,
            "previous" to PlayerCommand.previous,
            "seek" to PlayerCommand.seek(12.5),
            "set_volume" to PlayerCommand.setVolume(0.25),
            "toggle_shuffle" to PlayerCommand.toggleShuffle,
            "set_shuffle" to PlayerCommand.setShuffle(true),
            "cycle_repeat" to PlayerCommand.cycleRepeat,
            "set_repeat" to PlayerCommand.setRepeat(Repeat.One),
            "play_tracks" to PlayerCommand.playTracks(listOf(track), 0, QueueSource.album("MPREb_album")),
            "play_tracks_unsourced" to PlayerCommand.playTracks(listOf(track), 0),
            "play_radio" to PlayerCommand.playRadio(track),
            "enqueue" to PlayerCommand.enqueue(listOf(track)),
            "play_next" to PlayerCommand.playNext(listOf(track)),
            "jump_to" to PlayerCommand.jumpTo(3),
            "remove_from_queue" to PlayerCommand.removeFromQueue(2),
            "move_in_queue" to PlayerCommand.moveInQueue(1, 4),
            "clear_queue" to PlayerCommand.clearQueue,
            "set_like" to PlayerCommand.setLike(Like.Like),
            "toggle_like" to PlayerCommand.toggleLike,
            "toggle_dislike" to PlayerCommand.toggleDislike,
        )
        assertEquals(player.keys, built.keys)
        for ((name, json) in built) assertEquals(name, player[name], json)
    }

    @Test
    fun requestsAreRusts() {
        val commands: Map<String, Map<String, Any?>> = mapOf(
            "player" to mapOf("type" to "player", "command" to PlayerCommand.playPause),
            "home" to mapOf("type" to "home"),
            "home_more" to mapOf("type" to "home_more", "continuation" to "4qmFsgI"),
            "explore" to mapOf("type" to "explore"),
            "library" to mapOf("type" to "library"),
            "account" to mapOf("type" to "account"),
            "lyrics" to mapOf("type" to "lyrics"),
            "lyrics_choices" to mapOf("type" to "lyrics_choices"),
            "sign_out" to mapOf("type" to "sign_out"),
            "settings" to mapOf("type" to "settings"),
            "state" to mapOf("type" to "state"),
            "search" to mapOf("type" to "search", "query" to "plums"),
            "suggestions" to mapOf("type" to "suggestions", "query" to "plu"),
            "album" to mapOf("type" to "album", "id" to "MPREb_album"),
            "artist" to mapOf("type" to "artist", "id" to "UCartist"),
            "playlist" to mapOf("type" to "playlist", "id" to "PLlist"),
            "playlist_page" to mapOf("type" to "playlist_page", "id" to "PLlist"),
            "playlist_more" to mapOf("type" to "playlist_more", "continuation" to "4qmFsgI"),
            "mood" to mapOf("type" to "mood", "id" to "ggMPOg1uX1"),
            "choose_lyrics" to mapOf("type" to "choose_lyrics", "provider" to "lrclib"),
            "sign_in" to mapOf("type" to "sign_in", "cookie_header" to "SID=a; HSID=b"),
            "set_quality" to mapOf("type" to "set_quality", "quality" to "high"),
            "set_equalizer" to mapOf("type" to "set_equalizer", "preset" to "bass"),
            "foreground" to mapOf("type" to "foreground", "foreground" to true),
            "verify_update" to mapOf("type" to "verify_update", "version" to "0.1.42", "file" to "Prune.apk", "sha256" to "00ff", "signature" to "AA=="),
        )
        assertEquals(envelopes.keys, commands.keys)
        for ((name, command) in commands) assertEquals(name, envelopes[name], jsonOf(mapOf("id" to 7, "command" to command)))
    }

    @Test
    fun tracksGoBackAsTheyCame() {
        assertEquals(fixture["track"], track.raw)
        assertEquals("The Plums", track.artistLine)
        assertEquals(213.0, track.duration)
    }
}
