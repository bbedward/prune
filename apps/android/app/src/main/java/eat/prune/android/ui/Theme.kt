package eat.prune.android.ui

import android.content.Context
import androidx.compose.animation.animateColorAsState
import androidx.compose.animation.core.tween
import androidx.compose.material3.LocalContentColor
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Typography
import androidx.compose.material3.darkColorScheme
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.getValue
import androidx.compose.runtime.produceState
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import coil3.imageLoader
import coil3.request.ImageRequest
import coil3.request.SuccessResult
import coil3.request.allowHardware
import coil3.toBitmap
import eat.prune.android.App
import eat.prune.android.core.art
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import kotlin.math.abs
import kotlin.math.cbrt
import kotlin.math.pow

/**
 * Prune's colours, the desktop's: a near-black and near-white tinted towards plum
 * (oklch(0.16 0.006 300) and oklch(0.96 0.004 300)), greys between, and the plum accent
 * oklch(0.68 0.16 318). While a song plays the accent takes its cover's colour, as the desktop's
 * "Album colour theme" does: read it from [LocalAccent].
 */
object Palette {
    val background = Color(0xFF0E0D0F)
    val raised = Color(0xFF18161A)
    val raisedHigh = Color(0xFF222125)
    val line = Color(0xFF312F34)
    val foreground = Color(0xFFF2F1F4)
    val muted = Color(0xFFA5A3AA)
    val faint = Color(0xFF6A686E)
    val danger = Color(0xFFFF6B6B)

    /** Prune's plum, the accent when nothing is playing or the cover has no colour to give. */
    val accent = Color(0xFFC075D7)

    /** Words and icons on the accent. */
    val onAccent = background
}

/** The accent now: Prune's plum, or the playing song's cover colour. */
val LocalAccent = staticCompositionLocalOf { Palette.accent }

/** The distances between things. */
object Space {
    val xs = 4.dp
    val s = 8.dp
    val m = 12.dp
    val l = 16.dp
    val xl = 24.dp
    val xxl = 32.dp
}

private fun colors(accent: Color) = darkColorScheme(
    primary = accent,
    onPrimary = Palette.onAccent,
    primaryContainer = Palette.raisedHigh,
    onPrimaryContainer = Palette.foreground,
    secondary = Palette.muted,
    onSecondary = Palette.background,
    secondaryContainer = Palette.raisedHigh,
    onSecondaryContainer = Palette.foreground,
    tertiary = accent,
    background = Palette.background,
    onBackground = Palette.foreground,
    surface = Palette.background,
    onSurface = Palette.foreground,
    surfaceVariant = Palette.raised,
    onSurfaceVariant = Palette.muted,
    surfaceContainerLowest = Palette.background,
    surfaceContainerLow = Palette.raised,
    surfaceContainer = Palette.raised,
    surfaceContainerHigh = Palette.raisedHigh,
    surfaceContainerHighest = Palette.raisedHigh,
    outline = Palette.line,
    outlineVariant = Palette.line,
    error = Palette.danger,
)

private val base = Typography()
private val typography = base.copy(
    headlineLarge = base.headlineLarge.copy(fontWeight = FontWeight.Bold, letterSpacing = (-0.5).sp),
    headlineMedium = base.headlineMedium.copy(fontWeight = FontWeight.Bold, letterSpacing = (-0.5).sp),
    headlineSmall = base.headlineSmall.copy(fontWeight = FontWeight.Bold, letterSpacing = (-0.25).sp),
    titleLarge = base.titleLarge.copy(fontWeight = FontWeight.SemiBold),
    titleMedium = base.titleMedium.copy(fontWeight = FontWeight.SemiBold),
)

/** The lyrics' line style: big and bold, as the desktop's. */
val LyricsText = TextStyle(fontSize = 28.sp, lineHeight = 36.sp, fontWeight = FontWeight.Bold, letterSpacing = (-0.25).sp)

@Composable
fun PruneTheme(content: @Composable () -> Unit) {
    val context = LocalContext.current
    val state by App.core.state.collectAsStateWithLifecycle()
    val art = state.track?.thumbnails?.art(120) ?: state.artUrl
    val target by produceState(Palette.accent, art) {
        value = art?.let { coverAccent(context, it) } ?: Palette.accent
    }
    val accent by animateColorAsState(target, tween(600), label = "accent")
    MaterialTheme(colorScheme = colors(accent), typography = typography) {
        CompositionLocalProvider(LocalContentColor provides Palette.foreground, LocalAccent provides accent, content = content)
    }
}

/** The cover's accent: its vivid colour at the desktop's lightness, or null when it can't be read. */
private suspend fun coverAccent(context: Context, url: String): Color? {
    val request = ImageRequest.Builder(context).data(url).size(32).allowHardware(false).build()
    val result = context.imageLoader.execute(request) as? SuccessResult ?: return null
    return withContext(Dispatchers.Default) {
        val bitmap = result.image.toBitmap()
        val pixels = IntArray(bitmap.width * bitmap.height)
        bitmap.getPixels(pixels, 0, bitmap.width, 0, 0, bitmap.width, bitmap.height)
        vividColor(pixels)?.let { accentFrom(it) }
    }
}

/**
 * The desktop's `vivid_color`: a saturation-weighted average of the pixels (ARGB), preferring
 * colourful, mid-bright ones and ignoring near-black and near-white.
 */
internal fun vividColor(pixels: IntArray): FloatArray? {
    var r = 0f
    var g = 0f
    var b = 0f
    var w = 0f
    for (p in pixels) {
        val pr = (p shr 16 and 0xFF) / 255f
        val pg = (p shr 8 and 0xFF) / 255f
        val pb = (p and 0xFF) / 255f
        val max = maxOf(pr, pg, pb)
        val min = minOf(pr, pg, pb)
        val sat = if (max > 0f) (max - min) / max else 0f
        val weight = sat * sat * (1f - abs(max - 0.6f)) + 0.002f
        r += pr * weight
        g += pg * weight
        b += pb * weight
        w += weight
    }
    return if (w > 0f) floatArrayOf(r / w, g / w, b / w) else null
}

/**
 * The desktop's album accent for a dark window: the colour's hue and 1.2× its chroma at OKLab
 * lightness 0.74, with the chroma reduced until it fits in sRGB.
 */
internal fun accentFrom(rgb: FloatArray): Color {
    val (_, a, b) = toOklab(rgb)
    var scale = 1.2f
    repeat(24) {
        val out = fromOklab(0.74f, a * scale, b * scale)
        if (out.all { it in -0.0005f..1.0005f }) {
            return Color(out[0].coerceIn(0f, 1f), out[1].coerceIn(0f, 1f), out[2].coerceIn(0f, 1f))
        }
        scale *= 0.85f
    }
    val grey = fromOklab(0.74f, 0f, 0f)
    return Color(grey[0].coerceIn(0f, 1f), grey[1].coerceIn(0f, 1f), grey[2].coerceIn(0f, 1f))
}

private fun linear(c: Float) = if (c <= 0.04045f) c / 12.92f else ((c + 0.055f) / 1.055f).pow(2.4f)

private fun gamma(c: Float) = if (c <= 0.0031308f) 12.92f * c else 1.055f * c.pow(1f / 2.4f) - 0.055f

private fun toOklab(rgb: FloatArray): FloatArray {
    val (r, g, b) = rgb.map(::linear)
    val l = cbrt(0.4122214708f * r + 0.5363325363f * g + 0.0514459929f * b)
    val m = cbrt(0.2119034982f * r + 0.6806995451f * g + 0.1073969566f * b)
    val s = cbrt(0.0883024619f * r + 0.2817188376f * g + 0.6299787005f * b)
    return floatArrayOf(
        0.2104542553f * l + 0.7936177850f * m - 0.0040720468f * s,
        1.9779984951f * l - 2.4285922050f * m + 0.4505937099f * s,
        0.0259040371f * l + 0.7827717662f * m - 0.8086757660f * s,
    )
}

private fun fromOklab(lightness: Float, a: Float, b: Float): FloatArray {
    val l = (lightness + 0.3963377774f * a + 0.2158037573f * b).pow(3)
    val m = (lightness - 0.1055613458f * a - 0.0638541728f * b).pow(3)
    val s = (lightness - 0.0894841775f * a - 1.2914855480f * b).pow(3)
    return floatArrayOf(
        gamma(4.0767416621f * l - 3.3077115913f * m + 0.2309699292f * s),
        gamma(-1.2684380046f * l + 2.6097574011f * m - 0.3413193965f * s),
        gamma(-0.0041960863f * l - 0.7034186147f * m + 1.7076147010f * s),
    )
}
