package eat.prune.android.playback

import android.net.Uri
import android.os.Looper
import androidx.annotation.OptIn
import androidx.media3.common.AudioAttributes
import androidx.media3.common.C
import androidx.media3.common.MediaItem
import androidx.media3.common.MediaMetadata
import androidx.media3.common.PlaybackParameters
import androidx.media3.common.Player
import androidx.media3.common.SimpleBasePlayer
import androidx.media3.common.util.UnstableApi
import com.google.common.util.concurrent.Futures
import com.google.common.util.concurrent.ListenableFuture
import eat.prune.android.core.CoreBridge
import eat.prune.android.core.PlayerCommand
import eat.prune.android.core.PlayerState
import eat.prune.android.core.Repeat
import eat.prune.android.core.Status
import eat.prune.android.core.Track
import eat.prune.android.core.art

/**
 * The media session's player: the core's player seen through Media3. It mirrors the core's
 * `state` and forwards what the notification, the lock screen and headsets ask for. The audio
 * itself plays in the core.
 */
@OptIn(UnstableApi::class)
class CorePlayer(private val core: CoreBridge, looper: Looper) : SimpleBasePlayer(looper) {
    private var current: PlayerState = core.state.value
    /** The queue as Media3 items, made again only when the queue or the art changes. */
    private var items: List<MediaItemData> = emptyList()
    private var itemsOf: Pair<List<Track>, String?>? = null

    /** Called on the main thread with each new state of the core. */
    fun update(state: PlayerState) {
        current = state
        invalidateState()
    }

    private val commands = Player.Commands.Builder().addAll(
        Player.COMMAND_PLAY_PAUSE,
        Player.COMMAND_STOP,
        Player.COMMAND_SEEK_IN_CURRENT_MEDIA_ITEM,
        Player.COMMAND_SEEK_TO_DEFAULT_POSITION,
        Player.COMMAND_SEEK_TO_NEXT,
        Player.COMMAND_SEEK_TO_NEXT_MEDIA_ITEM,
        Player.COMMAND_SEEK_TO_PREVIOUS,
        Player.COMMAND_SEEK_TO_PREVIOUS_MEDIA_ITEM,
        Player.COMMAND_SEEK_TO_MEDIA_ITEM,
        Player.COMMAND_SET_SHUFFLE_MODE,
        Player.COMMAND_SET_REPEAT_MODE,
        Player.COMMAND_GET_CURRENT_MEDIA_ITEM,
        Player.COMMAND_GET_TIMELINE,
        Player.COMMAND_GET_METADATA,
        Player.COMMAND_GET_AUDIO_ATTRIBUTES,
        Player.COMMAND_RELEASE,
    ).build()

    override fun getState(): State {
        val s = current
        val playlist = playlist(s)
        val index = (s.queueIndex ?: 0).coerceIn(0, (playlist.size - 1).coerceAtLeast(0))
        val playbackState = when {
            playlist.isEmpty() -> Player.STATE_IDLE
            s.buffering -> Player.STATE_BUFFERING
            s.status == Status.Stopped -> Player.STATE_ENDED
            else -> Player.STATE_READY
        }
        val rate = if (s.rate > 0) s.rate.toFloat() else 1f
        val position = (s.positionAt() * 1000).toLong()
        val builder = State.Builder()
            .setAvailableCommands(commands)
            .setPlaylist(playlist)
            .setPlaybackState(playbackState)
            .setPlayWhenReady(s.status == Status.Playing, Player.PLAY_WHEN_READY_CHANGE_REASON_USER_REQUEST)
            .setShuffleModeEnabled(s.shuffle)
            .setRepeatMode(
                when (s.repeat) {
                    Repeat.None -> Player.REPEAT_MODE_OFF
                    Repeat.All -> Player.REPEAT_MODE_ALL
                    Repeat.One -> Player.REPEAT_MODE_ONE
                },
            )
            .setAudioAttributes(AudioAttributes.Builder().setUsage(C.USAGE_MEDIA).setContentType(C.AUDIO_CONTENT_TYPE_MUSIC).build())
            .setPlaybackParameters(PlaybackParameters(rate))
            .setIsLoading(s.buffering)
        if (playlist.isNotEmpty()) {
            builder.setCurrentMediaItemIndex(index)
            val moving = s.status == Status.Playing && s.rate > 0
            builder.setContentPositionMs(
                if (moving) PositionSupplier.getExtrapolating(position, s.rate.toFloat()) else PositionSupplier.getConstant(position),
            )
        }
        return builder.build()
    }

    private fun playlist(s: PlayerState): List<MediaItemData> {
        val queue = s.queue.ifEmpty { listOfNotNull(s.track) }
        val key = queue to s.artUrl
        if (itemsOf == key) return items
        val playingIndex = if (s.queue.isEmpty()) 0 else s.queueIndex
        items = queue.mapIndexed { index, track ->
            val art = if (index == playingIndex) s.artUrl ?: track.thumbnails.art(544) else track.thumbnails.art(544)
            val metadata = MediaMetadata.Builder()
                .setTitle(track.title)
                .setArtist(track.artistLine)
                .setAlbumTitle(track.albumName)
                .setArtworkUri(art?.let(Uri::parse))
                .setIsPlayable(true)
                .setIsBrowsable(false)
                .build()
            val item = MediaItem.Builder().setMediaId(track.id).setMediaMetadata(metadata).build()
            val duration = (if (index == playingIndex) s.duration else null) ?: track.duration
            MediaItemData.Builder("$index:${track.id}")
                .setMediaItem(item)
                .setDurationUs(duration?.let { (it * 1_000_000).toLong() } ?: C.TIME_UNSET)
                .setIsSeekable(true)
                .build()
        }
        itemsOf = key
        return items
    }

    override fun handleSetPlayWhenReady(playWhenReady: Boolean): ListenableFuture<*> {
        core.player(if (playWhenReady) PlayerCommand.play else PlayerCommand.pause)
        current = current.copy(
            status = if (playWhenReady) Status.Playing else Status.Paused,
            position = current.positionAt(),
            sampledAtMs = System.currentTimeMillis(),
            rate = if (playWhenReady) current.rate.takeIf { it > 0 } ?: 1.0 else 0.0,
        )
        return Futures.immediateVoidFuture()
    }

    override fun handleSeek(mediaItemIndex: Int, positionMs: Long, seekCommand: Int): ListenableFuture<*> {
        val seconds = if (positionMs == C.TIME_UNSET) 0.0 else positionMs / 1000.0
        when (seekCommand) {
            Player.COMMAND_SEEK_TO_NEXT, Player.COMMAND_SEEK_TO_NEXT_MEDIA_ITEM -> core.player(PlayerCommand.next)
            Player.COMMAND_SEEK_TO_PREVIOUS, Player.COMMAND_SEEK_TO_PREVIOUS_MEDIA_ITEM -> core.player(PlayerCommand.previous)
            Player.COMMAND_SEEK_TO_MEDIA_ITEM -> {
                if (mediaItemIndex != current.queueIndex && current.queue.isNotEmpty()) core.player(PlayerCommand.jumpTo(mediaItemIndex))
                else core.player(PlayerCommand.seek(seconds))
            }
            else -> {
                core.player(PlayerCommand.seek(seconds))
                current = current.copy(position = seconds, sampledAtMs = System.currentTimeMillis())
            }
        }
        return Futures.immediateVoidFuture()
    }

    override fun handleSetShuffleModeEnabled(shuffleModeEnabled: Boolean): ListenableFuture<*> {
        core.player(PlayerCommand.setShuffle(shuffleModeEnabled))
        current = current.copy(shuffle = shuffleModeEnabled)
        return Futures.immediateVoidFuture()
    }

    override fun handleSetRepeatMode(repeatMode: Int): ListenableFuture<*> {
        val repeat = when (repeatMode) {
            Player.REPEAT_MODE_ALL -> Repeat.All
            Player.REPEAT_MODE_ONE -> Repeat.One
            else -> Repeat.None
        }
        core.player(PlayerCommand.setRepeat(repeat))
        current = current.copy(repeat = repeat)
        return Futures.immediateVoidFuture()
    }

    override fun handleStop(): ListenableFuture<*> {
        core.player(PlayerCommand.pause)
        return Futures.immediateVoidFuture()
    }

    override fun handleRelease(): ListenableFuture<*> = Futures.immediateVoidFuture()
}
