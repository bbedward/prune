package eat.prune.android.playback

import android.content.Context
import android.media.AudioAttributes
import android.media.AudioFocusRequest
import android.media.AudioManager
import android.os.Handler
import android.os.Looper
import eat.prune.android.core.CoreBridge
import eat.prune.android.core.PlayerCommand

/**
 * Audio focus for the core's playback: it pauses when another app takes the sound or a call
 * comes, resumes when a short interruption ends, and lowers the volume when asked to duck (Android
 * ducks by itself for most apps, and then doesn't say so).
 */
class AudioFocus(context: Context, private val core: CoreBridge) {
    private val manager = context.getSystemService(Context.AUDIO_SERVICE) as AudioManager
    private var held = false
    /** Paused for a short interruption, to play again when it ends. */
    private var resume = false
    /** The volume before ducking, to go back to. */
    private var ducked: Double? = null

    private val request = AudioFocusRequest.Builder(AudioManager.AUDIOFOCUS_GAIN)
        .setAudioAttributes(AudioAttributes.Builder().setUsage(AudioAttributes.USAGE_MEDIA).setContentType(AudioAttributes.CONTENT_TYPE_MUSIC).build())
        .setOnAudioFocusChangeListener(::changed, Handler(Looper.getMainLooper()))
        .build()

    /** Takes focus as playback starts; without it, playback pauses. */
    fun acquire() {
        resume = false
        if (held) return
        held = manager.requestAudioFocus(request) == AudioManager.AUDIOFOCUS_REQUEST_GRANTED
        if (!held) core.player(PlayerCommand.pause)
    }

    /** Playback paused or stopped: focus goes back, unless a short interruption paused it. */
    fun playbackStopped() {
        if (resume) return
        release()
    }

    fun release() {
        unduck()
        if (!held) return
        held = false
        manager.abandonAudioFocusRequest(request)
    }

    private fun changed(change: Int) {
        when (change) {
            AudioManager.AUDIOFOCUS_GAIN -> {
                unduck()
                if (resume) {
                    resume = false
                    core.player(PlayerCommand.play)
                }
            }
            AudioManager.AUDIOFOCUS_LOSS_TRANSIENT -> {
                if (!core.state.value.playing) return
                resume = true
                core.player(PlayerCommand.pause)
            }
            AudioManager.AUDIOFOCUS_LOSS_TRANSIENT_CAN_DUCK -> {
                if (ducked != null) return
                val volume = core.state.value.volume
                ducked = volume
                core.player(PlayerCommand.setVolume(volume * 0.3))
            }
            AudioManager.AUDIOFOCUS_LOSS -> {
                resume = false
                core.player(PlayerCommand.pause)
                release()
            }
        }
    }

    private fun unduck() {
        val volume = ducked ?: return
        ducked = null
        core.player(PlayerCommand.setVolume(volume))
    }
}
