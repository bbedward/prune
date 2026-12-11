package eat.prune.android

import android.annotation.SuppressLint
import android.app.Activity
import android.app.Application
import android.content.Context
import android.os.Bundle
import androidx.lifecycle.DefaultLifecycleObserver
import androidx.lifecycle.LifecycleOwner
import androidx.lifecycle.ProcessLifecycleOwner
import eat.prune.android.core.AppUpdater
import eat.prune.android.core.CoreBridge
import java.lang.ref.WeakReference

/** The app's process: the core, started once for the screen or the playback service, and the updater. */
class App : Application() {
    override fun onCreate() {
        super.onCreate()
        context = this
        core.start(this)
        updater = AppUpdater(this, core).also { it.start() }
        registerActivityLifecycleCallbacks(object : ActivityLifecycleCallbacks {
            override fun onActivityResumed(activity: Activity) {
                current = WeakReference(activity)
            }

            override fun onActivityDestroyed(activity: Activity) {
                if (current.get() === activity) current = WeakReference(null)
            }

            override fun onActivityCreated(activity: Activity, savedInstanceState: Bundle?) = Unit
            override fun onActivityStarted(activity: Activity) = Unit
            override fun onActivityPaused(activity: Activity) = Unit
            override fun onActivityStopped(activity: Activity) = Unit
            override fun onActivitySaveInstanceState(activity: Activity, outState: Bundle) = Unit
        })
        ProcessLifecycleOwner.get().lifecycle.addObserver(object : DefaultLifecycleObserver {
            override fun onStart(owner: LifecycleOwner) {
                core.send(mapOf("type" to "foreground", "foreground" to true))
                updater.checkIfDue()
            }

            override fun onStop(owner: LifecycleOwner) {
                core.send(mapOf("type" to "foreground", "foreground" to false))
                core.flush()
            }
        })
    }

    companion object {
        /** The application's context, which lives as long as the process. */
        @SuppressLint("StaticFieldLeak")
        lateinit var context: Context
            private set

        val core = CoreBridge()

        lateinit var updater: AppUpdater
            private set

        private var current = WeakReference<Activity>(null)

        /** The activity on screen, for the installer and the system's questions. */
        val activity: Activity? get() = current.get()
    }
}
