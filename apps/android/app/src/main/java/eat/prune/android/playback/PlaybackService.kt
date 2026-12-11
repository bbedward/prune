package eat.prune.android.playback

import android.app.PendingIntent
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.media.AudioManager
import android.net.wifi.WifiManager
import android.os.Bundle
import android.os.PowerManager
import androidx.annotation.OptIn
import androidx.core.content.ContextCompat
import androidx.media3.common.util.UnstableApi
import androidx.media3.session.CommandButton
import androidx.media3.session.MediaSession
import androidx.media3.session.MediaSessionService
import androidx.media3.session.SessionCommand
import androidx.media3.session.SessionResult
import com.google.common.util.concurrent.Futures
import com.google.common.util.concurrent.ListenableFuture
import eat.prune.android.App
import eat.prune.android.MainActivity
import eat.prune.android.core.Like
import eat.prune.android.core.PlayerCommand
import eat.prune.android.core.PlayerState
import eat.prune.android.core.Status
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.launch

/**
 * Prune's media session: the notification with its art and buttons, the lock screen, Bluetooth and
 * headset buttons. It holds audio focus while the core plays (pausing for calls and other apps),
 * pauses when headphones come out, and keeps the CPU and Wi-Fi awake for the stream.
 */
@OptIn(UnstableApi::class)
class PlaybackService : MediaSessionService() {
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)
    private val core = App.core
    private lateinit var player: CorePlayer
    private lateinit var session: MediaSession
    private lateinit var focus: AudioFocus
    private var liked: Like? = null
    private var noisyRegistered = false
    private var wakeLock: PowerManager.WakeLock? = null
    private var wifiLock: WifiManager.WifiLock? = null

    private val noisy = object : BroadcastReceiver() {
        override fun onReceive(context: Context, intent: Intent) {
            if (intent.action == AudioManager.ACTION_AUDIO_BECOMING_NOISY) core.player(PlayerCommand.pause)
        }
    }

    override fun onCreate() {
        super.onCreate()
        player = CorePlayer(core, mainLooper)
        focus = AudioFocus(this, core)
        val open = PendingIntent.getActivity(
            this,
            0,
            Intent(this, MainActivity::class.java).addFlags(Intent.FLAG_ACTIVITY_SINGLE_TOP),
            PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT,
        )
        session = MediaSession.Builder(this, player)
            .setSessionActivity(open)
            .setCallback(Callback())
            .setMediaButtonPreferences(listOf(likeButton(Like.Indifferent)))
            .build()
        scope.launch { core.state.collect(::changed) }
    }

    private fun changed(state: PlayerState) {
        player.update(state)
        val playing = state.status == Status.Playing
        if (playing) focus.acquire() else focus.playbackStopped()
        hold(playing)
        val like = state.track?.like ?: Like.Indifferent
        if (like != liked) {
            liked = like
            session.setMediaButtonPreferences(listOf(likeButton(like)))
        }
    }

    /** The becoming-noisy receiver and the locks, while playing. */
    private fun hold(playing: Boolean) {
        if (playing == noisyRegistered) return
        noisyRegistered = playing
        if (playing) {
            ContextCompat.registerReceiver(this, noisy, IntentFilter(AudioManager.ACTION_AUDIO_BECOMING_NOISY), ContextCompat.RECEIVER_NOT_EXPORTED)
            wakeLock = (getSystemService(POWER_SERVICE) as PowerManager).newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "prune:playback").apply {
                setReferenceCounted(false)
                acquire(6 * 3600 * 1000L)
            }
            @Suppress("DEPRECATION")
            wifiLock = (applicationContext.getSystemService(WIFI_SERVICE) as WifiManager)
                .createWifiLock(WifiManager.WIFI_MODE_FULL_HIGH_PERF, "prune:playback").apply {
                    setReferenceCounted(false)
                    acquire()
                }
        } else {
            unregisterReceiver(noisy)
            wakeLock?.release()
            wakeLock = null
            wifiLock?.release()
            wifiLock = null
        }
    }

    private fun likeButton(like: Like): CommandButton {
        val on = like == Like.Like
        return CommandButton.Builder(if (on) CommandButton.ICON_THUMB_UP_FILLED else CommandButton.ICON_THUMB_UP_UNFILLED)
            .setDisplayName(if (on) "Remove like" else "Like")
            .setSessionCommand(SessionCommand(LIKE, Bundle.EMPTY))
            .build()
    }

    override fun onGetSession(controllerInfo: MediaSession.ControllerInfo): MediaSession = session

    override fun onTaskRemoved(rootIntent: Intent?) {
        if (core.state.value.status != Status.Playing) {
            pauseAllPlayersAndStopSelf()
        }
    }

    override fun onDestroy() {
        scope.cancel()
        hold(false)
        focus.release()
        session.release()
        player.release()
        super.onDestroy()
    }

    private inner class Callback : MediaSession.Callback {
        override fun onConnect(session: MediaSession, controller: MediaSession.ControllerInfo): MediaSession.ConnectionResult {
            val commands = MediaSession.ConnectionResult.DEFAULT_SESSION_COMMANDS.buildUpon().add(SessionCommand(LIKE, Bundle.EMPTY)).build()
            return MediaSession.ConnectionResult.AcceptedResultBuilder(session).setAvailableSessionCommands(commands).build()
        }

        override fun onCustomCommand(
            session: MediaSession,
            controller: MediaSession.ControllerInfo,
            customCommand: SessionCommand,
            args: Bundle,
        ): ListenableFuture<SessionResult> {
            if (customCommand.customAction == LIKE) core.player(PlayerCommand.toggleLike)
            return Futures.immediateFuture(SessionResult(SessionResult.RESULT_SUCCESS))
        }
    }

    private companion object {
        const val LIKE = "eat.prune.LIKE"
    }
}
