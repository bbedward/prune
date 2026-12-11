package eat.prune.android.core

import android.annotation.SuppressLint
import android.app.PendingIntent
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.pm.PackageInfo
import android.content.pm.PackageInstaller
import android.content.pm.PackageManager
import android.os.Build
import android.os.SystemClock
import android.provider.Settings
import androidx.core.net.toUri
import eat.prune.android.App
import eat.prune.android.BuildConfig
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import java.io.File
import java.net.HttpURLConnection
import java.net.URL
import java.security.MessageDigest

/**
 * Finds out about new releases and replaces this copy with one, as the desktop's updater does: it
 * reads the latest release's latest.json, downloads Prune.apk, checks its SHA-256 against the
 * manifest and the manifest's signature with the release key (crates/prune-update), checks that
 * it is this app signed with this app's key, and hands it to Android's installer, which asks the user.
 */
class AppUpdater(private val context: Context, private val core: CoreBridge) {
    sealed interface State {
        data object Idle : State
        /** The user asked and the answer isn't here yet. */
        data object Checking : State
        data object UpToDate : State
        data class Available(val release: Release) : State
        data class Downloading(val release: Release, val fraction: Double) : State
        /** With Android's installer, which asks the user before it replaces this copy. */
        data class Installing(val release: Release) : State
        data class Failed(val message: String) : State
    }

    /** The APK's entry of a release's latest.json. */
    data class Release(val version: String, val sha256: String, val signature: String)

    private val _state = MutableStateFlow<State>(State.Idle)
    val state: StateFlow<State> = _state.asStateFlow()
    val current: String = BuildConfig.VERSION_NAME
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main)
    private var lastCheck: Long? = null

    /** Looks for a new release now and every few hours. */
    fun start() {
        shared = this
        scope.launch {
            while (true) {
                check()
                delay(CHECK_EVERY)
            }
        }
    }

    /** Looks again if the timer missed its turn while the app was away. */
    fun checkIfDue() {
        val last = lastCheck ?: return
        if (SystemClock.elapsedRealtime() - last < CHECK_EVERY) return
        check()
    }

    /** `asked` is for when the user wants to know: finding nothing new is then said too. */
    fun check(asked: Boolean = false) {
        val now = _state.value
        if (now is State.Checking || now is State.Downloading || now is State.Installing) return
        if (asked) _state.value = State.Checking
        lastCheck = SystemClock.elapsedRealtime()
        scope.launch {
            val release = withContext(Dispatchers.IO) { runCatching { latest() } }
            release.fold(
                onSuccess = { found(it, asked) },
                onFailure = { if (asked) _state.value = State.Failed("GitHub couldn’t be reached.") else if (_state.value == State.Checking) _state.value = State.Idle },
            )
        }
    }

    /** The newest release's APK, or null when it has none. */
    private fun latest(): Release? {
        val connection = URL(MANIFEST).openConnection() as HttpURLConnection
        connection.instanceFollowRedirects = true
        connection.useCaches = false
        connection.connectTimeout = 15_000
        connection.readTimeout = 15_000
        try {
            // No release yet: nothing new.
            if (connection.responseCode == 404) return null
            if (connection.responseCode != 200) throw CoreError("latest.json: ${connection.responseCode}")
            val manifest = parseJSON(connection.inputStream.bufferedReader().readText()) as? JSON ?: throw CoreError("latest.json can’t be read.")
            val asset = manifest.obj("assets")?.obj(ASSET) ?: return null
            return Release(manifest.string("version"), asset.string("sha256").lowercase(), asset.string("signature"))
        } finally {
            connection.disconnect()
        }
    }

    private fun found(release: Release?, asked: Boolean) {
        when {
            release != null && Version.isOlder(current, release.version) -> _state.value = State.Available(release)
            asked -> {
                _state.value = State.UpToDate
                scope.launch {
                    delay(4000)
                    if (_state.value == State.UpToDate) _state.value = State.Idle
                }
            }
            _state.value == State.Checking -> _state.value = State.Idle
        }
    }

    /** Why this copy can't replace itself, if it can't. */
    val obstacle: String?
        get() = if (BuildConfig.DEBUG) "This copy is a development build, so it can’t update itself." else null

    /**
     * Downloads and installs the update. Without leave to install, the system's page for it opens
     * first; the user comes back and taps Update again.
     */
    fun install() {
        val release = (_state.value as? State.Available)?.release ?: return
        obstacle?.let {
            _state.value = State.Failed(it)
            return
        }
        if (!context.packageManager.canRequestPackageInstalls()) return allowInstalling()
        _state.value = State.Downloading(release, 0.0)
        scope.launch {
            val result = runCatching {
                val apk = withContext(Dispatchers.IO) { download(release) }
                if (!core.verifyUpdate(release.version, ASSET, release.sha256, release.signature)) {
                    throw CoreError("The download isn’t signed with Prune’s release key, so it wasn’t installed.")
                }
                withContext(Dispatchers.IO) { verifyPackage(apk) }
                apk
            }
            result.fold(
                onSuccess = { hand(it, release) },
                onFailure = { _state.value = State.Failed(it.message ?: "The new version couldn’t be downloaded.") },
            )
        }
    }

    /** Opens the system's page that lets this app install apps. */
    private fun allowInstalling() {
        val intent = Intent(Settings.ACTION_MANAGE_UNKNOWN_APP_SOURCES, "package:${context.packageName}".toUri())
        val from = App.activity ?: context
        if (from === context) intent.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
        from.startActivity(intent)
    }

    /** Looks again, after a failure. */
    fun retry() {
        _state.value = State.Idle
        check(asked = true)
    }

    private fun download(release: Release): File {
        val connection = URL("$RELEASES/download/v${release.version}/$ASSET").openConnection() as HttpURLConnection
        connection.instanceFollowRedirects = true
        val status = connection.responseCode
        if (status != 200) throw CoreError("The new version couldn’t be downloaded ($status).")
        val folder = File(context.cacheDir, "updates").apply {
            deleteRecursively()
            mkdirs()
        }
        val apk = File(folder, ASSET)
        val size = connection.contentLengthLong
        val digest = MessageDigest.getInstance("SHA-256")
        var received = 0L
        var shown = 0.0
        connection.inputStream.use { input ->
            apk.outputStream().use { output ->
                val buffer = ByteArray(64 * 1024)
                while (true) {
                    val read = input.read(buffer)
                    if (read < 0) break
                    output.write(buffer, 0, read)
                    digest.update(buffer, 0, read)
                    received += read
                    val fraction = if (size > 0) received.toDouble() / size else 0.0
                    if (fraction - shown < 0.01) continue
                    shown = fraction
                    _state.value = State.Downloading(release, fraction)
                }
            }
        }
        val sha256 = digest.digest().joinToString("") { "%02x".format(it) }
        if (sha256 != release.sha256) throw CoreError("The download doesn’t match the release’s checksum, so it wasn’t installed.")
        return apk
    }

    /** The download has to be this app, newer, and signed with the key this copy was. */
    private fun verifyPackage(apk: File) {
        val manager = context.packageManager
        val flags = PackageManager.GET_SIGNING_CERTIFICATES
        val downloaded = manager.getPackageArchiveInfo(apk.path, flags)
        val running = manager.getPackageInfo(context.packageName, flags)
        if (downloaded == null || downloaded.packageName != running.packageName) throw CoreError("The download isn’t a copy of Prune.")
        if (signers(downloaded) != signers(running)) throw CoreError("The download isn’t signed by Prune’s developer, so it wasn’t installed.")
        if (downloaded.longVersionCode <= running.longVersionCode) throw CoreError("The download is no newer than this copy.")
    }

    private fun signers(info: PackageInfo): Set<String> = info.signingInfo?.apkContentsSigners?.map { it.toCharsString() }?.toSet() ?: emptySet()

    /** Gives the APK to Android's installer, which asks the user and then replaces this app. */
    private fun hand(apk: File, release: Release) {
        _state.value = State.Installing(release)
        scope.launch(Dispatchers.IO) {
            val result = runCatching {
                val installer = context.packageManager.packageInstaller
                val params = PackageInstaller.SessionParams(PackageInstaller.SessionParams.MODE_FULL_INSTALL)
                params.setAppPackageName(context.packageName)
                val id = installer.createSession(params)
                installer.openSession(id).use { session ->
                    apk.inputStream().use { input ->
                        session.openWrite(ASSET, 0, apk.length()).use { output ->
                            input.copyTo(output)
                            session.fsync(output)
                        }
                    }
                    val told = Intent(context, UpdateReceiver::class.java).setPackage(context.packageName)
                    val flags = PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_MUTABLE
                    session.commit(PendingIntent.getBroadcast(context, id, told, flags).intentSender)
                }
            }
            result.exceptionOrNull()?.let { error ->
                _state.value = State.Failed("The new version couldn’t be installed: ${error.message}")
            }
        }
    }

    /** What Android's installer said. */
    internal fun installerSaid(status: Int, message: String?, confirm: Intent?) {
        val release = (_state.value as? State.Installing)?.release ?: return
        when (status) {
            PackageInstaller.STATUS_PENDING_USER_ACTION -> confirm?.let {
                val from = App.activity ?: context
                if (from === context) it.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
                from.startActivity(it)
            }
            PackageInstaller.STATUS_SUCCESS -> Unit
            // The user said no; the update is still on offer.
            PackageInstaller.STATUS_FAILURE_ABORTED -> _state.value = State.Available(release)
            else -> _state.value = State.Failed(message?.let { "The new version couldn’t be installed: $it" } ?: "The new version couldn’t be installed.")
        }
    }

    companion object {
        private const val RELEASES = "https://github.com/bbedward/prune/releases"
        private const val MANIFEST = "$RELEASES/latest/download/latest.json"
        /** The app's file in every release. Never rename it: installed copies look for it. */
        const val ASSET = "Prune.apk"
        private const val CHECK_EVERY = 6 * 3600 * 1000L

        /** The updater of the running app, for the installer's answer. It holds the application's context only. */
        @SuppressLint("StaticFieldLeak")
        var shared: AppUpdater? = null
    }
}

/** Takes the installer's answers to `AppUpdater`. */
class UpdateReceiver : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) {
        val status = intent.getIntExtra(PackageInstaller.EXTRA_STATUS, PackageInstaller.STATUS_FAILURE)
        val message = intent.getStringExtra(PackageInstaller.EXTRA_STATUS_MESSAGE)
        val confirm = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            intent.getParcelableExtra(Intent.EXTRA_INTENT, Intent::class.java)
        } else {
            @Suppress("DEPRECATION")
            intent.getParcelableExtra(Intent.EXTRA_INTENT)
        }
        AppUpdater.shared?.installerSaid(status, message, confirm)
    }
}

object Version {
    /** How a version is shown: `v0.1.188`. */
    fun label(version: String) = "v$version"

    /** Whether `version` comes before `other`, comparing their numbers from the left. */
    fun isOlder(version: String, other: String?): Boolean {
        if (other == null || version.isEmpty() || other.isEmpty()) return false
        val numbers = { text: String -> text.split('.').map { it.toIntOrNull() ?: 0 } }
        val ours = numbers(version)
        val theirs = numbers(other)
        for (index in 0 until maxOf(ours.size, theirs.size)) {
            val left = ours.getOrElse(index) { 0 }
            val right = theirs.getOrElse(index) { 0 }
            if (left != right) return left < right
        }
        return false
    }
}
