package eat.prune.android.ui

import android.annotation.SuppressLint
import android.content.Intent
import android.webkit.CookieManager
import android.webkit.WebResourceRequest
import android.webkit.WebView
import android.webkit.WebViewClient
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.KeyboardArrowRight
import androidx.compose.material.icons.rounded.Check
import androidx.compose.material.icons.rounded.Person
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Icon
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.SegmentedButton
import androidx.compose.material3.SegmentedButtonDefaults
import androidx.compose.material3.SingleChoiceSegmentedButtonRow
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import androidx.compose.ui.viewinterop.AndroidView
import androidx.core.net.toUri
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import eat.prune.android.App
import eat.prune.android.R
import eat.prune.android.core.AppUpdater
import eat.prune.android.core.Version
import kotlinx.coroutines.launch

private val qualities = listOf("best" to "Best", "high" to "High", "low" to "Low")

private val presets = listOf(
    "flat" to "Off",
    "bass" to "Bass boost",
    "treble" to "Treble",
    "vocal" to "Vocal",
    "rock" to "Rock",
    "pop" to "Pop",
    "electronic" to "Electronic",
    "jazz" to "Jazz",
    "classical" to "Classical",
)

@Composable
private fun Group(title: String, content: @Composable () -> Unit) {
    Text(title, style = MaterialTheme.typography.labelLarge, color = Palette.muted, modifier = Modifier.padding(start = Space.l, top = Space.xl, bottom = Space.s))
    Column(Modifier.padding(horizontal = Space.l).clip(RoundedCornerShape(12.dp)).background(Palette.raised).fillMaxWidth()) { content() }
}

@Composable
private fun SettingRow(title: String, detail: String? = null, onClick: (() -> Unit)? = null, trailing: @Composable () -> Unit = {}) {
    Row(
        Modifier.fillMaxWidth().let { if (onClick != null) it.clickable(onClick = onClick) else it }.padding(horizontal = Space.l, vertical = Space.m),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Column(Modifier.weight(1f)) {
            Text(title, style = MaterialTheme.typography.bodyLarge)
            if (detail != null) Text(detail, color = Palette.muted, style = MaterialTheme.typography.bodyMedium)
        }
        trailing()
    }
}

@Composable
fun SettingsScreen() {
    val nav = LocalNavigator.current
    val core = App.core
    val scope = rememberCoroutineScope()
    val account by core.account.collectAsStateWithLifecycle()
    var quality by remember { mutableStateOf<String?>(null) }
    var equalizer by remember { mutableStateOf<String?>(null) }
    LaunchedEffect(Unit) {
        runCatching { core.settings() }.onSuccess {
            quality = it.quality
            equalizer = it.equalizer
        }
        runCatching { core.refreshAccount() }
    }
    Column(Modifier.fillMaxSize()) {
        TopBar("Settings", onBack = { nav.back() })
        Column(Modifier.fillMaxSize().verticalScroll(rememberScrollState()).padding(bottom = Space.xxl)) {
            Group("YouTube Music") {
                val signedIn = account
                if (signedIn == null) {
                    SettingRow("Sign in", "Your library, likes and history", onClick = { nav.go(Screen.SignIn) }) {
                        Icon(Icons.AutoMirrored.Rounded.KeyboardArrowRight, null, tint = Palette.muted)
                    }
                } else {
                    Row(Modifier.fillMaxWidth().padding(Space.l), verticalAlignment = Alignment.CenterVertically) {
                        Artwork(signedIn.avatarUrl, Modifier.size(44.dp), CircleShape, Icons.Rounded.Person)
                        Column(Modifier.weight(1f).padding(horizontal = Space.m)) {
                            Text(signedIn.name, style = MaterialTheme.typography.bodyLarge, fontWeight = FontWeight.SemiBold)
                            signedIn.handle?.let { Text(it, color = Palette.muted, style = MaterialTheme.typography.bodyMedium) }
                        }
                        OutlinedButton(onClick = { scope.launch { runCatching { core.signOut() } } }) { Text("Sign out") }
                    }
                }
            }
            Group("Audio quality") {
                Box(Modifier.padding(Space.m)) {
                    SingleChoiceSegmentedButtonRow(Modifier.fillMaxWidth()) {
                        qualities.forEachIndexed { index, (value, label) ->
                            SegmentedButton(
                                selected = quality == value,
                                onClick = {
                                    quality = value
                                    scope.launch { runCatching { core.setQuality(value) } }
                                },
                                shape = SegmentedButtonDefaults.itemShape(index, qualities.size),
                                colors = SegmentedButtonDefaults.colors(
                                    activeContainerColor = Palette.foreground,
                                    activeContentColor = Palette.background,
                                    inactiveContainerColor = Palette.raised,
                                ),
                            ) { Text(label) }
                        }
                    }
                }
            }
            Group("Equalizer") {
                presets.forEach { (value, label) ->
                    SettingRow(label, onClick = {
                        equalizer = value
                        scope.launch { runCatching { core.setEqualizer(value) } }
                    }) {
                        if (equalizer == value) Icon(Icons.Rounded.Check, null)
                    }
                }
            }
            Group("Prune") {
                UpdateRow()
                SettingRow("About", onClick = { nav.go(Screen.About) }) { Icon(Icons.AutoMirrored.Rounded.KeyboardArrowRight, null, tint = Palette.muted) }
            }
        }
    }
}

@Composable
private fun UpdateRow() {
    val updater = App.updater
    val state by updater.state.collectAsStateWithLifecycle()
    val detail = when (val s = state) {
        AppUpdater.State.Idle -> null
        AppUpdater.State.Checking -> "Looking for a new version…"
        AppUpdater.State.UpToDate -> "Prune is up to date."
        is AppUpdater.State.Available -> "${Version.label(s.release.version)} is out."
        is AppUpdater.State.Downloading -> "Downloading ${Version.label(s.release.version)}…"
        is AppUpdater.State.Installing -> "Installing ${Version.label(s.release.version)}…"
        is AppUpdater.State.Failed -> s.message
    }
    SettingRow("Version ${Version.label(updater.current)}", detail) {
        when (val s = state) {
            is AppUpdater.State.Available -> Button(
                onClick = { updater.install() },
                colors = ButtonDefaults.buttonColors(containerColor = Palette.foreground, contentColor = Palette.background),
            ) { Text("Update") }
            is AppUpdater.State.Downloading -> LinearProgressIndicator(progress = { s.fraction.toFloat() }, color = Palette.foreground, modifier = Modifier.width(72.dp))
            AppUpdater.State.Checking, is AppUpdater.State.Installing -> CircularProgressIndicator(color = Palette.muted, strokeWidth = 2.dp, modifier = Modifier.size(20.dp))
            is AppUpdater.State.Failed -> OutlinedButton(onClick = { updater.retry() }) { Text("Retry") }
            else -> OutlinedButton(onClick = { updater.check(asked = true) }) { Text("Check") }
        }
    }
}

@Composable
fun AboutScreen() {
    val nav = LocalNavigator.current
    val context = LocalContext.current
    val open = { url: String -> context.startActivity(Intent(Intent.ACTION_VIEW, url.toUri())) }
    Column(Modifier.fillMaxSize()) {
        TopBar("About", onBack = { nav.back() })
        Column(
            Modifier.fillMaxSize().verticalScroll(rememberScrollState()).padding(Space.xl),
            horizontalAlignment = Alignment.CenterHorizontally,
            verticalArrangement = Arrangement.spacedBy(Space.m),
        ) {
            Box(
                Modifier.size(96.dp).clip(RoundedCornerShape(24.dp)).background(Palette.background).border(1.dp, Palette.line, RoundedCornerShape(24.dp)),
                contentAlignment = Alignment.Center,
            ) {
                Image(painterResource(R.drawable.ic_launcher_mark), null, modifier = Modifier.size(120.dp))
            }
            Text("Prune", style = MaterialTheme.typography.headlineMedium)
            Text(Version.label(App.updater.current), color = Palette.muted)
            Text(
                "YouTube Music as a real app. A native player for Android, macOS, Windows and Linux, rewritten from Pear Desktop. " +
                    "It plays the audio itself and sends no telemetry.",
                textAlign = TextAlign.Center,
                color = Palette.muted,
            )
            Text(
                "Prune is unofficial and not affiliated with YouTube or Google. It is free software under the MIT license.",
                textAlign = TextAlign.Center,
                color = Palette.faint,
                style = MaterialTheme.typography.bodySmall,
            )
            Spacer(Modifier.height(Space.s))
            OutlinedButton(onClick = { open("https://prune.eat") }, modifier = Modifier.fillMaxWidth()) { Text("prune.eat") }
            OutlinedButton(onClick = { open("https://github.com/bbedward/prune") }, modifier = Modifier.fillMaxWidth()) { Text("Source code on GitHub") }
            OutlinedButton(onClick = { open("https://github.com/bbedward/prune/issues") }, modifier = Modifier.fillMaxWidth()) { Text("Report a problem") }
            OutlinedButton(onClick = { open("https://github.com/pear-devs/pear-desktop") }, modifier = Modifier.fillMaxWidth()) { Text("Pear Desktop, which Prune rewrites") }
        }
    }
}

private const val SIGN_IN = "https://accounts.google.com/ServiceLogin?continue=https://music.youtube.com"

/**
 * Google's sign-in page in a web view. When it lands on music.youtube.com, its cookies go to the
 * core, which keeps them, and the web view's are cleared.
 */
@SuppressLint("SetJavaScriptEnabled")
@Composable
fun SignInScreen() {
    val nav = LocalNavigator.current
    val scope = rememberCoroutineScope()
    var busy by remember { mutableStateOf(false) }
    var failed by remember { mutableStateOf<String?>(null) }
    Column(Modifier.fillMaxSize()) {
        TopBar("Sign in", onBack = { nav.back() })
        failed?.let { Text(it, color = Palette.danger, modifier = Modifier.padding(horizontal = Space.l, vertical = Space.s)) }
        Box(Modifier.fillMaxSize()) {
            AndroidView(
                factory = { context ->
                    val cookies = CookieManager.getInstance()
                    cookies.removeAllCookies(null)
                    WebView(context).apply {
                        settings.javaScriptEnabled = true
                        settings.domStorageEnabled = true
                        // Google turns away sign-ins from embedded web views it recognises.
                        settings.userAgentString = settings.userAgentString.replace("; wv", "")
                        cookies.setAcceptThirdPartyCookies(this, true)
                        webViewClient = object : WebViewClient() {
                            override fun shouldOverrideUrlLoading(view: WebView, request: WebResourceRequest) = false

                            override fun onPageFinished(view: WebView, url: String) {
                                if (busy || url.toUri().host != "music.youtube.com") return
                                val header = cookies.getCookie("https://music.youtube.com") ?: return
                                busy = true
                                scope.launch {
                                    val result = runCatching { App.core.signIn(header) }
                                    cookies.removeAllCookies(null)
                                    cookies.flush()
                                    view.clearCache(true)
                                    busy = false
                                    result.fold(
                                        onSuccess = { nav.back() },
                                        onFailure = { failed = it.message ?: "Signing in didn’t work." },
                                    )
                                }
                            }
                        }
                        loadUrl(SIGN_IN)
                    }
                },
                onRelease = { it.destroy() },
                modifier = Modifier.fillMaxSize(),
            )
            if (busy) {
                Box(Modifier.fillMaxSize().background(Palette.background.copy(alpha = 0.8f)), contentAlignment = Alignment.Center) {
                    CircularProgressIndicator(color = Palette.foreground)
                }
            }
        }
    }
}
