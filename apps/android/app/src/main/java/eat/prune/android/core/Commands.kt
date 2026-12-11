package eat.prune.android.core

import kotlinx.serialization.json.JsonElement

/**
 * `prune_core::Command` as JSON (crates/prune-core/src/player.rs): `{"type": "seek", "value": 12.5}`,
 * the variant's name in snake case with its content as `value`. CommandsTest pins them to the
 * JSON the Rust side makes.
 */
object PlayerCommand {
    private fun of(type: String, value: Any? = Unit): JsonElement =
        if (value == Unit) jsonOf(mapOf("type" to type)) else jsonOf(mapOf("type" to type, "value" to value))

    val play get() = of("play")
    val pause get() = of("pause")
    val playPause get() = of("play_pause")
    val stop get() = of("stop")
    val next get() = of("next")
    val previous get() = of("previous")
    val toggleShuffle get() = of("toggle_shuffle")
    val cycleRepeat get() = of("cycle_repeat")
    val clearQueue get() = of("clear_queue")
    val toggleLike get() = of("toggle_like")
    val toggleDislike get() = of("toggle_dislike")

    fun seek(seconds: Double) = of("seek", seconds)
    fun setVolume(volume: Double) = of("set_volume", volume)
    fun setShuffle(on: Boolean) = of("set_shuffle", on)
    fun setRepeat(repeat: Repeat) = of("set_repeat", repeat.name)
    fun setLike(like: Like) = of("set_like", like.name)
    fun jumpTo(index: Int) = of("jump_to", index)
    fun removeFromQueue(index: Int) = of("remove_from_queue", index)
    fun moveInQueue(from: Int, to: Int) = of("move_in_queue", mapOf("from" to from, "to" to to))

    fun playTracks(tracks: List<Track>, start: Int, source: QueueSource = QueueSource.None) =
        of("play_tracks", mapOf("tracks" to tracks.map { it.raw }, "start" to start, "source" to source.json))

    fun playRadio(track: Track) = of("play_radio", track.raw)
    fun enqueue(tracks: List<Track>) = of("enqueue", tracks.map { it.raw })
    fun playNext(tracks: List<Track>) = of("play_next", tracks.map { it.raw })
}
