package eat.prune.android.ui

import androidx.compose.material3.LocalContentColor
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Typography
import androidx.compose.material3.darkColorScheme
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp

/** Prune's colours: the icon's near-black and white, and greys between. Monochrome, dark first. */
object Palette {
    val background = Color(0xFF0A0B0F)
    val raised = Color(0xFF14151A)
    val raisedHigh = Color(0xFF1D1E24)
    val line = Color(0xFF2A2B31)
    val foreground = Color(0xFFFFFFFF)
    val muted = Color(0xFF9A9BA3)
    val faint = Color(0xFF5C5D64)
    val danger = Color(0xFFFF6B6B)
}

/** The distances between things. */
object Space {
    val xs = 4.dp
    val s = 8.dp
    val m = 12.dp
    val l = 16.dp
    val xl = 24.dp
    val xxl = 32.dp
}

private val colors = darkColorScheme(
    primary = Palette.foreground,
    onPrimary = Palette.background,
    primaryContainer = Palette.raisedHigh,
    onPrimaryContainer = Palette.foreground,
    secondary = Palette.muted,
    onSecondary = Palette.background,
    secondaryContainer = Palette.raisedHigh,
    onSecondaryContainer = Palette.foreground,
    tertiary = Palette.foreground,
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
    MaterialTheme(colorScheme = colors, typography = typography) {
        CompositionLocalProvider(LocalContentColor provides Palette.foreground, content = content)
    }
}
